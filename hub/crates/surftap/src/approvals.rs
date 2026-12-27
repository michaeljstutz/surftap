//! Calls waiting for the user's approval in a browser. The hub only relays:
//! the browser shows the prompt and decides. Requests live in memory, so a
//! hub restart forgets them (the browser drops its prompts when the
//! connection closes).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use data_encoding::BASE32_NOPAD;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::CallError;
use crate::activity::Activity;

/// How long one MCP call waits for a decision before answering
/// `approval_pending`; under the ~60 seconds many clients and proxies allow.
pub const APPROVAL_HOLD: Duration = Duration::from_secs(45);

/// How long the hub keeps a request: the browser's 10-minute prompt plus
/// time for an approved call to run and its answer to arrive.
pub const APPROVAL_TTL: Duration =
    Duration::from_secs(10 * 60).saturating_add(crate::MAX_CALL_TIMEOUT);

/// Bytes of requests and answers the hub keeps at once, and how many
/// requests. Past either, the oldest answered requests go first, then the
/// oldest waiting ones.
const MAX_BYTES: usize = 64 << 20;
const MAX_REQUESTS: usize = 1024;
/// What a request costs beyond its strings and answer.
const REQUEST_OVERHEAD: usize = 256;

type Outcome = Option<Result<serde_json::Value, CallError>>;

struct Request {
    instance_id: String,
    /// The browser's ID for its prompt.
    browser_request_id: String,
    tool: String,
    /// The MCP token that made the call; only it may pick up the answer.
    caller: String,
    /// As the browser reported it, ISO 8601.
    expires_at: String,
    removed_at: Instant,
    /// Bytes held: overhead, strings, and the answer once there is one.
    size: usize,
    outcome: watch::Sender<Outcome>,
}

/// What a wait for a decision found.
pub(crate) enum Waited {
    Done(Result<serde_json::Value, CallError>),
    Pending {
        expires_at: String,
    },
    /// No such request for this caller: wrong ID, expired, or the hub
    /// restarted.
    Unknown,
}

/// A request as the MCP layer reports it.
pub(crate) struct RequestInfo {
    pub instance_id: String,
    pub tool: String,
}

#[derive(Default)]
pub(crate) struct Approvals {
    requests: Mutex<HashMap<String, Request>>,
    activity: Arc<Activity>,
}

impl Approvals {
    pub fn new(activity: Arc<Activity>) -> Self {
        Self {
            requests: Mutex::default(),
            activity,
        }
    }

    /// Records a pending call and returns the hub's request ID, and whether
    /// it is new. A retry the browser folded into an existing prompt gets
    /// that prompt's ID.
    pub fn open(
        &self,
        instance_id: &str,
        browser_request_id: &str,
        tool: &str,
        caller: &str,
        expires_at: &str,
    ) -> (String, bool) {
        let mut requests = self.requests.lock().unwrap();
        let now = Instant::now();
        prune(&mut requests, now);
        // Only a prompt still open can be joined; a reused browser ID after
        // a decision is a new request.
        if let Some((id, _)) = requests.iter().find(|(_, request)| {
            request.instance_id == instance_id
                && request.browser_request_id == browser_request_id
                && request.caller == caller
                && request.outcome.borrow().is_none()
        }) {
            return (id.clone(), false);
        }
        let id = new_request_id();
        requests.insert(
            id.clone(),
            Request {
                instance_id: instance_id.to_owned(),
                browser_request_id: browser_request_id.to_owned(),
                tool: tool.to_owned(),
                caller: caller.to_owned(),
                expires_at: expires_at.to_owned(),
                removed_at: now + APPROVAL_TTL,
                size: REQUEST_OVERHEAD
                    + instance_id.len()
                    + browser_request_id.len()
                    + tool.len()
                    + caller.len()
                    + expires_at.len(),
                outcome: watch::Sender::new(None),
            },
        );
        evict(&mut requests, &id);
        (id, true)
    }

