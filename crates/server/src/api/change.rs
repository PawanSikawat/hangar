//! Change… (#83): one sentence in, the exact edit to an automation's own files proposed, ticked, tried, applied, undone.
//! Every rule (widening ticks, run text, stale previews, loading) is the engine's; these only carry the request.

use axum::Json;
use axum::extract::{Path, State};
use hangar_engine::Engine;
use hangar_engine::change::{AppliedView, BoxView, LastChange, ProposalView, SelectionView, TryView};
use serde::Deserialize;

use crate::error::ApiResult;

/// What the box says: the tool, the cap, what it is given.
pub async fn box_view(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<BoxView> {
    Ok(Json(e.change_box(&id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposeBody {
    sentence: String,
    /// The id of this Change… flow (for the friction log).
    #[serde(default)]
    flow: Option<String>,
}

/// Propose a change from a sentence: one no-tools call. Nothing is written.
pub async fn propose(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<ProposeBody>) -> ApiResult<ProposalView> {
    Ok(Json(e.propose_change(&id, &b.sentence, b.flow.as_deref()).await?))
}

/// The automation's last change, for its card.
pub async fn last(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Option<LastChange>> {
    Ok(Json(e.last_change(&id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefineBody {
    suggestions: Vec<usize>,
}

/// Tick suggestions: they are added to the sentence and the tool is asked again.
pub async fn refine(State(e): State<Engine>, Path(pid): Path<String>, Json(b): Json<RefineBody>) -> ApiResult<ProposalView> {
    Ok(Json(e.refine_change(&pid, &b.suggestions).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TickBody {
    #[serde(default)]
    ticked: Vec<String>,
}

/// What the ticks leave in, worked out on the server.
pub async fn preview(State(e): State<Engine>, Path(pid): Path<String>, Json(b): Json<TickBody>) -> ApiResult<SelectionView> {
    Ok(Json(e.change_preview(&pid, &b.ticked).await?))
}

/// Try the selected changes (evals on the changed files, or one shadow try) before anything is written.
pub async fn try_it(State(e): State<Engine>, Path(pid): Path<String>, Json(b): Json<TickBody>) -> ApiResult<TryView> {
    Ok(Json(e.try_change(&pid, &b.ticked).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyBody {
    #[serde(default)]
    ticked: Vec<String>,
    /// The hash of the files as previewed.
    hash: String,
    /// The owner confirmed applying although the try did not pass.
    #[serde(default)]
    anyway: bool,
}

/// Apply the selected changes. Refused when the files changed, a widening change is not ticked, or the result would not load.
pub async fn apply(State(e): State<Engine>, Path(pid): Path<String>, Json(b): Json<ApplyBody>) -> ApiResult<AppliedView> {
    Ok(Json(e.apply_change(&pid, &b.ticked, &b.hash, b.anyway).await?))
}

/// Undo an applied change: the exact text goes back, while the files are as the change left them.
pub async fn undo(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<LastChange> {
    Ok(Json(e.revert_change(&id).await?))
}
