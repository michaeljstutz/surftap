use std::collections::HashMap;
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
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info};

use crate::filter::websocket_origin_allowed;
use crate::{CallError, Hub, PendingCall, pairing};

/// Each handshake step must arrive within this window.
pub const HANDSHAKE_STEP_TIMEOUT: Duration = Duration::from_secs(10);

/// Handshake and pairing messages arrive before the peer is authenticated,
/// and tool results so far are small; larger messages are rejected by the
/// WebSocket layer before they are buffered.
const MAX_MESSAGE_BYTES: usize = 64 << 10;

/// A peer that stops reading fills the socket buffers; writes that cannot
/// finish within this window end the connection.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

static NEXT_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);

/// Calls queued for one connection before `Hub::call` waits for room.
const CALL_QUEUE: usize = 32;

type Reply = oneshot::Sender<Result<serde_json::Value, CallError>>;
type Registered = (
    String,
    u64,
    oneshot::Receiver<()>,
    mpsc::Receiver<PendingCall>,
);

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
    let (instance_id, connection_id, mut replaced, mut calls) = match outcome {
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

    // Calls waiting for an answer. Dropping the map on exit tells their
    // callers the connection closed.
    let mut pending: HashMap<u32, Reply> = HashMap::new();
    let mut next_call_id: u32 = 1;
    loop {
        tokio::select! {
            _ = &mut replaced => {
                debug!(%instance_id, "connection replaced by a newer one");
                let _ = tokio::time::timeout(WRITE_TIMEOUT, socket.send(Message::Close(None))).await;
                break;
            }
            Some(call) = calls.recv() => {
                // The caller timed out while the call waited in the queue.
                if call.reply.is_closed() {
                    continue;
                }
                // Forget calls whose callers gave up, so an extension that
                // never answers cannot grow the map.
                pending.retain(|_, reply| !reply.is_closed());
                let call_id = allocate_call_id(&pending, &mut next_call_id);
                let message = HubMessage::Call {
                    call_id,
                    tool: call.tool,
                    caller: call.caller,
                    args: call.args,
                };
                if send(&mut socket, &message).await.is_err() {
                    let _ = call.reply.send(Err(CallError::Disconnected));
                    break;
                }
                pending.insert(call_id, call.reply);
            }
            message = socket.recv() => match message {
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(Message::Text(text))) => match serde_json::from_str(&text) {
                    Ok(ExtensionMessage::Ping) => {
                        if send(&mut socket, &HubMessage::Pong).await.is_err() {
                            break;
                        }
                    }
                    Ok(ExtensionMessage::CallResult { call_id, result }) => {
                        if let Some(reply) = pending.remove(&call_id) {
                            let _ = reply.send(Ok(result));
                        }
                    }
                    Ok(ExtensionMessage::CallError { call_id, code, message }) => {
                        if let Some(reply) = pending.remove(&call_id) {
                            let _ = reply.send(Err(CallError::Failed { code, message }));
                        }
                    }
                    _ => {}
                },
                Some(Ok(_)) => {}
            },
        }
    }

    hub.unregister(&instance_id, connection_id);
    info!(%instance_id, "extension disconnected");
}

/// Returns the next call ID, skipping IDs still waiting after a wrap.
fn allocate_call_id(pending: &HashMap<u32, Reply>, next: &mut u32) -> u32 {
    while pending.contains_key(next) {
        *next = next.wrapping_add(1);
    }
    let call_id = *next;
    *next = next.wrapping_add(1);
    call_id
}

/// Runs `hello` → `hello_ack` → `auth` → `ready` and returns the
/// authenticated `instanceId`, its connection ID, the replacement signal,
/// and the queue of tool calls for this connection.
async fn handshake(
    hub: &Hub,
    socket: &mut WebSocket,
    hello: ExtensionMessage,
) -> Result<Registered, HandshakeError> {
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
    let (call_sender, calls) = mpsc::channel(CALL_QUEUE);
    let replaced = hub
        .register_trusted(
            &instance_id,
            &extension.public_key,
            connection_id,
            meta,
            call_sender,
        )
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
    Ok((instance_id, connection_id, replaced, calls))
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
    match tokio::time::timeout(WRITE_TIMEOUT, socket.send(Message::Text(text.into()))).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(HandshakeError::new(
            ErrorCode::InvalidMessage,
            "connection closed",
        )),
    }
}

pub(crate) fn decode_fixed<const N: usize>(text: &str) -> Option<[u8; N]> {
    BASE64URL_NOPAD
        .decode(text.as_bytes())
        .ok()?
        .try_into()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_ids_wrap_and_skip_waiting_calls() {
        let mut pending = HashMap::new();
        let (reply, _rx) = oneshot::channel();
        pending.insert(0, reply);
        let mut next = u32::MAX;
        assert_eq!(allocate_call_id(&pending, &mut next), u32::MAX);
        assert_eq!(allocate_call_id(&pending, &mut next), 1);
        assert_eq!(next, 2);
    }
}
