mod common;

use std::time::Duration;

use common::{
    TestExtension, TestHub, admin_client, admin_request, assert_closed, bookmark, connect,
    extension_instance_id, extension_key, folder, handshake_as, pair_via_api, pairing_secret, recv,
    send, send_backup, spawn_hub, spawn_hub_with,
};
use reqwest::{Method, StatusCode, header};
use serde_json::{Value, json};
use surftap::{Hub, HubConfig, LoginLink};

/// A browser talking to the admin UI: same-origin by default, no redirects.
struct Browser {
    http: reqwest::Client,
    base: String,
    cookie: Option<String>,
    /// The `Host` this browser uses instead of the hub's address.
    host: Option<String>,
}

impl Browser {
    fn new(hub: &TestHub) -> Self {
        Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            base: format!("http://{}", hub.addr),
            cookie: None,
            host: None,
        }
    }

    /// Signed in through `origin`, sending its host as `Host`.
    async fn signed_in_at(hub: &TestHub, origin: &str) -> Self {
        let mut browser = Self::new(hub);
        browser.host = Some(origin.split_once("://").unwrap().1.to_owned());
        let response = browser
            .request(Method::POST, "/admin/login")
            .header(header::ORIGIN, origin)
            .form(&[("token", login_token(hub).await)])
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT, "{origin}");
        browser.cookie = Some(session_cookie(&response));
        browser
    }

    async fn signed_in(hub: &TestHub) -> Self {
        let mut browser = Self::new(hub);
        let response = browser.redeem(&login_token(hub).await).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        browser.cookie = Some(session_cookie(&response));
        browser
    }

    async fn redeem(&self, token: &str) -> reqwest::Response {
        self.post("/admin/login", &[("token", token)]).await
    }

    async fn get(&self, path: &str) -> reqwest::Response {
        self.request(Method::GET, path).send().await.unwrap()
    }

    async fn post(&self, path: &str, form: &[(&str, &str)]) -> reqwest::Response {
        self.request(Method::POST, path)
            .header(header::ORIGIN, &self.base)
            .form(form)
            .send()
            .await
            .unwrap()
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut request = self.http.request(method, format!("{}{path}", self.base));
        if let Some(host) = &self.host {
            request = request.header(header::HOST, host);
        }
        match &self.cookie {
            Some(cookie) => request.header(header::COOKIE, cookie),
            None => request,
        }
    }

    async fn page(&self, path: &str) -> String {
        let response = self.get(path).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        response.text().await.unwrap()
    }
}

async fn login_link(hub: &TestHub) -> LoginLink {
    admin_request(hub, Method::POST, "/login-links", &[])
        .await
        .json()
        .await
        .unwrap()
}

async fn login_token(hub: &TestHub) -> String {
    let link = login_link(hub).await;
    link.url.rsplit_once('#').unwrap().1.to_owned()
}

fn session_cookie(response: &reqwest::Response) -> String {
    let set_cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    set_cookie.split(';').next().unwrap().to_owned()
}

fn location(response: &reqwest::Response) -> &str {
    response.headers()[header::LOCATION].to_str().unwrap()
}

#[tokio::test]
async fn login_links_sign_in_once() {
    let hub = spawn_hub(&[]).await;
    let link = login_link(&hub).await;
    assert!(
        link.url.starts_with("http://127.0.0.1:8277/admin/login#"),
        "{}",
        link.url
    );
    assert_eq!(link.expires_in_secs, surftap::LOGIN_LINK_TTL.as_secs());
    let token = link.url.rsplit_once('#').unwrap().1;

    let mut browser = Browser::new(&hub);
    assert_eq!(browser.get("/admin").await.status(), 401);
    let login_page = browser.page("/admin/login").await;
    assert!(login_page.contains("data-login"), "{login_page}");

    let response = browser.redeem(token).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let set_cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    for attribute in [
        "Path=/admin",
        "HttpOnly",
        "SameSite=Strict",
        &format!("Max-Age={}", surftap::SESSION_TTL.as_secs()),
    ] {
        assert!(set_cookie.contains(attribute), "{set_cookie}");
    }
    assert!(!set_cookie.contains("Secure"), "{set_cookie}");
    browser.cookie = Some(session_cookie(&response));

    let dashboard = browser.get("/admin").await;
    let csp = dashboard.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(csp.contains("default-src 'none'") && csp.contains("script-src 'self'"));
    // `no-referrer` would make browsers send `Origin: null` on form posts.
    assert_eq!(dashboard.headers()["referrer-policy"], "same-origin");
    let html = dashboard.text().await.unwrap();
    assert!(
        html.contains("Mac Mini") && html.contains("mac-mini/brave/main"),
        "{html}"
    );
    assert!(!html.contains("class=\"warning\""), "{html}");

    let again = Browser::new(&hub).redeem(token).await;
    assert_eq!(again.status(), 401, "links are single use");
}

