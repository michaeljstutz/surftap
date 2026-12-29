//! Admin web UI: server-rendered pages under `/admin`. A browser signs in
//! with a one-time link from `surftap admin` and gets an in-memory session.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Form, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use data_encoding::BASE64URL_NOPAD;
use serde::Deserialize;
use surftap_protocol::Capability;
use tokio::time::Instant;

use crate::admin::{LoginLink, PairingStatus};

mod backups;
use crate::tokens::{TokenAccess, TokenError, TokenTargets};
use crate::{Hub, PairedExtension, Presence, UpdateError, filter};

/// How long a `surftap admin` link can be redeemed.
pub const LOGIN_LINK_TTL: Duration = Duration::from_secs(120);
/// How long a signed-in browser session lasts.
pub const SESSION_TTL: Duration = Duration::from_secs(8 * 60 * 60);
const LOGIN_FAILURE_LIMIT: usize = 10;
const LOGIN_FAILURE_WINDOW: Duration = Duration::from_secs(60);
const COOKIE: &str = "surftap_admin";
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
                   form-action 'self'; frame-ancestors 'none'; base-uri 'none'";

type Token = [u8; 32];

#[derive(Default)]
pub(crate) struct Sessions {
    login_links: HashMap<Token, Instant>,
    /// Each session's expiry and the `Host` it signed in at.
    sessions: HashMap<Token, (Instant, String)>,
    /// Times of failed sign-ins within the last `LOGIN_FAILURE_WINDOW`.
    failures: VecDeque<Instant>,
}

enum LoginError {
    Invalid,
    RateLimited,
}

#[derive(Clone, Copy)]
struct Session(Token);

fn random_token() -> Token {
    let mut token = [0u8; 32];
    getrandom::fill(&mut token).expect("OS random number generator unavailable");
    token
}

fn decode_token(text: &str) -> Option<Token> {
    BASE64URL_NOPAD
        .decode(text.as_bytes())
        .ok()?
        .try_into()
        .ok()
}

