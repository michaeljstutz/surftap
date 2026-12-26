use std::io;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use data_encoding::BASE64URL_NOPAD;
use ed25519_dalek::VerifyingKey;
use surftap_protocol::{
    ErrorCode, ExtensionMessage, ExtensionMeta, HubMessage, PROTOCOL_VERSION, PairingSecret,
    PairingTranscript, instance_id, pairing_string,
};
use tokio::sync::oneshot;
use tokio::time::Instant;
use tracing::info;

use crate::admin::{PairingRequest, PairingStatus, Replaced, StartedPairing};
use crate::ws::{HandshakeError, decode_fixed, recv, send};
use crate::{Hub, PairedExtension};

/// How long a pairing string stays usable.
pub const PAIRING_TTL: Duration = Duration::from_secs(120);
/// How long a verified request waits for the operator.
pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);
/// Bad MACs or commitments before the session is burned.
pub const MAX_PAIRING_FAILURES: u32 = 5;

const MAX_NAME_CHARS: usize = 64;

#[derive(Default)]
pub(crate) struct Pairing {
    session: Option<Session>,
}

struct Session {
    id: u64,
    secret: PairingSecret,
    expires_at: Instant,
    failures: u32,
    /// A connection is between `pair_hello` and the end of verification;
    /// others are turned away so one session has one peer at a time.
    in_flight: bool,
    state: State,
}

enum State {
    Waiting,
    Pending {
        request: Box<PairingRequest>,
        decide: Option<oneshot::Sender<bool>>,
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

impl Session {
    fn expire_if_due(&mut self) {
        if matches!(self.state, State::Waiting) && Instant::now() >= self.expires_at {
            self.state = State::Expired;
        }
    }
}

/// A random session ID, so a decision aimed at a session from before a hub
/// restart cannot land on a new one. Kept below 2^53 to survive JSON numbers
/// in JavaScript.
fn new_session_id(previous: Option<u64>) -> u64 {
    loop {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).expect("OS random number generator unavailable");
        let id = u64::from_le_bytes(bytes) & ((1 << 53) - 1);
        if id != 0 && Some(id) != previous {
            return id;
        }
    }
}

impl Hub {
    /// Opens a new pairing session, ending any previous one.
    pub(crate) fn start_pairing(&self) -> StartedPairing {
        let mut secret = [0u8; 10];
        getrandom::fill(&mut secret).expect("OS random number generator unavailable");
        let mut pairing = self.pairing.lock().unwrap();
        let id = new_session_id(pairing.session.as_ref().map(|s| s.id));
        pairing.session = Some(Session {
            id,
            secret,
            expires_at: Instant::now() + PAIRING_TTL,
            failures: 0,
            in_flight: false,
            state: State::Waiting,
        });
        info!("pairing session opened");
        StartedPairing {
            session: id,
            pairing_string: pairing_string(&self.public_url, &secret),
            expires_in_secs: PAIRING_TTL.as_secs(),
        }
    }

    /// The pairing string while `session` is current and waiting.
    pub(crate) fn pairing_string_for(&self, session: u64) -> Option<String> {
        let mut pairing = self.pairing.lock().unwrap();
        let session = pairing.session.as_mut().filter(|s| s.id == session)?;
        session.expire_if_due();
        matches!(session.state, State::Waiting)
            .then(|| pairing_string(&self.public_url, &session.secret))
    }

    /// Status of `session`, or `Superseded` once a newer session replaced it.
    pub(crate) fn pairing_status(&self, session: u64) -> PairingStatus {
        let mut pairing = self.pairing.lock().unwrap();
        let Some(session) = pairing.session.as_mut().filter(|s| s.id == session) else {
            return PairingStatus::Superseded;
        };
        session.expire_if_due();
        match &session.state {
            State::Waiting => PairingStatus::Waiting {
                expires_in_secs: session
                    .expires_at
                    .saturating_duration_since(Instant::now())
                    .as_secs(),
            },
            State::Pending { request, .. } => PairingStatus::Pending {
                request: request.clone(),
            },
            State::Approved { target_key } => PairingStatus::Approved {
                target_key: target_key.clone(),
            },
            State::Rejected => PairingStatus::Rejected,
            State::Expired => PairingStatus::Expired,
            State::Burned => PairingStatus::Burned,
            State::Cancelled => PairingStatus::Cancelled,
            State::Failed => PairingStatus::Failed,
        }
    }