#[tokio::test]
async fn tls_public_urls_get_secure_cookies() {
    for public_url in ["wss://hub.example.ts.net/ws", "WSS://hub.example.ts.net/ws"] {
        let hub = spawn_hub_with(&[], public_url).await;
        let link = login_link(&hub).await;
        assert!(
            link.url
                .starts_with("https://hub.example.ts.net/admin/login#")
        );
        let response = Browser::new(&hub)
            .redeem(link.url.rsplit_once('#').unwrap().1)
            .await;
        let set_cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(
            set_cookie.ends_with("; Secure"),
            "{public_url}: {set_cookie}"
        );
    }
}

#[tokio::test]
async fn plain_http_warning_ignores_scheme_case() {
    let hub = spawn_hub_with(&["hub.example"], "WS://hub.example/ws").await;
    let html = Browser::signed_in_at(&hub, "http://hub.example")
        .await
        .page("/admin")
        .await;
    assert!(html.contains("plain HTTP"), "{html}");
}

#[tokio::test(start_paused = true)]
async fn login_links_and_sessions_expire() {
    let hub = spawn_hub(&[]).await;
    let token = login_token(&hub).await;
    tokio::time::sleep(surftap::LOGIN_LINK_TTL + Duration::from_secs(1)).await;
    assert_eq!(Browser::new(&hub).redeem(&token).await.status(), 401);

    let browser = Browser::signed_in(&hub).await;
    assert_eq!(browser.get("/admin").await.status(), 200);
    tokio::time::sleep(surftap::SESSION_TTL + Duration::from_secs(1)).await;
    assert_eq!(browser.get("/admin").await.status(), 401);
}

#[tokio::test(start_paused = true)]
async fn failed_logins_are_rate_limited() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::new(&hub);
    let token = login_token(&hub).await;
    for _ in 0..5 {
        assert_eq!(browser.redeem("AAAA").await.status(), 401);
    }
    tokio::time::sleep(Duration::from_secs(30)).await;
    for _ in 0..5 {
        assert_eq!(browser.redeem("AAAA").await.status(), 401);
    }
    // The limit is per rolling minute, not per fixed window.
    assert_eq!(browser.redeem(&token).await.status(), 429);
    tokio::time::sleep(Duration::from_secs(29)).await;
    assert_eq!(browser.redeem(&token).await.status(), 429);
    // At 61 s the first five failures have expired but the next five still
    // count, so five more reach the limit (a fixed window would have reset).
    tokio::time::sleep(Duration::from_secs(2)).await;
    for _ in 0..5 {
        assert_eq!(browser.redeem("AAAA").await.status(), 401);
    }
    assert_eq!(browser.redeem(&token).await.status(), 429);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(browser.redeem(&token).await.status(), 204);
}

#[tokio::test]
async fn writes_must_be_same_origin() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let path = format!("/admin/targets/{}/revoke", extension_instance_id());
    for origin in [Some("http://evil.example"), Some("null"), None] {
        let mut request = browser.request(Method::POST, &path);
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 403, "{origin:?}");
    }
    assert!(hub.hub.extension(&extension_instance_id()).is_some());

    let cross_site_login = Browser::new(&hub)
        .request(Method::POST, "/admin/login")
        .header(header::ORIGIN, "http://evil.example")
        .form(&[("token", login_token(&hub).await)])
        .send()
        .await
        .unwrap();
    assert_eq!(cross_site_login.status(), 403);
}

#[tokio::test]
async fn admin_pages_apply_the_host_allowlist() {
    let hub = spawn_hub(&["hub.example"]).await;
    let browser = Browser::signed_in_at(&hub, "http://hub.example").await;
    let response = browser
        .request(Method::GET, "/admin")
        .header(header::HOST, "evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);

    // A non-loopback host over plain HTTP gets a warning.
    let html = browser.page("/admin").await;
    assert!(html.contains("plain HTTP"), "{html}");
}

#[tokio::test]
async fn sessions_only_work_at_the_host_they_signed_in_at() {
    let hub = spawn_hub(&["hub.example"]).await;
    let browser = Browser::signed_in(&hub).await;
    assert_eq!(browser.get("/admin").await.status(), 200);
    let port = hub.addr.port();
    // Cookies are shared across ports and loopback names; the session is not.
    for host in [
        format!("127.0.0.1:{}", port ^ 1),
        "127.0.0.1".to_owned(),
        format!("localhost:{port}"),
        "hub.example".to_owned(),
    ] {
        let response = browser
            .request(Method::GET, "/admin")
            .header(header::HOST, &host)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401, "{host}");
    }
    assert_eq!(browser.get("/admin").await.status(), 200);
}

