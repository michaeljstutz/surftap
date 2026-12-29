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
use rmcp::{ErrorData, Json, ServerHandler, schemars, tool, tool_handler, tool_router};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use surftap_protocol::{
    Access, BackupArgs, BackupResult, BatchArgs, BatchOp, BatchResult, Capabilities, Capability,
    CreateArgs, DeleteArgs, GetArgs, GetChildrenArgs, GetTreeArgs, MoveArgs, MutationResult,
    NodesResult, SearchArgs, SearchResult, UpdateArgs,
};

use crate::approvals::Waited;
use crate::store::PairedExtension;
use crate::tokens::{Authenticated, Grant, capability_name};
use crate::{CallError, CallOutcome, Hub, Presence};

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
    /// What your MCP token may do in the browsers it can use: `read`,
    /// `write`, `delete`. Each browser's own `access` applies as well.
    token_access: Vec<Capability>,
    /// Whether the user limited your MCP token to certain browsers. If so,
    /// `targets` leaves out any others that are paired.
    targets_limited: bool,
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
    /// The browser's access settings, unlock window, and pause, as it last
    /// reported them; absent while offline.
    access: Option<Access>,
    /// Requests waiting for the user's approval in the browser.
    pending_approvals: Option<u32>,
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

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "camelCase")]
struct AwaitArgs {
    /// The `requestId` from an `approval_pending` error.
    request_id: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "camelCase")]
struct AwaitResult {
    request_id: String,
    /// The tool that was waiting for approval.
    tool: String,
    instance_id: String,
    slug: String,
    display_name: String,
    /// What that tool returned.
    result: serde_json::Value,
}

// Explains the approval flow to agents.
#[tool_handler(
    instructions = "SurfTap reaches bookmarks in the user's own browsers. Call surftap_list_targets to find a browser's instanceId, then pass it as `target`. Each browser decides when tools run: a call may wait up to 45 seconds for the user to approve it in the browser, and if they have not decided by then it fails with code approval_pending and a requestId. Tell the user to approve it from the SurfTap toolbar icon in that browser, then call surftap_await_approval with the requestId; repeat while it stays pending. Prompts expire after 10 minutes."
)]
impl ServerHandler for McpServer {}

