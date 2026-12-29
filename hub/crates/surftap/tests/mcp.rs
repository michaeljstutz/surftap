mod common;

use common::{
    TestExtension, admin_client, admin_request, bookmark, extension_instance_id, extension_key,
    folder, handshake_as, pair_via_api, recv, send, send_backup, spawn_hub,
};
use reqwest::Method;
use serde_json::{Value, json};
use surftap::{
    ActivityEntry, CreatedToken, Hub, HubConfig, TokenAccess, TokenSummary, TokenTargets,
};

async fn create_token(hub: &common::TestHub, name: &str) -> String {
    let response = admin_request(
        hub,
        Method::POST,
        &format!("/tokens/{name}?access=write,delete"),
        &[],
    )
    .await;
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

    let duplicate = admin_request(&hub, Method::POST, "/tokens/claude-code?access=read", &[]).await;
    assert_eq!(duplicate.status(), 409);
    let invalid = admin_request(&hub, Method::POST, "/tokens/-bad?access=read", &[]).await;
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
        public_url: "ws://127.0.0.1:8277/ws".to_owned(),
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
            "bookmarks_backup",
            "bookmarks_batch",
            "bookmarks_create",
            "bookmarks_delete",
            "bookmarks_get",
            "bookmarks_get_children",
            "bookmarks_get_tree",
            "bookmarks_move",
            "bookmarks_search",
            "bookmarks_update",
            "surftap_await_approval",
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
    let access: TokenAccess = "read".parse().unwrap();
    let every = TokenTargets::all();
    surftap::client::create_token(&client, "codex", &access, &every, &mut out)
        .await
        .unwrap();
    let printed = String::from_utf8(std::mem::take(&mut out)).unwrap();
    assert!(
        printed.contains("Created MCP token codex with access read to every browser."),
        "{printed}"
    );
    assert!(printed.contains("stp_"), "{printed}");

    let duplicate =
        surftap::client::create_token(&client, "codex", &access, &every, &mut out).await;
    assert!(
        duplicate
            .unwrap_err()
            .to_string()
            .contains("already exists")
    );
    assert!(
        surftap::client::create_token(&client, "bad name", &access, &every, &mut out)
            .await
            .is_err()
    );

    surftap::client::list_tokens(&client, &mut out)
        .await
        .unwrap();
    let listed = String::from_utf8(std::mem::take(&mut out)).unwrap();
    assert!(listed.starts_with("codex  read  created "), "{listed}");
    assert!(listed.contains("never used"), "{listed}");

    let wider: TokenAccess = "write".parse().unwrap();
    surftap::client::set_token_access(&client, "codex", &wider, &mut out)
        .await
        .unwrap();
    surftap::client::list_tokens(&client, &mut out)
        .await
        .unwrap();
    let changed = String::from_utf8(std::mem::take(&mut out)).unwrap();
    assert!(
        changed
            .starts_with("MCP token codex now has access read,write.\ncodex  read,write  created "),
        "{changed}"
    );
    for missing in ["other", "bad name"] {
        let result = surftap::client::set_token_access(&client, missing, &wider, &mut out).await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("no MCP token named"),
            "{missing}"
        );
    }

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

/// The error code of `tool` called as `token` on the paired browser, which
/// is offline: `target_offline` once the token's access allows the call.
async fn code_offline(hub: &common::TestHub, token: &str, tool: &str, arguments: &Value) -> String {
    let mut arguments = arguments.clone();
    arguments["target"] = json!(extension_instance_id());
    let body = tool_call(hub, token, tool, arguments).await;
    body["error"]["data"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("{body}"))
        .to_owned()
}

/// Every browser tool with valid arguments, and the access it needs.
fn browser_calls() -> Vec<(&'static str, Value, &'static str)> {
    let create = json!({"op": "create", "parentId": "1", "title": "x"});
    let delete = json!({"op": "delete", "id": "5"});
    vec![
        ("surftap_get_capabilities", json!({}), ""),
        ("bookmarks_get_tree", json!({}), "read"),
        ("bookmarks_get_children", json!({"folderId": "1"}), "read"),
        ("bookmarks_get", json!({"ids": ["1"]}), "read"),
        ("bookmarks_search", json!({"query": "x"}), "read"),
        ("bookmarks_backup", json!({}), "read"),
        (
            "bookmarks_create",
            json!({"parentId": "1", "title": "x"}),
            "write",
        ),
        (
            "bookmarks_update",
            json!({"id": "5", "title": "x"}),
            "write",
        ),
        (
            "bookmarks_move",
            json!({"id": "5", "parentId": "1"}),
            "write",
        ),
        ("bookmarks_delete", json!({"id": "5"}), "delete"),
        ("bookmarks_batch", json!({"operations": [create]}), "write"),
        ("bookmarks_batch", json!({"operations": [delete]}), "delete"),
        (
            "bookmarks_batch",
            json!({"operations": [create, delete]}),
            "write,delete",
        ),
        (
            "bookmarks_batch",
            json!({"operations": [create, delete], "dryRun": true}),
            "read",
        ),
    ]
}

#[tokio::test]
async fn tokens_can_only_call_tools_their_access_allows() {
    let hub = spawn_hub(&[]).await;
    let calls = browser_calls();
    for granted in ["read", "read,write", "read,delete", "read,write,delete"] {
        let name = granted.replace(',', "-");
        let created = admin_request(
            &hub,
            Method::POST,
            &format!("/tokens/{name}?access={granted}"),
            &[],
        )
        .await;
        let token = created.json::<CreatedToken>().await.unwrap().token;
        for (tool, arguments, needs) in &calls {
            let allowed = needs
                .split(',')
                .all(|need| need.is_empty() || granted.split(',').any(|g| g == need));
            let expected = if allowed {
                "target_offline"
            } else {
                "token_access"
            };
            assert_eq!(
                code_offline(&hub, &token, tool, arguments).await,
                expected,
                "{tool} {arguments} with {granted}"
            );
        }
        let listed = tool_call(&hub, &token, "surftap_list_targets", json!({})).await;
        assert_eq!(
            listed["result"]["structuredContent"]["tokenAccess"],
            json!(granted.split(',').collect::<Vec<_>>()),
            "{listed}"
        );
    }
}

#[tokio::test]
async fn token_access_changes_apply_to_the_next_call_and_survive_a_restart() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let delete = json!({"id": "5"});
    assert_eq!(
        code_offline(&hub, &token, "bookmarks_delete", &delete).await,
        "target_offline"
    );

    let changed = admin_request(&hub, Method::PUT, "/tokens/agent?access=write", &[]).await;
    assert_eq!(changed.status(), 204);
    assert_eq!(
        code_offline(&hub, &token, "bookmarks_delete", &delete).await,
        "token_access"
    );
    let reloaded = Hub::load(HubConfig {
        data_dir: hub.data_dir.path().to_owned(),
        allowed_hosts: vec![],
        public_url: "ws://127.0.0.1:8277/ws".to_owned(),
    })
    .unwrap();
    assert_eq!(reloaded.tokens()[0].access.to_string(), "read,write");

    for (method, path, status) in [
        (Method::PUT, "/tokens/other?access=read", 404),
        (Method::PUT, "/tokens/agent?access=admin", 400),
        (Method::POST, "/tokens/new?access=admin", 400),
        (Method::POST, "/tokens/new", 400),
    ] {
        let response = admin_request(&hub, method, path, &[]).await;
        assert_eq!(response.status(), status, "{path}");
    }
}

