use data_encoding::BASE32_NOPAD;
use sha2::{Digest, Sha256};

/// `tgt_` plus the key fingerprint. A new extension key is a new identity.
pub fn instance_id(public_key: &[u8; 32]) -> String {
    format!("tgt_{}", fingerprint(public_key))
}

/// `hub_` plus the key fingerprint.
pub fn hub_id(public_key: &[u8; 32]) -> String {
    format!("hub_{}", fingerprint(public_key))
}

/// Lowercase base32 of the first 10 bytes (80 bits) of SHA-256: 16 characters.
fn fingerprint(public_key: &[u8; 32]) -> String {
    let digest = Sha256::digest(public_key);
    BASE32_NOPAD.encode(&digest[..10]).to_ascii_lowercase()
}
