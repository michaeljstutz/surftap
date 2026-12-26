//! `/mcp`: Streamable HTTP MCP for agents, authenticated by named tokens.

use std::sync::Arc;
use std::time::UNIX_EPOCH;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, Json, schemars, tool, tool_router};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use surftap_protocol::{
    Capabilities, GetArgs, GetChildrenArgs, GetTreeArgs, NodesResult, SearchArgs, SearchResult,
};

use crate::store::PairedExtension;
use crate::tokens::Authenticated;
use crate::{CallError, Hub, Presence};

pub(crate) fn router(hub: Arc<Hub>) -> Router<Arc<Hub>> {
    // The hub's own filter checks `Host` (including configured hostnames),
    // and `require_token` refuses any `Origin`, so rmcp's checks are off.
    let config = StreamableHttpServerConfig::default()
        .disable_allowed_hosts()
        .disable_allowed_origins()
        .with_legacy_session_mode(false)
        .with_json_response(true);
    let server = McpServer { hub: hub.clone() };
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    Router::new()
        .route_service("/mcp", service)
        .route_layer(middleware::from_fn_with_state(hub, require_token))
}

/// Browsers always send `Origin`, so refusing it keeps web pages out;
/// MCP clients send none. Every request needs a named token, loopback too.
async fn require_token(State(hub): State<Arc<Hub>>, mut request: Request, next: Next) -> Response {
    if request.headers().contains_key(header::ORIGIN) {
        return (StatusCode::FORBIDDEN, "browser requests not allowed").into_response();
    }
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(bearer)
        .and_then(|secret| hub.authenticate_token(secret));
    let Some(token) = token else {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            "MCP token required",
        )
            .into_response();
    };
    request.extensions_mut().insert(token);
    next.run(request).await
}

/// The credential from an `Authorization` value: scheme `Bearer` in any
/// case, then one or more spaces.
fn bearer(value: &str) -> Option<&str> {
    let (scheme, rest) = value.split_once(' ')?;
    let credential = rest.trim_start_matches(' ');
    (scheme.eq_ignore_ascii_case("bearer") && !credential.is_empty()).then_some(credential)
}

#[derive(Clone)]
struct McpServer {
    hub: Arc<Hub>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct ListTargetsArgs {
    /// Words to match against slugs, display names, aliases, machines,
    /// browsers, and profiles. Spaces, `-`, `_`, and ASCII case are ignored.
    query: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "camelCase")]
struct ListTargetsResult {
    targets: Vec<TargetInfo>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "camelCase")]
struct TargetInfo {
    /// Pass this as `target` to bookmark tools.
    instance_id: String,
    slug: String,
    display_name: String,
    aliases: Vec<String>,
    machine: String,
    browser: String,
    profile: String,
    online: bool,
    /// Unix seconds when an offline target was last connected, if it has
    /// connected since the hub started.
    last_seen: Option<u64>,
    /// Which field matched `query`; absent without a query.
    match_reason: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct TargetArgs {
    /// The exact `instanceId` from `surftap_list_targets`.
    target: String,
}

/// A browser tool's arguments: `target` plus what the extension receives.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct ToolArgs<T> {
    /// The exact `instanceId` from `surftap_list_targets`.
    target: String,
    #[serde(flatten)]
    args: T,
}

/// A browser's answer, labeled with the browser it came from.
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "camelCase")]
struct Targeted<T> {
    instance_id: String,
    slug: String,
    display_name: String,
    #[serde(flatten)]
    result: T,
}