async fn limited_token(hub: &common::TestHub, name: &str, targets: &str) -> String {
    let path = format!("/tokens/{name}?access=write,delete&targets={targets}");
    let created = admin_request(hub, Method::POST, &path, &[]).await;
    assert_eq!(created.status(), 201);
    created.json::<CreatedToken>().await.unwrap().token
}

async fn code_at(hub: &common::TestHub, token: &str, target: &str) -> String {
    let arguments = json!({"target": target, "ids": ["1"]});
    let body = tool_call(hub, token, "bookmarks_get", arguments).await;
    body["error"]["data"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("{body}"))
        .to_owned()
}

/// The `instanceId`s `surftap_list_targets` shows, and `targetsLimited`.
async fn listed_targets(hub: &common::TestHub, token: &str, args: Value) -> (Vec<String>, bool) {
    let body = tool_call(hub, token, "surftap_list_targets", args).await;
    let result = &body["result"]["structuredContent"];
    let ids = result["targets"].as_array().unwrap().iter();
    (
        ids.map(|t| t["instanceId"].as_str().unwrap().to_owned())
            .collect(),
        result["targetsLimited"].as_bool().unwrap(),
    )
}

#[tokio::test]
async fn limited_tokens_reach_and_see_only_their_browsers() {
    let hub = spawn_hub(&[]).await;
    let mini = extension_instance_id();
    let laptop = TestExtension::new(62);
    pair_via_api(&hub, &laptop, async || {}).await;
    let every = create_token(&hub, "every").await;
    let on_mini = limited_token(&hub, "mini", &mini).await;
    let on_laptop = limited_token(&hub, "laptop", &laptop.instance_id()).await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;

    for (tool, arguments, _) in browser_calls() {
        assert_eq!(
            code_offline(&hub, &on_laptop, tool, &arguments).await,
            "token_target",
            "{tool}"
        );
        let mut arguments = arguments.clone();
        arguments["target"] = json!(laptop.instance_id());
        let allowed = tool_call(&hub, &on_laptop, tool, arguments).await;
        assert_eq!(
            allowed["error"]["data"]["code"], "target_offline",
            "{tool} {allowed}"
        );
    }
    // The refusal does not tell whether a browser is paired.
    assert_eq!(
        code_at(&hub, &on_laptop, "tgt_aaaaaaaaaaaaaaaa").await,
        "token_target"
    );

    // The first call the online browser sees is the allowed one.
    let request = tool_call(
        &hub,
        &on_mini,
        "bookmarks_get",
        json!({"target": mini, "ids": ["5"]}),
    );
    let extension = async {
        let call = recv(&mut socket).await;
        assert_eq!(call["caller"], "mini", "{call}");
        let mut reply = nodes_result();
        reply["callId"] = call["callId"].clone();
        send(&mut socket, reply).await;
    };
    let (answer, ()) = tokio::join!(request, extension);
    assert_eq!(answer["result"]["structuredContent"]["instanceId"], mini);

    assert_eq!(
        listed_targets(&hub, &on_mini, json!({})).await,
        (vec![mini.clone()], true)
    );
    for query in ["laptop", "lappy", &laptop.instance_id()] {
        assert_eq!(
            listed_targets(&hub, &on_mini, json!({"query": query})).await,
            (vec![], true),
            "{query}"
        );
    }
    let (all, limited) = listed_targets(&hub, &every, json!({})).await;
    assert_eq!((all.len(), limited), (2, false));
}

#[tokio::test]
async fn token_browser_changes_apply_to_the_next_call_and_survive_a_restart() {
    let hub = spawn_hub(&[]).await;
    let mini = extension_instance_id();
    let laptop = TestExtension::new(62);
    pair_via_api(&hub, &laptop, async || {}).await;
    let laptop = laptop.instance_id();
    let token = create_token(&hub, "agent").await;
    assert_eq!(code_at(&hub, &token, &mini).await, "target_offline");

    let limit = format!("/tokens/agent?targets={laptop}");
    let changed = admin_request(&hub, Method::PUT, &limit, &[]).await;
    assert_eq!(changed.status(), 204);
    assert_eq!(code_at(&hub, &token, &mini).await, "token_target");
    assert_eq!(code_at(&hub, &token, &laptop).await, "target_offline");
    assert_eq!(hub.hub.tokens()[0].access.to_string(), "read,write,delete");

    let narrowed = admin_request(&hub, Method::PUT, "/tokens/agent?access=read", &[]).await;
    assert_eq!(narrowed.status(), 204);
    let reloaded = Hub::load(HubConfig {
        data_dir: hub.data_dir.path().to_owned(),
        allowed_hosts: vec![],
        public_url: "ws://127.0.0.1:8277/ws".to_owned(),
    })
    .unwrap();
    assert_eq!(reloaded.tokens()[0].targets.to_string(), laptop);
    assert_eq!(reloaded.tokens()[0].access.to_string(), "read");

    for (method, path, status) in [
        (Method::PUT, "/tokens/other?targets=all", 404),
        (Method::PUT, "/tokens/agent", 400),
        (Method::PUT, "/tokens/agent?targets=", 400),
        (
            Method::PUT,
            "/tokens/agent?targets=mac-mini/brave/main",
            400,
        ),
        (Method::PUT, "/tokens/agent?target=all", 400),
        (
            Method::POST,
            "/tokens/new?access=read&targets=tgt_nope",
            400,
        ),
        (Method::POST, "/tokens/new?access=read&target=tgt_nope", 400),
    ] {
        let response = admin_request(&hub, method, path, &[]).await;
        assert_eq!(response.status(), status, "{path}");
    }
    assert_eq!(hub.hub.tokens().len(), 1);
    assert_eq!(hub.hub.tokens()[0].targets.to_string(), laptop);
}

#[tokio::test]
async fn revoking_a_listed_browser_never_widens_a_token() {
    let hub = spawn_hub(&[]).await;
    let mini = extension_instance_id();
    let laptop = TestExtension::new(62);
    pair_via_api(&hub, &laptop, async || {}).await;
    let token = limited_token(&hub, "agent", &laptop.instance_id()).await;

    assert!(hub.hub.revoke(&laptop.instance_id()).unwrap());
    assert_eq!(
        listed_targets(&hub, &token, json!({})).await,
        (vec![], true)
    );
    assert_eq!(code_at(&hub, &token, &mini).await, "token_target");
    assert_eq!(
        code_at(&hub, &token, &laptop.instance_id()).await,
        "unknown_target"
    );
    let reloaded = Hub::load(HubConfig {
        data_dir: hub.data_dir.path().to_owned(),
        allowed_hosts: vec![],
        public_url: "ws://127.0.0.1:8277/ws".to_owned(),
    })
    .unwrap();
    assert_eq!(
        reloaded.tokens()[0].targets.to_string(),
        laptop.instance_id()
    );

    // The same browser under a new key is a new identity.
    let renewed = TestExtension::new(63);
    assert_eq!(renewed.slug(), laptop.slug());
    pair_via_api(&hub, &renewed, async || {}).await;
    assert_eq!(
        code_at(&hub, &token, &renewed.instance_id()).await,
        "token_target"
    );

    // Pairing the old key again replaces it and gives back only that browser.
    pair_via_api(&hub, &laptop, async || {}).await;
    assert_eq!(
        listed_targets(&hub, &token, json!({})).await,
        (vec![laptop.instance_id()], true)
    );
    assert_eq!(code_at(&hub, &token, &mini).await, "token_target");
}

