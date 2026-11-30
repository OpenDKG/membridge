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

The daemon computes `sha256` over RFC 8785 canonical JSON of the payload. It
never trusts a client-supplied hash.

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
`includeSnapshots` merges read-only verified baseline records but never writes
them into the user's memory table.

## 3. `share`

Explicit WM → SWM uplift. Free on DKG V10. Accepts a bare Context Graph ID.

```ts
const shared = await mem.share(item.id, {
  contextGraphId: "axiom-team",
  expectedAccessPolicy: "private",
});
// -> { jobId, operation: "share", status: "queued" }
```

If `expectedAccessPolicy` is provided, the daemon fetches the target CG
metadata and aborts before enqueueing when the observed policy differs.

## 4. `publish`

Explicit SWM → VM uplift. Paid gas/TRAC and always asynchronous.

```ts
const pub = await mem.publish(item.id, {
  contextGraphId: "axiom-team",
  expectedAccessPolicy: "private",
  options: { publishEpochs: 2 },
});
// -> { jobId, operation: "publish", status: "queued" }
```

The node's signing key performs the finalize attestation in v1.0. Client-side
EIP-712 signing is v1.1.

## 5. `getJob`

Dedicated async status and result lookup.

```ts
const job = await mem.getJob(pub.jobId);
// -> {
//      jobId,
//      operation: "publish",
//      stage: "published",
//      status: "succeeded",
//      ual,
//      errorCode: null,
//      updatedAt
//    }
```

Stages: `create | write | finalize | share | publish | completed`.
Statuses: `queued | running | polling | succeeded | failed`.
A failed job carries a structured `errorCode` and a retryable flag; it never
returns a bare string.

## MCP mapping

| MCP tool | Contract call |
|---|---|
| `memory_remember` | `remember` |
| `memory_find` | `find` (always returns `{ items, rulesStatus, total }`) |
| `memory_share` | `share` |
| `memory_publish` | `publish` |
| `memory_job` | `getJob` |

## Invariants

- `remember` and `find` never require a DKG node.
- `share` and `publish` require an explicit `contextGraphId`; there is no
  implicit default graph.
- Every job has an idempotency key and a frozen JSON-LD payload.
- A local edit after enqueue cannot mutate an in-flight publish.
- Visibility is a tier marker, not an access-control system.
- The SDK is HTTP-only: no native addons, no SQLite access, no wallet keys.
