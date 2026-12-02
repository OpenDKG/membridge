# Public five-call contract

`membridge` deliberately exposes five calls. DKG V10 has 33 MCP tools; the
bridge must not mirror them. The TypeScript client, HTTP daemon and MCP adapter
share this same contract.

```ts
import { createMembridgeClient } from "membridge-client";

const mem = createMembridgeClient({
  baseUrl: "http://127.0.0.1:47192",
  token: process.env.MEMBRIDGE_TOKEN,
});
```

## Health

`GET /v1/health` (same bearer/Host checks) returns daemon version, start time,
`nodeConfigured`, `workerEnabled`, and `snapshots` with `activeVersion`, `kind`,
`expiresAt` and `rulesStatus` when a snapshot is active.

## 1. `remember`

Local encrypted write. Free, offline, target under 10 ms in Phase 1.

```ts
const item = await mem.remember({
  namespace: "axiom-workspace",
  type: "finding",
  title: "Unrestricted tool execution detected",
  tags: ["security", "high"],
  visibility: "local",
  data: { agent: "claude-code", ruleId: "BB-042", severity: "high" },
});
// -> { id, visibility: "local", contentHash, createdAt }
```

The daemon computes `sha256` over RFC 8785 canonical JSON of
`{data, namespace, tags, title, type}`. It never trusts a client-supplied hash.
Only `visibility: "local"` is accepted here; `shared` and `published` are set by
a successful outbox job, never by a remember request.

## 2. `find`

Local SQLite + escaped FTS5 search. Never overloaded with job lookup.

```ts
const result = await mem.find({
  namespace: "axiom-workspace",
  type: "finding",
  tags: ["security"],
  text: "unrestricted tool",
  includeSnapshots: false,
  limit: 20,
});
// -> { items, rulesStatus: "fresh" | "stale", total }
```

`text` is sanitized into quoted FTS5 terms. If it contains no searchable run,
the daemon ignores the text filter rather than sending an empty `MATCH`.
`rulesStatus` is `"fresh"` when an active, unexpired signed snapshot is applied;
otherwise it is `"stale"`. `includeSnapshots: true` merges verified snapshot
records into `items` with `source: "snapshot"` and namespace
`verified-baseline`; local records use `source: "local"`. Snapshot records are
read-only and never enter the memories table. `GET /v1/snapshots/active` remains
available for direct manifest/record access.

## 3. `share`

Explicit WM → SWM uplift. Free on DKG V10. Accepts a bare Context Graph ID.

```ts
const shared = await mem.share(item.id, {
  contextGraphId: "axiom-team",
  expectedAccessPolicy: "private",
});
// -> {
//      jobId, operation: "share",
//      status: "queued" | "blocked",
//      state: { code, message, retryable },
//      deduplicated: boolean
//    }
```

Without a usable node the job is still stored durably and returns
`status: "blocked"` with `state.code` of `node_unavailable` or
`funding_required`. `expectedAccessPolicy` defaults to `"private"`. When the
node is ready, it is checked against the node's Context Graph list before
enqueue (and again by the worker); a mismatch returns
`409 ACCESS_POLICY_MISMATCH` and creates no job. The background worker then
performs create → write → finalize → share.

## 4. `publish`

Explicit SWM → VM uplift. Paid gas/TRAC and always asynchronous.

```ts
const pub = await mem.publish(item.id, {
  contextGraphId: "axiom-team",
  expectedAccessPolicy: "private",
  options: { publishEpochs: 2 },
});
// -> {
//      jobId, operation: "publish",
//      status: "queued" | "blocked",
//      state: { code, message, retryable },
//      deduplicated: boolean
//    }
```

The daemon accepts a BYO node over `http://` loopback (`127.0.0.1`, `::1`,
`localhost`) or verified `https://` TLS. Plain `http://` to any other host is
refused unless `--allow-insecure-http` is passed.
`publish` is always asynchronous. A `blocked` job is not a success. The worker
runs create → write → finalize → share → publish and persists each remote stage
before the next call. A retried create reuses the deterministic asset name, so a
crash does not mint a second Knowledge Asset. The SDK and daemon never report a
UAL unless a live node returned one.