#[tokio::test]
async fn a_result_from_a_browser_no_longer_allowed_cannot_be_collected() {
    let hub = spawn_hub(&[]).await;
    hub.hub
        .set_approval_hold(std::time::Duration::from_millis(300));
    let laptop = TestExtension::new(62);
    pair_via_api(&hub, &laptop, async || {}).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let mut call = Value::Null;
    let pending = approval_flow(&hub, &token, &mut socket, |c| {
        call = c;
        None
    })
    .await;
    let id = pending["error"]["data"]["requestId"].clone();
    let mut reply = nodes_result();
    reply["callId"] = call["callId"].clone();
    send(&mut socket, reply).await;

    let only = TokenTargets::only([laptop.instance_id()]);
    hub.hub.update_token("agent", None, Some(only)).unwrap();
    let collect = || {
        tool_call(
            &hub,
            &token,
            "surftap_await_approval",
            json!({"requestId": id}),
        )
    };
    let refused = collect().await;
    assert_eq!(
        refused["error"]["data"]["code"], "token_target",
        "{refused}"
    );

    let every = TokenTargets::all();
    hub.hub.update_token("agent", None, Some(every)).unwrap();
    let collected = collect().await;
    assert_eq!(
        collected["result"]["structuredContent"]["tool"], "bookmarks_get",
        "{collected}"
    );
}

#[tokio::test]
async fn the_cli_revokes_a_token_an_older_hub_did_not_limit() {
    let dir = common::private_tempdir();
    common::write_private(&dir.path().join("admin.key"), &[1u8; 32]);
    let path = dir.path().join(surftap::ADMIN_SOCKET_FILE);
    let socket = tokio::net::UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    // Like a hub from before browser limits, it ignores `targets`.
    let revoked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = revoked.clone();
    let token = axum::routing::post(|| async {
        let body = json!({"name": "agent", "access": ["read"], "token": "stp_secret"});
        (axum::http::StatusCode::CREATED, axum::Json(body))
    })
    .delete(move || async move {
        seen.store(true, std::sync::atomic::Ordering::Relaxed);
        axum::http::StatusCode::NO_CONTENT
    });
    let old_hub = axum::Router::new().route("/admin/api/tokens/{name}", token);
    tokio::spawn(axum::serve(socket, old_hub).into_future());

    let client = surftap::client::AdminClient::from_data_dir(dir.path()).unwrap();
    let access: TokenAccess = "read".parse().unwrap();
    let mut out = Vec::new();
    let only = TokenTargets::only([extension_instance_id()]);
    let refused = surftap::client::create_token(&client, "agent", &access, &only, &mut out).await;
    assert!(refused.unwrap_err().to_string().contains("restart the hub"));
    assert!(out.is_empty());
    assert!(revoked.load(std::sync::atomic::Ordering::Relaxed));

    let every = TokenTargets::all();
    surftap::client::create_token(&client, "agent", &access, &every, &mut out)
        .await
        .unwrap();
    assert!(String::from_utf8(out).unwrap().contains("stp_secret"));
}

#[tokio::test]
async fn cli_limits_tokens_to_browsers() {
    let hub = spawn_hub(&[]).await;
    let client = admin_client(&hub);
    let mini = extension_instance_id();
    let access: TokenAccess = "read".parse().unwrap();
    let only = TokenTargets::only([mini.clone()]);
    let mut out = Vec::new();
    surftap::client::create_token(&client, "codex", &access, &only, &mut out)
        .await
        .unwrap();
    surftap::client::list_tokens(&client, &mut out)
        .await
        .unwrap();
    let printed = String::from_utf8(std::mem::take(&mut out)).unwrap();
    assert!(
        printed.contains(&format!("with access read to only {mini}.")),
        "{printed}"
    );
    assert!(
        printed.ends_with(&format!("\n  only {mini}  mac-mini/brave/main\n")),
        "{printed}"
    );

    assert!(hub.hub.revoke(&mini).unwrap());
    surftap::client::list_tokens(&client, &mut out)
        .await
        .unwrap();
    let every = TokenTargets::all();
    surftap::client::set_token_targets(&client, "codex", &every, &mut out)
        .await
        .unwrap();
    let printed = String::from_utf8(std::mem::take(&mut out)).unwrap();
    assert!(
        printed.ends_with(&format!(
            "\n  only {mini}  no longer paired\nMCP token codex can now use every browser.\n"
        )),
        "{printed}"
    );

    for (name, targets, reason) in [
        ("codex", &only, "no paired browser has instanceId"),
        ("other", &every, "no MCP token named"),
        ("bad name", &every, "no MCP token named"),
    ] {
        let result = surftap::client::set_token_targets(&client, name, targets, &mut out).await;
        let err = result.unwrap_err().to_string();
        assert!(err.contains(reason), "{name}: {err}");
    }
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
                "access": {
                    "settings": {"read": "prompt", "write": "prompt", "delete": "prompt"},
                    "folderLimits": {"write": ["12"]}
                },
                "futureField": true
            }
        }))
    })
    .await;
    let result = &body["result"]["structuredContent"];
    assert_eq!(result["instanceId"], extension_instance_id(), "{body}");
    assert_eq!(result["slug"], "mac-mini/brave/main");
    assert_eq!(result["displayName"], "Mac Mini");
    assert_eq!(result["access"]["folderLimits"], json!({"write": ["12"]}));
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

#[tokio::test]
async fn a_browser_with_too_many_calls_in_flight_refuses_more() {
    const MAX_IN_FLIGHT: usize = 64;
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let target = extension_instance_id();

    // Identical calls each hold a place, as repeated approval requests do.
    let held: Vec<_> = (0..MAX_IN_FLIGHT)
        .map(|_| mcp(&hub, Some(&token), &[], capabilities_call(&target)))
        .collect();
    let held = futures_util::future::join_all(held);
    let rest = async {
        let mut calls = Vec::new();
        for _ in 0..MAX_IN_FLIGHT {
            calls.push(recv(&mut socket).await);
        }
        let busy: Value = mcp(&hub, Some(&token), &[], capabilities_call(&target))
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(busy["error"]["data"]["code"], "target_busy", "{busy}");
        for call in &calls {
            send(
                &mut socket,
                json!({"type": "call_error", "callId": call["callId"], "code": "internal", "message": "done"}),
            )
            .await;
        }
    };
    let (held, ()) = tokio::join!(held, rest);
    for response in held {
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"]["data"]["code"], "internal", "{body}");
    }

    // Finished calls free their places.
    let again = mcp(&hub, Some(&token), &[], capabilities_call(&target));
    let extension = async {
        let call = recv(&mut socket).await;
        send(
            &mut socket,
            json!({"type": "call_error", "callId": call["callId"], "code": "internal", "message": "done"}),
        )
        .await;
    };
    let (again, ()) = tokio::join!(again, extension);
    let body: Value = again.json().await.unwrap();
    assert_eq!(body["error"]["data"]["code"], "internal", "{body}");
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

async fn tool_call(hub: &common::TestHub, token: &str, tool: &str, arguments: Value) -> Value {
    mcp(
        hub,
        Some(token),
        &[],
        json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments}
        }),
    )
    .await
    .json()
    .await
    .unwrap()
}

