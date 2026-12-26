mod common;

use common::{
    admin_client, admin_request, extension_instance_id, extension_key, handshake_as, recv, send,
    spawn_hub,
};
use reqwest::Method;
use serde_json::{Value, json};
use surftap::{CreatedToken, Hub, HubConfig, TokenSummary};

async fn create_token(hub: &common::TestHub, name: &str) -> String {
    let response = admin_request(hub, Method::POST, &format!("/tokens/{name}"), &[]).await;
    assert_eq!(response.status(), 201);
    response.json::<CreatedToken>().await.unwrap().token
}

/// One JSON-RPC request to `/mcp`, returning the HTTP response.
async fn mcp(
    hub: &common::TestHub,
    token: Option<&str>,
    headers: &[(&str, &str)],
    body: Value,
) -> reqwest::Response {
    let mut request = reqwest::Client::new()
        .post(format!("http://{}/mcp", hub.addr))
        .header("accept", "application/json, text/event-stream")
        .json(&body);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.send().await.unwrap()
}

fn initialize() -> Value {
    json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}
        }
    })
}

#[tokio::test]
async fn tokens_are_created_listed_and_revoked() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "claude-code").await;
    assert!(token.starts_with("stp_"));
    assert_eq!(token.len(), 4 + 43, "256 bits in base64url");

    let duplicate = admin_request(&hub, Method::POST, "/tokens/claude-code", &[]).await;
    assert_eq!(duplicate.status(), 409);
    let invalid = admin_request(&hub, Method::POST, "/tokens/-bad", &[]).await;
    assert_eq!(invalid.status(), 400);

    let listed: Vec<TokenSummary> = admin_request(&hub, Method::GET, "/tokens", &[])
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "claude-code");
    assert_eq!(listed[0].last_used_at, None);

    // Only the hash is stored, in a file only the owner can read.
    let path = hub.data_dir.path().join("tokens.json");
    let stored = std::fs::read_to_string(&path).unwrap();
    assert!(stored.contains("claude-code"));
    assert!(!stored.contains(&token["stp_".len()..]));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // Tokens survive a restart.
    let reloaded = Hub::load(HubConfig {
        data_dir: hub.data_dir.path().to_owned(),
        allowed_hosts: vec![],
        public_url: "ws://127.0.0.1:47831/ws".to_owned(),
    })
    .unwrap();
    assert_eq!(reloaded.tokens(), listed);

    let revoked = admin_request(&hub, Method::DELETE, "/tokens/claude-code", &[]).await;
    assert_eq!(revoked.status(), 204);
    let again = admin_request(&hub, Method::DELETE, "/tokens/claude-code", &[]).await;
    assert_eq!(again.status(), 404);
    assert_eq!(
        mcp(&hub, Some(&token), &[], initialize()).await.status(),
        401
    );
}

#[tokio::test]
async fn mcp_requires_a_token_and_refuses_browsers() {
    let hub = spawn_hub(&["hub.example"]).await;
    let token = create_token(&hub, "agent").await;

    let missing = mcp(&hub, None, &[], initialize()).await;
    assert_eq!(missing.status(), 401);
    assert_eq!(missing.headers()["www-authenticate"], "Bearer");
    for bad in ["stp_AAAA", "not-a-token", &token[..token.len() - 1]] {
        assert_eq!(
            mcp(&hub, Some(bad), &[], initialize()).await.status(),
            401,
            "{bad}"
        );
    }
    let browser = mcp(
        &hub,
        Some(&token),
        &[("origin", "http://localhost:3000")],
        initialize(),
    )
    .await;
    assert_eq!(browser.status(), 403);
    let rebinding = mcp(
        &hub,
        Some(&token),
        &[("host", "evil.example")],
        initialize(),
    )
    .await;
    assert_eq!(rebinding.status(), 403);

    // Configured hostnames pass the hub's Host check and rmcp's.
    let configured = mcp(&hub, Some(&token), &[("host", "hub.example")], initialize()).await;
    assert_eq!(configured.status(), 200);
    let ok = mcp(&hub, Some(&token), &[], initialize()).await;
    assert_eq!(ok.status(), 200);
    let body: Value = ok.json().await.unwrap();
    assert!(
        body["result"]["capabilities"]["tools"].is_object(),
        "{body}"
    );
}