#[tool_router]
impl McpServer {
    #[tool(
        description = "Wait up to 45 seconds more for the user to decide on a call that failed with approval_pending, and return that call's result. Fails with denied or expired when the user denied it or never decided, or approval_pending again if still waiting. Only the MCP token that made the call can pick it up."
    )]
    async fn surftap_await_approval(
        &self,
        Parameters(args): Parameters<AwaitArgs>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<AwaitResult>, ErrorData> {
        let (caller, grant) = self.caller(&parts, "surftap_await_approval")?;
        let id = args.request_id;
        let info = self
            .hub
            .approvals
            .info(&id, &caller.id())
            .ok_or_else(|| unknown_request(&id))?;
        if !grant.targets.allows(&info.instance_id) {
            return Err(target_refused(
                caller,
                &info.instance_id,
                "The request may still run if the user approves it, but its result cannot be collected",
            ));
        }
        let target = self.hub.extension(&info.instance_id);
        let slug = target
            .as_ref()
            .map_or_else(|| info.instance_id.clone(), PairedExtension::slug);
        let result = self.await_decision(&id, &caller.id(), &slug).await?;
        let result =
            checked_result(&info.tool, result).map_err(|err| invalid_result(&slug, err))?;
        Ok(Json(AwaitResult {
            request_id: id,
            tool: info.tool,
            display_name: target.map_or_else(|| slug.clone(), |t| t.display_name),
            slug,
            instance_id: info.instance_id,
            result,
        }))
    }

    #[tool(
        description = "Describe what a paired browser offers: its modules and how its bookmark roots map to paths such as /bar and /other, with warnings for duplicate or unknown roots, and its access settings. `access.folderLimits`, when present, lists the IDs of the only folders where write or delete is allowed; an empty list allows none. bookmarks_get shows where those folders are. Never returns bookmark contents. `target` must be an exact `instanceId` from `surftap_list_targets`."
    )]
    async fn surftap_get_capabilities(
        &self,
        Parameters(args): Parameters<TargetArgs>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<Capabilities>>, ErrorData> {
        self.forward(
            &parts,
            "surftap_get_capabilities",
            &[],
            &args.target,
            json!({}),
        )
        .await
    }

    #[tool(
        description = "Read a browser's bookmark tree: every root by default, or the folder at `folderId` or an exact `path` such as /bar/Dev. `maxDepth` limits how many folder levels expand; `includeBookmarks: false` returns only folders with `childCount`, to map a large tree cheaply. Needs the browser's read access: the user may have to approve the call in the browser, in which case it waits up to 45 seconds and may fail with approval_pending; then follow that error's instructions and call surftap_await_approval."
    )]
    async fn bookmarks_get_tree(
        &self,
        Parameters(args): Parameters<ToolArgs<GetTreeArgs>>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<NodesResult>>, ErrorData> {
        self.forward(
            &parts,
            "bookmarks_get_tree",
            &[Capability::Read],
            &args.target,
            &args.args,
        )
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
        self.forward(
            &parts,
            "bookmarks_get_children",
            &[Capability::Read],
            &args.target,
            &args.args,
        )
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
        self.forward(
            &parts,
            "bookmarks_get",
            &[Capability::Read],
            &args.target,
            &args.args,
        )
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
        self.forward(
            &parts,
            "bookmarks_search",
            &[Capability::Read],
            &args.target,
            &args.args,
        )
        .await
    }

    #[tool(
        description = "Save a backup of a browser's whole bookmark tree on the hub, with an optional `note`, and return its `backupId` and folder and bookmark counts. The user can list and view backups with `surftap backups`. Needs the browser's read access, like bookmarks_get_tree."
    )]
    async fn bookmarks_backup(
        &self,
        Parameters(args): Parameters<ToolArgs<BackupArgs>>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<BackupResult>>, ErrorData> {
        self.forward(
            &parts,
            "bookmarks_backup",
            &[Capability::Read],
            &args.target,
            &args.args,
        )
        .await
    }

    #[tool(
        description = "Create a bookmark in the folder `parentId`, or a folder when `url` is omitted, at `index` (the end by default). URLs must be http or https. Address folders by ID only; read tools give IDs and root IDs come from surftap_get_capabilities. If the browser's `access.folderLimits.write` is present, `parentId` must be one of its folders or inside one. Needs the browser's write access: the user may have to approve the call in the browser, in which case it waits up to 45 seconds and may fail with approval_pending; then follow that error's instructions and call surftap_await_approval."
    )]
    async fn bookmarks_create(
        &self,
        Parameters(args): Parameters<ToolArgs<CreateArgs>>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<MutationResult>>, ErrorData> {
        self.forward(
            &parts,
            "bookmarks_create",
            &[Capability::Write],
            &args.target,
            &args.args,
        )
        .await
    }

    #[tool(
        description = "Rename a bookmark or folder, or change a bookmark's http or https URL, by ID. Roots and managed bookmarks cannot be changed. The browser saves a backup of the whole tree on the hub first and returns its `backupId`; if the backup cannot be saved, nothing changes (code backup_failed). If the browser's `access.folderLimits.write` is present, the item must be inside one of its folders. Needs the browser's write access, like bookmarks_create."
    )]
    async fn bookmarks_update(
        &self,
        Parameters(args): Parameters<ToolArgs<UpdateArgs>>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<MutationResult>>, ErrorData> {
        self.forward(
            &parts,
            "bookmarks_update",
            &[Capability::Write],
            &args.target,
            &args.args,
        )
        .await
    }

    #[tool(
        description = "Move a bookmark or folder, by ID, into the folder `parentId` and/or to `index`, its position counting from 0 once moved (the end by default). A folder cannot move into itself or a folder inside it; roots and managed bookmarks cannot move. If the browser's `access.folderLimits.write` is present, the item and the destination must both be inside its folders; if `access.folderLimits.delete` is, items cannot move into its folders from outside them. Backups first like bookmarks_update. Needs the browser's write access, like bookmarks_create."
    )]
    async fn bookmarks_move(
        &self,
        Parameters(args): Parameters<ToolArgs<MoveArgs>>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<MutationResult>>, ErrorData> {
        self.forward(
            &parts,
            "bookmarks_move",
            &[Capability::Write],
            &args.target,
            &args.args,
        )
        .await
    }

    #[tool(
        description = "Delete a bookmark or folder by ID and return it as it was. A folder that is not empty needs `recursive: true` (otherwise code not_empty, with its childCount). Roots and managed bookmarks cannot be deleted. Backups first like bookmarks_update, so the user can recover what was deleted; if the folder changed while the backup was saved, nothing is deleted (code conflict) and you should read it again. If the browser's `access.folderLimits.delete` is present, the item must be inside one of its folders. Needs the browser's delete access, which the user grants separately from write access."
    )]
    async fn bookmarks_delete(
        &self,
        Parameters(args): Parameters<ToolArgs<DeleteArgs>>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<MutationResult>>, ErrorData> {
        self.forward(
            &parts,
            "bookmarks_delete",
            &[Capability::Delete],
            &args.target,
            &args.args,
        )
        .await
    }

    #[tool(
        description = "Run up to 5,000 create, update, move, and delete operations in order, with one approval and one backup. Each operation takes the same fields as its single tool plus `op`; a create may declare `ref` (such as `$daily`) and later operations can use it as an `id` or `parentId`, for example to create a folder and fill it. Every operation is checked against the tree as the earlier ones leave it before anything changes, so a batch that cannot run changes nothing; that includes one with any operation outside the browser's `access.folderLimits`. `dryRun: true` returns the planned changes with paths and needs only read access. Otherwise it needs write access for creates, updates, and moves and delete access for deletes, and saves a backup first unless it only creates. Unless it is a dry run, a batch of more than 200 operations, or whose deletes remove more than 50 items, always asks the user to approve and confirm it, even in an unlock window. With `stopOnError` (default true) it stops at the first failure; the result lists each operation's status, the IDs refs were given, and the `backupId` to restore from; if the nodes would make the result too large, later outcomes leave them out, so read those again."
    )]
    async fn bookmarks_batch(
        &self,
        Parameters(args): Parameters<ToolArgs<BatchArgs>>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<Targeted<BatchResult>>, ErrorData> {
        self.forward(
            &parts,
            "bookmarks_batch",
            &batch_needs(&args.args),
            &args.target,
            &args.args,
        )
        .await
    }

    #[tool(
        description = "List the paired browsers your MCP token can use. `targetsLimited: true` means the user limited the token to certain browsers, so others may be paired but not listed. With `query`, returns ranked candidates and why each matched; it never picks one. If several match, ask the user which they mean. Bookmark tools need the exact `instanceId`."
    )]
    async fn surftap_list_targets(
        &self,
        Parameters(args): Parameters<ListTargetsArgs>,
        Extension(parts): Extension<Parts>,
    ) -> Result<Json<ListTargetsResult>, ErrorData> {
        let (_, grant) = self.caller(&parts, "surftap_list_targets")?;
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
            .filter(|target| grant.targets.allows(&target.instance_id))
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
            token_access: grant.access.into(),
            targets_limited: !grant.targets.is_all(),
            targets: ranked.into_iter().map(|(_, info)| info).collect(),
        }))
    }
}

