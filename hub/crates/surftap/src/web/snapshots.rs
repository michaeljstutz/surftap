//! Snapshot pages: list, show, compare, export, and restore. Bookmark titles
//! and URLs are the browser's data: always escaped, and URLs are shown as
//! text, never as links.

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use surftap_protocol::{BatchOp, BatchStatus, BookmarkKind, BookmarkNode};

use super::{Section, ago, esc, page_with_action};
use crate::admin::{self, Failure};
use crate::client::unix_time;
use crate::diff::{self, DiffItem, SnapshotDiff};
use crate::snapshots::SnapshotSummary;
use crate::{Hub, restore};

const BROWSER_WAIT: &str = "Waiting for the browser. Approve the request there if it asks.";

fn failed(title: &str, failure: Failure, back: &str) -> Response {
    let body = format!("<p>{}</p>{back}", esc(&failure.message));
    (failure.status, page(title, &body)).into_response()
}

fn page(title: &str, body: &str) -> Html<String> {
    page_with_action(Section::Snapshots, title, "", body)
}

fn back_to(href: &str, label: &str) -> String {
    format!("<p><a href=\"{}\">{}</a></p>", esc(href), esc(label))
}

fn list_href(instance_id: &str) -> String {
    format!("/admin/snapshots?target={}", esc(instance_id))
}

fn snapshot_href(id: &str) -> String {
    format!("/admin/snapshots/{}", esc(id))
}

/// The browser's display name, or its instance ID once it is unpaired.
fn browser_name(hub: &Hub, instance_id: &str) -> String {
    hub.extension(instance_id)
        .map_or_else(|| instance_id.to_owned(), |e| e.display_name)
}

fn taken(summary: &SnapshotSummary) -> String {
    format!(
        "{} ({})",
        unix_time(summary.taken_at / 1000),
        ago(UNIX_EPOCH + Duration::from_millis(summary.taken_at))
    )
}

#[derive(Deserialize)]
pub(super) struct ListQuery {
    target: Option<String>,
}

pub(super) async fn list(State(hub): State<Arc<Hub>>, Query(query): Query<ListQuery>) -> Response {
    let back = match &query.target {
        Some(_) => back_to("/admin/snapshots", "All snapshots"),
        None => String::new(),
    };
    let list = match admin::list_snapshots(&hub, query.target.clone()).await {
        Ok(list) => list,
        Err(failure) => return failed("Snapshots", failure, &back),
    };
    let mut body = String::new();
    let mut action = String::new();
    let title = match &query.target {
        Some(target) => {
            if hub.extension(target).is_some() {
                action = format!(
                    "<form method=\"post\" action=\"/admin/targets/{}/snapshot\" data-wait=\"{BROWSER_WAIT}\">\
                     <button class=\"primary\">Take a snapshot now</button></form>",
                    esc(target)
                );
            }
            format!("Snapshots of {}", browser_name(&hub, target))
        }
        None => "Snapshots".to_owned(),
    };
    if list.is_empty() {
        body.push_str("<p class=\"empty\">No snapshots.</p>");
    } else {
        body.push_str("<div class=\"scroll\"><table><thead><tr><th>Taken</th>");
        if query.target.is_none() {
            body.push_str("<th>Browser</th>");
        }
        body.push_str(
            "<th>By</th><th>Note</th><th>Folders</th><th>Bookmarks</th></tr></thead><tbody>",
        );
        for s in &list {
            body.push_str(&format!(
                "<tr><td><a href=\"{}\">{}</a></td>",
                snapshot_href(&s.snapshot_id),
                esc(&taken(s))
            ));
            if query.target.is_none() {
                body.push_str(&format!(
                    "<td>{}</td>",
                    esc(&browser_name(&hub, &s.instance_id))
                ));
            }
            body.push_str(&format!(
                "<td><code>{}</code></td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(&s.tool),
                esc(s.note.as_deref().unwrap_or_default()),
                s.folder_count,
                s.bookmark_count
            ));
        }
        body.push_str("</tbody></table></div>");
    }
    body.push_str(&back);
    page_with_action(Section::Snapshots, &title, &action, &body).into_response()
}

/// Takes a snapshot of the browser's bookmarks now and shows it.
pub(super) async fn take(State(hub): State<Arc<Hub>>, Path(instance_id): Path<String>) -> Response {
    match admin::stored_snapshot_now(&hub, &instance_id, "requested from the admin").await {
        // A stored snapshot's ID is checked to be safe in a path.
        Ok(taken) => {
            Redirect::to(&format!("/admin/snapshots/{}", taken.summary.snapshot_id)).into_response()
        }
        Err(failure) => failed(
            "No snapshot taken",
            failure,
            &back_to(&list_href(&instance_id), "Back to the snapshots"),
        ),
    }
}