/// The `http(s)` URL for `path` on the host extensions reach at the
/// `ws(s)` `public_url`.
pub(crate) fn admin_url(public_url: &str, path: &str) -> Option<reqwest::Url> {
    let mut url = reqwest::Url::parse(public_url).ok()?;
    let scheme = match url.scheme() {
        "ws" => "http",
        "wss" => "https",
        _ => return None,
    };
    url.host_str().filter(|host| !host.is_empty())?;
    url.set_scheme(scheme).ok()?;
    url.set_path(path);
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

impl Hub {
    pub(crate) fn create_login_link(&self) -> LoginLink {
        let token = random_token();
        let now = Instant::now();
        let mut sessions = self.sessions.lock().unwrap();
        sessions.login_links.retain(|_, expires| *expires > now);
        sessions.login_links.insert(token, now + LOGIN_LINK_TTL);
        let mut url =
            admin_url(&self.public_url, "/admin/login").expect("public URL checked in Hub::load");
        // In the fragment so it never reaches logs, proxies, or `Referer`.
        url.set_fragment(Some(&BASE64URL_NOPAD.encode(&token)));
        LoginLink {
            url: url.into(),
            expires_in_secs: LOGIN_LINK_TTL.as_secs(),
        }
    }

    /// Consumes a login link and opens a session. Failures are limited per
    /// rolling minute across all clients; the links are 256-bit random.
    fn redeem_login_link(&self, presented: &str, host: String) -> Result<Token, LoginError> {
        let now = Instant::now();
        let mut sessions = self.sessions.lock().unwrap();
        while sessions
            .failures
            .front()
            .is_some_and(|failed| now >= *failed + LOGIN_FAILURE_WINDOW)
        {
            sessions.failures.pop_front();
        }
        if sessions.failures.len() >= LOGIN_FAILURE_LIMIT {
            return Err(LoginError::RateLimited);
        }
        let valid = decode_token(presented)
            .and_then(|token| sessions.login_links.remove(&token))
            .is_some_and(|expires| expires > now);
        if !valid {
            sessions.failures.push_back(now);
            return Err(LoginError::Invalid);
        }
        let session = random_token();
        sessions.sessions.retain(|_, (expires, _)| *expires > now);
        sessions.sessions.insert(session, (now + SESSION_TTL, host));
        Ok(session)
    }

    /// Whether `token` is a live session used at the `Host` it signed in at.
    fn session_valid(&self, token: &Token, host: &str) -> bool {
        let now = Instant::now();
        let mut sessions = self.sessions.lock().unwrap();
        match sessions.sessions.get(token) {
            Some((expires, signed_in_at)) if *expires > now => signed_in_at == host,
            Some(_) => {
                sessions.sessions.remove(token);
                false
            }
            None => false,
        }
    }

    fn end_session(&self, token: &Token) {
        self.sessions.lock().unwrap().sessions.remove(token);
    }

    /// Signs out every browser and voids unused login links.
    pub(crate) fn end_all_sessions(&self) {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.sessions.clear();
        sessions.login_links.clear();
    }

    fn session_cookie(&self, token: Option<&Token>) -> String {
        let secure = if self.public_tls { "; Secure" } else { "" };
        let (value, max_age) = match token {
            Some(token) => (BASE64URL_NOPAD.encode(token), SESSION_TTL.as_secs()),
            None => (String::new(), 0),
        };
        format!(
            "{COOKIE}={value}; Path=/admin; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}"
        )
    }
}

pub(crate) fn router(hub: Arc<Hub>) -> Router<Arc<Hub>> {
    let signed_in = Router::new()
        .route("/admin", get(dashboard))
        .route("/admin/logout", post(logout))
        .route("/admin/pairing", post(start_pairing))
        .route("/admin/pairing/{session}", get(pairing_page))
        .route("/admin/pairing/{session}/status", get(pairing_status))
        .route("/admin/pairing/{session}/approve", post(approve))
        .route("/admin/pairing/{session}/reject", post(reject))
        .route("/admin/targets/{instance_id}", post(update_target))
        .route("/admin/targets/{instance_id}/revoke", post(revoke))
        .route("/admin/activity", get(activity))
        .route("/admin/tokens", get(tokens_page).post(create_token))
        .route("/admin/tokens/{name}/access", post(update_token))
        .route("/admin/tokens/{name}/revoke", post(revoke_token))
        .route("/admin/backups", get(backups::list))
        .route("/admin/targets/{instance_id}/backup", post(backups::take))
        .route("/admin/backups/{id}", get(backups::show))
        .route("/admin/backups/{id}/export", get(backups::export))
        .route("/admin/backups/{id}/diff", get(backups::diff))
        .route(
            "/admin/backups/{id}/compare-now",
            post(backups::compare_now),
        )
        .route("/admin/backups/{id}/restore", post(backups::plan))
        .route("/admin/restores/{plan_id}", post(backups::apply))
        .route_layer(middleware::from_fn_with_state(hub.clone(), require_session));
    Router::new()
        .route("/admin/login", get(login_page).post(login))
        .route("/admin/static/admin.js", get(script))
        .route("/admin/static/admin.css", get(stylesheet))
        .merge(signed_in)
        .route_layer(middleware::from_fn_with_state(hub, browser_checks))
}

/// Refuses cross-origin writes and sets restrictive response headers.
async fn browser_checks(State(hub): State<Arc<Hub>>, request: Request, next: Next) -> Response {
    let write = !matches!(*request.method(), Method::GET | Method::HEAD);
    let public = hub
        .public_tls
        .then(|| public_authority(&hub.public_url))
        .flatten();
    let mut response = if write && !same_origin(request.headers(), public.as_deref()) {
        (StatusCode::FORBIDDEN, "cross-origin request refused").into_response()
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    // Appended: a response's own policy, such as an export's `sandbox`,
    // applies as well.
    headers.append(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        // Not `no-referrer`: that makes browsers send `Origin: null` on form
        // posts, which the same-origin check refuses.
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The `host[:port]` of the `https` admin URL for `public_url`.
fn public_authority(public_url: &str) -> Option<String> {
    let url = admin_url(public_url, "/")?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// Browsers send `Origin` on every non-GET request; it must be this page's
/// origin: `https` at `tls_authority`, the TLS public URL's host, and `http`
/// anywhere else, as the hub serves plain HTTP.
fn same_origin(headers: &HeaderMap, tls_authority: Option<&str>) -> bool {
    let (Some(origin), Some(host)) = (headers.get(header::ORIGIN), headers.get(header::HOST))
    else {
        return false;
    };
    let (Ok(origin), Ok(host)) = (origin.to_str(), host.to_str()) else {
        return false;
    };
    let scheme = if tls_authority.is_some_and(|tls| tls.eq_ignore_ascii_case(host)) {
        "https://"
    } else {
        "http://"
    };
    origin
        .get(..scheme.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
        && origin[scheme.len()..].eq_ignore_ascii_case(host)
}

async fn require_session(
    State(hub): State<Arc<Hub>>,
    mut request: Request,
    next: Next,
) -> Response {
    let host = host_header(request.headers());
    match cookie_token(request.headers()) {
        Some(token) if hub.session_valid(&token, &host) => {
            request.extensions_mut().insert(Session(token));
            next.run(request).await
        }
        _ => (
            StatusCode::UNAUTHORIZED,
            signed_out_page(
                "Sign in",
                "<p>Not signed in. On the hub host, run <code>surftap admin</code> and open the link it prints.</p>",
            ),
        )
            .into_response(),
    }
}

/// The full `Host`, port included, lowercased; cookies are shared across
/// ports, so sessions are bound to this.
fn host_header(headers: &HeaderMap) -> String {
    headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn cookie_token(headers: &HeaderMap) -> Option<Token> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .and_then(|(_, value)| decode_token(value))
}

async fn login_page() -> Html<String> {
    signed_out_page(
        "Sign in",
        "<p id=\"login-status\" data-login>Signing in...</p>\
         <noscript><p>Signing in needs JavaScript.</p></noscript>",
    )
}

#[derive(Deserialize)]
struct LoginForm {
    token: String,
}

async fn login(
    State(hub): State<Arc<Hub>>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Response {
    let host = host_header(&headers);
    match hub.redeem_login_link(&form.token, host) {
        Ok(session) => (
            StatusCode::NO_CONTENT,
            [(header::SET_COOKIE, hub.session_cookie(Some(&session)))],
        )
            .into_response(),
        Err(LoginError::RateLimited) => (
            StatusCode::TOO_MANY_REQUESTS,
            "too many failed sign-in attempts; try again in a minute",
        )
            .into_response(),
        Err(LoginError::Invalid) => (
            StatusCode::UNAUTHORIZED,
            "login link is invalid, expired, or already used",
        )
            .into_response(),
    }
}

async fn logout(State(hub): State<Arc<Hub>>, Extension(session): Extension<Session>) -> Response {
    hub.end_session(&session.0);
    (
        [(header::SET_COOKIE, hub.session_cookie(None))],
        Redirect::to("/admin"),
    )
        .into_response()
}

async fn dashboard(State(hub): State<Arc<Hub>>, headers: HeaderMap) -> Html<String> {
    let mut body = String::new();
    let loopback = filter::host_name(&headers).is_some_and(|host| filter::is_loopback(&host));
    if !hub.public_tls && !loopback {
        body.push_str(
            "<p class=\"warning\">This page is served over plain HTTP to a non-loopback host, \
             so the session cookie can be read on the network. Serve the hub behind TLS and set \
             <code>SURFTAP_PUBLIC_URL</code> to a <code>wss://</code> URL.</p>",
        );
    }
    let targets = hub.extensions();
    if targets.is_empty() {
        body.push_str("<p class=\"empty\">No paired browsers yet.</p>");
    }
    for target in &targets {
        body.push_str(&target_section(target, &hub.presence(&target.instance_id)));
    }
    page_with_action(
        Section::Browsers,
        "Browsers",
        "<form method=\"post\" action=\"/admin/pairing\"><button class=\"primary\">Pair a browser</button></form>",
        &body,
    )
}

fn target_section(target: &PairedExtension, presence: &Presence) -> String {
    let id = esc(&target.instance_id);
    let name = esc(&target.display_name);
    let mut details = Vec::new();
    let (state, status) = match presence {
        Presence::Online { since, meta } => {
            let browser_version = meta.browser_version.as_deref().unwrap_or_default();
            details.push((
                "Browser",
                esc(format!("{} {browser_version}", meta.browser).trim()),
            ));
            if let Some(os) = &meta.os {
                details.push(("OS", esc(os)));
            }
            details.push(("Extension", esc(&meta.extension_version)));
            ("online", format!("online, connected {}", ago(*since)))
        }
        Presence::Offline {
            last_seen: Some(seen),
        } => ("offline", format!("offline, last seen {}", ago(*seen))),
        Presence::Offline { last_seen: None } => (
            "offline",
            "offline, not seen since the hub started".to_owned(),
        ),
    };
    if !target.aliases.is_empty() {
        details.push(("Aliases", esc(&target.aliases.join(", "))));
    }
    details.push(("Instance", format!("<code>{id}</code>")));
    let details: String = details
        .into_iter()
        .map(|(term, value)| format!("<dt>{term}</dt><dd>{value}</dd>"))
        .collect();
    format!(
        "<section class=\"card\"><div class=\"head\"><h2>{name}</h2>\
         <p class=\"presence {state}\">{status}</p></div>\
         {slug}<dl>{details}</dl>\
         <p><a href=\"/admin/backups?target={id}\">Backups</a></p>\
         <details><summary>Rename or revoke</summary>\
         <form method=\"post\" action=\"/admin/targets/{id}\" class=\"edit\">\
         <label>Display name <input name=\"display_name\" value=\"{name}\" required maxlength=\"64\"></label>\
         <label>Aliases (one per line) <textarea name=\"aliases\" rows=\"3\">{aliases}</textarea></label>\
         <button>Save</button></form>\
         <form method=\"post\" action=\"/admin/targets/{id}/revoke\" \
         data-confirm=\"Revoke {name}? It must pair again to reconnect.\">\
         <button class=\"danger\">Revoke</button></form></details></section>",
        // Unless renamed, a browser is displayed by its target key.
        slug = if target.display_name == target.slug() {
            String::new()
        } else {
            format!("<p><code>{}</code></p>", esc(&target.slug()))
        },
        aliases = esc(&target.aliases.join("\n")),
    )
}

/// Checkboxes for a token's access; read is not optional.
fn access_fields(access: &TokenAccess) -> String {
    let field = |name: &str, label: &str, capability| {
        let checked = if access.allows(capability) {
            " checked"
        } else {
            ""
        };
        format!("<label><input type=\"checkbox\" name=\"{name}\"{checked}> {label}</label>")
    };
    format!(
        "<fieldset><legend>Access</legend>\
         <label><input type=\"checkbox\" checked disabled> Read</label>{}{}</fieldset>",
        field("write", "Write", Capability::Write),
        field("delete", "Delete", Capability::Delete),
    )
}

/// Every browser, or a checkbox for each paired one and each already listed.
fn target_fields(targets: &TokenTargets, paired: &[PairedExtension]) -> String {
    let checked = |on: bool| if on { " checked" } else { "" };
    let listed = |id: &str| targets.limit().is_some_and(|ids| ids.contains(id));
    let choice = |id: &str, label: &str| {
        format!(
            "<label><input type=\"checkbox\" name=\"target\" value=\"{}\"{}> {label}</label>",
            esc(id),
            checked(listed(id)),
        )
    };
    let mut choices = String::new();
    for target in paired {
        let (name, slug) = (esc(&target.display_name), esc(&target.slug()));
        let label = if name == slug {
            format!("<code>{slug}</code>")
        } else {
            format!("<span>{name} <code>{slug}</code></span>")
        };
        choices.push_str(&choice(&target.instance_id, &label));
    }
    for id in targets.limit().into_iter().flatten() {
        if !paired.iter().any(|target| target.instance_id == *id) {
            let label = format!("<span><code>{}</code> no longer paired</span>", esc(id));
            choices.push_str(&choice(id, &label));
        }
    }
    format!(
        "<fieldset class=\"targets\"><legend>Browsers</legend>\
         <label><input type=\"radio\" name=\"browsers\" value=\"all\"{}> Every browser</label>\
         <label><input type=\"radio\" name=\"browsers\" value=\"only\"{}> Only these</label>\
         <div class=\"choices\">{choices}</div></fieldset>",
        checked(targets.is_all()),
        checked(!targets.is_all()),
    )
}

async fn tokens_page(State(hub): State<Arc<Hub>>) -> Html<String> {
    let paired = hub.extensions();
    let mut html = format!(
        "<p>Each agent gets its own token; its name appears in logs and approval prompts. \
         A token's access and browsers limit what the agent can ask for and where; each \
         browser's own settings still apply. &ldquo;Every browser&rdquo; includes ones \
         paired later.</p>\
         <form method=\"post\" action=\"/admin/tokens\" class=\"edit card\">\
         <label>New token name <input name=\"name\" required maxlength=\"64\" \
         pattern=\"[A-Za-z0-9][A-Za-z0-9._\\-]*\" placeholder=\"claude-code\"></label>{}{}\
         <button class=\"primary\">Create token</button></form>",
        access_fields(&TokenAccess::new(false, false)),
        target_fields(&TokenTargets::all(), &paired),
    );
    let tokens = hub.tokens();
    if tokens.is_empty() {
        html.push_str("<p class=\"empty\">No MCP tokens yet.</p>");
    }
    for token in &tokens {
        let name = esc(&token.name);
        let at = |secs: u64| ago(UNIX_EPOCH + Duration::from_secs(secs));
        let used = token.last_used_at.map_or_else(
            || "never used".to_owned(),
            |t| format!("last used {}", at(t)),
        );
        html.push_str(&format!(
            "<section class=\"card head\"><div><h2><code>{name}</code></h2>\
             <p class=\"muted\">created {}, {used}</p></div>\
             <form method=\"post\" action=\"/admin/tokens/{name}/access\" class=\"edit\">\
             {access}{targets}<button>Save</button></form>\
             <form method=\"post\" action=\"/admin/tokens/{name}/revoke\" \
             data-confirm=\"Revoke token {name}? Agents using it are refused from then on.\">\
             <button class=\"danger\">Revoke</button></form></section>",
            at(token.created_at),
            access = access_fields(&token.access),
            targets = target_fields(&token.targets, &paired),
        ));
    }
    page(Section::Tokens, "MCP tokens", &html)
}

/// Coarse relative time, e.g. `3 min ago`.
/// Calls the activity page lists.
const ACTIVITY_SHOWN: usize = 200;

async fn activity(State(hub): State<Arc<Hub>>) -> Html<String> {
    let entries = hub.activity(ACTIVITY_SHOWN);
    let mut body = String::from(
        "<p>Calls agents and the admin made to browsers, newest first. Only who, which \
         tool, when, and how it ended are kept: no titles, URLs, or search words.</p>",
    );
    let mut action = "";
    if entries.is_empty() {
        body.push_str("<p class=\"empty\">No calls to browsers recorded yet.</p>");
    } else {
        action = "<button type=\"button\" data-utc-toggle hidden>Show UTC</button>";
        body.push_str(
            "<div class=\"scroll\"><table class=\"activity\"><thead><tr><th>When</th><th>By</th><th>Browser</th><th>Tool</th>\
             <th>Outcome</th><th>Details</th></tr></thead><tbody>",
        );
        let now = crate::activity::now_ms();
        for entry in &entries {
            let utc = crate::client::unix_time(entry.at / 1000);
            body.push_str(&format!(
                "<tr><td><time datetime=\"{}\">{}</time></td><td>{}</td><td><code>{}</code></td>\
                 <td><code>{}</code></td><td>{}</td><td>{}</td></tr>",
                esc(&utc.replace(" UTC", "Z").replace(' ', "T")),
                esc(&utc),
                esc(&entry.caller),
                esc(&entry.target),
                esc(&entry.tool),
                esc(entry.status(now)),
                esc(&entry.details_with(duration)),
            ));
        }
        body.push_str("</tbody></table></div>");
    }
    page_with_action(Section::Activity, "Activity", action, &body)
}

/// Seconds as `34 s` or `10 min 0 s`, with no-break spaces to stay on one line.
fn duration(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}\u{a0}s"),
        _ => format!("{}\u{a0}min\u{a0}{}\u{a0}s", secs / 60, secs % 60),
    }
}

fn ago(time: SystemTime) -> String {
    let secs = SystemTime::now()
        .duration_since(time)
        .unwrap_or_default()
        .as_secs();
    match secs {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86400),
    }
}

async fn start_pairing(State(hub): State<Arc<Hub>>) -> Redirect {
    let started = hub.start_pairing();
    Redirect::to(&format!("/admin/pairing/{}", started.session))
}

async fn pairing_page(State(hub): State<Arc<Hub>>, Path(session): Path<u64>) -> Html<String> {
    let status = hub.pairing_status(session);
    let state = serde_json::to_value(&status).expect("serializable")["state"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let mut body = format!(
        "<div id=\"pairing\" class=\"card\" data-session=\"{session}\" data-state=\"{state}\">"
    );
    let mut finished = true;
    match &status {
        PairingStatus::Waiting { expires_in_secs } => {
            finished = false;
            match hub.pairing_string_for(session) {
                Some(pairing_string) => body.push_str(&format!(
                    "<p>In the browser to pair, click the SurfTap toolbar button, choose \
                     <b>Pair this browser</b>, and paste this:</p>\
                     <div class=\"copy\"><code class=\"pairing-string\">{}</code>\
                     <button type=\"button\" class=\"primary\" data-copy=\".pairing-string\" hidden>Copy</button></div>\
                     <p class=\"muted\">Waiting for the extension. This expires in \
                     <span id=\"expires\">{expires_in_secs}</span> seconds.</p>",
                    esc(&pairing_string)
                )),
                None => body.push_str("<p>The pairing session ended.</p>"),
            }
        }
        PairingStatus::Pending { request } => {
            finished = false;
            let mut details = vec![
                ("Machine", esc(&request.machine)),
                (
                    "Browser",
                    esc(format!(
                        "{} {}",
                        request.browser,
                        request.browser_version.as_deref().unwrap_or_default()
                    )
                    .trim()),
                ),
                ("Profile", esc(&request.profile)),
            ];
            if let Some(alias) = &request.alias {
                let note = request
                    .alias_taken_by
                    .as_ref()
                    .map(|owner| format!(" (already names {}; it will not be added)", esc(owner)))
                    .unwrap_or_default();
                details.push(("Alias", format!("{}{note}", esc(alias))));
            }
            if let Some(os) = &request.os {
                details.push(("OS", esc(os)));
            }
            details.push(("Extension", esc(&request.extension_version)));
            let details: String = details
                .into_iter()
                .map(|(term, value)| format!("<dt>{term}</dt><dd>{value}</dd>"))
                .collect();
            body.push_str(&format!(
                "<p>Pairing request from <code>{}</code></p><dl>{details}</dl>",
                esc(&request.instance_id)
            ));
            if let Some(replaced) = &request.replaces {
                body.push_str(&format!(
                    "<p class=\"warning\">Approving revokes {} (<code>{}</code>).</p>",
                    esc(&replaced.slug),
                    esc(&replaced.instance_id)
                ));
            }
            body.push_str(&format!(
                "<p>Confirmation code</p><p class=\"code\">{code}</p>\
                 <p>Approve only if the extension shows the same code.</p>\
                 <form method=\"post\" action=\"/admin/pairing/{session}/approve\"><button class=\"primary\">Approve</button></form>\
                 <form method=\"post\" action=\"/admin/pairing/{session}/reject\"><button class=\"danger\">Reject</button></form>",
                code = esc(&request.code)
            ));
        }
        PairingStatus::Approved { target_key } => {
            body.push_str(&format!("<p>Paired <code>{}</code>.</p>", esc(target_key)))
        }
        PairingStatus::Rejected => body.push_str("<p>Pairing rejected.</p>"),
        PairingStatus::Expired => body.push_str("<p>The pairing session expired.</p>"),
        PairingStatus::Burned => {
            body.push_str("<p>Too many failed attempts; the pairing session was closed.</p>");
        }
        PairingStatus::Cancelled => body.push_str("<p>The extension cancelled pairing.</p>"),
        PairingStatus::Failed => {
            body.push_str("<p>The hub could not save the pairing. Check its logs.</p>");
        }
        PairingStatus::Superseded => {
            body.push_str("<p>A newer pairing session replaced this one.</p>");
        }
    }
    body.push_str("</div>");
    if finished {
        body.push_str(
            "<form method=\"post\" action=\"/admin/pairing\"><button class=\"primary\">Pair another browser</button></form>",
        );
    }
    body.push_str("<p><a href=\"/admin\">Back to paired browsers</a></p>");
    page(Section::Browsers, "Pair a browser", &body)
}

async fn pairing_status(
    State(hub): State<Arc<Hub>>,
    Path(session): Path<u64>,
) -> Json<PairingStatus> {
    Json(hub.pairing_status(session))
}

async fn approve(State(hub): State<Arc<Hub>>, Path(session): Path<u64>) -> Response {
    decide(&hub, session, true)
}

async fn reject(State(hub): State<Arc<Hub>>, Path(session): Path<u64>) -> Response {
    decide(&hub, session, false)
}

fn decide(hub: &Hub, session: u64, approve: bool) -> Response {
    if hub.decide_pairing(session, approve) {
        Redirect::to(&format!("/admin/pairing/{session}")).into_response()
    } else {
        message(
            StatusCode::CONFLICT,
            Section::Browsers,
            "Pair a browser",
            &format!(
                "<p>This request is no longer waiting for a decision.</p>\
                 <p><a href=\"/admin/pairing/{session}\">Back to the pairing session</a></p>"
            ),
        )
    }
}

#[derive(Deserialize)]
struct TargetForm {
    display_name: String,
    aliases: String,
}

async fn update_target(
    State(hub): State<Arc<Hub>>,
    Path(instance_id): Path<String>,
    Form(form): Form<TargetForm>,
) -> Response {
    let aliases = form
        .aliases
        .lines()
        .map(str::trim)
        .filter(|alias| !alias.is_empty())
        .map(str::to_owned)
        .collect();
    match hub.update_target(&instance_id, Some(form.display_name.trim()), Some(aliases)) {
        Ok(()) => Redirect::to("/admin").into_response(),
        Err(UpdateError::NotFound) => not_found(),
        Err(UpdateError::Invalid(reason)) => message(
            StatusCode::BAD_REQUEST,
            Section::Browsers,
            "Not saved",
            &format!(
                "<p>{}</p><p><a href=\"/admin\">Back to paired browsers</a></p>",
                esc(&reason)
            ),
        ),
        Err(UpdateError::Io(err)) => save_failed(Section::Browsers, &err),
    }
}

async fn revoke(State(hub): State<Arc<Hub>>, Path(instance_id): Path<String>) -> Response {
    match hub.revoke(&instance_id) {
        Ok(true) => Redirect::to("/admin").into_response(),
        Ok(false) => not_found(),
        Err(err) => save_failed(Section::Browsers, &err),
    }
}

/// A token form's fields, in pairs because `target` repeats, which `Form`
/// cannot read into a struct.
#[derive(Deserialize)]
#[serde(transparent)]
struct TokenForm(Vec<(String, String)>);

impl TokenForm {
    fn get(&self, field: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(name, _)| name == field)
            .map(|(_, value)| value.as_str())
    }

    fn access(&self) -> TokenAccess {
        TokenAccess::new(self.get("write").is_some(), self.get("delete").is_some())
    }

    /// `None` if the form did not say. An unclear form gives an empty list,
    /// which the hub refuses to save.
    fn targets(&self) -> Option<TokenTargets> {
        let values = |field: &str| -> Vec<&str> {
            self.0
                .iter()
                .filter(|(name, _)| name == field)
                .map(|(_, value)| value.as_str())
                .collect()
        };
        match (&values("browsers")[..], &values("target")[..]) {
            (["all"], _) => Some(TokenTargets::all()),
            ([], []) => None,
            (["only"], ids) => Some(TokenTargets::only(ids.iter().map(|&id| id.to_owned()))),
            _ => Some(TokenTargets::only([])),
        }
    }
}

async fn create_token(State(hub): State<Arc<Hub>>, Form(form): Form<TokenForm>) -> Response {
    let back = "<p><a href=\"/admin/tokens\">Back to the tokens</a></p>";
    let name = form.get("name").unwrap_or_default().trim();
    match hub.create_token(name, form.access(), form.targets().unwrap_or_default()) {
        Ok(created) => message(
            StatusCode::CREATED,
            Section::Tokens,
            "Token created",
            &format!(
                "<p>Copy the token for <code>{}</code> now. It is not shown again.</p>\
                 <div class=\"copy card\"><code class=\"secret\">{}</code>\
                 <button type=\"button\" class=\"primary\" data-copy=\".secret\" hidden>Copy</button></div>{back}",
                esc(&created.name),
                esc(&created.token)
            ),
        ),
        Err(TokenError::Invalid(reason)) => message(
            StatusCode::BAD_REQUEST,
            Section::Tokens,
            "Not created",
            &format!("<p>{}</p>{back}", esc(&reason)),
        ),
        Err(TokenError::Taken) => message(
            StatusCode::CONFLICT,
            Section::Tokens,
            "Not created",
            &format!("<p>A token with that name already exists.</p>{back}"),
        ),
        Err(TokenError::Io(err)) => save_failed(Section::Tokens, &err),
    }
}

async fn update_token(
    State(hub): State<Arc<Hub>>,
    Path(name): Path<String>,
    Form(form): Form<TokenForm>,
) -> Response {
    match hub.update_token(&name, Some(form.access()), form.targets()) {
        Ok(()) => Redirect::to("/admin/tokens").into_response(),
        Err(UpdateError::NotFound) => no_such_token(),
        Err(UpdateError::Invalid(reason)) => message(
            StatusCode::BAD_REQUEST,
            Section::Tokens,
            "Not saved",
            &format!(
                "<p>{}</p><p><a href=\"/admin/tokens\">Back to the tokens</a></p>",
                esc(&reason)
            ),
        ),
        Err(UpdateError::Io(err)) => save_failed(Section::Tokens, &err),
    }
}

async fn revoke_token(State(hub): State<Arc<Hub>>, Path(name): Path<String>) -> Response {
    match hub.revoke_token(&name) {
        Ok(true) => Redirect::to("/admin/tokens").into_response(),
        Ok(false) => no_such_token(),
        Err(err) => save_failed(Section::Tokens, &err),
    }
}

fn no_such_token() -> Response {
    message(
        StatusCode::NOT_FOUND,
        Section::Tokens,
        "Not found",
        "<p>No such token.</p><p><a href=\"/admin/tokens\">Back to the tokens</a></p>",
    )
}

fn not_found() -> Response {
    message(
        StatusCode::NOT_FOUND,
        Section::Browsers,
        "Not found",
        "<p>No such paired browser.</p><p><a href=\"/admin\">Back to paired browsers</a></p>",
    )
}

fn save_failed(section: Section, err: &std::io::Error) -> Response {
    tracing::error!(%err, "could not save state");
    message(
        StatusCode::INTERNAL_SERVER_ERROR,
        section,
        "Not saved",
        "<p>The hub could not save its state. Check its logs.</p>",
    )
}

async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("web/admin.js"),
    )
}

async fn stylesheet() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("web/admin.css"),
    )
}

