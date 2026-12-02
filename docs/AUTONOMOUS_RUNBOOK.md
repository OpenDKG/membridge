# Autonomous continuation runbook

This runbook is for scheduled or unattended membridge work sessions.

**Scope decision:** [ADR 0001](adr/0001-local-first-v1.md) authorizes v1.0
local-first development without a funded DKG node. Live publish is also
verified, so both Phase 0 gates are green.

## Current state

- Phase 0, Gate 0.1 is **PASS** — UAL `.../40`, duplicate publish rejected.
- Phase 0, Gate 0.2 is **PASS**.
- v1.0 local-first implementation may proceed on `main`.
- Phase 1 acceptance is green: store, daemon, outbox worker, SDK, export, MCP,
  key recovery and cold-start budget. A live publish through `membridged`
  succeeded with UAL `.../41`.
- Phase 2 core is implemented: signed gzip snapshots, pinned key registry,
  key rotation/revocation, anti-rollback, expiry freshness, atomic apply and
  `/v1/snapshots/active` plus merged `find`.
- Live crash audit passed: kill at `shared`, restart, same asset/UAL `.../42`.
- Windows packaging: `scripts/package.ps1`, `scripts/install.ps1` and
  `.github/workflows/release.yml` produce a zip, SHA256SUMS, an optionally
  Ed25519-signed update manifest and optional Authenticode signing.
  `scripts/msi.ps1` builds a per-machine MSI from the staged folder with WiX 3
  and verifies its `ProductName`/`ProductVersion`.
- `v0.1.0-demo` is published as an unsigned pre-release with zip, MSI,
  SHA256SUMS and the update manifest; the MSI product name is
  `membridge (demo)` and the release notes warn that it is unsigned.
- SignPath Foundation policy and release-verification docs are prepared. The
  application waits for a public repository, MFA and a published release.
- Secret scan of 107 commits found no sensitive files or high-confidence token
  patterns; the repeatable pre-public checks are in
  [PUBLISHING_CHECKLIST.md](PUBLISHING_CHECKLIST.md).
- Python SDK v1.1 slice landed under `sdks/py` with dependency-free HTTP calls
  and integration tests.
- Signed delta snapshots landed: signed `kind: delta` + `baseVersion`, atomic
  upsert/delete application and stale-base rejection.
- Client-side EIP-712 `AuthorAttestation` typed-data parity, direct finalize
  signing, public RDFC-1.0 blank-node Merkle parity, private-partition
  skolemization and public/private commitment composition are implemented.
- Linux build/test CI, Argon2id passphrase fallback and Secret Service keyring
  backend landed; CI smoke covers both backends (Secret Service via
  `dbus-run-session` + `gnome-keyring`).
- Issue `OpenDKG/membridge#5` is resolved and closed.
- Repository: `D:\Websites\Software\DKG Edge Lite`, branch `main`.

Read before acting:

1. `docs/adr/0001-local-first-v1.md`
2. `docs/PHASE_0_REPORT.md`
3. `docs/DKG_V10_COMPAT.md`
4. `docs/handoffs/handoff-v2.1.md` (sections 3, 4, 6, 7)

## Hard rules

1. **Never fake Gate 0.1.** The gate is PASS with a real UAL/txHash on record.
   A later `share`/`publish` that queues or reports `node_unavailable` /
   `funding_required` is not a new pass and must not be reported as one.
2. **Local-first work is allowed.** Build `remember`, `find`, baseline reads,
   export, encrypted storage, auth, SDK and MCP without a node.
3. **Never print or commit a token, DPAPI blob, database key, wallet key or
   seed phrase.** The node token is read from a local file and used in memory.
4. **Commit as `a-51-50`.** Keep commits small and push to `origin/main`.
5. **Run the repo checks before reporting.** At minimum: `cargo fmt --check`,
   `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test
   --workspace`, `cargo build --release --workspace`, and `node --check` for
   touched scripts. Run `scripts/verify.ps1` for the full local suite.
6. **If a decision or credential is missing, stop.** Write a concise status in
   the session; do not invent configuration, wallet keys or a node URL.
7. **Do not add a paid/chain dependency to local startup.** A missing or
   unfunded DKG node must leave `remember`/`find` fully usable.

## Each scheduled run

### 1. Synchronize

```powershell
Set-Location 'D:\Websites\Software\DKG Edge Lite'
git pull --ff-only
git status --short
```

If the tree is dirty from a previous run, inspect the diff and finish or revert
it deliberately. Do not discard user work.

### 2. Optional live health check

```powershell
$env:DKG_TOKEN_FILE = 'C:\Users\llm\AppData\Local\org.origintrail.dkgmini\dkg-node-home\auth.token'
node scripts/gate01-check.mjs
```

This is informational and never prints the token. The live publish was already
verified with UAL `.../40`; do **not** run `--attempt-publish` on every schedule
and do not mint throwaway assets. Run the live conformance only when a change
touches the publish/outbox boundary and the node has funds.

If the node is unfunded or unreachable, continue local-first work instead of
stopping.

### 3. Continue the local-first implementation

Landed in Phase 1 so far:

- encrypted store migrations, memories/FTS5, outbox and audit tables
- DPAPI key bootstrap, RFC 8785 content hashes
- loopback daemon with the five HTTP calls and raw boundary tests
- durable outbox worker with step-level resume and duplicate prevention
- `expectedAccessPolicy` pre-flight on enqueue and in the worker
- offline JSON-LD / N-Quads export
- real TypeScript SDK, five-tool MCP stdio adapter and worker tests

Next priority order:

1. **SignPath Foundation application** — make the repository public, enable
   MFA, create a release, and apply with [CODE_SIGNING.md](CODE_SIGNING.md).
   The free certificate is issued to SignPath Foundation; a paid OV/EV
   certificate is the fallback if the application is declined.
2. **Remaining v1.1 deferrals** — live private-quad publish evidence. The
   installed v10.1.3 daemon only accepts `privateQuads` on `POST /api/update`;
   the create/write/finalize/share/publish flow accepts public `quads` only.

Acceptance for the local-first slice:

- daemon starts on a clean Windows machine with no node and no chain funds;
- `remember` and `find` work end-to-end through the TS SDK;
- `share`/`publish` enqueue durably and return a structured, non-success state;
- bad bearer token, bad Host and unauthorized browser Origin are rejected;
- the full local test suite passes.

### 4. Commit and report

For every meaningful change: edit, test, `cargo fmt`, `cargo clippy`, commit,
push. Update `docs/PHASE_1_REPORT.md` as milestones complete. Do not claim a
phase complete without a green local verification run.

## End-of-run report

End with a short status containing:

- Gate 0.1 state (`PASS`; include the UAL only when a new live run happened);
- what changed (files, commits) or `no changes`;
- any blocker that needs the user;
- the next scheduled action.

Never include a token, key or private wallet material in the report.
