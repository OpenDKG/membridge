# Phase 2 report — signed baseline snapshots (core)

**Date:** 2026-12-01
**Gate 0.1:** **PASS** — unchanged; no new live publish was minted.
**Scope:** Ed25519-signed, compressed baseline bundles; curator signing CLI;
offline verifier; atomic apply; anti-rollback; expiry freshness.

## Delivered

### Bundle format

A `.mbsnap` bundle is gzip-compressed JSON:

```json
{
  "manifest": {
    "schemaVersion": 1,
    "snapshotId": "snap_...",
    "keyId": "curator-2026-01",
    "version": 1,
    "issuedAt": "2026-12-01T...",
    "expiresAt": "2026-12-31T...",
    "recordCount": 2
  },
  "records": [
    {"recordId": "rule-1", "type": "rule", "key": "BB-042", "data": {}}
  ],
  "signature": "<128 hex chars>"
}
```

- Signature is Ed25519 over the RFC 8785 canonical JSON of
  `{manifest, records}`.
- Compressed cap: **8 MiB**. Decompressed cap: **32 MiB**. The decompressor
  reads at most the cap plus one byte and fails closed.
- Manifests use fixed-width UTC timestamps and require `expiresAt > issuedAt`.
- Record IDs must be unique; record count must match the manifest.

### Curator CLI

```powershell
membridge-sign keygen --key-id curator-2026-01 `
  --out D:\offline\curator.pk8 --registry-out D:\offline\registry.json

membridge-sign sign --key D:\offline\curator.pk8 --key-id curator-2026-01 `
  --version 1 --records rules.json --out rules.mbsnap
```

- The private key is written once with a current-user-only DACL; it is never
  printed.
- `--registry-out` writes the public pinned registry entry.
- The records file is an array or `{ "records": [...] }`.
- `sign` refuses to overwrite an existing bundle.

### Daemon verifier

```powershell
membridged snapshot verify --bundle rules.mbsnap --keys registry.json
membridged snapshot apply  --bundle rules.mbsnap --keys registry.json
membridged snapshot status
```

Verification rejects:

- tampered manifest or records (signature failure);
- an unknown or revoked `key_id`;
- expired or future-dated manifests;
- malformed schema, record count mismatch, duplicate record IDs;
- compressed or decompressed size caps;
- a version not newer than the highest applied version.

`snapshot apply` inserts the manifest and records and activates them in one
transaction. `snapshot status` reports the active manifest, bundle SHA-256 and
`rulesStatus`.

### Offline reads

- `find` returns `rulesStatus: "fresh"` when an active, unexpired manifest
  exists, otherwise `"stale"`.
- `GET /v1/snapshots/active` (bearer token and Host checks required) returns the
  active manifest and all verified records without a node.
- `includeSnapshots: true` is still rejected with
  `SNAPSHOT_MERGE_NOT_AVAILABLE`; the route above is the supported read path for
  this slice.

### Storage

Migration 2 adds:

- `snapshot_manifests` (unique monotonic version, one active row);
- `snapshot_records` (foreign key to the manifest, unique record IDs).

## Verification

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --workspace` | PASS — 55 tests |
| `cargo build --release --workspace` | PASS |
| `npm --prefix sdks/ts run test:snapshot` | PASS — 9 checks |

Snapshot integration covers keygen, sign, verify, apply, status, the live
daemon `rulesStatus`, the active-records route, tamper rejection, expiry
rejection and version rollback rejection.

## Not done yet

- Merging snapshot records into `find` results (`includeSnapshots`).
- Key rotation workflow beyond manually editing the pinned registry; revocation
  is enforced but no rotation command exists.
- Snapshot delta bundles (deferred to v1.1).
- HTTPS node transport and the live kill/restart publish test.

## Next

1. Merge verified snapshot records into `find` or expose a typed baseline API
   for Axiom.
2. Add a key-rotation command and registry status output.
3. Finish Phase 1/3 operational acceptance: HTTPS node transport and live
   kill/restart publish audit.
4. Windows packaging and release pipeline.
