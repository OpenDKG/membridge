//! Generic EIP-712 typed-data hashing and secp256k1 signing.
//!
//! This is the client-side signing primitive only. It does not claim V10 RDF
//! canonicalization or Merkle parity; verify a node-produced digest/signature
//! before treating a signature as DKG-compatible.

use std::collections::{BTreeMap, BTreeSet};

use k256::ecdsa::{RecoveryId, Signature, SigningKey, VerifyingKey};
use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;
use tiny_keccak::{Hasher, Keccak};

#[derive(Debug, Error)]
pub enum Eip712Error {
    #[error("typed data is invalid: {0}")]
    Json(#[from] serde_json::Error),

    #[error("EIP-712 data is invalid: {0}")]
    Invalid(&'static str),

    #[error("EIP-712 type {0} is unknown")]
    UnknownType(String),

    #[error("private key must be 32 bytes")]
    PrivateKey,

    #[error("signature must be 65 bytes")]
    Signature,

    #[error("signature recovery failed")]
    Recovery,
}

#[derive(Debug, Clone, Deserialize)]
struct FieldDef {
    name: String,
    #[serde(rename = "type")]
    type_name: String,
}

type Types = BTreeMap<String, Vec<FieldDef>>;

/// Compute the EIP-712 signing hash (`0x1901 || domain || message`).
pub fn signing_hash(typed_data: &Value) -> Result<[u8; 32], Eip712Error> {
    let mut types = parse_types(typed_data)?;
    let domain = typed_data
        .get("domain")
        .ok_or(Eip712Error::Invalid("domain is required"))?;
    let message = typed_data
        .get("message")
        .ok_or(Eip712Error::Invalid("message is required"))?;
    let primary = typed_data
        .get("primaryType")
        .and_then(Value::as_str)
        .ok_or(Eip712Error::Invalid("primaryType is required"))?;

    if !types.contains_key("EIP712Domain") {
        types.insert("EIP712Domain".to_owned(), domain_fields(domain));
    }

    let domain_separator = hash_struct("EIP712Domain", domain, &types)?;
    let message_hash = hash_struct(primary, message, &types)?;
    let mut input = Vec::with_capacity(66);
    input.extend_from_slice(b"\x19\x01");
    input.extend_from_slice(&domain_separator);
    input.extend_from_slice(&message_hash);
    Ok(keccak(&input))
}

/// Sign a typed-data document with a raw 32-byte secp256k1 private key.
pub fn sign(private_key: &[u8], typed_data: &Value) -> Result<(String, String), Eip712Error> {
    let digest = signing_hash(typed_data)?;
    let signing_key = SigningKey::from_slice(private_key).map_err(|_| Eip712Error::PrivateKey)?;
    let (signature, recovery_id): (Signature, RecoveryId) = signing_key
        .sign_prehash_recoverable(&digest)
        .map_err(|_| Eip712Error::Recovery)?;
    let mut bytes = Vec::with_capacity(65);
    bytes.extend_from_slice(&signature.to_bytes());
    bytes.push(27 + recovery_id.to_byte());
    Ok((
        format!("0x{}", hex::encode(bytes)),
        address_of(signing_key.verifying_key()),
    ))
}

/// Recover the signer address for a typed-data signature.
pub fn recover_address(typed_data: &Value, signature: &str) -> Result<String, Eip712Error> {
    let digest = signing_hash(typed_data)?;
    let bytes = hex::decode(signature.trim().trim_start_matches("0x"))
        .map_err(|_| Eip712Error::Signature)?;
    if bytes.len() != 65 {
        return Err(Eip712Error::Signature);
    }
    let v = bytes[64];
    let recovery_id = match v {
        0 | 27 => RecoveryId::from_byte(0),
        1 | 28 => RecoveryId::from_byte(1),
        _ => None,
    }
    .ok_or(Eip712Error::Signature)?;
    let signature = Signature::from_slice(&bytes[..64]).map_err(|_| Eip712Error::Signature)?;
    let verifying_key = VerifyingKey::recover_from_prehash(&digest, &signature, recovery_id)
        .map_err(|_| Eip712Error::Recovery)?;
    Ok(address_of(&verifying_key))
}

/// Derive the lowercase 0x address for a private key.
pub fn address_for_key(private_key: &[u8]) -> Result<String, Eip712Error> {
    let key = SigningKey::from_slice(private_key).map_err(|_| Eip712Error::PrivateKey)?;
    Ok(address_of(key.verifying_key()))
}

pub fn digest_hex(typed_data: &Value) -> Result<String, Eip712Error> {
    Ok(format!("0x{}", hex::encode(signing_hash(typed_data)?)))
}

fn address_of(key: &VerifyingKey) -> String {
    let point = key.to_encoded_point(false);
    let hash = keccak(&point.as_bytes()[1..]);
    format!("0x{}", hex::encode(&hash[12..]))
}

fn parse_types(typed_data: &Value) -> Result<Types, Eip712Error> {
    let types_value = typed_data
        .get("types")
        .and_then(Value::as_object)
        .ok_or(Eip712Error::Invalid("types object is required"))?;
    let mut types = BTreeMap::new();
    for (name, fields) in types_value {
        let fields = fields
            .as_array()
            .ok_or(Eip712Error::Invalid("type fields must be an array"))?;
        let parsed = fields
            .iter()
            .map(|field| serde_json::from_value::<FieldDef>(field.clone()))
            .collect::<Result<Vec<_>, _>>()?;
        if parsed.is_empty() {
            return Err(Eip712Error::Invalid("a type must have fields"));
        }
        types.insert(name.clone(), parsed);
    }
    Ok(types)
}

fn domain_fields(domain: &Value) -> Vec<FieldDef> {
    let order = ["name", "version", "chainId", "verifyingContract", "salt"];
    order
        .iter()
        .filter(|key| domain.get(**key).is_some())
        .map(|key| FieldDef {
            name: (*key).to_owned(),
            type_name: match *key {
                "chainId" => "uint256",
                "verifyingContract" => "address",
                "salt" => "bytes32",
                _ => "string",
            }
            .to_owned(),
        })
        .collect()
}

fn hash_struct(type_name: &str, value: &Value, types: &Types) -> Result<[u8; 32], Eip712Error> {
    let fields = types
        .get(type_name)
        .ok_or_else(|| Eip712Error::UnknownType(type_name.to_owned()))?;
    let mut encoded = Vec::new();
    encoded.extend_from_slice(&keccak(encode_type(type_name, types)?.as_bytes()));
    for field in fields {
        let field_value = value
            .get(&field.name)
            .ok_or(Eip712Error::Invalid("message is missing a field"))?;
        encoded.extend_from_slice(&encode_field(&field.type_name, field_value, types)?);
    }
    Ok(keccak(&encoded))
}

fn encode_type(primary: &str, types: &Types) -> Result<String, Eip712Error> {
    let mut referenced = BTreeSet::new();
    collect_references(primary, types, &mut referenced)?;
    referenced.remove(primary);
    let mut output = format_type(primary, types)?;
    for name in referenced {
        output.push_str(&format_type(&name, types)?);
    }
    Ok(output)
}

fn collect_references(
    type_name: &str,
    types: &Types,
    seen: &mut BTreeSet<String>,
) -> Result<(), Eip712Error> {
    let fields = types
        .get(type_name)
        .ok_or_else(|| Eip712Error::UnknownType(type_name.to_owned()))?;
    for field in fields {
        let base = base_type(&field.type_name);
        if base != "EIP712Domain" && types.contains_key(base) && seen.insert(base.to_owned()) {
            collect_references(base, types, seen)?;
        }
    }
    Ok(())
}

fn format_type(type_name: &str, types: &Types) -> Result<String, Eip712Error> {
    let fields = types
        .get(type_name)
        .ok_or_else(|| Eip712Error::UnknownType(type_name.to_owned()))?;
    let body = fields
        .iter()
        .map(|field| format!("{} {}", field.type_name, field.name))
        .collect::<Vec<_>>()
        .join(",");
    Ok(format!("{type_name}({body})"))
}

fn encode_field(type_name: &str, value: &Value, types: &Types) -> Result<[u8; 32], Eip712Error> {
    if let Some(base) = array_element_type(type_name) {
        let items = value
            .as_array()
            .ok_or(Eip712Error::Invalid("array value is required"))?;
        if let Some(length) = fixed_array_length(type_name)
            && items.len() != length
        {
            return Err(Eip712Error::Invalid("fixed array length mismatch"));
        }
        let mut encoded = Vec::new();
        for item in items {
            encoded.extend_from_slice(&encode_field(base, item, types)?);
        }
        return Ok(keccak(&encoded));
    }
    if types.contains_key(type_name) {
        return hash_struct(type_name, value, types);
    }
    if type_name == "string" {
        let text = value
            .as_str()
            .ok_or(Eip712Error::Invalid("string value is required"))?;
        return Ok(keccak(text.as_bytes()));
    }
    if type_name == "bytes" {
        let bytes = hex_value(value)?;
        return Ok(keccak(&bytes));
    }
    if let Some(width) = type_name.strip_prefix("bytes") {
        let width = width
            .parse::<usize>()
            .map_err(|_| Eip712Error::Invalid("invalid bytes width"))?;
        let bytes = hex_value(value)?;
        if bytes.len() > width || width > 32 {
            return Err(Eip712Error::Invalid("bytes value exceeds its width"));
        }
        let mut out = [0_u8; 32];
        out[..bytes.len()].copy_from_slice(&bytes);
        return Ok(out);
    }
    if type_name == "address" {
        let text = value
            .as_str()
            .ok_or(Eip712Error::Invalid("address must be a string"))?;
        let bytes = hex::decode(text.trim_start_matches("0x"))
            .map_err(|_| Eip712Error::Invalid("address is not hex"))?;
        if bytes.len() != 20 {
            return Err(Eip712Error::Invalid("address must be 20 bytes"));
        }
        let mut out = [0_u8; 32];
        out[12..].copy_from_slice(&bytes);
        return Ok(out);
    }
    if type_name == "bool" {
        let flag = value
            .as_bool()
            .ok_or(Eip712Error::Invalid("bool value is required"))?;
        let mut out = [0_u8; 32];
        out[31] = u8::from(flag);
        return Ok(out);
    }
    if type_name.starts_with("uint") || type_name == "uint" {
        return uint_value(value);
    }
    Err(Eip712Error::UnknownType(type_name.to_owned()))
}

fn base_type(type_name: &str) -> &str {
    type_name
        .split_once('[')
        .map(|(base, _)| base)
        .unwrap_or(type_name)
}

fn array_element_type(type_name: &str) -> Option<&str> {
    type_name.split_once('[').map(|(base, _)| base)
}

fn fixed_array_length(type_name: &str) -> Option<usize> {
    let inner = type_name.split_once('[')?.1.strip_suffix(']')?;
    if inner.is_empty() {
        None
    } else {
        inner.parse().ok()
    }
}

fn uint_value(value: &Value) -> Result<[u8; 32], Eip712Error> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => {
            return Err(Eip712Error::Invalid(
                "uint value must be a number or string",
            ));
        }
    };
    let text = text.trim();
    if text.starts_with('-') {
        return Err(Eip712Error::Invalid("negative integers are not supported"));
    }
    let bytes = if let Some(hex) = text.strip_prefix("0x") {
        hex::decode(if hex.len() % 2 == 0 {
            hex.to_owned()
        } else {
            format!("0{hex}")
        })
        .map_err(|_| Eip712Error::Invalid("uint hex is invalid"))?
    } else {
        decimal_to_bytes(text)?
    };
    if bytes.len() > 32 {
        return Err(Eip712Error::Invalid("uint exceeds 256 bits"));
    }
    let mut out = [0_u8; 32];
    out[32 - bytes.len()..].copy_from_slice(&bytes);
    Ok(out)
}

