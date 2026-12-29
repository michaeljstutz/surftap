//! Named MCP tokens: `stp_` plus 256 random bits, shown once and stored as
//! SHA-256 hashes.

use std::collections::BTreeSet;
use std::fmt;
use std::io;
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use data_encoding::{BASE32_NOPAD, BASE64URL_NOPAD};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use surftap_protocol::Capability;

use crate::store::{self, StoredToken};
use crate::{Hub, UpdateError};

pub const TOKEN_PREFIX: &str = "stp_";
/// How stale a saved last-use time may get before a call rewrites it.
const LAST_USED_RESOLUTION: Duration = Duration::from_secs(60);
const MAX_NAME_LEN: usize = 64;

/// What a token may ask browsers to do. Each browser's own settings and
/// approvals still apply on top, so this only ever narrows a call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TokenAccess(Vec<Capability>);

impl TokenAccess {
    /// Always includes read: changes address bookmarks by the IDs reads give.
    pub fn new(write: bool, delete: bool) -> Self {
        let mut allowed = vec![Capability::Read];
        if write {
            allowed.push(Capability::Write);
        }
        if delete {
            allowed.push(Capability::Delete);
        }
        Self(allowed)
    }

    /// For tokens saved before access was recorded, which could do anything.
    pub(crate) fn full() -> Self {
        Self::new(true, true)
    }

    pub fn allows(&self, capability: Capability) -> bool {
        self.0.contains(&capability)
    }
}

impl From<TokenAccess> for Vec<Capability> {
    fn from(access: TokenAccess) -> Self {
        access.0
    }
}

pub(crate) fn capability_name(capability: Capability) -> &'static str {
    match capability {
        Capability::Read => "read",
        Capability::Write => "write",
        Capability::Delete => "delete",
    }
}

/// `read,write`, as `FromStr` reads it.
impl fmt::Display for TokenAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<_> = self.0.iter().copied().map(capability_name).collect();
        f.write_str(&names.join(","))
    }
}

impl FromStr for TokenAccess {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let (mut write, mut delete) = (false, false);
        for name in text.split(',') {
            match name.trim() {
                "read" => {}
                "write" => write = true,
                "delete" => delete = true,
                other => {
                    return Err(format!(
                        "unknown access {other:?}: use `read`, `write`, and `delete`, separated by commas"
                    ));
                }
            }
        }
        Ok(Self::new(write, delete))
    }
}

/// Which browsers a token may use: every one when `None`, else only these
/// `instanceId`s. An empty list allows no browser. Revoking a browser leaves
/// its ID listed, so a limit never empties or lifts by itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct TokenTargets(Option<BTreeSet<String>>);

/// Only an absent field, read as the default, means every browser; `null` is
/// an error rather than a lifted limit.
impl<'de> Deserialize<'de> for TokenTargets {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        BTreeSet::deserialize(deserializer).map(|ids| Self(Some(ids)))
    }
}

impl TokenTargets {
    pub fn all() -> Self {
        Self(None)
    }

    pub fn only(instance_ids: impl IntoIterator<Item = String>) -> Self {
        Self(Some(instance_ids.into_iter().collect()))
    }

    pub fn allows(&self, instance_id: &str) -> bool {
        self.0.as_ref().is_none_or(|ids| ids.contains(instance_id))
    }

    /// The listed `instanceId`s, or `None` when every browser is allowed.
    pub fn limit(&self) -> Option<&BTreeSet<String>> {
        self.0.as_ref()
    }

    pub(crate) fn is_all(&self) -> bool {
        self.0.is_none()
    }
}

/// `all` or comma-separated `instanceId`s, as `FromStr` reads it.
impl fmt::Display for TokenTargets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            None => f.write_str("all"),
            Some(ids) => f.write_str(&ids.iter().cloned().collect::<Vec<_>>().join(",")),
        }
    }
}

impl FromStr for TokenTargets {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        if text.trim() == "all" {
            return Ok(Self::all());
        }
        let ids: Vec<_> = text.split(',').map(|id| id.trim().to_owned()).collect();
        if ids.iter().any(|id| id.is_empty() || id == "all") {
            return Err("give instanceIds separated by commas, or `all`".to_owned());
        }
        Ok(Self::only(ids))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenSummary {
    pub name: String,
    pub access: TokenAccess,
    #[serde(default, skip_serializing_if = "TokenTargets::is_all")]
    pub targets: TokenTargets,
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
    pub access: TokenAccess,
    #[serde(default, skip_serializing_if = "TokenTargets::is_all")]
    pub targets: TokenTargets,
    pub token: String,
}

/// What a token may do, and in which browsers.
pub(crate) struct Grant {
    pub access: TokenAccess,
    pub targets: TokenTargets,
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
    pub fn create_token(
        &self,
        name: &str,
        access: TokenAccess,
        targets: TokenTargets,
    ) -> Result<CreatedToken, TokenError> {
        if !valid_token_name(name) {
            return Err(TokenError::Invalid(format!(
                "token name must be 1-{MAX_NAME_LEN} letters, digits, `.`, `_`, or `-`, starting with a letter or digit"
            )));
        }
        let mut tokens = self.tokens.lock().unwrap();
        if tokens.iter().any(|t| t.name == name) {
            return Err(TokenError::Taken);
        }
        self.check_targets(&targets, None)
            .map_err(TokenError::Invalid)?;
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|err| TokenError::Io(io::Error::other(err)))?;
        let token = format!("{TOKEN_PREFIX}{}", BASE64URL_NOPAD.encode(&secret));
        let mut updated = tokens.clone();
        updated.push(StoredToken {
            name: name.to_owned(),
            hash: hash(&token),
            created_at: unix_now(),
            last_used_at: None,
            access: access.clone(),
            targets: targets.clone(),
        });
        store::save_tokens(&self.data_dir, &updated).map_err(TokenError::Io)?;
        *tokens = updated;
        Ok(CreatedToken {
            name: name.to_owned(),
            access,
            targets,
            token,
        })
    }

