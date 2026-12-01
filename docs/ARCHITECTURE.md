# Architecture

## Product boundary

`membridge` is a local-first memory daemon plus a five-call bridge. It is **not**
a DKG node, a hosted memory service, or a wallet custody product.

```text
Axiom / Cursor / Claude Code / TS SDK
                |
        loopback HTTP + bearer token
                v
        +----------------------+
        |      membridged      |
        | encrypted SQLite WM  |
        | FTS5 search          |
        | resumable outbox     |
        | snapshot verifier    |
        +----------+-----------+
                   |
         explicit share/publish only
                   v
      BYO DKG V10 full node (v10.1.3)
      create -> write -> finalize -> share -> publish
```

The node is supplied by the user (BYO node). If it is absent, `remember`,
`find`, local export and baseline reads still work offline.

## Components

| Component | Responsibility | Phase |
|---|---|---|
| `membridged` | Sole owner of the encrypted database, HTTP API, outbox worker, snapshot verifier | 1–3 |
| `membridge-mcp` | MCP stdio adapter exposing exactly five tools | done |
| `membridge-sign` | Curator CLI for signing baseline snapshot manifests | 2 |
| `membridge-client` (TS) | Thin `fetch` client, zero native addons | 5 |
| `membridge-sqlite3mc-sys` | Audited SQLite3MC FFI/build glue | 0+ |

## Storage model

The daemon is the only process that opens the SQLite file. WAL mode allows
concurrent readers and one writer inside the daemon; clients never open the
database directly.

Core tables (Phase 1):

- `schema_migrations`
- `memories` with a SHA-256 content hash over RFC 8785 canonical JSON
- `memories_fts` (FTS5 external content + triggers)
- `outbox_jobs` with a frozen JSON-LD payload and step-level remote stage
- `audit_events`
- `snapshot_manifests` and `snapshot_records` (signed, atomic, anti-rollback)

A local record defaults to `visibility: "local"`. It leaves the machine only
through an explicit `share()` or `publish()`.

## Publish state machine

```text
queued
  -> created      (deterministic asset name persisted in remote_asset_id)
  -> written
  -> finalized
  -> shared
  -> completed    (node UAL persisted for publish)
```

Each step persists its remote handle before the next call. A crash resumes from
the last recorded stage. A retried create reuses the same deterministic name,
so it cannot mint a second Knowledge Asset. The outbox payload is frozen at
enqueue time so later local edits cannot mutate an in-flight publish. A publish
conflict on retry is resolved from node history, never by minting again.

## Trust boundaries

- **Loopback HTTP** is untrusted. Every request needs the per-session bearer
  token and an exact `Host` header. Browser origins are rejected except the
  documented Electron `Origin: null` case, and only with a valid token.
- **The DKG node** is trusted only through its public HTTP API over `http://`
  loopback or verified `https://` TLS. Internal graph URIs and `_meta` schemas
  are not coupled.
- **Snapshot bundles** are data, never code. They require a pinned curator
  Ed25519 signature over RFC 8785 canonical JSON, monotonic anti-rollback
  version, 8 MiB/32 MiB compressed/decompressed caps, atomic apply, and
  expiry/freshness tracking. Verified records are readable offline through
  `/v1/snapshots/active`.
- **The local OS user** is trusted while the daemon runs. DPAPI protects data
  at rest, not an active malware process in the same session.

## Failure model

- No DKG node: local operations keep working; share/publish queue and fail with
  a structured `node_unavailable` reason.
- Node offline or daemon killed mid-publish: the outbox keeps the last remote
  handle and resumes without creating a duplicate Knowledge Asset. Verified
  live at UAL `.../42` after a kill at `shared`.
- Stale snapshot: cached rules remain readable and report
  `rulesStatus: "stale"`.
- Wrong database key: open fails closed; no partial plaintext writes.
- FTS input: every query is escaped into literal quoted terms; operators cannot
  alter query structure.

## Phase 0 evidence

- Gate 0.1: PASS — live VM publish with UAL `.../40` and duplicate rejection on
  the pinned v10.1.3 node. See [DKG_V10_COMPAT.md](DKG_V10_COMPAT.md).
- Gate 0.2: PASS — encrypted SQLite, WAL, FTS5 and DPAPI on Windows 11 MSVC.
  See [PHASE_0_REPORT.md](PHASE_0_REPORT.md).

A later live publish through `membridged`'s own outbox worker succeeded with UAL
`.../41`; see [PHASE_1_REPORT.md](PHASE_1_REPORT.md). Any new live-publish claim
still requires a real node UAL and transaction hash, never a locally constructed
one.
