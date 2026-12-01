# Phase 0 report

**Date:** 2026-11-30
**Scope:** Gate 0.1 live DKG V10.1.3 conformance and Gate 0.2 Windows 11 encrypted SQLite/FTS5/DPAPI spike
**Repository:** `https://github.com/OpenDKG/membridge` (private)

## Decision

| Gate | Status | Consequence |
|---|---|---|
| 0.1 — Live v10.1.3 conformance | **PARTIAL** | Off-chain lifecycle verified; live publish blocked by node funding/RPC state. |
| 0.2 — Windows encrypted SQLite + FTS5 + DPAPI | **PASS** | Storage approach is viable with SQLite3MC on MSVC and no OpenSSL/Perl/NASM. |

Per handoff v2.1, no Phase 1 production code may be merged until Gates 0.1 and
0.2 pass. Gate 0.1 is not yet a PASS. On 2026-12-01 the owner approved a
**local-first v1.0** scope: Phase 1 may proceed without a funded node, while the
live-publish claim stays OPEN. See
[ADR 0001](adr/0001-local-first-v1.md).

Local-first v1.0 means:

- `remember`, `find`, baseline reads and export work with no node and no funds.
- `share` / `publish` enqueue durably and return `node_unavailable` or
  `funding_required`; they never claim success.
- Gate 0.1 stays OPEN/PARTIAL and issue #5 stays open until a real UAL and
  txHash are recorded from a funded node.

## Gate 0.1 result

**Verdict:** PARTIAL — 19 checks pass, 1 blocked, 3 skipped (23 total).

Live node:

- OriginTrail DKG `10.1.3`, commit `4e3c028a`
- role `edge`, Base Sepolia testnet (`base:84532`)
- public status uptime at test time: `~6.1 h`
- agent `0x3Af6b30B0e08b73aD605ff2842Ce60Ea673274b4`
- context graph `membridge-conformance` (private, bare ID)

What passed:

- public `/api/status`, pinned version, no-auth behavior
- bearer auth, identity resolution, 401 on missing credentials
- private context graph creation with `accessPolicy: 1`
- duplicate context graph rejection (`409`)
- create → write → read WM → finalize → share
- EIP-712 seal fields and `kaUal` / `assertionVersion`
- lifecycle `promoted` / SWM status
- SPARQL read-back from SWM
- missing context graph rejection (`400 CONTEXT_GRAPH_NOT_FOUND`)
- unreachable-node transport failure
- wallet balance read (three wallets, zero ETH/TRAC)
- publish route reached with `options.publishEpochs: 2`

What is blocked:

- live VM publish. The node failed during
  `resolveContextGraphIdByNameHash` with a historical `eth_getLogs` scan
  budget exhaustion (11,320 required calls vs 6,750 pages), before any mint.
  All node wallets also report zero ETH and zero v9TRAC. This is an
  environment/funding blocker, not a membridge client failure.

Skipped or deferred:

- outbox retry/resume (Phase 3 client behavior, not a node route)
- duplicate publish rejection (needs one funded successful publish first)
- per-asset private content API (not exposed by v10.1.3; probes returned 404)

Full contract notes and the exact publish error are in
[`docs/DKG_V10_COMPAT.md`](DKG_V10_COMPAT.md). Machine-readable evidence is in
[`tests/conformance/results/latest.json`](../tests/conformance/results/latest.json).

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

1. Fund a Base Sepolia node wallet with ETH and test TRAC.
2. Pre-register `membridge-conformance` on-chain, or run against a node with a
   larger `eth_getLogs` page budget.
3. Re-run `node tests/conformance/run.mjs --attempt-publish`.
4. Verify the published `ual` and `txHash`, then repeat publish to confirm the
   duplicate-submission error.
5. Record the results in this report and `docs/DKG_V10_COMPAT.md`.
6. Only then start Phase 1 (daemon, encrypted store schema, loopback hardening).
