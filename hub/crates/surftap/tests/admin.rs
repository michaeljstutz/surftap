mod common;

use common::{
    admin_client, admin_request, assert_closed, auth, extension_instance_id, extension_key,
    handshake_as, hello_as, private_tempdir, spawn_hub, write_paired_state, write_private,
};
use reqwest::Method;
use surftap::{Hub, HubConfig, TargetSummary};

#[tokio::test]
async fn admin_api_requires_the_admin_key() {
    let hub = spawn_hub(&[]).await;
    let url = format!("http://{}/admin/api/targets", hub.addr);
    let http = reqwest::Client::new();

    assert_eq!(http.get(&url).send().await.unwrap().status(), 401);
    for bad in ["Bearer AAAA", "Bearer not-base64!", "Basic abc"] {
        let response = http
            .get(&url)
            .header("authorization", bad)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401, "{bad}");
    }
    let ok = admin_request(&hub, Method::GET, "/targets", &[]).await;
    assert_eq!(ok.status(), 200);
}

#[tokio::test]
async fn admin_api_refuses_browser_requests() {
    let hub = spawn_hub(&[]).await;
    let response = admin_request(
        &hub,
        Method::POST,
        "/pairing",
        &[("origin", "http://localhost:47831")],
    )
    .await;
    assert_eq!(response.status(), 403);
    assert_eq!(
        response.text().await.unwrap(),
        "browser requests not allowed"
    );
}

#[tokio::test]
async fn admin_api_applies_the_host_allowlist() {
    let hub = spawn_hub(&[]).await;
    let response = admin_request(&hub, Method::GET, "/targets", &[("host", "evil.example")]).await;
    assert_eq!(response.status(), 403);
    assert_eq!(response.text().await.unwrap(), "host not allowed");
}

#[tokio::test]
async fn admin_api_refuses_allowed_non_loopback_hosts() {
    // A reverse proxy on the hub's machine connects from loopback and passes
    // on the public hostname, which the allowlist accepts for other routes.
    let hub = spawn_hub(&["hub.example.ts.net", "127.0.0.2"]).await;
    let response = admin_request(
        &hub,
        Method::GET,
        "/targets",
        &[("host", "hub.example.ts.net")],
    )
    .await;
    assert_eq!(response.status(), 403);
    assert_eq!(response.text().await.unwrap(), "admin API is loopback only");
    for host in ["localhost:47831", "[::1]:47831", "127.0.0.2:47831"] {
        let ok = admin_request(&hub, Method::GET, "/targets", &[("host", host)]).await;
        assert_eq!(ok.status(), 200, "{host}");
    }
}

#[tokio::test]
async fn targets_show_online_state_and_revoke_disconnects() {
    let hub = spawn_hub(&[]).await;
    let (mut socket, ready) = handshake_as(&hub, &extension_key()).await;
    assert_eq!(ready["type"], "ready");

    let targets: Vec<TargetSummary> = admin_request(&hub, Method::GET, "/targets", &[])
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        targets,
        [TargetSummary {
            instance_id: extension_instance_id(),
            slug: "mac-mini/brave/main".to_owned(),
            display_name: "Mac Mini".to_owned(),
            aliases: vec!["mini".to_owned()],
            online: true,
        }]
    );

    let path = format!("/targets/{}", extension_instance_id());
    assert_eq!(
        admin_request(&hub, Method::DELETE, &path, &[])
            .await
            .status(),
        204
    );
    assert_closed(&mut socket).await;
    assert_eq!(
        admin_request(&hub, Method::DELETE, &path, &[])
            .await
            .status(),
        404
    );
    let (_s, reply) = handshake_as(&hub, &extension_key()).await;
    assert_eq!(reply["code"], "repair_needed");

    let reloaded = Hub::load(HubConfig {
        data_dir: hub.data_dir.path().to_owned(),
        allowed_hosts: vec![],
        public_url: "ws://127.0.0.1:1/ws".to_owned(),
    })
    .unwrap();
    assert!(reloaded.extensions().is_empty());
}

#[tokio::test]
async fn decisions_without_a_pending_request_conflict() {
    let hub = spawn_hub(&[]).await;
    for path in ["/pairing/1/approve", "/pairing/1/reject"] {
        assert_eq!(
            admin_request(&hub, Method::POST, path, &[]).await.status(),
            409,
            "{path}"
        );
    }
}

