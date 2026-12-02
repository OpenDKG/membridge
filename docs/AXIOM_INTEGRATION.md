# Axiom integration handoff

Axiom should treat `membridged` as the sole owner of local memory. The renderer
never opens SQLite and never reads DPAPI material.

## Process model

1. Start `membridged.exe serve` from the Electron main process with a stable
   data directory and `--port 0` (or `47192`).
2. Read `session.json` / `session.token` from the data directory. The token file
   is current-user-only; keep it in the main process.
3. Pass `{baseUrl, token}` to `membridge-client` or proxy requests from the
   renderer through the main process.

```ts
import { createMembridgeClient } from "membridge-client";

const mem = createMembridgeClient({
  baseUrl: "http://127.0.0.1:47192",
  token, // read from the current-user-only session token file
});

const item = await mem.remember({
  namespace: "axiom-workspace",
  type: "finding",
  title: "Unrestricted tool execution detected",
  tags: ["security", "high"],
  data: { ruleId: "BB-042", severity: "high" },
});

const result = await mem.find({
  namespace: "axiom-workspace",
  text: "unrestricted tool",
  includeSnapshots: true, // read-only verified baseline items, source: "snapshot"
});
```

`remember` and `find` work with no node and no chain funds. `Log in` / `share`
and `publish` return durable jobs; without a funded node they are `blocked` with
`node_unavailable` or `funding_required`. A job is never `succeeded` without a
node UAL.

## MCP

```json
{
  "mcpServers": {
    "membridge": {
      "command": "C:\\Program Files\\membridge\\membridge-mcp.exe",
      "args": ["--base-url", "http://127.0.0.1:47192"]
    }
  }
}
```

The adapter exposes exactly `memory_remember`, `memory_find`, `memory_share`,
`memory_publish` and `memory_job`. See [MCP.md](MCP.md).

## Baseline rules

Ship or download a signed `.mbsnap` bundle. Apply it before rendering Axiom
rules:

```powershell
membridged snapshot apply --bundle rules.mbsnap --keys registry.json
membridged snapshot status
```

`find` then reports `rulesStatus: "fresh"` if the active manifest is unexpired.
`includeSnapshots: true` merges read-only records with `source: "snapshot"` and
namespace `verified-baseline`. Tampered, expired, unknown-key and rollback
bundles are rejected. See [PHASE_2_REPORT.md](PHASE_2_REPORT.md).

## Packaging

The Windows release zip includes the daemon, MCP adapter, signing CLI, compiled
TypeScript SDK, docs, `SHA256SUMS.txt` and `update-manifest.json`. Verify the
manifest signature and file hashes before installing an update. See
[RELEASE.md](RELEASE.md).

## Security boundaries

- Loopback only; exact Host and bearer token on every route.
- Any request with an `Origin` header is rejected, including `Origin: null` /
  `file://`. Call the daemon from the main process, not the renderer.
- `published` never means public; Context Graph policy controls access.
- Node tokens, curator keys and recovery artifacts stay outside the renderer.
