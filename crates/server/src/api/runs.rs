//! Runs and cases.

use axum::Json;
use axum::extract::{Path, Query, State};
use hangar_core::enums::{CaseCloser, CaseStatus, Closure, RunStatus};
use hangar_core::model::{ActionItem, Case, Draft, Run};
use hangar_core::spec::automation::LifecycleSpec;
use hangar_engine::Engine;
use hangar_engine::workspace::{self, RunDir};
use hangar_store::{CaseFilter, DraftFilter, ItemFilter, RunFilter};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::parse_list;
use crate::error::ApiResult;
use crate::extract::Seen;
use hangar_engine::seen::Subject;

#[derive(Deserialize)]
pub struct RunQuery {
    automation: Option<String>,
    case: Option<String>,
    status: Option<String>,
    closure: Option<String>,
    limit: Option<usize>,
}

/// A run in a list, marked when it waits for a look after signs of injection.
#[derive(Serialize)]
pub struct RunRow {
    #[serde(flatten)]
    run: Run,
    possible_injection: bool,
    /// `verify` while the run waits for Verify safety on its tool (#42).
    waiting_for: Option<&'static str>,
    /// When its automatic retry is due, while one waits (#73).
    retrying_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub async fn list(State(e): State<Engine>, Query(q): Query<RunQuery>) -> ApiResult<Vec<RunRow>> {
    let f = RunFilter {
        automation_id: q.automation,
        case_id: q.case,
        statuses: parse_list::<RunStatus>(q.status.as_deref())?,
        closures: parse_list::<Closure>(q.closure.as_deref())?,
        limit: q.limit,
        ..RunFilter::default()
    };
    let waiting: std::collections::BTreeSet<String> = e
        .store()
        .list_items(hangar_store::ItemFilter { tag: Some(hangar_engine::hold::TRIPWIRE_TAG.into()), ..Default::default() })
        .await?
        .into_iter()
        .filter(|i| !i.status.is_resolved())
        .filter_map(|i| i.run_id)
        .collect();
    let retrying = e.store().pending_auto_retry_times().await?;
    Ok(Json(
        e.store()
            .list_runs(f)
            .await?
            .into_iter()
            .map(|run| RunRow {
                possible_injection: waiting.contains(&run.id),
                waiting_for: e.run_waiting_for(&run.id),
                retrying_at: retrying.get(&run.id).copied(),
                run,
            })
            .collect(),
    ))
}

#[derive(Serialize)]
pub struct RunDetail {
    #[serde(flatten)]
    run: Run,
    active: bool,
    /// `verify` while the run waits for Verify safety on its tool (#42).
    waiting_for: Option<&'static str>,
    /// Calls Hangar ran for it through Hangar-run tools (finished or refused).
    tool_calls: Vec<hangar_engine::tools::ToolCall>,
    /// What it looked up in its knowledge packs (#15): keys and counts, never text.
    lookups: Vec<hangar_engine::kindex::Lookup>,
    /// Signs of prompt injection it showed, and whether the owner decided (#2).
    trip: Option<hangar_engine::hold::RunTrip>,
    /// What the run asks of the owner, with Hangar's recommendation (#46): the hold, or a blocked run.
    question: Option<hangar_core::question::Question>,
    items: Vec<ActionItem>,
    drafts: Vec<Draft>,
    case: Option<Case>,
    /// Over a soft limit, against today's limits (#25).
    over_soft: Vec<hangar_engine::limits::OverSoft>,
    /// The fingerprint of what the page shows about the run (#62): Not an attack and Retry name it.
    seen: String,
    /// Automatic retries (#73): its place in the chain, the attempts, the retry that waits, why none follows.
    auto_retry: Option<hangar_engine::autoretry::AutoRetryView>,
}

pub async fn detail(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<RunDetail> {
    let run = e.store().get_run(&id).await?;
    let items = e.store().list_items(ItemFilter { run_id: Some(id.clone()), ..Default::default() }).await?;
    let drafts: Vec<Draft> = e
        .store()
        .list_drafts(DraftFilter { run_id: Some(id.clone()), ..Default::default() })
        .await?
        .into_iter()
        .map(Draft::without_page_text)
        .collect();
    let case = match &run.case_id {
        Some(c) => e.store().get_case(c).await.ok(),
        None => None,
    };
    let tool_calls = hangar_engine::tools::calls(e.layout().root(), &id).into_iter().filter(|c| c.phase != "started").collect();
    let trip = e.run_trip(&run).await?;
    let question = e.run_question(&run, trip.as_ref()).await;
    let lookups = hangar_engine::kindex::lookups(e.layout().root(), &id);
    let over_soft = if run.status == hangar_core::enums::RunStatus::Succeeded && run.stop.is_none() && !run.is_eval() {
        hangar_engine::limits::over_soft(&e.registry(), &run)
    } else {
        vec![]
    };
    let seen = e.seen_of(hangar_engine::seen::Subject::Run(&id)).await?;
    let auto_retry = e.auto_retry_view(&run).await?;
    Ok(Json(RunDetail {
        seen,
        auto_retry,
        active: e.is_active(&id),
        waiting_for: e.run_waiting_for(&id),
        run,
        items,
        drafts,
        case,
        tool_calls,
        lookups,
        trip,
        question,
        over_soft,
    }))
}

#[derive(Deserialize)]
pub struct TranscriptQuery {
    from: Option<usize>,
}

/// Transcript lines from `from` on (parsed JSON where possible), and the next offset.
pub async fn transcript(State(e): State<Engine>, Path(id): Path<String>, Query(q): Query<TranscriptQuery>) -> ApiResult<Value> {
    e.store().get_run(&id).await?;
    let dir = RunDir::new(e.layout().run_dir(&id));
    let (lines, next) =
        workspace::read_transcript(&dir.transcript(), q.from.unwrap_or(0), 2000).map_err(hangar_engine::EngineError::from)?;
    let lines: Vec<Value> = lines.into_iter().map(|l| serde_json::from_str(&l).unwrap_or(Value::String(l))).collect();
    Ok(Json(json!({ "lines": lines, "next": next })))
}

/// The prompts as they were sent.
pub async fn prompt(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Value> {
    e.store().get_run(&id).await?;
    let root = e.layout().run_dir(&id);
    let read = |f: &str| std::fs::read_to_string(root.join(f)).ok();
    Ok(Json(
        json!({ "prompt": read(workspace::PROMPT_FILE), "system_prompt": read(workspace::SYSTEM_PROMPT_FILE), "workspace": root.join(workspace::WORKSPACE_DIR).display().to_string() }),
    ))
}

pub async fn cancel(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Value> {
    e.cancel_run(&id).await?;
    Ok(Json(json!({ "cancelling": true })))
}

/// The owner looked at a run that showed signs of injection: not an attack.
pub async fn not_an_attack(State(e): State<Engine>, Path(id): Path<String>, seen: Seen) -> ApiResult<Run> {
    Ok(Json(e.guarded(Subject::Run(&id), seen.as_deref(), e.not_an_attack(&id)).await?))
}

pub async fn retry(State(e): State<Engine>, Path(id): Path<String>, seen: Seen) -> ApiResult<Run> {
    Ok(Json(e.guarded(Subject::Run(&id), seen.as_deref(), e.retry_run(&id)).await?))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct RerunBody {
    /// Step titles to do again (empty: all).
    steps: Vec<String>,
    note: Option<String>,
    max_budget_usd: Option<f64>,
}

/// "Re-run…": continue a run on the same case, doing only the chosen steps.
pub async fn rerun(
    State(e): State<Engine>,
    Path(id): Path<String>,
    crate::extract::OptJson(b): crate::extract::OptJson<RerunBody>,
) -> ApiResult<Run> {
    Ok(Json(e.rerun(&id, b.steps, b.note, b.max_budget_usd).await?))
}

/// The run's Overview card: steps, what it missed, warnings, errors, refused commands.
pub async fn overview(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::overview_run::RunOverview> {
    Ok(Json(e.run_overview(&id).await?))
}

#[derive(Deserialize)]
pub struct CaseQuery {
    automation: Option<String>,
    status: Option<CaseStatus>,
    limit: Option<usize>,
}

pub async fn cases(State(e): State<Engine>, Query(q): Query<CaseQuery>) -> ApiResult<Vec<Case>> {
    Ok(Json(
        e.store().list_cases(CaseFilter { automation_id: q.automation, status: q.status, limit: q.limit, ..Default::default() }).await?,
    ))
}

#[derive(Serialize)]
pub struct CaseDetail {
    #[serde(flatten)]
    case: Case,
    runs: Vec<Run>,
    items: Vec<ActionItem>,
    /// The automation's lifecycle: what one case is and when it is done.
    lifecycle: Option<LifecycleSpec>,
}

pub async fn case(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<CaseDetail> {
    let case = e.store().get_case(&id).await?;
    let runs = e.case_runs(&case).await?;
    let items = e.store().list_items(ItemFilter { case_id: Some(id), ..Default::default() }).await?;
    let lifecycle = e.registry().automations.get(&case.automation_id).and_then(|a| a.spec.lifecycle.clone());
    Ok(Json(CaseDetail { case, runs, items, lifecycle }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloseBody {
    reason: String,
}

/// Close a case by hand, with why it is done.
pub async fn close_case(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<CloseBody>) -> ApiResult<Case> {
    Ok(Json(e.close_case(&id, CaseCloser::Me, &b.reason, None).await?))
}

pub async fn reopen_case(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Case> {
    Ok(Json(e.reopen_case(&id).await?))
}

#[derive(Debug, Default, serde::Deserialize)]
pub struct RaiseBody {
    #[serde(default)]
    dry_run: bool,
}

/// "Raise its timeout" / "Raise its run cap" (#14): the exact change with
/// `dry_run`, else applied.
pub async fn raise(
    axum::extract::State(e): axum::extract::State<hangar_engine::Engine>,
    axum::extract::Path(id): axum::extract::Path<String>,
    axum::Json(b): axum::Json<RaiseBody>,
) -> crate::error::ApiResult<hangar_engine::definitions::Raise> {
    Ok(axum::Json(e.raise_limit(&id, b.dry_run).await?))
}