The node's signing key performs the finalize attestation in v1.0. Client-side
EIP-712 signing is v1.1.

## 5. `getJob`

Dedicated async status and result lookup.

```ts
const job = await mem.getJob(pub.jobId);
// -> {
//      jobId, memoryId, operation, contextGraphId,
//      stage: "completed",
//      status: "succeeded",
//      ual: "did:dkg:base:84532/0x.../41",
//      errorCode: null,
//      errorMessage: null, retryable: false, attempts: 1, updatedAt
//    }
```

A job can also be `blocked` with `stage: "queued"` and a structured
`node_unavailable` / `funding_required` error. On success, the local memory's
visibility becomes `shared` or `published`; a share job has `ual: null`.

Stages: `queued | create | write | finalize | share | publish | published | completed`.
Statuses: `queued | running | polling | blocked | succeeded | failed`.
A failed or blocked job carries a structured `errorCode` and a retryable flag;
it never returns a bare string.

## Signed baseline snapshots (not a sixth call)

Snapshots are verified and applied offline; no node is involved.

```powershell
membridge-sign keygen --key-id curator-2026-01 --out curator.pk8 --registry-out registry.json
membridge-sign keygen --key-id curator-2026-02 --out curator-2.pk8 --registry registry.json
membridge-sign sign --key curator.pk8 --key-id curator-2026-01 --version 1 --records rules.json --out rules.mbsnap
membridge-sign sign --key curator.pk8 --key-id curator-2026-01 --version 2 --kind delta --base-version 1 --records delta.json --out delta.mbsnap
membridge-sign registry --registry registry.json status
membridge-sign registry --registry registry.json revoke --key-id curator-2026-01
membridged snapshot verify --bundle rules.mbsnap --keys registry.json
membridged snapshot apply --bundle rules.mbsnap --keys registry.json
membridged snapshot status
```

A delta bundle uses `--kind delta --base-version <active>` and may mark a record
with `{ "operation": "delete" }`; it is applied atomically to the active base.
`GET /v1/snapshots/active` returns `{manifest, records, rulesStatus}` for the
active verified bundle. It requires the same bearer token and Host checks as
the five contract routes. A tampered, expired, unknown-key or rollback bundle
is rejected before the store changes. See [PHASE_2_REPORT.md](PHASE_2_REPORT.md).

## Local export (not a sixth call)

Export is a CLI operation, not part of the five-call HTTP contract:

```powershell
membridged export --id mb_01J... --format jsonld
membridged export --id mb_01J... --format nquads --out memory.nq
```

It opens the encrypted store locally and never contacts a node. The `mb:`
vocabulary is explicitly `membridge-local-v1`; it is not DKG mapping evidence.
The N-Quads form encodes the data object as an `rdf:JSON` typed literal.

## MCP mapping

`membridge-mcp` implements this table over MCP stdio with exactly five tools:

| MCP tool | Contract call |
|---|---|
| `memory_remember` | `remember` |
| `memory_find` | `find` (always returns `{ items, rulesStatus, total }`) |
| `memory_share` | `share` |
| `memory_publish` | `publish` |
| `memory_job` | `getJob` |

Setup, token discovery and error shapes are in [MCP.md](MCP.md).

## Invariants

- `remember` and `find` never require a DKG node.
- `share` and `publish` require an explicit bare `contextGraphId`; there is no
  implicit default graph.
- Every job has an idempotency key and a frozen payload. Repeating the same
  request returns the same job with `deduplicated: true`.
- A local edit after enqueue cannot mutate an in-flight publish.
- A blocked job is not a success and carries no UAL.
- A successful publish records only the node-returned UAL; a duplicate publish
  on retry is resolved from node history, not by minting again.
- Snapshot records are read-only and never enter the user's `memories` table.
- Visibility is a tier marker, not an access-control system.
- The SDK is HTTP-only: no native addons, no SQLite access, no wallet keys.