pub(super) async fn show(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Response {
    let snapshot = match admin::read_snapshot(&hub, id).await {
        Ok(snapshot) => snapshot,
        Err(failure) => {
            return failed(
                "Snapshot",
                failure,
                &back_to("/admin/snapshots", "Back to the snapshots"),
            );
        }
    };
    let s = &snapshot.summary;
    let id = esc(&s.snapshot_id);
    let instance = &s.instance_id;
    let paired = hub.extension(instance).is_some();
    let mut body = format!(
        "<dl><dt>Snapshot</dt><dd><code>{id}</code></dd>\
         <dt>Browser</dt><dd>{}</dd><dt>Taken</dt><dd>{}</dd>\
         <dt>By</dt><dd><code>{}</code></dd>",
        esc(&browser_name(&hub, instance)),
        esc(&taken(s)),
        esc(&s.tool),
    );
    if let Some(note) = &s.note {
        body.push_str(&format!("<dt>Note</dt><dd>{}</dd>", esc(note)));
    }
    body.push_str(&format!(
        "<dt>Contents</dt><dd>{} folders, {} bookmarks</dd></dl>\
         <p><a href=\"/admin/snapshots/{id}/export\">Download as an HTML bookmark file</a> \
         (every major browser imports it)</p>",
        s.folder_count, s.bookmark_count
    ));
    let others: Vec<_> = admin::list_snapshots(&hub, Some(instance.clone()))
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|other| other.snapshot_id != s.snapshot_id)
        .collect();
    if !others.is_empty() {
        let options: String = others
            .iter()
            .map(|other| {
                let note = other
                    .note
                    .as_deref()
                    .map(|note| format!(", {note}"))
                    .unwrap_or_default();
                format!(
                    "<option value=\"{}\">{}{}</option>",
                    esc(&other.snapshot_id),
                    esc(&taken(other)),
                    esc(&note)
                )
            })
            .collect();
        body.push_str(&format!(
            "<form method=\"get\" action=\"/admin/snapshots/{id}/diff\" class=\"edit\">\
             <label>Compare with <select name=\"to\">{options}</select></label>\
             <button>Compare</button></form>"
        ));
    }
    if paired {
        body.push_str(&format!(
            "<div class=\"actions\"><form method=\"post\" action=\"/admin/snapshots/{id}/compare-now\" data-wait=\"{BROWSER_WAIT}\">\
             <button>Compare with the browser now</button></form>\
             <form method=\"post\" action=\"/admin/snapshots/{id}/restore\" data-wait=\"{BROWSER_WAIT}\">\
             <button>Plan a restore</button></form></div>"
        ));
    }
    body.push_str("<h2>Bookmarks</h2>");
    body.push_str(&tree(&snapshot.nodes));
    body.push_str(&back_to(&list_href(instance), "Back to the snapshots"));
    page("Snapshot", &body).into_response()
}

/// The nodes, in tree order, as nested lists.
fn tree(nodes: &[BookmarkNode]) -> String {
    let mut html = String::from("<ul class=\"tree\">");
    // Folders whose lists are open, innermost last.
    let mut open: Vec<&str> = Vec::new();
    for node in nodes {
        while let Some(&last) = open.last() {
            if node.parent_id.as_deref() == Some(last) {
                break;
            }
            open.pop();
            html.push_str("</ul></details></li>");
        }
        // Top-level folders have no title of their own.
        let title = if node.title.is_empty() && open.is_empty() {
            &node.path
        } else {
            &node.title
        };
        match node.kind {
            // Holds nothing in the snapshot, so nothing to open.
            BookmarkKind::Folder if node.protected => {
                html.push_str("<li class=\"protected\">(protected folder)</li>");
            }
            BookmarkKind::Folder => {
                html.push_str(&format!(
                    "<li><details open><summary>{}</summary><ul>",
                    esc(title)
                ));
                open.push(&node.id);
            }
            BookmarkKind::Bookmark => html.push_str(&format!(
                "<li>{} <code>{}</code></li>",
                esc(title),
                esc(node.url.as_deref().unwrap_or_default())
            )),
            BookmarkKind::Separator => html.push_str("<li class=\"separator\"><hr></li>"),
        }
    }
    for _ in open {
        html.push_str("</ul></details></li>");
    }
    html.push_str("</ul>");
    html
}