    /// Refuses an empty limit and IDs that are neither paired nor already on
    /// the token's `current` limit.
    fn check_targets(
        &self,
        targets: &TokenTargets,
        current: Option<&TokenTargets>,
    ) -> Result<(), String> {
        let Some(ids) = targets.limit() else {
            return Ok(());
        };
        if ids.is_empty() {
            return Err(
                "choose at least one browser, or allow every browser; to stop a token entirely, revoke it"
                    .to_owned(),
            );
        }
        let listed = current.and_then(TokenTargets::limit);
        let unknown = ids.iter().find(|id| {
            !listed.is_some_and(|listed| listed.contains(*id)) && self.extension(id).is_none()
        });
        match unknown {
            Some(id) => Err(format!("no paired browser has instanceId {id:?}")),
            None => Ok(()),
        }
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
                access: t.access.clone(),
                targets: t.targets.clone(),
                created_at: t.created_at,
                last_used_at: t.last_used_at,
            })
            .collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all
    }

    /// Changes a token's access, browsers, or both; `None` keeps the current
    /// value. Applies to calls made from now on.
    pub fn update_token(
        &self,
        name: &str,
        access: Option<TokenAccess>,
        targets: Option<TokenTargets>,
    ) -> Result<(), UpdateError> {
        let mut tokens = self.tokens.lock().unwrap();
        let mut updated = tokens.clone();
        let token = updated
            .iter_mut()
            .find(|t| t.name == name)
            .ok_or(UpdateError::NotFound)?;
        if let Some(targets) = targets {
            self.check_targets(&targets, Some(&token.targets))
                .map_err(UpdateError::Invalid)?;
            token.targets = targets;
        }
        if let Some(access) = access {
            token.access = access;
        }
        store::save_tokens(&self.data_dir, &updated).map_err(UpdateError::Io)?;
        *tokens = updated;
        Ok(())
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

    /// What the token `authenticated` came from may do now, or `None` once
    /// it is revoked.
    pub(crate) fn token_grant(&self, authenticated: &Authenticated) -> Option<Grant> {
        self.tokens
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.hash == authenticated.hash)
            .map(|t| Grant {
                access: t.access.clone(),
                targets: t.targets.clone(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{TokenAccess, TokenTargets, valid_token_name};

    #[test]
    fn token_names_are_log_safe() {
        for good in ["claude-code", "codex.laptop", "a", "A_1", &"x".repeat(64)] {
            assert!(valid_token_name(good), "{good}");
        }
        for bad in ["", "-lead", ".x", "has space", "a/b", "é", &"x".repeat(65)] {
            assert!(!valid_token_name(bad), "{bad}");
        }
    }

    #[test]
    fn access_parses_and_always_includes_read() {
        for (text, shown) in [
            ("read", "read"),
            ("write", "read,write"),
            ("delete, read", "read,delete"),
            ("delete,write,write", "read,write,delete"),
        ] {
            let access: TokenAccess = text.parse().unwrap();
            assert_eq!(access.to_string(), shown, "{text}");
        }
        for bad in ["", "admin", "read write", "Read"] {
            assert!(bad.parse::<TokenAccess>().is_err(), "{bad}");
        }
    }

    #[test]
    fn targets_parse_and_only_all_is_unlimited() {
        for (text, shown) in [
            ("all", "all"),
            ("tgt_b, tgt_a,tgt_b", "tgt_a,tgt_b"),
            ("tgt_a", "tgt_a"),
        ] {
            let targets: TokenTargets = text.parse().unwrap();
            assert_eq!(targets.to_string(), shown, "{text}");
            assert_eq!(targets.allows("tgt_c"), text == "all", "{text}");
            assert!(targets.allows("tgt_a"), "{text}");
        }
        for bad in ["", ",", "tgt_a,", "all,all", "tgt_a,all"] {
            assert!(bad.parse::<TokenTargets>().is_err(), "{bad:?}");
        }
        assert!(!TokenTargets::only([]).allows("tgt_a"));
    }
}
