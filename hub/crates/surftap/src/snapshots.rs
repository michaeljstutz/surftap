//! Bookmark snapshots the browser sends before a call changes anything, and
//! for `bookmarks_export_snapshot`. Each is a gzipped JSON file under
//! `<data dir>/snapshots/<instanceId>/`, named by its ID.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use data_encoding::BASE32_NOPAD;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use surftap_protocol::{BookmarkKind, BookmarkNode, SnapshotData, SnapshotResult};

use crate::store;

const DIR: &str = "snapshots";
const SUFFIX: &str = ".json.gz";
const FORMAT_VERSION: u32 = 1;
const MAX_NOTE_CHARS: usize = 200;
/// Retention: the newest this many per browser, plus the first of each UTC
/// day for `KEEP_DAYS` days.
const KEEP_LATEST: usize = 50;
const KEEP_DAYS: u64 = 14;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// A saved snapshot without its nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotSummary {
    pub snapshot_id: String,
    pub instance_id: String,
    /// Unix milliseconds.
    pub taken_at: u64,
    /// The tool whose call took it.
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub folder_count: u32,
    pub bookmark_count: u32,
}

/// The file format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredSnapshot {
    pub version: u32,
    #[serde(flatten)]
    pub summary: SnapshotSummary,
    pub nodes: Vec<BookmarkNode>,
}

