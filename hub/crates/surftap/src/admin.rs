use std::sync::Arc;

use axum::extract::{Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use data_encoding::BASE64URL_NOPAD;
use serde::{Deserialize, Serialize};

use crate::activity::{ActivityEntry, MAX_ENTRIES};
use crate::approvals::{APPROVAL_TTL, Waited};
use crate::backups::{self, BackupSummary, StoredBackup};
use crate::diff::{self, BackupDiff};
use crate::restore::{self, RestorePlan};
use crate::tokens::{CreatedToken, TokenAccess, TokenError, TokenSummary, TokenTargets};
use crate::{CallError, CallOutcome, Hub, UpdateError, netscape};
use surftap_protocol::{BackupResult, BatchResult, MAX_BATCH_OPERATIONS};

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
        .route(
            "/targets/{instance_id}",
            delete(revoke).patch(update_target),
        )
        .route("/login-links", post(login_link))
        .route("/sessions", delete(logout_all))
        .route("/activity", get(activity))
        .route("/tokens", get(tokens))
        .route(
            "/tokens/{name}",
            post(create_token).put(update_token).delete(revoke_token),
        )
        .route("/backups", get(backups))
        .route("/targets/{instance_id}/backup", post(take_backup))
        .route("/backups/{id}", get(backup))
        .route("/backups/{id}/export", get(export_backup))
        .route("/backups/{from}/diff/{to}", get(diff_backups))
        .route("/backups/{id}/restore", post(plan_restore))
        .route("/restores/{plan_id}", post(apply_restore))
        .route_layer(middleware::from_fn_with_state(hub, require_admin))
}

/// The API is served only on the data dir's owner-only Unix socket; the
/// admin key is checked as well, and browsers (which always send `Origin`)
/// are refused. The web UI has its own session routes.
async fn require_admin(State(hub): State<Arc<Hub>>, request: Request, next: Next) -> Response {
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

/// A change to a target's names; an absent field keeps its current value.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TargetUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
}

async fn update_target(
    State(hub): State<Arc<Hub>>,
    Path(instance_id): Path<String>,
    Json(update): Json<TargetUpdate>,
) -> Response {
    match hub.update_target(&instance_id, update.display_name.as_deref(), update.aliases) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(UpdateError::NotFound) => (StatusCode::NOT_FOUND, "no such target").into_response(),
        Err(UpdateError::Invalid(reason)) => (StatusCode::BAD_REQUEST, reason).into_response(),
        Err(UpdateError::Io(err)) => {
            tracing::error!(%err, "could not save state after a target update");
            (StatusCode::INTERNAL_SERVER_ERROR, "could not save state").into_response()
        }
    }
}

async fn tokens(State(hub): State<Arc<Hub>>) -> Json<Vec<TokenSummary>> {
    Json(hub.tokens())
}

/// `access` is a comma-separated list such as `read,write`; `targets` is
/// `all` or comma-separated `instanceId`s.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenQuery {
    access: Option<String>,
    targets: Option<String>,
}

impl TokenQuery {
    fn parse(&self) -> Result<(Option<TokenAccess>, Option<TokenTargets>), String> {
        let access = self.access.as_deref().map(str::parse).transpose()?;
        let targets = self.targets.as_deref().map(str::parse).transpose()?;
        Ok((access, targets))
    }
}