fn decimal_to_bytes(text: &str) -> Result<Vec<u8>, Eip712Error> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Eip712Error::Invalid("uint decimal is invalid"));
    }
    let mut digits: Vec<u8> = text.bytes().map(|byte| byte - b'0').collect();
    let mut output = Vec::new();
    while digits.iter().any(|digit| *digit != 0) {
        let mut remainder = 0_u32;
        let mut quotient = Vec::with_capacity(digits.len());
        for digit in digits {
            let current = remainder * 10 + u32::from(digit);
            let q = (current / 256) as u8;
            remainder = current % 256;
            if !quotient.is_empty() || q != 0 {
                quotient.push(q);
            }
        }
        output.push(remainder as u8);
        digits = quotient;
        if digits.is_empty() {
            break;
        }
    }
    output.reverse();
    Ok(output)
}

fn hex_value(value: &Value) -> Result<Vec<u8>, Eip712Error> {
    let text = value
        .as_str()
        .ok_or(Eip712Error::Invalid("hex value must be a string"))?;
    let text = text.trim_start_matches("0x");
    let text = if text.len() % 2 == 0 {
        text.to_owned()
    } else {
        format!("0{text}")
    };
    hex::decode(text).map_err(|_| Eip712Error::Invalid("value is not hex"))
}

