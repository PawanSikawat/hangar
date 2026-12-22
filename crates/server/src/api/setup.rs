//! First-run setup (#47): where it is, what was found (proposals only), the one confirmation that
//! writes, resuming, leaving, and switching a starter on.

use axum::Json;
use axum::extract::{Path, State};
use hangar_core::enums::Agent;
use hangar_engine::Engine;
use hangar_engine::setup::{Detection, SetupView};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ApiResult;

/// Where setup is. Starts no tool and reads nothing outside Hangar.
pub async fn view(State(e): State<Engine>) -> Json<SetupView> {
    Json(e.setup_view().await)
}

/// Look at what the owner already has. Proposals only: this changes nothing (it is a POST because it
/// starts the tools' own `status` commands, which a link prefetch must never do).
pub async fn detect(State(e): State<Engine>) -> Json<Detection> {
    Json(e.setup_detect().await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartBody {
    tool: Agent,
    #[serde(default)]
    starters: Vec<String>,
}

/// The owner's one confirmation: check the tool, then write the narrowest definitions and try them.
pub async fn start(State(e): State<Engine>, Json(b): Json<StartBody>) -> ApiResult<SetupView> {
    Ok(Json(e.setup_start(b.tool, b.starters).await?))
}

/// Pick up from the step where setup stopped.
pub async fn resume(State(e): State<Engine>) -> ApiResult<SetupView> {
    Ok(Json(e.setup_resume().await?))
}

/// Leave setup; it is not offered again.
pub async fn dismiss(State(e): State<Engine>) -> ApiResult<SetupView> {
    Ok(Json(e.setup_dismiss().await?))
}

/// The page was left before setup was confirmed: recorded once per attempt.
pub async fn abandon(State(e): State<Engine>) -> Json<SetupView> {
    Json(e.setup_abandon().await)
}

/// Switch a starter of this setup on.
pub async fn switch_on(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Value> {
    e.setup_switch_on(&id).await?;
    Ok(Json(json!({ "on": true })))
}