impl McpServer {
    /// Runs `tool` in the browser `target`, if the token may use that browser
    /// and has the access the call `needs`, and checks the answer's shape.
    async fn forward<R: DeserializeOwned>(
        &self,
        parts: &Parts,
        tool: &str,
        needs: &[Capability],
        target: &str,
        args: impl Serialize,
    ) -> Result<Json<Targeted<R>>, ErrorData> {
        let (caller, grant) = self.caller(parts, tool)?;
        // Before the lookup, so the refusal does not tell whether the browser
        // is paired.
        if !grant.targets.allows(target) {
            return Err(target_refused(
                caller,
                target,
                "Nothing was sent to a browser",
            ));
        }
        if let Some(missing) = needs.iter().find(|&&needed| !grant.access.allows(needed)) {
            return Err(access_refused(caller, *missing));
        }
        let target = self.hub.extension(target).ok_or_else(|| {
            ErrorData::invalid_params(
                format!(
                    "no paired browser has instanceId {target:?}; call surftap_list_targets for exact IDs"
                ),
                Some(json!({ "code": "unknown_target" })),
            )
        })?;
        let args = serde_json::to_value(args).expect("tool arguments always serialize");
        let slug = target.slug();
        let outcome = self
            .hub
            .call(&target.instance_id, tool, &caller.name, &caller.id(), args)
            .await
            .map_err(|err| call_error(&slug, err))?;
        let result = match outcome {
            CallOutcome::Done(result) => result,
            CallOutcome::Pending(id) => self.await_decision(&id, &caller.id(), &slug).await?,
        };
        let result: R = serde_json::from_value(result).map_err(|err| invalid_result(&slug, err))?;
        Ok(Json(Targeted {
            slug: target.slug(),
            instance_id: target.instance_id,
            display_name: target.display_name,
            result,
        }))
    }

    /// Holds up to `APPROVAL_HOLD` for the user's decision on request `id`.
    async fn await_decision(
        &self,
        id: &str,
        caller: &str,
        slug: &str,
    ) -> Result<serde_json::Value, ErrorData> {
        match self
            .hub
            .approvals
            .wait(id, caller, self.hub.approval_hold())
            .await
        {
            Waited::Done(result) => result.map_err(|err| call_error(slug, err)),
            Waited::Pending { expires_at } => Err(ErrorData::invalid_request(
                format!(
                    "{slug} is waiting for the user to approve this request, or for it to finish running once approved. If the user has not approved it yet, ask them to from the SurfTap icon in that browser's toolbar. Either way, call surftap_await_approval with requestId {id:?} to keep waiting. Unless approved, the request expires at {expires_at}."
                ),
                Some(
                    json!({ "code": "approval_pending", "requestId": id, "expiresAt": expires_at }),
                ),
            )),
            Waited::Unknown => Err(unknown_request(id)),
        }
    }

