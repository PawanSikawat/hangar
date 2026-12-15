//! Keep the app local.
//!
//! Hangar listens on loopback, but a web page in the browser can still send
//! requests to `127.0.0.1`. Two rules close that door:
//!
//! - **Host check** (DNS rebinding): only `localhost`, `127.0.0.1` and `[::1]`
//!   are accepted as the `Host`.
//! - **Header check** (cross-site requests): every request that changes
//!   something must carry `X-Hangar: 1`. Browsers cannot add a custom header to a
//!   cross-origin request without a CORS preflight, which this server never
//!   answers, so only the app's own page can send it.

use axum::extract::Request;
use axum::http::{Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// The header every changing request must carry.
pub const CSRF_HEADER: &str = "x-hangar";

fn host_is_local(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().map(|h| format!("[{h}]")).unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default().to_string(),
    };
    matches!(name.as_str(), "localhost" | "127.0.0.1" | "[::1]")
}

pub async fn local_only(req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default();
    if !host_is_local(host) {
        return (StatusCode::FORBIDDEN, "Hangar only answers requests addressed to localhost.").into_response();
    }
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe && req.headers().get(CSRF_HEADER).and_then(|v| v.to_str().ok()) != Some("1") {
        return (StatusCode::FORBIDDEN, "Missing the X-Hangar header.").into_response();
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::host_is_local;

    #[test]
    fn only_loopback_hosts_are_local() {
        for ok in ["localhost", "localhost:7878", "127.0.0.1:7878", "[::1]:7878", "[::1]"] {
            assert!(host_is_local(ok), "{ok}");
        }
        for bad in ["", "evil.com", "127.0.0.1.evil.com:80", "localhost.evil.com", "[::2]:1"] {
            assert!(!host_is_local(bad), "{bad}");
        }
    }
}