#[tokio::test]
async fn writes_need_the_scheme_the_page_was_served_over() {
    let hub = spawn_hub_with(&["hub.example.ts.net"], "wss://hub.example.ts.net/ws").await;
    let login = |origin: &'static str| {
        let hub = &hub;
        async move {
            let mut browser = Browser::new(hub);
            browser.host = Some("hub.example.ts.net".to_owned());
            browser
                .request(Method::POST, "/admin/login")
                .header(header::ORIGIN, origin)
                .form(&[("token", login_token(hub).await)])
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(login("http://hub.example.ts.net").await, 403);
    assert_eq!(login("https://hub.example.ts.net").await, 204);

    // Loopback is plain HTTP, even with a TLS public URL.
    let loopback = Browser::new(&hub)
        .request(Method::POST, "/admin/login")
        .header(header::ORIGIN, format!("https://{}", hub.addr))
        .form(&[("token", login_token(&hub).await)])
        .send()
        .await
        .unwrap();
    assert_eq!(loopback.status(), 403);
    Browser::signed_in(&hub).await;
}

#[tokio::test]
async fn sign_out_and_logout_all() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let response = browser.post("/admin/logout", &[]).await;
    assert_eq!(response.status(), 303);
    assert!(
        response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(browser.get("/admin").await.status(), 401);

    let first = Browser::signed_in(&hub).await;
    let second = Browser::signed_in(&hub).await;
    let mut out = Vec::new();
    let url = surftap::client::admin_link(&admin_client(&hub), &mut out)
        .await
        .unwrap();
    let printed = String::from_utf8(out).unwrap();
    assert!(
        printed.contains(&url) && !printed.contains("Warning"),
        "{printed}"
    );

    let mut out = Vec::new();
    surftap::client::logout_all(&admin_client(&hub), &mut out)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Signed out all admin UI sessions.\n"
    );
    assert_eq!(first.get("/admin").await.status(), 401);
    assert_eq!(second.get("/admin").await.status(), 401);
    let unused = url.rsplit_once('#').unwrap().1;
    assert_eq!(Browser::new(&hub).redeem(unused).await.status(), 401);
}

#[tokio::test]
async fn the_cli_warns_about_plain_http_links_to_other_hosts() {
    let hub = spawn_hub_with(&[], "ws://hub.example:8277/ws").await;
    let mut out = Vec::new();
    surftap::client::admin_link(&admin_client(&hub), &mut out)
        .await
        .unwrap();
    let printed = String::from_utf8(out).unwrap();
    assert!(
        printed.contains("http://hub.example:8277/admin/login#"),
        "{printed}"
    );
    assert!(
        printed.contains("Warning: this link uses plain HTTP"),
        "{printed}"
    );
}

#[tokio::test]
async fn pairing_through_the_web_ui() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let started = browser.post("/admin/pairing", &[]).await;
    assert_eq!(started.status(), 303);
    let pairing_page = location(&started).to_owned();
    let session = pairing_page.rsplit_once('/').unwrap().1.to_owned();

    let html = browser.page(&pairing_page).await;
    assert!(html.contains("data-state=\"waiting\""), "{html}");
    let pairing_string = html
        .split("<code class=\"pairing-string\">")
        .nth(1)
        .and_then(|rest| rest.split_once("</code>"))
        .unwrap()
        .0
        .to_owned();
    assert!(pairing_string.starts_with("ws://127.0.0.1:8277/ws#"));

    let mut ext = TestExtension::new(60);
    ext.alias = Some("<script>x");
    let mut socket = connect(&hub).await;
    send(&mut socket, ext.pair_hello()).await;
    let ack = recv(&mut socket).await;
    let (confirm, code) = ext.confirm(&ack, &pairing_secret(&pairing_string));
    send(&mut socket, confirm).await;

    let status_path = format!("{pairing_page}/status");
    let mut status = Value::Null;
    for _ in 0..200 {
        status = browser.get(&status_path).await.json().await.unwrap();
        if status["state"] == "pending" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(status["state"], "pending", "{status}");
    let html = browser.page(&pairing_page).await;
    assert!(
        html.contains(&format!("<p class=\"code\">{code}</p>")),
        "{html}"
    );
    assert!(html.contains("&lt;script&gt;x"), "alias is escaped");
    assert!(!html.contains("<script>x"), "{html}");

    let approved = browser
        .post(&format!("/admin/pairing/{session}/approve"), &[])
        .await;
    assert_eq!(approved.status(), 303);
    assert_eq!(recv(&mut socket).await["type"], "pair_complete");
    assert_closed(&mut socket).await;
    let again = browser
        .post(&format!("/admin/pairing/{session}/reject"), &[])
        .await;
    assert_eq!(again.status(), 409);
    let html = browser.page(&pairing_page).await;
    assert!(
        html.contains("Paired <code>laptop/chrome/work</code>"),
        "{html}"
    );

    let dashboard = browser.page("/admin").await;
    assert!(dashboard.contains(&ext.instance_id()), "{dashboard}");
}

