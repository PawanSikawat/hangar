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
//! - **A session token** (#10): every `/api` request but `GET /api/meta` (which then
//!   answers only the version) and `GET`/`POST /api/session` carries `X-Hangar-Token`, a token only a page
//!   opened with `hangar open` holds (`hangar_engine::authority`). Reaching
//!   loopback is not enough: a run that somehow did could not read drafts or
//!   transcripts, nor act. Changing requests from a browser must also come
//!   from this origin (`Origin`, `Sec-Fetch-Site`).
//! - **Page headers**: every response forbids framing (clickjacking), MIME
//!   sniffing and referrers, and the content security policy lets only the
//!   app's own scripts run, so a `javascript:` link an agent slipped into its
//!   output cannot execute in Hangar's page.
//! - **No stored answers**: every `/api` response says `Cache-Control: no-store`.

use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// The header every changing request must carry.
pub const CSRF_HEADER: &str = "x-hangar";
/// The header carrying the session token.
pub const TOKEN_HEADER: &str = "x-hangar-token";

/// Routes that work without a session: what the locked page needs.
fn open_route(method: &Method, path: &str) -> bool {
    (*method == Method::GET && path == "/api/meta")
        || (*method == Method::GET && path == "/api/session")
        || (*method == Method::POST && path == "/api/session")
}

/// The only requests the menu bar app's session may make (#91): its counts, a capture and the pause switch. Anything else
/// is refused for it, so a stolen app token reads no draft, decides nothing, mints no browser session.
pub const APP_ROUTES: &[(&str, &str)] = &[("GET", "/api/app/status"), ("POST", "/api/items/capture"), ("POST", "/api/pause")];

fn app_route(method: &Method, path: &str) -> bool {
    APP_ROUTES.iter().any(|(m, p)| method.as_str() == *m && path == *p)
}

/// The token in a request's headers.
pub fn token_in(headers: &axum::http::HeaderMap) -> Option<String> {
    headers.get(TOKEN_HEADER).and_then(|v| v.to_str().ok()).map(String::from)
}

/// The token of a request: the header, or (the live feed only, which
/// `EventSource` opens without headers) the `token` query parameter.
pub fn token_of(req: &Request) -> Option<String> {
    if let Some(t) = token_in(req.headers()) {
        return Some(t);
    }
    if req.uri().path() == "/api/events" {
        return query_token(req.uri());
    }
    None
}

/// The live feed's token, from its query (`EventSource` cannot send headers).
pub fn query_token(uri: &axum::http::Uri) -> Option<String> {
    uri.query()?.split('&').find_map(|kv| kv.strip_prefix("token=")).map(String::from)
}

/// A browser's changing request must come from this server's own page.
fn same_origin(req: &Request, host: &str) -> bool {
    let origin_ok = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()).is_none_or(|o| o == format!("http://{host}"));
    let site_ok = req.headers().get("sec-fetch-site").and_then(|v| v.to_str().ok()).is_none_or(|s| s == "same-origin" || s == "none");
    origin_ok && site_ok
}

fn locked() -> Response {
    let body = serde_json::json!({ "error": "Open Hangar from your terminal: run `hangar open`.", "auth": true });
    (StatusCode::FORBIDDEN, axum::Json(body)).into_response()
}

fn app_refused(why: &str) -> Response {
    refused_with(why, &[])
}

fn refused_with(why: &str, tools: &[String]) -> Response {
    (StatusCode::FORBIDDEN, axum::Json(serde_json::json!({ "error": why, "app": true, "tools": tools }))).into_response()
}

/// Only the app's own files run; inline `style` attributes stay allowed.
pub const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// The Host header must be exactly a loopback name, with at most a numeric port.
fn host_is_local(host: &str) -> bool {
    let split = match host.strip_prefix('[') {
        Some(rest) => rest.split_once(']').and_then(|(h, after)| match after.strip_prefix(':') {
            Some(port) => Some((format!("[{h}]"), Some(port))),
            None => after.is_empty().then(|| (format!("[{h}]"), None)),
        }),
        None => Some(match host.split_once(':') {
            Some((h, port)) => (h.to_string(), Some(port)),
            None => (host.to_string(), None),
        }),
    };
    let Some((name, port)) = split else { return false };
    let port_ok = port.is_none_or(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()));
    port_ok && matches!(name.as_str(), "localhost" | "127.0.0.1" | "[::1]")
}

