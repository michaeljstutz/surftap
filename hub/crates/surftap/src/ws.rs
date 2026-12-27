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
use crate::{CallError, CallOutcome, Hub, PendingCall, approvals, pairing};

/// Each handshake step must arrive within this window.
pub const HANDSHAKE_STEP_TIMEOUT: Duration = Duration::from_secs(10);

/// Every message, before and after authentication; larger messages are
/// rejected by the WebSocket layer before they are buffered. Results that
/// do not fit arrive as `call_result_part` pieces.
const MAX_MESSAGE_BYTES: usize = 64 << 10;

/// The most result text sent in parts that one connection may hold at once,
/// across all its calls.
const MAX_RESULT_BYTES: usize = 16 << 20;

/// A peer that stops reading fills the socket buffers; writes that cannot
/// finish within this window end the connection.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

static NEXT_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);

/// Calls queued for one connection before `Hub::call` waits for room.
const CALL_QUEUE: usize = 32;

/// Calls one connection may have sent and not yet finished, including those
/// held for approval; more are refused rather than sent.
pub(crate) const MAX_IN_FLIGHT: usize = 64;

type Reply = oneshot::Sender<Result<CallOutcome, CallError>>;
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
    let mut pending: HashMap<u32, Waiting> = HashMap::new();
    // Calls the browser holds for the user's approval, by hub request ID.
    let mut approving: HashMap<u32, String> = HashMap::new();
    // Result text received so far for calls answering in parts.
    let mut parts: HashMap<u32, String> = HashMap::new();
    // Snapshot uploads refused before their last piece arrived.
    let mut rejected: std::collections::HashSet<u32> = std::collections::HashSet::new();
    // Frees partial results of calls that timed out on an idle connection.
    let mut prune = tokio::time::interval(crate::CALL_TIMEOUT);
    prune.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut next_call_id: u32 = 1;
    loop {
        tokio::select! {
            _ = &mut replaced => {
                debug!(%instance_id, "connection replaced by a newer one");
                let _ = tokio::time::timeout(WRITE_TIMEOUT, socket.send(Message::Close(None))).await;
                break;
            }
            _ = prune.tick() => {
                forget_abandoned(&hub, &mut pending, &mut approving, &mut parts, &mut rejected);
            }
            Some(call) = calls.recv() => {
                // The caller timed out while the call waited in the queue.
                if call.reply.is_closed() {
                    continue;
                }
                // Forget calls whose callers gave up, so an extension that
                // never answers cannot grow the maps.
                forget_abandoned(&hub, &mut pending, &mut approving, &mut parts, &mut rejected);
                if pending.len() + approving.len() >= MAX_IN_FLIGHT {
                    let _ = call.reply.send(Err(CallError::Busy));
                    continue;
                }
                let call_id = allocate_call_id(
                    |id| pending.contains_key(&id) || approving.contains_key(&id),
                    &mut next_call_id,
                );
                let message = HubMessage::Call {
                    call_id,
                    tool: call.tool.clone(),
                    caller: call.caller,
                    caller_id: call.caller_id.clone(),
                    args: call.args,
                };
                if send(&mut socket, &message).await.is_err() {
                    let _ = call.reply.send(Err(CallError::Disconnected));
                    break;
                }
                pending.insert(call_id, Waiting { reply: call.reply, tool: call.tool, caller_id: call.caller_id });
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
                        parts.remove(&call_id);
                        finish(&hub, &mut pending, &mut approving, call_id, Ok(result));
                    }
                    Ok(ExtensionMessage::CallResultPart { call_id, data, last }) => {
                        let live = pending.get(&call_id).is_some_and(|w| !w.reply.is_closed())
                            || approving.contains_key(&call_id);
                        if let Some(answer) = add_part(&mut parts, live, call_id, &data, last) {
                            finish(&hub, &mut pending, &mut approving, call_id, answer);
                        }
                    }
                    Ok(ExtensionMessage::SnapshotPart { call_id, data, last }) => {
                        // The rest of an upload already refused: one answer per upload.
                        if rejected.contains(&call_id) {
                            if last {
                                rejected.remove(&call_id);
                            }
                            continue;
                        }
                        // Only a call still running may save a snapshot.
                        let tool = match pending.get(&call_id) {
                            Some(waiting) if !waiting.reply.is_closed() => Some(waiting.tool.clone()),
                            Some(_) => None,
                            None => approving.get(&call_id).and_then(|id| hub.approvals.waiting_tool(id)),
                        };
                        // A stale call still gets an answer once its last piece arrives.
                        let answer = if tool.is_some() {
                            add_part(&mut parts, true, call_id, &data, last)
                        } else {
                            parts.remove(&call_id);
                            last.then_some(Err(CallError::Disconnected))
                        };
                        let Some(answer) = answer else {
                            continue;
                        };
                        if answer.is_err() && !last {
                            rejected.insert(call_id);
                        }
                        let reply = match save_snapshot(&hub, &instance_id, tool.as_deref(), answer).await {
                            Ok(snapshot) => HubMessage::SnapshotSaved { call_id, snapshot },
                            Err(message) => HubMessage::SnapshotFailed { call_id, message },
                        };
                        if send(&mut socket, &reply).await.is_err() {
                            break;
                        }
                    }
                    Ok(ExtensionMessage::CallError { call_id, code, message }) => {
                        parts.remove(&call_id);
                        let failed = Err(CallError::Failed { code, message });
                        finish(&hub, &mut pending, &mut approving, call_id, failed);
                    }
                    Ok(ExtensionMessage::CallPending { call_id, request_id, expires_at }) => {
                        if let Some(waiting) = pending.remove(&call_id) {
                            let new = hand_over(&hub.approvals, &instance_id, &mut approving, call_id, waiting, &request_id, &expires_at);
                            // Expire the request even if no other approval
                            // comes along to prune it.
                            if new {
                                let weak = Arc::downgrade(&hub);
                                tokio::spawn(async move {
                                    tokio::time::sleep(approvals::APPROVAL_TTL).await;
                                    if let Some(hub) = weak.upgrade() {
                                        hub.approvals.prune();
                                    }
                                });
                            }
                        }
                    }
                    Ok(ExtensionMessage::Status { access, pending_approvals }) => {
                        hub.set_status(&instance_id, connection_id, access, pending_approvals);
                    }
                    _ => {}
                },
                Some(Ok(_)) => {}
            },
        }
    }

    // The browser drops its prompts with the connection.
    for id in approving.values() {
        hub.approvals.resolve(id, Err(CallError::Disconnected));
    }
    hub.unregister(&instance_id, connection_id);
    info!(%instance_id, "extension disconnected");
}

