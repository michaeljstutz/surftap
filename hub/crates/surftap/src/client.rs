//! CLI side of the admin API: `surftap pair`, `surftap targets`,
//! `surftap tokens`, `surftap backups`, and `surftap admin`.

use std::io::{self, BufRead, Write};
use std::path::Path;
use std::time::Duration;

use data_encoding::BASE64URL_NOPAD;
use reqwest::{Method, StatusCode};

use crate::activity::ActivityEntry;
use crate::admin::{
    LoginLink, PairingRequest, PairingStatus, StartedPairing, TargetSummary, TargetUpdate,
};
use crate::backups::{BackupSummary, StoredBackup};
use crate::diff::{self, BackupDiff};
use crate::restore::RestorePlan;
#[cfg(unix)]
use crate::store::admin_socket;
use crate::store::{open_data_dir, read_admin_key};
use crate::tokens::{CreatedToken, TokenAccess, TokenSummary, TokenTargets, valid_token_name};
use surftap_protocol::{BatchOp, BatchResult, BatchStatus};

const POLL_INTERVAL: Duration = Duration::from_millis(500);

type Error = Box<dyn std::error::Error + Send + Sync>;

pub struct AdminClient {
    base: String,
    /// The admin socket's path, for error messages.
    socket: String,
    bearer: String,
    http: reqwest::Client,
}

impl AdminClient {
    /// Reads the admin key from the hub's data dir and talks to the hub over
    /// the data dir's admin socket; the CLI must run as the hub's user on the
    /// hub's host (or inside its container).
    pub fn from_data_dir(data_dir: &Path) -> Result<Self, Error> {
        let data_dir = open_data_dir(data_dir)
            .map_err(|err| format!("cannot open data dir {}: {err}", data_dir.display()))?;
        let key = read_admin_key(&data_dir).map_err(|err| {
            format!("cannot read the admin key (has the hub started with this data dir?): {err}")
        })?;
        Self::over_socket(&data_dir, &key)
    }