    /// The calling token and what it may do, looked up again here because the
    /// request body (and so the call) may arrive after either changed.
    fn caller<'a>(
        &self,
        parts: &'a Parts,
        tool: &str,
    ) -> Result<(&'a Authenticated, Grant), ErrorData> {
        let caller = parts
            .extensions
            .get::<Authenticated>()
            .and_then(|caller| Some((caller, self.hub.token_grant(caller)?)))
            .ok_or_else(|| ErrorData::invalid_request("MCP token revoked", None))?;
        tracing::info!(token = %caller.0.name, tool, "MCP call");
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
        let status = online
            .then(|| self.hub.status(&target.instance_id))
            .flatten();
        TargetInfo {
            access: status.as_ref().map(|s| s.access.clone()),
            pending_approvals: status.map(|s| s.pending_approvals),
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

/// The access a batch needs, as the extension decides it.
fn batch_needs(args: &BatchArgs) -> Vec<Capability> {
    if args.dry_run == Some(true) {
        return vec![Capability::Read];
    }
    let deletes = |op: &BatchOp| matches!(op, BatchOp::Delete { .. });
    let mut needs = Vec::new();
    if args.operations.iter().any(|op| !deletes(op)) {
        needs.push(Capability::Write);
    }
    if args.operations.iter().any(deletes) {
        needs.push(Capability::Delete);
    }
    needs
}

fn access_refused(caller: &Authenticated, missing: Capability) -> ErrorData {
    let (name, missing) = (&caller.name, capability_name(missing));
    tracing::info!(token = %name, missing, "MCP call refused: token lacks access");
    ErrorData::invalid_request(
        format!(
            "the MCP token {name} does not have {missing} access, so nothing was sent to the browser. The user can grant it on the Tokens page of the hub's admin UI or with `surftap tokens access`"
        ),
        Some(json!({ "code": "token_access", "missing": missing })),
    )
}

fn target_refused(caller: &Authenticated, target: &str, effect: &str) -> ErrorData {
    let name = &caller.name;
    tracing::info!(token = %name, "MCP call refused: token is limited to other browsers");
    ErrorData::invalid_request(
        format!(
            "the MCP token {name} is limited to certain browsers, and {target:?} is not one of them. {effect}. surftap_list_targets shows the browsers it can use. The user can change them on the Tokens page of the hub's admin UI or with `surftap tokens targets`"
        ),
        Some(json!({ "code": "token_target" })),
    )
}

fn invalid_result(slug: &str, err: impl std::fmt::Display) -> ErrorData {
    ErrorData::internal_error(
        format!("{slug} returned a malformed result: {err}"),
        Some(json!({ "code": "invalid_result" })),
    )
}

/// Checks an awaited result against its tool's result type, as `forward`
/// does for answers within the hold.
fn checked_result(tool: &str, result: serde_json::Value) -> Result<serde_json::Value, String> {
    fn via<R: DeserializeOwned + Serialize>(
        result: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let typed: R = serde_json::from_value(result).map_err(|err| err.to_string())?;
        Ok(serde_json::to_value(typed).expect("results always serialize"))
    }
    match tool {
        "surftap_get_capabilities" => via::<Capabilities>(result),
        "bookmarks_get_tree" | "bookmarks_get_children" | "bookmarks_get" => {
            via::<NodesResult>(result)
        }
        "bookmarks_search" => via::<SearchResult>(result),
        "bookmarks_backup" => via::<BackupResult>(result),
        "bookmarks_create" | "bookmarks_update" | "bookmarks_move" | "bookmarks_delete" => {
            via::<MutationResult>(result)
        }
        "bookmarks_batch" => via::<BatchResult>(result),
        _ => Err(format!("no result type for {tool}")),
    }
}

fn unknown_request(id: &str) -> ErrorData {
    ErrorData::invalid_params(
        format!(
            "no approval request {id:?} for this token; it expired, belongs to another token, or the hub restarted"
        ),
        Some(json!({ "code": "unknown_request" })),
    )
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
        CallError::Busy => ErrorData::internal_error(
            format!(
                "{slug} already has {} calls in progress; retry once some finish or their approvals are answered",
                crate::ws::MAX_IN_FLIGHT
            ),
            Some(json!({ "code": "target_busy" })),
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