#[tokio::test]
async fn list_targets_ranks_matches_and_records_token_use() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let call = |arguments: Value| {
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "surftap_list_targets", "arguments": arguments}
        })
    };

    let tools: Value = mcp(
        &hub,
        Some(&token),
        &[],
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    )
    .await
    .json()
    .await
    .unwrap();
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "bookmarks_get",
            "bookmarks_get_children",
            "bookmarks_get_tree",
            "bookmarks_search",
            "surftap_get_capabilities",
            "surftap_list_targets"
        ],
        "{tools}"
    );
    let get_tree = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "bookmarks_get_tree")
        .unwrap();
    let schema = &get_tree["inputSchema"];
    assert_eq!(schema["required"], json!(["target"]), "{schema}");
    for field in ["target", "folderId", "path", "maxDepth", "includeBookmarks"] {
        assert!(
            schema["properties"].get(field).is_some(),
            "{field}: {schema}"
        );
    }
    assert_ne!(schema["additionalProperties"], json!(false), "{schema}");

    let all: Value = mcp(&hub, Some(&token), &[], call(json!({})))
        .await
        .json()
        .await
        .unwrap();
    let targets = &all["result"]["structuredContent"]["targets"];
    assert_eq!(targets.as_array().unwrap().len(), 1, "{all}");
    let target = &targets[0];
    assert_eq!(target["instanceId"], extension_instance_id());
    assert_eq!(target["slug"], "mac-mini/brave/main");
    assert_eq!(target["displayName"], "Mac Mini");
    assert_eq!(target["online"], false);
    assert!(target["matchReason"].is_null());

    let matched: Value = mcp(&hub, Some(&token), &[], call(json!({"query": "MINI"})))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        matched["result"]["structuredContent"]["targets"][0]["matchReason"], "alias",
        "{matched}"
    );
    let none: Value = mcp(&hub, Some(&token), &[], call(json!({"query": "firefox"})))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        none["result"]["structuredContent"]["targets"],
        json!([]),
        "{none}"
    );

    let used = hub.hub.tokens();
    assert!(used[0].last_used_at.is_some());
}

#[tokio::test]
async fn cli_manages_tokens() {
    let hub = spawn_hub(&[]).await;
    let client = admin_client(&hub);
    let mut out = Vec::new();
    surftap::client::create_token(&client, "codex", &mut out)
        .await
        .unwrap();
    let printed = String::from_utf8(std::mem::take(&mut out)).unwrap();
    assert!(printed.contains("Created MCP token codex"), "{printed}");
    assert!(printed.contains("stp_"), "{printed}");

    let duplicate = surftap::client::create_token(&client, "codex", &mut out).await;
    assert!(
        duplicate
            .unwrap_err()
            .to_string()
            .contains("already exists")
    );
    assert!(
        surftap::client::create_token(&client, "bad name", &mut out)
            .await
            .is_err()
    );

    surftap::client::list_tokens(&client, &mut out)
        .await
        .unwrap();
    let listed = String::from_utf8(std::mem::take(&mut out)).unwrap();
    assert!(listed.starts_with("codex  created "), "{listed}");
    assert!(listed.contains("never used"), "{listed}");

    surftap::client::revoke_token(&client, "codex", &mut out)
        .await
        .unwrap();
    let missing = surftap::client::revoke_token(&client, "codex", &mut out).await;
    assert!(
        missing
            .unwrap_err()
            .to_string()
            .contains("no MCP token named codex")
    );
    surftap::client::list_tokens(&client, &mut out)
        .await
        .unwrap();
    assert!(
        String::from_utf8(out)
            .unwrap()
            .ends_with("No MCP tokens. Run `surftap tokens create <name>` to add one.\n")
    );
}

#[tokio::test]
async fn lowercase_bearer_and_separator_only_queries() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let response = reqwest::Client::new()
        .post(format!("http://{}/mcp", hub.addr))
        .header("accept", "application/json, text/event-stream")
        .header("authorization", format!("bearer  {token}"))
        .json(&json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "surftap_list_targets", "arguments": {"query": " -_- "}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    let targets = &body["result"]["structuredContent"]["targets"];
    assert_eq!(targets.as_array().unwrap().len(), 1, "{body}");
    assert!(targets[0]["matchReason"].is_null(), "{body}");
}

