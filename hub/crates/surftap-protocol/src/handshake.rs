use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Access, SnapshotResult, ToolErrorCode};

/// Version carried in `hello` and `hello_ack`. Additive optional fields do not
/// bump it; breaking changes do.
pub const PROTOCOL_VERSION: u32 = 2;

/// Domain-separation labels; the hub and extension sign different transcripts.
pub const HUB_SIG_LABEL: &str = "surftap-hub-v1";
pub const EXT_SIG_LABEL: &str = "surftap-ext-v1";

/// Messages the extension sends. The hub tolerates unknown fields here so a
/// newer extension can add optional fields without a version bump.
///
/// Nonces, public keys, and signatures are base64url without padding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ExtensionMessage {
    Hello {
        protocol_version: u32,
        instance_id: String,
        ext_nonce: String,
        meta: ExtensionMeta,
    },
    Auth {
        ext_sig: String,
    },
    /// Starts pairing. `extCommit` is SHA-256 over the commitment label and
    /// the extension nonce, which stays secret until `pair_confirm`.
    PairHello {
        protocol_version: u32,
        ext_public_key: String,
        ext_commit: String,
        machine: String,
        profile: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alias: Option<String>,
        meta: ExtensionMeta,
    },
    PairConfirm {
        ext_nonce: String,
        ext_mac: String,
    },
    /// Keepalive after `ready`; the hub answers `pong`. Traffic at least every
    /// 30 seconds keeps a Chrome MV3 service worker (and its socket) alive.
    Ping,
    /// Answers `call` with the tool's result.
    CallResult {
        call_id: u32,
        result: serde_json::Value,
    },
    /// Part of a result too large for one message: consecutive pieces of the
    /// result's JSON text. The piece with `last` completes the answer.
    CallResultPart {
        call_id: u32,
        data: String,
        last: bool,
    },
    /// The call needs the user's approval in the browser. The final
    /// `call_result` or `call_error` for this `callId` follows once the user
    /// decides or the prompt expires, which can take minutes. Identical
    /// retries share a `requestId` and its answer.
    CallPending {
        call_id: u32,
        request_id: String,
        /// ISO 8601.
        expires_at: String,
    },
    /// The browser's access settings, unlock window, pause, and pending
    /// approvals, sent after `ready` and whenever they change. For display
    /// only; the browser enforces access itself.
    Status {
        access: Access,
        pending_approvals: u32,
    },
    /// Part of a snapshot for the hub to save while a call runs:
    /// consecutive pieces of a `SnapshotData` JSON text. After the piece
    /// with `last`, the hub answers `snapshot_saved` or `snapshot_failed`
    /// for the same `callId`.
    SnapshotPart {
        call_id: u32,
        data: String,
        last: bool,
    },
    /// Answers `call` when the tool could not run.
    CallError {
        call_id: u32,
        code: ToolErrorCode,
        message: String,
    },
}

/// Self-reported and informational only; never grants access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionMeta {
    pub extension_version: String,
    pub browser: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_label: Option<String>,
}

/// Messages the hub sends. The extension rejects unknown fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum HubMessage {
    HelloAck {
        protocol_version: u32,
        hub_id: String,
        hub_version: String,
        hub_nonce: String,
        hub_sig: String,
    },
    Ready {
        target_key: String,
    },
    PairHelloAck {
        protocol_version: u32,
        hub_id: String,
        hub_public_key: String,
        hub_nonce: String,
        hub_mac: String,
    },
    /// Sent once the operator approves at the hub; the extension then
    /// reconnects with the normal handshake.
    PairComplete {
        target_key: String,
    },
    /// Answers `ping`.
    Pong,
    /// Asks the extension to run a tool after `ready`. `tool` is a string so
    /// an older extension can answer `unknown_tool` instead of rejecting the
    /// message; `caller` names the MCP token for display, and `caller_id`
    /// identifies that token for good, since a name can be reused after the
    /// token is revoked.
    Call {
        call_id: u32,
        tool: String,
        caller: String,
        caller_id: String,
        args: serde_json::Value,
    },
    /// The snapshot sent for this call is saved.
    SnapshotSaved {
        call_id: u32,
        snapshot: SnapshotResult,
    },
    /// The snapshot sent for this call could not be saved; a call that
    /// changes bookmarks must not go ahead.
    SnapshotFailed {
        call_id: u32,
        message: String,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    UnsupportedVersion,
    RepairNeeded,
    AuthFailed,
    InvalidMessage,
    Timeout,
    /// No pairing session is open, or it expired or was burned.
    PairingUnavailable,
    /// Bad MAC or commitment.
    PairingFailed,
    /// The operator declined at the hub.
    PairingRejected,
}

/// Bytes the hub signs in `hello_ack`.
pub fn hub_transcript(ext_nonce: &[u8], hub_nonce: &[u8], instance_id: &str) -> Vec<u8> {
    transcript(&[
        HUB_SIG_LABEL.as_bytes(),
        ext_nonce,
        hub_nonce,
        instance_id.as_bytes(),
    ])
}

/// Bytes the extension signs in `auth`.
pub fn ext_transcript(ext_nonce: &[u8], hub_nonce: &[u8], hub_id: &str) -> Vec<u8> {
    transcript(&[
        EXT_SIG_LABEL.as_bytes(),
        ext_nonce,
        hub_nonce,
        hub_id.as_bytes(),
    ])
}

/// Each field is prefixed with its length as a big-endian u32, so no field
/// boundary is ambiguous.
pub(crate) fn transcript(fields: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(fields.iter().map(|f| 4 + f.len()).sum());
    for field in fields {
        let len = u32::try_from(field.len()).expect("transcript field exceeds u32::MAX bytes");
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(field);
    }
    out
}
