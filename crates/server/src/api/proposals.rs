//! Proposed changes (#4, #14): the Inbox's second kind, decided like drafts.

use axum::Json;
use axum::extract::{Path, Query, State};
use hangar_core::analyse::{Proposal, ProposalStatus, Signal};
use hangar_engine::Engine;
use hangar_engine::analyse::Learning;
use serde::{Deserialize, Serialize};

use crate::api::parse_list;
use crate::error::ApiResult;
use crate::extract::Seen;
use hangar_engine::seen::Subject;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct ProposalQuery {
    status: Option<String>,
}

/// A proposal with the automation's name and its evidence.
#[derive(Serialize)]
pub struct ProposalView {
    #[serde(flatten)]
    proposal: Proposal,
    automation_id: String,
    automation_name: String,
    evidence_signals: Vec<Signal>,
    /// Accept, reject or snooze, with Hangar's recommendation (#46); pending ones only.
    question: Option<hangar_core::question::Question>,
    /// The fingerprint of what is shown (#62): accepting, rejecting, snoozing or reverting names it.
    seen: String,
}

async fn view(e: &Engine, p: Proposal) -> ApiResult<ProposalView> {
    let automation_id = p.element.strip_prefix("automation:").unwrap_or_default().to_string();
    let automation_name = e.registry().automations.get(&automation_id).map_or_else(|| automation_id.clone(), |a| a.spec.name.clone());
    let evidence_signals = e.store().signals_by_id(&p.evidence).await?;
    let question = e.proposal_question(&p).await;
    let seen = hangar_core::seen::proposal(&p, question.as_ref());
    Ok(Json(ProposalView { proposal: p, automation_id, automation_name, evidence_signals, question, seen }))
}

pub async fn list(State(e): State<Engine>, Query(q): Query<ProposalQuery>) -> ApiResult<Vec<ProposalView>> {
    e.wake_snoozed().await;
    e.stale_skipped_proposals().await;
    let statuses = parse_list::<ProposalStatus>(q.status.as_deref())?;
    let mut out = Vec::new();
    for p in e.store().proposals(None, &statuses).await? {
        out.push(view(&e, p).await?.0);
    }
    Ok(Json(out))
}

pub async fn get(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<ProposalView> {
    e.stale_skipped_proposals().await;
    let p = e.store().get_proposal(&id).await?;
    view(&e, p).await
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct AcceptBody {
    rule: Option<String>,
}

pub async fn accept(
    State(e): State<Engine>,
    Path(id): Path<String>,
    seen: Seen,
    crate::extract::OptJson(b): crate::extract::OptJson<AcceptBody>,
) -> ApiResult<ProposalView> {
    let rule = b.rule;
    // The rule as the owner edited it is theirs to change: what they were shown is the proposal.
    let p = e.guarded(Subject::Proposal(&id), seen.as_deref(), e.accept_proposal(&id, rule)).await?;
    view(&e, p).await
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct RejectBody {
    reason: Option<String>,
}

pub async fn reject(
    State(e): State<Engine>,
    Path(id): Path<String>,
    seen: Seen,
    crate::extract::OptJson(b): crate::extract::OptJson<RejectBody>,
) -> ApiResult<ProposalView> {
    let p = e.guarded(Subject::Proposal(&id), seen.as_deref(), e.reject_proposal(&id, b.reason)).await?;
    view(&e, p).await
}

pub async fn snooze(State(e): State<Engine>, Path(id): Path<String>, seen: Seen) -> ApiResult<ProposalView> {
    let p = e.guarded(Subject::Proposal(&id), seen.as_deref(), e.snooze_proposal(&id)).await?;
    view(&e, p).await
}

pub async fn revert(State(e): State<Engine>, Path(id): Path<String>, seen: Seen) -> ApiResult<ProposalView> {
    let p = e.guarded(Subject::Proposal(&id), seen.as_deref(), e.revert_proposal(&id)).await?;
    view(&e, p).await
}

/// The automation page's Learning card.
pub async fn learning(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Learning> {
    Ok(Json(e.learning(&id).await?))
}

/// "Propose again": ask now, whatever the daily limit or the pause after rejections.
pub async fn learn(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Option<ProposalView>> {
    match e.analyse(&id, true).await? {
        Some(p) => Ok(Json(Some(view(&e, p).await?.0))),
        None => Ok(Json(None)),
    }
}

/// A proposal's "Checked with evals" card (#14).
pub async fn check(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::evals::CheckView> {
    Ok(Json(e.proposal_check(&id).await?))
}

/// Check a waiting rule with the automation's evals, without and with it.
pub async fn start_check(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_core::eval::EvalSet> {
    Ok(Json(e.check_proposal(&id, "me").await?))
}

/// What Hangar offered and what you answered, and your rules for proposals (#14 slice 17).
pub async fn answers(State(e): State<Engine>) -> ApiResult<hangar_engine::answers::AnswersView> {
    Ok(Json(e.answers_view().await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnalyseRulesBody {
    text: String,
    #[serde(default)]
    hash: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

/// Save your rules for proposals: the change first, then the file's hash back.
pub async fn analyse_rules(State(e): State<Engine>, Json(b): Json<AnalyseRulesBody>) -> ApiResult<hangar_engine::triage::RulesPreview> {
    Ok(Json(e.set_analyse_rules(&b.text, b.hash.as_deref(), b.dry_run).await?))
}

#[derive(Deserialize)]
pub struct OfferQuery {
    /// `automation:<id>` or `action:<id>`; `action:*` for every action.
    element: String,
}

/// Offers to stop suggesting a family on one element: pending, and applied (with Undo).
pub async fn skip_offers(State(e): State<Engine>, Query(q): Query<OfferQuery>) -> ApiResult<Vec<hangar_engine::answers::OfferView>> {
    if q.element == "action:*" {
        return Ok(Json(e.action_skip_offers().await?));
    }
    Ok(Json(e.skip_offers(&q.element).await?))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct SkipBody {
    dry_run: bool,
    hash: Option<String>,
}

/// Stop suggesting: the exact change with `dry_run`, else written with the previewed hash.
pub async fn apply_skip(
    State(e): State<Engine>,
    Path(id): Path<String>,
    Json(b): Json<SkipBody>,
) -> ApiResult<hangar_engine::answers::SkipChange> {
    Ok(Json(e.apply_skip(&id, b.dry_run, b.hash.as_deref()).await?))
}

/// Keep suggesting: the offer comes back only after a new streak.
pub async fn keep_suggesting(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<serde_json::Value> {
    e.keep_suggesting(&id).await?;
    Ok(Json(serde_json::json!({ "kept": true })))
}

/// Undo a skip Hangar wrote: exactly its words.
pub async fn undo_skip(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::answers::SkipChange> {
    Ok(Json(e.undo_skip(&id).await?))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct HistoryQuery {
    /// The last row the owner saw (its id): the page after it.
    before: Option<String>,
}

/// The changes made through Hangar to an automation's files (#14 slice 18).
pub async fn automation_history(
    State(e): State<Engine>,
    Path(id): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<hangar_engine::history::History> {
    Ok(Json(e.history(&format!("automation:{id}"), q.before.as_deref()).await?))
}

/// The changes made through Hangar to actions.yaml, per action.
pub async fn actions_history(State(e): State<Engine>, Query(q): Query<HistoryQuery>) -> ApiResult<hangar_engine::history::History> {
    Ok(Json(e.history(hangar_core::history::ALL_ACTIONS, q.before.as_deref()).await?))
}