/// Starts `bookmarks_get` and plays an extension that asks the user, then
/// lets `answer` finish the call. Returns the MCP response.
async fn approval_flow(
    hub: &common::TestHub,
    token: &str,
    socket: &mut common::Socket,
    answer: impl FnOnce(Value) -> Option<Value>,
) -> Value {
    let request = tool_call(
        hub,
        token,
        "bookmarks_get",
        json!({"target": extension_instance_id(), "ids": ["5"]}),
    );
    let extension = async {
        let call = recv(socket).await;
        let id = call["callId"].clone();
        send(
            socket,
            json!({"type": "call_pending", "callId": id, "requestId": "r1", "expiresAt": "2026-12-26T12:10:00.000Z"}),
        )
        .await;
        if let Some(mut reply) = answer(call) {
            reply["callId"] = id;
            send(socket, reply).await;
        }
    };
    tokio::join!(request, extension).0
}

fn nodes_result() -> Value {
    json!({"type": "call_result", "result": {"nodes": [node("5", "/bar/T")]}})
}

#[tokio::test]
async fn approved_calls_return_normally_within_the_hold() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let body = approval_flow(&hub, &token, &mut socket, |_| Some(nodes_result())).await;
    assert_eq!(
        body["result"]["structuredContent"]["nodes"][0]["id"], "5",
        "{body}"
    );

    let denied = approval_flow(&hub, &token, &mut socket, |_| {
        Some(json!({"type": "call_error", "code": "denied", "message": "the user denied this request"}))
    })
    .await;
    assert_eq!(denied["error"]["data"]["code"], "denied", "{denied}");
}

#[tokio::test]
async fn pending_approvals_are_picked_up_by_their_token() {
    let hub = spawn_hub(&[]).await;
    hub.hub
        .set_approval_hold(std::time::Duration::from_millis(300));
    let token = create_token(&hub, "agent").await;
    let other = create_token(&hub, "other").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let mut call = Value::Null;
    let pending = approval_flow(&hub, &token, &mut socket, |c| {
        call = c;
        None
    })
    .await;
    let error = &pending["error"];
    assert_eq!(error["data"]["code"], "approval_pending", "{pending}");
    assert_eq!(error["data"]["expiresAt"], "2026-12-26T12:10:00.000Z");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("surftap_await_approval")
    );
    let id = error["data"]["requestId"].as_str().unwrap().to_owned();
    assert!(id.starts_with("apr_"), "{id}");

    let stranger = tool_call(
        &hub,
        &other,
        "surftap_await_approval",
        json!({"requestId": id}),
    )
    .await;
    assert_eq!(
        stranger["error"]["data"]["code"], "unknown_request",
        "{stranger}"
    );
    let still = tool_call(
        &hub,
        &token,
        "surftap_await_approval",
        json!({"requestId": id}),
    )
    .await;
    assert_eq!(
        still["error"]["data"]["code"], "approval_pending",
        "{still}"
    );

    let mut reply = nodes_result();
    reply["callId"] = call["callId"].clone();
    send(&mut socket, reply).await;
    let picked = tool_call(
        &hub,
        &token,
        "surftap_await_approval",
        json!({"requestId": id}),
    )
    .await;
    let result = &picked["result"]["structuredContent"];
    assert_eq!(result["tool"], "bookmarks_get", "{picked}");
    assert_eq!(result["slug"], "mac-mini/brave/main");
    assert_eq!(result["result"]["nodes"][0]["id"], "5");

    let unknown = tool_call(
        &hub,
        &token,
        "surftap_await_approval",
        json!({"requestId": "apr_nope"}),
    )
    .await;
    assert_eq!(
        unknown["error"]["data"]["code"], "unknown_request",
        "{unknown}"
    );
}

#[tokio::test]
async fn a_new_token_with_a_reused_name_cannot_pick_up_approvals() {
    let hub = spawn_hub(&[]).await;
    hub.hub
        .set_approval_hold(std::time::Duration::from_millis(300));
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let mut call = Value::Null;
    let pending = approval_flow(&hub, &token, &mut socket, |c| {
        call = c;
        None
    })
    .await;
    let id = pending["error"]["data"]["requestId"].clone();
    let caller_id = call["callerId"].as_str().unwrap().to_owned();
    assert!(caller_id.starts_with("tok_"), "{call}");
    assert_eq!(call["caller"], "agent");

    assert!(hub.hub.revoke_token("agent").unwrap());
    let reused = create_token(&hub, "agent").await;
    let mut reply = nodes_result();
    reply["callId"] = call["callId"].clone();
    send(&mut socket, reply).await;
    let picked = tool_call(
        &hub,
        &reused,
        "surftap_await_approval",
        json!({"requestId": id}),
    )
    .await;
    assert_eq!(
        picked["error"]["data"]["code"], "unknown_request",
        "{picked}"
    );

    // The new token's calls carry a different caller ID.
    let request = tool_call(
        &hub,
        &reused,
        "bookmarks_get",
        json!({"target": extension_instance_id(), "ids": ["5"]}),
    );
    let extension = async {
        let call = recv(&mut socket).await;
        assert_eq!(call["caller"], "agent");
        assert_ne!(call["callerId"], caller_id.as_str());
        let mut reply = nodes_result();
        reply["callId"] = call["callId"].clone();
        send(&mut socket, reply).await;
    };
    tokio::join!(request, extension);
}

#[tokio::test]
async fn awaited_results_are_checked_like_direct_ones() {
    let hub = spawn_hub(&[]).await;
    hub.hub
        .set_approval_hold(std::time::Duration::from_millis(300));
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let mut call = Value::Null;
    let pending = approval_flow(&hub, &token, &mut socket, |c| {
        call = c;
        None
    })
    .await;
    let id = pending["error"]["data"]["requestId"].clone();
    send(
        &mut socket,
        json!({"type": "call_result", "callId": call["callId"], "result": {"nodes": "not a list"}}),
    )
    .await;
    let picked = tool_call(
        &hub,
        &token,
        "surftap_await_approval",
        json!({"requestId": id}),
    )
    .await;
    assert_eq!(
        picked["error"]["data"]["code"], "invalid_result",
        "{picked}"
    );
}

