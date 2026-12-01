# Phase 1 report — local-first and live outbox slices

**Date:** 2026-12-01
**Scope:** encrypted production store, DPAPI key bootstrap, loopback HTTP daemon,
durable share/publish intake and worker, real TypeScript SDK, offline export,
MCP adapter
**Gate 0.1:** **PASS** — live VM publish returned UAL
`did:dkg:base:84532/0x3af6b30b0e08b73ad605ff2842ce60ea673274b4/40` and txHash
`0x238b57a4fdc742834f9db9254af2f94dec55561841ccb4b088f2a2b3c0cd69ae`;
a repeat publish was rejected with `409 PUBLISH_NOT_FULL_SHARE`. Evidence:
[PHASE_0_REPORT.md](PHASE_0_REPORT.md) and
[`tests/conformance/results/latest.json`](../tests/conformance/results/latest.json).
**Authority:** [ADR 0001](adr/0001-local-first-v1.md) authorizes local-first
implementation without a funded node.

## Delivered

### 1. Encrypted production store

- Versioned migrations in `schema_migrations` with SHA-256 SQL checksums. An
  edited applied migration fails closed.
- Schema migration 1 adds `memories`, `memory_tags`, `memories_fts`,
  `outbox_jobs` and `audit_events`.
- `memories_fts` is external-content FTS5 over `title` and `search_text`;
  triggers keep it in sync. `search_text` contains the title, tags and
  flattened data values.
- `memories` defaults to `visibility=local`; `remember` rejects any other
  client-supplied tier. `shared` / `published` are set only by a successful
  outbox job.
- Content hash is `sha256:<hex>` over RFC 8785 canonical JSON of
  `{data, namespace, tags, title, type}`. IDs, timestamps and visibility are
  excluded so the hash is stable across tier changes.
- RFC 8785 implementation: UTF-16 key ordering, JCS string escaping and the
  ECMAScript number-to-string algorithm. Covered by fixed vectors.
- DPAPI bootstrap wraps a random 32-byte SQLite key in
  `store.key.dpapi`. The key is never printed and is applied before the first
  database header read.
- Key and session-token files are written with a current-user-only DACL
  (`D:P(A;;FA;;;OW)` on Windows).
- Key recovery: `membridged key-export-recovery --out <file>` writes a
  one-time recovery artifact with the current-user DACL and never prints the
  key. `key-restore-recovery --from <file>` re-wraps the key with DPAPI. The
  recovery file is as sensitive as the database and must be stored offline.
- Cold-start script: `node scripts/cold-start.mjs 500` measures release startup
  to an authenticated `/v1/health` response.

### 2. Loopback HTTP daemon

`membridged serve` binds `127.0.0.1:<port>` (default `47192`) and enforces:

- exact `Host: 127.0.0.1:<port>` or `Host: localhost:<port>`;
- one `Authorization: Bearer <per-session token>` per request, compared in
  constant time;
- `Origin` absent, `null` or `file://` only; arbitrary browser origins are
  rejected with `403 ORIGIN_FORBIDDEN`;
- no CORS wildcard;
- 16 KiB header cap, 1 MiB body cap, duplicate security headers rejected,
  chunked request bodies rejected with `501`;
- one thread per connection, capped at 64, serialized store access behind the
  daemon mutex.

Routes:

| Method | Route | Result |
|---|---|---|
| `GET` | `/v1/health` | daemon version, start time, node/worker flags and active snapshot/rules status |
| `POST` | `/v1/remember` | `201` with id, visibility, content hash, timestamp |
| `POST` | `/v1/find` | `200` with `{items, rulesStatus, total}` |
| `POST` | `/v1/share` | `202` with a durable job and structured state |
| `POST` | `/v1/publish` | `202` with a durable job and structured state |
| `GET` | `/v1/jobs/{id}` | `200` job, or structured `404 JOB_NOT_FOUND` |

### 3. Durable share/publish intake

- Every share/publish freezes a JSON-LD-shaped payload at enqueue time. The
  mapping version is explicitly `membridge-local-v1`; it is not claimed to be
  a verified DKG mapping.
- Idempotency key covers memory, operation, context graph, expected policy and
  publish epochs. A repeated request returns the same job with
  `deduplicated: true`.
- With no node configured, the job is stored as `status=blocked`,
  `stage=queued`, `errorCode=node_unavailable`, `retryable=true`.
- With an unfunded node, the probe reports `funding_required`. With a funded
  node, the job is `queued` and the background worker executes the verified
  create → write → finalize → share → publish sequence.
- A real `ual` is only ever populated from a node response. There is no local
  UAL construction path.

### 4. TypeScript SDK

- Real `fetch` implementation of `remember`, `find`, `share`, `publish` and
  `getJob`.
- `MembridgeApiError` exposes `status` and structured `code`;
  `MembridgeTransportError` covers an unreachable daemon.
