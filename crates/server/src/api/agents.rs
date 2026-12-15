//! AI tools: what is installed, what each enforces, "Verify safety", the
//! default tool and each tool's default model and effort.

use axum::Json;
use axum::extract::{Path, Query, State};
use hangar_core::enums::Agent;
use hangar_engine::Engine;
use hangar_engine::agents::AgentStatus;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::ApiError;
use crate::error::ApiResult;

fn agent(id: &str) -> Result<Agent, ApiError> {
    id.parse().map_err(|_| ApiError::not_found(format!("AI tool {id} not found")))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Fresh {
    fresh: bool,
}

/// Every tool; `?fresh=true` asks the tools again instead of using the
/// last couple of minutes' answers.
pub async fn list(State(e): State<Engine>, Query(q): Query<Fresh>) -> Json<Vec<AgentStatus>> {
    Json(e.agent_statuses(q.fresh).await)
}

/// Start "Verify safety"; the result arrives as an `agents` change.
pub async fn verify(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Value> {
    e.start_agent_verification(agent(&id)?)?;
    Ok(Json(json!({ "started": true })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultBody {
    agent: Agent,
}

pub async fn set_default(State(e): State<Engine>, Json(b): Json<DefaultBody>) -> ApiResult<Value> {
    e.set_default_agent(b.agent).await?;
    Ok(Json(json!({ "default": b.agent })))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct DefaultsBody {
    model: Option<String>,
    effort: Option<String>,
}

/// A tool's default model and effort, written to `hangar.yaml`.
pub async fn set_defaults(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<DefaultsBody>) -> ApiResult<Value> {
    let saved = e.set_agent_defaults(agent(&id)?, b.model, b.effort).await?;
    Ok(Json(json!({ "model": saved.model, "effort": saved.effort })))
}
