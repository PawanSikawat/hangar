//! Drafts: the inbox of proposed outward actions.

use axum::Json;
use axum::extract::{Path, Query, State};
use hangar_core::enums::DraftStatus;
use hangar_core::model::Draft;
use hangar_engine::Engine;
use hangar_engine::drafts::DraftEdit;
use hangar_store::DraftFilter;
use serde::{Deserialize, Serialize};

use super::parse_list;
use crate::error::ApiResult;

#[derive(Deserialize)]
pub struct DraftQuery {
    status: Option<String>,
    limit: Option<usize>,
}

/// A draft with the title of the run that proposed it.
#[derive(Serialize)]
pub struct DraftView {
    #[serde(flatten)]
    draft: Draft,
    run_title: Option<String>,
    action_name: Option<String>,
    action_kind: Option<&'static str>,
}

pub async fn list(State(e): State<Engine>, Query(q): Query<DraftQuery>) -> ApiResult<Vec<DraftView>> {
    let drafts = e
        .store()
        .list_drafts(DraftFilter { statuses: parse_list::<DraftStatus>(q.status.as_deref())?, run_id: None, limit: q.limit })
        .await?;
    let reg = e.registry();
    let mut out = Vec::with_capacity(drafts.len());
    for d in drafts {
        let run_title = e.store().get_run(&d.run_id).await.ok().map(|r| r.title);
        let action = reg.actions.get(&d.action);
        out.push(DraftView {
            run_title,
            action_name: action.map(|a| a.name.clone()),
            action_kind: action.map(|a| crate::views::action_kind(&a.kind)),
            draft: d,
        });
    }
    Ok(Json(out))
}

pub async fn approve(State(e): State<Engine>, Path(id): Path<String>, body: Option<Json<DraftEdit>>) -> ApiResult<Draft> {
    Ok(Json(e.approve_draft(&id, body.map(|b| b.0).unwrap_or_default()).await?))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct RejectBody {
    reason: Option<String>,
}

pub async fn reject(State(e): State<Engine>, Path(id): Path<String>, body: Option<Json<RejectBody>>) -> ApiResult<Draft> {
    Ok(Json(e.reject_draft(&id, body.and_then(|b| b.0.reason)).await?))
}
