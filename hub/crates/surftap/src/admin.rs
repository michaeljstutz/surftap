use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use data_encoding::BASE64URL_NOPAD;
use serde::{Deserialize, Serialize};

use crate::approvals::{APPROVAL_TTL, Waited};
use crate::diff::{self, SnapshotDiff};
use crate::restore::{self, RestorePlan};
use crate::snapshots::{self, SnapshotSummary, StoredSnapshot};
use crate::tokens::{CreatedToken, TokenError, TokenSummary};
use crate::{CallError, CallOutcome, Hub, netscape};
use surftap_protocol::{BatchResult, MAX_BATCH_OPERATIONS, SnapshotResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartedPairing {
    /// Identifies this session in status and decision requests.
    pub session: u64,
    pub pairing_string: String,
    pub expires_in_secs: u64,
}

/// What the operator sees before approving. `browser` and the version fields
/// come from the extension's self-reported metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingRequest {
    pub instance_id: String,
    pub machine: String,
    pub browser: String,
    pub profile: String,
    pub alias: Option<String>,
    pub extension_version: String,
    pub browser_version: Option<String>,
    pub os: Option<String>,
    pub code: String,
    /// An older instance with the same slug that approval revokes.
    pub replaces: Option<Replaced>,
    /// The target `alias` already names; approval pairs without the alias.
    pub alias_taken_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Replaced {
    pub instance_id: String,
    pub slug: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PairingStatus {
    /// A newer session replaced this one.
    Superseded,
    Waiting {
        expires_in_secs: u64,
    },
    Pending {
        request: Box<PairingRequest>,
    },
    Approved {
        target_key: String,
    },
    Rejected,
    Expired,
    Burned,
    Cancelled,
    Failed,
}

/// A one-time link that signs a browser in to the admin web UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginLink {
    pub url: String,
    pub expires_in_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetSummary {
    pub instance_id: String,
    pub slug: String,
    pub display_name: String,
    pub aliases: Vec<String>,
    pub online: bool,
}

pub(crate) fn router(hub: Arc<Hub>) -> Router<Arc<Hub>> {
    Router::new()
        .route("/pairing", post(start_pairing))
        .route("/pairing/{session}", get(pairing_status))
        .route("/pairing/{session}/approve", post(approve))
        .route("/pairing/{session}/reject", post(reject))
        .route("/targets", get(targets))
        .route("/targets/{instance_id}", delete(revoke))
        .route("/login-links", post(login_link))
        .route("/sessions", delete(logout_all))
        .route("/tokens", get(tokens))
        .route("/tokens/{name}", post(create_token).delete(revoke_token))
        .route("/snapshots", get(snapshots))
        .route("/targets/{instance_id}/snapshot", post(take_snapshot))
        .route("/snapshots/{id}", get(snapshot))
        .route("/snapshots/{id}/export", get(export_snapshot))
        .route("/snapshots/{from}/diff/{to}", get(diff_snapshots))
        .route("/snapshots/{id}/restore", post(plan_restore))
        .route("/restores/{plan_id}", post(apply_restore))
        .route_layer(middleware::from_fn_with_state(hub, require_admin))
}

/// The admin key is the CLI's credential, so only loopback peers may present
/// it, and browsers (which always send `Origin` on these requests) are
/// refused; the web UI has its own session routes.
async fn require_admin(State(hub): State<Arc<Hub>>, request: Request, next: Next) -> Response {
    let loopback = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|ConnectInfo(addr)| addr.ip().is_loopback());
    if !loopback {
        return (StatusCode::FORBIDDEN, "admin API is loopback only").into_response();
    }
    if request.headers().contains_key(header::ORIGIN) {
        return (StatusCode::FORBIDDEN, "browser requests not allowed").into_response();
    }
    let presented = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .and_then(|token| BASE64URL_NOPAD.decode(token.as_bytes()).ok());
    if !presented.is_some_and(|key| keys_match(&key, &hub.admin_key)) {
        return (StatusCode::UNAUTHORIZED, "admin key required").into_response();
    }
    next.run(request).await
}

/// Compares without an early exit on the first differing byte.
fn keys_match(presented: &[u8], expected: &[u8; 32]) -> bool {
    presented.len() == expected.len()
        && presented
            .iter()
            .zip(expected)
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

async fn start_pairing(State(hub): State<Arc<Hub>>) -> Json<StartedPairing> {
    Json(hub.start_pairing())
}

async fn pairing_status(
    State(hub): State<Arc<Hub>>,
    Path(session): Path<u64>,
) -> Json<PairingStatus> {
    Json(hub.pairing_status(session))
}

async fn approve(State(hub): State<Arc<Hub>>, Path(session): Path<u64>) -> StatusCode {
    decide(&hub, session, true)
}

async fn reject(State(hub): State<Arc<Hub>>, Path(session): Path<u64>) -> StatusCode {
    decide(&hub, session, false)
}

fn decide(hub: &Hub, session: u64, approve: bool) -> StatusCode {
    if hub.decide_pairing(session, approve) {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::CONFLICT
    }
}

async fn login_link(State(hub): State<Arc<Hub>>) -> Json<LoginLink> {
    Json(hub.create_login_link())
}

async fn logout_all(State(hub): State<Arc<Hub>>) -> StatusCode {
    hub.end_all_sessions();
    StatusCode::NO_CONTENT
}

async fn targets(State(hub): State<Arc<Hub>>) -> Json<Vec<TargetSummary>> {
    Json(
        hub.extensions()
            .into_iter()
            .map(|e| TargetSummary {
                online: hub.is_online(&e.instance_id),
                slug: e.slug(),
                instance_id: e.instance_id,
                display_name: e.display_name,
                aliases: e.aliases,
            })
            .collect(),
    )
}

async fn revoke(State(hub): State<Arc<Hub>>, Path(instance_id): Path<String>) -> Response {
    match hub.revoke(&instance_id) {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, "no such target").into_response(),
        Err(err) => {
            tracing::error!(%err, "could not save state after revoke");
            (StatusCode::INTERNAL_SERVER_ERROR, "could not save state").into_response()
        }
    }
}

async fn tokens(State(hub): State<Arc<Hub>>) -> Json<Vec<TokenSummary>> {
    Json(hub.tokens())
}

async fn create_token(State(hub): State<Arc<Hub>>, Path(name): Path<String>) -> Response {
    match hub.create_token(&name) {
        Ok(created) => (StatusCode::CREATED, Json::<CreatedToken>(created)).into_response(),
        Err(TokenError::Invalid(reason)) => (StatusCode::BAD_REQUEST, reason).into_response(),
        Err(TokenError::Taken) => {
            (StatusCode::CONFLICT, "a token with that name exists").into_response()
        }
        Err(TokenError::Io(err)) => {
            tracing::error!(%err, "could not save tokens");
            (StatusCode::INTERNAL_SERVER_ERROR, "could not save tokens").into_response()
        }
    }
}

async fn revoke_token(State(hub): State<Arc<Hub>>, Path(name): Path<String>) -> Response {
    match hub.revoke_token(&name) {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, "no such token").into_response(),
        Err(err) => {
            tracing::error!(%err, "could not save tokens");
            (StatusCode::INTERNAL_SERVER_ERROR, "could not save tokens").into_response()
        }
    }
}

