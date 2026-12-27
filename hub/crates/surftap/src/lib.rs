use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::{Json, Router, middleware, routing::get};
use serde::Serialize;
use surftap_protocol::{Access, ExtensionMeta, MAX_BATCH_OPERATIONS, ToolErrorCode};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};

mod activity;
mod admin;
mod approvals;
pub mod bridge;
pub mod client;
mod diff;
mod filter;
mod mcp;
mod netscape;
mod pairing;
mod restore;
mod snapshots;
mod store;
mod tokens;
mod web;
mod ws;

pub use activity::{ActivityEntry, MAX_ENTRIES as MAX_ACTIVITY_ENTRIES};
pub use admin::{
    LoginLink, PairingRequest, PairingStatus, StartedPairing, TargetSummary, TargetUpdate,
};
pub use pairing::{APPROVAL_TIMEOUT, MAX_PAIRING_FAILURES, PAIRING_TTL};
pub use store::{
    ADMIN_SOCKET_FILE, DataDirLock, HubIdentity, PairedExtension, default_data_dir, lock_data_dir,
    open_data_dir, read_admin_key,
};
pub use tokens::{CreatedToken, TOKEN_PREFIX, TokenError, TokenSummary};
pub use web::{LOGIN_LINK_TTL, SESSION_TTL};
pub use ws::HANDSHAKE_STEP_TIMEOUT;

pub struct HubConfig {
    pub data_dir: PathBuf,
    /// Hostnames accepted in `Host` besides loopback, e.g. a Tailscale name.
    pub allowed_hosts: Vec<String>,
    /// WebSocket URL extensions use to reach this hub, put in pairing strings.
    pub public_url: String,
}

pub struct Hub {
    pub identity: HubIdentity,
    data_dir: PathBuf,
    admin_key: [u8; 32],
    public_url: String,
    /// The public URL is `wss://`, so browsers reach the hub over TLS.
    public_tls: bool,
    extensions: Mutex<HashMap<String, PairedExtension>>,
    allowed_hosts: Vec<String>,
    online: Mutex<HashMap<String, OnlineConnection>>,
    /// When each instance last went offline since the hub started.
    last_seen: Mutex<HashMap<String, SystemTime>>,
    pairing: Mutex<pairing::Pairing>,
    sessions: Mutex<web::Sessions>,
    tokens: Mutex<Vec<store::StoredToken>>,
    activity: Arc<activity::Activity>,
    approvals: approvals::Approvals,
    restore_plans: restore::Plans,
    /// `APPROVAL_HOLD` in milliseconds; tests shorten it.
    approval_hold_ms: AtomicU64,
}

struct OnlineConnection {
    id: u64,
    replaced: oneshot::Sender<()>,
    since: SystemTime,
    meta: ExtensionMeta,
    calls: mpsc::Sender<PendingCall>,
    /// The browser's latest `status` report, for display.
    status: Option<BrowserStatus>,
}

/// What a browser last reported about its access gate.
#[derive(Debug, Clone)]
pub(crate) struct BrowserStatus {
    pub access: Access,
    pub pending_approvals: u32,
}

/// How long a tool call may take in the extension, queueing included.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Extra time a batch gets for each operation, on top of `CALL_TIMEOUT`.
pub const BATCH_STEP_TIME: Duration = Duration::from_millis(50);

/// The longest any call may take: a batch of the most operations.
pub const MAX_CALL_TIMEOUT: Duration =
    CALL_TIMEOUT.saturating_add(BATCH_STEP_TIME.saturating_mul(MAX_BATCH_OPERATIONS as u32));

/// How long `tool` may take with `args`: batches get time for each
/// operation, counting at most `MAX_BATCH_OPERATIONS`.
pub fn call_timeout(tool: &str, args: &serde_json::Value) -> Duration {
    if tool != "bookmarks_batch" {
        return CALL_TIMEOUT;
    }
    let operations = args["operations"]
        .as_array()
        .map_or(0, Vec::len)
        .min(MAX_BATCH_OPERATIONS);
    CALL_TIMEOUT + BATCH_STEP_TIME * operations as u32
}

/// A tool call waiting to be sent to an extension.
pub(crate) struct PendingCall {
    pub tool: String,
    pub caller: String,
    pub caller_id: String,
    pub args: serde_json::Value,
    pub reply: oneshot::Sender<Result<CallOutcome, CallError>>,
}