#[tokio::test]
async fn a_closed_connection_ends_pending_approvals() {
    let hub = spawn_hub(&[]).await;
    hub.hub
        .set_approval_hold(std::time::Duration::from_millis(300));
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let pending = approval_flow(&hub, &token, &mut socket, |_| None).await;
    let id = pending["error"]["data"]["requestId"]
        .as_str()
        .unwrap()
        .to_owned();
    drop(socket);
    let ended = tool_call(
        &hub,
        &token,
        "surftap_await_approval",
        json!({"requestId": id}),
    )
    .await;
    assert_eq!(
        ended["error"]["data"]["code"], "target_disconnected",
        "{ended}"
    );
}

async fn activity(hub: &common::TestHub) -> Vec<ActivityEntry> {
    admin_request(hub, Method::GET, "/activity?limit=10", &[])
        .await
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn activity_records_calls_and_their_approvals() {
    let hub = spawn_hub(&[]).await;
    hub.hub
        .set_approval_hold(std::time::Duration::from_millis(300));
    let token = create_token(&hub, "agent").await;
    assert!(activity(&hub).await.is_empty());
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;

    let mut call = Value::Null;
    approval_flow(&hub, &token, &mut socket, |c| {
        call = c;
        None
    })
    .await;
    let waiting = activity(&hub).await;
    assert_eq!(waiting.len(), 1);
    let entry = &waiting[0];
    assert_eq!(
        (
            entry.caller.as_str(),
            entry.target.as_str(),
            entry.tool.as_str(),
            entry.outcome.as_str()
        ),
        ("agent", "mac-mini/brave/main", "bookmarks_get", "waiting")
    );
    assert_eq!(entry.instance_id, extension_instance_id());
    assert!(entry.request_id.is_some() && entry.finished_at.is_none());

    let mut reply = nodes_result();
    reply["callId"] = call["callId"].clone();
    send(&mut socket, reply).await;
    let mut finished = Vec::new();
    for _ in 0..100 {
        finished = activity(&hub).await;
        if finished[0].outcome != "waiting" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(finished[0].outcome, "done");
    assert!(finished[0].finished_at >= Some(finished[0].at));

    approval_flow(&hub, &token, &mut socket, |_| {
        Some(json!({"type": "call_error", "code": "denied", "message": "no"}))
    })
    .await;
    drop(socket);
    let mut offline = Value::Null;
    for _ in 0..100 {
        offline = tool_call(
            &hub,
            &token,
            "bookmarks_get",
            json!({"target": extension_instance_id(), "ids": ["5"]}),
        )
        .await;
        if offline["error"]["data"]["code"] == "target_offline" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        offline["error"]["data"]["code"], "target_offline",
        "{offline}"
    );
    let outcomes: Vec<String> = activity(&hub)
        .await
        .into_iter()
        .map(|e| e.outcome)
        .collect();
    assert_eq!(outcomes.first().map(String::as_str), Some("offline"));
    assert!(
        outcomes.ends_with(&["denied".to_owned(), "done".to_owned()]),
        "{outcomes:?}"
    );

    let mut out = Vec::new();
    surftap::client::list_activity(&admin_client(&hub), 10, &mut out)
        .await
        .unwrap();
    let listing = String::from_utf8(out).unwrap();
    assert!(
        listing.contains("  offline     agent  mac-mini/brave/main  bookmarks_get"),
        "{listing}"
    );
    assert!(listing.contains("  denied      agent  "), "{listing}");
    assert_eq!(listing.lines().count(), outcomes.len());

    let reloaded = Hub::load(HubConfig {
        data_dir: hub.data_dir.path().to_owned(),
        allowed_hosts: vec![],
        public_url: "ws://127.0.0.1:1/ws".to_owned(),
    })
    .unwrap();
    assert_eq!(reloaded.activity(10), activity(&hub).await);
}

#[tokio::test]
async fn list_targets_shows_the_reported_status() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    send(
        &mut socket,
        json!({"type": "status", "pendingApprovals": 2, "access": {
            "settings": {"read": "prompt", "write": "prompt", "delete": "not_offered"},
            "folderLimits": {"write": ["12"], "delete": [], "later": ["1"]},
            "pause": {}
        }}),
    )
    .await;
    for _ in 0..100 {
        let body = tool_call(&hub, &token, "surftap_list_targets", json!({})).await;
        let target = &body["result"]["structuredContent"]["targets"][0];
        if !target["access"].is_null() {
            assert_eq!(target["pendingApprovals"], 2, "{body}");
            assert_eq!(target["access"]["settings"]["delete"], "not_offered");
            assert_eq!(target["access"]["pause"], json!({}));
            assert_eq!(
                target["access"]["folderLimits"],
                json!({"write": ["12"], "delete": []})
            );
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("status never arrived");
}

#[tokio::test]
async fn export_backup_saves_what_the_browser_sends() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let request = tool_call(
        &hub,
        &token,
        "bookmarks_backup",
        json!({"target": extension_instance_id(), "note": "before cleanup"}),
    );
    let extension = async {
        let call = recv(&mut socket).await;
        assert_eq!(call["args"], json!({"note": "before cleanup"}));
        let id = call["callId"].clone();
        let data = json!({"note": "before cleanup", "nodes": [
            {"id": "1", "parentId": "0", "index": 0, "kind": "folder", "title": "Bar", "path": "/bar", "childCount": 1},
            node("5", "/bar/T"),
        ]})
        .to_string();
        let (first, rest) = data.split_at(10);
        for (piece, last) in [(first, false), (rest, true)] {
            send(
                &mut socket,
                json!({"type": "backup_part", "callId": id, "data": piece, "last": last}),
            )
            .await;
        }
        let saved = recv(&mut socket).await;
        assert_eq!(saved["type"], "backup_saved", "{saved}");
        assert_eq!(saved["callId"], id);
        send(
            &mut socket,
            json!({"type": "call_result", "callId": id, "result": saved["backup"]}),
        )
        .await;
        saved["backup"]["backupId"].as_str().unwrap().to_owned()
    };
    let (body, backup_id) = tokio::join!(request, extension);
    let result = &body["result"]["structuredContent"];
    assert_eq!(result["backupId"], backup_id.as_str(), "{body}");
    assert_eq!(result["folderCount"], 1);
    assert_eq!(result["bookmarkCount"], 1);

    let client = admin_client(&hub);
    let mut out = Vec::new();
    surftap::client::list_backups(&client, Some(&extension_instance_id()), &mut out)
        .await
        .unwrap();
    let listed = String::from_utf8(std::mem::take(&mut out)).unwrap();
    assert!(listed.starts_with(&backup_id), "{listed}");
    assert!(
        listed.contains("bookmarks_backup  1 folders, 1 bookmarks  \"before cleanup\""),
        "{listed}"
    );
    surftap::client::list_backups(&client, Some("tgt_other"), &mut out)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(std::mem::take(&mut out)).unwrap(),
        "No backups.\n"
    );

    surftap::client::show_backup(&client, &backup_id, &mut out)
        .await
        .unwrap();
    let shown: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(shown["instanceId"], extension_instance_id());
    assert_eq!(shown["nodes"][1]["path"], "/bar/T");
    assert!(
        surftap::client::show_backup(&client, "bak_nope", &mut Vec::new())
            .await
            .unwrap_err()
            .to_string()
            .contains("no backup bak_nope")
    );
}

#[tokio::test]
async fn comparing_with_the_browser_keeps_a_baseline_retention_removes() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let nodes = json!([
        folder("1", "0", "Bar", "/bar"),
        bookmark("5", "1", "Rust", "/bar/Rust")
    ]);
    // The day's first backup is kept regardless; the baseline after it
    // is not once 50 newer ones exist.
    let mut ids = Vec::new();
    for _ in 0..51 {
        let request = tool_call(
            &hub,
            &token,
            "bookmarks_backup",
            json!({"target": extension_instance_id()}),
        );
        let ((_, id), _) = tokio::join!(send_backup(&mut socket, nodes.clone(), false), request);
        ids.push(id);
        // Distinct milliseconds keep the IDs in the order they were taken.
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let baseline = &ids[1];
    let client = admin_client(&hub);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let now = json!([folder("1", "0", "Bar", "/bar")]);
    let (diffed, _) = tokio::join!(
        surftap::client::diff_backups(&client, baseline, None, &mut out, &mut err),
        send_backup(&mut socket, now, false),
    );
    diffed.unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("Removed (1):\n  /bar/Rust  https://5.example/\n"),
        "{out}"
    );
    let gone = admin_request(&hub, Method::GET, &format!("/backups/{baseline}"), &[]).await;
    assert_eq!(gone.status(), 404, "retention removed the baseline");
}