#[tool_router(server_handler)]
impl McpServer {
    #[tool(
        description = "Describe what a paired browser offers: its modules and how its bookmark roots map to paths such as /bar and /other, with warnings for duplicate or unknown roots. Never returns bookmark contents. `target` must be an exact `instanceId` from `surftap_list_targets`."
    )]
    async fn surftap_get_capabilities(
        &self,
        Parameters(args): Parameters<TargetArgs>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<Capabilities>>, ErrorData> {
        self.forward(&parts, "surftap_get_capabilities", &args.target, json!({}))
            .await
    }

    #[tool(
        description = "Read a browser's bookmark tree: every root by default, or the folder at `folderId` or an exact `path` such as /bar/Dev. `maxDepth` limits how many folder levels expand; `includeBookmarks: false` returns only folders with `childCount`, to map a large tree cheaply. Needs the browser's read access; if it fails with approval_required, ask the user to unlock SurfTap in that browser's toolbar, then retry."
    )]
    async fn bookmarks_get_tree(
        &self,
        Parameters(args): Parameters<ToolArgs<GetTreeArgs>>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<NodesResult>>, ErrorData> {
        self.forward(&parts, "bookmarks_get_tree", &args.target, &args.args)
            .await
    }

    #[tool(
        description = "List the direct children of one folder, by `folderId` or exact `path`, in order. Child folders include `childCount`. Needs the browser's read access, like bookmarks_get_tree."
    )]
    async fn bookmarks_get_children(
        &self,
        Parameters(args): Parameters<ToolArgs<GetChildrenArgs>>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<NodesResult>>, ErrorData> {
        self.forward(&parts, "bookmarks_get_children", &args.target, &args.args)
            .await
    }

    #[tool(
        description = "Get bookmarks and folders by ID, each with its path. Needs the browser's read access, like bookmarks_get_tree."
    )]
    async fn bookmarks_get(
        &self,
        Parameters(args): Parameters<ToolArgs<GetArgs>>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<NodesResult>>, ErrorData> {
        self.forward(&parts, "bookmarks_get", &args.target, &args.args)
            .await
    }

    #[tool(
        description = "Search a browser's bookmarks by words in the title or URL, exact `url`, `domain` (subdomains included), folder `pathPrefix`, and `kind`; every given filter must match. `findDuplicates` returns groups of bookmarks sharing a URL instead. Results stop at `limit` (default 100) with `truncated` set. Needs the browser's read access, like bookmarks_get_tree."
    )]
    async fn bookmarks_search(
        &self,
        Parameters(args): Parameters<ToolArgs<SearchArgs>>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<SearchResult>>, ErrorData> {
        self.forward(&parts, "bookmarks_search", &args.target, &args.args)
            .await
    }

    #[tool(
        description = "List paired browsers. With `query`, returns ranked candidates and why each matched; it never picks one. If several match, ask the user which they mean. Bookmark tools need the exact `instanceId`."
    )]
    async fn surftap_list_targets(
        &self,
        Parameters(args): Parameters<ListTargetsArgs>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<ListTargetsResult>, ErrorData> {
        self.caller(&parts, "surftap_list_targets")?;
        // A query of only spaces, `-`, or `_` names nothing; list everything.
        let query = args
            .query
            .as_deref()
            .map(str::trim)
            .filter(|q| !surftap_protocol::normalize_target_key(q).is_empty());
        let mut ranked: Vec<(u8, TargetInfo)> = self
            .hub
            .extensions()
            .into_iter()
            .filter_map(|target| {
                let (rank, reason) = match query {
                    Some(query) => {
                        let (rank, reason) = rank(query, &target)?;
                        (rank, Some(reason.to_owned()))
                    }
                    None => (0, None),
                };
                Some((rank, self.info(target, reason)))
            })
            .collect();
        ranked.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.slug.cmp(&y.slug)));
        Ok(Json(ListTargetsResult {
            targets: ranked.into_iter().map(|(_, info)| info).collect(),
        }))
    }
}

impl McpServer {
    /// Runs `tool` in the browser `target` and checks the answer's shape.
    async fn forward<R: DeserializeOwned>(
        &self,
        parts: &Parts,
        tool: &str,
        target: &str,
        args: impl Serialize,
    ) -> Result<Json<Targeted<R>>, ErrorData> {
        let caller = self.caller(parts, tool)?;
        let target = self.hub.extension(target).ok_or_else(|| {
            ErrorData::invalid_params(
                format!(
                    "no paired browser has instanceId {target:?}; call surftap_list_targets for exact IDs"
                ),
                Some(json!({ "code": "unknown_target" })),
            )
        })?;
        let args = serde_json::to_value(args).expect("tool arguments always serialize");
        let result = self
            .hub
            .call(&target.instance_id, tool, &caller.name, args)
            .await
            .map_err(|err| call_error(&target.slug(), err))?;
        let result: R = serde_json::from_value(result).map_err(|err| {
            ErrorData::internal_error(
                format!("{} returned a malformed result: {err}", target.slug()),
                Some(json!({ "code": "invalid_result" })),
            )
        })?;
        Ok(Json(Targeted {
            slug: target.slug(),
            instance_id: target.instance_id,
            display_name: target.display_name,
            result,
        }))
    }

    /// The calling token, checked again here because the request body (and
    /// so the call) may arrive after the token was revoked.
    fn caller<'a>(&self, parts: &'a Parts, tool: &str) -> Result<&'a Authenticated, ErrorData> {
        let caller = parts
            .extensions
            .get::<Authenticated>()
            .filter(|caller| self.hub.token_valid(caller))
            .ok_or_else(|| ErrorData::invalid_request("MCP token revoked", None))?;
        tracing::info!(token = %caller.name, tool, "MCP call");
        Ok(caller)
    }

    fn info(&self, target: PairedExtension, match_reason: Option<String>) -> TargetInfo {
        let (online, last_seen) = match self.hub.presence(&target.instance_id) {
            Presence::Online { .. } => (true, None),
            Presence::Offline { last_seen } => (
                false,
                last_seen.and_then(|t| t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())),
            ),
        };
        TargetInfo {
            slug: target.slug(),
            instance_id: target.instance_id,
            display_name: target.display_name,
            aliases: target.aliases,
            machine: target.machine,
            browser: target.browser,
            profile: target.profile,
            online,
            last_seen,
            match_reason,
        }
    }
}