/// A page of the signed-in admin, as the navigation names it.
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Browsers,
    Tokens,
    Backups,
    Activity,
}

const SECTIONS: [(Section, &str, &str); 4] = [
    (Section::Browsers, "/admin", "Browsers"),
    (Section::Tokens, "/admin/tokens", "Tokens"),
    (Section::Backups, "/admin/backups", "Backups"),
    (Section::Activity, "/admin/activity", "Activity"),
];

const LOGO: &str = "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\">\
     <rect width=\"24\" height=\"24\" rx=\"5\" fill=\"#2563eb\"/>\
     <path d=\"M4 10c3-4 5-4 8-1s5 3 8-1M4 16c3-4 5-4 8-1s5 3 8-1\" fill=\"none\" \
     stroke=\"#fff\" stroke-width=\"2.4\" stroke-linecap=\"round\"/></svg>";

fn message(status: StatusCode, section: Section, title: &str, body: &str) -> Response {
    (status, page(section, title, body)).into_response()
}

/// Wraps `body` (already escaped HTML) in the signed-in layout.
fn page(section: Section, title: &str, body: &str) -> Html<String> {
    page_with_action(section, title, "", body)
}

/// `page`, with `action` (already escaped HTML) beside the title.
fn page_with_action(section: Section, title: &str, action: &str, body: &str) -> Html<String> {
    let links: String = SECTIONS
        .iter()
        .map(|(each, href, label)| {
            let current = if *each == section {
                " aria-current=\"true\""
            } else {
                ""
            };
            format!("<a href=\"{href}\"{current}>{label}</a>")
        })
        .collect();
    document(
        title,
        &format!(
            "<header><div class=\"bar\"><a class=\"brand\" href=\"/admin\">{LOGO}SurfTap</a>\
             <nav>{links}</nav>\
             <form method=\"post\" action=\"/admin/logout\"><button>Sign out</button></form></div></header>\
             <main><div class=\"head\"><h1>{title}</h1>{action}</div>{body}</main>\
             <footer>SurfTap hub {version}</footer>",
            title = esc(title),
            version = env!("CARGO_PKG_VERSION"),
        ),
    )
}

