mod common;

use common::{admin_request, spawn_hub};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use surftap::CreatedToken;
use surftap::bridge::Bridge;

use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Notify;

const BIN: &str = env!("CARGO_BIN_EXE_surftap");

/// Fails a step that hangs instead of waiting forever.
async fn within<T>(step: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), step)
        .await
        .expect("timed out")
}

/// A stand-in hub whose answer depends on the method called, for what the
/// real one never does.
async fn fake_hub() -> (String, Arc<Notify>) {
    let (url, release, _) = fake_hub_counting().await;
    (url, release)
}

/// Also counts what reaches a second server, where `redirect` points.
async fn fake_hub_counting() -> (String, Arc<Notify>, Arc<AtomicUsize>) {
    let reached = Arc::new(AtomicUsize::new(0));
    let counter = reached.clone();
    let other = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let elsewhere = format!("http://{}/mcp", other.local_addr().unwrap());
    let counting = Router::new().fallback(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        async { StatusCode::OK }
    });
    tokio::spawn(async move { axum::serve(other, counting).await.unwrap() });
    let release = Arc::new(Notify::new());
    let held = release.clone();
    let app = Router::new().route(
        "/mcp",
        post(move |headers: HeaderMap, Json(message): Json<Value>| {
            let held = held.clone();
            let elsewhere = elsewhere.clone();
            async move {
                let id = message["id"].clone();
                let reply = |result: Value| {
                    Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response()
                };
                match message["method"].as_str().unwrap_or_default() {
                    "slow" => {
                        held.notified().await;
                        reply(json!({"slow": true}))
                    }
                    "release" => {
                        held.notify_one();
                        reply(json!({}))
                    }
                    "initialize" => reply(json!({"protocolVersion": "2025-06-18"})),
                    "ping" => reply(json!({})),
                    "redirect" => (
                        StatusCode::TEMPORARY_REDIRECT,
                        [("location", elsewhere.clone())],
                    )
                        .into_response(),
                    "version" => reply(json!({
                        "header": headers
                            .get("mcp-protocol-version")
                            .and_then(|v| v.to_str().ok())
                    })),
                    "empty" => StatusCode::OK.into_response(),
                    "other" => Json(json!({"status": "ok"})).into_response(),
                    "wrong-id" => {
                        Json(json!({"jsonrpc": "2.0", "id": 999, "result": {}})).into_response()
                    }
                    "echo" => (
                        StatusCode::FORBIDDEN,
                        format!("{:?}", headers.get("authorization")),
                    )
                        .into_response(),
                    "stream" => (
                        [("content-type", "text/event-stream")],
                        format!(
                            "data: {}\n\ndata: {}\n\n",
                            json!({"jsonrpc": "2.0", "method": "notifications/progress"}),
                            json!({"jsonrpc": "2.0", "id": id, "result": {"streamed": true}})
                        ),
                    )
                        .into_response(),
                    _ => Json(json!({"status": "ok"})).into_response(),
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, release, reached)
}

fn call(id: u64, method: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method}).to_string()
}

async fn create_token(hub: &common::TestHub) -> String {
    let response = admin_request(hub, Method::POST, "/tokens/stdio-agent?access=read", &[]).await;
    assert_eq!(response.status(), 201);
    response.json::<CreatedToken>().await.unwrap().token
}

fn initialize(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}
        }
    })
}

/// Runs a bridge over `lines` and returns its replies, ordered by `id`.
async fn relay(hub_url: &str, token: &str, lines: &[String]) -> Vec<Value> {
    let (bridge, _) = Bridge::new(hub_url, token.to_owned()).unwrap();
    let input = std::io::Cursor::new((lines.join("\n") + "\n").into_bytes());
    let (writer, mut reader) = tokio::io::duplex(1 << 16);
    let read = tokio::spawn(async move {
        let mut output = String::new();
        reader.read_to_string(&mut output).await.unwrap();
        output
    });
    within(bridge.run(input, writer)).await.unwrap();
    let output = within(read).await.unwrap();
    let mut replies: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).expect("one JSON message per line"))
        .collect();
    replies.sort_by_key(|reply| reply["id"].as_u64().unwrap_or(0));
    replies
}