fn keccak(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Keccak::v256();
    let mut output = [0_u8; 32];
    hasher.update(bytes);
    hasher.finalize(&mut output);
    output
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{address_for_key, digest_hex, recover_address, sign};

    fn mail() -> serde_json::Value {
        json!({
            "types": {
                "EIP712Domain": [
                    {"name": "name", "type": "string"},
                    {"name": "version", "type": "string"},
                    {"name": "chainId", "type": "uint256"},
                    {"name": "verifyingContract", "type": "address"}
                ],
                "Person": [
                    {"name": "name", "type": "string"},
                    {"name": "wallet", "type": "address"}
                ],
                "Mail": [
                    {"name": "from", "type": "Person"},
                    {"name": "to", "type": "Person"},
                    {"name": "contents", "type": "string"}
                ]
            },
            "primaryType": "Mail",
            "domain": {
                "name": "Ether Mail",
                "version": "1",
                "chainId": 1,
                "verifyingContract": "0xCcCCccccCCCCcCCCCCCcCcCccCcCCCcCcccccccC"
            },
            "message": {
                "from": {
                    "name": "Cow",
                    "wallet": "0xCD2a3d9F938E13CD947Ec05AbC7FE734Df8DD826"
                },
                "to": {
                    "name": "Bob",
                    "wallet": "0xbBbBBBBbbBBBbbbBbbBbbbbBBbBbbbbBbBbbBBbB"
                },
                "contents": "Hello, Bob!"
            }
        })
    }

    #[test]
    fn matches_the_eip712_mail_vector() {
        assert_eq!(
            digest_hex(&mail()).unwrap(),
            "0xbe609aee343fb3c4b28e1df9e632fca64fcfaede20f02e86244efddf30957bd2"
        );
    }

    #[test]
    fn signs_and_recovers_the_signer() {
        let key = [7_u8; 32];
        let (signature, address) = sign(&key, &mail()).unwrap();
        assert!(signature.starts_with("0x"));
        assert_eq!(signature.len(), 132);
        assert_eq!(recover_address(&mail(), &signature).unwrap(), address);
        assert_eq!(address_for_key(&key).unwrap(), address);
    }

    #[test]
    fn tampered_messages_change_the_digest() {
        let mut tampered = mail();
        tampered["message"]["contents"] = json!("Hello, Eve!");
        assert_ne!(digest_hex(&mail()).unwrap(), digest_hex(&tampered).unwrap());
    }

    #[test]
    fn supports_decimal_uint_and_arrays() {
        let typed = json!({
            "types": {
                "EIP712Domain": [{"name": "name", "type": "string"}],
                "Batch": [
                    {"name": "ids", "type": "uint256[]"},
                    {"name": "label", "type": "string"}
                ]
            },
            "primaryType": "Batch",
            "domain": {"name": "Test"},
            "message": {"ids": ["1", "42"], "label": "batch"}
        });
        let key = [9_u8; 32];
        let (signature, address) = sign(&key, &typed).unwrap();
        assert_eq!(recover_address(&typed, &signature).unwrap(), address);
    }
}