/// The layout before signing in: no navigation, no version.
fn signed_out_page(title: &str, body: &str) -> Html<String> {
    document(
        title,
        &format!(
            "<main class=\"signed-out card\"><p class=\"brand\">{LOGO}SurfTap</p><h1>{}</h1>{body}</main>",
            esc(title)
        ),
    )
}

fn document(title: &str, body: &str) -> Html<String> {
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title} - SurfTap</title>\
         <link rel=\"stylesheet\" href=\"/admin/static/admin.css\">\
         <script src=\"/admin/static/admin.js\" defer></script></head>\
         <body>{body}</body></html>",
        title = esc(title)
    ))
}

/// Escapes text for HTML element content and quoted attribute values.
fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esc_covers_markup_and_quotes() {
        assert_eq!(
            esc(r#"<a href="x" title='y'>&</a>"#),
            "&lt;a href=&quot;x&quot; title=&#39;y&#39;&gt;&amp;&lt;/a&gt;"
        );
    }

    #[test]
    fn admin_url_maps_websocket_schemes() {
        assert_eq!(
            admin_url("wss://hub.example.ts.net/ws", "/admin/login")
                .unwrap()
                .as_str(),
            "https://hub.example.ts.net/admin/login"
        );
        assert_eq!(
            admin_url("ws://127.0.0.1:8277/ws?x=1", "/admin")
                .unwrap()
                .as_str(),
            "http://127.0.0.1:8277/admin"
        );
        assert!(admin_url("http://127.0.0.1/ws", "/admin").is_none());
        assert!(admin_url("not a url", "/admin").is_none());
    }

    #[test]
    fn same_origin_compares_the_full_origin_with_host() {
        let headers = |origin: &str, host: &str| {
            let mut map = HeaderMap::new();
            map.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
            map.insert(header::HOST, HeaderValue::from_str(host).unwrap());
            map
        };
        let tls = Some("hub.example");
        assert!(same_origin(
            &headers("http://127.0.0.1:8277", "127.0.0.1:8277"),
            None
        ));
        assert!(same_origin(
            &headers("http://127.0.0.1:8277", "127.0.0.1:8277"),
            tls
        ));
        assert!(same_origin(
            &headers("HTTPS://Hub.example", "hub.example"),
            tls
        ));
        // The wrong scheme either way.
        assert!(!same_origin(
            &headers("http://hub.example", "hub.example"),
            tls
        ));
        assert!(!same_origin(
            &headers("https://hub.example", "hub.example"),
            None
        ));
        assert!(!same_origin(
            &headers("https://127.0.0.1:8277", "127.0.0.1:8277"),
            tls
        ));
        assert!(!same_origin(
            &headers("http://evil.example", "hub.example"),
            None
        ));
        assert!(!same_origin(&headers("null", "hub.example"), None));
        assert!(!same_origin(
            &headers("http://hub.example:1", "hub.example"),
            None
        ));
        assert!(!same_origin(&HeaderMap::new(), None));
    }

    #[test]
    fn public_authority_keeps_only_non_default_ports() {
        assert_eq!(
            public_authority("wss://Hub.example/ws").as_deref(),
            Some("hub.example")
        );
        assert_eq!(
            public_authority("wss://hub.example:443/ws").as_deref(),
            Some("hub.example")
        );
        assert_eq!(
            public_authority("wss://hub.example:8443/ws").as_deref(),
            Some("hub.example:8443")
        );
    }

    #[test]
    fn duration_splits_out_minutes() {
        assert_eq!(duration(59), "59\u{a0}s");
        assert_eq!(duration(60), "1\u{a0}min\u{a0}0\u{a0}s");
        assert_eq!(duration(125), "2\u{a0}min\u{a0}5\u{a0}s");
        assert_eq!(duration(600), "10\u{a0}min\u{a0}0\u{a0}s");
    }

    #[test]
    fn ago_is_coarse() {
        let now = SystemTime::now();
        assert_eq!(ago(now), "just now");
        assert_eq!(ago(now - Duration::from_secs(150)), "2 min ago");
        assert_eq!(ago(now - Duration::from_secs(7200)), "2 h ago");
        assert_eq!(ago(now - Duration::from_secs(3 * 86400)), "3 d ago");
    }
}