#[tokio::test]
async fn restores_run_as_one_batch_the_browser_approves() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let mut bar = folder("1", "0", "Bookmarks bar", "/bar");
    bar["role"] = json!("bar");
    let then = json!([
        bar,
        bookmark("5", "1", "Rust", "/bar/Rust"),
        folder("6", "1", "Dev", "/bar/Dev"),
        bookmark("7", "6", "Docs", "/bar/Dev/Docs"),
    ]);
    let request = tool_call(
        &hub,
        &token,
        "bookmarks_backup",
        json!({"target": extension_instance_id()}),
    );
    let ((_, backup), _) = tokio::join!(send_backup(&mut socket, then, false), request);
    let now = json!([
        bar,
        bookmark("5", "1", "Rust Lang", "/bar/Rust Lang"),
        bookmark("8", "1", "New", "/bar/New"),
    ]);
    let expected = json!([
        {"op": "update", "id": "5", "title": "Rust"},
        {"op": "create", "ref": "$r1", "parentId": "1", "title": "Dev"},
        {"op": "create", "parentId": "$r1", "title": "Docs", "url": "https://7.example/"},
    ]);

    let client = admin_client(&hub);
    let (mut out, mut yes) = (Vec::new(), "y\n".as_bytes());
    let (restored, batch_backup) = tokio::join!(
        surftap::client::restore_backup(&client, &backup, false, &mut yes, &mut out),
        async {
            let (call, _) = send_backup(&mut socket, now.clone(), true).await;
            assert_eq!(call["args"], json!({"note": "before planning a restore"}));
            // The batch, under the admin's name, through the usual gate.
            let call = recv(&mut socket).await;
            assert_eq!(call["tool"], "bookmarks_batch");
            assert_eq!(call["caller"], "SurfTap admin");
            assert_eq!(call["callerId"], "admin");
            assert_eq!(call["args"], json!({"operations": expected}));
            let id = call["callId"].clone();
            send(
                &mut socket,
                json!({"type": "call_pending", "callId": id, "requestId": "r9", "expiresAt": "2026-12-26T12:10:00.000Z"}),
            )
            .await;
            let data = json!({"nodes": now}).to_string();
            send(
                &mut socket,
                json!({"type": "backup_part", "callId": id, "data": data, "last": true}),
            )
            .await;
            let saved = recv(&mut socket).await;
            assert_eq!(saved["type"], "backup_saved", "{saved}");
            let backup_id = saved["backup"]["backupId"].clone();
            send(
                &mut socket,
                json!({"type": "call_result", "callId": id, "result": {
                    "operations": [
                        {"index": 0, "op": "update", "status": "applied"},
                        {"index": 1, "op": "create", "status": "applied", "ref": "$r1"},
                        {"index": 2, "op": "create", "status": "failed", "error": {"code": "internal", "message": "the browser said no"}}
                    ],
                    "complete": false,
                    "backupId": backup_id
                }}),
            )
            .await;
            backup_id.as_str().unwrap().to_owned()
        },
    );
    assert!(
        restored
            .unwrap_err()
            .to_string()
            .contains("the restore did not finish")
    );
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains(&format!("Restoring {backup} over the bookmarks now (")),
        "{out}"
    );
    for line in [
        "  update  /bar/Rust Lang  title \"Rust\"\n",
        "  create  /bar/Dev  (folder)\n",
        "  create  /bar/Dev/Docs  https://7.example/\n",
        "Keeping 1 items added since the backup.\n",
        "Apply these 3 changes? [y/N] ",
        "Applied 2 of 3 changes.\n",
        "Failed at /bar/Dev/Docs: the browser said no\n",
    ] {
        assert!(out.contains(line), "missing {line:?} in {out}");
    }
    assert!(out.contains(&format!("before the restore are in backup {batch_backup}.")));

    // Declining sends nothing to the browser.
    let (mut out, mut no) = (Vec::new(), "n\n".as_bytes());
    let (declined, _) = tokio::join!(
        surftap::client::restore_backup(&client, &backup, false, &mut no, &mut out),
        send_backup(&mut socket, now.clone(), false),
    );
    declined.unwrap();
    assert!(
        String::from_utf8(out)
            .unwrap()
            .ends_with("Nothing changed.\n")
    );

    // What the browser says comes back escaped.
    let (mut out, mut yes) = (Vec::new(), "y\n".as_bytes());
    let (refused, _) = tokio::join!(
        surftap::client::restore_backup(&client, &backup, false, &mut yes, &mut out),
        async {
            send_backup(&mut socket, now.clone(), false).await;
            let call = recv(&mut socket).await;
            send(
                &mut socket,
                json!({"type": "call_error", "callId": call["callId"], "code": "denied", "message": "no\u{1b}[2J"}),
            )
            .await;
        },
    );
    let refused = refused.unwrap_err().to_string();
    assert!(
        refused.contains("409") && refused.contains(r"no\u{1b}[2J"),
        "{refused}"
    );

    // A plan applies once, refused or not.
    let plan_path = format!("/backups/{backup}/restore");
    let (planned, _) = tokio::join!(
        admin_request(&hub, Method::POST, &plan_path, &[]),
        send_backup(&mut socket, now, false),
    );
    let plan: Value = planned.json().await.unwrap();
    let apply = format!("/restores/{}", plan["planId"].as_str().unwrap());
    let (refused, _) = tokio::join!(admin_request(&hub, Method::POST, &apply, &[]), async {
        let call = recv(&mut socket).await;
        send(
            &mut socket,
            json!({"type": "call_error", "callId": call["callId"], "code": "denied", "message": "the user denied this request"}),
        )
        .await;
    });
    assert_eq!(refused.status(), 409);
    assert_eq!(
        admin_request(&hub, Method::POST, &apply, &[])
            .await
            .status(),
        404
    );
}

