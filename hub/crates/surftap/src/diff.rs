//! What changed between two snapshots of one browser. Browser IDs stay the
//! same for the life of a profile, so nodes are matched by ID.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use surftap_protocol::{BookmarkKind, BookmarkNode};

use crate::snapshots::StoredSnapshot;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotDiff {
    pub from: String,
    pub to: String,
    /// In `from` but not `to`; a removed folder stands for what was in it.
    pub removed: Vec<DiffItem>,
    /// In `to` but not `from`; an added folder stands for what is in it.
    pub added: Vec<DiffItem>,
    /// In both, in different folders.
    pub moved: Vec<Moved>,
    /// In both, renamed or given another URL.
    pub changed: Vec<Changed>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffItem {
    pub id: String,
    pub kind: BookmarkKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub path: String,
    /// For a folder: the items in it, at any depth, removed or added with it.
    pub inside: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Moved {
    pub id: String,
    pub kind: BookmarkKind,
    pub title: String,
    pub from_path: String,
    pub to_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Changed {
    pub id: String,
    pub kind: BookmarkKind,
    /// Where it is in `to`.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<Change>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<Change>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub from: String,
    pub to: String,
}

/// Compares two snapshots of the same browser; the caller checks that they
/// are. Order within a folder is not compared, and neither are folders
/// protected in either snapshot nor anything in them.
pub fn diff(from: &StoredSnapshot, to: &StoredSnapshot) -> SnapshotDiff {
    let shielded = shielded(&from.nodes, &to.nodes);
    let visible = |nodes: &[BookmarkNode]| -> Vec<BookmarkNode> {
        nodes
            .iter()
            .filter(|n| !shielded.contains(n.id.as_str()))
            .cloned()
            .collect()
    };
    let (from_nodes, to_nodes) = (visible(&from.nodes), visible(&to.nodes));
    let before = by_id(&from_nodes);
    let after = by_id(&to_nodes);
    let mut moved = Vec::new();
    let mut changed = Vec::new();
    for node in &to_nodes {
        let Some(old) = before.get(node.id.as_str()) else {
            continue;
        };
        if old.parent_id != node.parent_id {
            moved.push(Moved {
                id: node.id.clone(),
                kind: node.kind,
                title: node.title.clone(),
                from_path: old.path.clone(),
                to_path: node.path.clone(),
            });
        }
        let change = |a: &str, b: &str| {
            (a != b).then(|| Change {
                from: a.to_owned(),
                to: b.to_owned(),
            })
        };
        let title = change(&old.title, &node.title);
        let url = change(
            old.url.as_deref().unwrap_or_default(),
            node.url.as_deref().unwrap_or_default(),
        );
        if title.is_some() || url.is_some() {
            changed.push(Changed {
                id: node.id.clone(),
                kind: node.kind,
                path: node.path.clone(),
                title,
                url,
            });
        }
    }
    SnapshotDiff {
        from: from.summary.snapshot_id.clone(),
        to: to.summary.snapshot_id.clone(),
        removed: only_in(&from_nodes, &after),
        added: only_in(&to_nodes, &before),
        moved,
        changed,
    }
}

/// IDs of folders protected in either snapshot, and of everything inside
/// one in either. Nodes come in tree order, parents first.
fn shielded(from: &[BookmarkNode], to: &[BookmarkNode]) -> HashSet<String> {
    let protected: HashSet<&str> = from
        .iter()
        .chain(to)
        .filter(|n| n.protected)
        .map(|n| n.id.as_str())
        .collect();
    let mut shielded = HashSet::new();
    for nodes in [from, to] {
        let mut inside: HashSet<&str> = HashSet::new();
        for node in nodes {
            let parent_inside = node
                .parent_id
                .as_deref()
                .is_some_and(|p| inside.contains(p));
            if protected.contains(node.id.as_str()) || parent_inside {
                inside.insert(&node.id);
                shielded.insert(node.id.clone());
            }
        }
    }
    shielded
}

fn by_id(nodes: &[BookmarkNode]) -> HashMap<&str, &BookmarkNode> {
    nodes.iter().map(|node| (node.id.as_str(), node)).collect()
}

/// The outermost of `nodes` (in tree order) missing from `other`, each
/// counting the missing items inside it.
fn only_in(nodes: &[BookmarkNode], other: &HashMap<&str, &BookmarkNode>) -> Vec<DiffItem> {
    let mut items: Vec<DiffItem> = Vec::new();
    // Each missing node's outermost missing ancestor (or itself), by index.
    let mut outermost: HashMap<&str, usize> = HashMap::new();
    for node in nodes {
        if other.contains_key(node.id.as_str()) {
            continue;
        }
        let parent = node
            .parent_id
            .as_deref()
            .and_then(|id| outermost.get(id).copied());
        let index = match parent {
            Some(index) => {
                items[index].inside += 1;
                index
            }
            None => {
                items.push(DiffItem {
                    id: node.id.clone(),
                    kind: node.kind,
                    title: node.title.clone(),
                    url: node.url.clone(),
                    path: node.path.clone(),
                    inside: 0,
                });
                items.len() - 1
            }
        };
        outermost.insert(&node.id, index);
    }
    items
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::snapshots::SnapshotSummary;

    pub(crate) fn node(
        id: &str,
        parent: &str,
        kind: BookmarkKind,
        title: &str,
        path: &str,
    ) -> BookmarkNode {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "parentId": parent,
            "index": 0,
            "kind": kind,
            "title": title,
            "path": path,
            "url": (kind == BookmarkKind::Bookmark).then(|| format!("https://{id}.example/")),
        }))
        .unwrap()
    }

    pub(crate) fn snapshot(id: &str, nodes: Vec<BookmarkNode>) -> StoredSnapshot {
        StoredSnapshot {
            version: 1,
            summary: SnapshotSummary {
                snapshot_id: id.into(),
                instance_id: "tgt_a".into(),
                taken_at: 0,
                tool: "bookmarks_export_snapshot".into(),
                note: None,
                folder_count: 0,
                bookmark_count: 0,
            },
            nodes,
        }
    }

    use BookmarkKind::{Bookmark, Folder};

    #[test]
    fn leaves_out_protected_folders() {
        let stand_in = |id: &str| {
            let mut node = node(id, "1", Folder, "", "/bar/\"\"");
            node.protected = true;
            node
        };
        let from = snapshot(
            "snap_a",
            vec![
                node("1", "0", Folder, "", "/bar"),
                node("5", "1", Folder, "Private", "/bar/Private"),
                node("50", "5", Bookmark, "Bank", "/bar/Private/Bank"),
                stand_in("6"),
                node("7", "1", Bookmark, "Old", "/bar/Old"),
            ],
        );
        let to = snapshot(
            "snap_b",
            vec![
                node("1", "0", Folder, "", "/bar"),
                stand_in("5"),
                node("6", "1", Folder, "Was hidden", "/bar/Was hidden"),
                node("60", "6", Bookmark, "Inside", "/bar/Was hidden/Inside"),
                node("7", "1", Bookmark, "New", "/bar/New"),
            ],
        );
        let diff = diff(&from, &to);
        assert!(diff.removed.is_empty() && diff.added.is_empty() && diff.moved.is_empty());
        assert_eq!(diff.changed.len(), 1);
        assert_eq!(diff.changed[0].id, "7");
    }

    #[test]
    fn finds_removed_added_moved_and_changed_items() {
        let from = snapshot(
            "snap_a",
            vec![
                node("1", "0", Folder, "Bar", "/bar"),
                node("5", "1", Bookmark, "Rust", "/bar/Rust"),
                node("6", "1", Folder, "Dev", "/bar/Dev"),
                node("7", "6", Bookmark, "Docs", "/bar/Dev/Docs"),
                node("8", "6", Folder, "Deep", "/bar/Dev/Deep"),
                node("9", "8", Bookmark, "Crates", "/bar/Dev/Deep/Crates"),
                node("10", "6", Bookmark, "Kept", "/bar/Dev/Kept"),
                node("2", "0", Folder, "Other", "/other"),
            ],
        );
        let mut renamed = node("5", "2", Bookmark, "Rust Lang", "/other/Rust Lang");
        renamed.url = Some("https://rust-lang.org/".into());
        let to = snapshot(
            "snap_b",
            vec![
                node("1", "0", Folder, "Bar", "/bar"),
                // Moved out of Dev before Dev was deleted.
                node("10", "1", Bookmark, "Kept", "/bar/Kept"),
                node("2", "0", Folder, "Other", "/other"),
                renamed,
                node("20", "2", Folder, "New", "/other/New"),
                node("21", "20", Bookmark, "A", "/other/New/A"),
            ],
        );
        let diff = diff(&from, &to);
        assert_eq!((diff.from.as_str(), diff.to.as_str()), ("snap_a", "snap_b"));
        let ids = |items: &[DiffItem]| {
            items
                .iter()
                .map(|i| (i.id.clone(), i.inside))
                .collect::<Vec<_>>()
        };
        // Dev counts Docs, Deep, and Crates but not Kept, which still exists.
        assert_eq!(ids(&diff.removed), [("6".to_owned(), 3)]);
        assert_eq!(ids(&diff.added), [("20".to_owned(), 1)]);
        let moved: Vec<_> = diff
            .moved
            .iter()
            .map(|m| (m.id.as_str(), m.from_path.as_str(), m.to_path.as_str()))
            .collect();
        assert_eq!(
            moved,
            [
                ("10", "/bar/Dev/Kept", "/bar/Kept"),
                ("5", "/bar/Rust", "/other/Rust Lang"),
            ]
        );
        assert_eq!(diff.changed.len(), 1);
        let change = &diff.changed[0];
        assert_eq!(change.path, "/other/Rust Lang");
        assert_eq!(
            change.title,
            Some(Change {
                from: "Rust".into(),
                to: "Rust Lang".into()
            })
        );
        assert_eq!(
            change.url,
            Some(Change {
                from: "https://5.example/".into(),
                to: "https://rust-lang.org/".into()
            })
        );
    }

    #[test]
    fn equal_snapshots_have_no_differences() {
        let nodes = vec![
            node("1", "0", Folder, "Bar", "/bar"),
            node("5", "1", Bookmark, "Rust", "/bar/Rust"),
        ];
        let diff = diff(
            &snapshot("snap_a", nodes.clone()),
            &snapshot("snap_b", nodes),
        );
        assert!(diff.removed.is_empty() && diff.added.is_empty());
        assert!(diff.moved.is_empty() && diff.changed.is_empty());
    }
}
