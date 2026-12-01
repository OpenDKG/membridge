# ADR 0001: Local-first v1.0 without a funded DKG node

**Status:** Accepted — owner override, 2026-12-01; Gate 0.1 later passed the same day
**Supersedes:** the Phase 0 exit-gate sequencing in handoff v2.1 for the local-first scope only

## Context

Gate 0.1 requires a live VM publish against a DKG V10 node. The available node
is running v10.1.3 on Base Sepolia, but all three node wallets have zero ETH and
zero v9TRAC, and there is no way to fund them in this environment. The publish
also hits the node's historical `eth_getLogs` scan budget before minting.

The core product value does not depend on a chain transaction:

- encrypted local Working Memory
- local search over FTS5
- offline baseline snapshots
- manual JSON-LD / N-Quads export
- a five-call contract that queues share/publish for later

## Decision

Ship **v1.0 local-first** without requiring a funded DKG node:

1. `remember`, `find`, baseline reads and export work fully offline.
2. `share` and `publish` remain part of the five-call contract, but enqueue a
   durable job and return a structured `node_unavailable` /
   `funding_required` state when no usable node is configured.
3. The daemon and SDK must never claim a publish succeeded without a real UAL
   from a live node.
4. Gate 0.1 stays **OPEN/PARTIAL**. It is not marked PASS and is not used as
   evidence of live compatibility.
5. Phase 1–4 local-first implementation may proceed on `main` and be merged
   without a funded node, provided all local checks pass.
6. When a funded node becomes available, run the existing conformance suite
   with `--attempt-publish`, update the evidence docs and close issue #5.

## Consequences

- The v1.0 release is useful on a clean Windows machine with no Node.js, no
  DKG node and no chain funds.
- Live DKG publishing is an optional integration, verified separately. It must
  not be advertised as tested until Gate 0.1 is actually PASS.
- The outbox must be designed so a later funded node can resume queued jobs
  without duplicating Knowledge Assets.
- The handoff's original gate ordering is relaxed only for the local-first
  scope; the live-publish gate remains a hard requirement for any claim of
  DKG interoperability.

## Alternatives considered

- **Wait for funding:** rejected by the owner; it blocks all useful local work.
- **Mock the DKG node for Gate 0.1:** rejected; it would produce false
  compatibility evidence. Mocks may be used for unit tests only and must be
  labelled as such.
- **Switch chains or run a local EVM:** out of scope for v1.0 and not a
  substitute for the pinned public testnet contract.

## Update — 2026-12-01

Gate 0.1 subsequently passed. After the public OriginTrail faucet hot wallet was
topped up, `scripts/fund-testnet.mjs` funded all three node wallets, the test
context graph was registered on-chain (`onChainId: 1288`), and the live publish
returned UAL `did:dkg:base:84532/0x3af6b30b0e08b73ad605ff2842ce60ea673274b4/40`
with txHash `0x238b57a4fdc742834f9db9254af2f94dec55561841ccb4b088f2a2b3c0cd69ae`.
A repeat publish returned `409 PUBLISH_NOT_FULL_SHARE`.

The local-first decision remains in force as a product capability: offline
`remember` / `find` / export must work without a node, and live publish is
optional. The original "Gate 0.1 stays OPEN" clause is superseded by this
update.
