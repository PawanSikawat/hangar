//! Alerts (#26): the history, the channels (never their secrets), the macOS
//! mutes. Every route needs a session, like every other `/api` route.

use axum::Json;
use axum::extract::{Path, Query, State};
use hangar_core::alerts::{ChannelKind, Kind, Secret, When};
use hangar_engine::Engine;
use hangar_engine::alerts::AlertsView;
use hangar_store::AlertRow;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::ApiError;
use crate::error::ApiResult;

#[derive(Deserialize, Default)]
pub struct AlertQuery {
    kind: Option<String>,
    automation: Option<String>,
}

fn channel(s: &str) -> Result<ChannelKind, ApiError> {
    s.parse().map_err(|e: hangar_core::enums::UnknownVariant| ApiError::not_found(e.to_string()))
}

/// The newest alerts, of one kind or automation when asked.
pub async fn list(State(e): State<Engine>, Query(q): Query<AlertQuery>) -> ApiResult<Vec<AlertRow>> {
    let kind = match q.kind.as_deref().filter(|k| !k.is_empty()) {
        Some(k) => Some(k.parse::<Kind>().map_err(|e| ApiError::from(hangar_engine::EngineError::Invalid(e.to_string())))?),
        None => None,
    };
    Ok(Json(e.store().list_alerts(kind, q.automation.filter(|a| !a.is_empty()), 200).await.map_err(hangar_engine::EngineError::from)?))
}

pub async fn settings(State(e): State<Engine>) -> ApiResult<AlertsView> {
    Ok(Json(e.alerts_view().await))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelBody {
    #[serde(default)]
    secret: Option<Secret>,
    kinds: Vec<Kind>,
    /// At once or a daily summary (#31); left out, it stays as it was.
    #[serde(default)]
    when: Option<When>,
}

/// Set up a channel, or change its kinds (no secret: the stored one stays)
/// and its timing.
pub async fn set_channel(State(e): State<Engine>, Path(ch): Path<String>, Json(b): Json<ChannelBody>) -> ApiResult<AlertsView> {
    let note = e.set_alert_channel_with(channel(&ch)?, b.secret, b.kinds, b.when).await?;
    let mut view = e.alerts_view().await;
    view.note = note;
    Ok(Json(view))
}

pub async fn remove_channel(State(e): State<Engine>, Path(ch): Path<String>) -> ApiResult<AlertsView> {
    e.remove_alert_channel(channel(&ch)?).await?;
    Ok(Json(e.alerts_view().await))
}

/// Send a fixed test message.
pub async fn test_channel(State(e): State<Engine>, Path(ch): Path<String>) -> ApiResult<Value> {
    let code = e.test_alert_channel(channel(&ch)?).await?;
    Ok(Json(json!({ "code": code })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MutedBody {
    #[serde(default)]
    muted: Option<Vec<Kind>>,
    /// When this Mac shows alerts (#31).
    #[serde(default)]
    when: Option<When>,
}

pub async fn set_muted(State(e): State<Engine>, Json(b): Json<MutedBody>) -> ApiResult<AlertsView> {
    if let Some(w) = &b.when {
        w.validate().map_err(|m| ApiError::from(hangar_engine::EngineError::Invalid(m)))?;
    }
    if let Some(m) = b.muted {
        e.set_macos_muted(m).await?;
    }
    if let Some(w) = b.when {
        e.set_alert_when(None, w).await?;
    }
    Ok(Json(e.alerts_view().await))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InteractiveBody {
    /// The owner's own account id: Telegram user id, Slack member id.
    owner: String,
    /// Slack only; left out, the stored one stays.
    #[serde(default)]
    bot_token: Option<String>,
    #[serde(default)]
    app_token: Option<String>,
    #[serde(default)]
    channel: Option<String>,
}

/// Turn on deciding drafts from a chat (#43), or change its owner or tokens.
pub async fn set_interactive(State(e): State<Engine>, Path(ch): Path<String>, Json(b): Json<InteractiveBody>) -> ApiResult<AlertsView> {
    e.set_alert_interactive(channel(&ch)?, b.owner, b.bot_token, b.app_token, b.channel).await?;
    Ok(Json(e.alerts_view().await))
}

pub async fn remove_interactive(State(e): State<Engine>, Path(ch): Path<String>) -> ApiResult<AlertsView> {
    e.remove_alert_interactive(channel(&ch)?).await?;
    Ok(Json(e.alerts_view().await))
}

/// Post a test offer: pressing Approve decides nothing.
pub async fn test_interactive(State(e): State<Engine>, Path(ch): Path<String>) -> ApiResult<Value> {
    e.test_alert_interactive(channel(&ch)?).await?;
    Ok(Json(json!({ "sent": true })))
}