    /// Delivers the operator's decision for `session`. Returns false if that
    /// session is not the current one or has nothing pending.
    pub(crate) fn decide_pairing(&self, session: u64, approve: bool) -> bool {
        let mut pairing = self.pairing.lock().unwrap();
        match pairing
            .session
            .as_mut()
            .filter(|s| s.id == session)
            .map(|s| &mut s.state)
        {
            Some(State::Pending { decide, .. }) => decide
                .take()
                .is_some_and(|decide| decide.send(approve).is_ok()),
            _ => false,
        }
    }

    /// Stores an approved extension if `id` is still the current session. The
    /// pairing lock is held across the write, so a session started meanwhile
    /// cannot be overtaken by a stale approval.
    fn commit_pairing(&self, id: u64, extension: PairedExtension) -> io::Result<bool> {
        let mut pairing = self.pairing.lock().unwrap();
        let Some(session) = pairing.session.as_mut().filter(|s| s.id == id) else {
            return Ok(false);
        };
        let target_key = extension.slug();
        match self.add_extension(extension) {
            Ok(()) => {
                session.state = State::Approved { target_key };
                Ok(true)
            }
            Err(err) => {
                session.state = State::Failed;
                Err(err)
            }
        }
    }

    /// Updates the session only if it is still the one this connection claimed.
    fn update_session(&self, id: u64, update: impl FnOnce(&mut Session)) {
        if let Some(session) = self.pairing.lock().unwrap().session.as_mut()
            && session.id == id
        {
            update(session);
        }
    }
}

/// Clears `in_flight` however the connection ends.
struct Claim<'a> {
    hub: &'a Hub,
    id: u64,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.hub.update_session(self.id, |s| s.in_flight = false);
    }
}

struct Hello {
    ext_public_key: [u8; 32],
    ext_commit: [u8; 32],
    machine: String,
    profile: String,
    alias: Option<String>,
    meta: ExtensionMeta,
}

