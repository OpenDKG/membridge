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
- Full bundles carry `kind: "full"` implicitly. Delta bundles add
  `kind: "delta"` and `baseVersion`, and records may set
  `operation: "delete"`; upserts are the default. A delta version must be
  greater than its base and must apply to the active base version.

### Curator CLI

```powershell
membridge-sign keygen --key-id curator-2026-01 `
  --out D:\offline\curator.pk8 --registry-out D:\offline\registry.json

membridge-sign sign --key D:\offline\curator.pk8 --key-id curator-2026-01 `
  --version 1 --records rules.json --out rules.mbsnap
```

- The private key is written once with a current-user-only DACL; it is never
  printed.
- `--registry-out` writes a new public pinned registry entry;
  `--registry <existing>` appends a rotation key without replacing old entries.
- `membridge-sign registry --registry <file> status|add|revoke` lists keys,
  adds/replaces a public key and marks a key revoked. Revocation is enforced by
  the verifier; rotation is an append plus a new versioned bundle.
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
transaction. A delta copies the active records into the new snapshot, applies
upserts/deletes and activates it atomically; a stale `baseVersion` is rejected.
`snapshot status` reports the active manifest, kind, base version, actual record
count, bundle SHA-256 and `rulesStatus`.

### Offline reads

- `find` returns `rulesStatus: "fresh"` when an active, unexpired manifest
  exists, otherwise `"stale"`.
- `find({includeSnapshots: true})` merges verified records as read-only items
  with `source: "snapshot"` and namespace `verified-baseline`. Local items are
  `source: "local"`. Snapshot records never enter the `memories` table.
- Snapshot items support type, tag, namespace and text filtering; text matching
  is a case-insensitive substring over key/type/data because snapshot search is
  not part of the local FTS table.
- `GET /v1/snapshots/active` (bearer token and Host checks required) returns the
  active manifest and all verified records without a node.

### Storage

Migration 2 adds:

- `snapshot_manifests` (unique monotonic version, one active row);
- `snapshot_records` (foreign key to the manifest, unique record IDs).

## Verification

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --workspace` | PASS — 57 tests |
| `cargo build --release --workspace` | PASS |
| `npm --prefix sdks/ts run test:snapshot` | PASS — 14 checks |

Snapshot integration covers keygen, sign, verify, apply, status, merged
`find` results, full and delta bundles, stale-base rejection, the live daemon
`rulesStatus`, the active-records route, tamper rejection, expiry rejection,
version rollback rejection, key append/rotation and revocation of old bundles.

## Not done yet
- Client-side EIP-712 signing and Linux packaging remain v1.1 work.

## Next

1. Client-side EIP-712 signing and Linux packaging (v1.1).
2. Authenticode certificate/MSI release-operator steps.