/// The first answer to a forwarded call.
#[derive(Debug, PartialEq)]
pub(crate) enum CallOutcome {
    Done(serde_json::Value),
    /// The browser asked the user; the hub request ID to wait on.
    Pending(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    Offline,
    Timeout,
    /// The connection closed before the extension answered.
    Disconnected,
    /// The connection already had as many calls in flight as it may.
    Busy,
    /// Results sent in parts on this connection passed the shared size limit.
    TooLarge,
    /// The answer, sent in parts, was not valid JSON.
    Malformed,
    /// The extension answered `call_error`.
    Failed {
        code: ToolErrorCode,
        message: String,
    },
}

/// Whether a paired instance is connected, as of this hub process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Presence {
    Online {
        since: SystemTime,
        meta: ExtensionMeta,
    },
    /// `None` if it has not connected since the hub started.
    Offline { last_seen: Option<SystemTime> },
}

#[derive(Debug)]
pub enum UpdateError {
    NotFound,
    Invalid(String),
    Io(io::Error),
}

const MAX_ALIASES: usize = 8;

impl Hub {
    /// Loads (or creates) the hub key and reads paired extensions.
    pub fn load(config: HubConfig) -> io::Result<Self> {
        // Resolved once so a retargeted data-dir symlink cannot split the key
        // and pairing state; ancestors of the data dir are trusted.
        let admin_url = web::admin_url(&config.public_url, "/admin").ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("public URL must be ws:// or wss://: {}", config.public_url),
            )
        })?;
        let data_dir = store::resolve_data_dir(&config.data_dir)?;
        let identity = store::load_or_create_identity(&data_dir)?;
        let admin_key = store::load_or_create_admin_key(&data_dir)?;
        let extensions = store::load_paired_extensions(&data_dir)?;
        let tokens = store::load_tokens(&data_dir)?;
        let activity = Arc::new(activity::Activity::load(&data_dir)?);
        Ok(Self {
            identity,
            data_dir,
            admin_key,
            public_url: config.public_url,
            public_tls: admin_url.scheme() == "https",
            extensions: Mutex::new(extensions),
            allowed_hosts: config
                .allowed_hosts
                .into_iter()
                .map(|host| host.to_ascii_lowercase())
                .collect(),
            online: Mutex::new(HashMap::new()),
            last_seen: Mutex::new(HashMap::new()),
            pairing: Mutex::new(pairing::Pairing::default()),
            sessions: Mutex::new(web::Sessions::default()),
            tokens: Mutex::new(tokens),
            approvals: approvals::Approvals::new(activity.clone()),
            activity,
            restore_plans: restore::Plans::default(),
            approval_hold_ms: AtomicU64::new(approvals::APPROVAL_HOLD.as_millis() as u64),
        })
    }

    pub fn extension(&self, instance_id: &str) -> Option<PairedExtension> {
        self.extensions.lock().unwrap().get(instance_id).cloned()
    }

    /// Paired extensions sorted by `instanceId`.
    pub fn extensions(&self) -> Vec<PairedExtension> {
        let mut all: Vec<_> = self.extensions.lock().unwrap().values().cloned().collect();
        all.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
        all
    }

    pub fn is_online(&self, instance_id: &str) -> bool {
        self.online.lock().unwrap().contains_key(instance_id)
    }

    pub fn presence(&self, instance_id: &str) -> Presence {
        if let Some(connection) = self.online.lock().unwrap().get(instance_id) {
            return Presence::Online {
                since: connection.since,
                meta: connection.meta.clone(),
            };
        }
        Presence::Offline {
            last_seen: self.last_seen.lock().unwrap().get(instance_id).copied(),
        }
    }

    /// Sets a target's display name, aliases, or both; `None` keeps the
    /// current value. Aliases must be slug-safe, unique, and must not name
    /// another target (compared normalized).
    pub fn update_target(
        &self,
        instance_id: &str,
        display_name: Option<&str>,
        aliases: Option<Vec<String>>,
    ) -> Result<(), UpdateError> {
        let invalid = |message: String| Err(UpdateError::Invalid(message));
        if let Some(name) = display_name
            && (!pairing::valid_meta(name) || name.trim() != name)
        {
            return invalid(
                "display name must be 1-64 characters, without control characters or surrounding spaces"
                    .to_owned(),
            );
        }
        if aliases.as_ref().is_some_and(|a| a.len() > MAX_ALIASES) {
            return invalid(format!("at most {MAX_ALIASES} aliases"));
        }
        let mut extensions = self.extensions.lock().unwrap();
        if !extensions.contains_key(instance_id) {
            return Err(UpdateError::NotFound);
        }
        let taken = taken_names(&extensions, instance_id);
        let mut seen = std::collections::HashSet::new();
        for alias in aliases.iter().flatten() {
            if !pairing::valid_name(alias) {
                return invalid(format!(
                    "alias {alias:?} must be 1-64 characters, without `/`, control characters, or surrounding spaces"
                ));
            }
            let key = surftap_protocol::normalize_target_key(alias);
            if let Some(owner) = taken.get(&key) {
                return invalid(format!("alias {alias:?} already names {owner}"));
            }
            if !seen.insert(key) {
                return invalid(format!("alias {alias:?} is listed twice"));
            }
        }
        let mut updated = extensions.clone();
        let target = updated.get_mut(instance_id).expect("checked above");
        if let Some(name) = display_name {
            target.display_name = name.to_owned();
        }
        if let Some(aliases) = aliases {
            target.aliases = aliases;
        }
        store::save_paired_extensions(&self.data_dir, &updated).map_err(UpdateError::Io)?;
        *extensions = updated;
        Ok(())
    }

    /// The target an incoming pairing alias already names, ignoring the
    /// instance itself and any instance its approval would replace.
    fn alias_owner(&self, alias: &str, instance_id: &str, slug: &str) -> Option<String> {
        let mut extensions = self.extensions.lock().unwrap().clone();
        extensions.retain(|_, e| e.slug() != slug);
        taken_names(&extensions, instance_id).remove(&surftap_protocol::normalize_target_key(alias))
    }

    /// Stores a newly paired extension, revoking any other instance with the
    /// same slug and dropping a pairing alias that names another target.
    /// State is saved before the change is visible, and replaced
    /// instances are disconnected while the lock is held so a handshake cannot
    /// re-register one in between (lock order: `extensions`, then `online`).
    fn add_extension(&self, extension: PairedExtension) -> io::Result<()> {
        let mut extensions = self.extensions.lock().unwrap();
        let slug = extension.slug();
        let replaced: Vec<String> = extensions
            .values()
            .filter(|e| e.slug() == slug && e.instance_id != extension.instance_id)
            .map(|e| e.instance_id.clone())
            .collect();
        let mut updated = extensions.clone();
        for old in &replaced {
            updated.remove(old);
        }
        let mut extension = extension;
        let taken = taken_names(&updated, &extension.instance_id);
        extension.aliases.retain(|alias| {
            let owner = taken.get(&surftap_protocol::normalize_target_key(alias));
            if let Some(owner) = owner {
                tracing::warn!(%alias, %owner, "dropping pairing alias that names another target");
            }
            owner.is_none()
        });
        updated.insert(extension.instance_id.clone(), extension);
        store::save_paired_extensions(&self.data_dir, &updated)?;
        *extensions = updated;
        for old in &replaced {
            self.disconnect(old);
        }
        Ok(())
    }

    /// Deletes a paired extension and closes its connection. Returns false if
    /// it was not paired.
    pub fn revoke(&self, instance_id: &str) -> io::Result<bool> {
        let mut extensions = self.extensions.lock().unwrap();
        if !extensions.contains_key(instance_id) {
            return Ok(false);
        }
        let mut updated = extensions.clone();
        updated.remove(instance_id);
        store::save_paired_extensions(&self.data_dir, &updated)?;
        *extensions = updated;
        self.disconnect(instance_id);
        Ok(true)
    }

    /// Registers an authenticated connection only if `public_key` is still the
    /// trusted key for the instance, checked under the same lock revocation
    /// holds, so a handshake that began before a revoke cannot come online.
    fn register_trusted(
        &self,
        instance_id: &str,
        public_key: &ed25519_dalek::VerifyingKey,
        id: u64,
        meta: ExtensionMeta,
        calls: mpsc::Sender<PendingCall>,
    ) -> Option<oneshot::Receiver<()>> {
        let extensions = self.extensions.lock().unwrap();
        if extensions.get(instance_id).map(|e| e.public_key) != Some(*public_key) {
            return None;
        }
        let replaced = self.register(instance_id, id, meta, calls);
        drop(extensions);
        Some(replaced)
    }

    fn disconnect(&self, instance_id: &str) {
        if let Some(connection) = self.online.lock().unwrap().remove(instance_id) {
            self.mark_seen(instance_id);
            let _ = connection.replaced.send(());
        }
    }

    /// Marks the instance online. A previous connection for the same instance
    /// is told to close; the returned receiver fires if this one is replaced.
    fn register(
        &self,
        instance_id: &str,
        id: u64,
        meta: ExtensionMeta,
        calls: mpsc::Sender<PendingCall>,
    ) -> oneshot::Receiver<()> {
        let (replaced, signal) = oneshot::channel();
        let connection = OnlineConnection {
            id,
            replaced,
            since: SystemTime::now(),
            meta,
            calls,
            status: None,
        };
        let previous = self
            .online
            .lock()
            .unwrap()
            .insert(instance_id.to_owned(), connection);
        if let Some(previous) = previous {
            let _ = previous.replaced.send(());
        }
        signal
    }

    /// Marks the instance offline unless a newer connection replaced this one.
    fn unregister(&self, instance_id: &str, id: u64) {
        let mut online = self.online.lock().unwrap();
        if online.get(instance_id).is_some_and(|conn| conn.id == id) {
            online.remove(instance_id);
            self.mark_seen(instance_id);
        }
    }

    /// Runs `tool` in the connected extension and returns its result.
    pub(crate) async fn call(
        &self,
        instance_id: &str,
        tool: &str,
        caller: &str,
        caller_id: &str,
        args: serde_json::Value,
    ) -> Result<CallOutcome, CallError> {
        let target = self
            .extension(instance_id)
            .map_or_else(|| instance_id.to_owned(), |e| e.slug());
        let started = activity::Started::new(instance_id, target, tool, caller, &args);
        let result = self
            .send_call(instance_id, tool, caller, caller_id, args)
            .await;
        self.activity.record_call(started, &result);
        result
    }

    /// Up to `limit` recorded calls to browsers, newest first.
    pub fn activity(&self, limit: usize) -> Vec<ActivityEntry> {
        self.activity.recent(limit)
    }

    async fn send_call(
        &self,
        instance_id: &str,
        tool: &str,
        caller: &str,
        caller_id: &str,
        args: serde_json::Value,
    ) -> Result<CallOutcome, CallError> {
        let calls = self
            .online
            .lock()
            .unwrap()
            .get(instance_id)
            .map(|connection| connection.calls.clone())
            .ok_or(CallError::Offline)?;
        let timeout = call_timeout(tool, &args);
        let (reply, response) = oneshot::channel();
        let call = PendingCall {
            tool: tool.to_owned(),
            caller: caller.to_owned(),
            caller_id: caller_id.to_owned(),
            args,
            reply,
        };
        let outcome = tokio::time::timeout(timeout, async {
            calls
                .send(call)
                .await
                .map_err(|_| CallError::Disconnected)?;
            response.await.map_err(|_| CallError::Disconnected)?
        })
        .await;
        outcome.unwrap_or(Err(CallError::Timeout))
    }

    /// Saves the snapshot a browser sent while running a call to `tool`.
    pub(crate) async fn save_snapshot(
        &self,
        instance_id: &str,
        tool: &str,
        data: surftap_protocol::SnapshotData,
    ) -> std::io::Result<surftap_protocol::SnapshotResult> {
        let (dir, instance_id, tool) = (
            self.data_dir.clone(),
            instance_id.to_owned(),
            tool.to_owned(),
        );
        let now_ms = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        tokio::task::spawn_blocking(move || {
            snapshots::save(&dir, &instance_id, &tool, data, now_ms)
        })
        .await
        .map_err(std::io::Error::other)?
    }

    fn set_status(&self, instance_id: &str, id: u64, access: Access, pending_approvals: u32) {
        if let Some(connection) = self.online.lock().unwrap().get_mut(instance_id)
            && connection.id == id
        {
            connection.status = Some(BrowserStatus {
                access,
                pending_approvals,
            });
        }
    }

    pub(crate) fn status(&self, instance_id: &str) -> Option<BrowserStatus> {
        self.online
            .lock()
            .unwrap()
            .get(instance_id)
            .and_then(|connection| connection.status.clone())
    }

    pub(crate) fn approval_hold(&self) -> Duration {
        Duration::from_millis(self.approval_hold_ms.load(Ordering::Relaxed))
    }

    /// Shortens how long MCP calls wait for an approval, for tests.
    #[doc(hidden)]
    pub fn set_approval_hold(&self, hold: Duration) {
        let ms = u64::try_from(hold.as_millis()).unwrap_or(u64::MAX);
        self.approval_hold_ms.store(ms, Ordering::Relaxed);
    }

    // Lock order: `online`, then `last_seen`.
    fn mark_seen(&self, instance_id: &str) {
        self.last_seen
            .lock()
            .unwrap()
            .insert(instance_id.to_owned(), SystemTime::now());
    }
}