#[derive(Deserialize)]
struct SnapshotQuery {
    target: Option<String>,
}

async fn snapshots(State(hub): State<Arc<Hub>>, Query(query): Query<SnapshotQuery>) -> Response {
    let dir = hub.data_dir.clone();
    let listed =
        tokio::task::spawn_blocking(move || snapshots::list(&dir, query.target.as_deref())).await;
    match listed.map_err(std::io::Error::other).and_then(|r| r) {
        Ok(list) => Json::<Vec<SnapshotSummary>>(list).into_response(),
        Err(err) => {
            tracing::error!(%err, "could not list snapshots");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not read snapshots",
            )
                .into_response()
        }
    }
}

/// The snapshot `id`, or the response to send instead.
async fn read_snapshot(hub: &Hub, id: String) -> Result<StoredSnapshot, Response> {
    let dir = hub.data_dir.clone();
    let read = tokio::task::spawn_blocking(move || snapshots::read(&dir, &id)).await;
    match read.map_err(std::io::Error::other).and_then(|r| r) {
        Ok(Some(snapshot)) => Ok(snapshot),
        Ok(None) => Err((StatusCode::NOT_FOUND, "no such snapshot").into_response()),
        Err(err) => {
            tracing::error!(%err, "could not read a snapshot");
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not read the snapshot",
            )
                .into_response())
        }
    }
}

