//! Drafts: the inbox of proposed outward actions.

use axum::Json;
use axum::extract::{Path, Query, State};
use hangar_core::enums::DraftStatus;
use hangar_core::model::Draft;
use hangar_core::spec::action::ActionKind;
use hangar_engine::Engine;
use hangar_engine::deliver::Deliver;
use hangar_engine::drafts::DraftEdit;
use hangar_store::DraftFilter;
use serde::{Deserialize, Serialize};

use super::parse_list;
use crate::error::{ApiError, ApiResult};
use crate::extract::Seen;
use hangar_core::remote::Via;
use hangar_engine::remote::Origin;
use hangar_engine::seen::Subject;

#[derive(Deserialize)]
pub struct DraftQuery {
    status: Option<String>,
    limit: Option<usize>,
    /// Include drafts the owner snoozed (#50), which the Inbox's list leaves out until they return.
    #[serde(default)]
    include_snoozed: bool,
}

/// A draft with the title of the run that proposed it.
#[derive(Serialize)]
pub struct DraftView {
    #[serde(flatten)]
    draft: Draft,
    run_title: Option<String>,
    action_name: Option<String>,
    action_kind: Option<&'static str>,
    /// Agent actions: the outbox it goes through, whether it can create a
    /// draft there, and the undo window after Send.
    via: Option<String>,
    can_send: bool,
    can_draft: bool,
    /// Agent actions: it has tools to search mail for the thread.
    can_search: bool,
    undo_secs: Option<u64>,
    /// The fingerprint of exactly what is shown here ([`hangar_core::seen::draft`], #62): every decision
    /// on this draft (an approval, a rejection, a batch, a chat button) names it and is refused if it changed.
    seen: String,
    /// Who it reaches (`hangar_core::batch::reaches`): the one list the Inbox shows and a batch checks.
    reaches: Vec<String>,
    /// The action's contract, each rule against the draft's current text.
    contract: Vec<hangar_core::contract::RuleCheck>,
    /// Hangar refused it (its contract, or where it goes): it never waited
    /// for a decision.
    refused: bool,
    /// Its case is flagged for possible prompt injection (#2).
    flagged: bool,
    /// The latest a snooze of this draft may end (#50): its earliest deadline, when it has one and it is ahead.
    snooze_limit: Option<chrono::DateTime<chrono::Utc>>,
    /// Telegram and Slack (#43): why it is Inbox only, where it was decided, where it is offered.
    remote: hangar_engine::remote::RemoteDraftView,
}

pub async fn list(State(e): State<Engine>, Query(q): Query<DraftQuery>) -> ApiResult<Vec<DraftView>> {
    let drafts = e
        .store()
        .list_drafts(DraftFilter {
            statuses: parse_list::<DraftStatus>(q.status.as_deref())?,
            run_id: None,
            limit: q.limit,
            ..Default::default()
        })
        .await?;
    let drafts = if q.include_snoozed { drafts } else { e.awake_drafts(drafts).await };
    let mut out = Vec::with_capacity(drafts.len());
    for d in drafts {
        out.push(view(&e, d).await);
    }
    Ok(Json(out))
}

/// One draft as the Inbox shows it.
async fn view(e: &Engine, d: Draft) -> DraftView {
    let reg = e.registry();
    let run = e.store().get_run(&d.run_id).await.ok();
    let flagged = e.draft_flagged(&d).await;
    let run_title = run.map(|r| r.title);
    let action = reg.actions.get(&d.action);
    let (via, can_send, can_draft, can_search, undo_secs) = match action.map(|a| &a.kind) {
        Some(ActionKind::Agent { connector, send, draft, find, undo_secs, .. }) => (
            Some(reg.connectors.get(connector).map_or_else(|| connector.clone(), |c| c.name.clone())),
            send.is_some(),
            draft.is_some(),
            !find.is_empty(),
            Some(*undo_secs),
        ),
        _ => (None, true, false, false, None),
    };
    let contract = e.contract_checks(&d);
    let snooze_limit =
        if d.status == DraftStatus::Pending { e.draft_deadline(&d).await.filter(|at| *at > chrono::Utc::now()) } else { None };
    DraftView {
        snooze_limit,
        remote: e.remote_view(&d).await,
        contract,
        refused: hangar_engine::drafts::refused_by_hangar(d.outcome.as_deref()),
        flagged,
        run_title,
        action_name: action.map(|a| a.name.clone()),
        action_kind: action.map(|a| crate::views::action_kind(&a.kind)),
        via,
        can_send,
        can_draft,
        can_search,
        undo_secs,
        seen: e.draft_seen(&d).await,
        reaches: hangar_core::batch::reaches(&d),
        draft: d,
    }
}

