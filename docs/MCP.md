# MCP stdio adapter

`membridge-mcp` exposes exactly five tools over the Model Context Protocol
stdio transport. It does not mirror the DKG node's tool surface and does not
open the encrypted database.

## Start

```powershell
target\release\membridge-mcp.exe --base-url http://127.0.0.1:47192
```

The daemon must be running. The adapter reads the per-session token from, in
order:

1. `--token-file <path>`;
2. `MEMBRIDGE_TOKEN`;
3. `MEMBRIDGE_TOKEN_FILE`;
4. `%LOCALAPPDATA%\membridge\session.token` on Windows (XDG data home
   elsewhere).

The token is never printed. Only JSON-RPC messages go to stdout; diagnostics go
to stderr.

Example client configuration:

```json
{
  "mcpServers": {
    "membridge": {
      "command": "C:\\path\\to\\membridge-mcp.exe",
      "args": ["--base-url", "http://127.0.0.1:47192"]
    }
  }
}
```

## Tools

| Tool | Arguments | Behavior |
|---|---|---|
| `memory_remember` | `namespace`, `type`, `title`, `data`, optional `tags`, `visibility` | Local encrypted write. Only `local` visibility is accepted. |
| `memory_find` | optional `namespace`, `type`, `tags`, `text`, `includeSnapshots`, `limit` | Escaped FTS5 search plus exact tag filters. Returns `{items, rulesStatus, total}`. |
| `memory_share` | `memoryId`, `contextGraphId`, optional `expectedAccessPolicy` (default `private`) | Enqueues a durable share job. Returns `queued` or `blocked`. |
| `memory_publish` | `memoryId`, `contextGraphId`, optional `expectedAccessPolicy` (default `private`), optional `options.publishEpochs` | Enqueues a durable publish job. Always asynchronous. |
| `memory_job` | `jobId` | Reads job stage, status, UAL and structured error. |

Tool payloads use the same JSON shapes as the HTTP contract in
[API_CONTRACT.md](API_CONTRACT.md).

## Honest states

- Without a usable node, `memory_share` and `memory_publish` return
  `status: "blocked"` with `node_unavailable` or `funding_required`.
- A blocked job has `ual: null`. The adapter never invents a UAL.
- With a funded node, the daemon's outbox worker executes the verified
  create → write → finalize → share → publish sequence. `memory_job` reports
  `succeeded` with the node UAL, or a structured failure.
- `expectedAccessPolicy` is checked before enqueue; a mismatch is a structured
  tool error and creates no job.

## Errors

Tool execution failures are returned as MCP tool results with
`isError: true`. The text content is JSON:

```json
{"error":{"code":"JOB_NOT_FOUND","message":"...","status":404}}
```

Invalid arguments use `INVALID_ARGUMENTS`; unknown tools use `UNKNOWN_TOOL`;
transport failures use `TRANSPORT`. JSON-RPC protocol errors (-32700, -32600,
-32601, -32602) are reserved for malformed or unknown MCP requests.

## Test

```powershell
cargo test -p membridge-mcp
npm --prefix sdks/ts run test:mcp
```

The integration test starts the real daemon and the real adapter, lists the
tools, then exercises all five calls through JSON-RPC.