async fn snapshot(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Response {
    match read_snapshot(&hub, id).await {
        Ok(snapshot) => Json(snapshot).into_response(),
        Err(response) => response,
    }
}

/// A browser-importable HTML file, sent as a download.
async fn export_snapshot(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Response {
    let snapshot = match read_snapshot(&hub, id).await {
        Ok(snapshot) => snapshot,
        Err(response) => return response,
    };
    let filename = format!("surftap-{}.html", snapshot.summary.snapshot_id);
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
            // Bookmark titles are the browser's data; never render them here.
            (header::CONTENT_SECURITY_POLICY, "sandbox".to_owned()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        netscape::to_html(&snapshot.nodes),
    )
        .into_response()
}

async fn diff_snapshots(
    State(hub): State<Arc<Hub>>,
    Path((from, to)): Path<(String, String)>,
) -> Response {
    let from = match read_snapshot(&hub, from).await {
        Ok(snapshot) => snapshot,
        Err(response) => return response,
    };
    let to = match read_snapshot(&hub, to).await {
        Ok(snapshot) => snapshot,
        Err(response) => return response,
    };
    if from.summary.instance_id != to.summary.instance_id {
        return (
            StatusCode::BAD_REQUEST,
            "the snapshots are of different browsers",
        )
            .into_response();
    }
    Json::<SnapshotDiff>(diff::diff(&from, &to)).into_response()
}

/// How hub-started calls name themselves on the browser's approval card.
const ADMIN_CALLER: &str = "SurfTap admin";
/// Not a token ID (those start with `tok_`), so only these calls can
/// collect the answers to their own approvals.
const ADMIN_CALLER_ID: &str = "admin";

/// Runs `tool` in the browser as the admin and waits for its answer,
/// including while the browser asks the user, for as long as the prompt
/// stays open.
async fn admin_call<R: serde::de::DeserializeOwned>(
    hub: &Hub,
    instance_id: &str,
    tool: &str,
    args: serde_json::Value,
) -> Result<R, Response> {
    let answer = match hub
        .call(instance_id, tool, ADMIN_CALLER, ADMIN_CALLER_ID, args)
        .await
    {
        Ok(CallOutcome::Done(result)) => Ok(result),
        Ok(CallOutcome::Pending(id)) => {
            match hub.approvals.wait(&id, ADMIN_CALLER_ID, APPROVAL_TTL).await {
                Waited::Done(result) => result,
                Waited::Pending { .. } | Waited::Unknown => Err(CallError::Timeout),
            }
        }
        Err(err) => Err(err),
    };
    let result = answer
        .and_then(|value| serde_json::from_value::<R>(value).map_err(|_| CallError::Malformed));
    result.map_err(|err| match err {
        CallError::Offline => (StatusCode::CONFLICT, "the browser is offline").into_response(),
        CallError::Failed { message, .. } => (
            StatusCode::CONFLICT,
            format!("the browser refused: {message}"),
        )
            .into_response(),
        CallError::Timeout => (
            StatusCode::GATEWAY_TIMEOUT,
            "the browser did not answer in time",
        )
            .into_response(),
        err => {
            tracing::warn!(?err, %instance_id, tool, "an admin call to the browser failed");
            (StatusCode::BAD_GATEWAY, "the browser call failed").into_response()
        }
    })
}

/// Asks the browser for a snapshot of its bookmarks now. It needs the
/// browser's `read` access like any read, so it may wait for the user to
/// approve it there.
async fn take_snapshot(State(hub): State<Arc<Hub>>, Path(instance_id): Path<String>) -> Response {
    if hub.extension(&instance_id).is_none() {
        return (StatusCode::NOT_FOUND, "no such target").into_response();
    }
    let args = serde_json::json!({ "note": "requested from the admin" });
    match admin_call::<SnapshotResult>(&hub, &instance_id, "bookmarks_export_snapshot", args).await
    {
        Ok(result) => Json(result).into_response(),
        Err(response) => response,
    }
}

/// Works out the batch that restores snapshot `id`: takes a snapshot of the
/// browser's bookmarks now (which it may ask the user to approve), compares,
/// and keeps the plan for `apply_restore`.
async fn plan_restore(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Response {
    let snapshot = match read_snapshot(&hub, id).await {
        Ok(snapshot) => snapshot,
        Err(response) => return response,
    };
    let instance_id = snapshot.summary.instance_id.clone();
    if hub.extension(&instance_id).is_none() {
        return (
            StatusCode::CONFLICT,
            "the snapshot's browser is no longer paired",
        )
            .into_response();
    }
    let args = serde_json::json!({ "note": "before planning a restore" });
    let taken: SnapshotResult =
        match admin_call(&hub, &instance_id, "bookmarks_export_snapshot", args).await {
            Ok(taken) => taken,
            Err(response) => return response,
        };
    let now = match read_snapshot(&hub, taken.snapshot_id).await {
        Ok(now) => now,
        Err(response) => return response,
    };
    if now.summary.instance_id != instance_id {
        return (
            StatusCode::BAD_GATEWAY,
            "the browser answered with a snapshot of another browser",
        )
            .into_response();
    }
    let (steps, skipped, kept) = match restore::plan(&snapshot, &now) {
        Ok(planned) => planned,
        Err(message) => return (StatusCode::UNPROCESSABLE_ENTITY, message).into_response(),
    };
    if steps.len() > MAX_BATCH_OPERATIONS {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "restoring needs {} changes, more than one batch holds ({MAX_BATCH_OPERATIONS})",
                steps.len()
            ),
        )
            .into_response();
    }
    let operations = steps.iter().map(|step| step.op.clone()).collect();
    let plan_id = hub.restore_plans.hold(&instance_id, operations);
    Json(RestorePlan {
        plan_id,
        instance_id,
        snapshot_id: snapshot.summary.snapshot_id,
        basis_id: now.summary.snapshot_id,
        steps,
        skipped,
        kept,
    })
    .into_response()
}

/// Applies a plan from `plan_restore` once, as one batch the browser asks
/// the user to approve; the batch saves its own snapshot first.
async fn apply_restore(State(hub): State<Arc<Hub>>, Path(plan_id): Path<String>) -> Response {
    let Some((instance_id, operations)) = hub.restore_plans.take(&plan_id) else {
        return (
            StatusCode::NOT_FOUND,
            "no such plan; plan the restore again",
        )
            .into_response();
    };
    if operations.is_empty() {
        return (StatusCode::CONFLICT, "nothing to restore").into_response();
    }
    let args = serde_json::json!({ "operations": operations });
    match admin_call::<BatchResult>(&hub, &instance_id, "bookmarks_batch", args).await {
        Ok(result) => Json(result).into_response(),
        Err(response) => response,
    }
}

#[cfg(test)]
mod tests {
    use super::keys_match;

    #[test]
    fn keys_match_requires_equal_length_and_bytes() {
        let key = [7u8; 32];
        assert!(keys_match(&key, &key));
        assert!(!keys_match(&key[..31], &key));
        let mut other = key;
        other[31] ^= 1;
        assert!(!keys_match(&other, &key));
    }
}
