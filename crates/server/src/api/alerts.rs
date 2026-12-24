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
    // `desktop` is where a draft's offer was made (#72), never a channel to set up.
    s.parse().ok().filter(|k| ChannelKind::targets().any(|t| t == *k)).ok_or_else(|| ApiError::not_found(format!("no channel `{s}`")))
}

/// The newest alerts, of one kind or automation when asked.
pub async fn list(State(e): State<Engine>, Query(q): Query<AlertQuery>) -> ApiResult<Vec<AlertRow>> {
    let kind = match q.kind.as_deref().filter(|k| !k.is_empty()) {
        Some(k) => Some(k.parse::<Kind>().map_err(|e| ApiError::from(hangar_engine::EngineError::Invalid(e.to_string())))?),
        None => None,
    };
    Ok(Json(e.store().list_alerts(kind, q.automation.filter(|a| !a.is_empty()), 200).await.map_err(hangar_engine::EngineError::from)?))
}

/// Whether Hangar suggests the digest time and quiet hours from the owner's own times (#76), and how much evidence there is.
pub async fn rhythm(State(e): State<Engine>) -> ApiResult<hangar_engine::rhythm::Status> {
    Ok(Json(e.rhythm_status().await?))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct HistoryQuery {
    /// The last row the owner saw (its id): the page after it.
    before: Option<String>,
}

/// The changes Hangar's suggestions made to the alert settings (#76), newest first.
pub async fn history(State(e): State<Engine>, Query(q): Query<HistoryQuery>) -> ApiResult<hangar_engine::history::History> {
    Ok(Json(e.history(hangar_core::rhythm::HOME, q.before.as_deref()).await?))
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
pub struct DecideBody {
    on: bool,
}

/// Decide a waiting draft from the desktop notification (#72): the owner's switch. Refused, with the reason,
/// where this machine cannot carry buttons (macOS, a server without actions, no session bus).
pub async fn set_desktop_decide(State(e): State<Engine>, Json(b): Json<DecideBody>) -> ApiResult<AlertsView> {
    e.set_desktop_decide(b.on).await?;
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

/// Quiet hours for a channel, or `macos` for this Mac (#50): days, start, end and whether critical
/// alerts break through. No days turns them off.
pub async fn set_quiet(
    State(e): State<Engine>,
    Path(target): Path<String>,
    Json(q): Json<hangar_core::alerts::Quiet>,
) -> ApiResult<AlertsView> {
    let ch = if target == "macos" { None } else { Some(channel(&target)?) };
    e.set_alert_quiet(ch, q).await?;
    Ok(Json(e.alerts_view().await))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestBody {
    /// `HH:MM` local; null goes back to the default.
    at: Option<String>,
}

/// The one digest's time (#50).
pub async fn set_digest(State(e): State<Engine>, Json(b): Json<DigestBody>) -> ApiResult<AlertsView> {
    e.set_digest_at(b.at).await?;
    Ok(Json(e.alerts_view().await))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecapBody {
    /// `monday` ... `sunday`; null switches the recap off. Required: `{}` never turns it off.
    #[serde(deserialize_with = "present")]
    day: Option<String>,
    /// `macos` or a channel that is set up; null: the card on Today only. Required, like `day`.
    #[serde(deserialize_with = "present")]
    channel: Option<String>,
}

/// A field that must be there, though it may be null: without `default`, a missing key is an error.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)
}

/// The weekly recap (#79): what Today's card shows, and the settings it is made from.
pub async fn recap(State(e): State<Engine>) -> ApiResult<hangar_engine::recap::RecapView> {
    Ok(Json(e.recap_view().await?))
}

/// Pick the recap's day and where it is also sent (#79). Off until a day is picked; the first message is on the next such day.
pub async fn set_recap(State(e): State<Engine>, Json(b): Json<RecapBody>) -> ApiResult<hangar_engine::recap::RecapView> {
    e.set_recap(b.day, b.channel).await?;
    Ok(Json(e.recap_view().await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnoozeBody {
    /// `draft`, `need` or `suggestion`.
    kind: String,
    id: String,
    /// `1h`, `3h`, `tomorrow` or `monday`; or `until`, a moment.
    #[serde(default)]
    preset: Option<String>,
    #[serde(default)]
    until: Option<chrono::DateTime<chrono::Utc>>,
    /// The owner's explicit word that critical alerts about the row may be silenced too.
    #[serde(default)]
    silence_critical: bool,
}

/// Snooze an Inbox row (#50): it leaves the list until its time.
pub async fn snooze(State(e): State<Engine>, Json(b): Json<SnoozeBody>) -> ApiResult<hangar_engine::snooze::SnoozeOutcome> {
    use hangar_engine::snooze::SnoozeFor;
    let when = match (b.preset, b.until) {
        (Some(p), None) => SnoozeFor::Preset(p),
        (None, Some(t)) => SnoozeFor::Until(t),
        _ => return Err(ApiError::from(hangar_engine::EngineError::Invalid("give a preset or an until, one of them".into()))),
    };
    Ok(Json(e.snooze(&b.kind, &b.id, when, b.silence_critical).await?))
}

/// The snoozed rows, away and back.
pub async fn snoozed(State(e): State<Engine>) -> ApiResult<Vec<hangar_engine::snooze::SnoozedRow>> {
    Ok(Json(e.snoozed_rows().await))
}

/// Bring a snoozed row back now.
pub async fn unsnooze(State(e): State<Engine>, Path((kind, id)): Path<(String, String)>) -> ApiResult<Value> {
    e.unsnooze(&kind, &id).await?;
    Ok(Json(json!({ "ok": true })))
}
