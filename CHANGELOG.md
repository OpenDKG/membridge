# Changelog

## 0.1.0-demo — 2026-12-01

First demo pre-release. The Windows binaries are **unsigned**; verify
`SHA256SUMS.txt` and the update manifest before running them. See
[docs/VERIFYING_RELEASES.md](docs/VERIFYING_RELEASES.md).

- Encrypted local store, RFC 8785 content hashes and `remember`/`find`.
- Loopback HTTP daemon with bearer-token, Host and Origin checks.
- Durable outbox worker with step-level resume and duplicate prevention.
- Offline JSON-LD and N-Quads export.
- TypeScript SDK, Python SDK and the five-tool MCP stdio adapter.
- Ed25519-signed baseline snapshots and signed delta snapshots with
  anti-rollback, expiry and atomic apply.
- Client-side EIP-712 signing with V10 `AuthorAttestation` parity.
- Linux Secret Service and Argon2id passphrase key backends.
- `membridged doctor` and encrypted online backup.
- Windows zip and per-machine MSI packaging, with GitHub build provenance
  enabled once the repository is public.