/// Saves a copy of backup `id` as another browser's; returns its ID.
fn copy_to_other_browser(hub: &common::TestHub, id: &str) -> String {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    let root = hub.data_dir.path().join("backups");
    let file = std::fs::read(
        root.join(extension_instance_id())
            .join(format!("{id}.json.gz")),
    )
    .unwrap();
    let mut json = Vec::new();
    flate2::read::GzDecoder::new(file.as_slice())
        .read_to_end(&mut json)
        .unwrap();
    let mut backup: Value = serde_json::from_slice(&json).unwrap();
    let copy = format!("{}_other", &id[..18]);
    backup["backupId"] = json!(copy);
    backup["instanceId"] = json!("tgt_other");
    let dir = root.join("tgt_other");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(backup.to_string().as_bytes()).unwrap();
    let path = dir.join(format!("{copy}.json.gz"));
    std::fs::write(&path, encoder.finish().unwrap()).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    copy
}

#[tokio::test]
async fn backups_compare_with_the_browser_now_and_export() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let mut bar = folder("1", "0", "Bookmarks bar", "/bar");
    bar["role"] = json!("bar");
    let before = json!([
        bar,
        bookmark("5", "1", "Rust", "/bar/Rust"),
        folder("6", "1", "Dev", "/bar/Dev"),
        bookmark("7", "6", "Docs", "/bar/Dev/Docs"),
    ]);
    let request = tool_call(
        &hub,
        &token,
        "bookmarks_backup",
        json!({"target": extension_instance_id()}),
    );
    let ((_, from), _) = tokio::join!(send_backup(&mut socket, before, false), request);

    let client = admin_client(&hub);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let now = json!([
        bar,
        bookmark("5", "1", "Rust Lang", "/bar/Rust Lang"),
        bookmark("8", "1", "New", "/bar/New"),
    ]);
    let (diffed, (call, to)) = tokio::join!(
        surftap::client::diff_backups(&client, &from, None, &mut out, &mut err),
        send_backup(&mut socket, now, true),
    );
    diffed.unwrap();
    // The hub asks under its own name, through the browser's usual gate.
    assert_eq!(call["tool"], "bookmarks_backup");
    assert_eq!(call["caller"], "SurfTap admin");
    assert_eq!(call["callerId"], "admin");
    assert_eq!(call["args"], json!({"note": "requested from the admin"}));
    assert!(
        String::from_utf8(err)
            .unwrap()
            .contains("approve the request in that browser")
    );
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!(
            "From {from} to {to}
Removed (1):
  /bar/Dev  (1 inside)
Added (1):
  /bar/New  https://8.example/
Changed (1):
  /bar/Rust Lang  title \"Rust\" -> \"Rust Lang\"
"
        )
    );

    // Two saved backups compare without asking the browser.
    let mut out = Vec::new();
    surftap::client::diff_backups(&client, &to, Some(&to), &mut out, &mut Vec::new())
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!("From {to} to {to}\nNo changes.\n")
    );

    let mut html = Vec::new();
    surftap::client::export_backup(&client, &from, &mut html)
        .await
        .unwrap();
    let html = String::from_utf8(html).unwrap();
    assert!(
        html.starts_with("<!DOCTYPE NETSCAPE-Bookmark-file-1>"),
        "{html}"
    );
    assert!(html.contains("<DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">Bookmarks bar</H3>"));
    assert!(html.contains("<DT><A HREF=\"https://7.example/\">Docs</A>"));
    let response = admin_request(&hub, Method::GET, &format!("/backups/{from}/export"), &[]).await;
    assert_eq!(response.headers()["content-security-policy"], "sandbox");
    assert!(
        response.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment;")
    );

    // The CLI waits while the browser asks the user, and their refusal
    // reaches it.
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let (diffed, _) = tokio::join!(
        async {
            let started = std::time::Instant::now();
            let diffed =
                surftap::client::diff_backups(&client, &from, None, &mut out, &mut err).await;
            assert!(started.elapsed() >= std::time::Duration::from_millis(500));
            diffed
        },
        async {
            let call = recv(&mut socket).await;
            send(
                &mut socket,
                json!({"type": "call_pending", "callId": call["callId"], "requestId": "r2", "expiresAt": "2026-12-26T12:10:00.000Z"}),
            )
            .await;
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            send(
                &mut socket,
                json!({"type": "call_error", "callId": call["callId"], "code": "denied", "message": "the user denied this request"}),
            )
            .await;
        },
    );
    let message = diffed.unwrap_err().to_string();
    assert!(
        message.contains("the browser refused: the user denied this request"),
        "{message}"
    );

    // Backups of different browsers do not compare: their IDs differ.
    let other = copy_to_other_browser(&hub, &to);
    let response = admin_request(
        &hub,
        Method::GET,
        &format!("/backups/{from}/diff/{other}"),
        &[],
    )
    .await;
    assert_eq!(response.status(), 400);
    // Nor when the browser answers with another browser's backup.
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let (diffed, _) = tokio::join!(
        surftap::client::diff_backups(&client, &from, None, &mut out, &mut err),
        async {
            let call = recv(&mut socket).await;
            send(
                &mut socket,
                json!({"type": "call_result", "callId": call["callId"], "result": {
                    "backupId": other, "folderCount": 1, "bookmarkCount": 1
                }}),
            )
            .await;
        },
    );
    let message = diffed.unwrap_err().to_string();
    assert!(message.contains("a backup of another browser"), "{message}");

    for (path, status) in [
        ("/targets/tgt_nope/backup", 404),
        ("/backups/bak_nope/export", 404),
    ] {
        let method = if path.starts_with("/targets") {
            Method::POST
        } else {
            Method::GET
        };
        let response = admin_request(&hub, method, path, &[]).await;
        assert_eq!(response.status(), status, "{path}");
    }
}

#[tokio::test]
async fn mutations_forward_and_backup_under_their_own_name() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let request = tool_call(
        &hub,
        &token,
        "bookmarks_update",
        json!({"target": extension_instance_id(), "id": "5", "title": "New"}),
    );
    let extension = async {
        let call = recv(&mut socket).await;
        assert_eq!(call["args"], json!({"id": "5", "title": "New"}));
        let id = call["callId"].clone();
        let data = json!({"nodes": [node("5", "/bar/T")]}).to_string();
        send(
            &mut socket,
            json!({"type": "backup_part", "callId": id, "data": data, "last": true}),
        )
        .await;
        let saved = recv(&mut socket).await;
        assert_eq!(saved["type"], "backup_saved", "{saved}");
        let backup_id = saved["backup"]["backupId"].clone();
        send(
            &mut socket,
            json!({"type": "call_result", "callId": id, "result": {
                "node": node("5", "/bar/New"), "backupId": backup_id
            }}),
        )
        .await;
        backup_id
    };
    let (body, backup_id) = tokio::join!(request, extension);
    let result = &body["result"]["structuredContent"];
    assert_eq!(result["node"]["path"], "/bar/New", "{body}");
    assert_eq!(result["backupId"], backup_id);

    let mut out = Vec::new();
    surftap::client::list_backups(&admin_client(&hub), None, &mut out)
        .await
        .unwrap();
    let listed = String::from_utf8(out).unwrap();
    assert!(
        listed.contains("bookmarks_update  0 folders, 1 bookmarks"),
        "{listed}"
    );
}