    /// Stores the browser's final answer; later answers are ignored.
    pub fn resolve(&self, id: &str, result: Result<serde_json::Value, CallError>) {
        let mut requests = self.requests.lock().unwrap();
        let Some(request) = requests.get_mut(id) else {
            return;
        };
        if request.outcome.borrow().is_some() {
            return;
        }
        request.size += match &result {
            Ok(value) => serde_json::to_vec(value).map_or(0, |json| json.len()),
            Err(err) => format!("{err:?}").len(),
        };
        let recorded = match &result {
            Ok(_) => Ok(serde_json::Value::Null),
            Err(err) => Err(err.clone()),
        };
        request.outcome.send_replace(Some(result));
        evict(&mut requests, id);
        drop(requests);
        self.activity.record_decision(id, &recorded);
    }

    /// Drops expired requests; runs on a timer as well as on `open`, so an
    /// idle hub does not keep old results.
    pub fn prune(&self) {
        prune(&mut self.requests.lock().unwrap(), Instant::now());
    }

    /// Whether `id` still waits for the browser's answer.
    pub fn waiting(&self, id: &str) -> bool {
        self.requests
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|request| {
                request.removed_at > Instant::now() && request.outcome.borrow().is_none()
            })
    }

    pub fn info(&self, id: &str, caller: &str) -> Option<RequestInfo> {
        let requests = self.requests.lock().unwrap();
        let request = requests
            .get(id)
            .filter(|request| request.caller == caller)?;
        Some(RequestInfo {
            instance_id: request.instance_id.clone(),
            tool: request.tool.clone(),
        })
    }

    /// The tool request `id` is for, while it still waits for an answer.
    pub fn waiting_tool(&self, id: &str) -> Option<String> {
        let requests = self.requests.lock().unwrap();
        requests
            .get(id)
            .filter(|request| {
                request.removed_at > Instant::now() && request.outcome.borrow().is_none()
            })
            .map(|request| request.tool.clone())
    }

    /// Waits up to `hold` for the answer to `caller`'s request `id`.
    pub async fn wait(&self, id: &str, caller: &str, hold: Duration) -> Waited {
        let (mut outcome, expires_at) = {
            let requests = self.requests.lock().unwrap();
            match requests.get(id) {
                Some(request)
                    if request.caller == caller && request.removed_at > Instant::now() =>
                {
                    (request.outcome.subscribe(), request.expires_at.clone())
                }
                _ => return Waited::Unknown,
            }
        };
        let done = tokio::time::timeout(hold, outcome.wait_for(Option::is_some)).await;
        match done {
            Ok(Ok(result)) => Waited::Done(result.clone().expect("waited for an outcome")),
            // The request was removed while waiting.
            Ok(Err(_)) => Waited::Unknown,
            Err(_) => Waited::Pending { expires_at },
        }
    }
}

/// Drops the oldest requests, answered ones first, until the table fits its
/// limits. `keep` (the request just added or answered) stays.
fn evict(requests: &mut HashMap<String, Request>, keep: &str) {
    let mut total: usize = requests.values().map(|request| request.size).sum();
    while total > MAX_BYTES || requests.len() > MAX_REQUESTS {
        let Some(oldest) = requests
            .iter()
            .filter(|(id, _)| *id != keep)
            .min_by_key(|(_, request)| (request.outcome.borrow().is_none(), request.removed_at))
            .map(|(id, _)| id.clone())
        else {
            break;
        };
        total -= requests.remove(&oldest).map_or(0, |request| request.size);
    }
}

fn prune(requests: &mut HashMap<String, Request>, now: Instant) {
    requests.retain(|_, request| request.removed_at > now);
}