#[tokio::test]
async fn relays_requests_and_drops_answers_to_notifications() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub).await;
    let replies = relay(
        &format!("http://{}", hub.addr),
        &token,
        &[
            initialize(1).to_string(),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            String::new(),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}).to_string(),
            "{not json".into(),
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "surftap_list_targets", "arguments": {}}
            })
            .to_string(),
        ],
    )
    .await;
    assert_eq!(replies.len(), 4, "{replies:?}");
    assert_eq!(replies[0]["error"]["code"], -32700);
    assert_eq!(replies[0]["id"], Value::Null);
    assert_eq!(replies[1]["id"], 1);
    assert_eq!(replies[1]["result"]["serverInfo"]["name"], "surftap");
    let tools: Vec<&str> = replies[2]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(tools.contains(&"bookmarks_get_tree"), "{tools:?}");
    assert!(tools.contains(&"surftap_list_targets"), "{tools:?}");
    assert_eq!(replies[3]["result"]["isError"], false, "{:?}", replies[3]);
    let targets = &replies[3]["result"]["structuredContent"]["targets"];
    assert_eq!(
        targets.as_array().map(Vec::len),
        Some(1),
        "{:?}",
        replies[3]
    );
}

#[tokio::test]
async fn answers_with_an_error_when_the_hub_refuses_or_is_gone() {
    let hub = spawn_hub(&[]).await;
    let refused = relay(
        &format!("http://{}", hub.addr),
        "stp_wrong",
        &[initialize(1).to_string()],
    )
    .await;
    assert_eq!(refused[0]["id"], 1);
    assert_eq!(refused[0]["error"]["code"], -32000);
    assert!(
        refused[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("refused the token"),
        "{refused:?}"
    );

    // A port nothing listens on.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = free.local_addr().unwrap();
    drop(free);
    let gone = relay(
        &format!("http://{addr}"),
        "stp_x",
        &[initialize(7).to_string()],
    )
    .await;
    assert_eq!(gone[0]["id"], 7);
    assert!(
        gone[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("cannot reach the SurfTap hub"),
        "{gone:?}"
    );
}

#[tokio::test]
async fn the_cli_bridges_stdio_with_a_token_file() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub).await;
    let dir = tempfile::tempdir().unwrap();
    let token_file = dir.path().join("token");
    std::fs::write(&token_file, format!("{token}\n")).unwrap();
    let hub_url = format!("http://{}", hub.addr);
    let output = tokio::task::spawn_blocking(move || {
        let mut child = Command::new(BIN)
            .args(["mcp", "--hub", &hub_url, "--token-file"])
            .arg(&token_file)
            .env_remove("SURFTAP_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn");
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", initialize(1)).unwrap();
        drop(stdin);
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();
    assert!(output.status.success(), "{output:?}");
    let reply: Value = serde_json::from_slice(&output.stdout).expect("one JSON reply");
    assert_eq!(reply["result"]["serverInfo"]["name"], "surftap");
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn the_cli_needs_a_token() {
    let output = std::process::Command::new(BIN)
        .arg("mcp")
        .env_remove("SURFTAP_TOKEN")
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "mcp wrote to stdout");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("set SURFTAP_TOKEN or pass --token-file"),
        "{stderr}"
    );
}

#[tokio::test]
async fn answers_later_requests_while_one_waits() {
    let (url, _) = fake_hub().await;
    let (bridge, _) = Bridge::new(&url, "stp_test".into()).unwrap();
    let (mut to_bridge, input) = tokio::io::duplex(1 << 16);
    let (output, from_bridge) = tokio::io::duplex(1 << 16);
    let running = tokio::spawn(bridge.run(BufReader::new(input), output));
    let mut replies = BufReader::new(from_bridge).lines();
    let mut next = async || -> Value {
        serde_json::from_str(&within(replies.next_line()).await.unwrap().unwrap()).unwrap()
    };

    to_bridge
        .write_all(format!("{}\n{}\n", call(1, "slow"), call(2, "ping")).as_bytes())
        .await
        .unwrap();
    let ping = next().await;
    assert_eq!(ping["id"], 2, "the ping waits for nothing");
    assert_eq!(ping["result"], json!({}), "{ping}");
    to_bridge
        .write_all(format!("{}\n", call(3, "release")).as_bytes())
        .await
        .unwrap();
    let mut ids = [next().await["id"].as_u64(), next().await["id"].as_u64()];
    ids.sort();
    assert_eq!(ids, [Some(1), Some(3)]);
    drop(to_bridge);
    within(running).await.unwrap().unwrap();
}

#[tokio::test]
async fn stops_once_replies_cannot_be_written() {
    let (url, _) = fake_hub().await;
    let (bridge, _) = Bridge::new(&url, "stp_test".into()).unwrap();
    let (mut to_bridge, input) = tokio::io::duplex(1 << 16);
    let (output, from_bridge) = tokio::io::duplex(64);
    drop(from_bridge);
    let running = tokio::spawn(bridge.run(BufReader::new(input), output));
    to_bridge
        .write_all(format!("{}\n", call(1, "ping")).as_bytes())
        .await
        .unwrap();
    // The input stays open; the bridge still stops.
    let err = within(running).await.unwrap().unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe, "{err}");
}

