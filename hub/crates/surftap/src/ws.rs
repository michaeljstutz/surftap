use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use data_encoding::BASE64URL_NOPAD;
use ed25519_dalek::{Signature, Signer};
use surftap_protocol::{
    ErrorCode, ExtensionMessage, HubMessage, PROTOCOL_VERSION, ext_transcript, hub_transcript,
};
use tokio::sync::oneshot;
use tracing::{debug, info};

use crate::filter::websocket_origin_allowed;
use crate::{Hub, pairing};

/// Each handshake step must arrive within this window.
pub const HANDSHAKE_STEP_TIMEOUT: Duration = Duration::from_secs(10);

/// Only handshake and pairing messages exist so far, and they are sent before
/// the peer is authenticated; larger messages are rejected by the WebSocket layer before
/// they are buffered.
const MAX_MESSAGE_BYTES: usize = 64 << 10;

static NEXT_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);

pub async fn upgrade(
    State(hub): State<Arc<Hub>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !websocket_origin_allowed(&headers) {
        return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }
    ws.max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| connection(hub, socket))
}

pub(crate) struct HandshakeError {
    code: ErrorCode,
    message: &'static str,
}

impl HandshakeError {
    pub(crate) fn new(code: ErrorCode, message: &'static str) -> Self {
        Self { code, message }
    }
}

async fn connection(hub: Arc<Hub>, mut socket: WebSocket) {
    let outcome = match recv(&mut socket).await {
        Ok(message @ ExtensionMessage::Hello { .. }) => {
            handshake(&hub, &mut socket, message).await.map(Some)
        }
        Ok(message @ ExtensionMessage::PairHello { .. }) => {
            pairing::pair(&hub, &mut socket, message)
                .await
                .map(|()| None)
        }
        Ok(_) => Err(HandshakeError::new(
            ErrorCode::InvalidMessage,
            "expected hello or pair_hello",
        )),
        Err(err) => Err(err),
    };
    let (instance_id, connection_id, mut replaced) = match outcome {
        Ok(Some(registered)) => registered,
        // Paired: the extension reconnects with the normal handshake.
        Ok(None) => {
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
        Err(err) => {
            debug!(code = ?err.code, message = err.message, "connection rejected");
            let _ = send(
                &mut socket,
                &HubMessage::Error {
                    code: err.code,
                    message: err.message.to_owned(),
                },
            )
            .await;
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    };

    info!(%instance_id, "extension connected");

    // Requests and responses arrive with the bookmark tools; until then the
    // channel answers keepalives so the target stays online.
    loop {
        tokio::select! {
            _ = &mut replaced => {
                debug!(%instance_id, "connection replaced by a newer one");
                let _ = socket.send(Message::Close(None)).await;
                break;
            }
            message = socket.recv() => match message {
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(Message::Text(text)))
                    if matches!(serde_json::from_str(&text), Ok(ExtensionMessage::Ping)) =>
                {
                    if send(&mut socket, &HubMessage::Pong).await.is_err() {
                        break;
                    }
                }
                Some(Ok(_)) => {}
            },
        }
    }

    hub.unregister(&instance_id, connection_id);
    info!(%instance_id, "extension disconnected");
}

/// Runs `hello` → `hello_ack` → `auth` → `ready` and returns the
/// authenticated `instanceId`, its connection ID, and the replacement signal.
async fn handshake(
    hub: &Hub,
    socket: &mut WebSocket,
    hello: ExtensionMessage,
) -> Result<(String, u64, oneshot::Receiver<()>), HandshakeError> {
    let ExtensionMessage::Hello {
        protocol_version,
        instance_id,
        ext_nonce,
        meta,
    } = hello
    else {
        unreachable!("dispatched on hello");
    };
    if protocol_version != PROTOCOL_VERSION {
        return Err(HandshakeError::new(
            ErrorCode::UnsupportedVersion,
            "unsupported protocol version",
        ));
    }
    let ext_nonce = decode_fixed::<32>(&ext_nonce).ok_or_else(|| {
        HandshakeError::new(ErrorCode::InvalidMessage, "extNonce must be 32 bytes")
    })?;
    let extension = hub.extension(&instance_id).ok_or_else(|| {
        HandshakeError::new(ErrorCode::RepairNeeded, "unknown instance; pair again")
    })?;

    let mut hub_nonce = [0u8; 32];
    getrandom::fill(&mut hub_nonce).expect("OS random number generator unavailable");
    let hub_sig = hub
        .identity
        .key
        .sign(&hub_transcript(&ext_nonce, &hub_nonce, &instance_id));
    send(
        socket,
        &HubMessage::HelloAck {
            protocol_version: PROTOCOL_VERSION,
            hub_id: hub.identity.hub_id.clone(),
            hub_version: env!("CARGO_PKG_VERSION").to_owned(),
            hub_nonce: BASE64URL_NOPAD.encode(&hub_nonce),
            hub_sig: BASE64URL_NOPAD.encode(&hub_sig.to_bytes()),
        },
    )
    .await?;

    let ExtensionMessage::Auth { ext_sig } = recv(socket).await? else {
        return Err(HandshakeError::new(
            ErrorCode::InvalidMessage,
            "expected auth",
        ));
    };
    let ext_sig = decode_fixed::<64>(&ext_sig)
        .ok_or_else(|| HandshakeError::new(ErrorCode::InvalidMessage, "extSig must be 64 bytes"))?;
    extension
        .public_key
        .verify_strict(
            &ext_transcript(&ext_nonce, &hub_nonce, &hub.identity.hub_id),
            &Signature::from_bytes(&ext_sig),
        )
        .map_err(|_| HandshakeError::new(ErrorCode::AuthFailed, "signature verification failed"))?;

    // Register before `ready` so the order in which connections become
    // visible to the extension is the order in which they replace each other.
    let connection_id = NEXT_CONNECTION_ID.fetch_add(1, Ordering::Relaxed);
    let replaced = hub
        .register_trusted(&instance_id, &extension.public_key, connection_id, meta)
        .ok_or_else(|| {
            HandshakeError::new(ErrorCode::RepairNeeded, "instance was revoked; pair again")
        })?;
    let ready = HubMessage::Ready {
        target_key: extension.slug(),
    };
    if let Err(err) = send(socket, &ready).await {
        hub.unregister(&instance_id, connection_id);
        return Err(err);
    }
    Ok((instance_id, connection_id, replaced))
}

pub(crate) async fn recv(socket: &mut WebSocket) -> Result<ExtensionMessage, HandshakeError> {
    let message = tokio::time::timeout(HANDSHAKE_STEP_TIMEOUT, socket.recv())
        .await
        .map_err(|_| HandshakeError::new(ErrorCode::Timeout, "handshake timed out"))?;
    match message {
        Some(Ok(Message::Text(text))) => serde_json::from_str(&text)
            .map_err(|_| HandshakeError::new(ErrorCode::InvalidMessage, "malformed message")),
        _ => Err(HandshakeError::new(
            ErrorCode::InvalidMessage,
            "expected a text message",
        )),
    }
}

pub(crate) async fn send(
    socket: &mut WebSocket,
    message: &HubMessage,
) -> Result<(), HandshakeError> {
    let text = serde_json::to_string(message).expect("hub messages always serialize");
    socket
        .send(Message::Text(text.into()))
        .await
        .map_err(|_| HandshakeError::new(ErrorCode::InvalidMessage, "connection closed"))
}

pub(crate) fn decode_fixed<const N: usize>(text: &str) -> Option<[u8; N]> {
    BASE64URL_NOPAD
        .decode(text.as_bytes())
        .ok()?
        .try_into()
        .ok()
}