pub(super) async fn export(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Response {
    match admin::read_snapshot(&hub, id).await {
        Ok(snapshot) => admin::export_response(&snapshot),
        Err(failure) => failed(
            "Snapshot",
            failure,
            &back_to("/admin/snapshots", "Back to the snapshots"),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct DiffQuery {
    to: String,
}

/// Compares two snapshots, the older first.
pub(super) async fn diff(
    State(hub): State<Arc<Hub>>,
    Path(id): Path<String>,
    Query(query): Query<DiffQuery>,
) -> Response {
    let back = back_to(&snapshot_href(&id), "Back to the snapshot");
    // Snapshot IDs start with the time they were taken.
    let (from, to) = if query.to < id {
        (query.to, id)
    } else {
        (id, query.to)
    };
    match admin::compare(&hub, from, to).await {
        Ok(diff) => page("Changes", &(diff_html(&diff, true) + &back)).into_response(),
        Err(failure) => failed("Changes", failure, &back),
    }
}

/// Takes a snapshot of the browser's bookmarks now and compares with it.
/// The snapshot compared with is already read, so it does not matter if
/// retention removes it once the new one is saved.
pub(super) async fn compare_now(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Response {
    let back = back_to(&snapshot_href(&id), "Back to the snapshot");
    let snapshot = match admin::read_snapshot(&hub, id).await {
        Ok(snapshot) => snapshot,
        Err(failure) => return failed("Changes", failure, &back),
    };
    let instance_id = &snapshot.summary.instance_id;
    let now = match admin::stored_snapshot_now(&hub, instance_id, "compared from the admin").await {
        Ok(now) => now,
        Err(failure) => return failed("Changes", failure, &back),
    };
    let kept = still_stored(&hub, &snapshot.summary.snapshot_id).await;
    let back = back_to(&list_href(instance_id), "Back to the snapshots");
    page(
        "Changes",
        &(diff_html(&diff::diff(&snapshot, &now), kept) + &back),
    )
    .into_response()
}

/// Whether snapshot `id` is still stored: taking a snapshot can make
/// retention remove an older one.
async fn still_stored(hub: &Hub, id: &str) -> bool {
    admin::read_snapshot(hub, id.to_owned()).await.is_ok()
}

/// Snapshot `id`, linked to its page if it is still stored.
fn snapshot_ref(id: &str, stored: bool) -> String {
    if stored {
        format!(
            "<a href=\"{}\"><code>{}</code></a>",
            snapshot_href(id),
            esc(id)
        )
    } else {
        format!("<code>{}</code> (no longer stored)", esc(id))
    }
}

/// `from_stored`: whether the older snapshot is still stored; the newer
/// one always is.
fn diff_html(diff: &SnapshotDiff, from_stored: bool) -> String {
    let mut html = format!(
        "<p>From {} to {}</p>",
        snapshot_ref(&diff.from, from_stored),
        snapshot_ref(&diff.to, true)
    );
    if diff.removed.is_empty()
        && diff.added.is_empty()
        && diff.moved.is_empty()
        && diff.changed.is_empty()
    {
        html.push_str("<p>No changes.</p>");
        return html;
    }
    let item = |item: &DiffItem| {
        let detail = match (&item.url, item.inside) {
            (Some(url), _) => format!(" <code>{}</code>", esc(url)),
            (None, 0) => String::new(),
            (None, n) => format!(" ({n} inside)"),
        };
        format!("<li>{}{detail}</li>", esc(&item.path))
    };
    for (heading, items) in [("Removed", &diff.removed), ("Added", &diff.added)] {
        if !items.is_empty() {
            let list: String = items.iter().map(item).collect();
            html.push_str(&format!(
                "<h2>{heading} ({})</h2><ul>{list}</ul>",
                items.len()
            ));
        }
    }
    if !diff.moved.is_empty() {
        let list: String = diff
            .moved
            .iter()
            .map(|m| format!("<li>{} &rarr; {}</li>", esc(&m.from_path), esc(&m.to_path)))
            .collect();
        html.push_str(&format!(
            "<h2>Moved ({})</h2><ul>{list}</ul>",
            diff.moved.len()
        ));
    }
    if !diff.changed.is_empty() {
        let list: String = diff
            .changed
            .iter()
            .map(|c| {
                let mut parts = Vec::new();
                if let Some(title) = &c.title {
                    parts.push(format!(
                        "title &ldquo;{}&rdquo; &rarr; &ldquo;{}&rdquo;",
                        esc(&title.from),
                        esc(&title.to)
                    ));
                }
                if let Some(url) = &c.url {
                    parts.push(format!(
                        "URL <code>{}</code> &rarr; <code>{}</code>",
                        esc(&url.from),
                        esc(&url.to)
                    ));
                }
                format!("<li>{}: {}</li>", esc(&c.path), parts.join("; "))
            })
            .collect();
        html.push_str(&format!(
            "<h2>Changed ({})</h2><ul>{list}</ul>",
            diff.changed.len()
        ));
    }
    html
}

/// Works out a restore and shows the plan, with a button to apply it.
pub(super) async fn plan(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Response {
    let back = back_to(&snapshot_href(&id), "Back to the snapshot");
    let plan = match admin::plan(&hub, id).await {
        Ok(plan) => plan,
        Err(failure) => return failed("Restore", failure, &back),
    };
    let kept = still_stored(&hub, &plan.snapshot_id).await;
    let back = back_to(&list_href(&plan.instance_id), "Back to the snapshots");
    let mut body = format!(
        "<p>Restoring {} over the bookmarks now ({}). A restore never deletes.</p>",
        snapshot_ref(&plan.snapshot_id, kept),
        snapshot_ref(&plan.basis_id, true)
    );
    if !plan.steps.is_empty() {
        let list: String = plan.steps.iter().map(step_html).collect();
        body.push_str(&format!(
            "<h2>Changes ({})</h2><ul>{list}</ul>",
            plan.steps.len()
        ));
    }
    if !plan.skipped.is_empty() {
        let list: String = plan
            .skipped
            .iter()
            .map(|s| format!("<li>{}: {}</li>", esc(&s.path), esc(&s.reason)))
            .collect();
        body.push_str(&format!(
            "<h2>Skipped ({})</h2><ul>{list}</ul>",
            plan.skipped.len()
        ));
    }
    if plan.kept > 0 {
        body.push_str(&format!(
            "<p>Keeping {} items added since the snapshot.</p>",
            plan.kept
        ));
    }
    if plan.steps.is_empty() {
        body.push_str("<p>Nothing to restore.</p>");
    } else {
        body.push_str(&format!(
            "<p>The plan can be applied once, within {} minutes. Plan again after changing \
             bookmarks in the browser.</p>\
             <form method=\"post\" action=\"/admin/restores/{}\" data-wait=\"{BROWSER_WAIT}\">\
             <button>Apply {} changes</button></form>",
            restore::PLAN_TTL.as_secs() / 60,
            esc(&plan.plan_id),
            plan.steps.len()
        ));
    }
    body.push_str(&back);
    page("Restore", &body).into_response()
}

fn step_html(step: &restore::Step) -> String {
    let path = esc(&step.path);
    let now = esc(step.now_path.as_deref().unwrap_or_default());
    match &step.op {
        BatchOp::Create { url: Some(url), .. } => {
            format!("<li>Create {path} <code>{}</code></li>", esc(url))
        }
        BatchOp::Create { .. } => format!("<li>Create folder {path}</li>"),
        BatchOp::Move { .. } => format!("<li>Move {now} &rarr; {path}</li>"),
        BatchOp::Update { title, url, .. } => {
            let mut parts = Vec::new();
            if let Some(title) = title {
                parts.push(format!("title &ldquo;{}&rdquo;", esc(title)));
            }
            if let Some(url) = url {
                parts.push(format!("URL <code>{}</code>", esc(url)));
            }
            format!("<li>Update {now}: {}</li>", parts.join("; "))
        }
        BatchOp::Delete { .. } => format!("<li>Delete {now}</li>"),
    }
}

/// Applies a restore plan and shows what happened.
pub(super) async fn apply(State(hub): State<Arc<Hub>>, Path(plan_id): Path<String>) -> Response {
    let (instance_id, steps, result) = match admin::apply(&hub, &plan_id).await {
        Ok(applied) => applied,
        Err(failure) => {
            return failed(
                "Restore",
                failure,
                &back_to("/admin/snapshots", "Back to the snapshots"),
            );
        }
    };
    let applied = result
        .operations
        .iter()
        .filter(|o| o.status == BatchStatus::Applied)
        .count();
    let mut body = format!("<p>Applied {applied} of {} changes.</p>", steps.len());
    if !result.complete {
        body.push_str("<p class=\"warning\">The restore did not finish.</p>");
    }
    let failures: String = result
        .operations
        .iter()
        .filter(|o| o.status == BatchStatus::Failed)
        .filter_map(|o| Some((steps.get(o.index as usize)?, o.error.as_ref()?)))
        .map(|(step, error)| format!("<li>{}: {}</li>", esc(&step.path), esc(&error.message)))
        .collect();
    if !failures.is_empty() {
        body.push_str(&format!("<h2>Failed</h2><ul>{failures}</ul>"));
    }
    if let Some(id) = &result.snapshot_id {
        body.push_str(&format!(
            "<p>The bookmarks before the restore are in snapshot \
             <a href=\"{}\"><code>{}</code></a>.</p>",
            snapshot_href(id),
            esc(id)
        ));
    }
    body.push_str(&back_to(&list_href(&instance_id), "Back to the snapshots"));
    let status = if result.complete {
        StatusCode::OK
    } else {
        StatusCode::CONFLICT
    };
    (status, page("Restore", &body)).into_response()
}