#[tokio::test]
async fn cli_lists_and_revokes_targets() {
    let hub = spawn_hub(&[]).await;
    let client = admin_client(&hub);

    let mut out = Vec::new();
    surftap::client::list_targets(&client, &mut out)
        .await
        .unwrap();
    let listing = String::from_utf8(out).unwrap();
    assert!(
        listing.contains(&extension_instance_id()) && listing.contains("offline"),
        "{listing}"
    );
    assert!(listing.contains("mac-mini/brave/main"), "{listing}");

    let mut out = Vec::new();
    surftap::client::revoke_target(&client, &extension_instance_id(), &mut out)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!("Revoked {}.\n", extension_instance_id())
    );

    let err = surftap::client::revoke_target(&client, &extension_instance_id(), &mut Vec::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no paired target"), "{err}");
    let err = surftap::client::revoke_target(&client, "../pairing", &mut Vec::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not an instance ID"), "{err}");

    let mut out = Vec::new();
    surftap::client::list_targets(&client, &mut out)
        .await
        .unwrap();
    assert!(
        String::from_utf8(out)
            .unwrap()
            .contains("No paired targets"),
        "empty listing"
    );
}

#[tokio::test]
async fn cli_renames_and_aliases_targets() {
    let hub = spawn_hub(&[]).await;
    let client = admin_client(&hub);
    let id = extension_instance_id();
    let listing = |client| async move {
        let mut out = Vec::new();
        surftap::client::list_targets(client, &mut out)
            .await
            .unwrap();
        String::from_utf8(out).unwrap()
    };
    assert!(
        listing(&client)
            .await
            .ends_with("mac-mini/brave/main  name: Mac Mini  aliases: mini\n")
    );

    let mut out = Vec::new();
    surftap::client::rename_target(&client, &id, "Studio", &mut out)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!("Renamed {id} to Studio.\n")
    );
    assert!(
        listing(&client)
            .await
            .contains("name: Studio  aliases: mini")
    );

    let aliases = ["desk".to_owned(), "Work Mac".to_owned()];
    let mut out = Vec::new();
    surftap::client::set_aliases(&client, &id, &aliases, &mut out)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!("Aliases of {id}: desk, Work Mac.\n")
    );
    assert!(
        listing(&client)
            .await
            .contains("name: Studio  aliases: desk, Work Mac")
    );

    let reloaded = Hub::load(HubConfig {
        data_dir: hub.data_dir.path().to_owned(),
        allowed_hosts: vec![],
        public_url: "ws://127.0.0.1:1/ws".to_owned(),
    })
    .unwrap();
    let saved = &reloaded.extensions()[0];
    assert_eq!(saved.display_name, "Studio");
    assert_eq!(saved.aliases, aliases);

    let twice = ["desk".to_owned(), "DESK".to_owned()];
    let err = surftap::client::set_aliases(&client, &id, &twice, &mut Vec::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("is listed twice"), "{err}");
    let err = surftap::client::rename_target(&client, &id, " Studio", &mut Vec::new())
        .await
        .unwrap_err();
    assert!(err.to_string().starts_with("display name must be"), "{err}");
    assert!(
        listing(&client)
            .await
            .contains("name: Studio  aliases: desk, Work Mac"),
        "a refused change keeps the old names"
    );

    let mut out = Vec::new();
    surftap::client::set_aliases(&client, &id, &[], &mut out)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!("Cleared the aliases of {id}.\n")
    );
    assert!(listing(&client).await.ends_with("  name: Studio\n"));

    let err = surftap::client::rename_target(&client, "tgt_missing", "X", &mut Vec::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no paired target"), "{err}");
    let err = surftap::client::set_aliases(&client, "../tokens", &[], &mut Vec::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not an instance ID"), "{err}");
}

#[tokio::test]
async fn concurrent_renames_and_alias_changes_both_apply() {
    let hub = spawn_hub(&[]).await;
    let client = admin_client(&hub);
    let id = extension_instance_id();
    for round in 0..20 {
        let name = format!("Name {round}");
        let aliases = [format!("alias-{round}")];
        let (mut out1, mut out2) = (Vec::new(), Vec::new());
        let (renamed, aliased) = tokio::join!(
            surftap::client::rename_target(&client, &id, &name, &mut out1),
            surftap::client::set_aliases(&client, &id, &aliases, &mut out2),
        );
        renamed.unwrap();
        aliased.unwrap();
        let saved = &hub.hub.extensions()[0];
        assert_eq!(
            (&saved.display_name, &saved.aliases[..]),
            (&name, &aliases[..])
        );
    }
}

#[test]
fn alias_changes_keep_a_long_default_display_name() {
    let data_dir = private_tempdir();
    let part = "x".repeat(64);
    let slug = format!("{part}/{part}/{part}");
    let state = serde_json::json!({
        "extensions": [{
            "instanceId": extension_instance_id(),
            "publicKey": data_encoding::BASE64URL_NOPAD
                .encode(&extension_key().verifying_key().to_bytes()),
            "machine": part,
            "browser": part,
            "profile": part,
            "displayName": slug,
            "aliases": [],
        }]
    });
    write_private(
        &data_dir.path().join("state.json"),
        state.to_string().as_bytes(),
    );
    let hub = Hub::load(HubConfig {
        data_dir: data_dir.path().to_owned(),
        allowed_hosts: vec![],
        public_url: "ws://127.0.0.1:1/ws".to_owned(),
    })
    .unwrap();
    let id = extension_instance_id();
    hub.update_target(&id, None, Some(vec!["desk".to_owned()]))
        .unwrap();
    hub.update_target(&id, None, Some(vec![])).unwrap();
    let saved = &hub.extensions()[0];
    assert_eq!(saved.display_name, slug);
    assert!(saved.aliases.is_empty());
}

#[tokio::test]
async fn cli_escapes_a_bad_instance_id() {
    let hub = spawn_hub(&[]).await;
    let err = surftap::client::rename_target(
        &admin_client(&hub),
        "tgt\x1b[31m\nforged",
        "X",
        &mut Vec::new(),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(!err.contains('\x1b') && !err.contains('\n'), "{err:?}");
    assert!(
        err.contains("not an instance ID: tgt\\u{1b}[31m\\nforged"),
        "{err:?}"
    );
}

#[tokio::test]
async fn target_updates_refuse_unknown_fields() {
    let hub = spawn_hub(&[]).await;
    let key = std::fs::read(hub.data_dir.path().join("admin.key")).unwrap();
    let response = reqwest::Client::new()
        .patch(format!(
            "http://{}/admin/api/targets/{}",
            hub.addr,
            extension_instance_id()
        ))
        .bearer_auth(data_encoding::BASE64URL_NOPAD.encode(&key))
        .json(&serde_json::json!({"displayName": "X", "slug": "evil"}))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_client_error(), "{}", response.status());
    assert_eq!(hub.hub.extensions()[0].display_name, "Mac Mini");
}

#[tokio::test]
async fn cli_escapes_what_the_activity_record_holds() {
    let data_dir = private_tempdir();
    write_paired_state(data_dir.path());
    let line = serde_json::json!({
        "type": "call", "at": 0, "caller": "agent", "instanceId": extension_instance_id(),
        "target": "mac-mini/brave/main", "tool": "bookmarks_get",
        "outcome": "done\u{1b}[2J", "finishedAt": 0
    });
    write_private(
        &data_dir.path().join("activity.jsonl"),
        format!("{line}\n").as_bytes(),
    );
    let hub = std::sync::Arc::new(
        Hub::load(HubConfig {
            data_dir: data_dir.path().to_owned(),
            allowed_hosts: vec![],
            public_url: "ws://127.0.0.1:1/ws".to_owned(),
        })
        .unwrap(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(surftap::serve_with_shutdown(
        listener,
        hub,
        std::future::pending(),
    ));
    let client =
        surftap::client::AdminClient::from_data_dir(&format!("http://{addr}"), data_dir.path())
            .unwrap();
    let mut out = Vec::new();
    surftap::client::list_activity(&client, 10, &mut out)
        .await
        .unwrap();
    let listing = String::from_utf8(out).unwrap();
    assert!(!listing.contains('\u{1b}'), "{listing:?}");
    assert!(listing.contains("done\\u{1b}[2J"), "{listing:?}");
}

#[tokio::test]
async fn cli_reports_an_unreachable_hub() {
    let hub = spawn_hub(&[]).await;
    let client =
        surftap::client::AdminClient::from_data_dir("http://127.0.0.1:9", hub.data_dir.path())
            .unwrap();
    let err = surftap::client::list_targets(&client, &mut Vec::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("cannot reach the hub"), "{err}");

    let empty = common::private_tempdir();
    let err = surftap::client::AdminClient::from_data_dir("http://127.0.0.1:9", empty.path())
        .err()
        .expect("no admin key");
    assert!(err.to_string().contains("admin key"), "{err}");
}

#[tokio::test]
async fn cli_only_talks_to_a_loopback_hub() {
    let hub = spawn_hub(&[]).await;
    for url in [
        "http://192.0.2.1:47831",
        "https://127.0.0.1:47831",
        "http://example.com",
    ] {
        let err = surftap::client::AdminClient::from_data_dir(url, hub.data_dir.path())
            .err()
            .unwrap_or_else(|| panic!("{url} accepted"));
        assert!(err.to_string().contains("loopback"), "{url}: {err}");
    }
    surftap::client::AdminClient::from_data_dir("http://localhost:47831", hub.data_dir.path())
        .unwrap();
}

#[tokio::test]
async fn revoking_during_a_handshake_refuses_it() {
    let hub = spawn_hub(&[]).await;
    let (mut socket, ack) = hello_as(&hub, &extension_key()).await;
    assert_eq!(ack["type"], "hello_ack", "{ack}");
    let path = format!("/targets/{}", extension_instance_id());
    assert_eq!(
        admin_request(&hub, Method::DELETE, &path, &[])
            .await
            .status(),
        204
    );
    let reply = auth(&mut socket, &extension_key(), &ack).await;
    assert_eq!(reply["code"], "repair_needed", "{reply}");
    assert!(!hub.hub.is_online(&extension_instance_id()));
}
