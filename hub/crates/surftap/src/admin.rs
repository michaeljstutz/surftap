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

use crate::Hub;
use crate::snapshots::{self, SnapshotSummary, StoredSnapshot};
use crate::tokens::{CreatedToken, TokenError, TokenSummary};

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
        .route("/snapshots/{id}", get(snapshot))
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

async fn snapshot(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Response {
    let dir = hub.data_dir.clone();
    let read = tokio::task::spawn_blocking(move || snapshots::read(&dir, &id)).await;
    match read.map_err(std::io::Error::other).and_then(|r| r) {
        Ok(Some(snapshot)) => Json::<StoredSnapshot>(snapshot).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "no such snapshot").into_response(),
        Err(err) => {
            tracing::error!(%err, "could not read a snapshot");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not read the snapshot",
            )
                .into_response()
        }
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
