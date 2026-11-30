# Contributing

## Ground rule

The repository is in Phase 0. Do not merge Phase 1 production code until
Gate 0.1 and Gate 0.2 both pass and `docs/PHASE_0_REPORT.md` plus
`docs/DKG_V10_COMPAT.md` are updated.

## Setup

Requirements:

- Windows 11 with Visual Studio Build Tools (MSVC)
- Rust `1.100.1` (see `rust-toolchain.toml`)
- Node.js 22.13+ for the conformance runner and TypeScript SDK

```powershell
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```

Gate 0.2 spike:

```powershell
cargo run --release --bin gate02 -- --work-dir artifacts/gate02
```

Live conformance (requires a real node and token):

```powershell
$env:DKG_TOKEN_FILE = "$env:LOCALAPPDATA\org.origintrail.dkgmini\dkg-node-home\auth.token"
node tests/conformance/run.mjs
```

## Commits

Keep commits small and reviewable. One behavior, one commit. Security-sensitive
changes (auth, key handling, snapshot verification, FTS escaping, outbox state)
need a test in the same commit.

Commit messages use the imperative mood:

```text
feat: add encrypted store open path
fix: reject duplicate context graph
docs: record Gate 0.2 metrics
test: cover FTS5 operator inputs
```

## Secrets

Never commit:

- DKG admin tokens or agent tokens
- SQLite master keys, DPAPI blobs, or recovery artifacts
- wallet private keys or seed phrases
- `.env` files with real values

The conformance runner reads tokens from `DKG_TOKEN`, `DKG_TOKEN_FILE`, or a
token file and never prints them. Use a local test context graph, not production
data.

## Security changes

Read `docs/SECURITY.md` before touching loopback auth, DPAPI, snapshot
verification, FTS5 query construction, or node signing. Preserve the
non-negotiable invariants; if a change needs to relax one, open a design note
first.

## Compatibility changes

The bridge is pinned to the DKG V10 public HTTP API. Do not import internal
graph URIs or `_meta` schema constants. Update `docs/DKG_V10_COMPAT.md` with
the exact node version, route, request and response whenever the boundary
changes.
