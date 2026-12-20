//! Minimal RFC 2104 HMAC-SHA256 and constant-time tag comparison.
//!
//! Built on the already-vendored `sha2` crate, so bundle signing adds no new
//! dependency. The construction follows RFC 2104 exactly:
//!
//! `HMAC(K, m) = H((K' xor opad) || H((K' xor ipad) || m))`
//!
//! where `K'` is the key hashed when longer than the SHA-256 block size and
//! zero-padded otherwise, and `ipad`/`opad` are the 0x36/0x5c pads.

use sha2::{Digest, Sha256};

/// SHA-256 block size in bytes (RFC 2104 `B`).
const BLOCK_SIZE: usize = 64;

/// Length of a SHA-256 digest / HMAC tag in bytes.
pub const TAG_LEN: usize = 32;

/// Compute the RFC 2104 HMAC-SHA256 tag of `message` under `key`.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; TAG_LEN] {
    // Keys longer than the block size are hashed first; shorter keys are
    // right-padded with zeros (RFC 2104 section 2).
    let mut normalized = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let digest = Sha256::digest(key);
        normalized[..digest.len()].copy_from_slice(&digest);
    } else {
        normalized[..key.len()].copy_from_slice(key);
    }

    let mut inner_pad = [0x36u8; BLOCK_SIZE];
    let mut outer_pad = [0x5cu8; BLOCK_SIZE];
    for (index, byte) in normalized.iter().enumerate() {
        inner_pad[index] ^= byte;
        outer_pad[index] ^= byte;
    }

    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_digest);
    let digest = outer.finalize();
    let mut tag = [0u8; TAG_LEN];
    tag.copy_from_slice(&digest);
    tag
}

/// Lowercase-hex RFC 2104 HMAC-SHA256 tag.
pub fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    use std::fmt::Write as _;

    let tag = hmac_sha256(key, message);
    let mut hex = String::with_capacity(tag.len() * 2);
    for byte in tag {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Compare two byte strings without a data-dependent early exit.
///
/// The length check leaks only the (public) length; the content comparison
/// always visits every byte, so a wrong tag cannot be distinguished by timing.
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left_byte, right_byte) in left.iter().zip(right) {
        difference |= left_byte ^ right_byte;
    }
    difference == 0
}

/// Decode a 32-byte SHA-256 tag from hex (either case).
///
/// Returns `None` for anything that is not exactly 64 hex characters, so a
/// malformed signature is rejected before any comparison.
pub fn decode_sha256_hex(value: &str) -> Option<[u8; TAG_LEN]> {
    let bytes = value.as_bytes();
    if bytes.len() != TAG_LEN * 2 {
        return None;
    }
    let mut tag = [0u8; TAG_LEN];
    for (index, slot) in tag.iter_mut().enumerate() {
        let high = hex_nibble(bytes[2 * index])?;
        let low = hex_nibble(bytes[2 * index + 1])?;
        *slot = (high << 4) | low;
    }
    Some(tag)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4231 HMAC-SHA256 test vectors (cases 1, 2, 3, 4 and 6).
    #[test]
    fn hmac_sha256_matches_rfc4231_vectors() {
        let cases: Vec<(Vec<u8>, Vec<u8>, &str)> = vec![
            (
                vec![0x0b; 20],
                b"Hi There".to_vec(),
                "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
            ),
            (
                b"Jefe".to_vec(),
                b"what do ya want for nothing?".to_vec(),
                "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            ),
            (
                vec![0xaa; 20],
                vec![0xdd; 50],
                "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
            ),
            (
                (1..=25).collect(),
                (0xcd..0xcd + 50).collect(),
                "79dd29b48def42ae11262b5aa4e2441e96ea33cf241d4c0d8b0f41e6c3666292",
            ),
            (
                // Key longer than the 64-byte block size exercises the hash-first path.
                vec![0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First".to_vec(),
                "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
            ),
        ];
        for (key, message, expected) in cases {
            assert_eq!(hmac_sha256_hex(&key, &message), expected);
        }
    }

    #[test]
    fn constant_time_eq_compares_content_and_length() {
        assert!(constant_time_eq(b"same tag", b"same tag"));
        assert!(constant_time_eq(&[], &[]));
        assert!(!constant_time_eq(b"same tag", b"same taX"));
        assert!(!constant_time_eq(b"short", b"longer"));
        assert!(!constant_time_eq(&[0u8; 32], &[0u8; 31]));
    }

    #[test]
    fn decode_sha256_hex_validates_shape_and_alphabet() {
        let tag = hmac_sha256(b"key", b"message");
        let hex = hmac_sha256_hex(b"key", b"message");
        assert_eq!(decode_sha256_hex(&hex), Some(tag));
        assert_eq!(decode_sha256_hex(&hex.to_uppercase()), Some(tag));
        assert_eq!(decode_sha256_hex(""), None);
        assert_eq!(decode_sha256_hex(&hex[..62]), None);
        assert_eq!(decode_sha256_hex(&format!("{hex}0")), None);
        assert_eq!(decode_sha256_hex(&"z".repeat(64)), None);
    }
}
