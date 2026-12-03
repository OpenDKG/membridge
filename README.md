# membridge

Local-first encrypted memory daemon and 5-call bridge for OriginTrail DKG V10.

**Website:** <https://opendkg.org/membridge/>

`membridge` gives desktop applications and AI agents a small, stable, encrypted
memory API without requiring them to embed a full OriginTrail DKG V10 node,
Node.js runtime, or Oxigraph/RocksDB store. Local memory stays encrypted on disk
(Windows DPAPI or Linux Secret Service / Argon2id) and only leaves the machine
after an explicit `share` or `publish` request.

## How it works

```text
  [Desktop App (Electron / .NET / Tauri)]   [Claude Code / Cursor]   [TS / Python App]
                     |                                |                      |
                     |                       (MCP stdio — 5 tools)           |
                     |                                v                      |
                     |                         [membridge-mcp]               |
                     |                                |                      |
                     +--------------------------------+----------------------+
                                                      |
                        127.0.0.1 Loopback HTTP (per-session Bearer Token)
                        Exact Host validation + Origin allowlist
                                                      v
          +-------------------------------------------------------------------+
          |                    membridged (Single Rust Daemon)                |
          |  - Sole owner of encrypted SQLite3MC DB (WAL + FTS5 + Migrations) |
          |  - Ed25519 Signed Baseline & Delta Snapshot Verifier              |
          |  - Step-Resumable Outbox (create->write->finalize->share->publish)|
          |  - Configurable --data-dir (off C:) + prune/VACUUM maintenance    |
          +------------------------+---------------------------------+--------+
                                   |                                 |
                   (HTTPS Pull)    |                                 | (Explicit Opt-In)
                                   v                                 v
            [Static Signed .mbsnap CDN]                 [BYO DKG V10 Node / Remote Relay]
            (0s local read, anti-rollback)              (Local 127.0.0.1:9200 or HTTPS)
```

- **0-second local reads:** Verified baseline and delta rules ship as Ed25519-signed
  `.mbsnap` bundles and load offline in `<500ms` with zero DKG sync.
- **Zero local RDF/RocksDB bloat:** Desktop users never replicate global paranets
  on their laptop. High-frequency local events stay in encrypted SQLite with
  explicit `membridged prune` retention and `VACUUM`.
- **Optional DKG V10 uplift:** `share` (off-chain SWM, free) and `publish`
  (on-chain VM, returns node UAL) run through a crash-safe resumable outbox
  against a local or remote BYO DKG V10 node (`v10.1.3`).

## Status

Phase 1 acceptance is green: encrypted store migrations, DPAPI key bootstrap
and recovery, RFC 8785 content hashes, `remember`/`find`, the loopback HTTP
daemon, the durable outbox worker, offline export, the real TypeScript SDK and
the five-tool MCP stdio adapter. The daemon works without a funded DKG node;
with a funded `http://` or verified `https://` node, the worker executes the
verified publish sequence and only reports the UAL returned by the node. A live
publish through `membridged` succeeded on Base Sepolia with UAL `.../41`; a
kill/restart mid-publish resumed to UAL `.../42` with one asset.

Phase 2 core is implemented: Ed25519-signed, gzip-compressed baseline snapshots
with a pinned key registry, key rotation/revocation, anti-rollback, expiry
freshness, atomic apply, an offline `/v1/snapshots/active` read path and
`find({includeSnapshots: true})` merge of read-only `source: "snapshot"` records.

A dependency-free Python SDK is available under
[`sdks/py`](sdks/py/README.md). Signed delta snapshots, a Linux Argon2id
passphrase key fallback, and client-side EIP-712 signing with verified V10
`AuthorAttestation` typed-data parity, direct finalize signing, V10 public
RDFC-1.0 blank-node canonicalization, private-partition skolemization and
public/private commitment composition are implemented. Linux Secret Service
keyring support is implemented with the Argon2id passphrase fallback; live
private-quad publish evidence remains v1.1 work.

| Gate | Status |
|---|---|
| 0.1 — live DKG V10.1.3 contract | PASS: off-chain lifecycle, live VM publish (`.../40`), duplicate publish rejection |
| 0.2 — Windows encrypted SQLite/FTS5/DPAPI | PASS: 20/20 checks |

The owner approved local-first v1.0 in
[ADR 0001](docs/adr/0001-local-first-v1.md). `share`/`publish` persist durable
jobs. Without a funded node they report `node_unavailable` / `funding_required`;
with one, the worker executes them and never claims success without a UAL.

See [docs/PHASE_0_REPORT.md](docs/PHASE_0_REPORT.md) for gate evidence,
[docs/PHASE_1_REPORT.md](docs/PHASE_1_REPORT.md) for the current implementation
and [docs/DKG_V10_COMPAT.md](docs/DKG_V10_COMPAT.md) for the exact node contract.

