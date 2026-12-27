//! `surftap mcp`: relays an MCP client's JSON-RPC messages, one per line on
//! stdio, to the hub's Streamable HTTP endpoint. The hub answers in
//! stateless JSON mode, so each request is one POST and needs no session.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use reqwest::{StatusCode, Url, header};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinSet;

use crate::client::is_loopback;

/// JSON-RPC's code for a line that is not JSON.
const PARSE_ERROR: i64 = -32700;
/// JSON-RPC's code for a message the bridge will not send on.
const INVALID_REQUEST: i64 = -32600;
/// The code for the bridge's own failures, from the implementation-defined
/// server error range.
const BRIDGE_ERROR: i64 = -32000;
/// Longest message relayed; far more than the largest batch needs.
const MAX_LINE: usize = 16 << 20;
/// Requests relayed at once; later lines wait. Enough that a few calls
/// waiting for approval leave room for pings and other requests.
const MAX_IN_FLIGHT: usize = 32;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The hub's longest call, plus room for the network.
const REQUEST_TIMEOUT: Duration = crate::MAX_CALL_TIMEOUT.saturating_add(Duration::from_secs(30));

/// The token from `--token-file` if given, else `SURFTAP_TOKEN`; never from
/// the command line, where other users could read it.
pub fn token(file: Option<&Path>, env: Option<String>) -> Result<String, String> {
    let token = match file {
        Some(path) => std::fs::read_to_string(path)
            .map_err(|err| format!("cannot read token file {}: {err}", path.display()))?,
        None => env.ok_or("set SURFTAP_TOKEN or pass --token-file")?,
    };
    let token = token.trim();
    if !token.starts_with("stp_") || token.contains(char::is_whitespace) {
        return Err("the token must be one stp_ token from `surftap tokens create`".into());
    }
    Ok(token.to_owned())
}

pub struct Bridge {
    client: reqwest::Client,
    endpoint: Url,
    token: String,
    /// The protocol version `initialize` settled on, sent with later
    /// requests as Streamable HTTP asks.
    protocol: std::sync::Mutex<Option<String>>,
}

/// One line of input.
enum Line {
    Message(String),
    Invalid(&'static str),
}

impl Bridge {
    /// A bridge to the hub at `hub`, and a warning to show when the token
    /// would cross the network unencrypted.
    pub fn new(hub: &str, token: String) -> Result<(Self, Option<String>), String> {
        // The URL shows up in errors and warnings, so it may hold no secret.
        let base = Url::parse(hub).map_err(|err| format!("invalid hub URL: {err}"))?;
        if !matches!(base.scheme(), "http" | "https") {
            return Err("hub URL must be http:// or https://".into());
        }
        if !base.username().is_empty() || base.password().is_some() {
            return Err("hub URL must not hold a user name or password".into());
        }
        let endpoint = base
            .join("/mcp")
            .map_err(|err| format!("invalid hub URL: {err}"))?;
        let warning = (base.scheme() == "http" && !is_loopback(&base)).then(|| {
            format!(
                "warning: {hub} uses plain HTTP to a non-loopback host, so the token and \
                 every result cross the network unencrypted; serve the hub behind TLS"
            )
        });
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            // A redirect would carry the call, bookmarks and all, elsewhere.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|err| format!("cannot set up HTTP: {err}"))?;
        let bridge = Bridge {
            client,
            endpoint,
            token,
            protocol: std::sync::Mutex::new(None),
        };
        Ok((bridge, warning))
    }

