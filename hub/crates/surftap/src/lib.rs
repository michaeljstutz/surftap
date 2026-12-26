use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::{Json, Router, middleware, routing::get};
use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

mod admin;
pub mod client;
mod filter;
mod pairing;
mod store;
mod ws;

pub use admin::{PairingRequest, PairingStatus, StartedPairing, TargetSummary};
pub use pairing::{APPROVAL_TIMEOUT, MAX_PAIRING_FAILURES, PAIRING_TTL};
pub use store::{HubIdentity, PairedExtension, default_data_dir, open_data_dir, read_admin_key};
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
    extensions: Mutex<HashMap<String, PairedExtension>>,
    allowed_hosts: Vec<String>,
    online: Mutex<HashMap<String, OnlineConnection>>,
    pairing: Mutex<pairing::Pairing>,
}

struct OnlineConnection {
    id: u64,
    replaced: oneshot::Sender<()>,
}

impl Hub {
    /// Loads (or creates) the hub key and reads paired extensions.
    pub fn load(config: HubConfig) -> io::Result<Self> {
        // Resolved once so a retargeted data-dir symlink cannot split the key
        // and pairing state; ancestors of the data dir are trusted.
        let data_dir = store::resolve_data_dir(&config.data_dir)?;
        let identity = store::load_or_create_identity(&data_dir)?;
        let admin_key = store::load_or_create_admin_key(&data_dir)?;
        let extensions = store::load_paired_extensions(&data_dir)?;
        Ok(Self {
            identity,
            data_dir,
            admin_key,
            public_url: config.public_url,
            extensions: Mutex::new(extensions),
            allowed_hosts: config
                .allowed_hosts
                .into_iter()
                .map(|host| host.to_ascii_lowercase())
                .collect(),
            online: Mutex::new(HashMap::new()),
            pairing: Mutex::new(pairing::Pairing::default()),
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

    /// Stores a newly paired extension, revoking any other instance with the
    /// same slug. State is saved before the change is visible, and replaced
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
    ) -> Option<oneshot::Receiver<()>> {
        let extensions = self.extensions.lock().unwrap();
        if extensions.get(instance_id).map(|e| e.public_key) != Some(*public_key) {
            return None;
        }
        let replaced = self.register(instance_id, id);
        drop(extensions);
        Some(replaced)
    }

    fn disconnect(&self, instance_id: &str) {
        if let Some(connection) = self.online.lock().unwrap().remove(instance_id) {
            let _ = connection.replaced.send(());
        }
    }

    /// Marks the instance online. A previous connection for the same instance
    /// is told to close; the returned receiver fires if this one is replaced.
    fn register(&self, instance_id: &str, id: u64) -> oneshot::Receiver<()> {
        let (replaced, signal) = oneshot::channel();
        let previous = self
            .online
            .lock()
            .unwrap()
            .insert(instance_id.to_owned(), OnlineConnection { id, replaced });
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
        }
    }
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
        .nest("/admin/api", admin::router(hub.clone()))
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
    // Peer addresses let the admin API refuse non-loopback clients.
    axum::serve(
        listener,
        build_router(hub).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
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
            extensions: Mutex::new(HashMap::new()),
            allowed_hosts: vec![],
            online: Mutex::new(HashMap::new()),
            pairing: Mutex::new(pairing::Pairing::default()),
        }
    }

    #[test]
    fn replaced_connection_cleanup_keeps_the_newer_one_online() {
        let hub = hub();
        let mut first = hub.register("tgt_a", 1);
        let mut second = hub.register("tgt_a", 2);
        assert!(first.try_recv().is_ok(), "first is told it was replaced");
        assert!(second.try_recv().is_err(), "second is still current");

        hub.unregister("tgt_a", 1);
        assert!(hub.is_online("tgt_a"));
        hub.unregister("tgt_a", 2);
        assert!(!hub.is_online("tgt_a"));
    }
}
