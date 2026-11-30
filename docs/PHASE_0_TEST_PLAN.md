# Phase 0 verification plan

This is the checklist for turning Gate 0.1 from PARTIAL to PASS and for
re-running Gate 0.2 on a clean machine. It is a Phase 0 document; it does not
authorize Phase 1 implementation.

## Gate 0.1 — remaining live checks

Prerequisite: a funded DKG V10.1.3 node with a registered target context graph
and a token that can write to it.

| ID | Case | Action | Pass condition |
|---|---|---|---|
| 0.1.1 | Publish happy path | `node tests/conformance/run.mjs --attempt-publish` | `200` with a non-empty `ual` and `txHash`; report verdict becomes PASS |
| 0.1.2 | Publish duplicate | Submit the same publish again for the same KA | `409 PUBLISH_NOT_FULL_SHARE` or `PUBLISH_INTENT_STALE`; no second mint |
| 0.1.3 | Insufficient TRAC | Point at a funded-for-gas but TRAC-empty wallet, publish | Structured `402`/`500` with a funds reason; job not marked succeeded |
| 0.1.4 | Node offline before enqueue | Stop the node, enqueue share/publish | Job stays queued with `node_unavailable`; no local data loss |
| 0.1.5 | Node offline mid-publish | Kill the node after `create`/`write`, restart, resume | No duplicate KA; remote handle reused from the outbox |
| 0.1.6 | Daemon kill mid-publish | Kill `membridged` after each stage, restart | Outbox resumes from the last persisted `remote_stage` |
| 0.1.7 | Policy guard mismatch | Share with `expectedAccessPolicy:"public"` against a private CG | Abort before enqueue; no node write |
| 0.1.8 | Policy guard match | Share with `expectedAccessPolicy:"private"` | Proceeds |
| 0.1.9 | Duplicate share | Re-share the same sealed KA | Idempotent or structured conflict; no duplicate SWM asset |
| 0.1.10 | Bare vs full URI | Use both bare `contextGraphId` and `did:dkg:context-graph:<id>` | Both resolve to the same CG; no shadow graph |

Outbox items 0.1.4–0.1.6 are Phase 3 implementation tests, but Gate 0.1 must
record their expected contract before Phase 1 starts.

## Gate 0.2 — clean-machine re-run

| ID | Case | Action | Pass condition |
|---|---|---|---|
| 0.2.1 | Clean MSVC build | Fresh clone, `cargo build --release` | No OpenSSL/Perl/NASM/manual env setup |
| 0.2.2 | Release spike | `cargo run --release --bin gate02` | 20/20 checks, binary size logged |
| 0.2.3 | Wrong key | Reopen with a different 32-byte key | Fails closed, no plaintext access |
| 0.2.4 | Header scan | Read the DB file header | Not `SQLite format 3`; no known title in ciphertext |
| 0.2.5 | FTS fuzz | Run the built-in fixed + 256 random inputs | Zero MATCH errors |
| 0.2.6 | WAL behavior | Verify `-wal` while open; reopen after close | WAL present, data intact |
| 0.2.7 | DPAPI user scope | Copy DB + key file to another Windows account | Key unwrap fails; DB unreadable |
| 0.2.8 | Binary size | Record `gate02.exe` size | Logged, no artificial cap |

## Evidence to attach

- `tests/conformance/results/latest.json` and `.md`
- `artifacts/gate02/gate02-report.json` and `.md`
- `cargo --version`, `rustc -Vv`, `node --version`, Windows build number
- The node `/api/status` snapshot (without token)

Do not paste a bearer token, database key, wallet private key or seed phrase
into an issue, commit or report.