/// Runs `pair_hello` → `pair_hello_ack` → `pair_confirm`, waits for the
/// operator, and on approval stores the key before sending `pair_complete`.
pub(crate) async fn pair(
    hub: &Hub,
    socket: &mut WebSocket,
    message: ExtensionMessage,
) -> Result<(), HandshakeError> {
    let hello = parse_hello(message)?;
    let instance_id = instance_id(&hello.ext_public_key);

    let (claim, secret) = claim(hub)?;
    let mut hub_nonce = [0u8; 32];
    getrandom::fill(&mut hub_nonce).expect("OS random number generator unavailable");
    let hub_public_key = hub.identity.key.verifying_key().to_bytes();
    let transcript = PairingTranscript {
        hub_id: &hub.identity.hub_id,
        hub_public_key: &hub_public_key,
        instance_id: &instance_id,
        ext_public_key: &hello.ext_public_key,
        ext_commit: &hello.ext_commit,
        hub_nonce: &hub_nonce,
        machine: &hello.machine,
        browser: &hello.meta.browser,
        profile: &hello.profile,
        alias: hello.alias.as_deref(),
    };
    send(
        socket,
        &HubMessage::PairHelloAck {
            protocol_version: PROTOCOL_VERSION,
            hub_id: hub.identity.hub_id.clone(),
            hub_public_key: BASE64URL_NOPAD.encode(&hub_public_key),
            hub_nonce: BASE64URL_NOPAD.encode(&hub_nonce),
            hub_mac: BASE64URL_NOPAD.encode(&transcript.hub_mac(&secret)),
        },
    )
    .await?;

    let ExtensionMessage::PairConfirm { ext_nonce, ext_mac } = recv(socket).await? else {
        return Err(HandshakeError::new(
            ErrorCode::InvalidMessage,
            "expected pair_confirm",
        ));
    };
    let ext_nonce = decode_fixed::<32>(&ext_nonce).ok_or_else(|| {
        HandshakeError::new(ErrorCode::InvalidMessage, "extNonce must be 32 bytes")
    })?;
    let ext_mac = BASE64URL_NOPAD
        .decode(ext_mac.as_bytes())
        .map_err(|_| HandshakeError::new(ErrorCode::InvalidMessage, "extMac must be base64url"))?;
    if !transcript.verify_ext(&secret, &ext_nonce, &ext_mac) {
        hub.update_session(claim.id, |s| {
            s.failures += 1;
            if s.failures >= MAX_PAIRING_FAILURES {
                s.state = State::Burned;
            }
        });
        return Err(HandshakeError::new(
            ErrorCode::PairingFailed,
            "pairing verification failed",
        ));
    }

    let slug = format!("{}/{}/{}", hello.machine, hello.meta.browser, hello.profile);
    let replaces = hub
        .extensions()
        .into_iter()
        .find(|e| e.slug() == slug && e.instance_id != instance_id)
        .map(|e| Replaced {
            instance_id: e.instance_id,
            slug: slug.clone(),
        });
    let request = PairingRequest {
        instance_id: instance_id.clone(),
        machine: hello.machine.clone(),
        browser: hello.meta.browser.clone(),
        profile: hello.profile.clone(),
        alias: hello.alias.clone(),
        extension_version: hello.meta.extension_version.clone(),
        browser_version: hello.meta.browser_version.clone(),
        os: hello.meta.os.clone(),
        code: transcript.confirmation_code(&ext_nonce),
        replaces,
        alias_taken_by: hello
            .alias
            .as_deref()
            .and_then(|alias| hub.alias_owner(alias, &instance_id, &slug)),
    };
    let (decide, decision) = oneshot::channel();
    let mut pending = false;
    hub.update_session(claim.id, |s| {
        s.expire_if_due();
        if matches!(s.state, State::Waiting) {
            s.state = State::Pending {
                request: Box::new(request),
                decide: Some(decide),
            };
            pending = true;
        }
    });
    if !pending {
        return Err(HandshakeError::new(
            ErrorCode::PairingUnavailable,
            "pairing session ended",
        ));
    }

    let approved = match wait_for_decision(socket, decision).await {
        Decision::Approved => true,
        Decision::Rejected => false,
        Decision::TimedOut => {
            hub.update_session(claim.id, |s| s.state = State::Expired);
            return Err(HandshakeError::new(
                ErrorCode::Timeout,
                "approval timed out",
            ));
        }
        Decision::Disconnected => {
            hub.update_session(claim.id, |s| s.state = State::Cancelled);
            return Err(HandshakeError::new(
                ErrorCode::PairingUnavailable,
                "extension disconnected",
            ));
        }
        Decision::Unexpected => {
            hub.update_session(claim.id, |s| s.state = State::Cancelled);
            return Err(HandshakeError::new(
                ErrorCode::InvalidMessage,
                "unexpected message while awaiting approval",
            ));
        }
    };
    if !approved {
        hub.update_session(claim.id, |s| s.state = State::Rejected);
        return Err(HandshakeError::new(
            ErrorCode::PairingRejected,
            "pairing rejected at the hub",
        ));
    }

    let extension = PairedExtension {
        instance_id: instance_id.clone(),
        public_key: VerifyingKey::from_bytes(&hello.ext_public_key)
            .expect("validated in parse_hello"),
        machine: hello.machine,
        browser: hello.meta.browser,
        profile: hello.profile,
        display_name: slug.clone(),
        aliases: hello.alias.into_iter().collect(),
    };
    match hub.commit_pairing(claim.id, extension) {
        Ok(true) => {}
        Ok(false) => {
            return Err(HandshakeError::new(
                ErrorCode::PairingRejected,
                "pairing session was replaced",
            ));
        }
        Err(err) => {
            tracing::error!(%err, "could not save paired extension");
            return Err(HandshakeError::new(
                ErrorCode::PairingFailed,
                "hub could not save the pairing",
            ));
        }
    }
    info!(%instance_id, %slug, "extension paired");
    send(socket, &HubMessage::PairComplete { target_key: slug }).await
}

