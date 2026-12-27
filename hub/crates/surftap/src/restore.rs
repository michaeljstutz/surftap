//! Restore plans: the batch that brings a browser's bookmarks back to a
//! snapshot. A plan recreates deleted items, moves items back to their
//! folders, and reverts renames and URL changes. It never deletes: items
//! added since the snapshot stay. The hub keeps plans in memory so the admin
//! can only apply a plan the hub worked out, never arbitrary operations.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use data_encoding::BASE32_NOPAD;
use serde::{Deserialize, Serialize};
use surftap_protocol::{BatchOp, BookmarkKind, BookmarkNode, RootRole};
use tokio::time::Instant;

use crate::snapshots::StoredSnapshot;

/// How long a plan waits to be applied.
pub const PLAN_TTL: Duration = Duration::from_secs(10 * 60);
/// Plans kept at once; the oldest go first.
const MAX_PLANS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestorePlan {
    pub plan_id: String,
    pub instance_id: String,
    /// The snapshot to restore.
    pub snapshot_id: String,
    /// The snapshot of the bookmarks now that the plan starts from.
    pub basis_id: String,
    pub steps: Vec<Step>,
    pub skipped: Vec<Skipped>,
    /// Items added since the snapshot, which the restore keeps.
    pub kept: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub op: BatchOp,
    /// Where the item ends up, as in the snapshot.
    pub path: String,
    /// Where it is now, for a move or an update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

/// The steps from `now` back to `snapshot`, in the snapshot's tree order so
/// a folder is in place before what goes into it, plus what cannot be
/// restored and how many items added since the snapshot stay. Fails for a
/// snapshot that names one ID twice.
pub fn plan(
    snapshot: &StoredSnapshot,
    now: &StoredSnapshot,
) -> Result<(Vec<Step>, Vec<Skipped>, u32), String> {
    for nodes in [&snapshot.nodes, &now.nodes] {
        let mut seen = HashSet::new();
        if let Some(node) = nodes.iter().find(|n| !seen.insert(n.id.as_str())) {
            return Err(format!("a snapshot names the ID {:?} twice", node.id));
        }
    }
    let in_snapshot: HashSet<&str> = snapshot.nodes.iter().map(|n| n.id.as_str()).collect();
    let current: HashMap<&str, &BookmarkNode> =
        now.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let writable_then = writable(&snapshot.nodes);
    let writable_now = writable(&now.nodes);
    // Snapshot nodes a restore leaves alone: protected folders, as the
    // snapshot or the browser now has them, and everything in them.
    let mut shielded: HashSet<&str> = HashSet::new();
    for node in &snapshot.nodes {
        let protected_now = current.get(node.id.as_str()).is_some_and(|n| n.protected);
        let in_shielded = node
            .parent_id
            .as_deref()
            .is_some_and(|p| shielded.contains(p));
        if node.protected || protected_now || in_shielded {
            shielded.insert(&node.id);
        }
    }
    let mut steps = Vec::new();
    let mut skipped = Vec::new();
    // Where each snapshot folder is now: its ID, or the ref of its re-creation.
    let mut placed: HashMap<&str, String> = HashMap::new();

    for node in &snapshot.nodes {
        let Some(parent) = node
            .parent_id
            .as_deref()
            .filter(|p| in_snapshot.contains(p))
        else {
            // A top-level folder: the browser's own, never changed. One the
            // user hid holds nothing a restore can reach.
            if shielded.contains(node.id.as_str()) {
                skipped.extend(shield_skip(node, current.get(node.id.as_str()).copied()));
            } else if writable_then.contains(node.id.as_str())
                && writable_now.contains(node.id.as_str())
            {
                placed.insert(&node.id, node.id.clone());
            }
            continue;
        };
        let now_node = current.get(node.id.as_str()).copied();
        if shielded.contains(node.id.as_str()) {
            // Only the outermost protected folder is listed.
            if !shielded.contains(parent) {
                skipped.extend(shield_skip(node, now_node));
            }
            continue;
        }
        let target = placed.get(parent).cloned();
        let moved = now_node
            .is_some_and(|n| n.parent_id.as_deref() != Some(target.as_deref().unwrap_or(parent)));
        let retitled = now_node.is_some_and(|n| n.title != node.title);
        let new_url = now_node.is_some_and(|n| n.url != node.url);
        if now_node.is_some() && !moved && !retitled && !new_url {
            // Unchanged: a folder stays a place for what goes into it, unless
            // its own folder could not be restored.
            if target.is_some()
                && now_node.is_some_and(|n| n.kind == node.kind)
                && writable_now.contains(node.id.as_str())
            {
                placed.insert(&node.id, node.id.clone());
            }
            continue;
        }
        let reason = if !writable_then.contains(node.id.as_str()) {
            Some("it is in a read-only folder")
        } else if now_node.is_some() && !writable_now.contains(node.id.as_str()) {
            Some("it is now in a read-only folder")
        } else if now_node.is_some_and(|n| n.kind != node.kind) {
            Some("it is now a different kind of item")
        } else if node.kind == BookmarkKind::Separator {
            Some("separators are not restored")
        } else if target.is_none() {
            Some("its folder could not be restored")
        } else if now_node.is_none() && node.url.as_deref().is_some_and(|url| !web_url(url)) {
            Some("only http and https bookmarks can be recreated")
        } else {
            None
        };
        if let Some(reason) = reason {
            skipped.push(Skipped {
                path: node.path.clone(),
                reason: reason.to_owned(),
            });
            continue;
        }
        let target = target.expect("checked above");
        let Some(now_node) = now_node else {
            let reference =
                (node.kind == BookmarkKind::Folder).then(|| format!("$r{}", steps.len()));
            if let Some(reference) = &reference {
                placed.insert(&node.id, reference.clone());
            }
            steps.push(Step {
                op: BatchOp::Create {
                    reference,
                    parent_id: target,
                    title: node.title.clone(),
                    url: node.url.clone(),
                    index: None,
                },
                path: node.path.clone(),
                now_path: None,
            });
            continue;
        };
        placed.insert(&node.id, node.id.clone());
        if moved {
            steps.push(Step {
                op: BatchOp::Move {
                    id: node.id.clone(),
                    parent_id: Some(target),
                    index: None,
                },
                path: node.path.clone(),
                now_path: Some(now_node.path.clone()),
            });
        }
        let title = retitled.then(|| node.title.clone());
        let mut url = None;
        if new_url && let Some(old) = &node.url {
            if web_url(old) {
                url = Some(old.clone());
            } else {
                skipped.push(Skipped {
                    path: node.path.clone(),
                    reason: "only an http or https URL can be put back".to_owned(),
                });
            }
        }
        if title.is_some() || url.is_some() {
            steps.push(Step {
                op: BatchOp::Update {
                    id: node.id.clone(),
                    title,
                    url,
                },
                path: node.path.clone(),
                now_path: Some(now_node.path.clone()),
            });
        }
    }
    let kept = now
        .nodes
        .iter()
        .filter(|n| !in_snapshot.contains(n.id.as_str()) && !n.protected)
        .filter(|n| {
            n.parent_id
                .as_deref()
                .is_some_and(|p| current.contains_key(p))
        })
        .count();
    Ok((steps, skipped, u32::try_from(kept).unwrap_or(u32::MAX)))
}

/// Why a restore leaves out a protected folder, unless it was protected both
/// then and now and so holds nothing either way.
fn shield_skip(node: &BookmarkNode, now_node: Option<&BookmarkNode>) -> Option<Skipped> {
    let protected_now = now_node.is_some_and(|n| n.protected);
    (node.protected != protected_now).then(|| Skipped {
        path: node.path.clone(),
        reason: if node.protected {
            "it was protected when the snapshot was taken"
        } else {
            "it is protected in the browser now"
        }
        .to_owned(),
    })
}

/// IDs of the nodes the browser lets a change touch: those inside a
/// top-level folder it recognizes and does not mark read-only, other than
/// managed bookmarks, and not a protected folder's stand-in. Nodes come in tree order, parents first.
fn writable(nodes: &[BookmarkNode]) -> HashSet<&str> {
    let ids: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    let mut writable = HashSet::new();
    for node in nodes {
        let ok = match node.parent_id.as_deref().filter(|p| ids.contains(p)) {
            None => !node.read_only && node.role.is_some_and(|role| role != RootRole::Managed),
            Some(parent) => writable.contains(parent),
        };
        if ok && !node.protected {
            writable.insert(node.id.as_str());
        }
    }
    writable
}

/// What the browser accepts for a bookmark's URL.
fn web_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

struct Held {
    instance_id: String,
    steps: Vec<Step>,
    expires: Instant,
}

/// Plans waiting to be applied, by ID.
#[derive(Default)]
pub struct Plans {
    held: Mutex<HashMap<String, Held>>,
}

impl Plans {
    /// Keeps `steps` for `instance_id`; returns the plan's ID.
    pub fn hold(&self, instance_id: &str, steps: Vec<Step>) -> String {
        let mut held = self.held.lock().unwrap();
        let now = Instant::now();
        held.retain(|_, plan| plan.expires > now);
        while held.len() >= MAX_PLANS {
            let oldest = held
                .iter()
                .min_by_key(|(_, plan)| plan.expires)
                .map(|(id, _)| id.clone())
                .expect("not empty");
            held.remove(&oldest);
        }
        let mut bytes = [0u8; 10];
        getrandom::fill(&mut bytes).expect("OS random number generator unavailable");
        let id = format!("rst_{}", BASE32_NOPAD.encode(&bytes).to_ascii_lowercase());
        held.insert(
            id.clone(),
            Held {
                instance_id: instance_id.to_owned(),
                steps,
                expires: now + PLAN_TTL,
            },
        );
        id
    }

    /// Takes plan `id` for applying: each plan applies at most once.
    pub fn take(&self, id: &str) -> Option<(String, Vec<Step>)> {
        let plan = self.held.lock().unwrap().remove(id)?;
        (plan.expires > Instant::now()).then_some((plan.instance_id, plan.steps))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::tests::{node, snapshot};
    use BookmarkKind::{Bookmark, Folder, Separator};

    fn root(id: &str, path: &str, role: RootRole) -> BookmarkNode {
        let mut node = node(id, "0", Folder, "", path);
        node.role = Some(role);
        node
    }

    #[test]
    fn recreates_moves_back_and_reverts_without_deleting() {
        let mut odd = node("12", "6", Bookmark, "Run", "/bar/Dev/Run");
        odd.url = Some("javascript:alert(1)".into());
        let then = snapshot(
            "snap_a",
            vec![
                root("1", "/bar", RootRole::Bar),
                node("5", "1", Bookmark, "Rust", "/bar/Rust"),
                node("6", "1", Folder, "Dev", "/bar/Dev"),
                node("7", "6", Bookmark, "Docs", "/bar/Dev/Docs"),
                node("8", "6", Folder, "Deep", "/bar/Dev/Deep"),
                node("9", "8", Bookmark, "Crates", "/bar/Dev/Deep/Crates"),
                node("10", "6", Bookmark, "Kept", "/bar/Dev/Kept"),
                node("11", "6", Separator, "", "/bar/Dev/"),
                odd,
                root("2", "/other", RootRole::Other),
                root("3", "/managed", RootRole::Managed),
                node("30", "3", Bookmark, "Intranet", "/managed/Intranet"),
            ],
        );
        let mut renamed = node("5", "1", Bookmark, "Rust Lang", "/bar/Rust Lang");
        renamed.url = Some("https://rust-lang.org/".into());
        let now = snapshot(
            "snap_b",
            vec![
                root("1", "/bar", RootRole::Bar),
                renamed,
                root("2", "/other", RootRole::Other),
                // Dev was deleted after Kept was moved out of it.
                node("10", "2", Bookmark, "Kept", "/other/Kept"),
                node("20", "2", Bookmark, "New", "/other/New"),
                root("3", "/managed", RootRole::Managed),
            ],
        );
        let (steps, skipped, kept) = plan(&then, &now).unwrap();
        let ops: Vec<_> = steps
            .iter()
            .map(|s| serde_json::to_value(&s.op).unwrap())
            .collect();
        assert_eq!(
            ops,
            [
                serde_json::json!({"op": "update", "id": "5", "title": "Rust", "url": "https://5.example/"}),
                serde_json::json!({"op": "create", "ref": "$r1", "parentId": "1", "title": "Dev"}),
                serde_json::json!({"op": "create", "parentId": "$r1", "title": "Docs", "url": "https://7.example/"}),
                serde_json::json!({"op": "create", "ref": "$r3", "parentId": "$r1", "title": "Deep"}),
                serde_json::json!({"op": "create", "parentId": "$r3", "title": "Crates", "url": "https://9.example/"}),
                serde_json::json!({"op": "move", "id": "10", "parentId": "$r1"}),
            ]
        );
        assert_eq!(steps[5].now_path.as_deref(), Some("/other/Kept"));
        assert_eq!(steps[5].path, "/bar/Dev/Kept");
        let reasons: Vec<_> = skipped
            .iter()
            .map(|s| (s.path.as_str(), s.reason.as_str()))
            .collect();
        assert_eq!(
            reasons,
            [
                ("/bar/Dev/", "separators are not restored"),
                (
                    "/bar/Dev/Run",
                    "only http and https bookmarks can be recreated"
                ),
                ("/managed/Intranet", "it is in a read-only folder"),
            ]
        );
        assert_eq!(kept, 1, "New stays");
    }

    #[test]
    fn moves_ancestors_first_when_folders_swapped() {
        let then = snapshot(
            "snap_a",
            vec![
                root("1", "/bar", RootRole::Bar),
                node("6", "1", Folder, "A", "/bar/A"),
                node("7", "6", Folder, "B", "/bar/A/B"),
            ],
        );
        let now = snapshot(
            "snap_b",
            vec![
                root("1", "/bar", RootRole::Bar),
                node("7", "1", Folder, "B", "/bar/B"),
                node("6", "7", Folder, "A", "/bar/B/A"),
            ],
        );
        let (steps, skipped, _) = plan(&then, &now).unwrap();
        let ops: Vec<_> = steps
            .iter()
            .map(|s| serde_json::to_value(&s.op).unwrap())
            .collect();
        assert_eq!(
            ops,
            [
                serde_json::json!({"op": "move", "id": "6", "parentId": "1"}),
                serde_json::json!({"op": "move", "id": "7", "parentId": "6"}),
            ]
        );
        assert!(skipped.is_empty());
    }

    #[test]
    fn leaves_protected_folders_alone() {
        let stand_in = |id: &str| {
            let mut node = node(id, "1", Folder, "", "/bar/\"\"");
            node.protected = true;
            node
        };
        let then = snapshot(
            "snap_a",
            vec![
                root("1", "/bar", RootRole::Bar),
                node("5", "1", Folder, "A", "/bar/A"),
                node("50", "5", Bookmark, "In A", "/bar/A/In A"),
                stand_in("6"),
                stand_in("7"),
                node("8", "1", Bookmark, "Gone", "/bar/Gone"),
            ],
        );
        let now = snapshot(
            "snap_b",
            vec![
                root("1", "/bar", RootRole::Bar),
                stand_in("5"),
                node("6", "1", Folder, "B", "/bar/B"),
                node("60", "6", Bookmark, "In B", "/bar/B/In B"),
                stand_in("7"),
                stand_in("9"),
            ],
        );
        let (steps, skipped, kept) = plan(&then, &now).unwrap();
        let ops: Vec<_> = steps
            .iter()
            .map(|s| serde_json::to_value(&s.op).unwrap())
            .collect();
        // Only the bookmark deleted outside any protected folder comes back.
        assert_eq!(
            ops,
            [
                serde_json::json!({"op": "create", "parentId": "1", "title": "Gone", "url": "https://8.example/"})
            ]
        );
        let reasons: Vec<_> = skipped
            .iter()
            .map(|s| (s.path.as_str(), s.reason.as_str()))
            .collect();
        assert_eq!(
            reasons,
            [
                ("/bar/A", "it is protected in the browser now"),
                ("/bar/\"\"", "it was protected when the snapshot was taken"),
            ]
        );
        assert_eq!(kept, 1, "In B stays");
    }

    #[test]
    fn leaves_hidden_top_level_folders_alone() {
        let mut hidden = root("1", "/bar", RootRole::Bar);
        hidden.protected = true;
        let then = snapshot(
            "snap_a",
            vec![
                root("1", "/bar", RootRole::Bar),
                node("5", "1", Bookmark, "Gone", "/bar/Gone"),
            ],
        );
        let now = snapshot("snap_b", vec![hidden]);
        let (steps, skipped, kept) = plan(&then, &now).unwrap();
        assert!(steps.is_empty());
        let reasons: Vec<_> = skipped
            .iter()
            .map(|s| (s.path.as_str(), s.reason.as_str()))
            .collect();
        assert_eq!(reasons, [("/bar", "it is protected in the browser now")]);
        assert_eq!(kept, 0);
    }

    #[test]
    fn skips_top_level_folders_made_read_only() {
        let mut locked = root("1", "/bar", RootRole::Bar);
        locked.read_only = true;
        let then = snapshot(
            "snap_a",
            vec![
                root("1", "/bar", RootRole::Bar),
                node("5", "1", Bookmark, "A", "/bar/A"),
                root("2", "/other", RootRole::Other),
                node("6", "2", Bookmark, "B", "/other/B"),
            ],
        );
        let now = snapshot("snap_b", vec![locked, root("2", "/other", RootRole::Other)]);
        let (steps, skipped, _) = plan(&then, &now).unwrap();
        let ops: Vec<_> = steps
            .iter()
            .map(|s| serde_json::to_value(&s.op).unwrap())
            .collect();
        assert_eq!(
            ops,
            [
                serde_json::json!({"op": "create", "parentId": "2", "title": "B", "url": "https://6.example/"})
            ]
        );
        let reasons: Vec<_> = skipped
            .iter()
            .map(|s| (s.path.as_str(), s.reason.as_str()))
            .collect();
        assert_eq!(reasons, [("/bar/A", "its folder could not be restored")]);
    }

    #[test]
    fn skips_what_the_browser_would_refuse() {
        let mut unknown = node("4", "0", Folder, "Imported", "/x-4");
        unknown.role = None;
        let then = snapshot(
            "snap_a",
            vec![
                root("1", "/bar", RootRole::Bar),
                node("5", "1", Folder, "Was a folder", "/bar/Was a folder"),
                node("50", "5", Bookmark, "Inside", "/bar/Was a folder/Inside"),
                node("6", "1", Bookmark, "Now managed", "/bar/Now managed"),
                node("7", "1", Separator, "", "/bar/"),
                unknown.clone(),
                node("40", "4", Bookmark, "Lost", "/x-4/Lost"),
                root("3", "/managed", RootRole::Managed),
            ],
        );
        let now = snapshot(
            "snap_b",
            vec![
                root("1", "/bar", RootRole::Bar),
                node("50", "1", Bookmark, "Inside", "/bar/Inside"),
                // The same ID is a bookmark now.
                node("5", "1", Bookmark, "Was a folder", "/bar/Was a folder"),
                unknown,
                root("3", "/managed", RootRole::Managed),
                node("6", "3", Bookmark, "Now managed", "/managed/Now managed"),
                node("7", "3", Separator, "", "/managed/"),
            ],
        );
        let (steps, skipped, _) = plan(&then, &now).unwrap();
        assert!(steps.is_empty(), "{steps:?}");
        let reasons: Vec<_> = skipped
            .iter()
            .map(|s| (s.path.as_str(), s.reason.as_str()))
            .collect();
        assert_eq!(
            reasons,
            [
                ("/bar/Was a folder", "it is now a different kind of item"),
                (
                    "/bar/Was a folder/Inside",
                    "its folder could not be restored"
                ),
                ("/bar/Now managed", "it is now in a read-only folder"),
                ("/bar/", "it is now in a read-only folder"),
                ("/x-4/Lost", "it is in a read-only folder"),
            ]
        );
    }

    #[test]
    fn restores_nothing_under_a_folder_left_out() {
        let then = snapshot(
            "snap_a",
            vec![
                root("1", "/bar", RootRole::Bar),
                root("2", "/other", RootRole::Other),
                node("5", "2", Folder, "A", "/other/A"),
                node("6", "5", Folder, "B", "/other/A/B"),
                node("7", "6", Bookmark, "C", "/other/A/B/C"),
                root("3", "/mobile", RootRole::Mobile),
                node("8", "3", Bookmark, "D", "/mobile/D"),
            ],
        );
        // The browser no longer has /other, and /mobile is no longer one it
        // recognizes.
        let mut unknown = root("3", "/x-3", RootRole::Mobile);
        unknown.role = None;
        let now = snapshot(
            "snap_b",
            vec![
                root("1", "/bar", RootRole::Bar),
                node("5", "1", Folder, "A", "/bar/A"),
                node("6", "5", Folder, "B", "/bar/A/B"),
                unknown,
            ],
        );
        let (steps, skipped, _) = plan(&then, &now).unwrap();
        assert!(steps.is_empty(), "{steps:?}");
        let reasons: Vec<_> = skipped
            .iter()
            .map(|s| (s.path.as_str(), s.reason.as_str()))
            .collect();
        assert_eq!(
            reasons,
            [
                ("/other/A", "its folder could not be restored"),
                ("/other/A/B/C", "its folder could not be restored"),
                ("/mobile/D", "its folder could not be restored"),
            ]
        );
    }

    #[test]
    fn moves_back_and_renames_bookmarks_with_other_urls() {
        let mut then_run = node("6", "1", Bookmark, "Run", "/bar/Run");
        then_run.url = Some("javascript:void(0)".into());
        let mut now_run = node("6", "2", Bookmark, "Go", "/other/Go");
        now_run.url = then_run.url.clone();
        let roots = || {
            vec![
                root("1", "/bar", RootRole::Bar),
                root("2", "/other", RootRole::Other),
            ]
        };
        let then = snapshot("snap_a", [roots(), vec![then_run]].concat());
        let now = snapshot("snap_b", [roots(), vec![now_run]].concat());
        let (steps, skipped, _) = plan(&then, &now).unwrap();
        let ops: Vec<_> = steps
            .iter()
            .map(|s| serde_json::to_value(&s.op).unwrap())
            .collect();
        assert_eq!(
            ops,
            [
                serde_json::json!({"op": "move", "id": "6", "parentId": "1"}),
                serde_json::json!({"op": "update", "id": "6", "title": "Run"}),
            ]
        );
        assert!(skipped.is_empty());
    }

    #[test]
    fn refuses_snapshots_with_repeated_ids() {
        let nodes = vec![
            root("1", "/bar", RootRole::Bar),
            node("5", "1", Bookmark, "A", "/bar/A"),
            node("5", "1", Bookmark, "B", "/bar/B"),
        ];
        let ok = snapshot("snap_a", nodes[..2].to_vec());
        let twice = snapshot("snap_b", nodes);
        assert!(plan(&ok, &twice).unwrap_err().contains("\"5\" twice"));
        assert!(plan(&twice, &ok).is_err());
    }

    #[test]
    fn plans_apply_once_and_expire() {
        let plans = Plans::default();
        let id = plans.hold("tgt_a", Vec::new());
        assert!(id.starts_with("rst_"));
        assert_eq!(plans.take(&id), Some(("tgt_a".into(), Vec::new())));
        assert_eq!(plans.take(&id), None);
        for _ in 0..MAX_PLANS + 2 {
            plans.hold("tgt_a", Vec::new());
        }
        assert_eq!(plans.held.lock().unwrap().len(), MAX_PLANS);
    }

    #[tokio::test(start_paused = true)]
    async fn plans_expire() {
        let plans = Plans::default();
        let id = plans.hold("tgt_a", Vec::new());
        tokio::time::advance(PLAN_TTL).await;
        assert_eq!(plans.take(&id), None);
    }
}
