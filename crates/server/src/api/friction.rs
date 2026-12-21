//! The friction log (#41): one batched write route for the page's events, the
//! summaries, the switch, export to a file on this machine, and delete-all.
//!
//! Every route needs a session, like every other `/api` route. Nothing here
//! reaches a network: the log lives in Hangar's own state, and an export is a
//! new file under `exports/` in the home.

use axum::Json;
use axum::extract::State;
use hangar_core::friction::{Incoming, Tag};
use hangar_engine::Engine;
use hangar_engine::friction::{Exported, Format, FrictionView};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ApiResult;

/// A batch from one browser tab.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    /// The tab's random session id.
    session: Tag,
    events: Vec<Incoming>,
}

/// Record a tab's events: best effort, capped, only the kinds a page may say.
pub async fn events(State(e): State<Engine>, Json(b): Json<Batch>) -> ApiResult<Value> {
    // `enabled` is what lets the page tell "recording is off" from "nothing here was kept".
    let recorded = e.record_page_friction(b.session.as_str(), b.events).await;
    Ok(Json(json!({ "recorded": recorded, "enabled": e.friction_on() })))
}

pub async fn view(State(e): State<Engine>) -> ApiResult<FrictionView> {
    Ok(Json(e.friction_view().await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportBody {
    format: String,
}

/// Write the log to a new file under the home's `exports/`; the answer says where.
pub async fn export(State(e): State<Engine>, Json(b): Json<ExportBody>) -> ApiResult<Exported> {
    let format: Format = b.format.parse()?;
    Ok(Json(e.friction_export(format, None).await?))
}

/// Delete every event.
pub async fn delete_all(State(e): State<Engine>) -> ApiResult<Value> {
    Ok(Json(json!({ "deleted": e.delete_friction().await? })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingBody {
    on: bool,
}

/// Turn the log on or off (the `friction_log` line of `hangar.yaml`).
pub async fn set_setting(State(e): State<Engine>, Json(b): Json<SettingBody>) -> ApiResult<Value> {
    e.set_friction_log(b.on).await?;
    Ok(Json(json!({ "enabled": e.friction_on() })))
}
