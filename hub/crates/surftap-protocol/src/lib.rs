use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

mod handshake;
mod identity;
mod pairing;
mod schema;
mod tools;

pub use handshake::{
    EXT_SIG_LABEL, ErrorCode, ExtensionMessage, ExtensionMeta, HUB_SIG_LABEL, HubMessage,
    PROTOCOL_VERSION, ext_transcript, hub_transcript,
};
pub use identity::{hub_id, instance_id};
pub use pairing::{
    PAIR_CODE_LABEL, PAIR_COMMIT_LABEL, PAIR_EXT_MAC_LABEL, PAIR_HUB_MAC_LABEL, PairingSecret,
    PairingTranscript, encode_pairing_secret, pair_commit, pairing_string,
};
pub use schema::protocol_schema;
pub use tools::{
    Access, BackupArgs, BackupData, BackupResult, BatchArgs, BatchError, BatchOp, BatchOpKind,
    BatchOutcome, BatchResult, BatchStatus, BookmarkRoot, Capabilities, Capability,
    CapabilitySetting, CapabilitySettings, CreateArgs, DeleteArgs, DuplicateGroup, FolderLimits,
    GetArgs, GetChildrenArgs, GetTreeArgs, MAX_BATCH_OPERATIONS, MoveArgs, MutationResult,
    NodesResult, Pause, PolicyConfig, RootOverride, RootStorage, SearchArgs, SearchResult,
    ToolErrorCode, Unlock, UpdateArgs,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RootRole {
    Bar,
    Other,
    Menu,
    Mobile,
    /// Set by an administrator; always read-only.
    Managed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BookmarkKind {
    Bookmark,
    Folder,
    Separator,
}

/// A bookmark, folder, or separator as tools return it. Like every
/// extension message, unknown fields are tolerated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub index: u32,
    pub kind: BookmarkKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<RootRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<RootStorage>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_added: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<BookmarkNode>>,
    /// Only in backups: a folder the user protected, standing in for it
    /// with an empty title and nothing inside.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub protected: bool,
    /// Only on top-level folders: the browser refuses changes in it, as the
    /// roots report says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum UnlockDuration {
    #[serde(rename = "1m")]
    OneMinute,
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "10m")]
    TenMinutes,
    #[serde(rename = "30m")]
    ThirtyMinutes,
    #[serde(rename = "1h")]
    OneHour,
}

impl UnlockDuration {
    pub const fn as_secs(self) -> u64 {
        match self {
            Self::OneMinute => 60,
            Self::FiveMinutes => 300,
            Self::TenMinutes => 600,
            Self::ThirtyMinutes => 1_800,
            Self::OneHour => 3_600,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TargetIdentity {
    pub instance_id: String,
    pub machine: String,
    pub browser: String,
    pub profile: String,
    pub slug: String,
    pub display_name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// Removes ASCII whitespace, `-`, and `_`, then lowercases ASCII letters, so
/// "Mac Mini", "mac-mini", and "macmini" resolve to the same lookup key.
///
/// Non-ASCII characters pass through unchanged. The TypeScript twin in
/// `extensions/webext/src/protocol.ts` must produce identical output; Unicode
/// case folding differs between Rust and JavaScript, so neither side applies it.
pub fn normalize_target_key(input: &str) -> String {
    input
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-' && *c != '_')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}