#[tokio::test]
async fn targets_can_be_renamed_and_aliased() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let path = format!("/admin/targets/{}", extension_instance_id());

    let saved = browser
        .post(
            &path,
            &[
                ("display_name", " <img src=x> "),
                ("aliases", "mini\r\n desk \r\n\r\n"),
            ],
        )
        .await;
    assert_eq!(saved.status(), 303);
    let reloaded = Hub::load(HubConfig {
        data_dir: hub.data_dir.path().to_owned(),
        allowed_hosts: vec![],
        public_url: "ws://127.0.0.1:1/ws".to_owned(),
    })
    .unwrap()
    .extension(&extension_instance_id())
    .unwrap();
    assert_eq!(reloaded.display_name, "<img src=x>");
    assert_eq!(reloaded.aliases, ["mini", "desk"]);
    let html = browser.page("/admin").await;
    assert!(
        html.contains("&lt;img src=x&gt;") && !html.contains("<img"),
        "{html}"
    );

    let too_many = (0..9)
        .map(|i| format!("a{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    for (display_name, aliases, reason) in [
        ("", "", "display name"),
        ("ok", "a/b", "alias"),
        ("ok", "desk\nDESK", "listed twice"),
        ("ok", "mac-mini/brave/main", "alias"),
        ("ok", &too_many, "at most 8"),
    ] {
        let response = browser
            .post(
                &path,
                &[("display_name", display_name), ("aliases", aliases)],
            )
            .await;
        assert_eq!(response.status(), 400, "{display_name:?} {aliases:?}");
        let body = response.text().await.unwrap();
        assert!(body.contains(reason), "{body}");
    }
    assert_eq!(
        hub.hub.extension(&extension_instance_id()).unwrap().aliases,
        ["mini", "desk"]
    );

    let missing = browser
        .post(
            "/admin/targets/tgt_missing",
            &[("display_name", "x"), ("aliases", "")],
        )
        .await;
    assert_eq!(missing.status(), 404);
}

#[tokio::test]
async fn aliases_cannot_name_another_target() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let ext = TestExtension::new(61);
    let started = admin_request(&hub, Method::POST, "/pairing", &[])
        .await
        .json::<Value>()
        .await
        .unwrap();
    let mut socket = connect(&hub).await;
    send(&mut socket, ext.pair_hello()).await;
    let ack = recv(&mut socket).await;
    let secret = pairing_secret(started["pairingString"].as_str().unwrap());
    send(&mut socket, ext.confirm(&ack, &secret).0).await;
    let session = started["session"].as_u64().unwrap();
    for _ in 0..200 {
        let approve = admin_request(
            &hub,
            Method::POST,
            &format!("/pairing/{session}/approve"),
            &[],
        )
        .await;
        if approve.status() == 204 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        recv(&mut socket).await,
        json!({ "type": "pair_complete", "targetKey": "laptop/chrome/work" })
    );

    let path = format!("/admin/targets/{}", ext.instance_id());
    for alias in ["Mini", "m-i_n i"] {
        let response = browser
            .post(&path, &[("display_name", "Laptop"), ("aliases", alias)])
            .await;
        assert_eq!(response.status(), 400, "{alias}");
        assert!(
            response
                .text()
                .await
                .unwrap()
                .contains("already names mac-mini/brave/main")
        );
    }
}

#[tokio::test]
async fn revoking_from_the_web_ui() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let (mut socket, ready) = handshake_as(&hub, &extension_key()).await;
    assert_eq!(ready["type"], "ready");
    let path = format!("/admin/targets/{}/revoke", extension_instance_id());
    let response = browser.post(&path, &[]).await;
    assert_eq!(response.status(), 303);
    assert_eq!(location(&response), "/admin");
    assert_closed(&mut socket).await;
    assert!(hub.hub.extension(&extension_instance_id()).is_none());
    assert_eq!(browser.post(&path, &[]).await.status(), 404);
    assert!(
        browser
            .page("/admin")
            .await
            .contains("No paired browsers yet.")
    );
}

#[tokio::test]
async fn pages_share_navigation_only_once_signed_in() {
    let hub = spawn_hub(&[]).await;
    let footer = format!("SurfTap hub {}", env!("CARGO_PKG_VERSION"));
    let browser = Browser::signed_in(&hub).await;
    for (path, label) in [
        ("/admin", "Browsers"),
        ("/admin/tokens", "Tokens"),
        ("/admin/backups", "Backups"),
        ("/admin/activity", "Activity"),
    ] {
        let html = browser.page(path).await;
        let current = format!("<a href=\"{path}\" aria-current=\"true\">{label}</a>");
        assert!(html.contains(&current), "{html}");
        assert_eq!(html.matches("aria-current").count(), 1, "{html}");
        assert!(html.contains(&footer), "{html}");
    }

    let signed_out = Browser::new(&hub);
    for path in ["/admin", "/admin/login"] {
        let html = signed_out.get(path).await.text().await.unwrap();
        assert!(!html.contains("<nav>") && !html.contains(&footer), "{html}");
    }
}

