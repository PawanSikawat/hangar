//! `reads: granted` (#69): what recent runs read outside their grants, the offer to grant it, and the switch.

use axum::Json;
use axum::extract::{Path, State};
use hangar_core::enums::Reads;
use hangar_engine::Engine;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ApiResult;
use crate::extract::Seen;

/// Per automation, the paths its recent runs read that no grant covers, and per tool whether it can run on `granted`.
pub async fn report(State(e): State<Engine>) -> ApiResult<hangar_engine::reads::ReadsReport> {
    Ok(Json(e.reads_report().await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantBody {
    paths: Vec<String>,
    #[serde(default)]
    dry_run: bool,
}

/// "Add these read grants": the dry run returns the exact lines and their `seen`; writing it names that `seen` (#62)
/// and is refused, inside the edit, if the change it would write is no longer the one shown. `audit` names the row Undo takes.
pub async fn grant(State(e): State<Engine>, Path(id): Path<String>, seen: Seen, Json(b): Json<GrantBody>) -> ApiResult<Value> {
    if !b.dry_run && seen.0.is_none() {
        return Err(e.refuse_missing(hangar_engine::seen::Subject::Change(&id)).await.into());
    }
    let (diff, file, audit) = e.add_read_grants(&id, &b.paths, b.dry_run, seen.as_deref().filter(|_| !b.dry_run)).await?;
    let seen = hangar_core::seen::change(&file, &diff);
    Ok(Json(json!({ "diff": diff, "file": file, "applied": !b.dry_run, "seen": seen, "audit": audit })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UndoBody {
    audit: String,
}

/// Undo "Add these read grants": the file goes back to what it was, only while it is still as that change left it.
pub async fn undo(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<UndoBody>) -> ApiResult<Value> {
    let file = e.undo_read_grants(&id, &b.audit).await?;
    Ok(Json(json!({ "file": file })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchBody {
    to: Reads,
    #[serde(default)]
    dry_run: bool,
}

/// The switch: a dry run names what would break and which tools cannot run on `granted` yet; writing it names the
/// `seen` of that preview, and is refused if the change is no longer the one shown.
pub async fn switch(State(e): State<Engine>, seen: Seen, Json(b): Json<SwitchBody>) -> ApiResult<hangar_engine::reads::SwitchPreview> {
    if b.dry_run {
        return Ok(Json(e.reads_switch_preview(b.to).await?));
    }
    if seen.0.is_none() {
        return Err(e.refuse_missing(hangar_engine::seen::Subject::Change("settings")).await.into());
    }
    Ok(Json(e.set_reads(b.to, seen.as_deref()).await?))
}
