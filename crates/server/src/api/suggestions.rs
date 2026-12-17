//! Suggested settings (#14 slice 5): the Inbox's third kind, decided by the
//! owner. Change shows the one-line diff first and needs its file hash back.

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, Utc};
use hangar_core::tune::SuggestionStatus;
use hangar_engine::Engine;
use hangar_engine::tune::{SuggestionView, TunePreview};
use serde::{Deserialize, Serialize};

use crate::api::parse_list;
use crate::error::ApiResult;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SuggestionQuery {
    status: Option<String>,
}

pub async fn list(State(e): State<Engine>, Query(q): Query<SuggestionQuery>) -> ApiResult<Vec<SuggestionView>> {
    let statuses = parse_list::<SuggestionStatus>(q.status.as_deref())?;
    Ok(Json(e.suggestions(None, &statuses).await?))
}

/// One evidence run, as the Inbox lists it.
#[derive(Serialize)]
pub struct EvidenceRun {
    id: String,
    title: String,
    created_at: DateTime<Utc>,
    cost_usd: Option<f64>,
}

#[derive(Serialize)]
pub struct SuggestionDetail {
    #[serde(flatten)]
    view: SuggestionView,
    evidence_runs: Vec<EvidenceRun>,
}

pub async fn get(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<SuggestionDetail> {
    let view = e.suggestion(&id).await?;
    let mut evidence_runs = Vec::new();
    for r in &view.suggestion.evidence {
        if let Ok(r) = e.store().get_run(r).await {
            evidence_runs.push(EvidenceRun { id: r.id, title: r.title, created_at: r.created_at, cost_usd: r.cost_usd });
        }
    }
    Ok(Json(SuggestionDetail { view, evidence_runs }))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ApplyBody {
    dry_run: bool,
    hash: Option<String>,
}

pub async fn apply(State(e): State<Engine>, Path(id): Path<String>, body: Option<Json<ApplyBody>>) -> ApiResult<TunePreview> {
    let b = body.map(|b| b.0).unwrap_or_default();
    Ok(Json(e.apply_suggestion(&id, b.hash.as_deref(), b.dry_run).await?))
}

pub async fn dismiss(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<SuggestionView> {
    let s = e.dismiss_suggestion(&id).await?;
    Ok(Json(e.suggestion(&s.id).await?))
}

pub async fn undo(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<SuggestionView> {
    let s = e.undo_suggestion(&id).await?;
    Ok(Json(e.suggestion(&s.id).await?))
}
