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
//! - **Page headers**: every response forbids framing (clickjacking), MIME
//!   sniffing and referrers, and the content security policy lets only the
//!   app's own scripts run, so a `javascript:` link an agent slipped into its
//!   output cannot execute in Hangar's page.

use axum::extract::Request;
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// The header every changing request must carry.
pub const CSRF_HEADER: &str = "x-hangar";

/// Only the app's own files run; inline `style` attributes stay allowed.
pub const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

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
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    res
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
