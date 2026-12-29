//! Results of tool calls the hub forwards to an extension. The hub tolerates
//! unknown fields here, as in every extension message.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{BookmarkKind, BookmarkNode, RootRole};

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
    /// Absent from extensions older than the access gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Access>,
}

/// What a browser offers, as `Capabilities.access` and in the policy
/// document. Bookmark tools need `read`, `write`, or `delete`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Capability {
    Read,
    Write,
    Delete,
}

/// When a capability may run. The browser enforces this, never the hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySetting {
    /// Always rejected.
    NotOffered,
    /// Runs while the user has unlocked it; otherwise asks the user.
    Prompt,
    /// Runs while the user has unlocked it; otherwise rejected.
    Silent,
    /// Runs without asking, unless paused.
    Always,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CapabilitySettings {
    pub read: CapabilitySetting,
    pub write: CapabilitySetting,
    pub delete: CapabilitySetting,
}

/// The extension's stored policy document. Versioned so it can be exported
/// and imported later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyConfig {
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    pub capabilities: CapabilitySettings,
    /// IDs of folders, below the top-level ones, that agents never see or
    /// change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 100))]
    pub protected_folders: Vec<String>,
    /// Changes the user made to how top-level folders are detected.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 50))]
    pub root_overrides: Vec<RootOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_limits: Option<FolderLimits>,
}

/// IDs of the folders the user limits a capability to. A capability with no
/// list is allowed in any folder; one with an empty list, in none. Items may
/// be created in a listed folder and changed anywhere inside it, but the
/// listed folder itself cannot be changed.
// Strict only in the schema: an extension must refuse a stored limit it does
// not know, while the hub tolerates new fields in a browser's report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FolderLimits {
    /// Where `write` is allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 100))]
    pub write: Option<Vec<String>>,
    /// Where `delete` is allowed. Items outside these folders cannot be
    /// moved into them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 100))]
    pub delete: Option<Vec<String>>,
}

/// The user's change to one top-level folder. An override can take
/// writing away but only gives it by giving a role: managed bookmarks and
/// folders the browser marks unmodifiable stay read-only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RootOverride {
    /// Browser-native ID of the top-level folder.
    #[schemars(length(min = 1))]
    pub id: String,
    /// Used in place of the detected role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<RootRole>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// Agents see nothing in it, as with a protected folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

/// The browser's access settings and any open unlock window or pause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Access {
    pub settings: CapabilitySettings,
    /// Leaves out folders that agents cannot see or change anyway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_limits: Option<FolderLimits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlock: Option<Unlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause: Option<Pause>,
}

/// An unlock window the user opened in the browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Unlock {
    pub capabilities: Vec<Capability>,
    /// ISO 8601.
    pub expires_at: String,
}

/// Every capability is blocked while paused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Pause {
    /// ISO 8601; absent when paused until the user resumes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
}

/// `bookmarks_get_tree` arguments, after the hub removes `target`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetTreeArgs {
    /// Start at this folder instead of the whole tree. Give at most one of
    /// `folderId` and `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    /// Start at the folder with this exact path, e.g. `/bar/Dev`. Escape `/`
    /// in a title as `\/` and `\` as `\\`; an empty title is `""` and a
    /// title of exactly `""` is `\"\"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Folder levels to expand below the start, up to 40; 0 returns only the
    /// start with `childCount`. Without it, every level is expanded, and a
    /// tree nested deeper than 40 levels is an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(max = 40))]
    pub max_depth: Option<u32>,
    /// `false` returns only folders, each with `childCount`, to map a large
    /// tree cheaply. Defaults to `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_bookmarks: Option<bool>,
}

/// `bookmarks_get_children` arguments, after the hub removes `target`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetChildrenArgs {
    /// The folder to list. Give exactly one of `folderId` and `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    /// The folder's exact path, e.g. `/other/Research`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// `bookmarks_get` arguments, after the hub removes `target`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetArgs {
    #[schemars(length(min = 1, max = 1000))]
    pub ids: Vec<String>,
}

/// `bookmarks_search` arguments, after the hub removes `target`. Every
/// given filter must match.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchArgs {
    /// Words that must all appear in the title or URL, ignoring case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// An exact URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// A host name; also matches its subdomains.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// Only items inside the folder with this exact path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<BookmarkKind>,
    /// Return groups of bookmarks that share a URL instead of `nodes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub find_duplicates: Option<bool>,
    /// At most this many nodes or groups; 100 by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<u32>,
}

/// Nodes from `bookmarks_get_tree`, `bookmarks_get_children`, and
/// `bookmarks_get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NodesResult {
    pub nodes: Vec<BookmarkNode>,
}

/// `bookmarks_backup` arguments, after the hub removes `target`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupArgs {
    /// Saved with the backup to say why it was taken; up to 200 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 200))]
    pub note: Option<String>,
}

/// What the browser sends the hub to save, before a call changes anything or
/// for `bookmarks_backup`: every node, flat and in tree order, each
/// without `children`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackupData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 200))]
    pub note: Option<String>,
    pub nodes: Vec<BookmarkNode>,
}

