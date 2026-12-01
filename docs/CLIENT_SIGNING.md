# Client-side EIP-712 signing

`membridge-sign` includes a generic EIP-712 secp256k1 signer. It is the
client-side signing **primitive**, not a claim of DKG V10 RDF canonicalization
or Merkle parity.

## Commands

```powershell
membridge-sign eip712-keygen --out D:\offline\wallet.key

membridge-sign eip712-sign `
  --key D:\offline\wallet.key `
  --typed-data typed-data.json `
  --out typed-data.sig

membridge-sign eip712-verify `
  --address 0x... `
  --typed-data typed-data.json `
  --signature typed-data.sig

membridge-sign eip712-digest `
  --typed-data typed-data.json `
  --expect 0x...

membridge-sign v10-merkle `
  --quads quads.json `
  --expect 0x...

membridge-sign v10-merkle `
  --quads public.json `
  --private-roots 0x<root1>,0x<root2> `
  --expect 0x...

membridge-sign v10-merkle `
  --quads public.json `
  --private-quads private.json `
  --expect 0x...

membridge-sign eip712-sign-finalize `
  --finalize finalize.json `
  --key D:\offline\wallet.key `
  --out finalize.sig
```

`eip712-sign-finalize` rebuilds the V10 `AuthorAttestation` typed data directly
from a `/wm/finalize` response (`merkleRoot`, `authorAddress`, `schemeVersion`,
`chainId`, `kav10Address`, `kaUal` → `reservedKaId`) and refuses to sign when
the key address does not match `authorAddress`.

- The private key file contains 64 hex characters and is written once with the
  current-user DACL. It is never printed.
- The signature is a 65-byte `0x` value (`r || s || v`, with `v` 27/28).
- `eip712-verify` recovers the signer and compares it case-insensitively.
- `eip712-sign` prints the signer address and the EIP-712 digest, not the key.

## Typed data

The input is the standard EIP-712 JSON shape:

```json
{
  "types": {
    "EIP712Domain": [
      {"name": "name", "type": "string"},
      {"name": "version", "type": "string"},
      {"name": "chainId", "type": "uint256"},
      {"name": "verifyingContract", "type": "address"}
    ],
    "Mail": [
      {"name": "from", "type": "Person"},
      {"name": "to", "type": "Person"},
      {"name": "contents", "type": "string"}
    ],
    "Person": [
      {"name": "name", "type": "string"},
      {"name": "wallet", "type": "address"}
    ]
  },
  "primaryType": "Mail",
  "domain": {},
  "message": {}
}
```

Supported value types: `string`, `bytes`, `bytes1..32`, `address`, `bool`,
`uint*` (decimal or 0x hex), custom structs, and arrays. Negative integers are
rejected. `EIP712Domain` may be omitted; the standard domain fields are derived
from the `domain` object.

## DKG parity status

The signer is tested against the EIP-712 Mail vector and sign/recover
round-trips. The V10 `AuthorAttestation` typed data is now verified against a
real finalize response on DKG 10.1.3:

```text
domain:  KnowledgeAssetsLifecycle / 3.0.0 / chain 84532 / KAV10 address
struct:  AuthorAttestation(bytes32 merkleRoot, address authorAddress,
                           uint8 schemeVersion, uint256 reservedKaId)
```

`eip712Digest` from the node matched the local digest exactly. The same parity
script also computes the V10 public triple/Merkle commitment with
`membridge-sign v10-merkle`; it matched the node's `merkleRoot` for a
one-quad draft. The draft is discarded without sharing or publishing.
Evidence: [`docs/evidence/v10-eip712-parity.json`](evidence/v10-eip712-parity.json).

The calculator supports byte-sorted and deduplicated leaves, odd-leaf
duplication, the no-private-data sentinel, optional private sub-roots collapsed
with the same V10 tree, and RDFC-1.0 public blank-node canonicalization via
`rdf-canon`. Blank nodes are mapped to the reserved
`urn:dkg:ka-skolem:c14nN` namespace before hashing.

Live evidence:
- public one-quad and blank-node roots match the node;
- the private composition vectors match the node algorithm.

`--private-quads` canonicalizes the private partition after grounding shared
blank nodes to public `urn:dkg:ka-skolem:c14nN` IRIs; private-only nodes use
`urn:dkg:ka-skolem:private:c14nN`. The private path is covered by node-algorithm
vectors, not a live private-quad publish.

Still node-side: literal value-space normalization beyond the canonical input
form, the node's exact `ka-skolem` collision checks, and live private-quad
publishing evidence. For those graphs, let the node produce `merkleRoot` and
finalize, then verify the digest before using the signature.
