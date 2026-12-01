# Autonomous continuation runbook

This runbook is for scheduled or unattended membridge work sessions.

**Scope decision:** [ADR 0001](adr/0001-local-first-v1.md) authorizes v1.0
local-first development without a funded DKG node. Live publish remains an
open integration gate, but it no longer blocks local daemon, SDK or MCP work.

## Current state

- Phase 0, Gate 0.1 is **OPEN/PARTIAL** — live publish is not verified.
- Phase 0, Gate 0.2 is **PASS**.
- v1.0 local-first implementation may proceed on `main`.
- Blocker issue: `OpenDKG/membridge#5` (only for the live-publish claim).
- Repository: `D:\Websites\Software\DKG Edge Lite`, branch `main`.

Read before acting:

1. `docs/adr/0001-local-first-v1.md`
2. `docs/PHASE_0_REPORT.md`
3. `docs/DKG_V10_COMPAT.md`
4. `docs/handoffs/handoff-v2.1.md` (sections 3, 4, 6, 7)

## Hard rules

1. **Never fake Gate 0.1.** A publish claim requires a real UAL and txHash from
   a live node. `share`/`publish` may queue and report `node_unavailable` or
   `funding_required`; that is not a pass.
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

### 2. Optionally check live-publish readiness

```powershell
$env:DKG_TOKEN_FILE = 'C:\Users\llm\AppData\Local\org.origintrail.dkgmini\dkg-node-home\auth.token'
node scripts/gate01-check.mjs
```

This is informational for the live gate. It never prints the token.

- If `funded` is true, you may run
  `node tests/conformance/run.mjs --attempt-publish`. If it returns a real
  UAL/txHash, update the evidence docs and close issue #5.
- If `funded` is false or the node is unreachable, **continue local-first work**
  instead of stopping. Do not create throwaway Knowledge Assets just to test.

### 3. Continue the local-first implementation

Current priority order:

1. **Production store** — schema migrations, `memories`, `memories_fts`,
   `outbox_jobs`, `audit_events`, snapshot tables; DPAPI key bootstrap; RFC 8785
   JCS content hashes; safe FTS5 search.
2. **Daemon HTTP** — bind `127.0.0.1`, per-session bearer token with a
   current-user-only DACL, exact Host check, Origin policy, `/v1/remember`,
   `/v1/find`, `/v1/share`, `/v1/publish`, `/v1/jobs/{id}`.
3. **Outbox** — frozen JSON-LD payload at enqueue, step-level state machine,
   durable `node_unavailable` / `funding_required` states, no duplicate KA on
   resume.
4. **Manual export** — JSON-LD / N-Quads without a node.
5. **TypeScript SDK** — real `fetch` implementation for the five calls.
6. **MCP stdio adapter** — exactly five tools, no DKG tool mirroring.
7. **Tests** — store, auth/Host/Origin, FTS escaping, HTTP contract, SDK.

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

- Gate 0.1 state (`OPEN` / `PASS`) and the reason;
- what changed (files, commits) or `no changes`;
- any blocker that needs the user;
- the next scheduled action.

Never include a token, key or private wallet material in the report.
