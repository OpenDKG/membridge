# DKG V10 compatibility report

**Gate:** 0.1 live conformance
**Status:** PASS — off-chain lifecycle and live VM publish verified on Base Sepolia
**Node:** OriginTrail DKG `10.1.3`, commit `4e3c028a`, role `edge`, Base Sepolia testnet
**Endpoint:** `http://127.0.0.1:9200`
**Agent:** `0x3Af6b30B0e08b73aD605ff2842Ce60Ea673274b4`
**Evidence:** [`tests/conformance/results/latest.json`](../tests/conformance/results/latest.json)

The suite is real-node only. It does not mock the node and does not start or
stop it. Re-run with:

```powershell
$env:DKG_TOKEN_FILE = "$env:LOCALAPPDATA\org.origintrail.dkgmini\dkg-node-home\auth.token"
node scripts/gate01-check.mjs
node tests/conformance/run.mjs --attempt-publish
```

`--attempt-publish` mints a test Knowledge Asset and spends Base Sepolia gas
and test TRAC. Omit it for an off-chain-only run.

## Summary

| Area | Result |
|---|---|
| Public status and pinned version | PASS |
| Token auth and identity resolution | PASS |
| Private context graph creation and duplicate handling | PASS |
| Knowledge Asset create → write → read → finalize → share | PASS |
| SWM lifecycle and SPARQL read-back | PASS |
| Context Graph policy inspection | PASS |
| On-chain Context Graph registration | PASS — `POST /api/context-graph/register` returned `onChainId: 1288` |
| Live VM publish | PASS — UAL `did:dkg:base:84532/0x3af6.../40` |
| Duplicate publish rejection | PASS — `409 PUBLISH_NOT_FULL_SHARE` |
| Per-asset private content API | Not present on v10.1.3 |
| Outbox retry/resume | Deferred to Phase 3 (client behavior) |

## Verified HTTP contract

All write routes below accepted the **bare** `contextGraphId`
(`membridge-conformance`), not a full DID URI. The node also documents full
`did:dkg:context-graph:<id>` URIs; membridge should keep bare IDs at the SDK
boundary and only expand when a route requires it.

| Step | Route | Request body | Observed result |
|---|---|---|---|
| Status | `GET /api/status` (public) | — | `200`; version `10.1.3` |
| Identity | `GET /api/agent/identity` | — | `200`; `agentAddress`, `agentDid`, `peerId`, `nodeIdentityId` |
| Create CG | `POST /api/context-graph/create` | `{id,name,accessPolicy:1}` | `200`; `{created,uri}` |
| Duplicate CG | same | same | `409`; `{error:"Context graph ... already exists"}` |
| Register CG | `POST /api/context-graph/register` | `{id,accessPolicy:1}` | `200`; `{registered:"membridge-conformance",onChainId:"1288",hint:"..."}` |
| Create KA | `POST /api/knowledge-assets` | `{contextGraphId,name}` | `201`; `{name,assertionUri,alreadyExists:false,status:"draft-open"}` |
| Write | `POST /api/knowledge-assets/{name}/wm/write` | `{contextGraphId,quads:[{subject,predicate,object}]}` | `200`; `{written:2}` |
| Read WM | `GET /api/knowledge-assets/{name}/wm/quads?contextGraphId=...` | — | `200`; `{quads:[...],count:2}` before share |
| Finalize | `POST /api/knowledge-assets/{name}/wm/finalize` | `{contextGraphId}` | `200`; `merkleRoot`, `authorAddress`, `schemeVersion`, `chainId`, `eip712Digest`, `kaUal`, `assertionVersion` |
| Share | `POST /api/knowledge-assets/{name}/swm/share` | `{contextGraphId,entities:"all"}` | `200`; lifecycle moves to `promoted` |
| History | `GET /api/knowledge-assets/{name}?contextGraphId=...` | — | `200`; `state:"promoted"`, `memoryLayer:"SWM"`, `status:"swm-shared"` |
| Query SWM | `POST /api/query` | `{sparql,contextGraphId,view:"shared-working-memory"}` | `200`; `{result:{type:"bindings",bindings:[...]},semantics:"per-asset",phases:{...}}` |
| Balances | `GET /api/wallets/balances` | — | `200`; three wallets, funded `0.003` ETH / `3000` v9TRAC total; after publish `0.0029599` / `2900` |
| Publish | `POST /api/knowledge-assets/{name}/vm/publish` | `{contextGraphId,options:{publishEpochs:2}}` | `200`; `ual`, `kaId`, `txHash` |
| Duplicate publish | same | same | `409`; `{code:"PUBLISH_NOT_FULL_SHARE"}` |
| Missing CG | `POST /api/knowledge-assets` | unknown bare ID | `400`; `{code:"CONTEXT_GRAPH_NOT_FOUND"}` |
| Missing token | `GET /api/agent/identity` | — | `401` |