/// Normalized slugs and aliases of every target except `instance_id`,
/// mapped to the owning target's slug.
fn taken_names(
    extensions: &HashMap<String, PairedExtension>,
    instance_id: &str,
) -> HashMap<String, String> {
    extensions
        .values()
        .filter(|e| e.instance_id != instance_id)
        .flat_map(|e| {
            let owner = e.slug();
            std::iter::once(e.slug())
                .chain(e.aliases.iter().cloned())
                .map(move |name| (surftap_protocol::normalize_target_key(&name), owner.clone()))
        })
        .collect()
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
    service: &'static str,
    version: &'static str,
}

pub fn build_router(hub: Arc<Hub>) -> Router {
    let protected = Router::new()
        .route("/ws", get(ws::upgrade))
        .merge(mcp::router(hub.clone()))
        .merge(web::router(hub.clone()))
        .route_layer(middleware::from_fn_with_state(
            hub.clone(),
            filter::require_allowed_host,
        ))
        .with_state(hub);
    // `/healthz` skips the Host check: Docker probes it by container address.
    Router::new()
        .route("/healthz", get(healthz))
        .merge(protected)
}

/// The admin API the CLI uses, served only on the data dir's Unix socket.
pub fn build_admin_router(hub: Arc<Hub>) -> Router {
    Router::new()
        .nest("/admin/api", admin::router(hub.clone()))
        .with_state(hub)
}