#[tokio::test]
async fn the_dashboard_shows_presence_and_metadata() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let html = browser.page("/admin").await;
    assert!(
        html.contains("offline, not seen since the hub started"),
        "{html}"
    );

    let (socket, ready) = handshake_as(&hub, &extension_key()).await;
    assert_eq!(ready["type"], "ready");
    let html = browser.page("/admin").await;
    assert!(html.contains("online, connected just now"), "{html}");
    assert!(html.contains("<dt>Extension</dt><dd>0.0.0</dd>"), "{html}");

    drop(socket);
    for _ in 0..200 {
        if !hub.hub.is_online(&extension_instance_id()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let html = browser.page("/admin").await;
    assert!(html.contains("offline, last seen just now"), "{html}");
}

#[tokio::test]
async fn static_assets_and_unknown_sessions() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let script = Browser::new(&hub).get("/admin/static/admin.js").await;
    assert_eq!(script.status(), 200);
    assert!(
        script.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    let css = Browser::new(&hub).get("/admin/static/admin.css").await;
    assert!(
        css.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/css")
    );

    let html = browser.page("/admin/pairing/12345").await;
    assert!(
        html.contains("A newer pairing session replaced this one."),
        "{html}"
    );
    assert_eq!(
        browser
            .post("/admin/pairing/12345/approve", &[])
            .await
            .status(),
        409
    );
    let mut forged = Browser::new(&hub);
    forged.cookie = Some("surftap_admin=AAAA".to_owned());
    assert_eq!(forged.get("/admin").await.status(), 401);
}

#[test]
fn hub_refuses_a_non_websocket_public_url() {
    let dir = common::private_tempdir();
    let err = Hub::load(HubConfig {
        data_dir: dir.path().to_owned(),
        allowed_hosts: vec![],
        public_url: "http://127.0.0.1/ws".to_owned(),
    })
    .err()
    .expect("must fail");
    assert!(err.to_string().contains("ws:// or wss://"), "{err}");
}

#[tokio::test]
async fn aliases_with_commas_survive_a_rename() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let path = format!("/admin/targets/{}", extension_instance_id());
    let saved = browser
        .post(
            &path,
            &[
                ("display_name", "Mac Mini"),
                ("aliases", "home,office\nmini"),
            ],
        )
        .await;
    assert_eq!(saved.status(), 303);
    let html = browser.page("/admin").await;
    let textarea = html
        .split("<textarea name=\"aliases\" rows=\"3\">")
        .nth(1)
        .and_then(|rest| rest.split_once("</textarea>"))
        .unwrap()
        .0
        .to_owned();
    assert_eq!(textarea, "home,office\nmini");
    let renamed = browser
        .post(&path, &[("display_name", "Desk"), ("aliases", &textarea)])
        .await;
    assert_eq!(renamed.status(), 303);
    let target = hub.hub.extension(&extension_instance_id()).unwrap();
    assert_eq!(target.display_name, "Desk");
    assert_eq!(target.aliases, ["home,office", "mini"]);
}

#[tokio::test]
async fn pairing_aliases_cannot_name_another_target() {
    let hub = spawn_hub(&[]).await;
    let mut ext = TestExtension::new(62);
    ext.alias = Some("Mini");
    let request = pair_via_api(&hub, &ext, async || {}).await;
    assert_eq!(request["aliasTakenBy"], "mac-mini/brave/main");
    assert!(
        hub.hub
            .extension(&ext.instance_id())
            .unwrap()
            .aliases
            .is_empty()
    );

    // An alias claimed through the web UI while the request is pending.
    let browser = Browser::signed_in(&hub).await;
    let mut ext = TestExtension::new(63);
    (ext.machine, ext.alias) = ("desk", Some("office"));
    let request = pair_via_api(&hub, &ext, async || {
        let path = format!("/admin/targets/{}", extension_instance_id());
        let saved = browser
            .post(
                &path,
                &[("display_name", "Mac Mini"), ("aliases", "office")],
            )
            .await;
        assert_eq!(saved.status(), 303);
    })
    .await;
    assert_eq!(request["aliasTakenBy"], Value::Null);
    assert!(
        hub.hub
            .extension(&ext.instance_id())
            .unwrap()
            .aliases
            .is_empty()
    );
    assert_eq!(
        hub.hub.extension(&extension_instance_id()).unwrap().aliases,
        ["office"]
    );
}

#[tokio::test]
async fn failed_saves_leave_targets_unchanged() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    // A directory where the save's temp file goes cannot be removed as a
    // stale file, even by root, so every save fails.
    let blocker = hub.data_dir.path().join("state.json.tmp");
    std::fs::create_dir(&blocker).unwrap();
    std::fs::write(blocker.join("keep"), b"").unwrap();
    let path = format!("/admin/targets/{}", extension_instance_id());
    let renamed = browser
        .post(&path, &[("display_name", "Renamed"), ("aliases", "")])
        .await;
    let revoked = browser.post(&format!("{path}/revoke"), &[]).await;
    assert_eq!(renamed.status(), 500);
    assert_eq!(revoked.status(), 500);
    let target = hub.hub.extension(&extension_instance_id()).unwrap();
    assert_eq!(target.display_name, "Mac Mini");
    assert_eq!(target.aliases, ["mini"]);
}

