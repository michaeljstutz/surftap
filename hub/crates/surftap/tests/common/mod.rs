#![allow(dead_code)] // Each test binary uses a different subset.

use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use data_encoding::BASE64URL_NOPAD;
use ed25519_dalek::SigningKey;
use surftap::{Hub, HubConfig};
use tempfile::TempDir;
use tokio::sync::oneshot;

pub struct TestHub {
    pub addr: SocketAddr,
    pub hub: Arc<Hub>,
    pub data_dir: TempDir,
    shutdown: Option<oneshot::Sender<()>>,
}

impl Drop for TestHub {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

/// A temp dir only the owner can access, as the hub requires of its data dir
/// (`tempdir()` follows the umask, which may leave it group-writable).
pub fn private_tempdir() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

/// A fixed extension key so tests can sign `auth`.
pub fn extension_key() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}

pub fn extension_instance_id() -> String {
    surftap_protocol::instance_id(&extension_key().verifying_key().to_bytes())
}

/// Writes a `state.json` pairing `extension_key()` as mac-mini/brave/main.
pub fn write_paired_state(data_dir: &Path) {
    let state = serde_json::json!({
        "extensions": [{
            "instanceId": extension_instance_id(),
            "publicKey": BASE64URL_NOPAD.encode(&extension_key().verifying_key().to_bytes()),
            "machine": "mac-mini",
            "browser": "brave",
            "profile": "main",
            "displayName": "Mac Mini",
            "aliases": ["mini"],
        }]
    });
    write_private(&data_dir.join("state.json"), state.to_string().as_bytes());
}

/// Writes a file only the owner can access, as the hub requires.
pub fn write_private(path: &Path, contents: &[u8]) {
    fs::write(path, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

/// Starts a hub on an ephemeral port with one paired extension.
pub async fn spawn_hub(allowed_hosts: &[&str]) -> TestHub {
    let data_dir = private_tempdir();
    write_paired_state(data_dir.path());
    let hub = Arc::new(
        Hub::load(HubConfig {
            data_dir: data_dir.path().to_owned(),
            allowed_hosts: allowed_hosts.iter().map(|h| h.to_string()).collect(),
        })
        .unwrap(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = oneshot::channel::<()>();
    let server_hub = hub.clone();
    tokio::spawn(async move {
        surftap::serve_with_shutdown(listener, server_hub, async {
            let _ = rx.await;
        })
        .await
        .unwrap();
    });
    TestHub {
        addr,
        hub,
        data_dir,
        shutdown: Some(tx),
    }
}