### Finalize response

The seal is an EIP-712 AuthorAttestation over the whole assertion. A real
response from the run:

```json
{
  "merkleRoot": "0x472e311357c561d81a5d8c7c3c1d0c9bb145a0f4dbf314bb93d9069f8ac9b1e1",
  "authorAddress": "0x3Af6b30B0e08b73aD605ff2842Ce60Ea673274b4",
  "schemeVersion": 1,
  "chainId": "84532",
  "kaUal": "did:dkg:base:84532/0x3af6b30b0e08b73ad605ff2842ce60ea673274b4/40",
  "assertionVersion": "1"
}
```

`assertionVersion` is the number the draft will publish as: `1` for a new KA,
one above the latest confirmed version for an update.

### Share and WM behavior

A full `swm/share` seals by default and makes the assertion publish-ready.
After the share, the WM quads endpoint returned `{quads:[],count:0}` because
the draft had been promoted. Reads must move to SWM (`/api/query` with
`view:"shared-working-memory"`), not stay on the WM quads route. This matters
for `find()` if it is expected to see shared content: membridge's local store
is the source of truth, and node reads are only for verification/export.

## Context Graph policy

`POST /api/context-graph/create` with `accessPolicy: 1` produced a local graph
whose list entry reports `accessPolicy: "private"`. The node’s documentation
confirms that direct HTTP create without `accessPolicy` resolves to
public/discoverable. Policy is a **Context Graph** property created with the
graph; there is no per-share/per-publish policy mutation.

Mapping for the `expectedAccessPolicy` pre-flight guard:

| `accessPolicy` input | List value | Guard value |
|---|---|---|
| `1` | `"private"` | `"private"` |
| `0` / omitted | `"public"` | `"public"` |

The guard itself is Phase 3 client logic. It must fetch the CG metadata and
abort before enqueueing an upload if the observed value does not match the
caller's expectation.

## Privacy and private content

No per-asset private content route was exposed by the v10.1.3 node. The probes
below returned `404`:

- `GET /api/knowledge-assets/{name}/private?contextGraphId=...`
- `GET /api/knowledge-assets/{name}/private-content?contextGraphId=...`

The node documentation mentions `privateQuads` only on the raw `/api/update`
route. It is not a share/publish access-policy mechanism. **Do not invent a
per-record policy field.** Published assets in a private CG remain
access-controlled by the CG; `published` must never be translated to `public`.

## Publish evidence (Gate 0.1 PASS)

The earlier publish attempt was blocked by zero wallet balances and the node's
historical `eth_getLogs` scan budget. The blocker was resolved without changing
the membridge client:

1. The public OriginTrail faucet hot wallet was topped up with Base Sepolia ETH.
2. `node scripts/fund-testnet.mjs` funded all three node wallets with
   `0.001` ETH + `1000` test TRAC each (`requestId` recorded in the report).
3. `POST /api/context-graph/register` registered `membridge-conformance`
   on-chain as `onChainId: 1288`, which removed the need for the historical
   name-hash scan on publish.
4. `POST /api/knowledge-assets/{name}/vm/publish` returned `200` with:

```json
{
  "ual": "did:dkg:base:84532/0x3af6b30b0e08b73ad605ff2842ce60ea673274b4/40",
  "kaId": "26670025306398379451761563214802866712940954590211705082062626926811531968552",
  "txHash": "0x238b57a4fdc742834f9db9254af2f94dec55561841ccb4b088f2a2b3c0cd69ae"
}
```

5. Repeating the same publish returned `409 PUBLISH_NOT_FULL_SHARE`; no second
   mint was attempted.

Wallet balances after the publish were `0.0029599` ETH and `2900` v9TRAC total
(the publish consumed about `0.00004` ETH and `100` TRAC). The test used the
public Base Sepolia testnet only.

Kill/restart during a synchronous publish and client outbox resume remain a
Phase 3 test; the node route contract is verified.

## Error behavior verified

| Case | Observed |
|---|---|
| No bearer token | `401` |
| Unknown bare context graph | `400 CONTEXT_GRAPH_NOT_FOUND` before any write |
| Duplicate context graph | `409` |
| Node unreachable | client transport `TypeError`; no silent success |
| Duplicate publish | `409 PUBLISH_NOT_FULL_SHARE`; no second mint |

## Compatibility decisions

- Pin to DKG V10 **public HTTP API** only; no internal graph URIs or `_meta`
  schema coupling.
- Keep `options.publishEpochs` in the publish request; the route accepted it.
- Treat `swm/share` as sealing by default; an explicit `wm/finalize` is still
  useful for deterministic test evidence.
- Store the UAL from a successful publish, never construct it locally.
- Keep `expectedAccessPolicy` as a client-side pre-flight guard against CG
  metadata, not a per-record mutation.