fn parse_hello(message: ExtensionMessage) -> Result<Hello, HandshakeError> {
    let ExtensionMessage::PairHello {
        protocol_version,
        ext_public_key,
        ext_commit,
        machine,
        profile,
        alias,
        meta,
    } = message
    else {
        unreachable!("dispatched on pair_hello");
    };
    if protocol_version != PROTOCOL_VERSION {
        return Err(HandshakeError::new(
            ErrorCode::UnsupportedVersion,
            "unsupported protocol version",
        ));
    }
    let ext_public_key = decode_fixed::<32>(&ext_public_key)
        .filter(|key| VerifyingKey::from_bytes(key).is_ok())
        .ok_or_else(|| {
            HandshakeError::new(
                ErrorCode::InvalidMessage,
                "extPublicKey must be an Ed25519 key",
            )
        })?;
    let ext_commit = decode_fixed::<32>(&ext_commit).ok_or_else(|| {
        HandshakeError::new(ErrorCode::InvalidMessage, "extCommit must be 32 bytes")
    })?;
    let names_valid = [&machine, &profile, &meta.browser]
        .into_iter()
        .chain(alias.as_ref())
        .all(|name| valid_name(name));
    let meta_valid = [&meta.extension_version]
        .into_iter()
        .chain(meta.browser_version.as_ref())
        .chain(meta.os.as_ref())
        .chain(meta.profile_label.as_ref())
        .all(|value| valid_meta(value));
    if !names_valid || !meta_valid {
        return Err(HandshakeError::new(
            ErrorCode::InvalidMessage,
            "names and metadata must be 1-64 characters without control characters ('/' not allowed in names)",
        ));
    }
    Ok(Hello {
        ext_public_key,
        ext_commit,
        machine,
        profile,
        alias,
        meta,
    })
}

/// Slug parts and aliases: non-empty, at most 64 characters, no `/` (the slug
/// separator), no control characters, no surrounding whitespace.
pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && name.trim() == name
        && !name.chars().any(|c| c == '/' || c.is_control())
}

/// Self-reported metadata the operator sees: bounded, no control characters,
/// so it cannot rewrite the approval prompt.
pub(crate) fn valid_meta(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= MAX_NAME_CHARS
        && !value.chars().any(char::is_control)
}

fn claim(hub: &Hub) -> Result<(Claim<'_>, PairingSecret), HandshakeError> {
    let unavailable =
        || HandshakeError::new(ErrorCode::PairingUnavailable, "no pairing session is open");
    let mut pairing = hub.pairing.lock().unwrap();
    let session = pairing.session.as_mut().ok_or_else(unavailable)?;
    session.expire_if_due();
    if !matches!(session.state, State::Waiting) || session.in_flight {
        return Err(unavailable());
    }
    session.in_flight = true;
    Ok((
        Claim {
            hub,
            id: session.id,
        },
        session.secret,
    ))
}

enum Decision {
    Approved,
    Rejected,
    TimedOut,
    Disconnected,
    Unexpected,
}

/// Waits for the operator while watching for the extension giving up (the
/// popup's Cancel closes the socket).
async fn wait_for_decision(socket: &mut WebSocket, decision: oneshot::Receiver<bool>) -> Decision {
    let deadline = tokio::time::sleep(APPROVAL_TIMEOUT);
    tokio::pin!(deadline, decision);
    loop {
        tokio::select! {
            result = &mut decision => {
                // A dropped sender means a newer session replaced this one.
                return if result == Ok(true) { Decision::Approved } else { Decision::Rejected };
            }
            () = &mut deadline => return Decision::TimedOut,
            message = socket.recv() => match message {
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return Decision::Disconnected,
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                // The extension pings to keep its service worker alive while
                // the operator decides.
                Some(Ok(Message::Text(text)))
                    if matches!(serde_json::from_str(&text), Ok(ExtensionMessage::Ping)) =>
                {
                    if send(socket, &HubMessage::Pong).await.is_err() {
                        return Decision::Disconnected;
                    }
                }
                Some(Ok(_)) => return Decision::Unexpected,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{valid_meta, valid_name};

    #[test]
    fn names_are_bounded_and_slug_safe() {
        for good in ["mac-mini", "Main Profile", "é", &"x".repeat(64)] {
            assert!(valid_name(good), "{good:?}");
        }
        for bad in ["", " lead", "trail ", "a/b", "tab\there", &"x".repeat(65)] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        assert!(valid_meta("130.0.6723.91") && valid_meta("linux/x86_64"));
        for bad in ["", "1\n\nApprove", "\u{1b}[2J", &"x".repeat(65)] {
            assert!(!valid_meta(bad), "{bad:?}");
        }
    }
}