async fn healthz() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        service: "surftap",
        version: env!("CARGO_PKG_VERSION"),
    })
}

pub async fn serve_with_shutdown<F>(
    listener: TcpListener,
    hub: Arc<Hub>,
    shutdown: F,
) -> std::io::Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    let (stop, stopped) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        shutdown.await;
        let _ = stop.send(true);
    });
    let until_stopped = |mut stopped: tokio::sync::watch::Receiver<bool>| async move {
        let _ = stopped.wait_for(|stop| *stop).await;
    };
    #[cfg(unix)]
    let admin = {
        let (socket, bound) = store::bind_admin_socket(&hub.data_dir)?;
        let data_dir = hub.data_dir.clone();
        let served = axum::serve(socket, build_admin_router(hub.clone()))
            .with_graceful_shutdown(until_stopped(stopped.clone()));
        async move {
            let result = served.await;
            store::remove_admin_socket(&data_dir, bound);
            result
        }
    };
    #[cfg(not(unix))]
    let admin = async { Ok(()) };
    let web = axum::serve(listener, build_router(hub))
        .with_graceful_shutdown(until_stopped(stopped))
        .into_future();
    let (admin, web) = tokio::join!(admin, web);
    admin.and(web)
}

/// Installs process-wide SIGINT/SIGTERM handlers now and returns a future that
/// resolves on the first signal. Call it before announcing readiness so a
/// signal sent right after startup still shuts down gracefully. Tests must use
/// their own shutdown future instead.
#[cfg(unix)]
pub fn shutdown_signal() -> std::io::Result<impl Future<Output = ()> + Send + 'static> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {},
            _ = terminate.recv() => {},
        }
    })
}