    /// Relays every line of `input` until it ends, writing each reply to
    /// `output` as one line. Requests run side by side, so one waiting for
    /// the user's approval holds up nothing else. Stops at the first
    /// failure to write, so nothing more runs once replies cannot be sent.
    pub async fn run<R, W>(self, input: R, output: W) -> std::io::Result<()>
    where
        R: AsyncBufRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let bridge = Arc::new(self);
        let output = Arc::new(Mutex::new(output));
        // Reading a line is not safe to cancel, so it runs on its own.
        let (lines, mut incoming) = mpsc::channel(1);
        let reader = tokio::spawn(read_lines(input, lines));
        let mut tasks = JoinSet::new();
        let mut open = true;
        while open || !tasks.is_empty() {
            tokio::select! {
                Some(done) = tasks.join_next() => {
                    if let Err(err) = done.map_err(std::io::Error::other).and_then(|r| r) {
                        reader.abort();
                        return Err(err);
                    }
                }
                line = incoming.recv(), if open && tasks.len() < MAX_IN_FLIGHT => {
                    let line = match line {
                        None => {
                            open = false;
                            continue;
                        }
                        Some(Err(err)) => return Err(err),
                        Some(Ok(line)) => line,
                    };
                    let (bridge, output) = (bridge.clone(), output.clone());
                    tasks.spawn(async move {
                        let reply = match line {
                            Line::Message(text) => bridge.forward(&text).await,
                            Line::Invalid(why) => Some(error(&Value::Null, INVALID_REQUEST, why)),
                        };
                        let Some(reply) = reply else { return Ok(()) };
                        let mut output = output.lock().await;
                        output.write_all(reply.as_bytes()).await?;
                        output.write_all(b"\n").await?;
                        output.flush().await
                    });
                }
            }
        }
        Ok(())
    }

    /// The reply to send back for one message from the client, if any.
    async fn forward(&self, line: &str) -> Option<String> {
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(err) => {
                return Some(error(
                    &Value::Null,
                    PARSE_ERROR,
                    &format!("parse error: {err}"),
                ));
            }
        };
        let mut request = self
            .client
            .post(self.endpoint.clone())
            .bearer_auth(&self.token)
            .header(header::ACCEPT, "application/json, text/event-stream")
            .json(&message);
        if let Some(version) = self.protocol.lock().expect("not poisoned").clone() {
            request = request.header("mcp-protocol-version", version);
        }
        let sent = request.send().await;
        // Only a request gets a reply; for anything else the hub's answer,
        // whatever it is, goes nowhere.
        let id = message
            .get("id")
            .filter(|_| message.get("method").is_some())?;
        let fail = |text: String| Some(error(id, BRIDGE_ERROR, &text));
        let response = match sent {
            Ok(response) => response,
            Err(err) => return fail(self.failure(&err)),
        };
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            return fail(
                "the SurfTap hub refused the token; check SURFTAP_TOKEN or --token-file".into(),
            );
        }
        if !status.is_success() {
            // Not the body: a proxy could echo the token back in it.
            return fail(format!("the SurfTap hub answered {status}"));
        }
        let event_stream = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream"));
        let body = match response.text().await {
            Ok(body) => body,
            Err(err) => return fail(self.failure(&err)),
        };
        let payloads: Vec<&str> = if event_stream {
            body.lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(str::trim)
                .collect()
        } else {
            vec![body.as_str()]
        };
        // The answer to this request; anything else the hub sends along is
        // for a session the bridge does not keep.
        let Some(reply) = payloads
            .into_iter()
            .filter_map(|payload| serde_json::from_str::<Value>(payload).ok())
            .find(|reply| answers(reply, id))
        else {
            return fail("the SurfTap hub did not answer this request".into());
        };
        if message.get("method") == Some(&json!("initialize"))
            && let Some(version) = reply
                .pointer("/result/protocolVersion")
                .and_then(Value::as_str)
        {
            *self.protocol.lock().expect("not poisoned") = Some(version.to_owned());
        }
        Some(reply.to_string())
    }

    fn failure(&self, err: &reqwest::Error) -> String {
        if err.is_timeout() {
            format!(
                "the SurfTap hub at {} did not answer in time",
                self.endpoint
            )
        } else {
            format!("cannot reach the SurfTap hub at {}: {err}", self.endpoint)
        }
    }
}