#[tokio::test]
async fn mutations_report_browser_refusals_and_check_results() {
    let created = browser_tool(
        "bookmarks_create",
        json!({"parentId": "1", "title": "T", "url": "https://example.com/", "index": 0}),
        json!({"parentId": "1", "title": "T", "url": "https://example.com/", "index": 0}),
        json!({"type": "call_result", "result": {"node": node("9", "/bar/T")}}),
    )
    .await;
    let result = &created["result"]["structuredContent"];
    assert_eq!(result["node"]["id"], "9", "{created}");
    assert!(result.get("backupId").is_none());

    let moved = browser_tool(
        "bookmarks_move",
        json!({"id": "5", "parentId": "2"}),
        json!({"id": "5", "parentId": "2"}),
        json!({"type": "call_result", "result": {"moved": true}}),
    )
    .await;
    assert_eq!(moved["error"]["data"]["code"], "invalid_result", "{moved}");

    let refused = browser_tool(
        "bookmarks_delete",
        json!({"id": "6"}),
        json!({"id": "6"}),
        json!({"type": "call_error", "code": "not_empty", "message": "/bar/Dev has childCount 2"}),
    )
    .await;
    assert_eq!(refused["error"]["data"]["code"], "not_empty", "{refused}");
}

#[tokio::test]
async fn batches_forward_operations_and_check_results() {
    let operations = json!([
        {"op": "create", "ref": "$daily", "parentId": "2", "title": "Daily"},
        {"op": "move", "id": "5", "parentId": "$daily"}
    ]);
    let applied = browser_tool(
        "bookmarks_batch",
        json!({"operations": operations, "dryRun": false}),
        json!({"operations": operations, "dryRun": false}),
        json!({"type": "call_result", "result": {
            "operations": [
                {"index": 0, "op": "create", "status": "applied", "ref": "$daily", "node": node("9", "/other/Daily")},
                {"index": 1, "op": "move", "status": "failed", "error": {"code": "internal", "message": "no"}}
            ],
            "complete": false,
            "backupId": "bak_1"
        }}),
    )
    .await;
    let result = &applied["result"]["structuredContent"];
    assert_eq!(result["operations"][0]["ref"], "$daily", "{applied}");
    assert_eq!(result["operations"][1]["error"]["message"], "no");
    assert_eq!(result["complete"], false);

    // Refused by the hub before any browser sees it.
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let unknown_op = tool_call(
        &hub,
        &token,
        "bookmarks_batch",
        json!({"target": extension_instance_id(), "operations": [{"op": "rename", "id": "5"}]}),
    )
    .await;
    assert_eq!(unknown_op["result"]["isError"], true, "{unknown_op}");
    assert!(
        unknown_op["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unknown variant `rename`")
    );
}

#[tokio::test]
async fn a_full_batch_reaches_the_browser() {
    // 5,000 creates with long URLs: about 3 MB of arguments.
    let url = format!("https://example.com/{}", "a".repeat(500));
    let operations: Vec<_> = (0..5000)
        .map(|i| json!({"op": "create", "parentId": "2", "title": format!("B{i}"), "url": url}))
        .collect();
    let applied = browser_tool(
        "bookmarks_batch",
        json!({"operations": operations}),
        json!({"operations": operations}),
        json!({"type": "call_result", "result": {"operations": [], "complete": true}}),
    )
    .await;
    assert_eq!(
        applied["result"]["structuredContent"]["complete"], true,
        "{applied}"
    );
}

#[tokio::test]
async fn an_oversized_backup_gets_one_answer_and_saves_nothing() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let request = tool_call(
        &hub,
        &token,
        "bookmarks_backup",
        json!({"target": extension_instance_id()}),
    );
    let extension = async {
        let call = recv(&mut socket).await;
        let id = call["callId"].clone();
        // 300 pieces of 56 KiB pass the 16 MiB limit; a valid tail follows.
        let piece = "x".repeat(56 << 10);
        for _ in 0..300 {
            send(
                &mut socket,
                json!({"type": "backup_part", "callId": id, "data": piece, "last": false}),
            )
            .await;
        }
        send(
            &mut socket,
            json!({"type": "backup_part", "callId": id, "data": "{\"nodes\": []}", "last": true}),
        )
        .await;
        send(&mut socket, json!({"type": "ping"})).await;
        let failed = recv(&mut socket).await;
        assert_eq!(failed["type"], "backup_failed", "{failed}");
        assert!(
            failed["message"].as_str().unwrap().contains("larger"),
            "{failed}"
        );
        assert_eq!(recv(&mut socket).await, json!({"type": "pong"}));
        send(&mut socket, json!({"type": "call_error", "callId": id, "code": "internal", "message": "backup not saved"})).await;
    };
    let (body, ()) = tokio::join!(request, extension);
    assert_eq!(body["error"]["data"]["code"], "internal", "{body}");
    let listed = admin_request(&hub, Method::GET, "/backups", &[]).await;
    assert_eq!(listed.json::<Value>().await.unwrap(), json!([]));
}

#[tokio::test]
async fn backups_fail_for_calls_not_waiting_or_bad_data() {
    let hub = spawn_hub(&[]).await;
    let token = create_token(&hub, "agent").await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    send(
        &mut socket,
        json!({"type": "backup_part", "callId": 99, "data": "{}", "last": true}),
    )
    .await;
    let failed = recv(&mut socket).await;
    assert_eq!(failed["type"], "backup_failed", "{failed}");
    assert!(
        failed["message"]
            .as_str()
            .unwrap()
            .contains("no longer waiting")
    );

    let request = tool_call(
        &hub,
        &token,
        "bookmarks_backup",
        json!({"target": extension_instance_id()}),
    );
    let extension = async {
        let call = recv(&mut socket).await;
        let id = call["callId"].clone();
        send(
            &mut socket,
            json!({"type": "backup_part", "callId": id, "data": "{\"nodes\": 1}", "last": true}),
        )
        .await;
        let failed = recv(&mut socket).await;
        assert_eq!(failed["type"], "backup_failed", "{failed}");
        assert!(
            failed["message"]
                .as_str()
                .unwrap()
                .contains("invalid backup")
        );
        send(
            &mut socket,
            json!({"type": "backup_part", "callId": id, "data": "not json", "last": true}),
        )
        .await;
        let failed = recv(&mut socket).await;
        assert!(
            failed["message"]
                .as_str()
                .unwrap()
                .contains("not valid JSON"),
            "{failed}"
        );
        send(&mut socket, json!({"type": "call_error", "callId": id, "code": "internal", "message": "backup not saved"})).await;
    };
    let (body, ()) = tokio::join!(request, extension);
    assert_eq!(body["error"]["data"]["code"], "internal", "{body}");
    let listed = admin_request(&hub, Method::GET, "/backups", &[]).await;
    assert_eq!(listed.json::<Value>().await.unwrap(), json!([]));
    let missing = admin_request(&hub, Method::GET, "/backups/bak_nope", &[]).await;
    assert_eq!(missing.status(), 404);
}