#[tokio::test]
async fn mcp_tokens_from_the_web_ui() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let tokens = browser.page("/admin/tokens").await;
    assert!(tokens.contains("No MCP tokens yet."));

    let created = browser
        .post("/admin/tokens", &[("name", "claude-code")])
        .await;
    assert_eq!(created.status(), 201);
    let page = created.text().await.unwrap();
    let token = page
        .split("<code class=\"secret\">")
        .nth(1)
        .and_then(|rest| rest.split("</code>").next())
        .unwrap();
    assert!(token.starts_with("stp_"), "{page}");
    assert_eq!(hub.hub.tokens()[0].name, "claude-code");

    assert_eq!(hub.hub.tokens()[0].access.to_string(), "read");
    let access = "/admin/tokens/claude-code/access";
    let changed = browser.post(access, &[("delete", "on")]).await;
    assert_eq!(changed.status(), 303);
    assert_eq!(hub.hub.tokens()[0].access.to_string(), "read,delete");
    let missing = browser.post("/admin/tokens/other/access", &[]).await;
    assert_eq!(missing.status(), 404);

    // The secret is shown once; the list has only the name.
    let tokens = browser.page("/admin/tokens").await;
    assert!(tokens.contains("<code>claude-code</code>"));
    assert!(tokens.contains("never used"));
    assert!(!tokens.contains(token));

    for (name, status) in [("claude-code", 409), ("bad name", 400)] {
        let response = browser.post("/admin/tokens", &[("name", name)]).await;
        assert_eq!(response.status(), status, "{name}");
    }

    let revoked = browser.post("/admin/tokens/claude-code/revoke", &[]).await;
    assert_eq!(revoked.status(), 303);
    assert_eq!(location(&revoked), "/admin/tokens");
    assert!(hub.hub.tokens().is_empty());
    let missing = browser.post("/admin/tokens/claude-code/revoke", &[]).await;
    assert_eq!(missing.status(), 404);
}

#[tokio::test]
async fn token_browsers_from_the_web_ui() {
    let hub = spawn_hub(&[]).await;
    let mini = extension_instance_id();
    let laptop = TestExtension::new(62);
    pair_via_api(&hub, &laptop, async || {}).await;
    let mut studio = TestExtension::new(63);
    (studio.machine, studio.alias) = ("studio", None);
    pair_via_api(&hub, &studio, async || {}).await;
    let browser = Browser::signed_in(&hub).await;
    let targets = || hub.hub.tokens()[0].targets.to_string();
    let path = "/admin/tokens/agent/access";

    let created = browser
        .post(
            "/admin/tokens",
            &[("name", "agent"), ("browsers", "only"), ("target", &mini)],
        )
        .await;
    assert_eq!(created.status(), 201);
    assert_eq!(targets(), mini);

    let page = browser.page("/admin/tokens").await;
    let form = page.split(path).nth(1).unwrap();
    assert!(form.contains("value=\"only\" checked"), "{form}");
    assert!(
        form.contains(&format!("value=\"{mini}\" checked")),
        "{form}"
    );
    assert!(
        form.contains(&format!("value=\"{}\">", laptop.instance_id())),
        "{form}"
    );

    // One save sets both; a form that does not mention browsers keeps them.
    let both = [
        ("write", "on"),
        ("browsers", "only"),
        ("target", &mini),
        ("target", &laptop.instance_id()),
    ];
    assert_eq!(browser.post(path, &both).await.status(), 303);
    let limited = targets();
    assert!(limited.contains(&mini) && limited.contains(&laptop.instance_id()));
    assert_eq!(hub.hub.tokens()[0].access.to_string(), "read,write");
    assert_eq!(browser.post(path, &[]).await.status(), 303);
    assert_eq!(targets(), limited);
    assert_eq!(hub.hub.tokens()[0].access.to_string(), "read");

    for refused in [
        &[("write", "on"), ("browsers", "only")][..],
        &[("browsers", "only"), ("target", "tgt_<b>")],
        &[("browsers", "other"), ("target", &studio.instance_id())],
        &[
            ("browsers", "all"),
            ("browsers", "only"),
            ("target", &studio.instance_id()),
        ],
        &[("target", &studio.instance_id())],
    ] {
        let response = browser.post(path, refused).await;
        assert_eq!(response.status(), 400, "{refused:?}");
        assert!(!response.text().await.unwrap().contains("<b>"));
        assert_eq!(targets(), limited, "{refused:?}");
        assert_eq!(hub.hub.tokens()[0].access.to_string(), "read");
    }

    assert!(hub.hub.revoke(&mini).unwrap());
    let page = browser.page("/admin/tokens").await;
    assert!(
        page.contains(&format!("<code>{mini}</code> no longer paired")),
        "{page}"
    );
    assert_eq!(browser.post(path, &both).await.status(), 303);
    assert_eq!(targets(), limited);

    let all = [("browsers", "all"), ("target", mini.as_str())];
    assert_eq!(browser.post(path, &all).await.status(), 303);
    assert_eq!(targets(), "all");
}