## Scope (v1.0 MVP)

- Windows 11 (MSVC) Rust daemon, `membridged`
- Encrypted SQLite Working Memory (WAL + FTS5)
- Fully offline `remember` / `find` / export path
- Signed, read-only baseline snapshots with anti-rollback checks
- Resumable outbox: `create -> write -> finalize -> share -> publish`
- Optional BYO OriginTrail DKG V10 node; live publish requires node funds
- 5-call HTTP contract: `remember`, `find`, `share`, `publish`, `getJob`
- 5-tool MCP `stdio` adapter and thin TypeScript SDK

Deliberately deferred to v1.1: Secret Service keyring, V10 RDF/Merkle parity for
client signatures, publish relay, auto-updater. The Python SDK, signed delta
snapshots and Linux passphrase fallback v1.1 slices are implemented.

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Security and privacy model](docs/SECURITY.md)
- [Five-call contract](docs/API_CONTRACT.md)
- [MCP adapter](docs/MCP.md)
- [DKG V10 compatibility](docs/DKG_V10_COMPAT.md)
- [Phase 0 report](docs/PHASE_0_REPORT.md)
- [Phase 1 report](docs/PHASE_1_REPORT.md)
- [Phase 2 report](docs/PHASE_2_REPORT.md)
- [Windows release and packaging](docs/RELEASE.md)
- [Install the Windows demo](docs/INSTALL.md)
- [Publishing checklist](docs/PUBLISHING_CHECKLIST.md)
- [Changelog](CHANGELOG.md)
- [Code signing policy](docs/CODE_SIGNING.md)
- [SignPath application draft](docs/SIGNPATH_APPLICATION.md)
- [Verifying a release](docs/VERIFYING_RELEASES.md)
- [Axiom integration handoff](docs/AXIOM_INTEGRATION.md)
- [Client-side EIP-712 signing](docs/CLIENT_SIGNING.md)
- [Linux build and passphrase key](docs/LINUX.md)
- [Phase 0 verification plan](docs/PHASE_0_TEST_PLAN.md)

## Repository layout

```text
crates/
  membridged/       daemon
  membridge-mcp/    MCP stdio adapter
  membridge-sign/   snapshot signing CLI
sdks/
  ts/               thin TypeScript client
  py/               dependency-free Python client
tests/
  conformance/      live-node conformance suite
docs/               gates, compatibility, security and design notes
```

## Integrate into your application

### 1. Desktop & Electron apps (e.g. Axiom)

Start `membridged` as a managed child process from your app's main process with a
configurable `--data-dir` (can live off `C:`), then read the current-user-only
`session.token` file and talk to the loopback HTTP API:

```powershell
membridged.exe serve --data-dir "D:\AppData\membridge" --port 47192
```

For optional DKG V10 uplift (local or remote BYO node):

```powershell
membridged.exe serve `
  --data-dir "D:\AppData\membridge" `
  --port 47192 `
  --node-url "https://your-dkg-node.example" `
  --node-token-file "D:\AppData\dkg-node.token"
```

### 2. TypeScript / Node.js thin client (`membridge-client`)

Zero native addons — pure `fetch` over loopback HTTP:

```ts
import { readFileSync } from "node:fs";
import { createMembridgeClient } from "membridge-client";

const token = readFileSync("D:\\AppData\\membridge\\session.token", "utf8").trim();
const mem = createMembridgeClient({ baseUrl: "http://127.0.0.1:47192", token });

// 1. Local encrypted write (offline, <10ms)
const item = await mem.remember({
  namespace: "my-app",
  type: "finding",
  title: "Unrestricted tool execution detected",
  tags: ["security", "high"],
  data: { ruleId: "BB-042", severity: "high" },
});

// 2. Parameterized SQLite + escaped FTS5 search (+ optional signed baseline rules)
const found = await mem.find({
  namespace: "my-app",
  text: "unrestricted tool",
  includeSnapshots: true,
  limit: 20,
});

// 3. Optional WM -> SWM share (free on DKG V10, bare Context Graph ID)
const shared = await mem.share(item.id, {
  contextGraphId: "team-workspace",
  expectedAccessPolicy: "private",
});

// 4. Optional SWM -> VM on-chain publish (async, returns real UAL via getJob)
const pub = await mem.publish(item.id, {
  contextGraphId: "team-workspace",
  expectedAccessPolicy: "private",
  options: { publishEpochs: 2 },
});

// 5. Poll durable outbox job state
const job = await mem.getJob(pub.jobId);
```

### 3. Python thin client (`sdks/py`)

Zero external dependencies (Python standard library only):

