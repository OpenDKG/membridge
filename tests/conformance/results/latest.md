# Gate 0.1 conformance report

- Run: `mx4h714v-11lesz`
- Node: `10.1.3` (4e3c028a)
- Endpoint: `http://127.0.0.1:9200`
- Verdict: **PASS**
- Checks: 21 pass, 0 fail, 0 blocked, 2 skipped

| Check | Status | Detail |
|---|---|---|
| runner_start | pass | conformance run mx4h714v-11lesz against http://127.0.0.1:9200 |
| node_status_public | pass | public /api/status returned version 10.1.3 |
| node_version_pinned | pass | node version is the pinned v10.1.3 |
| auth_required | pass | unauthenticated identity request rejected with 401 |
| agent_identity | pass | token resolves to 0x3Af6b30B0e08b73aD605ff2842Ce60Ea673274b4 |
| context_graph_create | pass | reused existing membridge-conformance |
| context_graph_policy | pass | context graph policy is private |
| duplicate_context_graph | pass | duplicate create rejected with 409 |
| knowledge_asset_create | pass | created conformance-mx4h714v-11lesz |
| auth_reject_bad_request | pass | identity without credentials rejected with 401 |
| missing_context_graph_rejected | pass | unknown context graph rejected with 400 |
| knowledge_asset_write | pass | wrote two quads to WM |
| knowledge_asset_read_wm_quads | pass | read back 2 WM quads before share |
| knowledge_asset_finalize | pass | sealed with merkleRoot, authorAddress, eip712Digest |
| knowledge_asset_share | pass | shared the sealed assertion to SWM |
| knowledge_asset_history | pass | lifecycle state is promoted |
| query_shared_memory | pass | SPARQL returned 5 SWM bindings |
| private_content_api | skip | no per-asset private content route found on v10.1.3; CG-level policy remains authoritative |
| wallet_balances | pass | read 3 wallets |
| publish_live | pass | published to VM with UAL did:dkg:base:84532/0x3af6b30b0e08b73ad605ff2842ce60ea673274b4/40 |
| publish_duplicate | pass | repeat publish rejected with 409 (PUBLISH_NOT_FULL_SHARE) |
| node_offline_error | pass | unreachable node produces a transport error (TypeError) |
| retry_resume | skip | Outbox step resume is a membridge Phase 3 behavior; the live node route contract is documented and will be exercised once the outbox exists. |

## Evidence