#[tokio::test]
async fn the_activity_page_lists_recent_calls() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let dashboard = browser.get("/admin").await.text().await.unwrap();
    assert!(
        dashboard.contains("href=\"/admin/activity\""),
        "{dashboard}"
    );
    let page = browser.get("/admin/activity").await.text().await.unwrap();
    assert!(
        page.contains("No calls to browsers recorded yet."),
        "{page}"
    );
    assert!(!page.contains("data-utc-toggle"), "{page}");

    let created = admin_request(&hub, Method::POST, "/tokens/agent?access=read", &[]).await;
    let token = created.json::<surftap::CreatedToken>().await.unwrap().token;
    let answer: serde_json::Value = reqwest::Client::new()
        .post(format!("http://{}/mcp", hub.addr))
        .header("accept", "application/json, text/event-stream")
        .bearer_auth(token)
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "bookmarks_get_tree", "arguments": {"target": extension_instance_id()}}
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        answer["error"]["data"]["code"], "target_offline",
        "{answer}"
    );

    let page = browser.get("/admin/activity").await.text().await.unwrap();
    assert!(
        page.contains(
            "<td>agent</td><td><code>mac-mini/brave/main</code></td><td><code>bookmarks_get_tree</code></td><td>offline</td>"
        ),
        "{page}"
    );
    assert!(page.contains("data-utc-toggle hidden"), "{page}");
    let (_, time) = page.split_once("<time datetime=\"").unwrap();
    let (iso, rest) = time.split_once("\">").unwrap();
    let (utc, _) = rest.split_once("</time>").unwrap();
    assert_eq!(iso.replace('T', " ").replace('Z', " UTC"), utc);
}

