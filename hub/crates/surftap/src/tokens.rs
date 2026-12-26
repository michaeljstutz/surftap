//! Named MCP tokens: `stp_` plus 256 random bits, shown once and stored as
//! SHA-256 hashes.

use std::io;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use data_encoding::{BASE32_NOPAD, BASE64URL_NOPAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Hub;
use crate::store::{self, StoredToken};

pub const TOKEN_PREFIX: &str = "stp_";
/// How stale a saved last-use time may get before a call rewrites it.
const LAST_USED_RESOLUTION: Duration = Duration::from_secs(60);
const MAX_NAME_LEN: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenSummary {
    pub name: String,
    /// Unix seconds.
    pub created_at: u64,
    /// Unix seconds, accurate to about a minute.
    pub last_used_at: Option<u64>,
}

/// A newly created token; the secret is never shown again.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedToken {
    pub name: String,
    pub token: String,
}

/// A request's token, by name for logs and by hash for revalidation.
#[derive(Debug, Clone)]
pub(crate) struct Authenticated {
    pub name: String,
    hash: [u8; 32],
}

impl Authenticated {
    /// A stable ID for this token that reveals nothing about its secret.
    /// Unlike the name, it never passes to a later token.
    pub fn id(&self) -> String {
        let digest = Sha256::new()
            .chain_update(b"surftap caller id\0")
            .chain_update(self.hash)
            .finalize();
        format!(
            "tok_{}",
            BASE32_NOPAD.encode(&digest[..10]).to_ascii_lowercase()
        )
    }
}

#[derive(Debug)]
pub enum TokenError {
    Invalid(String),
    Taken,
    Io(io::Error),
}

/// Names appear in logs and approval prompts: 1-64 ASCII letters, digits,
/// `.`, `_`, or `-`, starting with a letter or digit.
pub fn valid_token_name(name: &str) -> bool {
    name.len() <= MAX_NAME_LEN
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn hash(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Hub {
    pub fn create_token(&self, name: &str) -> Result<CreatedToken, TokenError> {
        if !valid_token_name(name) {
            return Err(TokenError::Invalid(format!(
                "token name must be 1-{MAX_NAME_LEN} letters, digits, `.`, `_`, or `-`, starting with a letter or digit"
            )));
        }
        let mut tokens = self.tokens.lock().unwrap();
        if tokens.iter().any(|t| t.name == name) {
            return Err(TokenError::Taken);
        }
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|err| TokenError::Io(io::Error::other(err)))?;
        let token = format!("{TOKEN_PREFIX}{}", BASE64URL_NOPAD.encode(&secret));
        let mut updated = tokens.clone();
        updated.push(StoredToken {
            name: name.to_owned(),
            hash: hash(&token),
            created_at: unix_now(),
            last_used_at: None,
        });
        store::save_tokens(&self.data_dir, &updated).map_err(TokenError::Io)?;
        *tokens = updated;
        Ok(CreatedToken {
            name: name.to_owned(),
            token,
        })
    }

    /// Tokens sorted by name.
    pub fn tokens(&self) -> Vec<TokenSummary> {
        let mut all: Vec<TokenSummary> = self
            .tokens
            .lock()
            .unwrap()
            .iter()
            .map(|t| TokenSummary {
                name: t.name.clone(),
                created_at: t.created_at,
                last_used_at: t.last_used_at,
            })
            .collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all
    }

    /// Returns false if no token has that name.
    pub fn revoke_token(&self, name: &str) -> io::Result<bool> {
        let mut tokens = self.tokens.lock().unwrap();
        let mut updated = tokens.clone();
        updated.retain(|t| t.name != name);
        if updated.len() == tokens.len() {
            return Ok(false);
        }
        store::save_tokens(&self.data_dir, &updated)?;
        *tokens = updated;
        Ok(true)
    }

    /// The token `secret` belongs to, recording its use.
    pub(crate) fn authenticate_token(&self, secret: &str) -> Option<Authenticated> {
        if !secret.starts_with(TOKEN_PREFIX) {
            return None;
        }
        let presented = hash(secret);
        let mut tokens = self.tokens.lock().unwrap();
        let token = tokens.iter_mut().find(|t| t.hash == presented)?;
        let name = token.name.clone();
        let now = unix_now();
        let stale = token
            .last_used_at
            .is_none_or(|last| now.saturating_sub(last) >= LAST_USED_RESOLUTION.as_secs());
        if stale {
            // Recorded in memory even if the save fails, so a failing disk
            // is retried once per resolution period, not on every call.
            token.last_used_at = Some(now);
            if let Err(err) = store::save_tokens(&self.data_dir, &tokens) {
                tracing::warn!(%err, token = %name, "could not save token last-use time");
            }
        }
        Some(Authenticated {
            name,
            hash: presented,
        })
    }

    /// Whether the token `authenticated` came from is still valid.
    pub(crate) fn token_valid(&self, authenticated: &Authenticated) -> bool {
        self.tokens
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.hash == authenticated.hash)
    }
}

#[cfg(test)]
mod tests {
    use super::valid_token_name;

    #[test]
    fn token_names_are_log_safe() {
        for good in ["claude-code", "codex.laptop", "a", "A_1", &"x".repeat(64)] {
            assert!(valid_token_name(good), "{good}");
        }
        for bad in ["", "-lead", ".x", "has space", "a/b", "é", &"x".repeat(65)] {
            assert!(!valid_token_name(bad), "{bad}");
        }
    }
}