#[tokio::test]
async fn a_failed_last_use_save_is_not_retried_on_every_call() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    // A non-empty directory where the temp file goes makes every save fail.
    let blocker = hub.data_dir.path().join("tokens.json.tmp");
    std::fs::create_dir(&blocker).unwrap();
    std::fs::write(blocker.join("keep"), b"").unwrap();

    assert_eq!(
        mcp(&hub, Some(&token), &[], initialize()).await.status(),
        200
    );
    assert!(hub.hub.tokens()[0].last_used_at.is_some());

    // With the disk working again, a call inside the same minute does not
    // write, so the failed save is not retried on every request.
    std::fs::remove_dir_all(&blocker).unwrap();
    assert_eq!(
        mcp(&hub, Some(&token), &[], initialize()).await.status(),
        200
    );
    let stored = std::fs::read_to_string(hub.data_dir.path().join("tokens.json")).unwrap();
    assert!(!stored.contains("lastUsedAt"), "{stored}");
}

#[tokio::test]
async fn a_token_revoked_before_the_body_arrives_cannot_call_tools() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let body = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "surftap_list_targets", "arguments": {}}
    })
    .to_string();
    let mut stream = tokio::net::TcpStream::connect(hub.addr).await.unwrap();
    let head = format!(
        "POST /mcp HTTP/1.1\r\nhost: 127.0.0.1\r\nauthorization: Bearer {token}\r\n\
         content-type: application/json\r\naccept: application/json, text/event-stream\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    assert!(hub.hub.revoke_token("agent").unwrap());
    stream.write_all(body.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.contains("MCP token revoked"), "{response}");
    assert!(!response.contains("structuredContent"), "{response}");
}

fn capabilities_call(target: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "surftap_get_capabilities", "arguments": {"target": target}}
    })
}

/// Starts a `surftap_get_capabilities` request as `token`, plays the
/// extension's side of the call with `answer`, and returns the MCP response.
async fn capabilities_with(answer: impl FnOnce(Value) -> Option<Value>) -> Value {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, ready) = handshake_as(&hub, &extension_key()).await;
    assert_eq!(ready["type"], "ready");
    let request = mcp(
        &hub,
        Some(&token),
        &[],
        capabilities_call(&extension_instance_id()),
    );
    let extension = async move {
        let call = recv(&mut socket).await;
        assert_eq!(call["type"], "call", "{call}");
        assert_eq!(call["tool"], "surftap_get_capabilities");
        assert_eq!(call["caller"], "agent");
        assert_eq!(call["args"], json!({}));
        match answer(call) {
            Some(reply) => send(&mut socket, reply).await,
            None => drop(socket),
        }
    };
    let (response, ()) = tokio::join!(request, extension);
    response.json().await.unwrap()
}

#[tokio::test]
async fn get_capabilities_forwards_to_the_extension() {
    let body = capabilities_with(|call| {
        Some(json!({
            "type": "call_result",
            "callId": call["callId"],
            "result": {
                "modules": ["bookmarks"],
                "roots": [{"id": "1", "title": "Bar", "path": "/bar", "role": "bar", "readOnly": false}],
                "warnings": [],
                "access": {"settings": {"read": "prompt", "write": "prompt", "delete": "prompt"}},
                "futureField": true
            }
        }))
    })
    .await;
    let result = &body["result"]["structuredContent"];
    assert_eq!(result["instanceId"], extension_instance_id(), "{body}");
    assert_eq!(result["slug"], "mac-mini/brave/main");
    assert_eq!(result["displayName"], "Mac Mini");
    assert_eq!(result["modules"], json!(["bookmarks"]));
    assert_eq!(result["roots"][0]["path"], "/bar");
    assert!(result.get("futureField").is_none(), "{body}");
}

