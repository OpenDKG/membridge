# membridge

Local-first encrypted memory daemon and 5-call bridge for OriginTrail DKG V10.

`membridge` gives desktop applications and AI agents a small, stable memory API
without requiring them to embed a full DKG node or learn its complete tool
surface. Local memory stays encrypted on disk and only leaves the machine after
an explicit `share` or `publish` request.

## Status

Phase 0 — conformance and storage spikes. The v1.0 production surface is not
implemented yet. See [docs/PHASE_0_REPORT.md](docs/PHASE_0_REPORT.md) for the
current gate results.

## Scope (v1.0 MVP)

- Windows 11 (MSVC) Rust daemon, `membridged`
- Encrypted SQLite Working Memory (WAL + FTS5)
- Signed, read-only baseline snapshots with anti-rollback checks
- Resumable outbox: `create -> write -> finalize -> share -> publish`
- BYO OriginTrail DKG V10 full node, node-signed custody
- 5-call HTTP contract: `remember`, `find`, `share`, `publish`, `getJob`
- 5-tool MCP `stdio` adapter and thin TypeScript SDK

Deliberately deferred to v1.1: Linux, Python SDK, delta snapshots, client-side
EIP-712 signing, publish relay, auto-updater.

## Repository layout

```text
crates/
  membridged/       daemon
  membridge-mcp/    MCP stdio adapter
  membridge-sign/   snapshot signing CLI
sdks/
  ts/               thin TypeScript client
tests/
  conformance/      live-node conformance suite
docs/               gates, compatibility, security and design notes
```

## Build

```powershell
cargo build --workspace
npm --prefix sdks/ts test
```

## Compatibility and naming

This project is an independent client for the OriginTrail DKG V10 public HTTP
API. It is not affiliated with or endorsed by OriginTrail. Package and binary
names intentionally avoid the `dkg` and `origintrail` namespaces.

## License

MIT — see [LICENSE](LICENSE).
