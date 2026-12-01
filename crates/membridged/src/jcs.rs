//! RFC 8785 JSON Canonicalization Scheme (JCS) and content hashing.
//!
//! The content hash covers a canonical JSON document, not a serialized Rust
//! struct. Object keys are sorted by UTF-16 code units, strings use the JCS
//! escaping rules, and numbers use the ECMAScript number-to-string algorithm
//! required by RFC 8785.

use std::cmp::Ordering;

use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Errors raised while canonicalizing a JSON value.
#[derive(Debug, Error)]
pub enum JcsError {
    #[error("JSON number is not finite")]
    NonFiniteNumber,

    #[error("JSON number cannot be represented as an IEEE-754 double")]
    UnsupportedNumber,

    #[error("JSON object contains a duplicate key")]
    DuplicateKey,
}

/// Canonicalize a JSON value according to RFC 8785.
pub fn canonicalize(value: &Value) -> Result<String, JcsError> {
    let mut output = String::new();
    write_value(value, &mut output)?;
    Ok(output)
}

/// Compute `sha256:<hex>` over the canonical JSON representation.
pub fn content_hash(value: &Value) -> Result<String, JcsError> {
    let canonical = canonicalize(value)?;
    let digest = Sha256::digest(canonical.as_bytes());
    Ok(format!("sha256:{digest:x}"))
}

fn write_value(value: &Value, output: &mut String) -> Result<(), JcsError> {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(true) => output.push_str("true"),
        Value::Bool(false) => output.push_str("false"),
        Value::Number(number) => output.push_str(&number_to_es6(number)?),
        Value::String(text) => write_string(text, output),
        Value::Array(items) => {
            output.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                write_value(item, output)?;
            }
            output.push(']');
        }
        Value::Object(map) => write_object(map, output)?,
    }
    Ok(())
}

fn write_object(map: &Map<String, Value>, output: &mut String) -> Result<(), JcsError> {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort_by(|left, right| utf16_cmp(left, right));

    // serde_json maps cannot contain duplicate keys, but a custom Value
    // assembler could be refactored later; keep the invariant explicit.
    for pair in keys.windows(2) {
        if utf16_cmp(pair[0], pair[1]) == Ordering::Equal {
            return Err(JcsError::DuplicateKey);
        }
    }

    output.push('{');
    for (index, key) in keys.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        write_string(key, output);
        output.push(':');
        write_value(&map[*key], output)?;
    }
    output.push('}');
    Ok(())
}

/// RFC 8785 sorts member names by UTF-16 code units, not UTF-8 bytes.
fn utf16_cmp(left: &str, right: &str) -> Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

fn write_string(text: &str, output: &mut String) {
    output.push('"');
    for ch in text.chars() {
        match ch {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\u{08}' => output.push_str("\\b"),
            '\u{09}' => output.push_str("\\t"),
            '\u{0a}' => output.push_str("\\n"),
            '\u{0c}' => output.push_str("\\f"),
            '\u{0d}' => output.push_str("\\r"),
            ch if (ch as u32) < 0x20 => {
                output.push_str(&format!("\\u{:04x}", ch as u32));
            }
            ch => output.push(ch),
        }
    }
    output.push('"');
}

/// Format a JSON number using the ECMAScript `Number::toString` algorithm.
fn number_to_es6(number: &Number) -> Result<String, JcsError> {
    let value = number.as_f64().ok_or(JcsError::UnsupportedNumber)?;
    if !value.is_finite() {
        return Err(JcsError::NonFiniteNumber);
    }
    if value == 0.0 {
        return Ok("0".to_owned());
    }

    let negative = value.is_sign_negative();
    let mut buffer = ryu::Buffer::new();
    let shortest = buffer.format_finite(value.abs());

    let (mantissa, exponent) = match shortest.find(['e', 'E']) {
        Some(index) => {
            let exponent = shortest[index + 1..]
                .parse::<i32>()
                .map_err(|_| JcsError::UnsupportedNumber)?;
            (&shortest[..index], exponent)
        }
        None => (shortest, 0),
    };

    let (integer_part, fraction_part) = match mantissa.split_once('.') {
        Some((integer, fraction)) => (integer, fraction),
        None => (mantissa, ""),
    };

    let mut digits: Vec<u8> = integer_part.bytes().chain(fraction_part.bytes()).collect();
    let mut decimal_exponent = exponent - fraction_part.len() as i32;

    // Strip leading zeros; the exponent is already relative to this digit run.
    let leading = digits.iter().take_while(|digit| **digit == b'0').count();
    digits.drain(..leading);

    // Strip trailing zeros and move the exponent accordingly.
    while digits.last() == Some(&b'0') {
        digits.pop();
        decimal_exponent += 1;
    }

    if digits.is_empty() {
        return Ok("0".to_owned());
    }

    let k = digits.len() as i32;
    let n = decimal_exponent + k;
    let digits = String::from_utf8(digits).expect("digit run is ASCII");
    let mut output = String::new();

    if k <= n && n <= 21 {
        output.push_str(&digits);
        output.extend(std::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n && n <= 21 {
        let split = n as usize;
        output.push_str(&digits[..split]);
        output.push('.');
        output.push_str(&digits[split..]);
    } else if -6 < n && n <= 0 {
        output.push_str("0.");
        output.extend(std::iter::repeat_n('0', (-n) as usize));
        output.push_str(&digits);
    } else {
        output.push_str(&digits[..1]);
        if digits.len() > 1 {
            output.push('.');
            output.push_str(&digits[1..]);
        }
        output.push('e');
        if n > 0 {
            output.push('+');
        }
        output.push_str(&(n - 1).to_string());
    }

    if negative {
        output.insert(0, '-');
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{canonicalize, content_hash};

    #[test]
    fn sorts_object_keys_by_utf16_code_units() {
        let value = json!({
            "z": 1,
            "a": 2,
            "ä": 3
        });
        assert_eq!(canonicalize(&value).unwrap(), r#"{"a":2,"z":1,"ä":3}"#);
    }

    #[test]
    #[allow(clippy::excessive_precision)]
    fn uses_ecmascript_numbers() {
        let vectors = [
            (json!(1.0), "1"),
            (json!(4.50), "4.5"),
            (json!(0.002), "0.002"),
            (json!(1e-6), "0.000001"),
            (json!(1e-7), "1e-7"),
            (json!(1e20), "100000000000000000000"),
            (json!(1e21), "1e+21"),
            (json!(1e30), "1e+30"),
            (json!(-0.0), "0"),
            (json!(333333333.33333329), "333333333.3333333"),
        ];

        for (value, expected) in vectors {
            assert_eq!(canonicalize(&value).unwrap(), expected, "value={value}");
        }
    }

    #[test]
    fn escapes_strings_like_jcs() {
        let value = json!({"s": "line\nfeed\t\"quote\"\\\u{01}"});
        assert_eq!(
            canonicalize(&value).unwrap(),
            r#"{"s":"line\nfeed\t\"quote\"\\\u0001"}"#
        );
    }

    #[test]
    fn canonical_output_is_stable_and_ordered() {
        let left = json!({"b": [1, true, null, "x"], "a": {"y": 2, "x": 1}});
        let right = json!({"a": {"x": 1, "y": 2}, "b": [1, true, null, "x"]});
        assert_eq!(canonicalize(&left).unwrap(), canonicalize(&right).unwrap());
        assert_eq!(
            content_hash(&left).unwrap(),
            "sha256:c247234ec9776c462e769dfa0c8a63b335cdbcc41ea7f34779d058295b2b8055"
        );
    }
}
