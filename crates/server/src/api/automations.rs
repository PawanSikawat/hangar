//! Automations: list, detail, run, health, pause, poll.

use axum::Json;
use axum::extract::{Path, State};
use hangar_core::enums::Agent;
use hangar_core::enums::CaseStatus;
use hangar_core::model::{HealthReport, Run};
use hangar_engine::Engine;
use hangar_engine::runner::StartRun;
use hangar_store::{CaseFilter, RunFilter};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::ApiError;
use crate::error::ApiResult;
use crate::views::{self, AutomationDetail, AutomationSummary};

async fn summary(e: &Engine, id: &str) -> Result<AutomationSummary, ApiError> {
    let reg = e.registry();
    let a = reg.automations.get(id).ok_or_else(|| ApiError::not_found(format!("automation {id} not found")))?;
    let state = e.store().trigger_state(id).await?;
    let last = e.store().list_runs(RunFilter { automation_id: Some(id.to_string()), limit: Some(1), ..Default::default() }).await?;
    let mut s = views::automation_summary(&reg, a, state, e.cached_health(&format!("automation:{id}")).as_ref(), last.first());
    s.shadow = e.shadow_progress(id).await;
    Ok(s)
}

pub async fn list(State(e): State<Engine>) -> ApiResult<Vec<AutomationSummary>> {
    let reg = e.registry();
    let mut out = Vec::with_capacity(reg.automations.len());
    for id in reg.automations.keys() {
        out.push(summary(&e, id).await?);
    }
    out.extend(views::broken_automations(&reg));
    Ok(Json(out))
}

