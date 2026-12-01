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
```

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

`eip712Digest` from the node matched the local digest exactly. The check is
reproducible with `scripts/eip712-parity.mjs`; it creates a draft, finalizes it,
compares the digest and discards the draft without sharing or publishing.
Evidence: [`docs/evidence/v10-eip712-parity.json`](evidence/v10-eip712-parity.json).

Still node-side: V10 RDF canonicalization and the assertion Merkle root. A
self-sovereign client must reproduce `merkleRoot` from the same quads before it
can sign without a node-produced seal. Until that parity work lands, the
supported client mode is: let the node finalize, verify its digest, then sign
the attested typed data if needed.