    #[cfg(unix)]
    fn over_socket(data_dir: &Path, key: &[u8; 32]) -> Result<Self, Error> {
        let socket = admin_socket(data_dir).map_err(|err| {
            format!(
                "cannot use the hub's admin socket (is the hub running with this data dir?): {err}"
            )
        })?;
        Ok(Self {
            base: "http://localhost/admin/api".to_owned(),
            socket: socket.display().to_string(),
            bearer: format!("Bearer {}", BASE64URL_NOPAD.encode(key)),
            http: reqwest::Client::builder()
                .unix_socket(socket)
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }

    #[cfg(not(unix))]
    fn over_socket(_data_dir: &Path, _key: &[u8; 32]) -> Result<Self, Error> {
        Err("the admin commands need a Unix socket, so they run only on Linux and macOS".into())
    }

    async fn call(&self, method: Method, path: &str) -> Result<reqwest::Response, Error> {
        self.send(
            self.http
                .request(method, format!("{}{path}", self.base))
                .header(reqwest::header::AUTHORIZATION, &self.bearer),
        )
        .await
    }

    async fn call_json(
        &self,
        method: Method,
        path: &str,
        body: &impl serde::Serialize,
    ) -> Result<reqwest::Response, Error> {
        self.send(
            self.http
                .request(method, format!("{}{path}", self.base))
                .header(reqwest::header::AUTHORIZATION, &self.bearer)
                .json(body),
        )
        .await
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response, Error> {
        request
            .send()
            .await
            .map_err(|err| format!("cannot reach the hub at {}: {err}", self.socket).into())
    }

    async fn json<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
    ) -> Result<T, Error> {
        let response = self.call(method, path).await?;
        if !response.status().is_success() {
            return Err(http_error(response).await);
        }
        Ok(response.json().await?)
    }
}

pub(crate) fn is_loopback(url: &reqwest::Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    host == "localhost"
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

async fn http_error(response: reqwest::Response) -> Error {
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    format!("hub returned {status}: {}", shown(&body)).into()
}

/// Opens a pairing session, prints the pairing string, and asks the operator
/// to approve the request once the extension's code arrives.
pub async fn pair(
    client: &AdminClient,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<String, Error> {
    let started: StartedPairing = client.json(Method::POST, "/pairing").await?;
    writeln!(
        out,
        "Paste this into the SurfTap extension within {} seconds:\n\n  {}\n\nWaiting for the extension...",
        started.expires_in_secs, started.pairing_string
    )?;
    let status_path = format!("/pairing/{}", started.session);
    let mut decided = false;
    loop {
        match client.json(Method::GET, &status_path).await? {
            PairingStatus::Waiting { .. } => {}
            PairingStatus::Pending { request } if !decided => {
                let approve = confirm(&request, input, out)?;
                let path = format!(
                    "{status_path}/{}",
                    if approve { "approve" } else { "reject" }
                );
                let response = client.call(Method::POST, &path).await?;
                if response.status() == StatusCode::CONFLICT {
                    return Err("pairing session was replaced or the request ended".into());
                }
                if !response.status().is_success() {
                    return Err(http_error(response).await);
                }
                decided = true;
            }
            PairingStatus::Pending { .. } => {}
            PairingStatus::Approved { target_key } => {
                writeln!(out, "Paired {target_key}.")?;
                return Ok(target_key);
            }
            PairingStatus::Rejected => return Err("pairing rejected".into()),
            PairingStatus::Expired => return Err("pairing expired".into()),
            PairingStatus::Burned => {
                return Err("pairing failed too many times; start again".into());
            }
            PairingStatus::Cancelled => return Err("the extension cancelled pairing".into()),
            PairingStatus::Failed => return Err("the hub could not save the pairing".into()),
            PairingStatus::Superseded => {
                return Err("pairing session was replaced by a newer one".into());
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

fn confirm(
    request: &PairingRequest,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> io::Result<bool> {
    writeln!(out, "\nPairing request from {}", request.instance_id)?;
    writeln!(out, "  machine:  {}", request.machine)?;
    writeln!(
        out,
        "  browser:  {}{}",
        request.browser,
        request
            .browser_version
            .as_deref()
            .map(|v| format!(" {v}"))
            .unwrap_or_default()
    )?;
    writeln!(out, "  profile:  {}", request.profile)?;
    if let Some(alias) = &request.alias {
        match &request.alias_taken_by {
            Some(owner) => writeln!(
                out,
                "  alias:    {alias} (already names {owner}; it will not be added)"
            )?,
            None => writeln!(out, "  alias:    {alias}")?,
        }
    }
    if let Some(os) = &request.os {
        writeln!(out, "  os:       {os}")?;
    }
    writeln!(out, "  version:  {}", request.extension_version)?;
    if let Some(replaced) = &request.replaces {
        writeln!(
            out,
            "  replaces: {} ({}), which will be revoked",
            replaced.instance_id, replaced.slug
        )?;
    }
    write!(
        out,
        "\nConfirmation code: {}\nApprove if the extension shows the same code [y/N]: ",
        request.code
    )?;
    out.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes" | "YES" | "Yes"))
}

pub async fn list_targets(client: &AdminClient, out: &mut impl Write) -> Result<(), Error> {
    let targets: Vec<TargetSummary> = client.json(Method::GET, "/targets").await?;
    if targets.is_empty() {
        writeln!(out, "No paired targets. Run `surftap pair` to add one.")?;
    }
    for target in targets {
        write!(
            out,
            "{}  {:<7}  {}",
            target.instance_id,
            if target.online { "online" } else { "offline" },
            target.slug
        )?;
        if target.display_name != target.slug {
            write!(out, "  name: {}", target.display_name)?;
        }
        if !target.aliases.is_empty() {
            write!(out, "  aliases: {}", target.aliases.join(", "))?;
        }
        writeln!(out)?;
    }
    Ok(())
}

pub async fn revoke_target(
    client: &AdminClient,
    instance_id: &str,
    out: &mut impl Write,
) -> Result<(), Error> {
    check_instance_id(instance_id)?;
    let response = client
        .call(Method::DELETE, &format!("/targets/{instance_id}"))
        .await?;
    match response.status() {
        StatusCode::NO_CONTENT => {
            writeln!(out, "Revoked {instance_id}.")?;
            Ok(())
        }
        StatusCode::NOT_FOUND => Err(format!("no paired target {instance_id}").into()),
        _ => Err(http_error(response).await),
    }
}

/// Sets the name a target is shown under.
pub async fn rename_target(
    client: &AdminClient,
    instance_id: &str,
    display_name: &str,
    out: &mut impl Write,
) -> Result<(), Error> {
    let update = TargetUpdate {
        display_name: Some(display_name.to_owned()),
        aliases: None,
    };
    update_target(client, instance_id, &update).await?;
    writeln!(out, "Renamed {instance_id} to {display_name}.")?;
    Ok(())
}

/// Replaces a target's aliases; no aliases clears them.
pub async fn set_aliases(
    client: &AdminClient,
    instance_id: &str,
    aliases: &[String],
    out: &mut impl Write,
) -> Result<(), Error> {
    let update = TargetUpdate {
        display_name: None,
        aliases: Some(aliases.to_vec()),
    };
    update_target(client, instance_id, &update).await?;
    if aliases.is_empty() {
        writeln!(out, "Cleared the aliases of {instance_id}.")?;
    } else {
        writeln!(out, "Aliases of {instance_id}: {}.", aliases.join(", "))?;
    }
    Ok(())
}

async fn update_target(
    client: &AdminClient,
    instance_id: &str,
    update: &TargetUpdate,
) -> Result<(), Error> {
    check_instance_id(instance_id)?;
    let response = client
        .call_json(Method::PATCH, &format!("/targets/{instance_id}"), update)
        .await?;
    match response.status() {
        StatusCode::NO_CONTENT => Ok(()),
        StatusCode::NOT_FOUND => Err(format!("no paired target {instance_id}").into()),
        StatusCode::BAD_REQUEST => {
            let reason = response.text().await.unwrap_or_default();
            Err(shown(&reason).into())
        }
        _ => Err(http_error(response).await),
    }
}

fn check_instance_id(instance_id: &str) -> Result<(), Error> {
    if instance_id.is_empty()
        || !instance_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(format!("not an instance ID: {}", shown(instance_id)).into());
    }
    Ok(())
}

/// Prints the most recent `limit` calls to browsers, newest first.
pub async fn list_activity(
    client: &AdminClient,
    limit: usize,
    out: &mut impl Write,
) -> Result<(), Error> {
    let entries: Vec<ActivityEntry> = client
        .json(Method::GET, &format!("/activity?limit={limit}"))
        .await?;
    if entries.is_empty() {
        writeln!(out, "No calls to browsers recorded yet.")?;
    }
    let now = crate::activity::now_ms();
    for entry in entries {
        write!(
            out,
            "{}  {:<10}  {}  {}  {}",
            unix_time(entry.at / 1000),
            shown(entry.status(now)),
            shown(&entry.caller),
            shown(&entry.target),
            shown(&entry.tool)
        )?;
        let details = entry.details();
        if !details.is_empty() {
            write!(out, "  ({details})")?;
        }
        writeln!(out)?;
    }
    Ok(())
}

/// Prints a one-time link that signs a browser in to the admin web UI.
pub async fn admin_link(client: &AdminClient, out: &mut impl Write) -> Result<String, Error> {
    let link: LoginLink = client.json(Method::POST, "/login-links").await?;
    writeln!(
        out,
        "Open this link within {} seconds to sign in to the admin UI (it works once):\n\n  {}",
        link.expires_in_secs, link.url
    )?;
    let url = reqwest::Url::parse(&link.url)?;
    if url.scheme() == "http" && !is_loopback(&url) {
        writeln!(
            out,
            "\nWarning: this link uses plain HTTP to a non-loopback host, so the session \
             cookie can be read on the network. Serve the hub behind TLS and set \
             SURFTAP_PUBLIC_URL to a wss:// URL."
        )?;
    }
    Ok(link.url)
}

/// Signs out every admin web UI session and voids unused login links.
pub async fn logout_all(client: &AdminClient, out: &mut impl Write) -> Result<(), Error> {
    let response = client.call(Method::DELETE, "/sessions").await?;
    if !response.status().is_success() {
        return Err(http_error(response).await);
    }
    writeln!(out, "Signed out all admin UI sessions.")?;
    Ok(())
}

/// Creates a named MCP token and prints it once.
pub async fn create_token(
    client: &AdminClient,
    name: &str,
    access: &TokenAccess,
    targets: &TokenTargets,
    out: &mut impl Write,
) -> Result<(), Error> {
    if !valid_token_name(name) {
        return Err(format!(
            "invalid token name {name:?}: use letters, digits, `.`, `_`, or `-`, starting with a letter or digit"
        )
        .into());
    }
    let query = url_component(&targets.to_string());
    let response = client
        .call(
            Method::POST,
            &format!("/tokens/{name}?access={access}&targets={query}"),
        )
        .await?;
    match response.status() {
        StatusCode::CREATED => {
            let created: CreatedToken = response.json().await?;
            // A hub from before browser limits ignores `targets`.
            if created.targets != *targets {
                revoke_token(client, name, &mut io::sink()).await?;
                return Err(
                    "the running hub is older than this command and cannot limit a token to browsers, so the token was revoked; restart the hub and try again"
                        .into(),
                );
            }
            writeln!(
                out,
                "Created MCP token {} with access {} to {}. Copy it now; it is not shown again:\n\n  {}",
                created.name,
                created.access,
                reach(&created.targets),
                created.token
            )?;
            Ok(())
        }
        StatusCode::CONFLICT => Err(format!("a token named {name} already exists").into()),
        _ => Err(http_error(response).await),
    }
}

/// The browsers `targets` allows, for a sentence.
fn reach(targets: &TokenTargets) -> String {
    match targets.limit() {
        None => "every browser".to_owned(),
        Some(_) => format!("only {targets}"),
    }
}

/// Prints each token, and under a limited one the browsers it may use.
pub async fn list_tokens(client: &AdminClient, out: &mut impl Write) -> Result<(), Error> {
    let tokens: Vec<TokenSummary> = client.json(Method::GET, "/tokens").await?;
    if tokens.is_empty() {
        writeln!(
            out,
            "No MCP tokens. Run `surftap tokens create <name>` to add one."
        )?;
    }
    let paired: Vec<TargetSummary> = if tokens.iter().all(|t| t.targets.is_all()) {
        Vec::new()
    } else {
        client.json(Method::GET, "/targets").await?
    };
    for token in tokens {
        let last_used = token.last_used_at.map_or_else(
            || "never used".to_owned(),
            |t| format!("last used {}", unix_time(t)),
        );
        writeln!(
            out,
            "{}  {}  created {}  {last_used}",
            token.name,
            token.access,
            unix_time(token.created_at)
        )?;
        let Some(ids) = token.targets.limit() else {
            continue;
        };
        if ids.is_empty() {
            writeln!(out, "  no browsers")?;
        }
        for id in ids {
            let slug = paired
                .iter()
                .find(|target| target.instance_id == *id)
                .map_or("no longer paired", |target| &target.slug);
            writeln!(out, "  only {}  {}", shown(id), shown(slug))?;
        }
    }
    Ok(())
}

pub async fn list_backups(
    client: &AdminClient,
    target: Option<&str>,
    out: &mut impl Write,
) -> Result<(), Error> {
    let path = match target {
        Some(target) => format!("/backups?target={}", url_component(target)),
        None => "/backups".to_owned(),
    };
    let backups: Vec<BackupSummary> = client.json(Method::GET, &path).await?;
    if backups.is_empty() {
        writeln!(out, "No backups.")?;
    }
    for s in backups {
        let note = s.note.map(|note| format!("  {note:?}")).unwrap_or_default();
        writeln!(
            out,
            "{}  {}  {}  {}  {} folders, {} bookmarks{note}",
            s.backup_id,
            s.instance_id,
            unix_time(s.taken_at / 1000),
            s.tool,
            s.folder_count,
            s.bookmark_count,
        )?;
    }
    Ok(())
}

/// Prints a backup's full JSON, nodes included.
pub async fn show_backup(
    client: &AdminClient,
    id: &str,
    out: &mut impl Write,
) -> Result<(), Error> {
    let response = client
        .call(Method::GET, &format!("/backups/{}", url_component(id)))
        .await?;
    match response.status() {
        StatusCode::OK => {
            let backup: StoredBackup = response.json().await?;
            serde_json::to_writer_pretty(&mut *out, &backup)?;
            writeln!(out)?;
            Ok(())
        }
        StatusCode::NOT_FOUND => Err(format!("no backup {id}").into()),
        _ => Err(http_error(response).await),
    }
}

async fn backup(client: &AdminClient, id: &str) -> Result<StoredBackup, Error> {
    let response = client
        .call(Method::GET, &format!("/backups/{}", url_component(id)))
        .await?;
    match response.status() {
        StatusCode::OK => Ok(response.json().await?),
        StatusCode::NOT_FOUND => Err(format!("no backup {id}").into()),
        _ => Err(http_error(response).await),
    }
}

/// Prints a backup as a Netscape bookmark file, which browsers import.
pub async fn export_backup(
    client: &AdminClient,
    id: &str,
    out: &mut impl Write,
) -> Result<(), Error> {
    let response = client
        .call(
            Method::GET,
            &format!("/backups/{}/export", url_component(id)),
        )
        .await?;
    match response.status() {
        StatusCode::OK => {
            out.write_all(&response.bytes().await?)?;
            Ok(())
        }
        StatusCode::NOT_FOUND => Err(format!("no backup {id}").into()),
        _ => Err(http_error(response).await),
    }
}

/// Prints what changed from backup `from` to `to`. Without `to`, the
/// browser `from` came from first saves a backup of its bookmarks now,
/// which it may ask the user to approve; `from` is read first, since saving
/// the new one may remove it under retention.
pub async fn diff_backups(
    client: &AdminClient,
    from: &str,
    to: Option<&str>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<(), Error> {
    let Some(to) = to else {
        let before = backup(client, from).await?;
        let instance_id = &before.summary.instance_id;
        writeln!(
            err,
            "Asking {instance_id} for its bookmarks now; approve the request in that browser if it asks."
        )?;
        let taken: surftap_protocol::BackupResult = client
            .json(
                Method::POST,
                &format!("/targets/{}/backup", url_component(instance_id)),
            )
            .await?;
        let now = backup(client, &taken.backup_id).await?;
        if now.summary.instance_id != before.summary.instance_id {
            return Err(format!("{instance_id} answered with a backup of another browser").into());
        }
        write_diff(&diff::diff(&before, &now), out)?;
        return Ok(());
    };
    let response = client
        .call(
            Method::GET,
            &format!(
                "/backups/{}/diff/{}",
                url_component(from),
                url_component(to)
            ),
        )
        .await?;
    if !response.status().is_success() {
        return Err(http_error(response).await);
    }
    let diff: BackupDiff = response.json().await?;
    write_diff(&diff, out)?;
    Ok(())
}

/// Restores backup `id`: the hub compares it with the browser's bookmarks
/// now (which the browser may ask the user to approve), this prints the
/// plan, and after `yes` or a typed "y" the hub sends it as one batch for
/// the browser to approve.
pub async fn restore_backup(
    client: &AdminClient,
    id: &str,
    yes: bool,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<(), Error> {
    writeln!(
        out,
        "Asking the browser for its bookmarks now; approve the request in that browser if it asks."
    )?;
    let response = client
        .call(
            Method::POST,
            &format!("/backups/{}/restore", url_component(id)),
        )
        .await?;
    let plan: RestorePlan = match response.status() {
        StatusCode::OK => response.json().await?,
        StatusCode::NOT_FOUND => return Err(format!("no backup {id}").into()),
        _ => return Err(http_error(response).await),
    };
    write_plan(&plan, out)?;
    if plan.steps.is_empty() {
        writeln!(out, "Nothing to restore.")?;
        return Ok(());
    }
    if !yes {
        write!(out, "Apply these {} changes? [y/N] ", plan.steps.len())?;
        out.flush()?;
        let mut answer = String::new();
        input.read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            writeln!(out, "Nothing changed.")?;
            return Ok(());
        }
    }
    writeln!(
        out,
        "Sending the restore to {}; approve it in that browser.",
        plan.instance_id
    )?;
    let result: BatchResult = client
        .json(
            Method::POST,
            &format!("/restores/{}", url_component(&plan.plan_id)),
        )
        .await?;
    let applied = result
        .operations
        .iter()
        .filter(|o| o.status == BatchStatus::Applied)
        .count();
    writeln!(out, "Applied {applied} of {} changes.", plan.steps.len())?;
    for failed in result
        .operations
        .iter()
        .filter(|o| o.status == BatchStatus::Failed)
    {
        if let (Some(step), Some(error)) = (plan.steps.get(failed.index as usize), &failed.error) {
            writeln!(
                out,
                "Failed at {}: {}",
                shown(&step.path),
                shown(&error.message)
            )?;
        }
    }
    if let Some(backup_id) = result.backup_id {
        writeln!(
            out,
            "The bookmarks before the restore are in backup {}.",
            shown(&backup_id)
        )?;
    }
    if !result.complete {
        return Err("the restore did not finish; see above for what was applied".into());
    }
    Ok(())
}

fn write_plan(plan: &RestorePlan, out: &mut impl Write) -> io::Result<()> {
    writeln!(
        out,
        "Restoring {} over the bookmarks now ({}):",
        plan.backup_id, plan.basis_id
    )?;
    for step in &plan.steps {
        let path = shown(&step.path);
        let now = step.now_path.as_deref().map(shown).unwrap_or_default();
        match &step.op {
            BatchOp::Create { url: Some(url), .. } => {
                writeln!(out, "  create  {path}  {}", shown(url))?;
            }
            BatchOp::Create { .. } => writeln!(out, "  create  {path}  (folder)")?,
            BatchOp::Move { .. } => writeln!(out, "  move    {now} -> {path}")?,
            BatchOp::Update { title, url, .. } => {
                let mut parts = Vec::new();
                if let Some(title) = title {
                    parts.push(format!("title {title:?}"));
                }
                if let Some(url) = url {
                    parts.push(format!("url {}", shown(url)));
                }
                writeln!(out, "  update  {now}  {}", parts.join("; "))?;
            }
            BatchOp::Delete { .. } => writeln!(out, "  delete  {now}")?,
        }
    }
    for skipped in &plan.skipped {
        writeln!(
            out,
            "  skip    {}  ({})",
            shown(&skipped.path),
            skipped.reason
        )?;
    }
    if plan.kept > 0 {
        writeln!(out, "Keeping {} items added since the backup.", plan.kept)?;
    }
    Ok(())
}

/// Bookmark text with control characters escaped, so a title cannot move
/// the cursor or forge lines in the terminal.
fn shown(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            let escaped: Vec<char> = if c.is_control() {
                c.escape_default().collect()
            } else {
                vec![c]
            };
            escaped
        })
        .collect()
}

fn write_diff(diff: &BackupDiff, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "From {} to {}", diff.from, diff.to)?;
    if diff.removed.is_empty()
        && diff.added.is_empty()
        && diff.moved.is_empty()
        && diff.changed.is_empty()
    {
        return writeln!(out, "No changes.");
    }
    for (heading, items) in [("Removed", &diff.removed), ("Added", &diff.added)] {
        if items.is_empty() {
            continue;
        }
        writeln!(out, "{heading} ({}):", items.len())?;
        for item in items {
            let detail = match (&item.url, item.inside) {
                (Some(url), _) => format!("  {}", shown(url)),
                (None, 0) => String::new(),
                (None, n) => format!("  ({n} inside)"),
            };
            writeln!(out, "  {}{detail}", shown(&item.path))?;
        }
    }
    if !diff.moved.is_empty() {
        writeln!(out, "Moved ({}):", diff.moved.len())?;
        for moved in &diff.moved {
            writeln!(
                out,
                "  {} -> {}",
                shown(&moved.from_path),
                shown(&moved.to_path)
            )?;
        }
    }
    if !diff.changed.is_empty() {
        writeln!(out, "Changed ({}):", diff.changed.len())?;
        for changed in &diff.changed {
            let mut parts = Vec::new();
            if let Some(title) = &changed.title {
                parts.push(format!("title {:?} -> {:?}", title.from, title.to));
            }
            if let Some(url) = &changed.url {
                parts.push(format!("url {} -> {}", shown(&url.from), shown(&url.to)));
            }
            writeln!(out, "  {}  {}", shown(&changed.path), parts.join("; "))?;
        }
    }
    Ok(())
}

/// Percent-encodes everything but unreserved characters.
fn url_component(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub async fn set_token_access(
    client: &AdminClient,
    name: &str,
    access: &TokenAccess,
    out: &mut impl Write,
) -> Result<(), Error> {
    if !valid_token_name(name) {
        return Err(format!("no MCP token named {name:?}").into());
    }
    let response = client
        .call(Method::PUT, &format!("/tokens/{name}?access={access}"))
        .await?;
    match response.status() {
        StatusCode::NO_CONTENT => {
            writeln!(out, "MCP token {name} now has access {access}.")?;
            Ok(())
        }
        StatusCode::NOT_FOUND => Err(format!("no MCP token named {name}").into()),
        _ => Err(http_error(response).await),
    }
}

pub async fn set_token_targets(
    client: &AdminClient,
    name: &str,
    targets: &TokenTargets,
    out: &mut impl Write,
) -> Result<(), Error> {
    if !valid_token_name(name) {
        return Err(format!("no MCP token named {name:?}").into());
    }
    let query = url_component(&targets.to_string());
    let response = client
        .call(Method::PUT, &format!("/tokens/{name}?targets={query}"))
        .await?;
    match response.status() {
        StatusCode::NO_CONTENT => {
            writeln!(out, "MCP token {name} can now use {}.", reach(targets))?;
            Ok(())
        }
        StatusCode::NOT_FOUND => Err(format!("no MCP token named {name}").into()),
        _ => Err(http_error(response).await),
    }
}

pub async fn revoke_token(
    client: &AdminClient,
    name: &str,
    out: &mut impl Write,
) -> Result<(), Error> {
    if !valid_token_name(name) {
        return Err(format!("no MCP token named {name:?}").into());
    }
    let response = client
        .call(Method::DELETE, &format!("/tokens/{name}"))
        .await?;
    match response.status() {
        StatusCode::NO_CONTENT => {
            writeln!(out, "Revoked MCP token {name}.")?;
            Ok(())
        }
        StatusCode::NOT_FOUND => Err(format!("no MCP token named {name}").into()),
        _ => Err(http_error(response).await),
    }
}

/// Unix seconds as UTC `YYYY-MM-DD HH:MM`.
pub(crate) fn unix_time(secs: u64) -> String {
    let days = secs / 86_400;
    let (hour, minute) = (secs % 86_400 / 3600, secs % 3600 / 60);
    // Civil-from-days (Howard Hinnant), valid for dates after 1970.
    let z = days as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

#[cfg(test)]
mod tests {
    use super::unix_time;

    #[test]
    fn diff_output_escapes_control_characters() {
        use crate::diff::{BackupDiff, Change, Changed, DiffItem, Moved};
        use surftap_protocol::BookmarkKind;
        let evil = "/bar/A\u{1b}[2J\rB\nRemoved (9):";
        let diff = BackupDiff {
            from: "bak_a".into(),
            to: "bak_b".into(),
            removed: vec![DiffItem {
                id: "5".into(),
                kind: BookmarkKind::Bookmark,
                title: "A".into(),
                url: Some("https://a/\u{1b}]8;;x".into()),
                path: evil.into(),
                inside: 0,
            }],
            added: Vec::new(),
            moved: vec![Moved {
                id: "6".into(),
                kind: BookmarkKind::Bookmark,
                title: "B".into(),
                from_path: evil.into(),
                to_path: "/other/B".into(),
            }],
            changed: vec![Changed {
                id: "7".into(),
                kind: BookmarkKind::Bookmark,
                path: evil.into(),
                title: Some(Change {
                    from: "a\n".into(),
                    to: "b".into(),
                }),
                url: None,
            }],
        };
        let mut out = Vec::new();
        super::write_diff(&diff, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains(['\u{1b}', '\r']), "{text:?}");
        // One line per heading and item, no forged ones.
        assert_eq!(text.lines().count(), 7, "{text}");
        assert!(
            text.contains("/bar/A\\u{1b}[2J\\rB\\nRemoved (9):"),
            "{text}"
        );
    }

    #[test]
    fn unix_time_formats_utc() {
        assert_eq!(unix_time(0), "1970-01-01 00:00 UTC");
        assert_eq!(unix_time(951_782_400), "2000-02-29 00:00 UTC");
        assert_eq!(unix_time(1_798_243_260), "2026-12-26 00:01 UTC");
    }
}