#[tokio::test]
async fn get_capabilities_reports_extension_failures() {
    let failed = capabilities_with(|call| {
        Some(json!({
            "type": "call_error", "callId": call["callId"],
            "code": "unknown_tool", "message": "update the extension"
        }))
    })
    .await;
    assert_eq!(failed["error"]["data"]["code"], "unknown_tool", "{failed}");
    assert!(
        failed["error"]["message"]
            .as_str()
            .unwrap()
            .contains("update the extension")
    );

    let malformed = capabilities_with(|call| {
        Some(json!({"type": "call_result", "callId": call["callId"], "result": {"roots": 3}}))
    })
    .await;
    assert_eq!(
        malformed["error"]["data"]["code"], "invalid_result",
        "{malformed}"
    );

    let dropped = capabilities_with(|_| None).await;
    assert_eq!(
        dropped["error"]["data"]["code"], "target_disconnected",
        "{dropped}"
    );
}

#[tokio::test]
async fn get_capabilities_needs_a_known_online_target() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let unknown: Value = mcp(
        &hub,
        Some(&token),
        &[],
        capabilities_call("mac-mini/brave/main"),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        unknown["error"]["data"]["code"], "unknown_target",
        "{unknown}"
    );
    let offline: Value = mcp(
        &hub,
        Some(&token),
        &[],
        capabilities_call(&extension_instance_id()),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        offline["error"]["data"]["code"], "target_offline",
        "{offline}"
    );
}

#[tokio::test]
async fn overlapping_calls_get_their_own_answers() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let target = extension_instance_id();
    let result = |call: &Value, title: &str| {
        json!({
            "type": "call_result", "callId": call["callId"],
            "result": {
                "modules": [],
                "roots": [{"id": "1", "title": title, "path": "/bar", "readOnly": false}],
                "access": {"settings": {"read": "prompt", "write": "prompt", "delete": "prompt"}}
            }
        })
    };

    let first = mcp(&hub, Some(&token), &[], capabilities_call(&target));
    let rest = async {
        let call1 = recv(&mut socket).await;
        let second = mcp(&hub, Some(&token), &[], capabilities_call(&target));
        let extension = async {
            let call2 = recv(&mut socket).await;
            assert_ne!(call1["callId"], call2["callId"]);
            // Unknown IDs are ignored; answers arrive in reverse order.
            send(
                &mut socket,
                json!({"type": "call_result", "callId": 999_999, "result": {}}),
            )
            .await;
            send(&mut socket, result(&call2, "second")).await;
            send(&mut socket, result(&call1, "first")).await;
        };
        tokio::join!(second, extension).0
    };
    let (first, second) = tokio::join!(first, rest);
    for (response, title) in [(first, "first"), (second, "second")] {
        let body: Value = response.json().await.unwrap();
        assert_eq!(
            body["result"]["structuredContent"]["roots"][0]["title"], title,
            "{body}"
        );
    }
}

/// Calls `tool` with `arguments` on the test extension, which checks what
/// arrives and answers with `answer`.
async fn browser_tool(tool: &str, arguments: Value, forwarded: Value, answer: Value) -> Value {
    browser_tool_replies(tool, arguments, forwarded, vec![answer]).await
}

/// Like `browser_tool`, answering with several messages in order.
async fn browser_tool_replies(
    tool: &str,
    arguments: Value,
    forwarded: Value,
    answers: Vec<Value>,
) -> Value {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let mut arguments = arguments;
    arguments["target"] = json!(extension_instance_id());
    let request = mcp(
        &hub,
        Some(&token),
        &[],
        json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments}
        }),
    );
    let extension = async move {
        let call = recv(&mut socket).await;
        assert_eq!(call["tool"], tool);
        assert_eq!(call["args"], forwarded, "{call}");
        for mut reply in answers {
            reply["callId"] = call["callId"].clone();
            send(&mut socket, reply).await;
        }
    };
    let (response, ()) = tokio::join!(request, extension);
    response.json().await.unwrap()
}

fn node(id: &str, path: &str) -> Value {
    json!({"id": id, "parentId": "1", "index": 0, "kind": "bookmark", "title": "T", "url": "https://example.com/", "path": path})
}

