mod common;

use std::net::SocketAddr;
use std::time::Duration;

use common::{TestHub, extension_instance_id, extension_key, spawn_hub};
use data_encoding::BASE64URL_NOPAD;
use ed25519_dalek::{Signature, Signer};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use surftap_protocol::{ext_transcript, hub_transcript};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const EXT_NONCE: [u8; 32] = [9u8; 32];

/// Upper bound for any single socket read, so a regression fails instead of
/// hanging. Longer than the hub's own step timeout, which some tests await.
const READ_DEADLINE: Duration = Duration::from_secs(30);

async fn next_frame(
    socket: &mut Socket,
) -> Option<Result<Message, tokio_tungstenite::tungstenite::Error>> {
    tokio::time::timeout(READ_DEADLINE, socket.next())
        .await
        .expect("socket read timed out")
}

async fn connect_with(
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

async fn connect(hub: &TestHub) -> Socket {
    connect_with(hub.addr, &[]).await.expect("connect")
}

async fn send(socket: &mut Socket, value: Value) {
    socket
        .send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn recv(socket: &mut Socket) -> Value {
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

async fn assert_closed(socket: &mut Socket) {
    loop {
        match next_frame(socket).await {
            None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            Some(Ok(other)) => panic!("expected close, got {other:?}"),
        }
    }
}

fn hello(instance_id: &str, protocol_version: u32, ext_nonce: &str) -> Value {
    json!({
        "type": "hello",
        "protocolVersion": protocol_version,
        "instanceId": instance_id,
        "extNonce": ext_nonce,
        "meta": { "extensionVersion": "0.0.0", "browser": "brave" },
    })
}

fn valid_hello() -> Value {
    hello(
        &extension_instance_id(),
        1,
        &BASE64URL_NOPAD.encode(&EXT_NONCE),
    )
}

fn decode(value: &Value) -> Vec<u8> {
    BASE64URL_NOPAD
        .decode(value.as_str().unwrap().as_bytes())
        .unwrap()
}

async fn expect_error(socket: &mut Socket, code: &str) {
    let message = recv(socket).await;
    assert_eq!(message["type"], "error", "{message}");
    assert_eq!(message["code"], code, "{message}");
    assert_closed(socket).await;
}

/// Sends `hello`, checks `hello_ack`, and returns the hub nonce and hub ID.
async fn hello_ack(hub: &TestHub, socket: &mut Socket) -> (Vec<u8>, String) {
    send(socket, valid_hello()).await;
    let ack = recv(socket).await;
    assert_eq!(ack["type"], "hello_ack", "{ack}");
    assert_eq!(ack["protocolVersion"], 1);
    assert_eq!(ack["hubId"], hub.hub.identity.hub_id.as_str());
    assert_eq!(ack["hubVersion"], env!("CARGO_PKG_VERSION"));

    let hub_nonce = decode(&ack["hubNonce"]);
    assert_eq!(hub_nonce.len(), 32);
    let hub_sig = Signature::from_bytes(&decode(&ack["hubSig"]).try_into().unwrap());
    hub.hub
        .identity
        .key
        .verifying_key()
        .verify_strict(
            &hub_transcript(&EXT_NONCE, &hub_nonce, &extension_instance_id()),
            &hub_sig,
        )
        .expect("hubSig verifies against the hub key");
    (hub_nonce, ack["hubId"].as_str().unwrap().to_owned())
}

fn auth(hub_nonce: &[u8], hub_id: &str) -> Value {
    let sig = extension_key().sign(&ext_transcript(&EXT_NONCE, hub_nonce, hub_id));
    json!({ "type": "auth", "extSig": BASE64URL_NOPAD.encode(&sig.to_bytes()) })
}

async fn authenticate(hub: &TestHub) -> Socket {
    let mut socket = connect(hub).await;
    let (hub_nonce, hub_id) = hello_ack(hub, &mut socket).await;
    send(&mut socket, auth(&hub_nonce, &hub_id)).await;
    let ready = recv(&mut socket).await;
    assert_eq!(
        ready,
        json!({ "type": "ready", "targetKey": "mac-mini/brave/main" })
    );
    socket
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    for _ in 0..100 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("condition not met within 1s");
}

#[tokio::test]
async fn paired_extension_completes_the_handshake() {
    let hub = spawn_hub(&[]).await;
    let mut socket = authenticate(&hub).await;
    assert!(hub.hub.is_online(&extension_instance_id()));

    // Requests are not defined yet; other frames must not drop the session.
    send(&mut socket, json!({ "type": "future_request" })).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(hub.hub.is_online(&extension_instance_id()));

    socket.close(None).await.unwrap();
    wait_until(|| !hub.hub.is_online(&extension_instance_id())).await;
}

#[tokio::test]
async fn hub_tolerates_unknown_extension_fields() {
    let hub = spawn_hub(&[]).await;
    let mut socket = connect(&hub).await;
    let mut message = valid_hello();
    message["futureField"] = json!(true);
    message["meta"]["futureMeta"] = json!("x");
    send(&mut socket, message).await;
    assert_eq!(recv(&mut socket).await["type"], "hello_ack");
}

#[tokio::test]
async fn rejects_unsupported_protocol_version() {
    let hub = spawn_hub(&[]).await;
    let mut socket = connect(&hub).await;
    send(
        &mut socket,
        hello(
            &extension_instance_id(),
            2,
            &BASE64URL_NOPAD.encode(&EXT_NONCE),
        ),
    )
    .await;
    expect_error(&mut socket, "unsupported_version").await;
}

#[tokio::test]
async fn rejects_unknown_instance() {
    let hub = spawn_hub(&[]).await;
    let mut socket = connect(&hub).await;
    send(
        &mut socket,
        hello(
            "tgt_aaaaaaaaaaaaaaaa",
            1,
            &BASE64URL_NOPAD.encode(&EXT_NONCE),
        ),
    )
    .await;
    expect_error(&mut socket, "repair_needed").await;
}

#[tokio::test]
async fn rejects_malformed_messages() {
    let hub = spawn_hub(&[]).await;
    for message in [
        hello(&extension_instance_id(), 1, "AAAA"),
        hello(&extension_instance_id(), 1, "not base64!"),
        json!({ "type": "auth", "extSig": "AA" }),
        json!({ "type": "hello" }),
    ] {
        let mut socket = connect(&hub).await;
        send(&mut socket, message.clone()).await;
        expect_error(&mut socket, "invalid_message").await;
    }

    let mut socket = connect(&hub).await;
    socket
        .send(Message::Binary(vec![1, 2, 3].into()))
        .await
        .unwrap();
    expect_error(&mut socket, "invalid_message").await;
}

#[tokio::test]
async fn rejects_a_bad_signature() {
    let hub = spawn_hub(&[]).await;
    let mut socket = connect(&hub).await;
    let (hub_nonce, _) = hello_ack(&hub, &mut socket).await;
    // Signed over the wrong hub ID, as an impostor relaying to another hub would.
    send(&mut socket, auth(&hub_nonce, "hub_aaaaaaaaaaaaaaaa")).await;
    expect_error(&mut socket, "auth_failed").await;
    assert!(!hub.hub.is_online(&extension_instance_id()));
}

#[tokio::test]
async fn rejects_a_truncated_signature() {
    let hub = spawn_hub(&[]).await;
    let mut socket = connect(&hub).await;
    hello_ack(&hub, &mut socket).await;
    send(&mut socket, json!({ "type": "auth", "extSig": "AA" })).await;
    expect_error(&mut socket, "invalid_message").await;
}

#[tokio::test]
async fn rejects_hello_in_place_of_auth() {
    let hub = spawn_hub(&[]).await;
    let mut socket = connect(&hub).await;
    hello_ack(&hub, &mut socket).await;
    send(&mut socket, valid_hello()).await;
    expect_error(&mut socket, "invalid_message").await;
}

#[tokio::test]
async fn hub_nonces_are_fresh_so_auth_cannot_be_replayed() {
    let hub = spawn_hub(&[]).await;
    let mut first = connect(&hub).await;
    let (first_nonce, hub_id) = hello_ack(&hub, &mut first).await;
    let mut second = connect(&hub).await;
    let (second_nonce, _) = hello_ack(&hub, &mut second).await;
    assert_ne!(first_nonce, second_nonce);

    // Same extNonce on both, so only the hub nonce stops the replay.
    send(&mut second, auth(&first_nonce, &hub_id)).await;
    expect_error(&mut second, "auth_failed").await;
}

#[tokio::test]
async fn rejects_oversized_messages_before_auth() {
    let hub = spawn_hub(&[]).await;
    let mut socket = connect(&hub).await;
    let mut message = valid_hello();
    message["meta"]["padding"] = json!("x".repeat(70 * 1024));
    send(&mut socket, message).await;
    loop {
        match next_frame(&mut socket).await {
            None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
            Some(Ok(Message::Text(text))) => {
                let value: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(value["type"], "error", "{value}");
            }
            Some(Ok(other)) => panic!("unexpected frame {other:?}"),
        }
    }
    assert!(!hub.hub.is_online(&extension_instance_id()));
}

#[tokio::test(start_paused = true)]
async fn times_out_a_silent_client() {
    let hub = spawn_hub(&[]).await;
    let mut socket = connect(&hub).await;
    expect_error(&mut socket, "timeout").await;
}

#[tokio::test]
async fn newer_connection_replaces_the_older_one() {
    let hub = spawn_hub(&[]).await;
    let mut first = authenticate(&hub).await;
    let _second = authenticate(&hub).await;

    assert_closed(&mut first).await;
    // The first connection's cleanup must not mark the instance offline.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(hub.hub.is_online(&extension_instance_id()));
}

#[tokio::test]
async fn rejects_web_page_origins() {
    let hub = spawn_hub(&[]).await;
    for origin in ["https://evil.example", "http://localhost:3000", "null"] {
        let err = connect_with(hub.addr, &[("origin", origin)])
            .await
            .expect_err("handshake must be refused");
        let tokio_tungstenite::tungstenite::Error::Http(response) = err else {
            panic!("expected HTTP error for {origin}, got {err:?}");
        };
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{origin}");
    }
}

#[tokio::test]
async fn accepts_extension_origins() {
    let hub = spawn_hub(&[]).await;
    for origin in ["chrome-extension://abcdef", "moz-extension://1234-5678"] {
        let mut socket = connect_with(hub.addr, &[("origin", origin)])
            .await
            .expect("extension origin accepted");
        send(&mut socket, valid_hello()).await;
        assert_eq!(recv(&mut socket).await["type"], "hello_ack", "{origin}");
    }
}

#[tokio::test]
async fn host_allowlist_guards_the_websocket() {
    let hub = spawn_hub(&["Hub.Example.ts.net"]).await;

    let err = connect_with(hub.addr, &[("host", "evil.example")])
        .await
        .expect_err("unlisted host refused");
    let tokio_tungstenite::tungstenite::Error::Http(response) = err else {
        panic!("expected HTTP error, got {err:?}");
    };
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    for host in ["hub.example.ts.net:47831", "localhost", "[::1]:47831"] {
        let mut socket = connect_with(hub.addr, &[("host", host)])
            .await
            .unwrap_or_else(|err| panic!("{host} refused: {err:?}"));
        send(&mut socket, valid_hello()).await;
        assert_eq!(recv(&mut socket).await["type"], "hello_ack", "{host}");
    }
}