fn new_request_id() -> String {
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes).expect("OS random number generator unavailable");
    format!("apr_{}", BASE32_NOPAD.encode(&bytes).to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn requests_resolve_once_for_their_caller_and_expire() {
        let approvals = Approvals::default();
        let id = approvals
            .open("tgt_a", "r1", "bookmarks_get", "agent", "later")
            .0;
        assert!(id.starts_with("apr_"));
        assert_eq!(
            approvals
                .open("tgt_a", "r1", "bookmarks_get", "agent", "later")
                .0,
            id
        );
        assert_ne!(
            approvals
                .open("tgt_b", "r1", "bookmarks_get", "agent", "later")
                .0,
            id
        );
        assert_ne!(
            approvals
                .open("tgt_a", "r1", "bookmarks_get", "other", "later")
                .0,
            id
        );

        assert!(matches!(
            approvals.wait(&id, "agent", APPROVAL_HOLD).await,
            Waited::Pending { expires_at } if expires_at == "later"
        ));
        assert!(matches!(
            approvals.wait(&id, "other", APPROVAL_HOLD).await,
            Waited::Unknown
        ));
        assert!(approvals.info(&id, "other").is_none());
        assert_eq!(approvals.info(&id, "agent").unwrap().tool, "bookmarks_get");
        assert!(approvals.waiting(&id));
        assert_eq!(
            approvals.waiting_tool(&id).as_deref(),
            Some("bookmarks_get")
        );

        approvals.resolve(&id, Ok(json!(1)));
        assert!(approvals.waiting_tool(&id).is_none());
        approvals.resolve(&id, Ok(json!(2)));
        assert!(!approvals.waiting(&id));
        assert_ne!(
            approvals
                .open("tgt_a", "r1", "bookmarks_get", "agent", "later")
                .0,
            id
        );
        assert!(
            matches!(approvals.wait(&id, "agent", APPROVAL_HOLD).await, Waited::Done(Ok(v)) if v == json!(1))
        );

        tokio::time::advance(APPROVAL_TTL).await;
        assert!(matches!(
            approvals.wait(&id, "agent", APPROVAL_HOLD).await,
            Waited::Unknown
        ));
        approvals.prune();
        assert!(approvals.info(&id, "agent").is_none());
    }

    #[test]
    fn the_table_caps_requests_and_drops_answered_ones_first() {
        let approvals = Approvals::default();
        let (waiting, new) = approvals.open("tgt_a", "w", "t", "agent", "later");
        assert!(new);
        assert!(!approvals.open("tgt_a", "w", "t", "agent", "later").1);
        let answered = approvals.open("tgt_a", "a", "t", "agent", "later").0;
        approvals.resolve(
            &answered,
            Err(CallError::Failed {
                code: surftap_protocol::ToolErrorCode::Denied,
                message: "the user denied this request".into(),
            }),
        );
        for i in 0..MAX_REQUESTS - 1 {
            approvals.open("tgt_a", &format!("r{i}"), "t", "agent", "later");
        }
        assert!(approvals.info(&answered, "agent").is_none());
        assert!(approvals.info(&waiting, "agent").is_some());
        approvals.open("tgt_a", "one more", "t", "agent", "later");
        assert!(approvals.info(&waiting, "agent").is_none());
        assert_eq!(approvals.requests.lock().unwrap().len(), MAX_REQUESTS);
    }

    #[test]
    fn answered_results_stay_under_the_memory_budget() {
        let approvals = Approvals::default();
        let big = json!("x".repeat(MAX_BYTES / 4));
        let ids: Vec<String> = (0..4)
            .map(|i| {
                approvals
                    .open("tgt_a", &format!("r{i}"), "t", "agent", "later")
                    .0
            })
            .collect();
        for id in &ids[..3] {
            approvals.resolve(id, Ok(big.clone()));
        }
        assert!(
            ids[..3]
                .iter()
                .all(|id| approvals.info(id, "agent").is_some())
        );
        approvals.resolve(&ids[3], Ok(big));
        // The oldest answer went; the newest stays.
        assert!(approvals.info(&ids[0], "agent").is_none());
        assert!(
            ids[1..]
                .iter()
                .all(|id| approvals.info(id, "agent").is_some())
        );
    }
}
