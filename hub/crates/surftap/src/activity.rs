//! A record of the calls agents and the admin make to browsers: who called
//! which tool on which browser, when, and how it ended. It keeps metadata and
//! counts only, never titles, URLs, or search words, so nothing from a
//! protected folder can end up in it.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::{CallError, CallOutcome, store};

/// Calls kept, newest first; the file is rewritten once it holds twice this.
pub const MAX_ENTRIES: usize = 10_000;
/// Final answers remembered for calls recorded later, such as a retry the
/// browser folded into an approval that was already answered. Matches how
/// many requests the approvals table holds.
const MAX_DECISIONS: usize = 1024;
const FILE: &str = "activity.jsonl";

/// One call to a browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    /// When the call was made, in Unix milliseconds.
    pub at: u64,
    /// The MCP token's name, or the admin.
    pub caller: String,
    pub instance_id: String,
    /// The browser's target key when the call was made.
    pub target: String,
    pub tool: String,
    /// `done`, `waiting` (for the user's decision), or an error code such as
    /// `denied`, `expired`, `offline`, or `timeout`.
    pub outcome: String,
    /// When the outcome became final, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    /// How many operations a batch held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operations: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    /// The approval request a waiting call belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// A call as it was made, before its arguments are sent.
pub(crate) struct Started<'a> {
    pub instance_id: &'a str,
    pub target: String,
    pub tool: &'a str,
    pub caller: &'a str,
    pub at: u64,
    operations: Option<u64>,
    dry_run: bool,
}

impl<'a> Started<'a> {
    /// Reads a batch's size from `args`; nothing else is kept from them.
    pub fn new(
        instance_id: &'a str,
        target: String,
        tool: &'a str,
        caller: &'a str,
        args: &serde_json::Value,
    ) -> Self {
        let batch = tool == "bookmarks_batch";
        Self {
            instance_id,
            target,
            tool,
            caller,
            at: now_ms(),
            operations: batch
                .then(|| args["operations"].as_array().map(|ops| ops.len() as u64))
                .flatten(),
            dry_run: batch && args["dryRun"].as_bool() == Some(true),
        }
    }
}

impl ActivityEntry {
    /// The outcome to show at `now_ms`. A call still waiting after its
    /// approval could have lasted (for example across a hub restart) shows
    /// `no answer`.
    pub fn status(&self, now_ms: u64) -> &str {
        let lapsed = crate::approvals::APPROVAL_TTL.as_millis() as u64;
        if self.finished_at.is_none() && now_ms.saturating_sub(self.at) > lapsed {
            "no answer"
        } else {
            &self.outcome
        }
    }

    /// Batch size and how long the call took, such as `12 operations, dry
    /// run, 34 s`.
    pub fn details(&self) -> String {
        self.details_with(|secs| format!("{secs} s"))
    }