/// Sends each line of `input` to `lines` until it ends or the receiver
/// goes away. A line over `MAX_LINE` is skipped, not held in memory.
async fn read_lines<R: AsyncBufRead + Unpin>(
    mut input: R,
    lines: mpsc::Sender<std::io::Result<Line>>,
) {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let buf = match input.fill_buf().await {
            Ok(buf) => buf,
            Err(err) => {
                let _ = lines.send(Err(err)).await;
                return;
            }
        };
        let (end, taken) = match buf.iter().position(|&b| b == b'\n') {
            Some(at) => (true, at + 1),
            None if buf.is_empty() => (true, 0),
            None => (false, buf.len()),
        };
        let chunk = &buf[..taken.min(buf.len())];
        let chunk = chunk.strip_suffix(b"\n").unwrap_or(chunk);
        if !too_long {
            if line.len() + chunk.len() > MAX_LINE {
                too_long = true;
                line = Vec::new();
            } else {
                line.extend_from_slice(chunk);
            }
        }
        let eof = buf.is_empty();
        input.consume(taken);
        if end {
            let message = if too_long {
                Some(Line::Invalid("message longer than 16 MiB"))
            } else {
                let text = std::mem::take(&mut line);
                match String::from_utf8(text) {
                    Ok(text) if text.trim().is_empty() => None,
                    Ok(text) => Some(Line::Message(text)),
                    Err(_) => Some(Line::Invalid("message is not UTF-8")),
                }
            };
            too_long = false;
            if let Some(message) = message
                && lines.send(Ok(message)).await.is_err()
            {
                return;
            }
            if eof {
                return;
            }
        }
    }
}

/// Whether `reply` is a JSON-RPC response to request `id`: exactly one of
/// a result or a well-formed error.
fn answers(reply: &Value, id: &Value) -> bool {
    let well_formed = match (reply.get("result"), reply.get("error")) {
        (Some(_), None) => true,
        (None, Some(error)) => {
            error.get("code").is_some_and(Value::is_i64)
                && error.get("message").is_some_and(Value::is_string)
        }
        _ => false,
    };
    well_formed && reply.get("jsonrpc") == Some(&json!("2.0")) && reply.get("id") == Some(id)
}

fn error(id: &Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_token_from_the_file_before_the_environment() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        std::fs::write(&path, "stp_fromfile\n").unwrap();
        assert_eq!(
            token(Some(&path), Some("stp_fromenv".into())).unwrap(),
            "stp_fromfile"
        );
        assert_eq!(
            token(None, Some(" stp_fromenv ".into())).unwrap(),
            "stp_fromenv"
        );
        assert!(token(None, None).unwrap_err().contains("SURFTAP_TOKEN"));
        assert!(
            token(Some(&dir.path().join("missing")), None)
                .unwrap_err()
                .contains("cannot read token file")
        );
        for bad in ["", "hunter2", "stp_a stp_b"] {
            assert!(token(None, Some(bad.into())).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn warns_before_sending_the_token_in_the_clear() {
        let (bridge, warning) = Bridge::new("http://127.0.0.1:47831", "stp_x".into()).unwrap();
        assert_eq!(bridge.endpoint.as_str(), "http://127.0.0.1:47831/mcp");
        assert!(warning.is_none());
        let (_, warning) = Bridge::new("http://hub.example:47831/", "stp_x".into()).unwrap();
        assert!(warning.unwrap().contains("plain HTTP"));
        let (bridge, warning) = Bridge::new("https://hub.example/", "stp_x".into()).unwrap();
        assert_eq!(bridge.endpoint.as_str(), "https://hub.example/mcp");
        assert!(warning.is_none());
        assert!(Bridge::new("ws://127.0.0.1:47831", "stp_x".into()).is_err());
        let err = Bridge::new("http://user:hunter2@127.0.0.1:47831", "stp_x".into())
            .err()
            .unwrap();
        assert!(!err.contains("hunter2"), "{err}");
        assert!(Bridge::new("not a url", "stp_x".into()).is_err());
    }

    #[test]
    fn accepts_only_well_formed_replies() {
        let id = json!(1);
        for good in [
            json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
            json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -1, "message": "no"}}),
        ] {
            assert!(answers(&good, &id), "{good}");
        }
        for bad in [
            json!({"jsonrpc": "2.0", "id": 1, "error": null}),
            json!({"jsonrpc": "2.0", "id": 1, "result": {}, "error": {"code": -1, "message": "no"}}),
            json!({"jsonrpc": "2.0", "id": 1, "error": {"code": "x", "message": "no"}}),
            json!({"jsonrpc": "2.0", "id": 1}),
            json!({"jsonrpc": "1.0", "id": 1, "result": {}}),
            json!({"jsonrpc": "2.0", "id": 2, "result": {}}),
        ] {
            assert!(!answers(&bad, &id), "{bad}");
        }
    }
}
