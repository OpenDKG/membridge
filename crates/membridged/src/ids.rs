//! Lexicographically sortable 128-bit identifiers.
//!
//! IDs use the ULID layout: a 48-bit millisecond timestamp followed by 80
//! random bits, encoded as 26 Crockford base32 characters. They sort by
//! creation time and do not need a sequence table.

use rand::RngCore;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Generate a ULID string for the current millisecond.
pub fn ulid() -> String {
    let timestamp = crate::time::now_unix_ms() as u64;
    let mut random = [0_u8; 10];
    rand::rng().fill_bytes(&mut random);

    let mut random_value = 0_u128;
    for byte in random {
        random_value = (random_value << 8) | u128::from(byte);
    }
    let mut value = ((timestamp as u128 & ((1_u128 << 48) - 1)) << 80) | random_value;

    // 26 characters cover 130 bits; the top three bits stay zero.
    let mut output = [0_u8; 26];
    for slot in output.iter_mut().rev() {
        *slot = ALPHABET[(value & 0x1f) as usize];
        value >>= 5;
    }

    // SAFETY: every byte comes from ALPHABET, which is ASCII.
    String::from_utf8(output.to_vec()).expect("ULID alphabet is ASCII")
}

/// Generate a prefixed identifier such as `mb_01J...` or `job_01J...`.
pub fn prefixed(prefix: &str) -> String {
    format!("{prefix}{}", ulid())
}

#[cfg(test)]
mod tests {
    use super::{prefixed, ulid};

    #[test]
    fn ulid_shape_and_sort_order() {
        let first = ulid();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = ulid();
        assert_eq!(first.len(), 26);
        assert_eq!(second.len(), 26);
        assert!(first.chars().all(|ch| ch.is_ascii_alphanumeric()));
        assert!(first < second, "{first} should sort before {second}");
    }

    #[test]
    fn prefix_is_kept() {
        let id = prefixed("mb_");
        assert!(id.starts_with("mb_"));
        assert_eq!(id.len(), 29);
    }
}
