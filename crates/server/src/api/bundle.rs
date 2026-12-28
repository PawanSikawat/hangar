//! Export and import an automation as one bundle (#89). Every rule (what is exported, what a bundle may hold, what a
//! tick means, that nothing lands live) is the engine's and core's; these only carry the request.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::{Path, State};
use hangar_engine::Engine;
use hangar_engine::bundle::{ExportOptions, ExportReport, Exported};
use hangar_engine::import::{ImportApply, ImportAsk, ImportCard, ImportView, ImportedView};
use serde::Deserialize;

use crate::error::ApiResult;
use crate::extract::OptJson;

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ExportBody {
    /// Include the automation's evals (they hold real event text).
    with_evals: bool,
    /// Findings the owner says are not secrets, by key.
    not_secret: Vec<String>,
}

impl ExportBody {
    fn options(self) -> ExportOptions {
        ExportOptions { with_evals: self.with_evals, not_secret: self.not_secret.into_iter().collect::<BTreeSet<_>>() }
    }
}

/// What exporting would hold, or why it is refused. Writes nothing.
pub async fn export_preview(State(e): State<Engine>, Path(id): Path<String>, OptJson(b): OptJson<ExportBody>) -> ApiResult<ExportReport> {
    Ok(Json(e.export_preview(&id, &b.options())?))
}

/// Write the bundle to a new file under `exports/`, and return it for a download.
pub async fn export(State(e): State<Engine>, Path(id): Path<String>, OptJson(b): OptJson<ExportBody>) -> ApiResult<Exported> {
    Ok(Json(e.export_automation(&id, &b.options(), None).await?))
}

/// Read a bundle's text (or look again at a kept one) and show what importing it would do. Writes nothing.
pub async fn import_preview(State(e): State<Engine>, Json(ask): Json<ImportAsk>) -> ApiResult<ImportView> {
    Ok(Json(e.import_preview(&ask).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyBody {
    id: String,
    ticked: Vec<String>,
    #[serde(default)]
    choices: hangar_core::bundle::plan::Choices,
    #[serde(default)]
    not_secret: Vec<String>,
    hash: String,
}

/// Write the import for the ticks given, on the plan worked out again from the home as it is now.
///
/// Bound by the plan `hash` of the preview only, as `share/apply` is: it takes no `X-Hangar-Seen` fingerprint (#62). The
/// owner's decision is the list of ticks sent with the hash of what they were shown, and a changed home is refused.
pub async fn import_apply(State(e): State<Engine>, Path(pid): Path<String>, Json(b): Json<ApplyBody>) -> ApiResult<ImportedView> {
    let ask = ImportApply { pid, id: b.id, ticked: b.ticked, choices: b.choices, not_secret: b.not_secret, hash: b.hash };
    Ok(Json(e.import_apply(&ask).await?))
}

/// The automation's latest import, for its card.
pub async fn last(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Option<ImportCard>> {
    Ok(Json(e.last_import(&id).await?))
}

/// Undo an import: every file goes back exactly, while each is as the import left it.
pub async fn undo(State(e): State<Engine>, Path(change): Path<String>) -> ApiResult<ImportCard> {
    Ok(Json(e.import_undo(&change).await?))
}
