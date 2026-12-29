#![allow(dead_code)] // Each test binary uses a different subset.

use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use data_encoding::BASE64URL_NOPAD;
use ed25519_dalek::SigningKey;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use surftap::{Hub, HubConfig};
use tempfile::TempDir;
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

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
    spawn_hub_with(allowed_hosts, "ws://127.0.0.1:8277/ws").await
}

pub async fn spawn_hub_with(allowed_hosts: &[&str], public_url: &str) -> TestHub {
    let data_dir = private_tempdir();
    write_paired_state(data_dir.path());
    let hub = Arc::new(
        Hub::load(HubConfig {
            data_dir: data_dir.path().to_owned(),
            allowed_hosts: allowed_hosts.iter().map(|h| h.to_string()).collect(),
            public_url: public_url.to_owned(),
        })
        .unwrap(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = oneshot::channel::<()>();
    let server_hub = hub.clone();
    let mut task = tokio::spawn(async move {
        surftap::serve_with_shutdown(listener, server_hub, async {
            let _ = rx.await;
        })
        .await
    });
    wait_for_admin_socket(data_dir.path(), &mut task).await;
    TestHub {
        addr,
        hub,
        data_dir,
        shutdown: Some(tx),
    }
}

/// Waits for the hub serving `data_dir` to bind its admin socket, failing
/// promptly if the server `task` ends first or never binds it.
pub async fn wait_for_admin_socket<T: std::fmt::Debug>(
    data_dir: &Path,
    task: &mut tokio::task::JoinHandle<T>,
) {
    let socket = data_dir.join(surftap::ADMIN_SOCKET_FILE);
    for _ in 0..1000 {
        if socket.exists() {
            return;
        }
        if task.is_finished() {
            panic!(
                "the hub stopped before binding its admin socket: {:?}",
                task.await
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the hub never bound {}", socket.display());
}

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Upper bound for any single socket read, so a regression fails instead of
/// hanging. Longer than the hub's own step timeout, which some tests await.
pub const READ_DEADLINE: Duration = Duration::from_secs(30);

pub async fn next_frame(
    socket: &mut Socket,
) -> Option<Result<Message, tokio_tungstenite::tungstenite::Error>> {
    tokio::time::timeout(READ_DEADLINE, socket.next())
        .await
        .expect("socket read timed out")
}

pub async fn connect_with(
    addr: SocketAddr,
    headers: &[(&'static str, &str)],
) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
    let mut request = format!("ws://{addr}/ws").into_client_request().unwrap();
    for (name, value) in headers {
        request
            .headers_mut()
            .insert(*name, HeaderValue::from_str(value).unwrap());
    }
    tokio_tungstenite::connect_async(request)
        .await
        .map(|(socket, _)| socket)
}

pub async fn connect(hub: &TestHub) -> Socket {
    connect_with(hub.addr, &[]).await.expect("connect")
}

pub async fn send(socket: &mut Socket, value: Value) {
    socket
        .send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

pub async fn recv(socket: &mut Socket) -> Value {
    loop {
        match next_frame(socket)
            .await
            .expect("socket open")
            .expect("frame")
        {
            Message::Text(text) => return serde_json::from_str(&text).unwrap(),
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("unexpected frame {other:?}"),
        }
    }
}

pub async fn assert_closed(socket: &mut Socket) {
    loop {
        match next_frame(socket).await {
            None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            Some(Ok(other)) => panic!("expected close, got {other:?}"),
        }
    }
}

pub async fn expect_error(socket: &mut Socket, code: &str) {
    let message = recv(socket).await;
    assert_eq!(message["type"], "error", "{message}");
    assert_eq!(message["code"], code, "{message}");
    assert_closed(socket).await;
}

pub fn admin_client(hub: &TestHub) -> surftap::client::AdminClient {
    surftap::client::AdminClient::from_data_dir(hub.data_dir.path()).unwrap()
}

/// An HTTP client connected to the hub's admin socket.
pub fn admin_http(hub: &TestHub) -> reqwest::Client {
    reqwest::Client::builder()
        .unix_socket(hub.data_dir.path().join(surftap::ADMIN_SOCKET_FILE))
        .build()
        .unwrap()
}

/// Raw admin API request with the hub's admin key plus `headers`.
pub async fn admin_request(
    hub: &TestHub,
    method: reqwest::Method,
    path: &str,
    headers: &[(&str, &str)],
) -> reqwest::Response {
    let key = fs::read(hub.data_dir.path().join("admin.key")).unwrap();
    let mut request = admin_http(hub)
        .request(method, format!("http://localhost/admin/api{path}"))
        .bearer_auth(BASE64URL_NOPAD.encode(&key));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.send().await.unwrap()
}

/// The secret from a pairing string (the extension's job in production).
pub fn pairing_secret(pairing_string: &str) -> surftap_protocol::PairingSecret {
    const ALPHABET: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let text = pairing_string.rsplit_once('#').unwrap().1.replace('-', "");
    let bits = text.chars().fold(0u128, |acc, c| {
        (acc << 5) | ALPHABET.find(c).expect("Crockford character") as u128
    });
    let bytes = bits.to_be_bytes();
    bytes[6..].try_into().unwrap()
}

/// A browser extension running the pairing protocol.
pub struct TestExtension {
    pub key: SigningKey,
    pub nonce: [u8; 32],
    pub machine: &'static str,
    pub browser: &'static str,
    pub profile: &'static str,
    pub alias: Option<&'static str>,
}

impl TestExtension {
    pub fn new(seed: u8) -> Self {
        Self {
            key: SigningKey::from_bytes(&[seed; 32]),
            nonce: [seed.wrapping_add(1); 32],
            machine: "laptop",
            browser: "chrome",
            profile: "work",
            alias: Some("lappy"),
        }
    }

    pub fn instance_id(&self) -> String {
        surftap_protocol::instance_id(&self.key.verifying_key().to_bytes())
    }

    pub fn slug(&self) -> String {
        format!("{}/{}/{}", self.machine, self.browser, self.profile)
    }

    pub fn pair_hello(&self) -> Value {
        let mut hello = serde_json::json!({
            "type": "pair_hello",
            "protocolVersion": 3,
            "extPublicKey": BASE64URL_NOPAD.encode(&self.key.verifying_key().to_bytes()),
            "extCommit": BASE64URL_NOPAD.encode(&surftap_protocol::pair_commit(&self.nonce)),
            "machine": self.machine,
            "profile": self.profile,
            "meta": { "extensionVersion": "0.0.0", "browser": self.browser, "os": "linux" },
        });
        if let Some(alias) = self.alias {
            hello["alias"] = alias.into();
        }
        hello
    }

    /// Checks `pair_hello_ack` like the extension would and returns
    /// `pair_confirm` plus the confirmation code the popup would show.
    pub fn confirm(
        &self,
        ack: &Value,
        secret: &surftap_protocol::PairingSecret,
    ) -> (Value, String) {
        self.with_transcript(ack, |transcript, hub_mac| {
            assert_eq!(hub_mac, transcript.hub_mac(secret), "hubMac");
            (
                confirm_message(&transcript, secret, &self.nonce),
                transcript.confirmation_code(&self.nonce),
            )
        })
    }

    /// `pair_confirm` without checking the hub's MAC, as an attacker would send.
    pub fn confirm_unchecked(
        &self,
        ack: &Value,
        secret: &surftap_protocol::PairingSecret,
    ) -> Value {
        self.with_transcript(ack, |transcript, _| {
            confirm_message(&transcript, secret, &self.nonce)
        })
    }

    /// `pair_confirm` revealing `nonce` with a valid MAC over it, though the
    /// commitment was to `self.nonce`.
    pub fn confirm_revealing(
        &self,
        ack: &Value,
        secret: &surftap_protocol::PairingSecret,
        nonce: &[u8; 32],
    ) -> Value {
        self.with_transcript(ack, |transcript, _| {
            confirm_message(&transcript, secret, nonce)
        })
    }

    fn with_transcript<T>(
        &self,
        ack: &Value,
        f: impl FnOnce(surftap_protocol::PairingTranscript<'_>, [u8; 32]) -> T,
    ) -> T {
        assert_eq!(ack["type"], "pair_hello_ack", "{ack}");
        let b64 = |v: &Value| -> [u8; 32] {
            BASE64URL_NOPAD
                .decode(v.as_str().unwrap().as_bytes())
                .unwrap()
                .try_into()
                .unwrap()
        };
        let hub_public_key = b64(&ack["hubPublicKey"]);
        let hub_nonce = b64(&ack["hubNonce"]);
        let ext_public_key = self.key.verifying_key().to_bytes();
        let ext_commit = surftap_protocol::pair_commit(&self.nonce);
        let hub_id = ack["hubId"].as_str().unwrap();
        assert_eq!(hub_id, surftap_protocol::hub_id(&hub_public_key));
        let instance_id = self.instance_id();
        let transcript = surftap_protocol::PairingTranscript {
            hub_id,
            hub_public_key: &hub_public_key,
            instance_id: &instance_id,
            ext_public_key: &ext_public_key,
            ext_commit: &ext_commit,
            hub_nonce: &hub_nonce,
            machine: self.machine,
            browser: self.browser,
            profile: self.profile,
            alias: self.alias,
        };
        f(transcript, b64(&ack["hubMac"]))
    }
}

fn confirm_message(
    transcript: &surftap_protocol::PairingTranscript<'_>,
    secret: &surftap_protocol::PairingSecret,
    nonce: &[u8; 32],
) -> Value {
    serde_json::json!({
        "type": "pair_confirm",
        "extNonce": BASE64URL_NOPAD.encode(nonce),
        "extMac": BASE64URL_NOPAD.encode(&transcript.ext_mac(secret, nonce)),
    })
}

/// Runs the normal handshake with `key` and returns the socket plus the
/// hub's final message (`ready` or `error`).
pub async fn handshake_as(hub: &TestHub, key: &SigningKey) -> (Socket, Value) {
    let (mut socket, ack) = hello_as(hub, key).await;
    if ack["type"] != "hello_ack" {
        return (socket, ack);
    }
    let last = auth(&mut socket, key, &ack).await;
    (socket, last)
}

const HANDSHAKE_NONCE: [u8; 32] = [3; 32];

/// Sends `hello` for `key` and returns the socket with the hub's reply.
pub async fn hello_as(hub: &TestHub, key: &SigningKey) -> (Socket, Value) {
    let instance_id = surftap_protocol::instance_id(&key.verifying_key().to_bytes());
    let mut socket = connect(hub).await;
    send(
        &mut socket,
        serde_json::json!({
            "type": "hello",
            "protocolVersion": 3,
            "instanceId": instance_id,
            "extNonce": BASE64URL_NOPAD.encode(&HANDSHAKE_NONCE),
            "meta": { "extensionVersion": "0.0.0", "browser": "chrome" },
        }),
    )
    .await;
    let ack = recv(&mut socket).await;
    (socket, ack)
}

/// Answers `hello_ack` with a valid `auth` and returns the hub's reply.
pub async fn auth(socket: &mut Socket, key: &SigningKey, ack: &Value) -> Value {
    use ed25519_dalek::Signer;
    let hub_nonce = BASE64URL_NOPAD
        .decode(ack["hubNonce"].as_str().unwrap().as_bytes())
        .unwrap();
    let sig = key.sign(&surftap_protocol::ext_transcript(
        &HANDSHAKE_NONCE,
        &hub_nonce,
        ack["hubId"].as_str().unwrap(),
    ));
    send(
        socket,
        serde_json::json!({ "type": "auth", "extSig": BASE64URL_NOPAD.encode(&sig.to_bytes()) }),
    )
    .await;
    recv(socket).await
}

/// Answers the next call, a backup request, with `nodes`; `ask` sends
/// `call_pending` first. Returns the call and the saved backup's ID.
pub async fn send_backup(socket: &mut Socket, nodes: Value, ask: bool) -> (Value, String) {
    let call = recv(socket).await;
    let id = call["callId"].clone();
    if ask {
        send(
            socket,
            json!({"type": "call_pending", "callId": id, "requestId": "r1", "expiresAt": "2026-12-26T12:10:00.000Z"}),
        )
        .await;
    }
    let data = json!({"nodes": nodes}).to_string();
    send(
        socket,
        json!({"type": "backup_part", "callId": id, "data": data, "last": true}),
    )
    .await;
    let saved = recv(socket).await;
    assert_eq!(saved["type"], "backup_saved", "{saved}");
    send(
        socket,
        json!({"type": "call_result", "callId": id, "result": saved["backup"]}),
    )
    .await;
    (
        call,
        saved["backup"]["backupId"].as_str().unwrap().to_owned(),
    )
}

pub fn folder(id: &str, parent: &str, title: &str, path: &str) -> Value {
    json!({"id": id, "parentId": parent, "index": 0, "kind": "folder", "title": title, "path": path})
}

pub fn bookmark(id: &str, parent: &str, title: &str, path: &str) -> Value {
    json!({"id": id, "parentId": parent, "index": 0, "kind": "bookmark", "title": title, "url": format!("https://{id}.example/"), "path": path})
}

/// Pairs `ext` through the admin API, running `before_approve` while the
/// request is pending, and returns the pending request as JSON.
pub async fn pair_via_api(
    hub: &TestHub,
    ext: &TestExtension,
    before_approve: impl AsyncFnOnce(),
) -> Value {
    let started: Value = admin_request(hub, reqwest::Method::POST, "/pairing", &[])
        .await
        .json()
        .await
        .unwrap();
    let session = started["session"].as_u64().unwrap();
    let mut socket = connect(hub).await;
    send(&mut socket, ext.pair_hello()).await;
    let ack = recv(&mut socket).await;
    let secret = pairing_secret(started["pairingString"].as_str().unwrap());
    send(&mut socket, ext.confirm(&ack, &secret).0).await;
    let mut status = Value::Null;
    for _ in 0..200 {
        status = admin_request(
            hub,
            reqwest::Method::GET,
            &format!("/pairing/{session}"),
            &[],
        )
        .await
        .json()
        .await
        .unwrap();
        if status["state"] == "pending" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(status["state"], "pending", "{status}");
    before_approve().await;
    let approve = admin_request(
        hub,
        reqwest::Method::POST,
        &format!("/pairing/{session}/approve"),
        &[],
    )
    .await;
    assert_eq!(approve.status(), 204);
    assert_eq!(recv(&mut socket).await["type"], "pair_complete");
    status["request"].clone()
}