/// A backup the hub saved; also the `bookmarks_backup` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackupResult {
    pub backup_id: String,
    pub folder_count: u32,
    pub bookmark_count: u32,
}

/// `bookmarks_create` arguments, after the hub removes `target`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateArgs {
    /// The folder to create it in.
    pub parent_id: String,
    pub title: String,
    /// An `http` or `https` URL for a bookmark; without it, a folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Position among the folder's children; the end by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
}

/// `bookmarks_update` arguments, after the hub removes `target`. Give at
/// least one of `title` and `url`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateArgs {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// A new `http` or `https` URL; bookmarks only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// `bookmarks_move` arguments, after the hub removes `target`. Give at least
/// one of `parentId` and `index`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveArgs {
    pub id: String,
    /// The destination folder; the current one by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// Its position in the destination once moved, counting from 0; the end
    /// by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
}

/// `bookmarks_delete` arguments, after the hub removes `target`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteArgs {
    pub id: String,
    /// Required to delete a folder that is not empty. Defaults to `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recursive: Option<bool>,
}

/// What `bookmarks_create`, `bookmarks_update`, `bookmarks_move`, and
/// `bookmarks_delete` changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MutationResult {
    /// The node after the change; for a delete, as it was before.
    pub node: BookmarkNode,
    /// The backup saved before the change, to restore from. Creates do not
    /// take one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_id: Option<String>,
}

/// The most operations one `bookmarks_batch` call may hold.
pub const MAX_BATCH_OPERATIONS: usize = 5000;

/// `bookmarks_batch` arguments, after the hub removes `target`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BatchArgs {
    /// Run in order, at most 5,000.
    #[schemars(length(min = 1, max = MAX_BATCH_OPERATIONS))]
    pub operations: Vec<BatchOp>,
    /// Check the operations and return the planned changes with paths,
    /// changing nothing. Needs only read access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry_run: Option<bool>,
    /// Stop at the first operation that fails; `true` by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_on_error: Option<bool>,
}

/// One step of `bookmarks_batch`. Any `id` or `parentId` may name an earlier
/// create's `ref` instead of a browser ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BatchOp {
    Create {
        /// A name such as `$daily` for later operations to use as an ID.
        #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
        #[schemars(regex(pattern = r"^\$[A-Za-z0-9_-]{1,64}$"))]
        reference: Option<String>,
        parent_id: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u32>,
    },
    Update {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    Move {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u32>,
    },
    Delete {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recursive: Option<bool>,
    },
}

/// What `bookmarks_batch` did or, in a dry run, would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BatchResult {
    /// One per operation attempted, in order; after a failure with
    /// `stopOnError`, the rest are absent.
    pub operations: Vec<BatchOutcome>,
    /// Every operation was applied or, in a dry run, would be.
    pub complete: bool,
    /// The backup saved before the batch, to restore from. Dry runs and
    /// batches of only creates do not take one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BatchOutcome {
    pub index: u32,
    pub op: BatchOpKind,
    pub status: BatchStatus,
    /// The create's `ref`, if it declared one.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// The node after the operation; for a delete, as it was before. In a
    /// dry run, a node not yet created has its `ref` or a placeholder as ID.
    /// Left out of later outcomes when the nodes would make the result too
    /// large to return; read them again instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<BookmarkNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<BatchError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchOpKind {
    Create,
    Update,
    Move,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BatchStatus {
    /// A dry run checked it.
    Planned,
    Applied,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BatchError {
    pub code: ToolErrorCode,
    pub message: String,
}

/// `bookmarks_search` matches, in tree order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SearchResult {
    #[serde(default)]
    pub nodes: Vec<BookmarkNode>,
    /// With `findDuplicates`: bookmarks grouped by shared URL.
    #[serde(default)]
    pub duplicates: Vec<DuplicateGroup>,
    /// More matched than `limit`.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DuplicateGroup {
    pub url: String,
    pub nodes: Vec<BookmarkNode>,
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
    /// Hidden by the user: agents see nothing in it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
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
    /// The browser does not offer the tool's capability.
    NotOffered,
    /// The user paused all access in the browser.
    Paused,
    /// The capability runs only while the user has unlocked it.
    Locked,
    /// The capability needs the user to unlock it in the browser first.
    ApprovalRequired,
    /// The user denied the request in the browser.
    Denied,
    /// Nobody approved the request before its prompt expired.
    Expired,
    /// The browser already has as many approval prompts open as it allows.
    TooManyPending,
    /// No bookmark or folder has this ID or path.
    NotFound,
    /// A path matches more than one folder; the message lists their IDs.
    AmbiguousPath,
    /// The node is a root, or inside a root the browser does not let
    /// extensions change, such as managed bookmarks.
    ReadOnly,
    /// The folder has children and `recursive` was not set; the message
    /// gives `childCount`.
    NotEmpty,
    /// The hub could not save the backup taken before a change, so nothing
    /// changed.
    BackupFailed,
    /// The bookmarks a change would remove changed while its backup was
    /// saved, so nothing changed; read them again and retry.
    Conflict,
    /// A batch has more than 5,000 operations.
    BatchTooLarge,
}