pub async fn detail(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<super::library::WithDesc<AutomationDetail>> {
    let s = summary(&e, &id).await?;
    let runs = e.store().list_runs(RunFilter { automation_id: Some(id.clone()), limit: Some(25), ..Default::default() }).await?;
    let cases = e
        .store()
        .list_cases(CaseFilter { automation_id: Some(id.clone()), status: Some(CaseStatus::Active), limit: Some(50), ..Default::default() })
        .await?;
    let health = e.cached_health(&format!("automation:{id}"));
    let reg = e.registry();
    let mut tools = Vec::new();
    if let Some(r) = reg.resolve(&id) {
        for agent in Agent::ALL {
            let cannot = hangar_core::compat::incompatibilities(&r, *agent);
            let blockers = if cannot.is_empty() { e.agent_ready_for_runs(*agent).await } else { vec![] };
            tools.push(views::ToolChoice {
                id: *agent,
                name: agent.name(),
                current: r.executor.agent() == Some(*agent),
                compatible: cannot.is_empty(),
                reasons: cannot,
                ready: blockers.is_empty(),
                blockers: blockers.into_iter().map(|b| b.detail).collect(),
            });
        }
    }
    let view = views::automation_detail(&reg, e.problem_views(Some(("automation", &id))), s, health, runs, cases, tools)
        .ok_or_else(|| ApiError::not_found(format!("automation {id} not found")))?;
    Ok(Json(super::library::with_desc(&e, &hangar_engine::definitions::TagTarget::Automation(id), view).await))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct StartBody {
    inputs: Map<String, Value>,
    /// "Run with": another AI tool and/or model for this run only.
    agent: Option<Agent>,
    model: Option<String>,
}

pub async fn start(
    State(e): State<Engine>,
    Path(id): Path<String>,
    crate::extract::OptJson(b): crate::extract::OptJson<StartBody>,
) -> ApiResult<Run> {
    let model = b.model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
    let req = StartRun { agent: b.agent, model, via: Some("ui"), ..StartRun::manual(b.inputs) };
    Ok(Json(e.start_run(&id, req).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentBody {
    agent: Agent,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    effort: Option<String>,
}

/// What Hangar did with the automation's most recent events.
pub async fn events(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Vec<hangar_core::model::EventRecord>> {
    if !e.registry().automations.contains_key(&id) {
        return Err(ApiError::not_found(format!("automation {id} not found")));
    }
    Ok(Json(e.store().list_events(&id, 30).await?))
}

/// "Run on this": run an event Hangar saw but did not run.
pub async fn run_event(State(e): State<Engine>, Path((id, eid)): Path<(String, String)>) -> ApiResult<Run> {
    Ok(Json(e.run_event(&id, &eid).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantBody {
    kind: hangar_engine::definitions::GrantKind,
    value: String,
    #[serde(default)]
    dry_run: bool,
}

/// A one-click fix: grant one more program or host (`dry_run` shows the change).
///
/// The dry run returns the change and its `seen`; writing it names that `seen` (#62) and is refused,
/// inside the edit, if the change it would write is no longer the one shown.
pub async fn grant(
    State(e): State<Engine>,
    Path(id): Path<String>,
    seen: crate::extract::Seen,
    Json(b): Json<GrantBody>,
) -> ApiResult<Value> {
    if !b.dry_run && seen.0.is_none() {
        return Err(e.refuse_missing(hangar_engine::seen::Subject::Change(&id)).await.into());
    }
    let (diff, file) = e.add_grant_seen(&id, b.kind, &b.value, b.dry_run, seen.as_deref().filter(|_| !b.dry_run)).await?;
    let seen = hangar_core::seen::change(&file, &diff);
    Ok(Json(json!({ "diff": diff, "file": file, "applied": !b.dry_run, "seen": seen })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescribeBody {
    sentence: String,
    /// The id of this New… flow (for the friction log); ignored when it is not an id.
    #[serde(default)]
    flow: Option<String>,
}

/// Describe it (#32): a draft from a sentence. Nothing is written.
pub async fn describe(State(e): State<Engine>, Json(b): Json<DescribeBody>) -> ApiResult<hangar_engine::compose::DescribeView> {
    Ok(Json(e.describe_automation_in(&b.sentence, b.flow.as_deref()).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescribeExampleBody {
    /// Pasted text.
    #[serde(default)]
    text: Option<String>,
    /// A GitHub pull request or issue address.
    #[serde(default)]
    url: Option<String>,
    /// One sentence: what to do with items like the example.
    #[serde(default)]
    intent: String,
    /// "Not quite": what to fix, with `previous`.
    #[serde(default)]
    note: Option<String>,
    /// The kept draft being redrafted.
    #[serde(default)]
    previous: Option<String>,
    #[serde(default)]
    flow: Option<String>,
}

/// A new automation from an example (#48): a draft, and a shadow run of it on the example. Nothing
/// is written, and the run can send nothing.
pub async fn describe_example(
    State(e): State<Engine>,
    Json(b): Json<DescribeExampleBody>,
) -> ApiResult<hangar_engine::example::ExampleView> {
    use hangar_engine::example::{ExampleInput, ExampleRequest};
    let input = match (b.text, b.url) {
        (Some(t), None) => Some(ExampleInput::Text(t)),
        (None, Some(u)) => Some(ExampleInput::Github(u)),
        (None, None) => None,
        (Some(_), Some(_)) => return Err(hangar_engine::EngineError::Invalid("give pasted text or an address, not both".into()).into()),
    };
    Ok(Json(e.describe_from_example(ExampleRequest { input, intent: b.intent, note: b.note, previous: b.previous, flow: b.flow }).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveDescribedBody {
    draft_id: String,
    #[serde(default)]
    actions: Vec<String>,
}

/// Save a draft paused, with the actions the owner ticked. Returns its id.
pub async fn save_described(State(e): State<Engine>, Json(b): Json<SaveDescribedBody>) -> ApiResult<Value> {
    let id = e.save_described(&b.draft_id, b.actions).await?;
    Ok(Json(json!({ "id": id })))
}

/// Why it does (not) run now, and when it runs next (#29).
pub async fn why(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::why::WhyView> {
    Ok(Json(e.why(&id).await?))
}

/// Its soft limits with their hard ones and recent runs (#25).
pub async fn limits(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Vec<hangar_engine::limits::LimitState>> {
    Ok(Json(e.limit_states(&id).await?))
}

/// The actions it may draft (#23): what its default lets it draft for
/// unnamed, what its runs used, and whether Tighten… is offered.
pub async fn scope(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::scope::ScopeView> {
    Ok(Json(e.action_scope(&id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TightenBody {
    keep: Vec<String>,
    #[serde(default)]
    hash: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

/// Tighten…: `default: never` plus the actions kept. `dry_run` shows the
/// change and the file's hash; applying needs that hash and the same list.
pub async fn tighten(
    State(e): State<Engine>,
    Path(id): Path<String>,
    Json(b): Json<TightenBody>,
) -> ApiResult<hangar_engine::scope::TightenPreview> {
    Ok(Json(e.tighten(&id, &b.keep, b.hash.as_deref(), b.dry_run).await?))
}

/// Change the automation's AI tool (rewrites its `executor:` entry).
pub async fn set_agent(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<AgentBody>) -> ApiResult<Value> {
    let spec = e.set_automation_agent(&id, b.agent, b.model, b.effort).await?;
    Ok(Json(json!({ "agent": spec.agent(), "model": spec.model(), "effort": spec.effort() })))
}

pub async fn health(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<HealthReport> {
    if !e.registry().automations.contains_key(&id) && e.registry().problems_for("automation", &id).is_empty() {
        return Err(ApiError::not_found(format!("automation {id} not found")));
    }
    Ok(Json(e.automation_health(&id).await))
}

#[derive(Deserialize)]
pub struct PauseBody {
    paused: bool,
}

pub async fn pause(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<PauseBody>) -> ApiResult<Value> {
    e.set_paused(&id, b.paused).await?;
    Ok(Json(json!({ "paused": b.paused })))
}

pub async fn poll(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Vec<Run>> {
    Ok(Json(e.poll(&id).await?))
}

/// What an automation spent this month (#5).
pub async fn spend(
    axum::extract::State(e): axum::extract::State<hangar_engine::Engine>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> crate::error::ApiResult<hangar_engine::budget::AutomationSpend> {
    Ok(axum::Json(e.automation_spend(&id).await?))
}

/// The Evals card (#3).
pub async fn evals(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::evals::EvalsView> {
    Ok(Json(e.evals_view(&id).await?))
}

#[derive(Debug, Default, serde::Deserialize)]
pub struct RunEvals {
    /// Only these evals (all when empty).
    #[serde(default)]
    names: Vec<String>,
}

/// Run an automation's evals; 409 while a set runs, while held or over a budget.
pub async fn run_evals(State(e): State<Engine>, Path(id): Path<String>, Json(b): Json<RunEvals>) -> ApiResult<hangar_core::eval::EvalSet> {
    Ok(Json(e.start_evals(&id, &b.names, "me").await?))
}

/// Make a finished set the baseline.
pub async fn accept_evals(State(e): State<Engine>, Path(set): Path<String>) -> ApiResult<hangar_core::eval::EvalSet> {
    Ok(Json(e.accept_evals(&set, "me").await?))
}

/// The Learning card's cheaper-model section (#14 slice 7).
pub async fn model(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::modelcheck::ModelView> {
    Ok(Json(e.model_view(&id).await?))
}

/// Check sonnet with the automation's evals, on the owner's click.
pub async fn check_model(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_core::eval::EvalSet> {
    Ok(Json(e.check_model(&id, "me").await?))
}

/// Try sonnet beside the next real runs (#14 slice 15), on the owner's click.
pub async fn start_trial(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_core::trial::Trial> {
    Ok(Json(e.start_trial(&id, "me").await?))
}

/// Stop the running trial.
pub async fn stop_trial(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_core::trial::Trial> {
    Ok(Json(e.stop_trial(&id, "me").await?))
}

/// Steps you keep re-running (#14 slice 12), with your notes.
pub async fn steps(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Vec<hangar_engine::steps::StepHint>> {
    Ok(Json(e.step_hints(&id).await?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposeStep {
    pub title: String,
}

/// On your click: a rule for one step, from your notes (a proposal in the Inbox).
pub async fn propose_step(
    State(e): State<Engine>,
    Path(id): Path<String>,
    Json(b): Json<ProposeStep>,
) -> ApiResult<Option<hangar_core::analyse::Proposal>> {
    Ok(Json(e.propose_step(&id, &b.title).await?))
}

/// Programs its runs never used (#14 slice 11): notes only, never edited.
pub async fn grant_notes(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Vec<hangar_core::cap_tune::Finding>> {
    Ok(Json(e.grant_notes(&id).await?))
}

/// The Learning card's knowledge gaps (#14 slice 9).
pub async fn gaps(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::gaps::GapsView> {
    Ok(Json(e.knowledge_gaps(&id).await?))
}

/// Check again: search the gaps' words in the current index.
pub async fn check_gaps(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::gaps::GapsView> {
    Ok(Json(e.check_gaps(&id).await?))
}

/// Dismiss a gap, with the number of cases the owner saw.
#[derive(Debug, Deserialize)]
pub struct DismissGap {
    pub cases: usize,
}

pub async fn dismiss_gap(
    State(e): State<Engine>,
    Path((id, key)): Path<(String, String)>,
    Json(b): Json<DismissGap>,
) -> ApiResult<hangar_engine::gaps::GapsView> {
    e.dismiss_gap(&id, &key, b.cases).await?;
    Ok(Json(e.knowledge_gaps(&id).await?))
}

/// Findings you keep dropping (#78), with your reasons.
pub async fn drops(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<hangar_engine::drops::DropHint> {
    Ok(Json(e.drop_hints(&id).await?))
}

/// On your click: a rule for the findings you keep dropping (a proposal in the Inbox).
pub async fn propose_drops(State(e): State<Engine>, Path(id): Path<String>) -> ApiResult<Option<hangar_core::analyse::Proposal>> {
    Ok(Json(e.propose_drops(&id).await?))
}
