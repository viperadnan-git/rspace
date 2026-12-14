//! rclone's obscured config values (`config/get` returns passwords this way).
//! Port of rclone's `fs/config/obscure`: AES-256-CTR under a fixed, public
//! key, after a random IV. Obscuring hides from casual view; it is not
//! encryption.

use aes::Aes256;
use aes::cipher::{Array, BlockCipherEncrypt, KeyInit};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// rclone's `cryptKey` (fs/config/obscure/obscure.go).
const KEY: [u8; 32] = [
    0x9c, 0x93, 0x5b, 0x48, 0x73, 0x0a, 0x55, 0x4d, 0x6b, 0xfd, 0x7c, 0x63, 0xc8, 0x86, 0xa9, 0x2b, 0xd3, 0x90, 0x19,
    0x8e, 0xb8, 0x12, 0x8a, 0xfb, 0xf4, 0xde, 0x16, 0x2b, 0x8b, 0x95, 0xf6, 0x38,
];

/// `clear` obscured as rclone stores it. rclone obscures passwords set as
/// config parameters itself, but not answers to its mid-flow questions.
pub fn obscure(clear: &str) -> String {
    let mut iv = [0u8; 16];
    getrandom::fill(&mut iv).expect("system RNG unavailable");
    let mut buf = iv.to_vec();
    buf.extend(ctr(iv, clear.as_bytes()));
    URL_SAFE_NO_PAD.encode(buf)
}

/// The clear text of an obscured value; `None` if it isn't one.
pub fn reveal(obscured: &str) -> Option<String> {
    let buf = URL_SAFE_NO_PAD.decode(obscured.trim()).ok()?;
    let (iv, data) = buf.split_first_chunk::<16>()?;
    String::from_utf8(ctr(*iv, data)).ok()
}

/// AES-256-CTR with a big-endian 128-bit counter starting at `iv` (Go's
/// `cipher.NewCTR`); encrypts and decrypts alike.
fn ctr(iv: [u8; 16], data: &[u8]) -> Vec<u8> {
    let cipher = Aes256::new(&KEY.into());
    let mut counter = u128::from_be_bytes(iv);
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(16) {
        let mut block = Array::from(counter.to_be_bytes());
        cipher.encrypt_block(&mut block);
        out.extend(chunk.iter().zip(block.iter()).map(|(c, k)| c ^ k));
        counter = counter.wrapping_add(1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveals_what_rclone_obscured() {
        // From `rclone obscure 'p@ss wörd'` (1.76.1).
        assert_eq!(reveal("Ecd7_xoZS0VWwEBWqjqrODFqISgOFa7neJ4").as_deref(), Some("p@ss wörd"));
        assert_eq!(reveal("plain text"), None);
        assert_eq!(reveal(""), None);
    }

    #[test]
    fn obscure_round_trips_with_a_fresh_iv() {
        let long = "a password longer than one sixteen-byte block";
        assert_eq!(reveal(&obscure(long)).as_deref(), Some(long));
        assert_ne!(obscure("x"), obscure("x"));
    }
}