- Loopback-only base URL and non-empty token validation.
- Integration suite starts real daemon processes and asserts the local flow,
  auth/Host/Origin rejection, idempotency, blocked states and the no-fake-UAL
  invariant.

### 5. Manual export

- `membridged export --id <memory> --format jsonld|nquads` opens the encrypted
  store locally and writes to stdout or `--out`.
- JSON-LD uses the explicit `membridge-local-v1` `mb:` vocabulary, not a
  claimed DKG mapping.
- N-Quads is deterministic: one subject per memory, repeated `mb:tag` objects
  and the data object as an `rdf:JSON` typed literal.
- Export never contacts a node and never creates or mutates a job.

### 6. MCP stdio adapter

- `membridge-mcp` exposes exactly five tools: `memory_remember`, `memory_find`,
  `memory_share`, `memory_publish`, `memory_job`.
- Newline-delimited JSON-RPC 2.0 over stdio; diagnostics go to stderr only.
- The adapter reads the per-session token from `--token-file`,
  `MEMBRIDGE_TOKEN`, `MEMBRIDGE_TOKEN_FILE` or the default session file. It
  never prints the token.
- Loopback-only daemon URL, structured tool errors with `isError: true`,
  `INVALID_ARGUMENTS`, `UNKNOWN_TOOL` and daemon error codes.
- It does not link SQLite and does not mirror the DKG tool surface.

Setup and tool schemas: [MCP.md](MCP.md).

### 7. Outbox worker and live regression

- One background worker drains one job at a time. Each remote step persists
  `remote_stage` before the next call: `create → written → finalized → shared →
  completed`.
- `remote_asset_id` is persisted after create; a retried create reuses the
  deterministic `membridge-<job suffix>` name, so a crash cannot create a second
  Knowledge Asset.
- Running jobs are requeued on daemon restart; blocked jobs stay durable with
  `node_unavailable` / `funding_required` and retry with bounded backoff.
- `expectedAccessPolicy` is checked before enqueue when the node is ready and
  checked again by the worker. A mismatch fails with
  `ACCESS_POLICY_MISMATCH` before any remote step.
- A publish conflict on retry (`409 PUBLISH_NOT_FULL_SHARE`) triggers a node
  history lookup; a UAL is recorded only when the node reports the asset as
  published.
- Live regression on 2026-12-01: `membridged` published memory
  `mb_01M8RGRGX2Z9WK0G0CBTAC51VR` through its own worker with
  UAL `did:dkg:base:84532/0x3af6b30b0e08b73ad605ff2842ce60ea673274b4/41`.
  Job `job_01M8RGRPNPAGDWYFEGRHRE8PX1` reached `succeeded/completed` in one
  attempt, and the local memory moved to `published`.
  Evidence: [`docs/evidence/phase3-outbox-live.json`](evidence/phase3-outbox-live.json).
- A write-failure integration test proves the retry resumes after `created`
  without a second create; a share-only job completes with `ual: null`.
- Live crash audit on 2026-12-01: the daemon was killed while job
  `job_01M8RNGZEDS24VHXW9DJPVFY5D` was in `shared`. After restart the same job
  resumed, reached `succeeded/completed` after 4 attempts, and published memory
  `mb_01M8RNGSX09GJ3J0YE9BGFTNAB` as UAL
  `did:dkg:base:84532/0x3af6b30b0e08b73ad605ff2842ce60ea673274b4/42`.
  Node history shows one asset (`kaNumber: 42`, `state: published`).
  Evidence: [`docs/evidence/phase3-outbox-crash.json`](evidence/phase3-outbox-crash.json).

### 8. Windows release packaging

- `scripts/package.ps1` stages `membridged.exe`, `membridge-mcp.exe`,
  `membridge-sign.exe`, the compiled TypeScript SDK and docs; `scripts/install.ps1`
  installs them for the current user. `scripts/msi.ps1` turns the staged folder
  into a per-machine MSI with the WiX Toolset v3.
- It writes `SHA256SUMS.txt` and `update-manifest.json`. `-ManifestKey` signs
  the manifest with the offline Ed25519 release key via
  `membridge-sign sign-json`; `-AuthenticodePfx` or `-AuthenticodeThumbprint`
  signs every executable with `signtool` before hashing and zipping. The
  thumbprint form reads a token/HSM certificate from the Windows store, which is
  the only option for new publicly trusted code-signing certificates.
- `.github/workflows/release.yml` runs the full local suite on `v*` tags or
  manual dispatch, uploads the zip, MSI, manifest and sums, creates a GitHub
  release, and attaches GitHub build provenance for public repositories.
  Optional secrets provide the manifest key and Authenticode PFX.
- `scripts/install.ps1` performs a current-user install without copying the
  database, token or key.
- `v0.1.0-demo` is published as a pre-release; demo builds are unsigned, the MSI
  product name is `membridge (demo)`, and the release notes link to the
  verification steps.
