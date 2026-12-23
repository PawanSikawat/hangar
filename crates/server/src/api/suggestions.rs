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
use crate::extract::Seen;
use hangar_engine::seen::Subject;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SuggestionQuery {
    status: Option<String>,
}

/// The delayed sends that are on, for the note on their action's page (#75).
pub async fn send_afters(State(e): State<Engine>) -> ApiResult<Vec<hangar_engine::send_after::OnNote>> {
    Ok(Json(e.send_afters().await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelayBody {
    delay_secs: u64,
}

/// Pick the delay of a pending offer of send unless you stop it (#75) before accepting it.
pub async fn offer_delay(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<DelayBody>) -> ApiResult<SuggestionView> {
    e.set_offer_delay(&id, b.delay_secs).await?;
    Ok(Json(e.suggestion(&id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendAfterBody {
    action: String,
    /// A new delay in seconds; none with `off`.
    delay_secs: Option<u64>,
    #[serde(default)]
    off: bool,
    #[serde(default)]
    dry_run: bool,
    hash: Option<String>,
}

/// Change the delay of, or turn off, one action's send unless you stop it (#75): previewed, then written with the hash.
pub async fn edit_send_after(
    State(e): State<Engine>,
    Path(id): Path<String>,
    Json(b): Json<SendAfterBody>,
) -> ApiResult<hangar_engine::send_after::SendAfterPreview> {
    use hangar_engine::send_after::SendAfterChange;
    let change = match (b.off, b.delay_secs) {
        (true, None) => SendAfterChange::Off,
        (false, Some(s)) => SendAfterChange::Delay(s),
        _ => return Err(hangar_engine::EngineError::Invalid("say a delay, or off, not both".into()).into()),
    };
    Ok(Json(e.edit_send_after(&id, &b.action, change, b.hash.as_deref(), b.dry_run).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UndoSendAfterBody {
    /// The audit row `edit_send_after` answered with.
    audit: String,
}

/// Put back one change of send unless you stop it (#85): the old delay, or the entry that was turned off.
pub async fn undo_send_after(
    State(e): State<Engine>,
    Path(id): Path<String>,
    Json(b): Json<UndoSendAfterBody>,
) -> ApiResult<hangar_engine::send_after::SendAfterPreview> {
    Ok(Json(e.undo_send_after(&id, &b.audit).await?))
}

/// The autopilots that are on, for the "auto since" note (#44).
pub async fn autopilots(State(e): State<Engine>) -> ApiResult<Vec<hangar_engine::autopilot::OnNote>> {
    Ok(Json(e.autopilots().await?))
}

pub async fn list(State(e): State<Engine>, Query(q): Query<SuggestionQuery>) -> ApiResult<Vec<SuggestionView>> {
    let statuses = parse_list::<SuggestionStatus>(q.status.as_deref())?;
    let mut all = e.suggestions(None, &statuses).await?;
    // A snoozed suggestion is left out of the list until it returns (#50).
    let away = e.snoozed_keys().await;
    all.retain(|s| !away.contains(&hangar_engine::snooze::key("suggestion", &s.suggestion.id)));
    Ok(Json(all))
}

/// One evidence run, as the Inbox lists it.
#[derive(Serialize)]
pub struct EvidenceRun {
    id: String,
    title: String,
    created_at: DateTime<Utc>,
    cost_usd: Option<f64>,
}

/// One case the owner said a reminder came too early on (#14 slice 6).
#[derive(Serialize)]
pub struct EvidenceCase {
    id: String,
    title: String,
    /// The value the reminder was made under, and when the owner said so.
    after_days: u32,
    at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct SuggestionDetail {
    #[serde(flatten)]
    view: SuggestionView,
    evidence_runs: Vec<EvidenceRun>,
    evidence_cases: Vec<EvidenceCase>,
    /// A model suggestion's check (#14 slice 7): each eval, both arms.
    model_check: Option<hangar_engine::modelcheck::ModelCheckView>,
    /// Or its trial beside the real runs (#14 slice 15): each pair.
    model_trial: Option<hangar_engine::modeltrial::TrialView>,
}

pub async fn get(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<SuggestionDetail> {
    let view = e.suggestion(&id).await?;
    let (mut evidence_runs, mut evidence_cases, mut model_check, mut model_trial) = (Vec::new(), Vec::new(), None, None);
    if view.suggestion.facet == hangar_core::analyse::EXECUTOR_MODEL.id {
        match view.suggestion.evidence.first() {
            Some(t) if t.starts_with(hangar_core::trial::TRIAL_PREFIX) => {
                let id = t.trim_start_matches(hangar_core::trial::TRIAL_PREFIX);
                model_trial = Some(e.trial_view(e.store().get_trial(id).await?).await);
            }
            Some(set) => model_check = Some(e.model_check_view(e.store().get_eval_set(set).await?).await),
            None => {}
        }
    } else if view.suggestion.facet == hangar_core::analyse::LIFECYCLE_STALE.id {
        let clicks = e.store().too_early(&view.suggestion.automation_id, DateTime::<Utc>::UNIX_EPOCH).await?;
        for id in &view.suggestion.evidence {
            if let (Ok(c), Some(t)) = (e.store().get_case(id).await, clicks.iter().find(|t| &t.case_id == id)) {
                evidence_cases.push(EvidenceCase { id: c.id, title: c.title, after_days: t.after_days, at: t.at });
            }
        }
    } else if view.contract.is_none() {
        // A contract rule's evidence is drafts, shown by its own view.
        for r in &view.suggestion.evidence {
            if let Ok(r) = e.store().get_run(r).await {
                evidence_runs.push(EvidenceRun { id: r.id, title: r.title, created_at: r.created_at, cost_usd: r.cost_usd });
            }
        }
    }
    Ok(Json(SuggestionDetail { view, evidence_runs, evidence_cases, model_check, model_trial }))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ApplyBody {
    dry_run: bool,
    hash: Option<String>,
}

/// Change: the exact change with `dry_run` (a preview, nothing decided), else written on the
/// suggestion as it was shown (`seen`) and the file as it was previewed (`hash`).
pub async fn apply(
    State(e): State<Engine>,
    Path(id): Path<String>,
    seen: Seen,
    crate::extract::OptJson(b): crate::extract::OptJson<ApplyBody>,
) -> ApiResult<TunePreview> {
    if b.dry_run {
        return Ok(Json(e.apply_suggestion(&id, b.hash.as_deref(), true).await?));
    }
    Ok(Json(e.guarded(Subject::Suggestion(&id), seen.as_deref(), e.apply_suggestion(&id, b.hash.as_deref(), false)).await?))
}

pub async fn dismiss(State(e): State<Engine>, Path(id): Path<String>, seen: Seen) -> ApiResult<SuggestionView> {
    let s = e.guarded(Subject::Suggestion(&id), seen.as_deref(), e.dismiss_suggestion(&id)).await?;
    Ok(Json(e.suggestion(&s.id).await?))
}

pub async fn undo(State(e): State<Engine>, Path(id): Path<String>, seen: Seen) -> ApiResult<SuggestionView> {
    let s = e.guarded(Subject::Suggestion(&id), seen.as_deref(), e.undo_suggestion(&id)).await?;
    Ok(Json(e.suggestion(&s.id).await?))
}