    /// `details`, with the seconds the call took shown by `duration`.
    pub(crate) fn details_with(&self, duration: impl Fn(u64) -> String) -> String {
        let mut parts = Vec::new();
        if let Some(operations) = self.operations {
            parts.push(format!(
                "{operations} operation{}",
                if operations == 1 { "" } else { "s" }
            ));
        }
        if self.dry_run {
            parts.push("dry run".to_owned());
        }
        if let Some(finished) = self.finished_at {
            let secs = finished.saturating_sub(self.at) / 1000;
            if secs > 0 {
                parts.push(duration(secs));
            }
        }
        parts.join(", ")
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Line {
    Call(ActivityEntry),
    #[serde(rename_all = "camelCase")]
    Decision {
        request_id: String,
        outcome: String,
        at: u64,
    },
}

#[derive(Default)]
struct State {
    /// Oldest call first.
    entries: VecDeque<ActivityEntry>,
    /// Final answers by request ID, oldest first; the first answer wins.
    decisions: VecDeque<(String, String, u64)>,
    lines: usize,
    /// The file ends partway through a line, as after a crash.
    unterminated: bool,
}

impl State {
    fn decision(&self, request_id: &str) -> Option<(&str, u64)> {
        self.decisions
            .iter()
            .find(|(id, ..)| id == request_id)
            .map(|(_, outcome, at)| (outcome.as_str(), *at))
    }
}

#[derive(Default)]
pub(crate) struct Activity {
    /// `None` keeps the record in memory only (tests).
    path: Option<PathBuf>,
    state: Mutex<State>,
}

impl Activity {
    /// Reads the record in `data_dir`, skipping lines that do not parse
    /// (such as one cut short by a crash).
    pub fn load(data_dir: &Path) -> io::Result<Self> {
        let path = data_dir.join(FILE);
        let mut state = State::default();
        match store::read_private(&path, 0o077) {
            Ok(contents) => {
                state.unterminated = contents.last().is_some_and(|&b| b != b'\n');
                for line in contents.split(|&b| b == b'\n') {
                    if line.is_empty() {
                        continue;
                    }
                    state.lines += 1;
                    match serde_json::from_slice(line) {
                        Ok(line) => apply(&mut state, line),
                        Err(err) => tracing::warn!(%err, "skipping an unreadable activity line"),
                    }
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        Ok(Self {
            path: Some(path),
            state: Mutex::new(state),
        })
    }

    /// Records a call once its first answer is known.
    pub fn record_call(&self, call: Started<'_>, result: &Result<CallOutcome, CallError>) {
        let (outcome, request_id) = match result {
            Ok(CallOutcome::Done(_)) => ("done".to_owned(), None),
            Ok(CallOutcome::Pending(id)) => ("waiting".to_owned(), Some(id.clone())),
            Err(err) => (code(err), None),
        };
        let mut state = self.state.lock().unwrap();
        let mut entry = ActivityEntry {
            at: call.at,
            caller: call.caller.to_owned(),
            instance_id: call.instance_id.to_owned(),
            target: call.target,
            tool: call.tool.to_owned(),
            finished_at: request_id.is_none().then(now_ms),
            outcome,
            operations: call.operations,
            dry_run: call.dry_run,
            request_id,
        };
        // An answer that came first: the line saved holds the final outcome.
        if let Some(id) = &entry.request_id
            && let Some((outcome, at)) = state.decision(id)
        {
            entry.outcome = outcome.to_owned();
            entry.finished_at = Some(at);
        }
        self.write(&mut state, Line::Call(entry));
    }

    /// Records the final answer to approval request `request_id`.
    pub fn record_decision(&self, request_id: &str, result: &Result<serde_json::Value, CallError>) {
        let outcome = match result {
            Ok(_) => "done".to_owned(),
            Err(err) => code(err),
        };
        let mut state = self.state.lock().unwrap();
        self.write(
            &mut state,
            Line::Decision {
                request_id: request_id.to_owned(),
                outcome,
                at: now_ms(),
            },
        );
    }

    /// Up to `limit` calls, newest first.
    pub fn recent(&self, limit: usize) -> Vec<ActivityEntry> {
        let state = self.state.lock().unwrap();
        state.entries.iter().rev().take(limit).cloned().collect()
    }

    /// Applies `line` and saves it. Saving is best effort: a failed write
    /// never fails the call. Every `MAX_ENTRIES` lines the file is rewritten
    /// to the calls kept, whether or not the last rewrite worked.
    fn write(&self, state: &mut State, line: Line) {
        let json = serde_json::to_string(&line).expect("activity lines always serialize");
        apply(state, line);
        let Some(path) = &self.path else {
            return;
        };
        state.lines += 1;
        if state.lines > 2 * MAX_ENTRIES {
            state.lines = state.entries.len();
            match rewrite(path, &state.entries) {
                Ok(()) => {
                    state.unterminated = false;
                    return;
                }
                Err(err) => tracing::warn!(%err, "could not rewrite the activity record"),
            }
        }
        let separator = if state.unterminated { "\n" } else { "" };
        match append(path, &format!("{separator}{json}\n")) {
            Ok(()) => state.unterminated = false,
            Err(err) => {
                // Part of the line may have been written; start the next on
                // a new line (replay skips a blank one).
                state.unterminated = true;
                tracing::warn!(%err, "could not save the activity record");
            }
        }
    }
}

fn apply(state: &mut State, line: Line) {
    match line {
        Line::Call(entry) => {
            // Calls are recorded when they are answered; keep them in the
            // order they were made.
            let at = entry.at;
            let i = state.entries.partition_point(|e| e.at <= at);
            state.entries.insert(i, entry);
            while state.entries.len() > MAX_ENTRIES {
                state.entries.pop_front();
            }
        }
        Line::Decision {
            request_id,
            outcome,
            at,
        } => {
            if state.decision(&request_id).is_some() {
                return;
            }
            for entry in &mut state.entries {
                if entry.request_id.as_deref() == Some(&request_id) && entry.finished_at.is_none() {
                    entry.outcome.clone_from(&outcome);
                    entry.finished_at = Some(at);
                }
            }
            state.decisions.push_back((request_id, outcome, at));
            while state.decisions.len() > MAX_DECISIONS {
                state.decisions.pop_front();
            }
        }
    }
}

fn code(err: &CallError) -> String {
    match err {
        CallError::Offline => "offline".to_owned(),
        CallError::Timeout => "timeout".to_owned(),
        CallError::Disconnected => "disconnected".to_owned(),
        CallError::Busy => "busy".to_owned(),
        CallError::TooLarge => "too_large".to_owned(),
        CallError::Malformed => "malformed".to_owned(),
        CallError::Failed { code, .. } => serde_json::to_value(code)
            .ok()
            .and_then(|code| code.as_str().map(str::to_owned))
            .unwrap_or_else(|| "failed".to_owned()),
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn options() -> std::fs::OpenOptions {
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options
}

fn append(path: &Path, text: &str) -> io::Result<()> {
    let mut file = options().append(true).create(true).open(path)?;
    file.write_all(text.as_bytes())
}

/// Replaces the file with one line per kept call.
fn rewrite(path: &Path, entries: &VecDeque<ActivityEntry>) -> io::Result<()> {
    let temp = path.with_extension("jsonl.tmp");
    match std::fs::remove_file(&temp) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    let mut contents = String::new();
    for entry in entries {
        let line = serde_json::to_string(&Line::Call(entry.clone()))
            .expect("activity lines always serialize");
        contents.push_str(&line);
        contents.push('\n');
    }
    let mut file = options().create_new(true).open(&temp)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use surftap_protocol::ToolErrorCode;

    use super::*;

    fn call(
        activity: &Activity,
        tool: &str,
        args: serde_json::Value,
        result: Result<CallOutcome, CallError>,
    ) {
        let mut started = Started::new("tgt_a", "mini/brave/main".to_owned(), tool, "agent", &args);
        started.at = 1;
        activity.record_call(started, &result);
    }

    #[test]
    fn records_outcomes_and_batch_counts_but_no_arguments() {
        let activity = Activity::default();
        call(
            &activity,
            "bookmarks_search",
            json!({"query": "secret words"}),
            Ok(CallOutcome::Done(json!({}))),
        );
        call(
            &activity,
            "bookmarks_batch",
            json!({"operations": [{"op": "delete"}, {"op": "create", "title": "Bank"}], "dryRun": true}),
            Err(CallError::Failed {
                code: ToolErrorCode::Denied,
                message: "no".to_owned(),
            }),
        );
        call(
            &activity,
            "bookmarks_get",
            json!({}),
            Err(CallError::Offline),
        );
        let recent = activity.recent(10);
        let outcomes: Vec<_> = recent.iter().map(|e| e.outcome.as_str()).collect();
        assert_eq!(outcomes, ["offline", "denied", "done"]);
        assert_eq!((recent[1].operations, recent[1].dry_run), (Some(2), true));
        assert_eq!((recent[2].operations, recent[2].dry_run), (None, false));
        assert!(recent.iter().all(|e| e.finished_at.is_some()));
        let saved = serde_json::to_string(&recent).unwrap();
        assert!(
            !saved.contains("secret") && !saved.contains("Bank"),
            "{saved}"
        );
        assert_eq!(activity.recent(1).len(), 1);
    }

    fn pending(activity: &Activity, id: &str) {
        call(
            activity,
            "bookmarks_delete",
            json!({}),
            Ok(CallOutcome::Pending(id.to_owned())),
        );
    }

    fn outcomes(activity: &Activity) -> Vec<String> {
        activity.recent(10).into_iter().map(|e| e.outcome).collect()
    }

    #[test]
    fn decisions_finish_every_call_on_their_request_in_any_order() {
        let activity = Activity::default();
        pending(&activity, "apr_1");
        assert_eq!(activity.recent(1)[0].finished_at, None);
        activity.record_decision("apr_1", &Ok(json!({})));
        pending(&activity, "apr_1");
        assert_eq!(
            outcomes(&activity),
            ["done", "done"],
            "a retry recorded after the answer"
        );
        activity.record_decision("apr_1", &Err(CallError::Disconnected));
        pending(&activity, "apr_1");
        assert_eq!(outcomes(&activity), ["done"; 3], "the first answer wins");
        assert!(activity.recent(10).iter().all(|e| e.finished_at.is_some()));

        let early = Activity::default();
        let expired = CallError::Failed {
            code: ToolErrorCode::Expired,
            message: String::new(),
        };
        early.record_decision("apr_2", &Err(expired));
        pending(&early, "apr_2");
        pending(&early, "apr_2");
        assert_eq!(
            outcomes(&early),
            ["expired", "expired"],
            "answers that came first"
        );
    }

    #[test]
    fn calls_stay_in_the_order_they_were_made() {
        let activity = Activity::default();
        for at in [5, 3, 5, 4] {
            let mut started = Started::new(
                "tgt_a",
                at.to_string(),
                "bookmarks_get",
                "agent",
                &json!({}),
            );
            started.at = at;
            activity.record_call(started, &Ok(CallOutcome::Done(json!({}))));
        }
        let order: Vec<String> = activity.recent(10).into_iter().map(|e| e.target).collect();
        assert_eq!(order, ["5", "5", "4", "3"]);
    }

    #[test]
    fn shows_lapsed_waits_and_details() {
        let activity = Activity::default();
        call(
            &activity,
            "bookmarks_batch",
            json!({"operations": [{}], "dryRun": true}),
            Ok(CallOutcome::Pending("apr_1".to_owned())),
        );
        let waiting = &activity.recent(1)[0];
        assert_eq!(waiting.status(2), "waiting");
        let lapsed = 2 + crate::approvals::APPROVAL_TTL.as_millis() as u64;
        assert_eq!(waiting.status(lapsed), "no answer");
        assert_eq!(waiting.details(), "1 operation, dry run");
        let mut done = waiting.clone();
        done.outcome = "done".to_owned();
        done.finished_at = Some(done.at + 34_000);
        assert_eq!(done.status(lapsed), "done");
        assert_eq!(done.details(), "1 operation, dry run, 34 s");
        done.operations = Some(3);
        done.dry_run = false;
        done.finished_at = Some(done.at + 10);
        assert_eq!(done.details(), "3 operations");
    }

    #[cfg(unix)]
    #[test]
    fn persists_privately_and_survives_a_cut_off_line() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let activity = Activity::load(dir.path()).unwrap();
        pending(&activity, "apr_1");
        activity.record_decision("apr_1", &Err(CallError::Timeout));
        activity.record_decision("apr_2", &Ok(json!({})));
        pending(&activity, "apr_2");
        let path = dir.path().join(FILE);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"type\":\"cut")
            .unwrap();

        let reloaded = Activity::load(dir.path()).unwrap();
        assert_eq!(reloaded.recent(10), activity.recent(10));
        assert_eq!(outcomes(&reloaded), ["done", "timeout"]);
        call(
            &reloaded,
            "bookmarks_get",
            json!({}),
            Ok(CallOutcome::Done(json!({}))),
        );
        let again = Activity::load(dir.path()).unwrap();
        assert_eq!(again.recent(10), reloaded.recent(10));
        assert_eq!(again.recent(10).len(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn compacts_and_keeps_answers_that_came_first() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let activity = Activity::load(dir.path()).unwrap();
        for _ in 0..MAX_ENTRIES {
            call(
                &activity,
                "bookmarks_get",
                json!({}),
                Ok(CallOutcome::Done(json!({}))),
            );
        }
        activity.state.lock().unwrap().lines = 2 * MAX_ENTRIES;
        // The answer triggers the rewrite before its call is recorded.
        activity.record_decision("apr_1", &Err(CallError::Offline));
        pending(&activity, "apr_1");
        let path = dir.path().join(FILE);
        let lines = std::fs::read_to_string(&path).unwrap().lines().count();
        assert_eq!(lines, MAX_ENTRIES + 1);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let reloaded = Activity::load(dir.path()).unwrap();
        assert_eq!(reloaded.recent(MAX_ENTRIES + 1).len(), MAX_ENTRIES);
        let newest = &reloaded.recent(1)[0];
        assert_eq!(
            (newest.outcome.as_str(), newest.request_id.as_deref()),
            ("offline", Some("apr_1"))
        );
    }
}