/// A call sent to the extension, waiting for its first answer.
struct Waiting {
    reply: Reply,
    tool: String,
    /// The calling token's ID, which owns any approval this call waits for.
    caller_id: String,
}

/// Tells the caller which approval its call now waits for; true if that
/// approval is new. A caller that gave up could never collect the answer, so
/// its call is forgotten, which also refuses the call's snapshot and keeps a
/// change from running unseen.
fn hand_over(
    approvals: &approvals::Approvals,
    instance_id: &str,
    approving: &mut HashMap<u32, String>,
    call_id: u32,
    waiting: Waiting,
    request_id: &str,
    expires_at: &str,
) -> bool {
    let (id, new) = approvals.open(
        instance_id,
        request_id,
        &waiting.tool,
        &waiting.caller_id,
        expires_at,
    );
    if waiting
        .reply
        .send(Ok(CallOutcome::Pending(id.clone())))
        .is_err()
    {
        // Another caller may share an approval that was already open.
        if new {
            approvals.resolve(&id, Err(CallError::Disconnected));
        }
        return false;
    }
    approving.insert(call_id, id);
    new
}

/// Routes a final answer to its caller, or to the approval it was held for.
fn finish(
    hub: &Hub,
    pending: &mut HashMap<u32, Waiting>,
    approving: &mut HashMap<u32, String>,
    call_id: u32,
    answer: Result<serde_json::Value, CallError>,
) {
    if let Some(waiting) = pending.remove(&call_id) {
        let _ = waiting.reply.send(answer.map(CallOutcome::Done));
    } else if let Some(id) = approving.remove(&call_id) {
        hub.approvals.resolve(&id, answer);
    }
}

fn forget_abandoned(
    hub: &Hub,
    pending: &mut HashMap<u32, Waiting>,
    approving: &mut HashMap<u32, String>,
    parts: &mut HashMap<u32, String>,
    rejected: &mut std::collections::HashSet<u32>,
) {
    pending.retain(|_, waiting| !waiting.reply.is_closed());
    approving.retain(|_, id| hub.approvals.waiting(id));
    let live = |call_id: &u32| pending.contains_key(call_id) || approving.contains_key(call_id);
    parts.retain(|call_id, _| live(call_id));
    rejected.retain(live);
}