/// Saves `data` for `instance_id`, then applies retention.
pub fn save(
    data_dir: &Path,
    instance_id: &str,
    tool: &str,
    mut data: SnapshotData,
    now_ms: u64,
) -> io::Result<SnapshotResult> {
    if !valid_id(instance_id) {
        return Err(invalid(format!("invalid instance ID {instance_id:?}")));
    }
    if data
        .note
        .as_ref()
        .is_some_and(|note| note.chars().count() > MAX_NOTE_CHARS)
    {
        return Err(invalid(format!(
            "the note is longer than {MAX_NOTE_CHARS} characters"
        )));
    }
    let mut folder_count = 0u32;
    let mut bookmark_count = 0u32;
    for node in &mut data.nodes {
        node.children = None;
        match node.kind {
            BookmarkKind::Folder => folder_count += 1,
            BookmarkKind::Bookmark => bookmark_count += 1,
            BookmarkKind::Separator => {}
        }
    }
    let snapshot_id = new_id(now_ms);
    let stored = StoredSnapshot {
        version: FORMAT_VERSION,
        summary: SnapshotSummary {
            snapshot_id: snapshot_id.clone(),
            instance_id: instance_id.to_owned(),
            taken_at: now_ms,
            tool: tool.to_owned(),
            note: data.note,
            folder_count,
            bookmark_count,
        },
        nodes: data.nodes,
    };
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    serde_json::to_writer(&mut encoder, &stored).map_err(io::Error::other)?;
    let compressed = encoder.finish()?;

    let root = data_dir.join(DIR);
    store::ensure_private_dir(&root)?;
    let dir = root.join(instance_id);
    store::ensure_private_dir(&dir)?;
    // Synced on every save, so a retry after a failed sync still syncs them.
    store::sync_dir(data_dir)?;
    store::sync_dir(&root)?;
    let tmp = dir.join(format!("{snapshot_id}.tmp"));
    let written = store::write_private_file(&tmp, &compressed)
        .and_then(|()| fs::rename(&tmp, dir.join(format!("{snapshot_id}{SUFFIX}"))));
    if let Err(err) = written {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    // A call that changes bookmarks relies on this snapshot surviving a crash.
    store::sync_dir(&dir)?;
    // The snapshot is saved; failing to trim old ones must not undo that.
    if let Err(err) = apply_retention(&dir, now_ms, &snapshot_id) {
        tracing::warn!(%err, %instance_id, "could not remove old snapshots");
    }
    Ok(SnapshotResult {
        snapshot_id,
        folder_count,
        bookmark_count,
    })
}

/// Summaries of every snapshot, or of one browser's, newest first.
pub fn list(data_dir: &Path, instance_id: Option<&str>) -> io::Result<Vec<SnapshotSummary>> {
    let mut summaries = Vec::new();
    for dir in instance_dirs(data_dir, instance_id)? {
        for id in snapshot_ids(&dir)? {
            match read_file(&dir.join(format!("{id}{SUFFIX}"))) {
                Ok(snapshot) => summaries.push(snapshot.summary),
                // Removed by retention since the directory was read.
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
    }
    summaries.sort_by(|a, b| b.snapshot_id.cmp(&a.snapshot_id));
    Ok(summaries)
}

/// The snapshot with `snapshot_id`, from any browser.
pub fn read(data_dir: &Path, snapshot_id: &str) -> io::Result<Option<StoredSnapshot>> {
    if !valid_id(snapshot_id) {
        return Ok(None);
    }
    for dir in instance_dirs(data_dir, None)? {
        let path = dir.join(format!("{snapshot_id}{SUFFIX}"));
        match read_file(&path) {
            Ok(snapshot) => return Ok(Some(snapshot)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

fn read_file(path: &Path) -> io::Result<StoredSnapshot> {
    let compressed = store::read_private(path, 0o077)?;
    let mut json = Vec::new();
    GzDecoder::new(compressed.as_slice()).read_to_end(&mut json)?;
    let snapshot: StoredSnapshot = serde_json::from_slice(&json)
        .map_err(|err| invalid(format!("{}: {err}", path.display())))?;
    if snapshot.version != FORMAT_VERSION {
        return Err(invalid(format!(
            "{}: unsupported snapshot version {}",
            path.display(),
            snapshot.version
        )));
    }
    Ok(snapshot)
}

fn instance_dirs(data_dir: &Path, instance_id: Option<&str>) -> io::Result<Vec<PathBuf>> {
    let root = data_dir.join(DIR);
    if let Some(id) = instance_id {
        if !valid_id(id) {
            return Ok(Vec::new());
        }
        let dir = root.join(id);
        return Ok(
            if store::check_private_dir(&root)? && store::check_private_dir(&dir)? {
                vec![dir]
            } else {
                Vec::new()
            },
        );
    }
    if !store::check_private_dir(&root)? {
        return Ok(Vec::new());
    }
    let mut dirs = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(valid_id)
            && store::check_private_dir(&entry.path())?
        {
            dirs.push(entry.path());
        }
    }
    Ok(dirs)
}

/// Snapshot IDs in `dir`, oldest first.
fn snapshot_ids(dir: &Path) -> io::Result<Vec<String>> {
    let mut ids = Vec::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        if let Some(id) = name.to_str().and_then(|n| n.strip_suffix(SUFFIX))
            && taken_at(id).is_some()
        {
            ids.push(id.to_owned());
        }
    }
    ids.sort();
    Ok(ids)
}

/// Removes snapshots retention does not keep; never `saved`, even if a clock
/// that moved back makes it look old.
fn apply_retention(dir: &Path, now_ms: u64, saved: &str) -> io::Result<()> {
    let ids = snapshot_ids(dir)?;
    let mut keep = retained(&ids, now_ms);
    keep.insert(saved);
    for id in ids.iter().filter(|id| !keep.contains(id.as_str())) {
        fs::remove_file(dir.join(format!("{id}{SUFFIX}")))?;
    }
    Ok(())
}

/// The IDs to keep from `ids` (oldest first): the newest `KEEP_LATEST`,
/// and the first of each UTC day within the last `KEEP_DAYS` days.
fn retained(ids: &[String], now_ms: u64) -> HashSet<&str> {
    let mut keep: HashSet<&str> = ids
        .iter()
        .rev()
        .take(KEEP_LATEST)
        .map(String::as_str)
        .collect();
    let cutoff = now_ms.saturating_sub(KEEP_DAYS * DAY_MS);
    let mut days = HashSet::new();
    for id in ids {
        if let Some(at) = taken_at(id)
            && at >= cutoff
            && days.insert(at / DAY_MS)
        {
            keep.insert(id);
        }
    }
    keep
}

/// `snap_<unix ms, 13 digits>_<random>`, so IDs sort by time.
fn new_id(now_ms: u64) -> String {
    let mut bytes = [0u8; 5];
    getrandom::fill(&mut bytes).expect("OS random number generator unavailable");
    format!(
        "snap_{now_ms:013}_{}",
        BASE32_NOPAD.encode(&bytes).to_ascii_lowercase()
    )
}

fn taken_at(id: &str) -> Option<u64> {
    let rest = id.strip_prefix("snap_")?;
    let (ms, random) = rest.split_once('_')?;
    (ms.len() == 13 && valid_id(random)).then(|| ms.parse().ok())?
}

/// IDs become path segments: only lowercase letters, digits, and `_`.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, kind: BookmarkKind) -> BookmarkNode {
        BookmarkNode {
            id: id.into(),
            parent_id: Some("1".into()),
            index: 0,
            kind,
            title: id.into(),
            url: (kind == BookmarkKind::Bookmark).then(|| "https://example.com/".into()),
            role: None,
            storage: None,
            path: format!("/bar/{id}"),
            date_added: None,
            child_count: None,
            children: Some(Vec::new()),
            protected: false,
            read_only: false,
        }
    }

    const NOW: u64 = 1_800_000_000_000;

    #[test]
    fn saves_lists_and_reads_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let data = SnapshotData {
            note: Some("before cleanup".into()),
            nodes: vec![
                node("2", BookmarkKind::Folder),
                node("3", BookmarkKind::Bookmark),
                node("4", BookmarkKind::Separator),
            ],
        };
        let saved = save(dir.path(), "tgt_a", "bookmarks_export_snapshot", data, NOW).unwrap();
        assert_eq!((saved.folder_count, saved.bookmark_count), (1, 1));
        assert!(saved.snapshot_id.starts_with("snap_1800000000000_"));

        let later = SnapshotData {
            note: None,
            nodes: vec![],
        };
        let other = save(dir.path(), "tgt_b", "bookmarks_delete", later, NOW + 1).unwrap();
        let all = list(dir.path(), None).unwrap();
        assert_eq!(
            all.iter()
                .map(|s| s.snapshot_id.as_str())
                .collect::<Vec<_>>(),
            [other.snapshot_id.as_str(), saved.snapshot_id.as_str()]
        );
        assert_eq!(list(dir.path(), Some("tgt_a")).unwrap().len(), 1);
        assert!(list(dir.path(), Some("tgt_none")).unwrap().is_empty());
        assert!(list(dir.path(), Some("../x")).unwrap().is_empty());

        let read_back = read(dir.path(), &saved.snapshot_id).unwrap().unwrap();
        assert_eq!(read_back.summary.tool, "bookmarks_export_snapshot");
        assert_eq!(read_back.summary.note.as_deref(), Some("before cleanup"));
        assert_eq!(read_back.nodes.len(), 3);
        assert!(read_back.nodes.iter().all(|n| n.children.is_none()));
        assert!(read(dir.path(), "snap_nope").unwrap().is_none());
        assert!(read(dir.path(), "../../etc").unwrap().is_none());
    }

    #[test]
    fn rejects_long_notes_and_bad_instance_ids() {
        let dir = tempfile::tempdir().unwrap();
        let long = SnapshotData {
            note: Some("x".repeat(201)),
            nodes: vec![],
        };
        assert!(save(dir.path(), "tgt_a", "t", long, NOW).is_err());
        let empty = SnapshotData {
            note: None,
            nodes: vec![],
        };
        assert!(save(dir.path(), "../a", "t", empty, NOW).is_err());
    }

    #[test]
    fn keeps_the_newest_fifty_and_the_first_of_each_recent_day() {
        let ids: Vec<String> = (0..80u64)
            // One every 6 hours, ending at NOW.
            .map(|i| format!("snap_{:013}_aaaaaaaa", NOW - (79 - i) * 6 * 60 * 60 * 1000))
            .collect();
        let keep = retained(&ids, NOW);
        for id in ids.iter().rev().take(50) {
            assert!(keep.contains(id.as_str()));
        }
        let older: Vec<&String> = ids
            .iter()
            .take(30)
            .filter(|id| keep.contains(id.as_str()))
            .collect();
        // The 30 older ones span 7.5 days, all within 14: one per UTC day.
        let days: HashSet<u64> = older
            .iter()
            .map(|id| taken_at(id).unwrap() / DAY_MS)
            .collect();
        assert_eq!(days.len(), older.len());
        assert!(!older.is_empty());

        let ancient = vec![format!("snap_{:013}_aaaaaaaa", NOW - 20 * DAY_MS)];
        let mut with_ancient = ancient.clone();
        with_ancient.extend(ids.clone());
        assert!(!retained(&with_ancient, NOW).contains(ancient[0].as_str()));
    }

    #[test]
    fn a_new_snapshot_survives_retention_even_if_the_clock_moved_back() {
        let dir = tempfile::tempdir().unwrap();
        let empty = || SnapshotData {
            note: None,
            nodes: vec![],
        };
        // The day's first snapshot and the newest fifty are all kept anyway,
        // so only the rule for the just-saved one protects the last save.
        let earlier_day = (NOW / DAY_MS - 5) * DAY_MS;
        save(dir.path(), "tgt_a", "t", empty(), earlier_day).unwrap();
        for i in 0..50u64 {
            save(dir.path(), "tgt_a", "t", empty(), NOW + i).unwrap();
        }
        let saved = save(dir.path(), "tgt_a", "t", empty(), earlier_day + 1000).unwrap();
        assert!(read(dir.path(), &saved.snapshot_id).unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_directories_others_can_reach_or_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let empty = || SnapshotData {
            note: None,
            nodes: vec![],
        };

        let open = tempfile::tempdir().unwrap();
        fs::create_dir(open.path().join(DIR)).unwrap();
        fs::set_permissions(open.path().join(DIR), fs::Permissions::from_mode(0o755)).unwrap();
        let err = save(open.path(), "tgt_a", "t", empty(), NOW).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{err}");
        assert!(list(open.path(), None).is_err());

        let linked = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), linked.path().join(DIR)).unwrap();
        let err = save(linked.path(), "tgt_a", "t", empty(), NOW).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{err}");
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    }

    #[test]
    fn retention_removes_files() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..55u64 {
            let data = SnapshotData {
                note: None,
                nodes: vec![],
            };
            // All on one day: the newest 50 stay, plus the day's first.
            save(dir.path(), "tgt_a", "t", data, NOW + i).unwrap();
        }
        let kept = list(dir.path(), Some("tgt_a")).unwrap();
        assert_eq!(kept.len(), 51);
        assert_eq!(kept.last().unwrap().taken_at, NOW);
    }
}
