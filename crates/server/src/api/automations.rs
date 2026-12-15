//! Automations: list, detail, run, health, pause, poll.

use axum::Json;
use axum::extract::{Path, State};
use hangar_core::enums::CaseStatus;
use hangar_core::model::{HealthReport, Run};
use hangar_engine::Engine;
use hangar_engine::runner::StartRun;
use hangar_store::{CaseFilter, RunFilter};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::ApiError;
use crate::error::ApiResult;
use crate::views::{self, AutomationDetail, AutomationSummary};

async fn summary(e: &Engine, id: &str) -> Result<AutomationSummary, ApiError> {
    let reg = e.registry();
    let a = reg.automations.get(id).ok_or_else(|| ApiError::not_found(format!("automation {id} not found")))?;
    let state = e.store().trigger_state(id).await?;
    let last = e.store().list_runs(RunFilter { automation_id: Some(id.to_string()), limit: Some(1), ..Default::default() }).await?;
    Ok(views::automation_summary(&reg, a, state, e.cached_health(&format!("automation:{id}")).as_ref(), last.first()))
}

pub async fn list(State(e): State<Engine>) -> ApiResult<Vec<AutomationSummary>> {
    let reg = e.registry();
    let mut out = Vec::with_capacity(reg.automations.len());
    for id in reg.automations.keys() {
        out.push(summary(&e, id).await?);
    }
    out.extend(views::broken_automations(&reg));
    Ok(Json(out))
}

pub async fn detail(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<AutomationDetail> {
    let s = summary(&e, &id).await?;
    let runs = e.store().list_runs(RunFilter { automation_id: Some(id.clone()), limit: Some(25), ..Default::default() }).await?;
    let cases =
        e.store().list_cases(CaseFilter { automation_id: Some(id.clone()), status: Some(CaseStatus::Active), limit: Some(50) }).await?;
    let health = e.cached_health(&format!("automation:{id}"));
    views::automation_detail(&e.registry(), s, health, runs, cases)
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("automation {id} not found")))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct StartBody {
    inputs: Map<String, Value>,
}

pub async fn start(State(e): State<Engine>, Path(id): Path<String>, body: Option<Json<StartBody>>) -> ApiResult<Run> {
    let inputs = body.map(|b| b.0.inputs).unwrap_or_default();
    Ok(Json(e.start_run(&id, StartRun::manual(inputs)).await?))
}

pub async fn health(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<HealthReport> {
    if !e.registry().automations.contains_key(&id) && e.registry().problems_for("automation", &id).is_empty() {
        return Err(ApiError::not_found(format!("automation {id} not found")));
    }
    Ok(Json(e.automation_health(&id).await))
}

#[derive(Deserialize)]
pub struct PauseBody {
    paused: bool,
}

pub async fn pause(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<PauseBody>) -> ApiResult<Value> {
    e.set_paused(&id, b.paused).await?;
    Ok(Json(json!({ "paused": b.paused })))
}

pub async fn poll(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Vec<Run>> {
    Ok(Json(e.poll(&id).await?))
}
