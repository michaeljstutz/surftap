mod common;

use common::{
    admin_client, admin_http, admin_request, assert_closed, auth, extension_instance_id,
    extension_key, handshake_as, hello_as, private_tempdir, spawn_hub, write_paired_state,
    write_private,
};
use reqwest::Method;
use surftap::{Hub, HubConfig, TargetSummary};

#[tokio::test]
async fn admin_api_requires_the_admin_key() {
    let hub = spawn_hub(&[]).await;
    let url = "http://localhost/admin/api/targets";
    let http = admin_http(&hub);

    assert_eq!(http.get(url).send().await.unwrap().status(), 401);
    for bad in ["Bearer AAAA", "Bearer not-base64!", "Basic abc"] {
        let response = http
            .get(url)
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
async fn admin_api_is_only_on_the_owner_only_socket() {
    use std::os::unix::fs::PermissionsExt;
    let hub = spawn_hub(&["hub.example.ts.net"]).await;
    let key = std::fs::read(hub.data_dir.path().join("admin.key")).unwrap();
    for host in ["127.0.0.1", "hub.example.ts.net"] {
        let response = reqwest::Client::new()
            .get(format!("http://{}/admin/api/targets", hub.addr))
            .header("host", host)
            .bearer_auth(data_encoding::BASE64URL_NOPAD.encode(&key))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 404, "{host}");
    }
    let socket = hub.data_dir.path().join(surftap::ADMIN_SOCKET_FILE);
    let mode = std::fs::metadata(&socket).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    assert_eq!(
        admin_request(&hub, Method::GET, "/targets", &[])
            .await
            .status(),
        200
    );
}

#[tokio::test]
async fn a_socket_path_too_long_to_bind_fails_startup_promptly() {
    let root = private_tempdir();
    // Unix socket paths are limited to about 104 bytes.
    let data_dir = root.path().join("d".repeat(120));
    let hub = std::sync::Arc::new(
        Hub::load(HubConfig {
            data_dir: data_dir.clone(),
            allowed_hosts: vec![],
            public_url: "ws://127.0.0.1:1/ws".to_owned(),
        })
        .unwrap(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let served = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        surftap::serve_with_shutdown(listener, hub, std::future::pending()),
    )
    .await
    .expect("startup did not fail promptly");
    let err = served.unwrap_err().to_string();
    assert!(err.contains("cannot create the admin socket"), "{err}");
}

#[tokio::test]
async fn cli_refuses_a_socket_other_users_can_reach() {
    use std::os::unix::fs::PermissionsExt;
    let hub = spawn_hub(&[]).await;
    let socket = hub.data_dir.path().join(surftap::ADMIN_SOCKET_FILE);
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o666)).unwrap();
    let err = surftap::client::AdminClient::from_data_dir(hub.data_dir.path())
        .err()
        .expect("socket accepted");
    assert!(err.to_string().contains("other users"), "{err}");
}

#[tokio::test]
async fn a_restarted_hub_replaces_the_socket_left_behind() {
    let data_dir = private_tempdir();
    let serve = || async {
        let hub = std::sync::Arc::new(
            Hub::load(HubConfig {
                data_dir: data_dir.path().to_owned(),
                allowed_hosts: vec![],
                public_url: "ws://127.0.0.1:1/ws".to_owned(),
            })
            .unwrap(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(surftap::serve_with_shutdown(listener, hub, async {
            let _ = stopped.await;
        }));
        (stop, task)
    };
    // A socket from a hub that did not shut down cleanly.
    drop(std::os::unix::net::UnixListener::bind(
        data_dir.path().join(surftap::ADMIN_SOCKET_FILE),
    ));
    let (stop, task) = serve().await;
    // Until the hub binds, the client finds the old socket or none.
    for attempt in 0.. {
        let client = surftap::client::AdminClient::from_data_dir(data_dir.path());
        if let Ok(client) = client
            && surftap::client::list_targets(&client, &mut Vec::new())
                .await
                .is_ok()
        {
            break;
        }
        assert!(attempt < 500, "the hub never answered on its socket");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    assert!(
        !data_dir.path().join(surftap::ADMIN_SOCKET_FILE).exists(),
        "a clean shutdown removes the socket"
    );

    // A file that replaced the socket while the hub ran survives shutdown.
    let (stop, mut task) = serve().await;
    common::wait_for_admin_socket(data_dir.path(), &mut task).await;
    let socket = data_dir.path().join(surftap::ADMIN_SOCKET_FILE);
    std::fs::remove_file(&socket).unwrap();
    write_private(&socket, b"kept");
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(std::fs::read(&socket).unwrap(), b"kept");
    std::fs::remove_file(&socket).unwrap();

    // Anything else at the socket's path is left alone.
    write_private(&data_dir.path().join(surftap::ADMIN_SOCKET_FILE), b"");
    let (_stop, task) = serve().await;
    let err = task.await.unwrap().unwrap_err();
    assert!(err.to_string().contains("not a socket"), "{err}");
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
    let response = admin_http(&hub)
        .patch(format!(
            "http://localhost/admin/api/targets/{}",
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
    let mut task = tokio::spawn(surftap::serve_with_shutdown(
        listener,
        hub,
        std::future::pending(),
    ));
    common::wait_for_admin_socket(data_dir.path(), &mut task).await;
    let client = surftap::client::AdminClient::from_data_dir(data_dir.path()).unwrap();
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
    let stopped = common::private_tempdir();
    let key = std::fs::read(hub.data_dir.path().join("admin.key")).unwrap();
    write_private(&stopped.path().join("admin.key"), &key);
    let err = surftap::client::AdminClient::from_data_dir(stopped.path())
        .err()
        .expect("no socket");
    assert!(err.to_string().contains("is the hub running"), "{err}");

    // A socket left by a hub that stopped without cleaning up.
    let socket = stopped.path().join(surftap::ADMIN_SOCKET_FILE);
    drop(std::os::unix::net::UnixListener::bind(&socket));
    std::fs::set_permissions(&socket, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let client = surftap::client::AdminClient::from_data_dir(stopped.path()).unwrap();
    let err = surftap::client::list_targets(&client, &mut Vec::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("cannot reach the hub"), "{err}");

    let empty = common::private_tempdir();
    let err = surftap::client::AdminClient::from_data_dir(empty.path())
        .err()
        .expect("no admin key");
    assert!(err.to_string().contains("admin key"), "{err}");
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