#[tokio::test]
async fn backups_through_the_web_ui() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let (mut socket, ready) = handshake_as(&hub, &extension_key()).await;
    assert_eq!(ready["type"], "ready");
    let target = extension_instance_id();
    let list = format!("/admin/backups?target={target}");
    assert!(
        browser
            .page("/admin")
            .await
            .contains(&format!("href=\"{list}\""))
    );
    let html = browser.page(&list).await;
    assert!(html.contains("No backups.") && html.contains("Take a backup now"));

    let mut evil = bookmark("5", "1", "<b>Rust</b>", "/bar/<b>Rust</b>");
    evil["url"] = json!("javascript:alert(1)");
    let mut bar = folder("1", "0", "", "/bar");
    bar["role"] = json!("bar");
    let then = json!([
        bar.clone(),
        evil,
        folder("6", "1", "Dev", "/bar/Dev"),
        bookmark("7", "6", "Docs", "/bar/Dev/Docs"),
    ]);
    let take = format!("/admin/targets/{target}/backup");
    let (response, (call, first)) = tokio::join!(
        browser.post(&take, &[]),
        send_backup(&mut socket, then, true),
    );
    assert_eq!(call["caller"], "SurfTap admin");
    assert_eq!(response.status(), 303);
    let shown = format!("/admin/backups/{first}");
    assert_eq!(location(&response), shown);

    // Bookmark text is escaped, and URLs are never links.
    let html = browser.page(&shown).await;
    assert!(
        html.contains("<li>&lt;b&gt;Rust&lt;/b&gt; <code>javascript:alert(1)</code></li>"),
        "{html}"
    );
    assert!(!html.contains("<b>Rust") && !html.contains("href=\"javascript"));
    assert!(html.contains("<summary>/bar</summary>") && html.contains("<summary>Dev</summary>"));
    assert!(html.contains("Plan a restore") && !html.contains("Compare with <select"));
    assert!(
        browser
            .page(&list)
            .await
            .contains(&format!("href=\"{shown}\""))
    );

    let response = browser.get(&format!("{shown}/export")).await;
    assert_eq!(response.status(), 200);
    assert!(
        response
            .headers()
            .get_all(header::CONTENT_SECURITY_POLICY)
            .iter()
            .any(|policy| policy == "sandbox")
    );
    assert!(
        response.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    assert!(
        response
            .text()
            .await
            .unwrap()
            .starts_with("<!DOCTYPE NETSCAPE-Bookmark-file-1>")
    );

    // Comparing with the browser now takes a backup first.
    let now = json!([bar, bookmark("5", "1", "Rust Lang", "/bar/Rust Lang"),]);
    let compare_now = format!("{shown}/compare-now");
    let (response, (_, second)) = tokio::join!(
        browser.post(&compare_now, &[]),
        send_backup(&mut socket, now.clone(), false),
    );
    assert_eq!(response.status(), 200);
    let html = response.text().await.unwrap();
    for part in [
        "<h2>Removed (1)</h2><ul><li>/bar/Dev (1 inside)</li></ul>",
        "<h2>Changed (1)</h2>",
        "title &ldquo;&lt;b&gt;Rust&lt;/b&gt;&rdquo; &rarr; &ldquo;Rust Lang&rdquo;",
    ] {
        assert!(html.contains(part), "missing {part:?} in {html}");
    }
    // The older backup comes first either way.
    let html = browser
        .page(&format!("/admin/backups/{second}/diff?to={first}"))
        .await;
    assert!(
        html.contains(&format!("From <a href=\"{shown}\">")),
        "{html}"
    );
    assert!(
        browser
            .page(&shown)
            .await
            .contains(&format!("<option value=\"{second}\">"))
    );

    // A restore shows its plan, then applies it once.
    let plan = format!("{shown}/restore");
    let (response, _) = tokio::join!(
        browser.post(&plan, &[]),
        send_backup(&mut socket, now, false),
    );
    assert_eq!(response.status(), 200);
    let html = response.text().await.unwrap();
    for part in [
        "<li>Update /bar/Rust Lang: title &ldquo;&lt;b&gt;Rust&lt;/b&gt;&rdquo;</li>",
        "<li>Create folder /bar/Dev</li>",
        "<li>Create /bar/Dev/Docs <code>https://7.example/</code></li>",
        "<li>/bar/&lt;b&gt;Rust&lt;/b&gt;: only an http or https URL can be put back</li>",
        "Apply 3 changes",
    ] {
        assert!(html.contains(part), "missing {part:?} in {html}");
    }
    let apply = html
        .split("action=\"")
        .map(|rest| rest.split('"').next().unwrap())
        .find(|action| action.starts_with("/admin/restores/"))
        .unwrap()
        .to_owned();
    let (response, _) = tokio::join!(browser.post(&apply, &[]), async {
        let call = recv(&mut socket).await;
        assert_eq!(call["tool"], "bookmarks_batch");
        assert_eq!(call["callerId"], "admin");
        assert_eq!(call["args"]["operations"].as_array().unwrap().len(), 3);
        send(
            &mut socket,
            json!({"type": "call_result", "callId": call["callId"], "result": {
                "operations": [
                    {"index": 0, "op": "update", "status": "applied"},
                    {"index": 1, "op": "create", "status": "applied", "ref": "$r1"},
                    {"index": 2, "op": "create", "status": "failed", "error": {"code": "internal", "message": "<i>no</i>"}}
                ],
                "complete": false
            }}),
        )
        .await;
    });
    assert_eq!(response.status(), 409);
    let html = response.text().await.unwrap();
    for part in [
        "Applied 2 of 3 changes.",
        "The restore did not finish.",
        "<li>/bar/Dev/Docs: &lt;i&gt;no&lt;/i&gt;</li>",
    ] {
        assert!(html.contains(part), "missing {part:?} in {html}");
    }
    let response = browser.post(&apply, &[]).await;
    assert_eq!(response.status(), 404);
    assert!(
        response
            .text()
            .await
            .unwrap()
            .contains("plan the restore again")
    );

    // Failures from the browser come back as pages.
    drop(socket);
    for _ in 0..200 {
        if !hub.hub.is_online(&target) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let response = browser.post(&take, &[]).await;
    assert_eq!(response.status(), 409);
    assert!(
        response
            .text()
            .await
            .unwrap()
            .contains("the browser is offline")
    );
    assert_eq!(browser.get("/admin/backups/bak_nope").await.status(), 404);
}

#[tokio::test]
async fn web_backups_keep_their_baseline_and_check_the_browser_answer() {
    let hub = spawn_hub(&[]).await;
    let browser = Browser::signed_in(&hub).await;
    let (mut socket, _) = handshake_as(&hub, &extension_key()).await;
    let take = format!("/admin/targets/{}/backup", extension_instance_id());
    let mut bar = folder("1", "0", "", "/bar");
    bar["role"] = json!("bar");
    let nodes = json!([bar, bookmark("5", "1", "Rust", "/bar/Rust")]);

    // The day's first backup is kept regardless; the second is not once
    // 50 newer ones exist.
    let mut ids = Vec::new();
    for _ in 0..51 {
        let ((_, id), _) = tokio::join!(
            send_backup(&mut socket, nodes.clone(), false),
            browser.post(&take, &[])
        );
        ids.push(id);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let compare_now = format!("/admin/backups/{}/compare-now", ids[1]);
    let changed = json!([nodes[0], bookmark("5", "1", "Rust Lang", "/bar/Rust Lang")]);
    let (response, _) = tokio::join!(
        browser.post(&compare_now, &[]),
        send_backup(&mut socket, changed, false)
    );
    assert_eq!(response.status(), 200);
    let html = response.text().await.unwrap();
    assert!(html.contains("<h2>Changed (1)</h2>"), "{html}");
    let gone = format!("/admin/backups/{}", ids[1]);
    assert!(
        html.contains(&format!("From <code>{}</code> (no longer stored)", ids[1])),
        "{html}"
    );
    assert!(!html.contains(&format!("href=\"{gone}\"")), "{html}");
    assert_eq!(browser.get(&gone).await.status(), 404);

    // An answer naming a backup the hub did not take for this browser.
    for wrong in ["../tokens", "bak_1798243260000_aaaaaaaa"] {
        let (response, _) = tokio::join!(browser.post(&take, &[]), async {
            let call = recv(&mut socket).await;
            let id = call["callId"].clone();
            let data = json!({"nodes": nodes}).to_string();
            send(
                &mut socket,
                json!({"type": "backup_part", "callId": id, "data": data, "last": true}),
            )
            .await;
            let mut saved = recv(&mut socket).await["backup"].clone();
            saved["backupId"] = json!(wrong);
            send(
                &mut socket,
                json!({"type": "call_result", "callId": id, "result": saved}),
            )
            .await;
        });
        assert_eq!(response.status(), 502, "{wrong}");
        assert!(response.headers().get(header::LOCATION).is_none());
    }
}
