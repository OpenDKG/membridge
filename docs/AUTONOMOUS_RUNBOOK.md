# Autonomous continuation runbook

This runbook is for scheduled or unattended membridge work sessions. It is
deliberately strict: the project has a hard gate and an external funding
dependency, so an unattended run must stop rather than improvise.

## Current state

- Phase 0, Gate 0.1 is **PARTIAL**.
- Phase 0, Gate 0.2 is **PASS**.
- Phase 1 production code is not allowed until Gate 0.1 is PASS.
- Blocker issue: `OpenDKG/membridge#5`.
- Repository: `D:\Websites\Software\DKG Edge Lite`, branch `main`.

Read before acting:

1. `docs/PHASE_0_REPORT.md`
2. `docs/DKG_V10_COMPAT.md`
3. `docs/handoffs/handoff-v2.1.md`

## Hard rules

1. **Never fake a gate.** A publish response with a UAL and transaction hash
   is required for Gate 0.1 PASS. A skipped or blocked check is not a pass.
2. **Do not start Phase 1 while Gate 0.1 is PARTIAL.** You may improve Phase 0
   tests, docs and evidence, but not production daemon code.
3. **Never print or commit a token, DPAPI blob, database key, wallet key or
   seed phrase.** The node token is read from a local file and used in memory.
4. **Commit as `a-51-50`.** Keep commits small and push to `origin/main`.
5. **Run the repo checks before reporting.** `scripts/verify.ps1` is the local
   reference; at minimum run `cargo fmt --check`, `cargo clippy`, `cargo test`
   and `node --check` for touched scripts.
6. **If a decision or credential is missing, stop.** Write a concise status in
   the session; do not invent configuration, wallet keys or a node URL.

## Each scheduled run

### 1. Synchronize

```powershell
Set-Location 'D:\Websites\Software\DKG Edge Lite'
git pull --ff-only
git status --short
```

If the tree is dirty from a previous run, inspect the diff and finish or revert
it deliberately. Do not discard user work.

### 2. Check Gate 0.1 readiness

```powershell
$env:DKG_TOKEN_FILE = 'C:\Users\llm\AppData\Local\org.origintrail.dkgmini\dkg-node-home\auth.token'
node scripts/gate01-check.mjs
```

The script prints JSON and never prints the token. It reports:

- node reachable/version
- wallet ETH and TRAC totals
- `funded: true | false`

If `funded` is false or the node is unreachable:

- print a one-line status (`Gate 0.1 blocked: funds` or `node unreachable`);
- **stop the run**;
- do not create a Knowledge Asset, do not commit, do not start Phase 1.

### 3. If funded, attempt the live publish

```powershell
node tests/conformance/run.mjs --attempt-publish
```

Read `tests/conformance/results/latest.json`.

- If verdict is `PASS` and the publish check has a non-empty `ual` and
  `txHash`:
  1. Update `docs/PHASE_0_REPORT.md` and `docs/DKG_V10_COMPAT.md` with the
     exact UAL, tx hash, node version and date.
  2. Commit and push.
  3. Close issue #5 with a comment containing the evidence.
  4. Start Phase 1 only now.
- If publish is still blocked:
  - record the exact HTTP status and error text in the session;
  - if the error is the `eth_getLogs` scan budget, stop and report that the
    node needs a pre-registered CG or a larger scan budget;
  - do not start Phase 1.

### 4. Phase 1 after a real PASS

Follow handoff v2.1 section 6. First order of work:

1. daemon config and lifecycle CLI
2. schema migrations + production tables
3. encrypted SQLite open path and DPAPI keystore integration
4. loopback HTTP server with Host/bearer/Origin checks
5. manual JSON-LD / N-Quads export
6. unit and integration tests for each boundary

For every change: edit, test, `cargo fmt`, `cargo clippy`, commit, push. Update
`docs/PHASE_1_REPORT.md` as phases complete. Do not claim Phase 1 complete
without a green local verification run.

## End-of-run report

End with a short status containing:

- Gate 0.1 state (`PARTIAL` / `PASS`) and the reason;
- what changed (files, commits) or `no changes`;
- any blocker that needs the user;
- the next scheduled action.

Never include a token, key or private wallet material in the report.