async fn create_token(
    State(hub): State<Arc<Hub>>,
    Path(name): Path<String>,
    Query(query): Query<TokenQuery>,
) -> Response {
    let (access, targets) = match query.parse() {
        Ok((Some(access), targets)) => (access, targets.unwrap_or_default()),
        Ok((None, _)) => return (StatusCode::BAD_REQUEST, "access is required").into_response(),
        Err(reason) => return (StatusCode::BAD_REQUEST, reason).into_response(),
    };
    match hub.create_token(&name, access, targets) {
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

/// Changes what the query names and keeps the rest.
async fn update_token(
    State(hub): State<Arc<Hub>>,
    Path(name): Path<String>,
    Query(query): Query<TokenQuery>,
) -> Response {
    let (access, targets) = match query.parse() {
        Ok((None, None)) => {
            return (StatusCode::BAD_REQUEST, "access or targets is required").into_response();
        }
        Ok(changes) => changes,
        Err(reason) => return (StatusCode::BAD_REQUEST, reason).into_response(),
    };
    match hub.update_token(&name, access, targets) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(UpdateError::NotFound) => (StatusCode::NOT_FOUND, "no such token").into_response(),
        Err(UpdateError::Invalid(reason)) => (StatusCode::BAD_REQUEST, reason).into_response(),
        Err(UpdateError::Io(err)) => {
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
struct ActivityQuery {
    limit: Option<usize>,
}

async fn activity(
    State(hub): State<Arc<Hub>>,
    Query(query): Query<ActivityQuery>,
) -> Json<Vec<ActivityEntry>> {
    Json(hub.activity(query.limit.unwrap_or(100).min(MAX_ENTRIES)))
}

#[derive(Deserialize)]
struct BackupQuery {
    target: Option<String>,
}

async fn backups(State(hub): State<Arc<Hub>>, Query(query): Query<BackupQuery>) -> Response {
    match list_backups(&hub, query.target).await {
        Ok(list) => Json(list).into_response(),
        Err(failure) => failure.into_response(),
    }
}

/// Why a backup or restore request failed: the status and a message for
/// the admin, which the API sends as text and the web UI as a page.
pub(crate) struct Failure {
    pub status: StatusCode,
    pub message: String,
}

impl Failure {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.status, self.message).into_response()
    }
}

/// The hub's backups, newest first, of one browser or all of them.
pub(crate) async fn list_backups(
    hub: &Hub,
    target: Option<String>,
) -> Result<Vec<BackupSummary>, Failure> {
    let dir = hub.data_dir.clone();
    let listed = tokio::task::spawn_blocking(move || backups::list(&dir, target.as_deref())).await;
    listed
        .map_err(std::io::Error::other)
        .and_then(|r| r)
        .map_err(|err| {
            tracing::error!(%err, "could not list backups");
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "could not read backups")
        })
}

/// The backup `id`.
pub(crate) async fn read_backup(hub: &Hub, id: String) -> Result<StoredBackup, Failure> {
    let dir = hub.data_dir.clone();
    let read = tokio::task::spawn_blocking(move || backups::read(&dir, &id)).await;
    match read.map_err(std::io::Error::other).and_then(|r| r) {
        Ok(Some(backup)) => Ok(backup),
        Ok(None) => Err(Failure::new(StatusCode::NOT_FOUND, "no such backup")),
        Err(err) => {
            tracing::error!(%err, "could not read a backup");
            Err(Failure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not read the backup",
            ))
        }
    }
}

async fn backup(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Response {
    match read_backup(&hub, id).await {
        Ok(backup) => Json(backup).into_response(),
        Err(failure) => failure.into_response(),
    }
}

async fn export_backup(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Response {
    match read_backup(&hub, id).await {
        Ok(backup) => export_response(&backup),
        Err(failure) => failure.into_response(),
    }
}

/// `backup` as a browser-importable HTML file, sent as a download.
pub(crate) fn export_response(backup: &StoredBackup) -> Response {
    let filename = format!("surftap-{}.html", backup.summary.backup_id);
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
        netscape::to_html(&backup.nodes),
    )
        .into_response()
}

async fn diff_backups(
    State(hub): State<Arc<Hub>>,
    Path((from, to)): Path<(String, String)>,
) -> Response {
    match compare(&hub, from, to).await {
        Ok(diff) => Json(diff).into_response(),
        Err(failure) => failure.into_response(),
    }
}

/// What changed from backup `from` to backup `to` of the same browser.
pub(crate) async fn compare(hub: &Hub, from: String, to: String) -> Result<BackupDiff, Failure> {
    let from = read_backup(hub, from).await?;
    let to = read_backup(hub, to).await?;
    if from.summary.instance_id != to.summary.instance_id {
        return Err(Failure::new(
            StatusCode::BAD_REQUEST,
            "the backups are of different browsers",
        ));
    }
    Ok(diff::diff(&from, &to))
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
) -> Result<R, Failure> {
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
        CallError::Offline => Failure::new(StatusCode::CONFLICT, "the browser is offline"),
        CallError::Failed { message, .. } => Failure::new(
            StatusCode::CONFLICT,
            format!("the browser refused: {message}"),
        ),
        CallError::Timeout => Failure::new(
            StatusCode::GATEWAY_TIMEOUT,
            "the browser did not answer in time",
        ),
        err => {
            tracing::warn!(?err, %instance_id, tool, "an admin call to the browser failed");
            Failure::new(StatusCode::BAD_GATEWAY, "the browser call failed")
        }
    })
}

