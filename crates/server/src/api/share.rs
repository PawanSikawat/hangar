//! Share a general instruction (#87): the preview, the write and the undo of one guideline for many automations. Every
//! rule (what is general, who may be ticked, the hash of the preview, the exact undo) is the engine's; these only carry
//! the request.

use axum::Json;
use axum::extract::{Path, State};
use hangar_engine::Engine;
use hangar_engine::seen::Subject;
use hangar_engine::share::{Choice, ShareCard, SharePreview, SharedView};
use serde::Deserialize;

use crate::error::ApiResult;
use crate::extract::Seen;

/// What sharing the rule of a Change… proposal would write, for the ticks given.
pub async fn change_preview(State(e): State<Engine>, Path(pid): Path<String>, Json(c): Json<Choice>) -> ApiResult<SharePreview> {
    Ok(Json(e.share_preview(&pid, &c).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyBody {
    #[serde(default)]
    automations: Vec<String>,
    #[serde(default)]
    extend: Option<String>,
    /// The hash of the files as previewed.
    hash: String,
    /// Each file of the preview with its short hash, so a refusal names what changed.
    #[serde(default)]
    seen: std::collections::BTreeMap<String, String>,
}

/// Write it, as the shared guideline instead of the local line. Refused when the files changed after the preview.
pub async fn change_apply(State(e): State<Engine>, Path(pid): Path<String>, Json(b): Json<ApplyBody>) -> ApiResult<SharedView> {
    let choice = Choice { automations: b.automations, extend: b.extend, seen: b.seen };
    Ok(Json(e.share_apply(&pid, &choice, &b.hash).await?))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct TickBody {
    /// The automations ticked; the defaults when left out.
    ticked: Option<Vec<String>>,
}

/// What a merge suggestion would write, for the ticks given.
pub async fn merge_preview(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<TickBody>) -> ApiResult<SharePreview> {
    Ok(Json(e.merge_preview(&id, b.ticked.as_deref()).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeBody {
    ticked: Vec<String>,
    hash: String,
    #[serde(default)]
    seen: std::collections::BTreeMap<String, String>,
}

/// Write a merge, on the suggestion as it was shown (`seen`) and the files as they were previewed (`hash`).
pub async fn merge_apply(State(e): State<Engine>, Path(id): Path<String>, seen: Seen, Json(b): Json<MergeBody>) -> ApiResult<SharedView> {
    Ok(Json(e.guarded(Subject::Suggestion(&id), seen.as_deref(), e.merge_apply_seen(&id, &b.ticked, &b.hash, &b.seen)).await?))
}

/// The automation's latest share, for its card.
pub async fn last(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Option<ShareCard>> {
    Ok(Json(e.last_share(&id).await?))
}

/// Undo a share: every file goes back exactly, while each is as the share left it.
pub async fn undo(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<ShareCard> {
    Ok(Json(e.share_undo(&id).await?))
}
