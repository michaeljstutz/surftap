//! Results of tool calls the hub forwards to an extension. The hub tolerates
//! unknown fields here, as in every extension message.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::RootRole;

/// `surftap_get_capabilities`: what this browser offers and how its bookmark
/// roots map to paths. Never includes bookmark contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// Feature areas this extension implements, e.g. `bookmarks`.
    pub modules: Vec<String>,
    pub roots: Vec<BookmarkRoot>,
    /// Duplicate role folders, unknown roots, and similar surprises.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// A top-level bookmark folder, such as the bookmarks bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkRoot {
    /// Browser-native ID.
    pub id: String,
    pub title: String,
    /// `/bar`, `/bar.account`, or `/x-<id>` for a root with no known role.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<RootRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<RootStorage>,
    pub read_only: bool,
    /// Chromium's `folderType`, as reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_type: Option<String>,
    /// Chromium's `syncing`, as reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub syncing: Option<bool>,
}

/// Whether a root syncs with the browser account or stays on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RootStorage {
    Account,
    Local,
}

/// Why an extension could not complete a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolErrorCode {
    /// The extension has no handler for this tool (e.g. it is older than the hub).
    UnknownTool,
    InvalidArgs,
    /// The handler failed, e.g. a browser API call threw.
    Internal,
}