async fn take_backup(State(hub): State<Arc<Hub>>, Path(instance_id): Path<String>) -> Response {
    match backup_now(&hub, &instance_id, "requested from the admin").await {
        Ok(result) => Json(result).into_response(),
        Err(failure) => failure.into_response(),
    }
}

/// Asks the browser for a backup of its bookmarks now. It needs the
/// browser's `read` access like any read, so it may wait for the user to
/// approve it there.
pub(crate) async fn backup_now(
    hub: &Hub,
    instance_id: &str,
    note: &str,
) -> Result<BackupResult, Failure> {
    if hub.extension(instance_id).is_none() {
        return Err(Failure::new(StatusCode::NOT_FOUND, "no such target"));
    }
    let args = serde_json::json!({ "note": note });
    admin_call(hub, instance_id, "bookmarks_backup", args).await
}

/// Takes a backup of the browser's bookmarks now and reads it back from
/// the hub's store, refusing an answer that names a backup the hub did not
/// store for that browser.
pub(crate) async fn stored_backup_now(
    hub: &Hub,
    instance_id: &str,
    note: &str,
) -> Result<StoredBackup, Failure> {
    let taken = backup_now(hub, instance_id, note).await?;
    let wrong = || {
        Failure::new(
            StatusCode::BAD_GATEWAY,
            "the browser answered with a backup the hub did not take for it",
        )
    };
    let now = match read_backup(hub, taken.backup_id).await {
        Err(failure) if failure.status == StatusCode::NOT_FOUND => return Err(wrong()),
        read => read?,
    };
    if now.summary.instance_id != instance_id {
        return Err(wrong());
    }
    Ok(now)
}

async fn plan_restore(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Response {
    match plan(&hub, id).await {
        Ok(plan) => Json(plan).into_response(),
        Err(failure) => failure.into_response(),
    }
}

/// Works out the batch that restores backup `id`: takes a backup of the
/// browser's bookmarks now (which it may ask the user to approve), compares,
/// and keeps the plan for `apply`.
pub(crate) async fn plan(hub: &Hub, id: String) -> Result<RestorePlan, Failure> {
    let backup = read_backup(hub, id).await?;
    let instance_id = backup.summary.instance_id.clone();
    if hub.extension(&instance_id).is_none() {
        return Err(Failure::new(
            StatusCode::CONFLICT,
            "the backup's browser is no longer paired",
        ));
    }
    let now = stored_backup_now(hub, &instance_id, "before planning a restore").await?;
    let (steps, skipped, kept) = restore::plan(&backup, &now)
        .map_err(|message| Failure::new(StatusCode::UNPROCESSABLE_ENTITY, message))?;
    if steps.len() > MAX_BATCH_OPERATIONS {
        return Err(Failure::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "restoring needs {} changes, more than one batch holds ({MAX_BATCH_OPERATIONS})",
                steps.len()
            ),
        ));
    }
    let plan_id = hub.restore_plans.hold(&instance_id, steps.clone());
    Ok(RestorePlan {
        plan_id,
        instance_id,
        backup_id: backup.summary.backup_id,
        basis_id: now.summary.backup_id,
        steps,
        skipped,
        kept,
    })
}

async fn apply_restore(State(hub): State<Arc<Hub>>, Path(plan_id): Path<String>) -> Response {
    match apply(&hub, &plan_id).await {
        Ok((_, _, result)) => Json(result).into_response(),
        Err(failure) => failure.into_response(),
    }
}

/// Applies a plan from `plan` once, as one batch the browser asks the user
/// to approve; the batch saves its own backup first. Returns the browser
/// and the plan's steps with the result.
pub(crate) async fn apply(
    hub: &Hub,
    plan_id: &str,
) -> Result<(String, Vec<restore::Step>, BatchResult), Failure> {
    let Some((instance_id, steps)) = hub.restore_plans.take(plan_id) else {
        return Err(Failure::new(
            StatusCode::NOT_FOUND,
            "no such plan; plan the restore again",
        ));
    };
    if steps.is_empty() {
        return Err(Failure::new(StatusCode::CONFLICT, "nothing to restore"));
    }
    let operations: Vec<_> = steps.iter().map(|step| &step.op).collect();
    let args = serde_json::json!({ "operations": operations });
    let result = admin_call(hub, &instance_id, "bookmarks_batch", args).await?;
    Ok((instance_id, steps, result))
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
