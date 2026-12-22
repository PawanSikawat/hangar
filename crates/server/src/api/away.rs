//! Away mode (#71): read it, switch it on until a time, change it, end it. Every route needs a session, like every
//! other `/api` route; the switch is the owner's, so it is never reachable from a run.

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Utc};
use hangar_engine::Engine;
use hangar_engine::away::AwayView;
use serde::Deserialize;

use crate::error::ApiResult;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AwayBody {
    /// When the owner is back.
    until: DateTime<Utc>,
    /// Whether critical alerts break through meanwhile. Defaults to on: turning it off is the owner's explicit word.
    #[serde(default = "yes")]
    critical_through: bool,
    /// The period the form was drawn from; none when it was drawn with nothing running. Another period, or one
    /// running when none was drawn, is a conflict.
    #[serde(default)]
    episode: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndQuery {
    /// The period the page showed.
    episode: Option<String>,
}

fn yes() -> bool {
    true
}

/// The period, and the waiting drafts whose deadline falls inside one.
pub async fn get(State(e): State<Engine>) -> Json<AwayView> {
    Json(e.away_view().await)
}

/// Away until a time (or change the running period).
pub async fn set(State(e): State<Engine>, Json(b): Json<AwayBody>) -> ApiResult<AwayView> {
    e.set_away(b.until, b.critical_through, b.episode.as_deref()).await?;
    Ok(Json(e.away_view().await))
}

/// Back now: ends the period.
pub async fn end(State(e): State<Engine>, Query(q): Query<EndQuery>) -> ApiResult<AwayView> {
    e.end_away(q.episode.as_deref()).await?;
    Ok(Json(e.away_view().await))
}
