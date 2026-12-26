use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::{Json, Router, middleware, routing::get};
use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

mod filter;
mod store;
mod ws;

pub use store::{HubIdentity, PairedExtension, default_data_dir};
pub use ws::HANDSHAKE_STEP_TIMEOUT;

pub struct HubConfig {
    pub data_dir: PathBuf,
    /// Hostnames accepted in `Host` besides loopback, e.g. a Tailscale name.
    pub allowed_hosts: Vec<String>,
}

pub struct Hub {
    pub identity: HubIdentity,
    pub extensions: HashMap<String, PairedExtension>,
    allowed_hosts: Vec<String>,
    online: Mutex<HashMap<String, OnlineConnection>>,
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
        let extensions = store::load_paired_extensions(&data_dir)?;
        Ok(Self {
            identity,
            extensions,
            allowed_hosts: config
                .allowed_hosts
                .into_iter()
                .map(|host| host.to_ascii_lowercase())
                .collect(),
            online: Mutex::new(HashMap::new()),
        })
    }

    pub fn is_online(&self, instance_id: &str) -> bool {
        self.online.lock().unwrap().contains_key(instance_id)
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
    axum::serve(listener, build_router(hub))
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
            extensions: HashMap::new(),
            allowed_hosts: vec![],
            online: Mutex::new(HashMap::new()),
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