```python
from pathlib import Path
from membridge_client import MembridgeClient

token = Path(r"D:\AppData\membridge\session.token").read_text(encoding="utf-8").strip()
client = MembridgeClient(base_url="http://127.0.0.1:47192", token=token)

item = client.remember(
    namespace="my-app",
    memory_type="note",
    title="Release audit note",
    tags=["audit"],
    data={"status": "verified"},
)
results = client.find(namespace="my-app", text="audit", include_snapshots=True)
```

### 4. MCP stdio adapter for Claude Code & Cursor (`membridge-mcp`)

Exposes exactly 5 tools (`memory_remember`, `memory_find`, `memory_share`,
`memory_publish`, `memory_job`) so multiple AI hosts and your desktop app share
one encrypted daemon without SQLite lock errors:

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

### 5. Signed snapshots & disk retention (`snapshot pull` + `prune`)

Pull signed full or delta baseline bundles over HTTPS (enforces 8 MiB compressed
/ 32 MiB decompressed caps, Ed25519 signature verification, expiry, and
anti-rollback) and prune old audit history + compact SQLite:

```powershell
# Download, verify, and atomically apply a signed baseline or delta bundle
membridged.exe snapshot pull --url "https://rules.example/baseline.mbsnap" --keys "registry.json" --data-dir "D:\AppData\membridge"

# Prune audit events & terminal jobs older than 30 days, checkpoint WAL, and VACUUM
membridged.exe prune --data-dir "D:\AppData\membridge" --retain-days 30
```

## Run locally

```powershell
cargo build --release --bin membridged
target\release\membridged.exe serve --data-dir "$env:LOCALAPPDATA\membridge"
```

The daemon prints the data directory, database and token **file** paths, then
the loopback URL. It never prints the token. `share`/`publish` queue as
`node_unavailable` unless a node is configured with `--node-url`.

Offline export of a remembered item:

```powershell
target\release\membridged.exe export --id mb_01J... --format jsonld
target\release\membridged.exe export --id mb_01J... --format nquads
```

Explicit key recovery (store the artifact offline; it contains the database key):

```powershell
target\release\membridged.exe key-export-recovery --out D:\offline\membridge-recovery.key
target\release\membridged.exe key-restore-recovery --from D:\offline\membridge-recovery.key
```

Measure release startup to authenticated health and check local readiness:

```powershell
node scripts/cold-start.mjs 500
target\release\membridged.exe doctor --data-dir "$env:LOCALAPPDATA\membridge"
target\release\membridged.exe backup --data-dir "$env:LOCALAPPDATA\membridge" --out D:\backup\membridge.db
```

The backup is the encrypted database after a WAL checkpoint; the DPAPI key or
recovery artifact is still required to open it.

## Build

```powershell
cargo build --workspace
npm --prefix sdks/ts install
npm --prefix sdks/ts run build
npm --prefix sdks/ts run test:integration
npm --prefix sdks/ts run test:mcp
npm --prefix sdks/ts run test:worker
npm --prefix sdks/ts run test:snapshot
```

Python SDK tests:

```powershell
Push-Location sdks/py
$env:PYTHONPATH = 'src'
python -m unittest discover -s tests -v
Pop-Location
```

Windows release package:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package.ps1 -Version 0.1.0-demo
```

The package includes `SHA256SUMS.txt` and `update-manifest.json`; pass
`-ManifestKey` to sign the manifest. An optional per-machine MSI can be built
from the staged folder with `scripts/msi.ps1` and the WiX Toolset v3. See
[docs/RELEASE.md](docs/RELEASE.md).

Full local verification, including the Gate 0.2 spike:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/verify.ps1
```

## Demo builds

The first published builds are `0.1.0-demo` pre-releases. They are unsigned and
intended for evaluation; Windows may show "Unknown publisher". Verify the hashes
and provenance before running them, as described in
[docs/VERIFYING_RELEASES.md](docs/VERIFYING_RELEASES.md). Installation steps are
in [docs/INSTALL.md](docs/INSTALL.md). Production signing is pending the
SignPath Foundation application.

## Code signing policy

Free code signing provided by SignPath.io, certificate by SignPath Foundation.
Windows release artifacts are built on GitHub-hosted runners and signed through
SignPath after manual approval. The application is pending; until it is
accepted, releases are unsigned and `SHA256SUMS.txt` plus the Ed25519 update
manifest are the integrity baseline. See
[docs/CODE_SIGNING.md](docs/CODE_SIGNING.md) for the team roles, signing flow
and current status.

## Privacy

membridge is local-first and sends no telemetry. It contacts the loopback daemon,
the DKG node URL you configure when you invoke `share` or `publish`, and any
snapshot or update source you explicitly configure. It does not transfer
information to other networked systems unless you request it.

## Compatibility and naming

This project is an independent client for the OriginTrail DKG V10 public HTTP
API. It is not affiliated with or endorsed by OriginTrail. Package and binary
names intentionally avoid the `dkg` and `origintrail` namespaces.

## License

MIT — see [LICENSE](LICENSE).