#[tokio::test]
async fn read_tools_forward_arguments_without_the_target() {
    let nodes = json!({"type": "call_result", "result": {"nodes": [node("5", "/bar/T")]}});
    let tree = browser_tool(
        "bookmarks_get_tree",
        json!({"path": "/bar", "maxDepth": 1, "includeBookmarks": false, "ignored": 1}),
        json!({"path": "/bar", "maxDepth": 1, "includeBookmarks": false}),
        nodes.clone(),
    )
    .await;
    let result = &tree["result"]["structuredContent"];
    assert_eq!(result["slug"], "mac-mini/brave/main", "{tree}");
    assert_eq!(result["nodes"][0]["path"], "/bar/T");

    let children = browser_tool(
        "bookmarks_get_children",
        json!({"folderId": "1"}),
        json!({"folderId": "1"}),
        nodes.clone(),
    )
    .await;
    assert_eq!(
        children["result"]["structuredContent"]["nodes"][0]["id"],
        "5"
    );

    let get = browser_tool(
        "bookmarks_get",
        json!({"ids": ["5"]}),
        json!({"ids": ["5"]}),
        nodes,
    )
    .await;
    assert_eq!(get["result"]["structuredContent"]["nodes"][0]["id"], "5");

    let search = browser_tool(
        "bookmarks_search",
        json!({"query": "rust", "findDuplicates": true, "limit": 5}),
        json!({"query": "rust", "findDuplicates": true, "limit": 5}),
        json!({"type": "call_result", "result": {
            "duplicates": [{"url": "https://example.com/", "nodes": [node("5", "/bar/T"), node("6", "/bar/T")]}],
            "truncated": false
        }}),
    )
    .await;
    let result = &search["result"]["structuredContent"];
    assert_eq!(result["duplicates"][0]["nodes"][1]["id"], "6", "{search}");
    assert_eq!(result["nodes"], json!([]));
}

#[tokio::test]
async fn read_tools_report_the_browser_gate() {
    let denied = browser_tool(
        "bookmarks_search",
        json!({}),
        json!({}),
        json!({"type": "call_error", "code": "approval_required", "message": "read needs approval"}),
    )
    .await;
    assert_eq!(
        denied["error"]["data"]["code"], "approval_required",
        "{denied}"
    );

    let malformed = browser_tool(
        "bookmarks_get",
        json!({"ids": ["5"]}),
        json!({"ids": ["5"]}),
        json!({"type": "call_result", "result": {"nodes": [{"id": "5"}]}}),
    )
    .await;
    assert_eq!(
        malformed["error"]["data"]["code"], "invalid_result",
        "{malformed}"
    );
}

fn part(data: &str, last: bool) -> Value {
    json!({"type": "call_result_part", "data": data, "last": last})
}

#[tokio::test]
async fn large_results_arrive_in_parts() {
    let text = json!({"nodes": [node("5", "/bar/T")]}).to_string();
    let (a, rest) = text.split_at(10);
    let (b, c) = rest.split_at(10);
    let joined = browser_tool_replies(
        "bookmarks_get",
        json!({"ids": ["5"]}),
        json!({"ids": ["5"]}),
        vec![part(a, false), part(b, false), part(c, true)],
    )
    .await;
    assert_eq!(
        joined["result"]["structuredContent"]["nodes"][0]["path"], "/bar/T",
        "{joined}"
    );

    let malformed = browser_tool_replies(
        "bookmarks_get",
        json!({"ids": ["5"]}),
        json!({"ids": ["5"]}),
        vec![part("{\"nodes\": [", true)],
    )
    .await;
    assert_eq!(
        malformed["error"]["data"]["code"], "invalid_result",
        "{malformed}"
    );

    // 300 pieces of 56 KiB pass the 16 MiB limit; the hub answers at once
    // and ignores the pieces that follow.
    let piece = "x".repeat(56 << 10);
    let too_large = browser_tool_replies(
        "bookmarks_get",
        json!({"ids": ["5"]}),
        json!({"ids": ["5"]}),
        (0..300).map(|_| part(&piece, false)).collect(),
    )
    .await;
    assert_eq!(
        too_large["error"]["data"]["code"], "result_too_large",
        "{too_large}"
    );
}