/// Checks and saves a snapshot sent in parts; the error is for the browser.
async fn save_snapshot(
    hub: &Hub,
    instance_id: &str,
    tool: Option<&str>,
    answer: Result<serde_json::Value, CallError>,
) -> Result<surftap_protocol::SnapshotResult, String> {
    let tool = tool.ok_or("the call is no longer waiting")?;
    let value = answer.map_err(|err| match err {
        CallError::TooLarge => "the snapshot is larger than this connection may send".to_owned(),
        _ => "the snapshot is not valid JSON".to_owned(),
    })?;
    let data = serde_json::from_value(value).map_err(|err| format!("invalid snapshot: {err}"))?;
    hub.save_snapshot(instance_id, tool, data)
        .await
        .map_err(|err| {
            tracing::warn!(%err, %instance_id, "could not save a snapshot");
            "the hub could not save the snapshot".to_owned()
        })
}

/// Adds one piece of a result sent in parts for a call still `live`.
/// Returns the answer once the last piece arrives or the text passes
/// `MAX_RESULT_BYTES`.
fn add_part(
    parts: &mut HashMap<u32, String>,
    live: bool,
    call_id: u32,
    data: &str,
    last: bool,
) -> Option<Result<serde_json::Value, CallError>> {
    // The caller gave up (e.g. timed out): drop what arrived.
    if !live {
        parts.remove(&call_id);
        return None;
    }
    let held: usize = parts.values().map(String::len).sum();
    if held + data.len() > MAX_RESULT_BYTES {
        parts.remove(&call_id);
        return Some(Err(CallError::TooLarge));
    }
    parts.entry(call_id).or_default().push_str(data);
    if !last {
        return None;
    }
    let text = parts.remove(&call_id).unwrap_or_default();
    Some(serde_json::from_str(&text).map_err(|_| CallError::Malformed))
}

/// Returns the next call ID, skipping IDs still in use after a wrap.
fn allocate_call_id(taken: impl Fn(u32) -> bool, next: &mut u32) -> u32 {
    while taken(*next) {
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
    // The hub proves itself even to an instance it does not know, and refuses
    // it only after that, so the extension can tell a real refusal from an
    // impostor on this port.
    let extension = hub.extension(&instance_id);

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
    let extension = extension.ok_or_else(|| {
        HandshakeError::new(ErrorCode::RepairNeeded, "unknown instance; pair again")
    })?;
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
    fn a_caller_that_left_gets_no_approval() {
        let approvals = approvals::Approvals::default();
        let mut approving = HashMap::new();
        let (reply, response) = oneshot::channel();
        drop(response);
        let waiting = Waiting {
            reply,
            tool: "bookmarks_batch".into(),
            caller_id: "tok_a".into(),
        };
        assert!(!hand_over(
            &approvals,
            "tgt_a",
            &mut approving,
            1,
            waiting,
            "r1",
            "later"
        ));
        assert!(approving.is_empty());
        // Nothing is left open for the browser's prompt to join.
        let (_, new) = approvals.open("tgt_a", "r1", "bookmarks_batch", "tok_a", "later");
        assert!(new);

        // A caller still waiting gets the approval's ID.
        let (reply, mut response) = oneshot::channel();
        let waiting = Waiting {
            reply,
            tool: "bookmarks_batch".into(),
            caller_id: "tok_a".into(),
        };
        assert!(hand_over(
            &approvals,
            "tgt_a",
            &mut approving,
            2,
            waiting,
            "r2",
            "later"
        ));
        let Ok(Ok(CallOutcome::Pending(id))) = response.try_recv() else {
            panic!("no approval ID");
        };
        assert_eq!(approving.get(&2), Some(&id));
        assert_eq!(
            approvals.waiting_tool(&id).as_deref(),
            Some("bookmarks_batch")
        );
    }

    #[test]
    fn call_ids_wrap_and_skip_ids_in_use() {
        let mut next = u32::MAX;
        assert_eq!(allocate_call_id(|id| id == 0, &mut next), u32::MAX);
        assert_eq!(allocate_call_id(|id| id == 0, &mut next), 1);
        assert_eq!(next, 2);
    }

    #[test]
    fn parts_are_dropped_for_abandoned_calls_and_bounded_per_connection() {
        let mut parts = HashMap::new();
        assert!(add_part(&mut parts, true, 2, "{", false).is_none());
        assert!(add_part(&mut parts, false, 2, "}", true).is_none());
        assert!(!parts.contains_key(&2));

        let half = "x".repeat(MAX_RESULT_BYTES / 2);
        assert!(add_part(&mut parts, true, 1, &half, false).is_none());
        assert!(add_part(&mut parts, true, 3, &half, false).is_none());
        assert!(matches!(
            add_part(&mut parts, true, 3, "x", false),
            Some(Err(CallError::TooLarge))
        ));
        assert!(!parts.contains_key(&3));
        assert!(matches!(
            add_part(&mut parts, true, 1, "x", true),
            Some(Err(CallError::Malformed))
        ));
    }
}