#[tokio::test]
async fn checks_what_the_hub_sends_back() {
    let (url, _) = fake_hub().await;
    let too_long = "x".repeat((16 << 20) + 1);
    let replies = relay(
        &url,
        "stp_secret",
        &[
            call(1, "empty"),
            call(2, "other"),
            call(3, "wrong-id"),
            call(4, "echo"),
            json!({"jsonrpc": "2.0", "method": "notifications/anything"}).to_string(),
            call(5, "stream"),
            too_long,
            call(6, "initialize"),
        ],
    )
    .await;
    let message = |reply: &Value| {
        reply["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    // The oversized line, unanswerable by ID, sorts first.
    assert_eq!(replies[0]["id"], Value::Null);
    assert_eq!(replies[0]["error"]["code"], -32600);
    for reply in &replies[1..4] {
        assert_eq!(
            message(reply),
            "the SurfTap hub did not answer this request",
            "{reply}"
        );
    }
    assert_eq!(
        message(&replies[4]),
        "the SurfTap hub answered 403 Forbidden"
    );
    assert!(!replies.iter().any(|r| r.to_string().contains("stp_secret")));
    assert_eq!(replies[5]["result"]["streamed"], true);
    assert_eq!(replies[6]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(
        replies.len(),
        7,
        "nothing for the notification: {replies:?}"
    );
}

#[tokio::test]
async fn sends_the_protocol_version_once_settled() {
    let (url, _) = fake_hub().await;
    let (bridge, _) = Bridge::new(&url, "stp_test".into()).unwrap();
    let (mut to_bridge, input) = tokio::io::duplex(1 << 16);
    let (output, from_bridge) = tokio::io::duplex(1 << 16);
    let running = tokio::spawn(bridge.run(BufReader::new(input), output));
    let mut replies = BufReader::new(from_bridge).lines();
    let mut ask = async |line: String| -> Value {
        to_bridge
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        serde_json::from_str(&within(replies.next_line()).await.unwrap().unwrap()).unwrap()
    };
    assert_eq!(
        ask(call(1, "version")).await["result"]["header"],
        Value::Null
    );
    ask(call(2, "initialize")).await;
    assert_eq!(
        ask(call(3, "version")).await["result"]["header"],
        "2025-06-18"
    );
    drop(ask);
    drop(to_bridge);
    within(running).await.unwrap().unwrap();
}

#[tokio::test]
async fn does_not_follow_redirects() {
    let (url, _, reached) = fake_hub_counting().await;
    let replies = relay(&url, "stp_test", &[call(1, "redirect")]).await;
    assert_eq!(
        replies[0]["error"]["message"],
        "the SurfTap hub answered 307 Temporary Redirect"
    );
    assert_eq!(reached.load(Ordering::SeqCst), 0);
}