/// Put on a request the guard let through as the menu bar app's, so a handler says "via the app" for what the guard
/// decided, not for a second reading of the sessions file (#91).
#[derive(Clone, Copy, Debug)]
pub struct FromApp;

pub async fn local_only(State(e): State<hangar_engine::Engine>, mut req: Request, next: Next) -> Response {
    let is_api = req.uri().path().starts_with("/api/");
    // A refusal carries the same headers as an answer (#40 X3-F04).
    let mut res = match refusal(&e, &req) {
        Verdict::Refuse(refused) => refused,
        Verdict::Pass => next.run(req).await,
        Verdict::App => match app_gate(&e).await {
            Some(refused) => refused,
            None => {
                req.extensions_mut().insert(FromApp);
                next.run(req).await
            }
        },
    };
    let h = res.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    // Drafts, transcripts and settings are not kept in the browser's disk
    // cache, refusals included (#40 Z4-F08). The app's own files set theirs.
    if is_api {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    res
}

/// What the checks that need no waiting say about a request.
enum Verdict {
    Refuse(Response),
    Pass,
    /// The menu bar app's session, on a route it may use: let through unless a tool failed `app-channel` ([`app_gate`]).
    App,
}

/// The refusal for an app request while a tool failed Verify safety's `app-channel` line (#91): the session is switched
/// off until that tool verifies again.
async fn app_gate(e: &hangar_engine::Engine) -> Option<Response> {
    let failed = e.app_channel_failed().await;
    (!failed.is_empty()).then(|| {
        let why = format!(
            "The menu bar app is switched off: Verify safety found a way for {} to get at its session. Verify it again, or run `hangar app clear-gate <tool>` in a terminal.",
            failed.join(" and ")
        );
        refused_with(&why, &failed)
    })
}

/// The verdict on a request that may not pass, or may.
fn refusal(e: &hangar_engine::Engine, req: &Request) -> Verdict {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default().to_string();
    if !host_is_local(&host) {
        return Verdict::Refuse((StatusCode::FORBIDDEN, "Hangar only answers requests addressed to localhost.").into_response());
    }
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe && req.headers().get(CSRF_HEADER).and_then(|v| v.to_str().ok()) != Some("1") {
        return Verdict::Refuse((StatusCode::FORBIDDEN, "Missing the X-Hangar header.").into_response());
    }
    if !safe && !same_origin(req, &host) {
        return Verdict::Refuse((StatusCode::FORBIDDEN, "Changes are accepted only from Hangar's own page.").into_response());
    }
    let path = req.uri().path().to_string();
    if path.starts_with("/api/") && !open_route(req.method(), &path) {
        let token = token_of(req).unwrap_or_default();
        if hangar_engine::authority::check(e.layout().root(), &token) {
            return Verdict::Pass;
        }
        if !hangar_engine::authority::app_check(e.layout().root(), &token) {
            return Verdict::Refuse(locked());
        }
        // The menu bar app's session (#91): three routes only.
        return if app_route(req.method(), &path) {
            Verdict::App
        } else {
            Verdict::Refuse(app_refused("The menu bar app's session cannot do that."))
        };
    }
    Verdict::Pass
}

#[cfg(test)]
mod tests {
    use super::host_is_local;

    #[test]
    fn only_loopback_hosts_are_local() {
        for ok in ["localhost", "localhost:7878", "127.0.0.1:7878", "[::1]:7878", "[::1]"] {
            assert!(host_is_local(ok), "{ok}");
        }
        for bad in [
            "",
            "evil.com",
            "127.0.0.1.evil.com:80",
            "localhost.evil.com",
            "[::2]:1",
            "localhost:1@evil.com",
            "127.0.0.1:80.evil.com",
            "[::1]evil.com",
            "localhost:",
            "localhost:12a",
            "[::1]:",
            "[::1",
            "localhost:1:2",
        ] {
            assert!(!host_is_local(bad), "{bad}");
        }
    }
}
