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
round-trips. It does **not** implement V10 RDF canonicalization or Merkle
parity. Before using a client signature for a DKG publish:

1. verify the node-produced `eip712Digest` against this signer's digest;
2. verify the node's `AuthorAttestation` type/domain schema;
3. confirm the assertion Merkle construction is identical.

Until that spike is done, node-signed publish remains the v1.0 path.
