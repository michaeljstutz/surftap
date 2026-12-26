use std::net::Ipv6Addr;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::uri::Authority;
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::Hub;

const LOOPBACK_HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// Rejects requests whose `Host` is not loopback or a configured hostname
/// (DNS rebinding protection). Applied to every route except `/healthz`.
pub async fn require_allowed_host(
    State(hub): State<Arc<Hub>>,
    request: Request,
    next: Next,
) -> Response {
    let allowed = host_name(request.headers())
        .is_some_and(|host| is_loopback(&host) || hub.allowed_hosts.contains(&host));
    if allowed {
        next.run(request).await
    } else {
        (StatusCode::FORBIDDEN, "host not allowed").into_response()
    }
}

/// Browsers attach `Origin` to WebSocket handshakes, and WebSockets bypass
/// CORS, so any page could otherwise reach `/ws`. Only extension origins and
/// non-browser clients (no `Origin`) pass.
pub fn websocket_origin_allowed(headers: &HeaderMap) -> bool {
    match headers.get(header::ORIGIN) {
        None => true,
        Some(origin) => origin.to_str().is_ok_and(|origin| {
            origin.starts_with("chrome-extension://") || origin.starts_with("moz-extension://")
        }),
    }
}

pub(crate) fn is_loopback(host: &str) -> bool {
    LOOPBACK_HOSTS.contains(&host)
}

/// Lowercased host from a single, well-formed `Host` header (hostname plus
/// optional numeric port); IPv6 literals keep their brackets.
pub(crate) fn host_name(headers: &HeaderMap) -> Option<String> {
    let mut values = headers.get_all(header::HOST).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let authority: Authority = value.to_str().ok()?.parse().ok()?;
    let host = authority.host();
    // Rejects userinfo (host is not a prefix) and anything but `:<u16>` after it.
    let rest = authority.as_str().strip_prefix(host)?;
    let valid = !host.is_empty()
        && (rest.is_empty() || rest.strip_prefix(':').is_some_and(is_port))
        && (!host.starts_with('[')
            || host
                .strip_prefix('[')
                .and_then(|ip| ip.strip_suffix(']'))
                .is_some_and(|ip| ip.parse::<Ipv6Addr>().is_ok()));
    valid.then(|| host.to_ascii_lowercase())
}

fn is_port(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit()) && text.parse::<u16>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(name: header::HeaderName, value: &str) -> HeaderMap {
        let mut map = HeaderMap::new();
        map.insert(name, HeaderValue::from_str(value).unwrap());
        map
    }

    #[test]
    fn host_name_strips_port_and_lowercases() {
        let cases = [
            ("localhost:47831", Some("localhost")),
            ("LocalHost", Some("localhost")),
            ("127.0.0.1:1", Some("127.0.0.1")),
            ("[::1]:47831", Some("[::1]")),
            ("[::1]", Some("[::1]")),
            ("hub.example.ts.net", Some("hub.example.ts.net")),
            (":80", None),
            ("localhost:invalid", None),
            ("localhost:99999", None),
            ("localhost:+80", None),
            ("localhost:", None),
            ("localhost:80:90", None),
            ("[::1].example", None),
            ("[::1]:80:90", None),
            ("[not-ip]", None),
            ("user@localhost", None),
            ("evil.example/localhost", None),
        ];
        for (input, expected) in cases {
            assert_eq!(
                host_name(&headers(header::HOST, input)).as_deref(),
                expected,
                "{input}"
            );
        }
        assert_eq!(host_name(&HeaderMap::new()), None);

        let mut duplicate = headers(header::HOST, "localhost");
        duplicate.append(header::HOST, HeaderValue::from_static("localhost"));
        assert_eq!(host_name(&duplicate), None);
    }

    #[test]
    fn only_extension_origins_pass() {
        assert!(websocket_origin_allowed(&HeaderMap::new()));
        for origin in ["chrome-extension://abc", "moz-extension://0000-1111"] {
            assert!(
                websocket_origin_allowed(&headers(header::ORIGIN, origin)),
                "{origin}"
            );
        }
        for origin in [
            "https://evil.example",
            "http://localhost:3000",
            "null",
            "file://",
        ] {
            assert!(
                !websocket_origin_allowed(&headers(header::ORIGIN, origin)),
                "{origin}"
            );
        }
    }
}
