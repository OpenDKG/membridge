# SignPath Foundation application

Use this after the repository is public. Do not submit while it is private.

## Links

| Field | Value |
|---|---|
| Project | membridge |
| Repository | <https://github.com/OpenDKG/membridge> |
| License | MIT, OSI-approved, no dual licensing |
| Download / releases | <https://github.com/OpenDKG/membridge/releases> |
| Current release | `v0.1.0-demo` pre-release, unsigned |
| CI | <https://github.com/OpenDKG/membridge/actions/workflows/ci.yml> |
| Release workflow | <https://github.com/OpenDKG/membridge/actions/workflows/release.yml> |
| Code signing policy | <https://github.com/OpenDKG/membridge/blob/main/docs/CODE_SIGNING.md> |
| Verification guide | <https://github.com/OpenDKG/membridge/blob/main/docs/VERIFYING_RELEASES.md> |
| Install guide | <https://github.com/OpenDKG/membridge/blob/main/docs/INSTALL.md> |
| Security policy | <https://github.com/OpenDKG/membridge/blob/main/SECURITY.md> |

## Short description

membridge is a local-first encrypted memory daemon and a five-call HTTP/MCP
bridge for OriginTrail DKG V10. Desktop applications and AI agents use it to
remember and find data offline, then explicitly share or publish selected
memories to a DKG node. It runs on Windows with an encrypted SQLite store, a
loopback-only authenticated API, a durable outbox, signed snapshots and
TypeScript/Python SDKs. It is an independent client and is not affiliated with
OriginTrail.

## Longer description

membridge gives small desktop apps and agent tools a stable memory API without
embedding a full DKG node or learning its complete tool surface. Local memories
stay encrypted on disk and only leave the machine after an explicit `share` or
`publish` request. The daemon binds to `127.0.0.1`, requires a per-session
bearer token, an exact Host header and rejects arbitrary browser origins.

The project includes:

- an encrypted local store with FTS5 search and RFC 8785 content hashes;
- `remember`, `find`, `share`, `publish` and job-status calls;
- a durable outbox with step-level resume and duplicate prevention;
- Ed25519-signed baseline and delta snapshots with anti-rollback and expiry;
- a TypeScript SDK, a dependency-free Python SDK and a five-tool MCP adapter;
- client-side EIP-712 signing with verified V10 `AuthorAttestation` parity;
- Windows zip and per-machine MSI packaging;
- live publish evidence against a real DKG V10.1.3 node on Base Sepolia.

The project is early-stage open source. The current `v0.1.0-demo` release is an
unsigned pre-release; the first stable release will use a higher numeric MSI
version so it upgrades the demo cleanly.

## What would be signed

- `membridged.exe`
- `membridge-mcp.exe`
- `membridge-sign.exe`
- `membridge-<version>-win-x64.msi`, built from the signed executables

`SHA256SUMS.txt` and `update-manifest.json` are regenerated from the signed files
after signing.

## Build and release process

- GitHub Actions on GitHub-hosted `windows-latest`, `ubuntu-latest` and hosted
  Node runners; no self-hosted runners.
- `ci.yml` runs `cargo fmt`, `clippy`, `cargo test`, the TypeScript SDK, MCP,
  worker, snapshot and Python tests, and the Gate 0.2 spike.
- `release.yml` runs `scripts/verify.ps1`, builds the zip with
  `scripts/package.ps1`, builds the MSI with `scripts/msi.ps1`, uploads the
  unsigned artifact, and creates a GitHub release on `v*` tags.
- SignPath receives an unsigned artifact that was uploaded by the workflow
  itself, so the connector can verify the repository, commit, ref and runner.
- The planned signing flow is: sign the three executables, build the MSI from
  the signed executables, sign the MSI, then regenerate the checksums and
  update manifest. Every release needs manual approval.

## Team and roles

- Committers and reviewers: [OpenDKG members](https://github.com/orgs/OpenDKG/people)
- Approvers: [OpenDKG owners](https://github.com/orgs/OpenDKG/people?query=role%3Aowner)

MFA is enabled on GitHub and will be enabled on the SignPath account. The
maintainer approves every signing request.

## Privacy statement

membridge sends no telemetry. It contacts the loopback daemon, the DKG node URL
the user configures when invoking `share` or `publish`, and any snapshot or
update source the user explicitly configures. It does not transfer information
to other networked systems unless specifically requested by the user or the
person installing or operating it.

## Suggested answers

**What does the project do?**
Local-first encrypted memory for desktop apps and AI agents, with an optional
bridge to OriginTrail DKG V10.

**Who uses it?**
Developers building desktop assistants, agent tools and applications that need
private local memory and an explicit publish step.

**Is it commercial?**
No. MIT license, no paid tiers, no dual licensing, no proprietary components.

**Is it released?**
Yes: `v0.1.0-demo` pre-release with zip, MSI, SHA256SUMS and an update manifest.
A stable release will follow before the first signing request if required.

**Why does it need signing?**
Windows shows "Unknown publisher" for the unsigned demo. Signing lets users
verify the publisher and the build origin while the project builds adoption.

**Does it contain malware or security-bypass tools?**
No. It is a local memory daemon with an authenticated loopback API. It does not
scan, exploit or modify other software.

**How are builds verified?**
Public GitHub Actions workflows and scripts, SHA256SUMS, an optionally
Ed25519-signed update manifest, and GitHub build provenance attestations once
the repository is public.

**What is the update mechanism?**
There is no auto-updater. Releases ship a zip/MSI, checksums and an update
manifest; a host application may consume the manifest.

## Before submitting

- [ ] Repository is public and the policy/verification links return 200.
- [ ] MFA is enabled on GitHub.
- [ ] The demo release is visible and its assets download.
- [ ] CI is green on `main`.
- [ ] The team roles in `docs/CODE_SIGNING.md` are accurate.
- [ ] If a stable release is required, publish one with a higher MSI numeric
      version than the demo (for example `0.1.1`).
- [ ] Submit at <https://signpath.org/apply.html>.

SignPath acceptance is discretionary, especially for executables with limited
public adoption. If declined, keep publishing releases and reapply once the
project has visible users; do not change the license or invent adoption.