- SignPath Foundation policy, roles and privacy statement:
  [CODE_SIGNING.md](CODE_SIGNING.md). Release details and the certificate
  checklist: [RELEASE.md](RELEASE.md).

## Phase 1 exit status

The Phase 1 acceptance criteria are met:

- release cold start to authenticated health: **190 ms** on repeat runs;
- 10 concurrent clients read/write cleanly through WAL (raw HTTP test);
- bad bearer token, bad `Host` and arbitrary browser `Origin` are rejected;
- FTS5 operator fuzz tests pass;
- explicit DPAPI key recovery export/restore round-trips;
- a live publish through `membridged`'s own outbox worker succeeded with a real
  node UAL, and a write failure resumed without a second asset.

Phase 2 core (signed baseline snapshots) is implemented; see
[PHASE_2_REPORT.md](PHASE_2_REPORT.md).

Post-Phase-1: the v1.1 Python SDK slice is implemented under `sdks/py` and
included in the Windows package; signed delta snapshots are implemented with
atomic upsert/delete application; `membridge-sign` has a generic EIP-712
secp256k1 signing primitive with live V10 `AuthorAttestation` digest parity,
public RDFC-1.0 blank-node Merkle parity, private-partition skolemization,
public/private commitment composition and `eip712-sign-finalize` for signing a
node seal; and Linux uses Secret Service or an Argon2id passphrase fallback
with CI build/test coverage.

## Verification

Run on Windows 11 MSVC on 2026-12-01:

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --workspace` | PASS — 71 tests, including raw HTTP boundary, 10 concurrent clients, worker state-machine and key-recovery tests |
| `cargo build --release --workspace` | PASS |
| `npm --prefix sdks/ts run build` | PASS |
| `npm --prefix sdks/ts run test:integration` | PASS — 23 checks |
| `npm --prefix sdks/ts run test:mcp` | PASS — 10 checks |
| `npm --prefix sdks/ts run test:worker` | PASS — 6 checks, including write-failure resume |
| `node scripts/cold-start.mjs 500` | PASS — 190 ms release cold start to authenticated health on repeat runs (1,011 ms for the first execution after a fresh build while Windows scanned the new binary) |
| `scripts/package.ps1` + `membridge-sign verify-json` | PASS - zip/SHA256SUMS/manifest produced; Ed25519 manifest signature verified |
| `scripts/package.ps1 -AuthenticodeThumbprint` + `scripts/msi.ps1 -AuthenticodeThumbprint` | PASS - self-signed pipeline test; all three binaries and the MSI carry a signature (untrusted root expected) |
| `scripts/install.ps1` | PASS - current-user install to a temp directory, no key/token copied |
| `scripts/msi.ps1` | PASS - WiX 3.14 per-machine MSI; `ProductName`/`ProductVersion` are checked and an administrative install extracts `membridged.exe`, `membridge-mcp.exe` and `membridge-sign.exe` with hashes matching the staged package. The Windows CI job builds, verifies and uploads the MSI on every push |
| `v0.1.0-demo` pre-release | PASS - tag build produced zip, MSI (`membridge (demo)`), SHA256SUMS and update manifest; release is marked pre-release and its notes warn that it is unsigned |
| `membridged doctor` | PASS — key/store/schema/token/snapshot/node checks on a fresh data dir |
| `membridged backup` | PASS — encrypted copy after WAL checkpoint; header is not plaintext and opens with the same key |
| Linux Secret Service smoke (CI) | PASS — `dbus-run-session` + `gnome-keyring`: init, reopen with the same key, recovery export/restore, `doctor`, serve and authenticated `/v1/health` |
| Linux passphrase smoke (CI) | PASS — init, key-status, serve and authenticated `/v1/health` with `MEMBRIDGE_PASSPHRASE` |
| `python -m unittest discover -s tests -v` (sdks/py) | PASS — 6 real-daemon checks |

The integration suites use small mock node servers only to exercise readiness
and worker state transitions (`funding_required`, `queued`, retry/resume). They
are labelled test fixtures and are not part of the separate live Gate 0.1
evidence, which used the real pinned node and Base Sepolia transactions. The
live outbox regression above used the real node.

## Deliberately not done in this slice

- **Publisher certificate:** Authenticode signing (PFX or Windows-store
  thumbprint) and the release workflow are implemented, and the optional MSI is
  buildable with `scripts/msi.ps1`; the actual OV/EV certificate remains a
  release-operator step. New publicly trusted certificates are token/HSM/cloud
  only, so the thumbprint path is the release path. See [RELEASE.md](RELEASE.md).
- **Phase 2 snapshots:** implemented separately; see
  [PHASE_2_REPORT.md](PHASE_2_REPORT.md).

## Next scheduled work

1. Signed baseline snapshots: manifest signing, key registry, anti-rollback,
   atomic apply and expiry tracking. (Implemented in Phase 2.)
2. Windows packaging and release pipeline.
