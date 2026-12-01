# Phase 0 report

**Date:** 2026-12-01
**Scope:** Gate 0.1 live DKG V10.1.3 conformance and Gate 0.2 Windows 11 encrypted SQLite/FTS5/DPAPI spike
**Repository:** `https://github.com/OpenDKG/membridge` (private)

## Decision

| Gate | Status | Consequence |
|---|---|---|
| 0.1 — Live v10.1.3 conformance | **PASS** | Off-chain lifecycle and live VM publish verified; duplicate publish rejected. |
| 0.2 — Windows encrypted SQLite + FTS5 + DPAPI | **PASS** | Storage approach is viable with SQLite3MC on MSVC and no OpenSSL/Perl/NASM. |

Both Phase 0 exit gates now pass, so Phase 1 may proceed under handoff v2.1.
The owner also approved a **local-first v1.0** product scope in
[ADR 0001](adr/0001-local-first-v1.md): offline memory remains the default and
live publishing is optional, even though the live path is now verified.

Local-first v1.0 means:

- `remember`, `find`, baseline reads and export work with no node and no funds.
- `share` / `publish` enqueue durably and return `node_unavailable` or
  `funding_required` when no usable node is configured; they never claim
  success without a real UAL.
- A funded node can publish; the live contract is verified on Base Sepolia.

## Gate 0.1 result

**Verdict:** PASS — 21 checks pass, 0 fail, 0 blocked, 2 skipped (23 total).

Live node:

- OriginTrail DKG `10.1.3`, commit `4e3c028a`
- role `edge`, Base Sepolia testnet (`base:84532`)
- agent `0x3Af6b30B0e08b73aD605ff2842Ce60Ea673274b4`
- context graph `membridge-conformance` (private, bare ID, on-chain ID `1288`)

What passed:

- public `/api/status`, pinned version, no-auth behavior
- bearer auth, identity resolution, 401 on missing credentials
- private context graph creation with `accessPolicy: 1`
- duplicate context graph rejection (`409`)
- on-chain registration via `POST /api/context-graph/register`
- create → write → read WM → finalize → share
- EIP-712 seal fields and `kaUal` / `assertionVersion`
- lifecycle `promoted` / SWM status
- SPARQL read-back from SWM
- missing context graph rejection (`400 CONTEXT_GRAPH_NOT_FOUND`)
- unreachable-node transport failure
- wallet balance read and faucet funding
- live VM publish with UAL
- duplicate publish rejection (`409 PUBLISH_NOT_FULL_SHARE`)

Publish evidence:

- UAL: `did:dkg:base:84532/0x3af6b30b0e08b73ad605ff2842ce60ea673274b4/40`
- txHash: `0x238b57a4fdc742834f9db9254af2f94dec55561841ccb4b088f2a2b3c0cd69ae`
- kaId: `26670025306398379451761563214802866712940954590211705082062626926811531968552`
- wallet balances before publish: `0.003` ETH / `3000` v9TRAC total
- wallet balances after publish: `0.0029599` ETH / `2900` v9TRAC total

The earlier blockers were environmental, not client defects: zero wallet
balances and the node's historical `eth_getLogs` scan budget. They were removed
by topping up the public OriginTrail faucet hot wallet, running
`scripts/fund-testnet.mjs`, and explicitly registering the context graph
on-chain before publishing.

Skipped or deferred:

- outbox retry/resume and kill/restart during a live publish (Phase 3 client behavior)
- per-asset private content API (not exposed by v10.1.3; probes returned 404)

Full contract notes are in [`docs/DKG_V10_COMPAT.md`](DKG_V10_COMPAT.md).
Machine-readable evidence is in
[`tests/conformance/results/latest.json`](../tests/conformance/results/latest.json)
and [`docs/evidence/gate01-live.json`](evidence/gate01-live.json).

## Gate 0.2 result

**Verdict:** PASS — 20/20 checks.

Environment:

- Windows 11, `x86_64-pc-windows-msvc`
- Rust `1.100.1`
- SQLite `3.54.1` from SQLite3 Multiple Ciphers `2.7.1`
- cipher `chacha20`
- release binary `gate02.exe`: **2,548,736 bytes**

Checks passed:

- DPAPI protect/unprotect round-trip for a 32-byte key
- encrypted database opens only after the key is applied
- `journal_mode=wal`
- external-content FTS5 table with insert/delete/update triggers
- 3 records persisted
- known-term FTS matches
- 21 fixed hostile inputs, including `AND`, `NEAR`, quotes, `*`, `^`, `:`,
  parentheses, paths, regexes and stack traces
- 256 deterministic random hostile inputs
- FTS injection string neutralized (`x' OR 1=1 --`)
- WAL file present while open (`65,952` bytes in the release run)
- ciphertext header is not `SQLite format 3`
- known plaintext title absent from the database file
- clean close and reopen with the same key
- wrong key rejected with `sqlite error 26: file is not a database`

Release timings from the local run:

| Operation | Time |
|---|---:|
| DPAPI unprotect | <1 ms |
| Encrypted open | 52 ms |
| Schema + FTS5 | 214 ms |
| Insert 3 records | 29 ms |
| 277 hostile FTS queries | 276 ms |
| Reopen | 47 ms |

The database file was 28,672 bytes. The WAL was 65,952 bytes while open. These
numbers are spike evidence, not the Phase 1 cold-start budget.

Full report: [`artifacts/gate02/gate02-report.json`](../artifacts/gate02/gate02-report.json)
(local run output, ignored by git; CI uploads the same artifact).

## Reproducible Windows build

The SQLite3MC amalgamation is vendored through the `sqlite3mc-src` crate and
compiled by `cc` with MSVC. The build defines:

- `SQLITE_ENABLE_FTS5`
- `SQLITE_ENABLE_RTREE`
- `SQLITE_ENABLE_MATH_FUNCTIONS`
- `SQLITE_DEFAULT_FOREIGN_KEYS=1`
- `SQLITE_DQS=0`
- `SQLITE_OMIT_LOAD_EXTENSION`
- `SQLITE_THREADSAFE=1`

No OpenSSL, Perl or NASM is required. The system has Visual Studio Build Tools
installed; `cargo build --release` succeeded without manual environment setup.

## Repository state at the gate

- Cargo workspace: `membridged`, `membridge-mcp`, `membridge-sign`,
  `membridge-sqlite3mc-sys`
- TypeScript SDK skeleton under `sdks/ts`
- Live conformance runner under `tests/conformance`
- CI for Windows build, tests, clippy and the Gate 0.2 spike
- Handoff v2.1 preserved under `docs/handoffs`

## Exact next actions

1. Continue Phase 1: production encrypted store, loopback HTTP, outbox, SDK and
   MCP, with the local-first acceptance tests passing on a clean Windows machine.
2. Keep `scripts/gate01-check.mjs` in the scheduled runbook as a health check;
   do not mint another test asset unless a live regression needs it.
3. Exercise outbox kill/restart resume in Phase 3 against the funded node, then
   record the duplicate-prevention evidence here.
4. Preserve the local-first fallback: no node or no funds must never block
   `remember` / `find`.

Both Phase 0 exit gates are now PASS; Phase 1 implementation is in progress.
