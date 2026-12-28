//! Action items.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use hangar_core::enums::{ItemStatus, Owner, Priority};
use hangar_core::model::{ActionItem, ItemPatch};
use hangar_engine::Engine;
use hangar_engine::items::NewItem;
use hangar_store::ItemFilter;
use serde::{Deserialize, Serialize};

use super::parse_list;
use crate::ApiError;
use crate::error::ApiResult;

#[derive(Deserialize)]
pub struct ItemQuery {
    status: Option<String>,
    owner: Option<String>,
    priority: Option<String>,
    tag: Option<String>,
    q: Option<String>,
    run: Option<String>,
    case: Option<String>,
    automation: Option<String>,
    limit: Option<usize>,
}

pub async fn list(State(e): State<Engine>, Query(q): Query<ItemQuery>) -> ApiResult<Vec<ActionItem>> {
    let f = ItemFilter {
        run_id: q.run,
        case_id: q.case,
        automation_id: q.automation,
        statuses: parse_list::<ItemStatus>(q.status.as_deref())?,
        owners: parse_list::<Owner>(q.owner.as_deref())?,
        priorities: parse_list::<Priority>(q.priority.as_deref())?,
        tag: q.tag.filter(|t| !t.is_empty()),
        text: q.q,
        limit: q.limit,
    };
    Ok(Json(e.store().list_items(f).await?))
}

pub async fn get(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<ActionItem> {
    Ok(Json(e.store().get_item(&id).await?))
}

#[derive(Serialize)]
pub struct Tag {
    tag: String,
    open: u64,
}

pub async fn tags(State(e): State<Engine>) -> ApiResult<Vec<Tag>> {
    Ok(Json(e.store().item_tags().await?.into_iter().map(|(tag, open)| Tag { tag, open }).collect()))
}

pub async fn create(State(e): State<Engine>, Json(n): Json<NewItem>) -> ApiResult<ActionItem> {
    Ok(Json(e.create_item(n).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureBody {
    text: String,
}

pub async fn capture(
    State(e): State<Engine>,
    from: Option<axum::Extension<crate::guard::FromApp>>,
    Json(b): Json<CaptureBody>,
) -> ApiResult<ActionItem> {
    if b.text.trim().is_empty() {
        return Err(ApiError::bad_request("nothing to capture"));
    }
    Ok(Json(e.capture_item_via(&b.text, super::app::via(&from)).await?))
}

pub async fn update(State(e): State<Engine>, Path(id): Path<String>, Json(p): Json<ItemPatch>) -> ApiResult<ActionItem> {
    Ok(Json(e.patch_item_by_owner(&id, p).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BulkBody {
    ids: Vec<String>,
    patch: ItemPatch,
}

pub async fn bulk(State(e): State<Engine>, Json(b): Json<BulkBody>) -> ApiResult<Vec<ActionItem>> {
    if b.ids.is_empty() {
        return Err(ApiError::bad_request("no items selected"));
    }
    Ok(Json(e.patch_items(&b.ids, b.patch).await?))
}

pub async fn delete(State(e): State<Engine>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    e.delete_item(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn triage(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<ActionItem> {
    Ok(Json(e.retriage_item(&id).await?))
}

/// What "Too early" did (#14 slice 6).
#[derive(Serialize)]
pub struct TooEarlyView {
    pub item: ActionItem,
    /// Different cases the owner said so on, at the automation's current value.
    pub cases: usize,
    /// How many it takes.
    pub needed: usize,
    /// The suggestion it made, when this was the one that completed it.
    pub suggestion: Option<hangar_core::tune::Suggestion>,
}

/// The owner says a case reminder came too early.
pub async fn too_early(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<TooEarlyView> {
    let suggestion = e.reminder_too_early(&id).await?;
    let item = e.store().get_item(&id).await?;
    let cases = match item.automation_id.as_deref() {
        Some(a) => e.too_early_count(a).await?,
        None => 0,
    };
    Ok(Json(TooEarlyView { item, cases, needed: hangar_core::tune::TOO_EARLY_CASES, suggestion }))
}

/// Settings → Triage (#14 slice 8).
pub async fn triage_view(State(e): State<Engine>) -> ApiResult<hangar_engine::triage::TriageView> {
    Ok(Json(e.triage_view().await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RulesBody {
    text: String,
    #[serde(default)]
    hash: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

/// Save your triage rules: the change first, then the file's hash back.
pub async fn triage_rules(State(e): State<Engine>, Json(b): Json<RulesBody>) -> ApiResult<hangar_engine::triage::RulesPreview> {
    Ok(Json(e.set_triage_rules(&b.text, b.hash.as_deref(), b.dry_run).await?))
}