/// A failed forwarded call as an MCP error, with a stable `code` in `data`.
fn call_error(slug: &str, err: CallError) -> ErrorData {
    match err {
        CallError::Offline => ErrorData::invalid_request(
            format!("{slug} is offline; ask the user to open that browser"),
            Some(json!({ "code": "target_offline" })),
        ),
        CallError::Timeout => ErrorData::internal_error(
            format!("{slug} did not answer in time"),
            Some(json!({ "code": "timeout" })),
        ),
        CallError::Disconnected => ErrorData::internal_error(
            format!("{slug} disconnected before answering"),
            Some(json!({ "code": "target_disconnected" })),
        ),
        CallError::TooLarge => ErrorData::internal_error(
            format!(
                "{slug}'s answers in progress passed 16 MiB; narrow the request (maxDepth, includeBookmarks: false, or a folderId), or retry once other calls to it finish"
            ),
            Some(json!({ "code": "result_too_large" })),
        ),
        CallError::Malformed => ErrorData::internal_error(
            format!("{slug} returned a malformed result"),
            Some(json!({ "code": "invalid_result" })),
        ),
        CallError::Failed { code, message } => {
            ErrorData::internal_error(format!("{slug}: {message}"), Some(json!({ "code": code })))
        }
    }
}

/// How well `query` names `target`, lower is better, or `None` for no match.
/// Exact names beat exact slug parts, which beat partial matches.
fn rank(query: &str, target: &PairedExtension) -> Option<(u8, &'static str)> {
    if query == target.instance_id {
        return Some((0, "instance ID"));
    }
    let key = surftap_protocol::normalize_target_key;
    let query = key(query);
    let names = std::iter::once((target.slug(), "slug"))
        .chain(std::iter::once((
            target.display_name.clone(),
            "display name",
        )))
        .chain(target.aliases.iter().map(|alias| (alias.clone(), "alias")));
    let parts = [
        (target.machine.clone(), "machine"),
        (target.browser.clone(), "browser"),
        (target.profile.clone(), "profile"),
    ];
    let names: Vec<_> = names.collect();
    let exact = |fields: &[(String, &'static str)]| {
        fields
            .iter()
            .find(|(name, _)| key(name) == query)
            .map(|(_, why)| *why)
    };
    if let Some(why) = exact(&names) {
        return Some((1, why));
    }
    if let Some(why) = exact(&parts) {
        return Some((2, why));
    }
    names
        .iter()
        .chain(parts.iter())
        .find(|(name, _)| key(name).contains(&query))
        .map(|(_, why)| (3, *why))
}

#[cfg(test)]
mod tests {
    use super::{bearer, rank};

    #[test]
    fn bearer_scheme_is_case_insensitive() {
        for value in ["Bearer stp_x", "bearer stp_x", "BEARER   stp_x"] {
            assert_eq!(bearer(value), Some("stp_x"), "{value}");
        }
        for value in [
            "Basic stp_x",
            "Bearer",
            "Bearer ",
            "Bearerstp_x",
            "Bearer\tstp_x",
        ] {
            assert_eq!(bearer(value), None, "{value}");
        }
    }
    use crate::store::PairedExtension;
    use ed25519_dalek::SigningKey;

    fn target() -> PairedExtension {
        PairedExtension {
            instance_id: "tgt_tmytbxs5paag4gwq".to_owned(),
            public_key: SigningKey::from_bytes(&[1u8; 32]).verifying_key(),
            machine: "mac-mini".to_owned(),
            browser: "brave".to_owned(),
            profile: "main".to_owned(),
            display_name: "Mac Mini".to_owned(),
            aliases: vec!["office".to_owned()],
        }
    }

    #[test]
    fn exact_names_rank_above_parts_and_partials() {
        let target = target();
        let cases = [
            ("tgt_tmytbxs5paag4gwq", Some((0, "instance ID"))),
            ("Mac-Mini/Brave/Main", Some((1, "slug"))),
            ("mac mini", Some((1, "display name"))),
            ("Office", Some((1, "alias"))),
            ("brave", Some((2, "browser"))),
            ("main", Some((2, "profile"))),
            ("mini", Some((3, "slug"))),
            ("offi", Some((3, "alias"))),
            ("firefox", None),
        ];
        for (query, expected) in cases {
            assert_eq!(rank(query, &target), expected, "{query}");
        }
    }
}
