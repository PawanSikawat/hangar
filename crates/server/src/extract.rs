//! A JSON body that may be left out, without ever dropping one that was sent.

use axum::body::to_bytes;
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use serde::de::DeserializeOwned;

use crate::error::ApiError;

/// What the page drew when the owner decided (#62): the `seen` fingerprint of the item, from the
/// `X-Hangar-Seen` header. `None` when it was left out: the decision is refused then, never let through.
#[derive(Debug, Clone, Default)]
pub struct Seen(pub Option<String>);

impl Seen {
    /// The value, for the engine's comparison.
    pub fn as_deref(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Seen {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let value = parts.headers.get("x-hangar-seen").and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty());
        Ok(Seen(value.map(String::from)))
    }
}

/// The most a JSON body may hold (axum's own `Json` allows the same).
const LIMIT: usize = 2 * 1024 * 1024;

/// An optional JSON body: no body is the default value, a body must be
/// `application/json` (415 otherwise) and must parse (422 otherwise). The stock
/// `Option<Json<T>>` answers `None` for a body sent without a Content-Type, so
/// a script's edit or reason was silently dropped (#40 Y4-F07).
#[derive(Debug)]
pub struct OptJson<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned + Default> FromRequest<S> for OptJson<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, _: &S) -> Result<Self, Self::Rejection> {
        let json_type = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.split(';').next().unwrap_or_default().trim().to_ascii_lowercase())
            .is_some_and(|m| m == "application/json" || (m.starts_with("application/") && m.ends_with("+json")));
        let bytes = to_bytes(req.into_body(), LIMIT).await.map_err(|_| ApiError {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            message: "the request body is too large".into(),
            kind: None,
        })?;
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(Self(T::default()));
        }
        if !json_type {
            return Err(ApiError {
                status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
                message: "send the body with Content-Type: application/json".into(),
                kind: None,
            });
        }
        serde_json::from_slice(&bytes).map(Self).map_err(|e| ApiError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            message: format!("the JSON body is not valid: {e}"),
            kind: None,
        })
    }
}