#[cfg(not(unix))]
pub fn shutdown_signal() -> std::io::Result<impl Future<Output = ()> + Send + 'static> {
    let mut ctrl_c = tokio::signal::windows::ctrl_c()?;
    Ok(async move {
        ctrl_c.recv().await;
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    fn hub() -> Hub {
        Hub {
            identity: HubIdentity {
                key: SigningKey::from_bytes(&[1u8; 32]),
                hub_id: "hub_test".to_owned(),
            },
            data_dir: PathBuf::new(),
            admin_key: [0u8; 32],
            public_url: String::new(),
            public_tls: false,
            extensions: Mutex::new(HashMap::new()),
            allowed_hosts: vec![],
            online: Mutex::new(HashMap::new()),
            last_seen: Mutex::new(HashMap::new()),
            pairing: Mutex::new(pairing::Pairing::default()),
            sessions: Mutex::new(web::Sessions::default()),
            tokens: Mutex::new(Vec::new()),
            activity: Arc::default(),
            approvals: approvals::Approvals::default(),
            restore_plans: restore::Plans::default(),
            approval_hold_ms: AtomicU64::new(approvals::APPROVAL_HOLD.as_millis() as u64),
        }
    }

    fn meta() -> ExtensionMeta {
        ExtensionMeta {
            extension_version: "0.0.0".to_owned(),
            browser: "chrome".to_owned(),
            browser_version: None,
            os: None,
            profile_label: None,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn calls_time_out_and_report_closed_connections() {
        let hub = hub();
        assert_eq!(
            hub.call("tgt_a", "tool", "agent", "tok_a", serde_json::json!({}))
                .await,
            Err(CallError::Offline)
        );

        // An extension that takes the call but never answers.
        let (calls, mut queue) = mpsc::channel(1);
        let _replaced = hub.register("tgt_a", 1, meta(), calls);
        let answered = tokio::spawn(async move {
            let call = queue.recv().await.unwrap();
            assert_eq!(call.tool, "tool");
            assert_eq!(call.caller, "agent");
            tokio::time::sleep(CALL_TIMEOUT * 2).await;
            drop(call);
        });
        assert_eq!(
            hub.call("tgt_a", "tool", "agent", "tok_a", serde_json::json!({}))
                .await,
            Err(CallError::Timeout)
        );
        answered.abort();

        // A connection whose queue is gone.
        let (calls, queue) = mpsc::channel(1);
        drop(queue);
        let _replaced = hub.register("tgt_a", 2, meta(), calls);
        assert_eq!(
            hub.call("tgt_a", "tool", "agent", "tok_a", serde_json::json!({}))
                .await,
            Err(CallError::Disconnected)
        );
    }

    #[test]
    fn batches_get_time_for_each_operation() {
        let ops = |n: usize| serde_json::json!({ "operations": vec![serde_json::json!({}); n] });
        assert_eq!(call_timeout("bookmarks_get_tree", &ops(1000)), CALL_TIMEOUT);
        assert_eq!(
            call_timeout("bookmarks_batch", &serde_json::json!({})),
            CALL_TIMEOUT
        );
        assert_eq!(
            call_timeout("bookmarks_batch", &ops(1000)),
            CALL_TIMEOUT + Duration::from_secs(50)
        );
        // Past the limit the extension refuses at once; no extra time.
        assert_eq!(
            call_timeout("bookmarks_batch", &ops(MAX_BATCH_OPERATIONS + 1)),
            MAX_CALL_TIMEOUT
        );
        assert_eq!(MAX_CALL_TIMEOUT, Duration::from_secs(280));
    }

    #[tokio::test(start_paused = true)]
    async fn a_large_batch_waits_past_the_plain_timeout() {
        let hub = hub();
        let (calls, mut queue) = mpsc::channel(1);
        let _replaced = hub.register("tgt_a", 1, meta(), calls);
        tokio::spawn(async move {
            let call = queue.recv().await.unwrap();
            tokio::time::sleep(CALL_TIMEOUT * 2).await;
            let _ = call
                .reply
                .send(Ok(CallOutcome::Done(serde_json::json!("done"))));
        });
        let args = serde_json::json!({ "operations": vec![serde_json::json!({}); 1000] });
        assert_eq!(
            hub.call("tgt_a", "bookmarks_batch", "agent", "tok_a", args)
                .await,
            Ok(CallOutcome::Done(serde_json::json!("done")))
        );
    }

    #[test]
    fn replaced_connection_cleanup_keeps_the_newer_one_online() {
        let hub = hub();
        let (calls, _receiver) = mpsc::channel(1);
        let mut first = hub.register("tgt_a", 1, meta(), calls.clone());
        let mut second = hub.register("tgt_a", 2, meta(), calls);
        assert!(first.try_recv().is_ok(), "first is told it was replaced");
        assert!(second.try_recv().is_err(), "second is still current");

        hub.unregister("tgt_a", 1);
        assert!(hub.is_online("tgt_a"));
        assert!(matches!(hub.presence("tgt_a"), Presence::Online { .. }));
        hub.unregister("tgt_a", 2);
        assert!(!hub.is_online("tgt_a"));
        assert!(matches!(
            hub.presence("tgt_a"),
            Presence::Offline { last_seen: Some(_) }
        ));
    }
}
