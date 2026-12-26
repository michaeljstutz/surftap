use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

use crate::handshake::transcript;

/// Domain-separation labels for the pairing commitment, MACs, and code.
pub const PAIR_COMMIT_LABEL: &str = "surftap-pair-commit-v1";
pub const PAIR_HUB_MAC_LABEL: &str = "surftap-pair-hub-v1";
pub const PAIR_EXT_MAC_LABEL: &str = "surftap-pair-ext-v1";
pub const PAIR_CODE_LABEL: &str = "surftap-pair-code-v1";

/// 80-bit one-time pairing secret.
pub type PairingSecret = [u8; 10];

/// Crockford base32: no I, L, O, or U.
const SECRET_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// The secret as 16 Crockford base32 characters in dash-separated groups of
/// four, e.g. `7K2M-QX9D-4HRT-W8NP`.
pub fn encode_pairing_secret(secret: &PairingSecret) -> String {
    let bits = secret
        .iter()
        .fold(0u128, |acc, &b| (acc << 8) | u128::from(b));
    let mut out = String::with_capacity(19);
    for i in 0..16 {
        if i > 0 && i % 4 == 0 {
            out.push('-');
        }
        let index = (bits >> (75 - 5 * i)) & 31;
        out.push(char::from(SECRET_ALPHABET[index as usize]));
    }
    out
}

/// What the user pastes into the extension: the hub's WebSocket URL with the
/// secret in the fragment, e.g. `wss://hub.example.ts.net/ws#7K2M-QX9D-4HRT-W8NP`.
pub fn pairing_string(ws_url: &str, secret: &PairingSecret) -> String {
    format!("{ws_url}#{}", encode_pairing_secret(secret))
}

/// Commitment to the extension nonce, sent in `pair_hello` and opened in
/// `pair_confirm`. Committing before the hub picks its nonce stops a
/// man-in-the-middle from grinding nonces until both confirmation codes match.
pub fn pair_commit(ext_nonce: &[u8; 32]) -> [u8; 32] {
    Sha256::digest(transcript(&[PAIR_COMMIT_LABEL.as_bytes(), ext_nonce])).into()
}

/// Everything both sides MAC and hash during pairing. `browser` comes from
/// `meta`; with `machine` and `profile` it forms the target's slug, so it is
/// authenticated here. An absent alias is encoded as an empty field.
#[derive(Debug, Clone, Copy)]
pub struct PairingTranscript<'a> {
    pub hub_id: &'a str,
    pub hub_public_key: &'a [u8; 32],
    pub instance_id: &'a str,
    pub ext_public_key: &'a [u8; 32],
    pub ext_commit: &'a [u8; 32],
    pub hub_nonce: &'a [u8; 32],
    pub machine: &'a str,
    pub browser: &'a str,
    pub profile: &'a str,
    pub alias: Option<&'a str>,
}

impl PairingTranscript<'_> {
    /// Bytes behind the hub's MAC in `pair_hello_ack`.
    pub fn hub_mac_input(&self) -> Vec<u8> {
        self.bytes(PAIR_HUB_MAC_LABEL, None)
    }

    /// Bytes behind the extension's MAC in `pair_confirm`.
    pub fn ext_mac_input(&self, ext_nonce: &[u8; 32]) -> Vec<u8> {
        self.bytes(PAIR_EXT_MAC_LABEL, Some(ext_nonce))
    }

    /// Bytes hashed into the confirmation code.
    pub fn code_input(&self, ext_nonce: &[u8; 32]) -> Vec<u8> {
        self.bytes(PAIR_CODE_LABEL, Some(ext_nonce))
    }

    pub fn hub_mac(&self, secret: &PairingSecret) -> [u8; 32] {
        mac(secret, &self.hub_mac_input())
    }

    pub fn ext_mac(&self, secret: &PairingSecret, ext_nonce: &[u8; 32]) -> [u8; 32] {
        mac(secret, &self.ext_mac_input(ext_nonce))
    }

    /// Checks the opened commitment and the extension's MAC, the latter in
    /// constant time.
    pub fn verify_ext(&self, secret: &PairingSecret, ext_nonce: &[u8; 32], ext_mac: &[u8]) -> bool {
        if pair_commit(ext_nonce) != *self.ext_commit {
            return false;
        }
        let mut verifier = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC takes any key");
        verifier.update(&self.ext_mac_input(ext_nonce));
        verifier.verify_slice(ext_mac).is_ok()
    }

    /// Six decimal digits both sides show for the user to compare.
    pub fn confirmation_code(&self, ext_nonce: &[u8; 32]) -> String {
        let digest = Sha256::digest(self.code_input(ext_nonce));
        let value = u32::from_be_bytes(digest[..4].try_into().unwrap());
        format!("{:06}", value % 1_000_000)
    }

    fn bytes(&self, label: &str, ext_nonce: Option<&[u8; 32]>) -> Vec<u8> {
        let mut fields: Vec<&[u8]> = vec![
            label.as_bytes(),
            self.hub_id.as_bytes(),
            self.hub_public_key,
            self.instance_id.as_bytes(),
            self.ext_public_key,
            self.ext_commit,
            self.hub_nonce,
            self.machine.as_bytes(),
            self.browser.as_bytes(),
            self.profile.as_bytes(),
            self.alias.unwrap_or("").as_bytes(),
        ];
        if let Some(nonce) = ext_nonce {
            fields.push(nonce);
        }
        transcript(&fields)
    }
}

fn mac(secret: &PairingSecret, input: &[u8]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC takes any key");
    mac.update(input);
    mac.finalize().into_bytes().into()
}