/// A group of drafts the Inbox shows as one row (#45).
#[derive(Serialize)]
pub struct GroupView {
    key: String,
    automation_id: String,
    action: String,
    action_name: Option<String>,
    /// Each draft whole, with its `seen`.
    drafts: Vec<DraftView>,
}

/// The drafts that may be decided together, computed now: nothing is stored.
pub async fn groups(State(e): State<Engine>) -> ApiResult<Vec<GroupView>> {
    let mut out = vec![];
    for g in e.draft_groups().await? {
        let mut drafts = Vec::with_capacity(g.drafts.len());
        for (d, _) in g.drafts {
            drafts.push(view(&e, d).await);
        }
        out.push(GroupView {
            action_name: e.registry().actions.get(&g.action).map(|a| a.name.clone()),
            key: g.key,
            automation_id: g.automation_id,
            action: g.action,
            drafts,
        });
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchBody {
    verb: hangar_engine::batch::Verb,
    /// The drafts exactly as shown: each id with its `seen`.
    drafts: Vec<hangar_engine::batch::Shown>,
    reason: Option<String>,
}

/// Decide the drafts shown, one by one through the same gate as a single decision.
///
/// The batch runs in a task of its own that the request only waits for: a browser that goes away
/// mid-batch cannot stop it halfway, so every draft ends decided or untouched, never claimed and left.
pub async fn batch(State(e): State<Engine>, Json(b): Json<BatchBody>) -> ApiResult<hangar_engine::batch::BatchResult> {
    let task = tokio::spawn(async move { e.decide_batch(b.verb, b.drafts, b.reason).await });
    let done = task.await.map_err(|e| hangar_engine::EngineError::Io(format!("the batch stopped: {e}")))?;
    Ok(Json(done?))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ApproveBody {
    body: Option<String>,
    subject: Option<String>,
    target: Option<String>,
    /// `send` (default) or `draft` (agent actions that can create drafts).
    mode: Deliver,
}

/// Approve: Send it (after the undo window for agent actions), or create a draft.
pub async fn approve(
    State(e): State<Engine>,
    Path(id): Path<String>,
    seen: Seen,
    crate::extract::OptJson(b): crate::extract::OptJson<ApproveBody>,
) -> ApiResult<Draft> {
    let origin = seen_origin(&e, &id, seen).await?;
    let edit = DraftEdit { body: b.body, subject: b.subject, target: b.target };
    Ok(Json(e.decide_draft_via(&id, edit, b.mode, origin).await?))
}

/// An Inbox decision that names what it was made on (#62): the gate compares it with the draft
/// before the draft is claimed and again once it is. One that names nothing is refused here.
async fn seen_origin(e: &Engine, id: &str, seen: Seen) -> Result<Origin, ApiError> {
    match seen.0 {
        Some(hash) => Ok(Origin { via: Via::Inbox, expect: Some(hash) }),
        None => {
            e.store().get_draft(id).await?;
            Err(e.refuse_missing(Subject::Draft(id)).await.into())
        }
    }
}

/// Undo a Send during its undo window.
pub async fn undo(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Draft> {
    Ok(Json(e.undo_send(&id).await?))
}

/// Skip the rest of the undo window.
pub async fn send_now(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Draft> {
    Ok(Json(e.send_now(&id).await?))
}

/// I sent it myself: a failed delivery that sent nothing was done by hand.
pub async fn sent_by_hand(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Draft> {
    Ok(Json(e.sent_by_hand(&id).await?))
}

/// Back to Inbox: a failed delivery that sent nothing is pending again.
pub async fn reopen(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Draft> {
    Ok(Json(e.reopen_draft(&id).await?))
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
) -> ApiResult<Draft> {
    let origin = seen_origin(&e, &id, seen).await?;
    Ok(Json(e.reject_draft_via(&id, b.reason, origin).await?))
}
