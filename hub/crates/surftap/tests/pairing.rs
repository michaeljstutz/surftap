mod common;

use std::io::{self, Cursor, Write};
use std::time::Duration;

use common::{
    TestExtension, TestHub, admin_client, admin_request, assert_closed, connect, expect_error,
    extension_instance_id, extension_key, handshake_as, pairing_secret, recv, send, spawn_hub,
};
use reqwest::Method;
use serde_json::{Value, json};
use surftap::{Hub, HubConfig, MAX_PAIRING_FAILURES, PairingStatus, StartedPairing};
use tokio::sync::mpsc;

async fn start(hub: &TestHub) -> StartedPairing {
    admin_request(hub, Method::POST, "/pairing", &[])
        .await
        .json()
        .await
        .unwrap()
}

async fn status(hub: &TestHub, session: u64) -> PairingStatus {
    admin_request(hub, Method::GET, &format!("/pairing/{session}"), &[])
        .await
        .json()
        .await
        .unwrap()
}

async fn decide(hub: &TestHub, session: u64, decision: &str) -> reqwest::StatusCode {
    admin_request(
        hub,
        Method::POST,
        &format!("/pairing/{session}/{decision}"),
        &[],
    )
    .await
    .status()
}

async fn wait_for_status(
    hub: &TestHub,
    session: u64,
    done: impl Fn(&PairingStatus) -> bool,
) -> PairingStatus {
    for _ in 0..200 {
        let current = status(hub, session).await;
        if done(&current) {
            return current;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!(
        "pairing status never matched; last {:?}",
        status(hub, session).await
    );
}

async fn wait_for_pending(hub: &TestHub, started: &StartedPairing) {
    wait_for_status(hub, started.session, |s| {
        matches!(s, PairingStatus::Pending { .. })
    })
    .await;
}

/// Connects, sends `pair_hello`, and returns the socket with the hub's reply.
async fn hello(hub: &TestHub, ext: &TestExtension) -> (common::Socket, Value) {
    let mut socket = connect(hub).await;
    send(&mut socket, ext.pair_hello()).await;
    let reply = recv(&mut socket).await;
    (socket, reply)
}

/// Runs the extension side up to the operator decision; returns the socket
/// and the code the popup would show.
async fn verified(
    hub: &TestHub,
    ext: &TestExtension,
    started: &StartedPairing,
) -> (common::Socket, String) {
    let (mut socket, ack) = hello(hub, ext).await;
    let (confirm, code) = ext.confirm(&ack, &pairing_secret(&started.pairing_string));
    send(&mut socket, confirm).await;
    (socket, code)
}

fn reload(hub: &TestHub) -> Hub {
    Hub::load(HubConfig {
        data_dir: hub.data_dir.path().to_owned(),
        allowed_hosts: vec![],
        public_url: "ws://127.0.0.1:1/ws".to_owned(),
    })
    .unwrap()
}

/// Forwards CLI output so the test can read the pairing string as it prints.
struct Lines(mpsc::UnboundedSender<String>);

impl Write for Lines {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = self.0.send(String::from_utf8_lossy(buf).into_owned());
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Runs `surftap pair` in-process with `answer` on stdin while `ext` pairs.
async fn cli_pair(
    hub: &TestHub,
    ext: &TestExtension,
    answer: &'static str,
) -> (Result<String, String>, String, common::Socket, String) {
    let client = admin_client(hub);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let cli = tokio::spawn(async move {
        let mut out = Lines(tx);
        surftap::client::pair(&client, &mut Cursor::new(answer), &mut out)
            .await
            .map_err(|err| err.to_string())
    });
    let mut output = String::new();
    while !output.contains("ws://") || !output.contains("Waiting") {
        output.push_str(&rx.recv().await.unwrap());
    }
    let pairing_string = output
        .split_whitespace()
        .find(|word| word.starts_with("ws://"))
        .unwrap()
        .to_owned();
    let (socket, code) = verified(
        hub,
        ext,
        &StartedPairing {
            session: 0,
            pairing_string,
            expires_in_secs: 0,
        },
    )
    .await;
    let result = cli.await.unwrap();
    while let Ok(chunk) = rx.try_recv() {
        output.push_str(&chunk);
    }
    (result, output, socket, code)
}

#[tokio::test]
async fn operator_approval_pairs_and_persists_the_extension() {
    let hub = spawn_hub(&[]).await;
    let ext = TestExtension::new(40);
    let (result, output, mut socket, code) = cli_pair(&hub, &ext, "y\n").await;

    assert_eq!(result, Ok(ext.slug()));
    assert!(output.contains("ws://127.0.0.1:47831/ws#"), "{output}");
    assert!(
        output.contains(&format!("Confirmation code: {code}")),
        "{output}"
    );
    assert!(output.contains("alias:    lappy"), "{output}");
    assert_eq!(
        recv(&mut socket).await,
        json!({ "type": "pair_complete", "targetKey": "laptop/chrome/work" })
    );
    assert_closed(&mut socket).await;

    let (_ready_socket, ready) = handshake_as(&hub, &ext.key).await;
    assert_eq!(
        ready,
        json!({ "type": "ready", "targetKey": "laptop/chrome/work" })
    );
    let stored = reload(&hub)
        .extension(&ext.instance_id())
        .expect("persisted");
    assert_eq!(stored.slug(), "laptop/chrome/work");
    assert_eq!(stored.aliases, ["lappy"]);
}

#[tokio::test]
async fn operator_rejection_stores_nothing() {
    let hub = spawn_hub(&[]).await;
    let ext = TestExtension::new(41);
    let (result, _, mut socket, _) = cli_pair(&hub, &ext, "n\n").await;

    assert_eq!(result, Err("pairing rejected".to_owned()));
    expect_error(&mut socket, "pairing_rejected").await;
    assert!(hub.hub.extension(&ext.instance_id()).is_none());
    let (_s, reply) = handshake_as(&hub, &ext.key).await;
    assert_eq!(reply["code"], "repair_needed");
}

#[tokio::test]
async fn pairing_requires_an_open_session() {
    let hub = spawn_hub(&[]).await;
    let (mut socket, reply) = hello(&hub, &TestExtension::new(42)).await;
    assert_eq!(reply["code"], "pairing_unavailable", "{reply}");
    assert_closed(&mut socket).await;
    assert_eq!(status(&hub, 1).await, PairingStatus::Superseded);
}

#[tokio::test(start_paused = true)]
async fn pairing_strings_expire() {
    let hub = spawn_hub(&[]).await;
    let started = start(&hub).await;
    tokio::time::sleep(surftap::PAIRING_TTL + Duration::from_secs(1)).await;
    assert_eq!(status(&hub, started.session).await, PairingStatus::Expired);
    let (_socket, reply) = hello(&hub, &TestExtension::new(43)).await;
    assert_eq!(reply["code"], "pairing_unavailable", "{reply}");
}

#[tokio::test]
async fn bad_macs_burn_the_session() {
    let hub = spawn_hub(&[]).await;
    let started = start(&hub).await;
    let mut wrong = pairing_secret(&started.pairing_string);
    wrong[0] ^= 1;
    let ext = TestExtension::new(44);

    for attempt in 1..=MAX_PAIRING_FAILURES {
        let (mut socket, ack) = hello(&hub, &ext).await;
        assert_eq!(ack["type"], "pair_hello_ack", "attempt {attempt}: {ack}");
        // The extension would stop on the bad hubMac; build its MAC anyway.
        let confirm = if attempt == 1 {
            // The right secret, but a nonce other than the committed one.
            ext.confirm_revealing(&ack, &pairing_secret(&started.pairing_string), &[0; 32])
        } else {
            ext.confirm_unchecked(&ack, &wrong)
        };
        send(&mut socket, confirm).await;
        expect_error(&mut socket, "pairing_failed").await;
    }
    assert_eq!(status(&hub, started.session).await, PairingStatus::Burned);

    let (_socket, reply) = hello(&hub, &ext).await;
    assert_eq!(reply["code"], "pairing_unavailable", "{reply}");
}

#[tokio::test]
async fn one_connection_at_a_time_per_session() {
    let hub = spawn_hub(&[]).await;
    start(&hub).await;
    let (_first, ack) = hello(&hub, &TestExtension::new(45)).await;
    assert_eq!(ack["type"], "pair_hello_ack");
    let (_second, reply) = hello(&hub, &TestExtension::new(46)).await;
    assert_eq!(reply["code"], "pairing_unavailable", "{reply}");
}

#[tokio::test]
async fn approving_a_repair_replaces_the_old_instance() {
    let hub = spawn_hub(&[]).await;
    let (mut old_socket, ready) = handshake_as(&hub, &extension_key()).await;
    assert_eq!(ready["type"], "ready");

    let mut ext = TestExtension::new(47);
    (ext.machine, ext.browser, ext.profile, ext.alias) = ("mac-mini", "brave", "main", None);
    let started = start(&hub).await;
    let (mut socket, code) = verified(&hub, &ext, &started).await;

    let PairingStatus::Pending { request } = wait_for_status(&hub, started.session, |s| {
        matches!(s, PairingStatus::Pending { .. })
    })
    .await
    else {
        unreachable!()
    };
    assert_eq!(request.code, code);
    let replaced = request.replaces.expect("names the replaced instance");
    assert_eq!(replaced.instance_id, extension_instance_id());
    assert_eq!(replaced.slug, "mac-mini/brave/main");

    assert_eq!(decide(&hub, started.session, "approve").await, 204);
    assert_eq!(recv(&mut socket).await["type"], "pair_complete");
    assert_closed(&mut old_socket).await;

    let (_s, reply) = handshake_as(&hub, &extension_key()).await;
    assert_eq!(reply["code"], "repair_needed");
    assert!(reload(&hub).extension(&extension_instance_id()).is_none());
    assert_eq!(
        status(&hub, started.session).await,
        PairingStatus::Approved {
            target_key: "mac-mini/brave/main".to_owned()
        }
    );
}

#[tokio::test(start_paused = true)]
async fn unanswered_requests_time_out() {
    let hub = spawn_hub(&[]).await;
    let started = start(&hub).await;
    let (mut socket, _) = verified(&hub, &TestExtension::new(48), &started).await;
    wait_for_pending(&hub, &started).await;
    // Past the approval window, which is longer than the tests' read deadline.
    tokio::time::sleep(surftap::APPROVAL_TIMEOUT + Duration::from_secs(1)).await;
    expect_error(&mut socket, "timeout").await;
    assert_eq!(status(&hub, started.session).await, PairingStatus::Expired);
}

#[tokio::test]
async fn extension_cancel_ends_the_request() {
    let hub = spawn_hub(&[]).await;
    let started = start(&hub).await;
    let (mut socket, _) = verified(&hub, &TestExtension::new(49), &started).await;
    wait_for_pending(&hub, &started).await;
    socket.close(None).await.unwrap();
    wait_for_status(&hub, started.session, |s| *s == PairingStatus::Cancelled).await;
    assert_eq!(decide(&hub, started.session, "approve").await, 409);
}

#[tokio::test]
async fn rejects_malformed_pairing_requests() {
    let hub = spawn_hub(&[]).await;
    let ext = TestExtension::new(50);
    let cases = [
        ("machine", json!("a/b")),
        ("profile", json!("")),
        ("alias", json!(" padded")),
        ("extPublicKey", json!("AAAA")),
        ("extCommit", json!("AAAA")),
        (
            "meta",
            json!({ "extensionVersion": "0.0.0", "browser": "chrome", "os": "a\nb" }),
        ),
        (
            "meta",
            json!({ "extensionVersion": "x".repeat(65), "browser": "chrome" }),
        ),
    ];
    for (field, value) in cases {
        start(&hub).await;
        let mut message = ext.pair_hello();
        message[field] = value;
        let mut socket = connect(&hub).await;
        send(&mut socket, message).await;
        expect_error(&mut socket, "invalid_message").await;
    }

    let mut message = ext.pair_hello();
    message["protocolVersion"] = json!(1);
    let mut socket = connect(&hub).await;
    send(&mut socket, message).await;
    expect_error(&mut socket, "unsupported_version").await;
}

#[tokio::test]
async fn a_new_session_ends_the_pending_one() {
    let hub = spawn_hub(&[]).await;
    let started = start(&hub).await;
    let (mut socket, _) = verified(&hub, &TestExtension::new(51), &started).await;
    wait_for_pending(&hub, &started).await;
    let next = start(&hub).await;
    expect_error(&mut socket, "pairing_rejected").await;
    assert_eq!(
        status(&hub, started.session).await,
        PairingStatus::Superseded
    );
    assert!(matches!(
        status(&hub, next.session).await,
        PairingStatus::Waiting { .. }
    ));
    // A decision aimed at the old session cannot touch the new one.
    assert_eq!(decide(&hub, started.session, "approve").await, 409);
    assert!(matches!(
        status(&hub, next.session).await,
        PairingStatus::Waiting { .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn confirmations_after_expiry_are_refused() {
    let hub = spawn_hub(&[]).await;
    let started = start(&hub).await;
    tokio::time::sleep(surftap::PAIRING_TTL - Duration::from_secs(1)).await;
    let ext = TestExtension::new(52);
    let (mut socket, ack) = hello(&hub, &ext).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (confirm, _) = ext.confirm(&ack, &pairing_secret(&started.pairing_string));
    send(&mut socket, confirm).await;
    expect_error(&mut socket, "pairing_unavailable").await;
    assert_eq!(status(&hub, started.session).await, PairingStatus::Expired);
}

#[tokio::test]
async fn messages_while_pending_cancel_the_request() {
    let hub = spawn_hub(&[]).await;
    let started = start(&hub).await;
    let (mut socket, _) = verified(&hub, &TestExtension::new(53), &started).await;
    wait_for_pending(&hub, &started).await;
    // Keepalives are the exception.
    send(&mut socket, json!({ "type": "ping" })).await;
    assert_eq!(recv(&mut socket).await, json!({ "type": "pong" }));
    assert!(matches!(
        status(&hub, started.session).await,
        PairingStatus::Pending { .. }
    ));
    send(&mut socket, json!({ "type": "pair_confirm" })).await;
    expect_error(&mut socket, "invalid_message").await;
    assert_eq!(
        status(&hub, started.session).await,
        PairingStatus::Cancelled
    );
    assert_eq!(decide(&hub, started.session, "approve").await, 409);
}

#[tokio::test]
async fn the_cli_stops_when_its_session_is_replaced() {
    let hub = spawn_hub(&[]).await;
    let client = admin_client(&hub);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let cli = tokio::spawn(async move {
        surftap::client::pair(&client, &mut Cursor::new(""), &mut Lines(tx))
            .await
            .map_err(|err| err.to_string())
    });
    let mut output = String::new();
    while !output.contains("Waiting") {
        output.push_str(&rx.recv().await.unwrap());
    }
    start(&hub).await;
    assert_eq!(
        cli.await.unwrap(),
        Err("pairing session was replaced by a newer one".to_owned())
    );
}

#[tokio::test]
async fn session_ids_do_not_repeat_across_hub_restarts() {
    // Session IDs do not depend on the data dir, so two hubs stand in for a
    // restart: a decision for the first hub's session misses the second's.
    let before = spawn_hub(&[]).await;
    let old = start(&before).await;
    let after = spawn_hub(&[]).await;
    let started = start(&after).await;
    assert_ne!(old.session, started.session);
    let (_socket, _) = verified(&after, &TestExtension::new(54), &started).await;
    wait_for_pending(&after, &started).await;
    assert_eq!(decide(&after, old.session, "approve").await, 409);
    wait_for_pending(&after, &started).await;
}
