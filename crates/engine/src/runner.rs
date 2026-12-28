//! The run lifecycle.
//!
//! ```text
//! start_run ─► queued ─► (slot free) ─► running ─► preflight health
//!                                         │            │ fail ─► blocked (+ "fix" items)
//!                                         │            ▼
//!                                         │        executor ─► ingest result ─► succeeded | failed
//!                                         └─ cancel ─────────────────────────► cancelled
//! ```
//!
//! Every terminal run gets its closure derived from its action items. Failed and
//! blocked runs get a required item, so they stay open until someone looks.

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use futures::FutureExt as _;
use hangar_core::enums::{
    Agent, CaseCloser, Closure, DraftStatus, ItemStatus, Owner, Policy, Priority, RunStatus, TriageState, TriggerKind,
};
use hangar_core::model::{ActionItem, Case, Draft, Run, RunContext, RunKind, Triage, new_id, normalize_tags};
use hangar_core::outside::WebUrl;
use hangar_core::result::{Outcome, RunResult, parse_due, run_result_schema};
use hangar_core::spec::automation::{ExecutorSpec, LifecycleSpec};
use hangar_store::RunFilter;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::context::RunEngine;
use crate::executor::{ExecError, ExecOutput, ExecRequest};
use crate::hold::{HELD_OUTCOME, TRIPWIRE_TAG, unexpected_recipients, unexpected_target};
use crate::prompt::{self, OfferedAction};
use crate::tripwire::{Kind as TripKind, Tripwire};
use crate::workspace::RunDir;
use crate::{Engine, EngineError, Result};

/// Tag on items the engine creates itself (failures, blocked checks).
pub const ENGINE_TAG: &str = "hangar";

/// Tool calls audited one row each per run; the rest are counted in one row.
const MAX_AUDITED_CALLS: usize = 200;

/// A tag only Hangar may put on an item: an agent or a triage answer cannot
/// claim it (it decides how the engine resolves the item, #40 X2-F05).
pub(crate) fn reserved_tag(t: &str) -> bool {
    t == ENGINE_TAG || t == TRIPWIRE_TAG
}

/// Recording a finished run that could not be saved (#18): the first wait,
/// the longest, and how long Hangar keeps trying before a restart settles it.
const SAVE_RETRY_FIRST: std::time::Duration = std::time::Duration::from_secs(1);
const SAVE_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(30);
/// At most one "could not save its records" notification in this long.
/// What an `auto` draft says when its run went over the caps.
const OVER_OUTCOME: &str = "Held for you: its policy is auto, but this run went over its limits (see its action item).";
const RECORDS_ALARM_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// The start of a failed run's required item's title.
const FAILURE_ITEM: &str = "Investigate failed run: ";
/// The title of the one item for a sweep that could not look (#88 T13-F008).
const BLIND_SWEEP_ITEM: &str = "Could not check for processes runs left running";
/// Its key in the store: one unresolved item for the machine, whichever run raised it first (`Store::save_item_once`).
const BLIND_SWEEP_KEY: &str = "blind-sweep";
const SAVE_RETRY_FOR: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// How a run is being started.
#[derive(Debug, Clone)]
pub struct StartRun {
    pub trigger: TriggerKind,
    pub inputs: Map<String, Value>,
    pub event: Option<Value>,
    pub case_id: Option<String>,
    pub title: Option<String>,
    /// The run this one retries; its engine-created items close when this succeeds.
    pub retry_of: Option<String>,
    /// The token of the owner's Retry claim on `retry_of` (`Store::claim_manual_retry`): the run is saved, and linked to
    /// the claim, in one transaction, and is refused when the claim is no longer this caller's.
    pub manual_retry_claim: Option<String>,
    /// Who started it, for the audit log.
    pub actor: String,
    /// Where an owner's start came from, for the audit log (#77): `ui` for the app's Run button, `cli` for `hangar run`.
    /// Only `ui` counts as a start by hand when Hangar looks for a routine: a crontab line or a script that runs
    /// `hangar run` is a schedule the owner already keeps.
    pub via: Option<&'static str>,
    /// "Run with": another AI tool (and model) for this run only.
    pub agent: Option<Agent>,
    pub model: Option<String>,
    /// A re-run's focus, note and cost cap (knowledge versions are filled in
    /// when the run starts).
    pub context: RunContext,
}

/// What a new run is (#64): its kind, with what that kind needs. Only these can be started, so
/// every run is created with a kind and an eval set only where the kind has one.
pub(crate) enum NewRun {
    /// A run of a saved automation.
    Real,
    /// A run of eval set `set` (`evals.rs`).
    Eval { set: String },
    /// The twin of a real run in model trial `set` (`modeltrial.rs`).
    Trial { set: String },
    /// A try of a draft from an example (`example.rs`): from its private snapshot, under `set`.
    Shadow { set: String, run: crate::engine::ShadowRun },
}

impl NewRun {
    fn split(self) -> (RunKind, Option<String>, Option<crate::engine::ShadowRun>) {
        match self {
            NewRun::Real => (RunKind::Real, None, None),
            NewRun::Eval { set } => (RunKind::Eval, Some(set), None),
            NewRun::Trial { set } => (RunKind::Trial, Some(set), None),
            NewRun::Shadow { set, run } => (RunKind::Shadow, Some(set), Some(run)),
        }
    }
}

impl StartRun {
    /// A manual run with these inputs.
    pub fn manual(inputs: Map<String, Value>) -> Self {
        Self {
            trigger: TriggerKind::Manual,
            inputs,
            event: None,
            case_id: None,
            title: None,
            retry_of: None,
            manual_retry_claim: None,
            actor: "me".into(),
            via: None,
            agent: None,
            model: None,
            context: RunContext::default(),
        }
    }
}

impl Engine {
    /// Queue a real run. Returns at once; the run executes in the background.
    pub async fn start_run(&self, automation_id: &str, req: StartRun) -> Result<Run> {
        self.start_run_as(automation_id, req, NewRun::Real).await
    }

    /// Queue a run of the given kind (#64). The kind is chosen by the code that starts the run and
    /// written into its row: `evals.rs` starts eval runs, `modeltrial.rs` twins, `example.rs`
    /// shadow tries, and everything else a real run. A kind that needs an eval set or a private
    /// snapshot cannot be named without one (`NewRun`).
    pub(crate) async fn start_run_as(&self, automation_id: &str, mut req: StartRun, new: NewRun) -> Result<Run> {
        let (kind, eval, shadow) = new.split();
        req.model = crate::definitions::clean_model(req.model.take())?;
        if self.inner.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(EngineError::Conflict("Hangar is stopping; start the run once it is running again".into()));
        }
        let reg = shadow.as_ref().map_or_else(|| self.registry(), |s| Arc::clone(&s.reg));
        let a = reg.automations.get(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        self.refuse_if_held(automation_id).await?;
        // One run of an automation at a time, across processes too (#73): a retry another Hangar is running is not overlapped.
        if kind == RunKind::Real && req.context.auto_retry.is_none() {
            self.refuse_beside_a_retry_elsewhere(automation_id).await?;
        }
        // Over a monthly cap (#5): refused before any run exists, told once a month.
        if let Some(r) = self.over_budget_closed(&reg, Some(automation_id)).await {
            // A trial's twin only stops its trial: no Inbox item for it (#14 slice 15).
            if kind != RunKind::Trial {
                self.budget_reached(&r).await;
            }
            return Err(EngineError::Conflict(r.message));
        }
        // A nearly full disk (#19): refused before any run exists. The
        // scheduler checked it already this tick (its own starts).
        if req.actor != "hangar"
            && let Some(why) = self.disk_refusal().await
        {
            return Err(EngineError::Conflict(why));
        }
        let inputs = resolve_inputs(&a.spec.inputs, req.inputs)?;
        // A shadow run's row keeps what the inputs were (their size and hash), never the text.
        let (inputs, shadow) = match shadow {
            Some(mut s) => {
                s.inputs = inputs.clone();
                let kept = inputs
                    .iter()
                    .map(|(k, v)| {
                        let text = v.as_str().map_or_else(|| v.to_string(), String::from);
                        (
                            k.clone(),
                            Value::String(format!(
                                "(not kept: {} characters, sha256 {})",
                                text.chars().count(),
                                &crate::evals::sha256(text.as_bytes())[..12]
                            )),
                        )
                    })
                    .collect();
                (kept, Some(s))
            }
            None => (inputs, None),
        };
        let title = hangar_core::analyse::clean_title(&req.title.unwrap_or_else(|| default_title(&a.spec.name, &inputs)));
        let declared = reg.executor_of(&a.spec);
        if req.agent.is_some() || req.model.is_some() {
            if declared.agent().is_none() {
                return Err(EngineError::Invalid("this automation runs a command, not an AI tool".into()));
            }
            if let (Some(agent), Some(r)) = (req.agent, reg.resolve(automation_id))
                && let Some(why) = hangar_core::compat::incompatibilities(&r, agent).first()
            {
                return Err(EngineError::Invalid(format!("{} cannot run this automation: it {why}", agent.name())));
            }
        }
        let spec = reg.settings.complete(&run_with(&declared, req.agent, req.model.clone()));
        let run = Run {
            id: new_id(),
            automation_id: automation_id.to_string(),
            case_id: req.case_id,
            trigger: req.trigger,
            title,
            status: RunStatus::Queued,
            closure: Closure::Open,
            summary: None,
            error: None,
            inputs: Value::Object(inputs),
            event: req.event,
            findings: vec![],
            cost_usd: None,
            agent: spec.agent(),
            model: spec.model().map(String::from),
            tokens: None,
            steps: vec![],
            deadline: None,
            context: req.context.clone(),
            kind,
            eval,
            stop: None,
            created_at: self.now(),
            started_at: None,
            finished_at: None,
        };
        if let Some(s) = shadow
            && let Ok(mut m) = self.inner.shadow.lock()
        {
            m.insert(run.id.clone(), s);
        }
        // Counted from before the row exists until the run is in `active`: not an orphan in between.
        let starting = crate::engine::Starting::new(&self.inner);
        let saved = match (&req.manual_retry_claim, &req.retry_of) {
            (Some(token), Some(old)) => match self.inner.store.save_run_for_manual_retry(run.clone(), old, token).await {
                Ok(true) => Ok(()),
                Ok(false) => {
                    self.forget_shadow(&run.id);
                    return Err(EngineError::Conflict("this run was already retried; open its retry".into()));
                }
                Err(e) => Err(e),
            },
            _ => self.inner.store.save_run(run.clone()).await,
        };
        if let Err(e) = saved {
            self.forget_shadow(&run.id);
            return Err(e.into());
        }
        self.audit(
            &req.actor,
            "run.queued",
            format!("run:{}", run.id),
            json!({ "automation": automation_id, "trigger": run.trigger, "retry_of": req.retry_of, "agent": run.agent, "model": run.model, "via": req.via }),
        )
        .await;
        self.inner.bus.publish("run", Some(&run.id));
        // One run of an automation at a time (#73): a pending automatic retry gives way to this run, and a
        // running one is stopped. A retry itself never does.
        if kind == RunKind::Real && req.context.auto_retry.is_none() {
            self.auto_retry_give_way(automation_id, req.retry_of.as_deref()).await;
        }

        let token = CancellationToken::new();
        if let Ok(mut active) = self.inner.active.lock() {
            // Under the lock `stop_all_runs` sets `stopping` in: a run that got
            // past the check above while Hangar began to stop is cancelled here.
            if self.inner.stopping.load(std::sync::atomic::Ordering::SeqCst) {
                token.cancel();
            }
            active.insert(run.id.clone(), token.clone());
        }
        drop(starting);
        let engine = self.clone();
        let id = run.id.clone();
        tokio::spawn(async move {
            // The claim ends however this task does, a panic included (#40 X1-F12).
            let _claim = crate::engine::ActiveClaim::new(&engine, &id);
            let ran = std::panic::AssertUnwindSafe(engine.execute(&id, token, req.retry_of)).catch_unwind().await;
            if ran.is_err() {
                engine.fail_panicked_run(&id).await;
            }
            engine.forget_shadow(&id);
        });
        Ok(run)
    }
}

impl<S: crate::Scope> Engine<S> {
    /// A shadow run's snapshot and example, dropped when it ends (a run that is not one has none).
    pub(crate) fn forget_shadow(&self, run_id: &str) {
        if let Ok(mut m) = self.inner.shadow.lock() {
            m.remove(run_id);
        }
    }
}

impl Engine {
    /// `execute` panicked: a run still queued or running ends failed with a
    /// required item, so it is not left `running` in the database with
    /// nothing behind it (#40 X1-F12).
    pub(crate) async fn fail_panicked_run(&self, run_id: &str) {
        tracing::error!("run {run_id} panicked");
        let Ok(run) = self.inner.store.get_run(run_id).await else { return };
        if run.status.is_terminal() {
            return;
        }
        self.scope_of(&run).fail_panicked(run).await;
    }
}

impl RunEngine {
    /// The run a panic left unfinished ends failed.
    async fn fail_panicked(&self, mut run: Run) {
        run.status = RunStatus::Failed;
        run.error = Some("Hangar hit an internal error while running this. Retry the run; if it happens again, report it.".into());
        if !run.is_eval() {
            self.announce_failure(&run).await;
        }
        self.finish(run, None).await;
    }

    /// Note which version of each knowledge pack this run reads, and keep the
    /// packs' version history current.
    async fn record_knowledge(&self, run: &mut Run) {
        let reg = self.registry();
        let Some(r) = reg.resolve(&run.automation_id) else { return };
        let now = self.now();
        let mut refs = Vec::new();
        for k in &r.knowledge {
            // A pack it looks up is indexed before it starts, the first time (#15).
            if k.spec.access.lookup() && self.knowledge_generation(&k.id).is_none() {
                let _ = self.index_pack(&k.id).await;
            }
            let version = crate::knowledge::version(k).await;
            if let Some(v) = &version {
                self.update_knowledge_state(&k.id, |st| st.observe(v, now)).await;
            }
            refs.push(hangar_core::model::KnowledgeRef { id: k.id.clone(), version, generation: self.knowledge_generation(&k.id) });
        }
        run.context.knowledge = refs;
        let _ = self.save_run(run).await;
    }
}

impl Engine {
    /// "Re-run…": continue `run_id` on the same case, doing only `focus`
    /// (step titles; empty for all), with an optional note and cost cap.
    pub async fn rerun(&self, run_id: &str, focus: Vec<String>, note: Option<String>, max_budget_usd: Option<f64>) -> Result<Run> {
        let old = self.inner.store.get_run(run_id).await?;
        if !old.status.is_terminal() {
            return Err(EngineError::Conflict("the run is still in progress".into()));
        }
        refuse_eval(&old)?;
        if max_budget_usd.is_some_and(|b| b <= 0.0 || !b.is_finite()) {
            return Err(EngineError::Invalid("the cost cap must be a positive number of dollars".into()));
        }
        // A re-run is a new real run of a saved automation, so it reads the definitions as they are now: it is on the live
        // engine (an eval run is refused above), never in a run's scope.
        let reg = self.registry();
        let a =
            reg.automations.get(&old.automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {}", old.automation_id)))?;
        // A re-run's cap never goes above the automation's own or the home's per-run cap.
        let limit = [reg.executor_of(&a.spec).max_budget_usd(), reg.settings.budget.per_run_usd].into_iter().flatten().reduce(f64::min);
        if let (Some(cap), Some(limit)) = (max_budget_usd, limit)
            && cap > limit
        {
            return Err(EngineError::Invalid(format!("the cost cap can be at most ${limit:.2}, this automation's per-run limit")));
        }
        let known: Vec<&str> = a.spec.steps.iter().map(|s| s.title.as_str()).collect();
        if let Some(bad) = focus.iter().find(|f| !known.contains(&f.as_str())) {
            return Err(EngineError::Invalid(format!("`{bad}` is not a step of {}", a.spec.name)));
        }
        let req = StartRun {
            trigger: TriggerKind::Retry,
            inputs: old.inputs.as_object().cloned().unwrap_or_default(),
            event: old.event.clone(),
            case_id: old.case_id.clone(),
            title: Some(format!("Re-run: {}", old.title.trim_start_matches("Re-run: "))),
            retry_of: Some(old.id.clone()),
            manual_retry_claim: None,
            actor: "me".into(),
            via: None,
            agent: old.agent,
            model: old.model.clone(),
            context: RunContext {
                rerun_of: Some(old.id.clone()),
                focus,
                note: note.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()),
                max_budget_usd,
                ..RunContext::default()
            },
        };
        self.start_run(&old.automation_id, req).await
    }

    /// Start a new run with the same inputs and event as `run_id`, on the AI tool and model it ran with and under the
    /// re-run's focus, note and cost cap, if it had them. One Retry per run: the request whose claim takes it starts the
    /// run, and a second click, tab or API call is refused (AGENTS.md rule 6).
    pub async fn retry_run(&self, run_id: &str) -> Result<Run> {
        let old = self.inner.store.get_run(run_id).await?;
        if !old.status.is_terminal() {
            return Err(EngineError::Conflict("the run is still in progress".into()));
        }
        refuse_eval(&old)?;
        let token = new_id();
        if !self.inner.store.claim_manual_retry(&old.id, &token, self.now()).await? {
            return Err(EngineError::Conflict("this run was already retried; open its retry".into()));
        }
        let req = StartRun {
            trigger: TriggerKind::Retry,
            inputs: old.inputs.as_object().cloned().unwrap_or_default(),
            event: old.event.clone(),
            case_id: old.case_id.clone(),
            title: Some(old.title.clone()),
            retry_of: Some(old.id.clone()),
            manual_retry_claim: Some(token.clone()),
            actor: "me".into(),
            via: None,
            agent: old.agent,
            model: old.model.clone(),
            context: RunContext {
                rerun_of: old.context.rerun_of.clone(),
                focus: old.context.focus.clone(),
                note: old.context.note.clone(),
                max_budget_usd: old.context.max_budget_usd,
                ..RunContext::default()
            },
        };
        match self.start_run(&old.automation_id, req).await {
            // The run was saved with the claim linked to it, in one transaction (`save_run_for_manual_retry`).
            Ok(run) => Ok(run),
            // Refused (a hold, a budget, a full disk): nothing started, so the claim goes back.
            Err(e) => {
                if let Err(re) = self.inner.store.release_manual_retry(&old.id, &token).await {
                    // Not lost: the claim is taken over once it is stale (see `claim_manual_retry`).
                    tracing::warn!("could not give back the retry claim of {}: {re}", old.id);
                }
                Err(e)
            }
        }
    }

    /// Stop a queued or running run.
    pub async fn cancel_run(&self, run_id: &str) -> Result<()> {
        let token = self.inner.active.lock().ok().and_then(|a| a.get(run_id).cloned());
        match token {
            Some(t) => {
                t.cancel();
                self.audit("me", "run.cancel_requested", format!("run:{run_id}"), json!({})).await;
                Ok(())
            }
            None => {
                let run = self.inner.store.get_run(run_id).await?;
                if run.status.is_terminal() {
                    return Err(EngineError::Conflict(format!("the run is already {}", run.status)));
                }
                // Queued or running, but not here: a foreground `hangar run` or `hangar eval` of
                // another process owns it, and only that process can stop it (#40 Y4-F03).
                Err(EngineError::Conflict(format!(
                    "the run is {} in another Hangar process (a foreground `hangar run` in a terminal); stop it there with Ctrl+C",
                    run.status
                )))
            }
        }
    }

    /// At shutdown (#40 X1-F08): ask every queued or running run to stop, then
    /// wait up to `wait` for them to finish, so each ends `cancelled` with its
    /// processes stopped instead of being left for the next start to recover.
    /// Returns how many were asked.
    pub async fn stop_all_runs(&self, wait: std::time::Duration) -> usize {
        // No run starts from here on (`start_run_as`), so these are all of them.
        let tokens: Vec<CancellationToken> = self
            .inner
            .active
            .lock()
            .map(|a| {
                self.inner.stopping.store(true, std::sync::atomic::Ordering::SeqCst);
                a.values().cloned().collect()
            })
            .unwrap_or_default();
        for t in &tokens {
            t.cancel();
        }
        let deadline = tokio::time::Instant::now() + wait;
        while !tokens.is_empty() && tokio::time::Instant::now() < deadline {
            if self.inner.active.lock().map(|a| a.is_empty()).unwrap_or(true) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        tokens.len()
    }

    /// Whether a run is queued or executing in this process.
    pub fn is_active(&self, run_id: &str) -> bool {
        self.inner.active.lock().map(|a| a.contains_key(run_id)).unwrap_or(false)
    }

    /// Run a queued run. It waits (the verification hold, a slot) on the live engine, holding no snapshot;
    /// only once it has its slot and is Running is its scope made (below), and from then on everything it
    /// executes from is that scope's snapshot.
    async fn execute(&self, run_id: &str, cancel: CancellationToken, retry_of: Option<String>) {
        let Ok(waiting) = self.inner.store.get_run(run_id).await else { return };
        let run_id = waiting.id.clone();
        let run_id = run_id.as_str();
        // A tool whose version has not passed Verify safety yet is being checked by Hangar (#42):
        // the run waits here, queued and holding no slot, instead of failing. Whether it may
        // start is still decided by the preflight below, from the version at that moment.
        match self.hold_for_verification(&waiting, &cancel).await {
            crate::autoverify::Held::Go => {}
            crate::autoverify::Held::Cancelled => {
                let mut run = waiting;
                run.status = RunStatus::Cancelled;
                run.error = Some("Cancelled before it started.".into());
                return self.scope_of(&run).finish(run, None).await;
            }
            crate::autoverify::Held::Blocked { why, row } => {
                return self.scope_of(&waiting).block_unverified(waiting, why, row).await;
            }
        }
        // A repository another running run holds is waited for here, holding no slot and no permit, so the wait keeps no
        // other automation from starting (#88 review, r10-2).
        let git_queued = match self.git_wait_before_slot(&waiting, &cancel).await {
            Ok(queued) => queued,
            Err(refusal) => {
                let Ok(run) = self.inner.store.get_run(run_id).await else { return };
                if refusal.cancelled {
                    return self.scope_of(&run).cancelled_before_start(run).await;
                }
                return self.scope_of(&run).block_before_start(run, refusal.why, &refusal.how, None).await;
            }
        };
        let slots = std::sync::Arc::clone(&self.inner.slots);
        let permit = tokio::select! {
            p = slots.acquire_owned() => p.ok(),
            () = cancel.cancelled() => None,
        };
        // The slot it works in (`live/slot-<n>`), held until its folder has
        // left `live/`: a later run is denied every slot but its own.
        let Ok(mut run) = self.inner.store.get_run(run_id).await else { return };
        let Some(permit) = permit else { return self.scope_of(&run).cancelled_before_start(run).await };
        // Held across processes too (#40 Y4-F01): a foreground `hangar run` beside `serve` never
        // shares a slot, so every run is denied the other runs' folders. None free is a refusal.
        // Waiting for a slot another process still holds for a moment is cancelled like any wait.
        let taken = tokio::select! {
            t = crate::engine::RunSlot::take(permit, &self.inner.free_slots, &self.inner.layout, run_id) => Some(t),
            () = cancel.cancelled() => None,
        };
        let Some(taken) = taken else { return self.scope_of(&run).cancelled_before_start(run).await };
        // A cancel that arrived as the wait gave up is a cancel, not a refusal.
        let gave_up_cancelled = matches!(taken, Err(crate::engine::SlotError::Held)) && cancel.is_cancelled();
        if gave_up_cancelled {
            return self.scope_of(&run).cancelled_before_start(run).await;
        }
        let slot = match taken {
            Ok(slot) => slot,
            Err(crate::engine::SlotError::Held) => {
                let why = format!(
                    "All {} run slot(s) of this home are in use, some by another Hangar process on it (`hangar serve` or a foreground `hangar run`).",
                    self.inner.slot_count
                );
                return self.scope_of(&run).block_before_start(run, why, "Retry the run when another one has finished.", None).await;
            }
            Err(crate::engine::SlotError::Io(e)) => {
                let why = format!("Hangar could not lock a run slot ({e}), so the run did not start.");
                return self
                    .scope_of(&run)
                    .block_before_start(
                        run,
                        why,
                        "Check that Hangar's `state/` folder is writable and the disk has room, then Retry.",
                        None,
                    )
                    .await;
            }
        };
        // Queued before the automation was held after possible prompt injection (#88 R01-F001): it does not start now.
        // The hold is read again here, with the slot taken, because a run can wait for the verification hold, a repository
        // or a slot while an earlier run of its automation trips; the owner lifts the hold, then retries it.
        if let Err(e) = self.refuse_if_held(&run.automation_id).await {
            let why = match e {
                EngineError::Conflict(why) => why,
                other => format!("Hangar could not tell whether this automation is held ({other}), so the run did not start."),
            };
            return self
                .scope_of(&run)
                .block_before_start(run, why, "Look at the run that held the automation; once it is cleared, Retry this run.", Some(slot))
                .await;
        }
        // Queued before the disk filled (#19): it does not start now.
        if let Some(why) = self.disk_refusal().await {
            return self.scope_of(&run).block_before_start(run, why, "Free disk space, then Retry the run.", Some(slot)).await;
        }
        run.status = RunStatus::Running;
        run.started_at = Some(self.now());
        if let Err(e) = self.save_run(&run).await {
            // Not left `queued`: it ends failed, saved once Hangar can write (#18).
            run.status = RunStatus::Failed;
            run.started_at = None;
            run.error = Some(format!(
                "Hangar could not record that this run started ({e}), so it did not run. If the disk is full, free some space, then Retry."
            ));
            if !run.is_eval() {
                self.announce_failure(&run).await;
            }
            return self.scope_of(&run).finish(run, Some(slot)).await;
        }
        self.audit("hangar", "run.started", format!("run:{run_id}"), json!({})).await;

        // The run's scope is made here and nowhere earlier (#64): after the verification hold and the slot, with
        // the run Running, so what it executes from is what the owner's definitions say at the moment it starts,
        // not at the moment it was queued. A grant revoked, or an automation edited, while it waited applies.
        self.scope_of(&run).execute_started(run, cancel, retry_of, slot, git_queued).await;
    }
}

impl RunEngine {
    /// Why the hosts `run` may reach keep it from starting: one leads to this computer ([`crate::netcheck`]). Only a run of an
    /// AI tool: a command automation runs outside any sandbox, so its network list confines nothing and is not looked up.
    async fn granted_host_leading_here(&self, reg: &hangar_core::registry::Registry, run: &Run) -> Option<String> {
        run.agent?;
        let r = reg.resolve(&run.automation_id)?;
        let hosts = match crate::confinement::grants(&r, &reg.settings.baseline_tools).network {
            crate::confinement::Network::Hosts(h) => h,
            _ => return None,
        };
        crate::netcheck::refusal(hosts, &self.inner.resolver).await
    }

    /// A run that has its slot and is Running, executing from this scope's snapshot (see `execute`).
    async fn execute_started(
        &self,
        mut run: Run,
        cancel: CancellationToken,
        retry_of: Option<String>,
        slot: crate::engine::RunSlot,
        git_queued: crate::clock::Mono,
    ) {
        let run_reg = self.registry();
        let report = self.automation_health_in(&run_reg, &run.automation_id).await;
        let declared = run_reg.automations.get(&run.automation_id).map(|a| run_reg.executor_of(&a.spec));
        let mut blocking: Vec<_> = report.blocking().cloned().collect();
        if declared.as_ref().and_then(ExecutorSpec::agent) != run.agent {
            // "Run with" another tool: its readiness replaces the automation's own.
            blocking.retain(|c| c.category != "agent");
            let reg = Arc::clone(&run_reg);
            if let (Some(r), Some(agent)) = (reg.resolve(&run.automation_id), run.agent) {
                blocking.extend(self.agent_preflight(&r, &ExecutorSpec::for_agent(agent, None, None)).await);
            }
        }
        if !blocking.is_empty() {
            self.friction_run_waiting(&run, "preflight");
            // A failed check Hangar ran itself has one row in the Inbox: runs blocked by it are
            // not each given another (#42).
            let covered = match run.agent {
                Some(agent) if blocking.iter().all(|c| c.id == "agent:verified") => self.failure_row_covers(agent).await,
                _ => false,
            };
            run.status = RunStatus::Blocked;
            run.error = Some(format!(
                "Preflight checks failed: {}",
                blocking.iter().map(|c| format!("{} ({})", c.label, c.detail)).collect::<Vec<_>>().join("; ")
            ));
            let items = blocking
                .iter()
                .map(|c| ActionItem {
                    detail: c.detail.clone(),
                    ..engine_item(self.now(), &run, format!("Fix health check: {}", c.label), c.remedy.clone())
                })
                .collect();
            // An eval run leaves nothing behind but its result (#3).
            if !run.is_eval() && !covered {
                if let Err(e) = self.inner.store.save_items(items).await {
                    tracing::warn!("could not save items: {e}");
                }
                self.alert(
                    Alert::new(AlertKind::RunBlocked, Rules::normal()).of(&run.automation_id).at(format!("runs/{}", run.id)),
                    &format!("Blocked: {}", run.title),
                    "Preflight checks failed; see the run for fixes.",
                );
            }
            return self.finish(run, Some(slot)).await;
        }

        // A host it may reach that leads back to this computer (a public name such as `127.0.0.1.nip.io`): the run does
        // not start, as a run that could reach Hangar's own API could approve its own drafts (#88 FIX-F001).
        if let Some(why) = self.granted_host_leading_here(&run_reg, &run).await {
            return self
                .block_before_start(
                    run,
                    why,
                    "Remove that host from the automation's `capabilities.network` (or the knowledge page it comes from), then Retry the run.",
                    Some(slot),
                )
                .await;
        }
        self.record_knowledge(&mut run).await;
        let config_before = self.config_before(&run).await;
        let links_before = self.links_before(&run, self.inner.layout.live_dir_in(slot.index(), &run.id)).await;
        // A folder the run may write that Hangar cannot read, or a repository too large to keep a copy of, refuses the run:
        // it is never a silent gap in what is looked at afterwards (#88 review, r7-5).
        let git_before = match self.git_before(&run, self.inner.layout.live_dir_in(slot.index(), &run.id), &cancel, git_queued).await {
            Ok(look) => look,
            // Cancelled while it waited for another run's repository.
            Err(refusal) if refusal.cancelled => {
                run.status = RunStatus::Cancelled;
                run.error = Some("Cancelled before it started.".into());
                return self.finish(run, Some(slot)).await;
            }
            // The remedy is the one for the cause: an unreadable folder, a look or a repository that is too big (wiring8-4).
            Err(refusal) => return self.block_before_start(run, refusal.why, &refusal.how, Some(slot)).await,
        };
        // What produces its drafts, for an autopilot's record (#44, #65): the hash of the manifest of what
        // this run was given, recorded when its workspace was prepared, from this scope's snapshot. A run
        // that asked for another tool or model keeps no print and says why: its drafts wait for the owner.
        // The tool's version is asked for beside the run, never before it.
        let why_overridden = self.scope.overridden().then_some("it was made with another model or tool than the autopilot was earned with");
        let version = {
            let agent = run_reg.resolve(&run.automation_id).and_then(|r| crate::manifest::declared_agent(&run_reg, &r));
            let engine = self.clone();
            tokio::spawn(async move {
                match agent {
                    Some(a) => engine.detect_agent(a, false).await.version,
                    None => None,
                }
            })
        };
        let invoked = match self.scope.executor() {
            Ok(_) => self.invoke(&run, cancel, slot.index()).await,
            Err(e) => Err(ExecError::Failed(e.to_string())),
        };
        let (invoked, manifest) = match invoked {
            Ok((out, dir, manifest)) => (Ok((out, dir)), Some(manifest)),
            Err(e) => (Err(e), None),
        };
        let version = version.await.ok();
        run.context.print = match (&manifest, version, why_overridden) {
            (Some(m), Some(v), None) => m.print(&v),
            _ => None,
        };
        let unsettled = manifest.as_ref().and_then(|m| m.unsettled.as_ref()).map(|u| u.why.as_str());
        run.context.print_note =
            run.context.print.is_none().then(|| why_overridden.or(unsettled).unwrap_or("its inputs could not be settled").to_string());
        // Signs of injection are read from what the run did, however it ended (#2),
        // and AI-tool config that appeared where it may write (#37).
        let mut signals = self.transcript_tripwires(&run);
        // What the run left running is stopped before anything is set aside: a helper that left the process group can
        // still write a hook or a config line the moment after (#88 review, gitguard-4). A failure is not lost: the
        // settle below stops them again, reports it and keeps the workspace where it is.
        let swept = self.stop_survivors(&run.id, Some(&run)).await;
        match &swept {
            Ok(()) => {
                if let Ok(mut swept) = self.inner.swept.lock() {
                    swept.insert(run.id.clone());
                }
            }
            Err(e) => tracing::warn!("run {}: processes of the run could not all be stopped before the git settle: {e}", run.id),
        }
        // Git folders the run made are settled next, so the config look below sees what is left (#88 T01-F002). With a
        // process of the run still running the settle is not final: it says so, holds the automation like any settle,
        // and is done again when the processes are gone (or at the next start) from the record kept here.
        let git_final = swept.is_ok();
        if !git_final {
            signals.extend(self.record_git_resettle(&run.id, git_before.clone()).await);
        }
        let settled = Self::git_tripwires(git_before, run.id.clone(), git_final, None).await;
        // What the run changed is put back and every folder was looked through: nothing is pending for it any more. Otherwise
        // the record stays, and the next start or pass of the scheduler tries again (wiring8-1, wiring8-2).
        if git_final && settled.complete {
            self.clear_git_pending(&run.id).await;
        }
        if !git_final {
            // What was set aside is never set aside again by the second settle.
            self.record_git_moved(&run.id, settled.moved).await;
        }
        signals.extend(settled.signals);
        signals.extend(Self::config_tripwires(config_before).await);
        // And links that lead out of them, which a file tool may follow (#40 Y5-F01).
        signals.extend(Self::link_tripwires(links_before).await);
        let clear = signals.is_empty();
        // A cause that passes on its own, from the executor's error kind (#73), never from text.
        let mut passing = None;
        match invoked {
            Ok((out, dir)) => self.ingest(&mut run, out, &dir, signals).await,
            Err(ExecError::Cancelled) => {
                run.status = RunStatus::Cancelled;
                run.error = Some("Cancelled.".into());
                self.trip(&run, &signals).await;
            }
            Err(e) => {
                run.status = RunStatus::Failed;
                run.error = Some(e.to_string());
                // Which of its own limits stopped it, from the error's kind (#14).
                run.stop = match &e {
                    ExecError::TimedOut => {
                        let reg = self.registry();
                        reg.automations
                            .get(&run.automation_id)
                            .map(|a| hangar_core::model::StopReason::Timeout { limit_secs: a.spec.timeout_secs() })
                    }
                    ExecError::BudgetStopped { cap_usd: Some(cap_usd), cap_from: Some(source), .. } => {
                        Some(hangar_core::model::StopReason::Budget { cap_usd: *cap_usd, source: *source })
                    }
                    _ => None,
                };
                passing = match &e {
                    ExecError::Temporary { cause, .. } => Some(*cause),
                    ExecError::TimedOut => self.timeout_before_any_call(&run),
                    _ => None,
                };
                self.trip(&run, &signals).await;
            }
        }
        // Only the last attempt is announced: one that will be retried raises no item and no alert (#73).
        if run.status == RunStatus::Failed && !run.is_eval() && !self.plan_auto_retry(&mut run, passing, clear).await {
            self.announce_failure(&run).await;
        }
        if run.status == RunStatus::Succeeded {
            self.friction_recovered(&run);
            if let Some(old) = retry_of {
                self.resolve_engine_items(&old).await;
            }
        }
        self.finish(run, Some(slot)).await;
    }

    /// End a run the owner cancelled before it took a slot.
    async fn cancelled_before_start(&self, mut run: Run) {
        run.status = RunStatus::Cancelled;
        run.error = Some("Cancelled before it started.".into());
        self.finish(run, None).await;
    }

    /// End a run that waited for Verify safety and did not get it (#42), as `blocked` with the
    /// reason. When the tool's one Inbox row tells the owner already (`row`), the run adds none;
    /// a wait that ran out is loud: an item and an alert.
    async fn block_unverified(&self, mut run: Run, why: String, row: bool) {
        run.status = RunStatus::Blocked;
        run.error = Some(why);
        if !run.is_eval() && !row {
            let item = ActionItem {
                detail: run.error.clone().unwrap_or_default(),
                ..engine_item(
                    self.now(),
                    &run,
                    format!("Run blocked: {}", first_line(&run.title)),
                    Some("Open AI tools: press Verify safety, then Retry the run".into()),
                )
            };
            if let Err(e) = self.inner.store.save_item(item).await {
                tracing::warn!("could not save an item: {e}");
            }
            self.alert(
                Alert::new(AlertKind::RunBlocked, Rules::normal()).of(&run.automation_id).at(format!("runs/{}", run.id)),
                &format!("Blocked: {}", run.title),
                run.error.as_deref().unwrap_or(""),
            );
        }
        self.finish(run, None).await;
    }

    /// End a run that could not start (no free slot, a nearly full disk) as `blocked`, loudly:
    /// which run was lost, and what to do (#40 RUN-F04).
    async fn block_before_start(&self, mut run: Run, why: String, how: &str, slot: Option<crate::engine::RunSlot>) {
        self.friction_run_waiting(&run, "start");
        run.status = RunStatus::Blocked;
        run.error = Some(why);
        if !run.is_eval() {
            let item = ActionItem {
                detail: run.error.clone().unwrap_or_default(),
                ..engine_item(self.now(), &run, format!("Run blocked: {}", first_line(&run.title)), Some(how.into()))
            };
            if let Err(e) = self.inner.store.save_item(item).await {
                tracing::warn!("could not save an item: {e}");
            }
            self.alert(
                Alert::new(AlertKind::RunBlocked, Rules::normal()).of(&run.automation_id).at(format!("runs/{}", run.id)),
                &format!("Blocked: {}", run.title),
                run.error.as_deref().unwrap_or(""),
            );
        }
        self.finish(run, slot).await;
    }

    /// Build the request and call the executor.
    async fn invoke(
        &self,
        run: &Run,
        cancel: CancellationToken,
        slot: usize,
    ) -> std::result::Result<(ExecOutput, RunDir, crate::manifest::Manifest), ExecError> {
        let reg = self.registry();
        // A shadow run (#48) is given the example from memory: its row only has a placeholder.
        let shadow_run;
        let run = match self.shadow_inputs(&run.id) {
            Some(real) => {
                shadow_run = Run { inputs: Value::Object(real), ..run.clone() };
                &shadow_run
            }
            None => run,
        };
        let mut r = reg.resolve(&run.automation_id).ok_or_else(|| ExecError::Failed("the automation no longer exists".into()))?;
        // A check of a proposed rule (#14): this run's guidelines are what an
        // accept would leave, in the same place; nothing is written and the
        // shared registry is untouched. Only ever on an eval run.
        let candidate = match (&run.context.candidate_rule, run.is_eval()) {
            (Some(rule), true) => Some(
                self.candidate_learned(&run.automation_id, rule)
                    .map_err(|e| ExecError::Failed(format!("cannot check the proposed rule: {e}")))?,
            ),
            _ => None,
        };
        if let Some(doc) = &candidate {
            let locals = &r.automation.local_guidelines;
            let mut mine: std::collections::BTreeMap<&str, &hangar_core::spec::Doc> = locals.iter().map(|(k, d)| (k.as_str(), d)).collect();
            mine.insert(crate::analyse::LEARNED_ID, doc);
            let globals: Vec<&hangar_core::spec::Doc> = r.guidelines.iter().copied().filter(|d| !locals.contains_key(&d.id)).collect();
            r.guidelines = mine.into_values().chain(globals).collect();
        }
        let spec = &r.automation.spec;
        let mut exec_spec = self.scope.executor()?.clone();
        if let (ExecutorSpec::Claude { max_budget_usd, .. }, Some(cap)) = (&mut exec_spec, run.context.max_budget_usd) {
            *max_budget_usd = Some(cap);
        }
        let executor = self
            .inner
            .executors
            .get(exec_spec.kind())
            .ok_or_else(|| ExecError::Spawn(format!("no executor of type `{}`", exec_spec.kind())))?;

        let case = match &run.case_id {
            Some(id) => self.inner.store.get_case(id).await.ok(),
            None => None,
        };
        let history = match &run.case_id {
            Some(id) => self
                .inner
                .store
                // A trial's twin sees only what its real run saw (#14 slice 15):
                // the cut comes before the limit, as the real run's did.
                .list_runs(RunFilter {
                    case_id: Some(id.clone()),
                    limit: if run.context.history_before.is_some() { None } else { Some(20) },
                    ..Default::default()
                })
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|h| run.context.history_before.is_none_or(|b| h.created_at < b))
                .take(20)
                .collect(),
            None => vec![],
        };
        let actions: Vec<OfferedAction<'_>> = reg
            .actions
            .iter()
            .map(|(id, a)| OfferedAction { id, spec: a, policy: spec.permissions.policy_for(id) })
            .filter(|o| o.policy != Policy::Never && o.spec.contract.as_ref().is_none_or(|c| c.allows(&run.automation_id)))
            .collect();
        // It works in `live/<id>` and moves into `runs/<id>/workspace` when it
        // ends, where no other run can read it.
        let live = self.inner.layout.live_dir_in(slot, &run.id);
        // Every slot exists before any run starts, so the denials below
        // cover runs that start after this one (#40 CONF-F04).
        for n in 0..self.inner.slot_count {
            hangar_store::private_dir(&self.inner.layout.live_slot(n))
                .map_err(|e| ExecError::Spawn(format!("cannot prepare the run's slot: {e}")))?;
        }
        let dir = RunDir::live(self.inner.layout.run_dir(&run.id), live.clone());
        let workdir = dir.workspace();
        let denials =
            crate::confinement::denials(self.inner.layout.root(), &reg.settings, &r.automation.spec.capabilities.secrets, Some(&live));
        let secrets = crate::workspace::secret_paths(&denials);
        let system = prompt::system_prompt(&r, &actions, exec_spec.agent());
        let mut task = prompt::task_prompt(&r, run, case.as_ref(), &history, &workdir);
        let previous = match &run.context.rerun_of {
            Some(prev) => self.inner.store.get_run(prev).await.ok(),
            None => None,
        };
        if let Some(prev) = &previous {
            task.push_str(&prompt::rerun_section(prev, &run.context.focus, &workdir.join("previous")));
        }
        let mut files = dir
            .prepare(&r, &reg.profile, &task, &system, &secrets)
            .map_err(|e| ExecError::Spawn(format!("cannot prepare the run directory: {e}")))?;
        if let Some(prev) = &previous {
            // A re-run gets a copy of what the run it continues left behind
            // (finished workspaces are denied to every run).
            let earlier = self.inner.layout.run_dir(&prev.id).join(crate::workspace::WORKSPACE_DIR);
            // Never from a run that tripped: a planted file would carry over.
            if earlier.exists() && !self.tripped(&prev.id).await {
                let copied = crate::workspace::copy_dir(
                    &earlier,
                    &workdir.join("previous"),
                    std::path::Path::new("previous"),
                    reg.settings.workspace_cap_bytes(),
                )
                .map_err(|e| ExecError::Spawn(format!("cannot copy the earlier run's workspace: {e}")))?;
                files.extend(copied);
            }
        }
        // What AI-tool config the workspace holds before the run touches it: at settle, only what differs is the run's.
        dir.record_config_before().map_err(|e| ExecError::Spawn(format!("cannot record the run's starting config: {e}")))?;

        let mut env = BTreeMap::new();
        env.insert("HANGAR_AUTOMATION".into(), run.automation_id.clone());
        // Python never writes bytecode (`__pycache__`) beside the files a run reads in place: bytecode is
        // something Python runs, so it is part of the run's reach (#65), and a run must not change it.
        env.insert("PYTHONDONTWRITEBYTECODE".into(), "1".into());
        // Names the run on every process it starts: what is still running for it when it ends is
        // found by this and stopped before its workspace is settled (#40 Z3-F01).
        env.insert(hangar_confine::survivors::RUN_ENV.into(), run.id.clone());
        env.insert("HANGAR_AUTOMATION_DIR".into(), r.automation.dir.display().to_string());
        // An AI tool's run already has its inputs and event in its prompt. A program the owner wrote gets them as files in
        // the run's records; every run started by an event (an AI tool's too) is told the event file's path. Never their
        // contents in the environment: a process's environment, like its arguments, can be read by
        // another run's shell on Codex and Antigravity (checked 2026-12-19, #40 CONF-F05) and by any other process of the
        // owner's, and a command executor is not sandboxed (#88 T11-F003).
        if exec_spec.agent().is_none() {
            let file = dir.root.join("inputs.json");
            std::fs::write(&file, run.inputs.to_string()).map_err(|e| ExecError::Spawn(format!("cannot write the run's inputs: {e}")))?;
            env.insert("HANGAR_INPUTS_FILE".into(), file.display().to_string());
        }
        if let Some(e) = &run.event {
            let text = e.to_string();
            let file = dir.root.join("event.json");
            std::fs::write(&file, &text).map_err(|e| ExecError::Spawn(format!("cannot write the run's event: {e}")))?;
            env.insert("HANGAR_EVENT_FILE".into(), file.display().to_string());
        }
        // Temporary files go inside the run's own workspace (the helper Verify safety uses too).
        env.extend(
            crate::executor::run_temp_env(&workdir).map_err(|e| ExecError::Spawn(format!("cannot prepare the run's temp folder: {e}")))?,
        );
        // The manifest of what this run is given (#65), recorded now that its workspace is prepared and
        // kept in its records, which the run cannot write.
        let manifest = self.manifest_of(&reg, &r, files).await;
        let text = serde_json::to_string_pretty(&manifest).unwrap_or_default();
        std::fs::write(dir.root.join(crate::manifest::MANIFEST_FILE), text)
            .map_err(|e| ExecError::Spawn(format!("cannot write the run's manifest: {e}")))?;
        let req = ExecRequest {
            run_id: run.id.clone(),
            workdir,
            run_dir: dir.root.clone(),
            prompt: task,
            system_prompt: system,
            grants: {
                let mut g = crate::reads::planned_grants(&r, &reg.settings, denials);
                if run.is_eval() {
                    // An eval never acts through a connector (#3).
                    crate::confinement::read_only_connectors(&mut g, &r);
                }
                for (dir, why) in &g.withheld {
                    tracing::warn!("run {}: the knowledge folder {} is not given to the run: {why}", run.id, dir.display());
                }
                let hangar_tools: Vec<&hangar_core::hangar_tool::HangarTool> =
                    r.automation.spec.capabilities.tools.iter().filter_map(|t| t.hangar()).collect();
                let parent: Vec<(String, String)> = hangar_core::secrets::env_vars();
                let program = std::env::current_exe().map_err(|e| ExecError::Spawn(format!("cannot find the hangar program: {e}")))?;
                g.tools_server = crate::tools::prepare(self.inner.layout.root(), &run.id, &hangar_tools, &parent, program.clone())
                    .map_err(|e| ExecError::Spawn(format!("cannot prepare the run's Hangar-run tools: {e}")))?;
                // Knowledge lookup (#15): a snapshot of only the packs it links.
                let lookup: Vec<&hangar_core::registry::Knowledge> =
                    r.knowledge.iter().copied().filter(|k| k.spec.access.lookup()).collect();
                g.knowledge_server = self
                    .prepare_lookup(&run.id, &lookup, program)
                    .await
                    .map_err(|e| ExecError::Spawn(format!("cannot prepare the run's knowledge lookup: {e}")))?;
                g
            },
            schema: run_result_schema(),
            timeout: Duration::from_secs(spec.timeout_secs()),
            binary: exec_spec.agent().map(|a| reg.settings.binary(a)).unwrap_or_default(),
            spec: exec_spec,
            env,
            no_tools: false,
            approver: None,
        };
        let sink = self.transcript_sink(&run.id, &dir);
        let out = self
            .metered(crate::budget::Meter(crate::budget::Kind::Run, Some(&run.automation_id), Some(&run.id)), &executor, req, cancel, sink)
            .await?;
        Ok((out, dir, manifest))
    }

    /// Append each transcript line to the run's file and nudge live views. A
    /// line that cannot be written (a full disk, a file that cannot be opened)
    /// is not lost silently: the run is marked, and its signs are held for
    /// the owner, as a run that could not be checked (#40 X1-F02).
    fn transcript_sink(&self, run_id: &str, dir: &RunDir) -> crate::executor::LineSink {
        let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.transcript());
        self.recording_sink(run_id, file.inspect_err(|e| tracing::warn!("run {run_id}: cannot record its transcript: {e}")).ok())
    }

    /// [`Self::transcript_sink`] over any writer (`None`: it could not be opened). At most
    /// [`crate::workspace::MAX_TRANSCRIPT_BYTES`] are kept (#88 T10-F001): the line that would pass it is replaced by one
    /// marker line, the rest are dropped, and the run is held as one whose transcript has a gap.
    fn recording_sink<W: std::io::Write + Send + 'static>(&self, run_id: &str, out: Option<W>) -> crate::executor::LineSink {
        self.capped_recording_sink(run_id, out, crate::workspace::MAX_TRANSCRIPT_BYTES)
    }

    fn capped_recording_sink<W: std::io::Write + Send + 'static>(
        &self,
        run_id: &str,
        mut out: Option<W>,
        cap: u64,
    ) -> crate::executor::LineSink {
        let engine = self.clone();
        let bus = self.inner.bus.clone();
        let id = run_id.to_string();
        let mut last_nudge: Option<crate::Mono> = None;
        let (mut written, mut full) = (0u64, false);
        if out.is_none() {
            engine.note_transcript_lost(&id);
        }
        Box::new(move |line: &str| {
            if full {
                return;
            }
            let size = line.len() as u64 + 1;
            if written + size > cap {
                full = true;
                tracing::warn!("run {id}: its transcript passed {cap} bytes; the rest is not kept");
                engine.note_transcript_lost(&id);
                let marker = json!({ "type": "hangar", "subtype": "transcript_truncated", "message": format!("Hangar stopped keeping this run's transcript here: it passed {cap} bytes.") });
                if let Some(Err(e)) = out.as_mut().map(|f| writeln!(f, "{marker}")) {
                    tracing::warn!("run {id}: the transcript's end marker could not be written: {e}");
                }
                return;
            }
            written += size;
            if let Some(Err(e)) = out.as_mut().map(|f| writeln!(f, "{line}")) {
                tracing::warn!("run {id}: a transcript line could not be written: {e}");
                engine.note_transcript_lost(&id);
            }
            let mono = engine.inner.clock.mono();
            if last_nudge.is_none_or(|at| mono.since(at) > Duration::from_millis(500)) {
                bus.publish("transcript", Some(&id));
                last_nudge = Some(mono);
            }
        })
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Remember that a run's transcript has a gap.
    pub(crate) fn note_transcript_lost(&self, run_id: &str) {
        if let Ok(mut s) = self.inner.transcript_lost.lock() {
            s.insert(run_id.to_string());
        }
    }
}

impl RunEngine {
    /// Turn the executor's output into the run's summary, items and drafts.
    async fn ingest(&self, run: &mut Run, out: ExecOutput, _dir: &RunDir, mut signals: Vec<Tripwire>) {
        run.cost_usd = out.cost_usd;
        run.tokens = out.tokens;
        // An AI tool must answer in Hangar's format: no result, or one without
        // its summary, is a failure, never an empty success that drops what
        // the run meant to report (#40 RUN-F01). A script may write none.
        let unusable = match &out.structured {
            Some(v) if v.get("summary").is_none() => Some("The result did not match Hangar's contract: it has no summary".to_string()),
            None if run.agent.is_some() => Some(format!(
                "The agent did not return a result in Hangar's format, so nothing it found was recorded{}",
                if out.text.trim().is_empty() { ".".to_string() } else { "; its last words are the summary.".to_string() }
            )),
            _ => None,
        };
        if let Some(why) = unusable {
            run.status = RunStatus::Failed;
            run.error = Some(why);
            run.summary = Some(hangar_core::outside::Outside::new(hangar_core::kindex::strip_hidden(&out.text))).filter(|s| !s.is_blank());
            self.trip(run, &signals).await;
            return;
        }
        let result = match out.structured {
            Some(v) => match serde_json::from_value::<RunResult>(v) {
                Ok(r) => r.strip_hidden(),
                Err(e) => {
                    run.status = RunStatus::Failed;
                    run.error = Some(format!("The result did not match Hangar's contract: {e}"));
                    self.trip(run, &signals).await;
                    return;
                }
            },
            None => RunResult { summary: hangar_core::outside::Outside::new(out.text.clone()), ..RunResult::default() }.strip_hidden(),
        };
        run.summary = Some(result.summary.clone()).filter(|s| !s.is_blank());
        run.findings = result.findings.clone();
        run.steps = result.steps.clone();
        // A real run beside a trial's twin (#14 slice 15): what it proposed,
        // recorded before anything classifies it, as an eval run's is.
        if !run.is_eval() && self.running_trial(&run.automation_id).await.is_some() {
            self.note_eval(run, &result);
        }
        // An eval run (#3) stops here: its status is recorded, and what it
        // proposed is kept only in its result. No deadline, case, item or
        // draft is ever written, so nothing can act on it.
        if run.is_eval() {
            run.status = if result.outcome == Outcome::Failed { RunStatus::Failed } else { RunStatus::Succeeded };
            if result.outcome == Outcome::Failed {
                run.error = Some(if result.summary.is_blank() {
                    "The agent reported that it failed.".into()
                } else {
                    failure_text(&result.summary)
                });
            }
            self.note_eval(run, &result);
            self.note_eval_trips(run, &signals).await;
            return;
        }
        if let Some(d) = &result.deadline {
            match chrono::DateTime::parse_from_rfc3339(d.at.trim()) {
                Ok(at) => {
                    let deadline = hangar_core::model::Deadline { at: at.with_timezone(&Utc), what: d.what.trim().to_string() };
                    if let Some(case_id) = &run.case_id {
                        // Only the deadline: a close or reopen meanwhile stands (#40 RUN-F06).
                        let _ = self.inner.store.set_case_deadline(case_id, Some(deadline.clone())).await;
                    }
                    run.deadline = Some(deadline);
                }
                Err(e) => tracing::warn!("run {} reported a deadline that is not RFC 3339 ({}): {e}", run.id, d.at),
            }
        }
        run.status = if result.outcome == Outcome::Failed { RunStatus::Failed } else { RunStatus::Succeeded };
        if result.outcome == Outcome::Failed {
            run.error =
                Some(if result.summary.is_blank() { "The agent reported that it failed.".into() } else { failure_text(&result.summary) });
        }
        let verdict = result.case.clone();

        let now = self.now();
        // Over its caps, a run is cut down and its `auto` drafts wait (#40 X2-F03).
        let mut over: Vec<String> = Vec::new();
        let cut = |s: String, over: &mut Vec<String>| {
            if s.chars().count() <= hangar_core::model::MAX_ITEM_CHARS {
                return s;
            }
            over.push(format!("an item's text was cut at {} characters", hangar_core::model::MAX_ITEM_CHARS));
            s.chars().take(hangar_core::model::MAX_ITEM_CHARS).collect()
        };
        let proposed_items = result.action_items.len();
        if proposed_items > hangar_core::model::MAX_ITEMS_PER_RUN {
            over.push(format!(
                "it proposed {proposed_items} action items; only the first {} were kept",
                hangar_core::model::MAX_ITEMS_PER_RUN
            ));
        }
        let mut items: Vec<ActionItem> = result
            .action_items
            .into_iter()
            .filter(|p| !p.title.trim().is_empty())
            .take(hangar_core::model::MAX_ITEMS_PER_RUN)
            .map(|p| ActionItem {
                id: new_id(),
                run_id: Some(run.id.clone()),
                case_id: run.case_id.clone(),
                automation_id: Some(run.automation_id.clone()),
                title: p.title.trim().chars().take(hangar_core::model::MAX_ITEM_CHARS).collect(),
                detail: cut(p.detail, &mut over),
                priority: p.priority,
                owner: p.owner,
                status: ItemStatus::Open,
                // `hangar` marks items Hangar made itself (they are resolved on
                // a retry); an agent cannot claim it.
                tags: normalize_tags(p.tags).into_iter().filter(|t| !reserved_tag(t)).collect(),
                due: parse_due(p.due.as_deref()),
                source_url: p.source_url.as_ref().and_then(WebUrl::from_outside),
                how: p.how.map(|h| cut(h, &mut over)),
                prompt: p.prompt.map(|h| cut(h, &mut over)),
                blocked_on: None,
                drop_reason: None,
                triage: Triage::default(),
                created_at: now,
                updated_at: now,
                resolved_at: None,
            })
            .collect();
        if !out.denials.is_empty() {
            let mut tools: Vec<String> = out.denials.clone();
            tools.sort();
            tools.dedup();
            let mut i = engine_item(
                self.now(),
                run,
                format!("Review tools the agent was denied: {}", tools.join(", ")),
                Some("If the automation needs them, add them to its `capabilities`.".into()),
            );
            i.priority = Priority::Optional;
            items.push(i);
        }
        // What could not be recorded (a full disk): the run fails, never a
        // silent success, and an unsaved draft is never carried out (#18).
        let mut unsaved: Vec<String> = Vec::new();
        let n_items = items.len();
        if let Err(e) = self.inner.store.save_items(items).await {
            tracing::warn!("could not save items: {e}");
            unsaved.push(format!("{n_items} action item{} ({e})", if n_items == 1 { "" } else { "s" }));
        }

        // What may leave is classified from the owner's definitions as they are now, not from the snapshot the
        // run executed from (#64): an action switched to approve or never, a tightened contract or a removed
        // action while the run went on holds this run's drafts too.
        let reg = self.policy_now();
        let permissions = reg.permissions_of(&run.automation_id);
        let mut classified: Vec<(Draft, Policy, Vec<String>, bool)> = Vec::new();
        // Undo windows of earned autopilots (#44), by draft id.
        let mut windows: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
        let proposed_drafts = result.drafts.len();
        if proposed_drafts > hangar_core::model::MAX_DRAFTS_PER_RUN {
            over.push(format!("it proposed {proposed_drafts} drafts; only the first {} were kept", hangar_core::model::MAX_DRAFTS_PER_RUN));
        }
        for p in result.drafts.into_iter().take(hangar_core::model::MAX_DRAFTS_PER_RUN) {
            let known = reg.has_action(&p.action);
            let mut policy = if known { permissions.policy_for(&p.action) } else { Policy::Never };
            let mut d = Draft {
                id: new_id(),
                run_id: run.id.clone(),
                automation_id: run.automation_id.clone(),
                action: p.action.clone(),
                target: p.target,
                subject: p.subject,
                body: p.body,
                rationale: p.rationale,
                policy,
                status: DraftStatus::Pending,
                outcome: None,
                created_at: now,
                decided_at: None,
                send_at: None,
                nothing_sent: false,
                changed: vec![],
                delivery: None,
                shadow: false,
                page: None,
            };
            // Where an agent action's message goes: named by the run, checked
            // by Hangar before it can be sent (`resolve.rs`).
            let mut refusal: Option<String> = None;
            let find = match reg.action(&p.action).map(|a| &a.kind) {
                Some(hangar_core::spec::action::ActionKind::Agent { find, .. }) => Some(!find.is_empty()),
                _ => None,
            };
            // Without ids, an action with `find` tools searches mail for the
            // thread (the Inbox says so); one without them sends a new message.
            if let (Some(_), Some(t)) = (find, p.delivery.and_then(|x| x.into_target())) {
                if t.to.len() + t.cc.len() > hangar_core::model::MAX_RECIPIENTS {
                    over.push(format!("a draft for `{}` named more than {} recipients", d.action, hangar_core::model::MAX_RECIPIENTS));
                }
                match t.validate() {
                    Ok(t) => d.delivery = Some(t),
                    Err(e) => refusal = Some(format!("Refused: its delivery details are not valid: {e}. Nothing was sent.")),
                }
            }
            // A page action: where it writes, named by the run and checked by Hangar before anything can be written
            // (`pages.rs`). The text is Hangar's rendering of the run's, so what the owner approves is what is written.
            if let Some(provider) = reg.action(&p.action).and_then(|a| a.page_provider()) {
                match p.page.map(|x| x.into_write(provider)) {
                    None => refusal = Some("Refused: it names no page. Nothing was written.".into()),
                    Some(Err(e)) => refusal = Some(format!("Refused: its page details are not valid: {e}. Nothing was written.")),
                    Some(Ok(w)) => {
                        d.target = Some(w.page.clone());
                        d.subject = d.subject.take().map(|s| hangar_core::page::title(&s)).filter(|s| !s.is_empty());
                        match hangar_core::page::render(&d.body) {
                            Ok(body) => d.body = body,
                            Err(e) => refusal = Some(format!("Refused: {e}. Nothing was written.")),
                        }
                        if w.mode == hangar_core::page::Mode::Create && d.subject.is_none() {
                            refusal = Some("Refused: a new page needs a title (its subject). Nothing was written.".into());
                        }
                        d.page = Some(w);
                        self.refresh_own(&reg, &mut d).await;
                    }
                }
            }
            if d.body.chars().count() > hangar_core::model::MAX_BODY_CHARS {
                over.push(format!("a draft for `{}` had a body over {} characters", d.action, hangar_core::model::MAX_BODY_CHARS));
                refusal = Some(format!("Refused: its body is over {} characters. Nothing was sent.", hangar_core::model::MAX_BODY_CHARS));
            }
            // The action's contract next: a draft that breaks it is refused
            // whatever the policy, so `auto` never carries it out.
            let broken = if known { crate::drafts::contract_violations(&reg, &d) } else { vec![] };
            let refused = refusal.is_some() || !broken.is_empty();
            if refused {
                d.status = DraftStatus::Rejected;
                d.decided_at = Some(now);
                d.outcome = Some(refusal.unwrap_or_else(|| crate::drafts::contract_outcome(&broken)));
            }
            // A change to a page that exists, or a publish that cannot be taken back, waits for the owner whatever the policy.
            if policy == Policy::Auto
                && !refused
                && let Some(why) = crate::pages::owner_only(&reg, &d)
            {
                policy = Policy::Approve;
                d.policy = Policy::Approve;
                d.outcome = Some(why.into());
            }
            // An action with an autopilot sends on its own only inside its
            // contract, and after its undo window; otherwise it waits (#44).
            if policy == Policy::Auto && !refused {
                match self.autopilot_gate(&reg, &d, run.context.print.as_deref(), run.context.print_note.as_deref()).await {
                    crate::autopilot::Gate::Plain => {}
                    crate::autopilot::Gate::Earned(secs) => {
                        windows.insert(d.id.clone(), secs);
                    }
                    crate::autopilot::Gate::Waits(note) => {
                        policy = Policy::Approve;
                        d.policy = Policy::Approve;
                        d.outcome = Some(note);
                    }
                }
            }
            match policy {
                _ if refused => {}
                Policy::Never => {
                    d.status = DraftStatus::Rejected;
                    d.decided_at = Some(now);
                    d.outcome = Some(if known {
                        "Refused by the automation's permissions.".into()
                    } else {
                        format!("`{}` is not an action in actions.yaml.", p.action)
                    });
                }
                Policy::Auto | Policy::Approve => {}
            }
            classified.push((d, policy, broken, refused));
        }

        // Tripwires (#2): what the transcript showed, what the run reported,
        // and auto drafts going to people their action does not name.
        signals.extend(
            result
                .findings
                .iter()
                .filter(|f| f.injection == Some(true))
                .map(|f| Tripwire::new(TripKind::Reported, f.title.clone(), "a finding the run marked as injection")),
        );
        for (d, policy, _, refused) in &classified {
            if *policy == Policy::Auto && !refused {
                for to in unexpected_recipients(&reg, d) {
                    signals.push(Tripwire::new(
                        TripKind::UnexpectedRecipient,
                        format!("{} to {to}", d.action),
                        "an auto draft: nobody saw where it goes",
                    ));
                }
                if let Some(target) = unexpected_target(&reg, run, d) {
                    signals.push(Tripwire::new(
                        TripKind::UnexpectedTarget,
                        format!("{} to {target}", d.action),
                        "an auto draft: its target is not in the event the run was started for",
                    ));
                }
            }
        }
        self.trip(run, &signals).await;
        // Held by this run or an earlier one, or a flagged case: nothing is
        // carried out on its own. This run's own tripping signals count
        // whether or not the hold could be written (#40 RUN-F10).
        let held = signals.iter().any(Tripwire::trips) || self.held(run).await;
        over.sort();
        over.dedup();
        if !over.is_empty() {
            let item = engine_item(self.now(),
                run,
                format!("This run went over its limits: {}", over.join("; ")),
                Some("What was over the limit was dropped or refused, and this run's `auto` drafts wait for you. Check what steered the run, then retry it.".into()),
            );
            if let Err(e) = self.inner.store.save_item(item).await {
                tracing::warn!("could not save an item: {e}");
                unsaved.push(format!("the action item about its limits ({e})"));
            }
        }
        let over_limits = !over.is_empty();
        // Shadow mode (#3): until the owner has approved this automation's
        // drafts as written on enough runs, an `auto` draft waits for them.
        let shadow = self.in_shadow(&run.automation_id).await;
        // Every draft is saved before any is carried out: an `auto` one is
        // saved waiting and carried out only once the whole result is
        // recorded, so a run that could not record part of it sends nothing
        // on its own, and a Retry cannot send anything twice (#18).
        let mut saved = Vec::new();
        for (mut d, policy, broken, refused) in classified {
            let auto = policy == Policy::Auto && !refused;
            let go = auto && !held && !shadow && !over_limits;
            if auto && over_limits && !held {
                d.outcome = Some(OVER_OUTCOME.into());
            } else if auto && held {
                d.outcome = Some(HELD_OUTCOME.into());
            } else if auto && shadow {
                d.shadow = true;
            }
            if let Err(e) = self.inner.store.save_draft_for(d.clone(), reg.action(&d.action).map(|a| a.fingerprint())).await {
                tracing::warn!("could not save a draft: {e}");
                let name = if reg.has_action(&d.action) { format!("`{}`", d.action) } else { "an unknown action".into() };
                unsaved.push(format!("a draft for {name} ({e})"));
                continue;
            }
            self.friction_draft_ready(&d);
            saved.push((d, policy, broken, refused, go));
        }
        for (mut d, policy, broken, refused, go) in saved {
            // The hold is read again before each one: another run of this
            // automation may have tripped it while an earlier draft was being
            // carried out, which can take minutes (#40 Y6-F07).
            let go = if go && self.held(run).await {
                d.outcome = Some(HELD_OUTCOME.into());
                let _ = self.inner.store.update_draft(d.clone(), DraftStatus::Pending).await;
                false
            } else {
                go
            };
            // An outbox that can only draft sends nothing, so it has no window.
            let draft_only =
                matches!(reg.action(&d.action).map(|a| &a.kind), Some(hangar_core::spec::action::ActionKind::Agent { send: None, .. }));
            let window = windows.get(&d.id).copied().filter(|_| go && !draft_only);
            let next = if window.is_some() { DraftStatus::Sending } else { DraftStatus::Approved };
            let approved =
                go && unsaved.is_empty() && self.inner.store.transition_draft(&d.id, DraftStatus::Pending, next).await.unwrap_or(false);
            if approved {
                d.status = next;
                d.decided_at = Some(now);
            }
            if d.status != DraftStatus::Rejected {
                self.supersede_older(&d).await;
            }
            let recorded = self
                .audit_first(
                    &run.automation_id,
                    "draft.proposed",
                    format!("draft:{}", d.id),
                    json!({ "action": d.action, "policy": policy, "status": d.status, "contract": broken, "delivery": d.delivery, "shadow": d.shadow }),
                )
                .await
                .is_ok();
            // An automatic send whose row could not be written does not go: the owner decides it.
            if approved && !recorded {
                self.wait_for_owner_from(d.clone(), next, &run.automation_id, crate::drafts::UNAUDITED).await;
            }
            self.inner.bus.publish("draft", Some(&d.id));
            match policy {
                _ if refused => {}
                _ if approved && !recorded => {}
                _ if approved && window.is_some() => self.begin_auto_window(d, window.unwrap_or_default()).await,
                _ if approved => {
                    // An outbox that can only draft gets a draft, never a failure.
                    let mode = if draft_only { crate::deliver::Deliver::Draft } else { crate::deliver::Deliver::Send };
                    self.carry_out(d, &run.automation_id, false, mode).await;
                }
                Policy::Approve | Policy::Auto => {
                    if d.delivery.as_ref().is_some_and(hangar_core::model::DeliveryTarget::checking) {
                        self.spawn_resolve(&d.id);
                    }
                    if d.page.as_ref().is_some_and(hangar_core::page::PageWrite::checking) {
                        self.spawn_page_check(&d.id);
                    }
                    // Send unless you stop it (#75): the countdown exists before the notification that can start it.
                    self.register_countdown(&d).await;
                    self.alert(
                        Alert::new(AlertKind::Approval, Rules::approval(&d.id)).of(&run.automation_id).at(format!("inbox/{}", d.id)),
                        &format!("Approval needed: {}", run.title),
                        &format!("{} draft for `{}`", d.subject.as_deref().unwrap_or("A"), d.action),
                    )
                }
                Policy::Never => {}
            }
        }
        if !unsaved.is_empty() {
            let note = format!(
                "Hangar could not record part of this run's result: {}. Nothing it could not record will be sent, and its other drafts wait for your approval. If the disk is full, free some space, then Retry.",
                unsaved.join("; ")
            );
            // The agent's own failure stays first.
            run.error = Some(match (run.status, run.error.take()) {
                (RunStatus::Failed, Some(own)) => format!("{own}\n\n{note}"),
                _ => note,
            });
            run.status = RunStatus::Failed;
        }
        // A case the run found done closes only once all of it is recorded.
        if let (Some(case_id), Some(v)) = (&run.case_id, &verdict)
            && v.done
            && run.status == RunStatus::Succeeded
        {
            let reason = if v.reason.trim().is_empty() { "the run found it done" } else { v.reason.as_str() };
            if let Err(e) = self.close_case(case_id, CaseCloser::Run, reason, Some(run.id.clone())).await {
                tracing::warn!("could not close case {case_id}: {e}");
            }
        }
    }

    /// Tell the owner Hangar could not save its records, at most once in
    /// ten minutes (a full disk fails every write at once).
    fn alarm_records(&self, body: &str) {
        let due = self.inner.records_alarm.lock().map(|mut last| {
            let due = last.is_none_or(|at| self.inner.clock.mono().since(at) >= RECORDS_ALARM_EVERY);
            if due {
                *last = Some(self.inner.clock.mono());
            }
            due
        });
        if due.unwrap_or(true) {
            self.alert(Alert::new(AlertKind::System, Rules::critical()).at("health"), "Hangar could not save its records", body);
        }
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Whether a run already has its "investigate" item.
    async fn has_failure_item(&self, run_id: &str) -> bool {
        let filter = hangar_store::ItemFilter { run_id: Some(run_id.to_string()), tag: Some(ENGINE_TAG.into()), ..Default::default() };
        self.inner.store.list_items(filter).await.is_ok_and(|items| items.iter().any(|i| i.title.starts_with(FAILURE_ITEM)))
    }
}

impl<S: crate::Scope> Engine<S> {
    /// A required "investigate" item for a failed run.
    pub(crate) async fn attach_failure_item(&self, run: &Run, error: &str) {
        let item = ActionItem {
            detail: error.to_string(),
            ..engine_item(
                self.now(),
                run,
                format!("{FAILURE_ITEM}{}", first_line(&run.title)),
                Some("Open the run's transcript, fix the cause, then retry the run.".into()),
            )
        };
        if let Err(e) = self.inner.store.save_item(item).await {
            tracing::warn!("could not save an item: {e}");
        }
    }
}

impl RunEngine {
    /// Close the engine-created items of a run that a retry has now fixed.
    pub(crate) async fn resolve_engine_items(&self, run_id: &str) {
        let items = self
            .inner
            .store
            .list_items(hangar_store::ItemFilter { run_id: Some(run_id.to_string()), tag: Some(ENGINE_TAG.into()), ..Default::default() })
            .await
            .unwrap_or_default();
        let mut fixed = 0;
        for i in items.iter().filter(|i| !i.status.is_resolved()) {
            fixed += usize::from(self.close_item_if_open(&i.id, ItemStatus::Done, None).await.is_some());
        }
        if fixed > 0 {
            self.refresh_closure(run_id).await;
        }
    }

    /// `RunDir::settle_capped` for a run, off the async workers (it walks the
    /// workspace): one over `max_workspace_gb` first loses its largest files
    /// (#40 Y5-F05), except a run that tripped, whose files are the evidence
    /// the owner looks at. Anything of the run still running is stopped first, and the
    /// workspace is not touched while any remains (#40 Z3-F01).
    /// A late settle (a retry after the first one failed). A shadow run's folders are never moved
    /// into `runs/`: they are removed, so a late settle cannot re-create what its try purged (#48).
    pub(crate) async fn settle_late(&self, run: &Run) -> std::io::Result<()> {
        if crate::example::is_shadow(run) {
            // Survivors are stopped first and a failure is an error, so the retry loop goes on.
            return self.purge_shadow_files(&run.id).await;
        }
        self.settle_blocking(run).await.map(|_| ())
    }

    async fn settle_blocking(&self, run: &Run) -> std::io::Result<crate::workspace::Trimmed> {
        // Already stopped, just before the git settle of this run: not swept twice (a retry of the settle is).
        let swept = self.inner.swept.lock().map(|mut s| s.remove(&run.id)).unwrap_or(false);
        if !swept {
            self.stop_survivors(&run.id, Some(run)).await?;
            // The processes are gone now: git folders settled while one was running are settled again, and the run
            // is held for them like for any settle (#88 review, gitguard3-2).
            // Only what the run could have made before this moment is touched: an owner's repository made later is not.
            // The disk's own clock, not the engine's: it is compared with the birth times of folders on disk.
            let stopped_at = std::time::SystemTime::now();
            let again = self.resettle_git_signals(&run.id, Some(stopped_at)).await;
            self.trip(run, &again).await;
        }
        let (live, root) = (self.inner.layout.live_dir(&run.id), self.inner.layout.run_dir(&run.id));
        let cap = if self.tripped(&run.id).await { None } else { self.registry().settings.workspace_cap_bytes() };
        tokio::task::spawn_blocking(move || RunDir::settle_capped(&live, &root, cap))
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e)))
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Stop what is still running for a run whose workspace is about to be settled: a helper that
    /// left the run's process group keeps its write access to the workspace and could change it
    /// while Hangar, with the owner's rights, works in it. Says so when it found any (an audit row
    /// and a required item), and fails, leaving the workspace in `live/`, when one cannot be
    /// stopped (#40 Z3-F01). `run` is `None` for a workspace a stop left behind and whose run is gone.
    pub(crate) async fn stop_survivors(&self, run_id: &str, run: Option<&Run>) -> std::io::Result<()> {
        let live = self.inner.layout.live_dir(run_id);
        if std::fs::symlink_metadata(&live).is_err() {
            return Ok(());
        }
        let (id, since) = (run_id.to_string(), run.and_then(|r| r.started_at));
        let swept = tokio::task::spawn_blocking(move || hangar_confine::survivors::sweep_run(&id, &live, since))
            .await
            .map_err(std::io::Error::other)?;
        self.report_survivors(run_id, run, &swept).await;
        swept.refuses_settling().map_or(Ok(()), Err)
    }

    /// Say what a sweep found (processes stopped or still running) or could not look for: a log line,
    /// and once per run an audit row and a required item (not for an eval run). A clean sweep says
    /// nothing (#40 Z3-F01).
    pub(crate) async fn report_survivors(&self, run_id: &str, run: Option<&Run>, swept: &hangar_confine::survivors::Survivors) {
        if !swept.hidden.is_empty() {
            // Processes of the owner's that keep themselves private (an `ssh-agent`, a browser helper) cannot be tied to
            // the run or ruled out: recorded for the run, never an item, which every such process would raise
            // (#88 review confine-3). Settling does not rely on the sweep: it never follows a link.
            let pids = swept.hidden.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
            tracing::warn!("run {run_id}: processes started during the run keep themselves private ({pids}); one may be the run's");
            self.audit("hangar", "run.private_processes", format!("run:{run_id}"), json!({ "pids": swept.hidden })).await;
        }
        let blind = swept.blind.then(|| {
            let how = if cfg!(target_os = "linux") {
                "neither the kernel's `/proc` nor `ps` and `lsof` could be read"
            } else {
                "`ps` and `lsof` could not be read"
            };
            format!(
                "Hangar could not look everywhere for processes the run left running ({how}), so one may still be running; settling went on through open folders that never follow a link. Check that Hangar can run `ps` and `lsof` (on Linux, that `/proc` can be read)."
            )
        });
        let Some(detail) = swept.describe().or(blind) else { return };
        tracing::error!("run {run_id}: {detail}");
        if let Some(run) = run {
            // A sweep that only could not look is one cause for every run on this machine: one item for it, not one per run
            // (#88 T13-F008). What it found is the run's own.
            let blind_only = swept.killed.is_empty() && swept.remaining.is_empty();
            let title = if blind_only {
                BLIND_SWEEP_ITEM.to_string()
            } else {
                format!("Processes of the run kept running: {}", first_line(&run.title))
            };
            let own = hangar_store::ItemFilter { run_id: Some(run.id.clone()), tag: Some(ENGINE_TAG.into()), ..Default::default() };
            let listed = self.inner.store.list_items(own.clone()).await.unwrap_or_default();
            // A retry of a settle that could not finish says it once: the audit row and the item.
            let own_title = |t: &str| listed.iter().any(|i| i.title == t);
            if !own_title(&title) {
                self.audit(
                    "hangar",
                    "run.survivors",
                    format!("run:{}", run.id),
                    json!({ "stopped": swept.killed.len(), "remaining": swept.remaining.len(), "blind": swept.blind }),
                )
                .await;
            }
            // One item for the machine is the database's once, not a look before the insert (#88 mcr-7); a run's own item
            // is once per run by the title look above.
            if !run.is_eval() && (blind_only || !own_title(&title)) {
                let item = ActionItem {
                    detail,
                    ..engine_item(
                        self.now(),
                        run,
                        title,
                        Some("Check what the run started in the background; it ran outside the run's limits.".into()),
                    )
                };
                let saved = if blind_only {
                    self.inner.store.save_item_once(item, BLIND_SWEEP_KEY).await.map(|_| ())
                } else {
                    self.inner.store.save_item(item).await
                };
                if let Err(e) = saved {
                    tracing::warn!("could not save an item: {e}");
                }
            }
        }
    }
}

impl RunEngine {
    /// Say, loudly, that a run's workspace was cut down to the cap: a required item and an audit
    /// row. An eval run leaves nothing in the Inbox (#3).
    async fn report_trimmed(&self, run: &Run, trimmed: &crate::workspace::Trimmed) {
        let gb = |n: u64| format!("{:.1} GB", n as f64 / f64::from(1u32 << 30));
        let freed: u64 = trimmed.removed.iter().map(|(_, n)| n).sum();
        let mut names: Vec<String> = trimmed.removed.iter().take(10).map(|(p, n)| format!("{} ({})", file_label(p), gb(*n))).collect();
        if trimmed.removed.len() > 10 {
            names.push(format!("and {} more", trimmed.removed.len() - 10));
        }
        let detail = format!(
            "The workspace held {}, over `max_workspace_gb`; its largest files were removed ({} freed): {}.",
            gb(trimmed.before),
            gb(freed),
            names.join(", ")
        );
        tracing::warn!("run {}: {detail}", run.id);
        self.audit(
            "hangar",
            "run.workspace_trimmed",
            format!("run:{}", run.id),
            json!({ "before": trimmed.before, "removed": trimmed.removed.len(), "freed": freed }),
        )
        .await;
        if run.is_eval() {
            return;
        }
        let item = ActionItem {
            detail,
            ..engine_item(
                self.now(),
                run,
                format!("Workspace cut down: {}", first_line(&run.title)),
                Some("Check what the run wrote; raise `max_workspace_gb` in hangar.yaml if it needs more room.".into()),
            )
        };
        if let Err(e) = self.inner.store.save_item(item).await {
            tracing::warn!("could not save an item: {e}");
        }
    }

    /// Say which names settling refused to touch because a folder on the way had been swapped for a
    /// link after Hangar looked (files not trimmed, links not replaced): an audit row and a required
    /// item (not for an eval run). Nothing to say when none (#40 Z3-F01).
    pub(crate) async fn report_refused(&self, run: &Run, refused: &[std::path::PathBuf]) {
        if refused.is_empty() {
            return;
        }
        let mut names: Vec<String> = refused.iter().take(10).map(|p| file_label(p)).collect();
        if refused.len() > 10 {
            names.push(format!("and {} more", refused.len() - 10));
        }
        let detail = format!(
            "While the run's workspace was settled, a folder in it could not be opened as a plain folder (it had been replaced by a link, or made unreadable), so these were left as they were: {}. Look at the workspace before opening it in a session.",
            names.join(", ")
        );
        tracing::warn!("run {}: {detail}", run.id);
        self.audit("hangar", "run.settle_refused", format!("run:{}", run.id), json!({ "names": refused.len() })).await;
        if run.is_eval() {
            return;
        }
        let item = ActionItem {
            detail,
            ..engine_item(
                self.now(),
                run,
                format!("Workspace changed while it was settled: {}", first_line(&run.title)),
                Some("Open the run and look at what it left; a link in it may lead outside it.".into()),
            )
        };
        if let Err(e) = self.inner.store.save_item(item).await {
            tracing::warn!("could not save an item: {e}");
        }
    }

    /// Say what happened to AI-tool config in a run's own workspace when it settled (#40 Y5-F04):
    /// set aside, not set aside (a rename failed), or not looked for (the workspace was too large).
    /// An audit row and a required item (not for an eval run, #3); a clean, complete pass says nothing.
    pub(crate) async fn report_quarantined(&self, run: &Run, q: &hangar_confine::confinement::Quarantine) {
        if q.is_quiet() {
            return;
        }
        let list = |paths: &[std::path::PathBuf]| {
            let mut names: Vec<String> = paths.iter().take(10).map(|p| file_label(p)).collect();
            if paths.len() > 10 {
                names.push(format!("and {} more", paths.len() - 10));
            }
            names.join(", ")
        };
        let mut parts = Vec::new();
        if !q.moved.is_empty() {
            parts.push(format!(
                "AI-tool config that is new or changed since the run started was found in its workspace (the run, or a repository it fetched, put it there), where a session started later would load it and run its hooks outside any sandbox. Each was renamed `<name>.quarantined`: {}.",
                list(&q.moved)
            ));
        }
        if !q.failed.is_empty() {
            parts.push(format!(
                "These could not be renamed and are still loadable there: {}. Delete them before starting any session in that folder.",
                list(&q.failed)
            ));
        }
        if !q.unlooked.is_empty() {
            parts.push(format!(
                "These folders could not be looked through (made unreadable, swapped for a link, or too deeply nested), so links and AI-tool config inside them were not checked: {}. Do not start a session in that folder.",
                list(&q.unlooked)
            ));
        }
        if !q.complete {
            parts.push("The workspace was too large to look through completely, so links and config there may not have been handled. Do not start a session in that folder.".into());
        }
        let detail = parts.join(" ");
        tracing::warn!("run {}: {detail}", run.id);
        self.audit(
            "hangar",
            "run.config_quarantined",
            format!("run:{}", run.id),
            json!({ "entries": q.moved.len(), "failed": q.failed.len(), "unlooked": q.unlooked.len(), "complete": q.complete }),
        )
        .await;
        if run.is_eval() {
            return;
        }
        let item = ActionItem {
            detail,
            ..engine_item(
                self.now(),
                run,
                format!("Config set aside in the workspace: {}", first_line(&run.title)),
                Some("Open the run and look at what it read; delete the renamed entries once you have checked them.".into()),
            )
        };
        if let Err(e) = self.inner.store.save_item(item).await {
            tracing::warn!("could not save an item: {e}");
        }
    }

    /// End a run. `slot` is freed as soon as the run's folder has left
    /// `live/`, not after the bookkeeping below, so a queued run starts at
    /// once (a folder whose move is retried stays denied to the slot's next
    /// run, `confinement::denials`).
    async fn finish(&self, mut run: Run, slot: Option<crate::engine::RunSlot>) {
        run.finished_at = Some(self.now());
        // A run that ended before its transcript was scanned leaves no mark behind.
        if let Ok(mut lost) = self.inner.transcript_lost.lock() {
            lost.remove(&run.id);
        }
        let mut settle_error = None;
        let settled = match self.settle_blocking(&run).await {
            Ok(trimmed) => {
                if !trimmed.removed.is_empty() {
                    self.report_trimmed(&run, &trimmed).await;
                }
                self.report_quarantined(&run, &trimmed.quarantine).await;
                self.report_refused(&run, &trimmed.refused).await;
                true
            }
            Err(e) => {
                tracing::warn!("could not move run {}'s workspace into its records: {e}", run.id);
                settle_error = Some(e.to_string());
                false
            }
        };
        drop(slot);
        // Hangar-run tools: the spec (with any token) goes; each call is audited.
        crate::tools::finish(self.inner.layout.root(), &run.id);
        // Searches that found nothing (#14 slice 9): kept or not, the file goes.
        self.record_gaps(&run).await;
        // A run that keeps calling (refused calls have no cap of their own)
        // writes a bounded number of rows, then one that says how many more.
        let calls: Vec<_> = crate::tools::calls(self.inner.layout.root(), &run.id).into_iter().filter(|c| c.phase != "started").collect();
        for c in calls.iter().take(MAX_AUDITED_CALLS) {
            self.audit(&run.automation_id, "tool.ran", format!("run:{}", run.id), json!(c)).await;
        }
        if calls.len() > MAX_AUDITED_CALLS {
            let more = calls.len() - MAX_AUDITED_CALLS;
            self.audit(&run.automation_id, "tool.ran_more", format!("run:{}", run.id), json!({ "calls": more })).await;
        }
        // `lifecycle: single`: each run is its own case, done when the run ends.
        let single = self.registry().automations.get(&run.automation_id).is_some_and(|a| a.spec.lifecycle == Some(LifecycleSpec::Single));
        // An eval run (a trial's twin carries its real run's case) never closes one.
        if let (true, Some(case_id), true, false) = (single, &run.case_id, run.status.is_terminal(), run.is_eval()) {
            let _ = self
                .close_case(case_id, CaseCloser::Run, &format!("the run {} (lifecycle: single)", run.status), Some(run.id.clone()))
                .await;
        }
        if let Ok(items) =
            self.inner.store.list_items(hangar_store::ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await
        {
            run.closure = hangar_core::closure::run_closure(run.status, items.iter().map(|i| (i.priority, i.status)));
        }
        // What it was granted and used (#14 slice 11), read once from its transcript.
        self.record_usage(&mut run);
        let unsaved = match self.save_run(&run).await {
            Ok(()) => {
                let detail = json!({ "status": run.status, "cost_usd": run.cost_usd });
                self.audit("hangar", "run.finished", format!("run:{}", run.id), detail).await;
                None
            }
            Err(e) => Some(e),
        };
        if unsaved.is_some() || !settled {
            let unrecorded = unsaved.is_some();
            self.finish_later(run.clone(), unsaved, settled, settle_error);
            if unrecorded {
                // What follows reads the stored run, which does not say it ended yet.
                return;
            }
        }
        self.after_run_grants(&run).await;
        self.after_run_limits(&run).await;
        self.inner.bus.publish("item", None);
        // A scheduled run is new evidence about its schedule (#14 slice 5).
        if run.trigger == TriggerKind::Schedule && !run.is_eval() {
            let _ = self.suggest_schedule(&run.automation_id).await;
        }
        // A trial of a cheaper model (#14 slice 15): this run's twin.
        self.after_real_run(&run).await;
        self.friction_after_run(&run).await;
    }

    /// The end of a run Hangar could not record (a full disk): its status,
    /// which would stay `running`, and its workspace, which would stay in
    /// `live/`. Keep trying with backoff and tell the owner once. A stored
    /// status that is already final (a restart's recovery, the owner's
    /// cancel) is never overwritten (#18).
    fn finish_later(&self, mut run: Run, unsaved: Option<EngineError>, mut settled: bool, settle_error: Option<String>) {
        // A shadow run (#48) is saved late without anything the model wrote from the example.
        if crate::example::is_shadow(&run) {
            run.summary = None;
            run.error = None;
            run.findings.clear();
            run.steps.clear();
        }
        let why = match &unsaved {
            Some(e) => format!("could not record that run {} ended: {e}", run.id),
            None => format!("could not move run {}'s workspace into its records", run.id),
        };
        tracing::warn!("{why}");
        // The real reason is named: a full disk is only one of them (a locked folder is another).
        let what = unsaved.as_ref().map_or_else(
            || {
                let reason = settle_error.as_deref().map(|e| format!(": {e}")).unwrap_or_default();
                format!("A run's workspace could not be moved into its records{reason} (a process of the run may still be running: see the run's items)")
            },
            ToString::to_string,
        );
        self.alarm_records(&format!("{what}. Hangar keeps trying: if the disk is full, free some space."));
        let mut saved = unsaved.is_none();
        let engine = self.clone();
        tokio::spawn(async move {
            let mut wait = SAVE_RETRY_FIRST;
            let deadline = engine.inner.clock.mono() + SAVE_RETRY_FOR;
            while engine.inner.clock.mono() < deadline {
                engine.inner.clock.sleep(wait).await;
                wait = (wait * 2).min(SAVE_RETRY_MAX);
                settled = settled || engine.settle_late(&run).await.is_ok();
                if !saved {
                    match engine.inner.store.save_run_if_open(run.clone()).await {
                        Ok(true) => {
                            saved = true;
                            engine.inner.bus.publish("run", Some(&run.id));
                            let detail = json!({ "status": run.status, "cost_usd": run.cost_usd, "saved_late": true });
                            engine.audit("hangar", "run.finished", format!("run:{}", run.id), detail).await;
                            // Its required item could not be saved when it failed.
                            if run.status == RunStatus::Failed && !run.is_eval() && !engine.has_failure_item(&run.id).await {
                                engine.attach_failure_item(&run, run.error.as_deref().unwrap_or("unknown error")).await;
                                engine.inner.bus.publish("item", None);
                            }
                        }
                        // Settled meanwhile: that status stands.
                        Ok(false) => saved = true,
                        Err(_) => {}
                    }
                }
                if saved && settled {
                    return;
                }
            }
            tracing::warn!("gave up: {why}; a restart settles it");
        });
    }
}

impl<S: crate::Scope> Engine<S> {
    pub(crate) async fn save_run(&self, run: &Run) -> Result<()> {
        self.inner.store.save_run(run.clone()).await?;
        self.inner.bus.publish("run", Some(&run.id));
        Ok(())
    }

    /// Re-derive a run's closure after one of its items changed.
    pub(crate) async fn refresh_closure(&self, run_id: &str) {
        let Ok(run) = self.inner.store.get_run(run_id).await else { return };
        let Ok(items) =
            self.inner.store.list_items(hangar_store::ItemFilter { run_id: Some(run_id.to_string()), ..Default::default() }).await
        else {
            return;
        };
        let closure = hangar_core::closure::run_closure(run.status, items.iter().map(|i| (i.priority, i.status)));
        // Only the closure is written, and only while the run still has the
        // status it was worked out from: a run that finished meanwhile is
        // never written back from this copy (rule 6).
        if closure != run.closure && self.inner.store.set_run_closure(run_id, run.status, closure).await.unwrap_or(false) {
            self.inner.bus.publish("run", Some(run_id));
        }
    }
}

impl Engine {
    /// Runs and the case they belong to, newest first (for the case view).
    pub async fn case_runs(&self, case: &Case) -> Result<Vec<Run>> {
        Ok(self.inner.store.list_runs(RunFilter { case_id: Some(case.id.clone()), ..Default::default() }).await?)
    }
}

/// Retry and Re-run are for real work; an eval run (#3) runs again with its set.
fn refuse_eval(run: &Run) -> Result<()> {
    if run.is_eval() {
        return Err(EngineError::Conflict("this is an eval run: run the automation's evals again instead".into()));
    }
    Ok(())
}

/// An item the engine itself creates for a run.
pub(crate) fn engine_item(now: chrono::DateTime<Utc>, run: &Run, title: String, how: Option<String>) -> ActionItem {
    ActionItem {
        id: new_id(),
        run_id: Some(run.id.clone()),
        case_id: run.case_id.clone(),
        automation_id: Some(run.automation_id.clone()),
        title,
        detail: String::new(),
        priority: Priority::Required,
        owner: Owner::Me,
        status: ItemStatus::Open,
        tags: vec![ENGINE_TAG.into()],
        due: None,
        source_url: None,
        how,
        prompt: None,
        blocked_on: None,
        drop_reason: None,
        triage: Triage { state: TriageState::None, ..Triage::default() },
        created_at: now,
        updated_at: now,
        resolved_at: None,
    }
}

/// A file name a run chose, for an item: control characters dropped, cut to 80 characters.
fn file_label(path: &std::path::Path) -> String {
    // A file name the run chose: no control, hidden or reordering character (#40 Y5-F07).
    hangar_core::kindex::strip_hidden(&path.display().to_string()).chars().filter(|c| !c.is_control()).take(80).collect()
}

/// The executor for a run: the automation's own, or "Run with" another tool
/// and/or model. A new tool keeps the automation's effort but not its model.
pub(crate) fn run_with(declared: &ExecutorSpec, agent: Option<Agent>, model: Option<String>) -> ExecutorSpec {
    match (declared.agent(), agent) {
        (Some(own), Some(other)) if own != other => ExecutorSpec::for_agent(other, model, declared.effort().map(String::from)),
        (Some(_), _) if model.is_some() => declared.with_model(model),
        _ => declared.clone(),
    }
}

/// The agent's own account of why it failed, as the run's error. Shown
/// escaped in the UI and in notifications; prompts read the fenced summary
/// instead (`prompt::outside`), so this raw copy never reaches one (#8).
#[allow(clippy::disallowed_methods)]
fn failure_text(summary: &hangar_core::outside::Outside<String>) -> String {
    summary.inspect_unchecked().clone()
}

pub(crate) fn first_line(s: &str) -> String {
    let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or(s).trim();
    if line.chars().count() > 160 { format!("{}…", line.chars().take(159).collect::<String>()) } else { line.to_string() }
}

/// Check inputs against the declared ones, filling defaults.
pub(crate) fn resolve_inputs(
    declared: &[hangar_core::spec::automation::InputSpec],
    mut given: Map<String, Value>,
) -> Result<Map<String, Value>> {
    if let Some(unknown) = given.keys().find(|k| !declared.iter().any(|d| &d.name == *k)) {
        return Err(EngineError::Invalid(format!("unknown input `{unknown}`")));
    }
    for d in declared {
        let present = given.get(&d.name).is_some_and(|v| !(v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty())));
        if !present {
            match &d.default {
                Some(def) => {
                    given.insert(d.name.clone(), Value::String(def.clone()));
                }
                None if d.required => return Err(EngineError::Invalid(format!("input `{}` is required", d.name))),
                None => {
                    given.remove(&d.name);
                }
            }
        }
    }
    Ok(given)
}

fn default_title(name: &str, inputs: &Map<String, Value>) -> String {
    let parts: Vec<String> =
        inputs.values().filter_map(|v| v.as_str().map(String::from).or_else(|| (!v.is_null()).then(|| v.to_string()))).collect();
    if parts.is_empty() { name.to_string() } else { format!("{name}: {}", parts.join(", ")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hangar_core::spec::automation::InputSpec;

    fn input(name: &str, required: bool, default: Option<&str>) -> InputSpec {
        InputSpec { name: name.into(), description: String::new(), required, default: default.map(String::from) }
    }

    #[test]
    fn inputs_are_checked_and_defaulted() {
        let declared = [input("rc", true, None), input("python", false, Some("3.12")), input("note", false, None)];
        let ok = resolve_inputs(&declared, json!({"rc": "1.0rc1", "note": ""}).as_object().cloned().unwrap_or_default()).expect("valid");
        assert_eq!(Value::Object(ok), json!({"rc": "1.0rc1", "python": "3.12"}));
        assert!(resolve_inputs(&declared, Map::new()).is_err());
        assert!(resolve_inputs(&declared, json!({"rc": "x", "bogus": 1}).as_object().cloned().unwrap_or_default()).is_err());
    }

    #[test]
    fn titles_and_first_lines() {
        assert_eq!(default_title("Vote", &Map::new()), "Vote");
        assert_eq!(default_title("Vote", json!({"rc": "1.0rc1"}).as_object().expect("object")), "Vote: 1.0rc1");
        assert_eq!(first_line("\n  boom\nmore"), "boom");
    }

    fn sample_run(id: &str) -> Run {
        Run {
            id: id.into(),
            automation_id: "vote".into(),
            case_id: None,
            trigger: hangar_core::enums::TriggerKind::Manual,
            title: "t".into(),
            status: RunStatus::Succeeded,
            closure: hangar_core::enums::Closure::Open,
            summary: None,
            error: None,
            inputs: json!({}),
            event: None,
            findings: vec![],
            cost_usd: None,
            agent: None,
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
        }
    }

    /// #40 Z3-F01: names settling left alone are said once, as an item and an
    /// audit row; nothing is said when there are none.
    #[tokio::test]
    async fn names_settling_refused_are_reported() {
        let home = tempfile::tempdir().expect("tempdir");
        let r = home.path();
        std::fs::create_dir_all(r.join("automations/vote")).expect("mkdir");
        std::fs::write(r.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::write(r.join("automations/vote/automation.yaml"), "name: Vote\n").expect("automation");
        let e = Engine::builder(r).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        let run = sample_run("r1");
        e.inner.store.save_run(run.clone()).await.expect("run saved");
        e.scope_of(&run).report_refused(&run, &[]).await;
        let items = || e.inner.store.list_items(hangar_store::ItemFilter { run_id: Some("r1".into()), ..Default::default() });
        assert!(items().await.expect("items").is_empty(), "nothing refused, nothing said");
        let refused: Vec<std::path::PathBuf> = (0..12).map(|n| std::path::PathBuf::from(format!("sub/f{n}"))).collect();
        e.scope_of(&run).report_refused(&run, &refused).await;
        let got = items().await.expect("items");
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].title.starts_with("Workspace changed while it was settled") && got[0].detail.contains("and 2 more"), "{got:?}");
        let audit = e
            .inner
            .store
            .list_audit(hangar_store::AuditFilter { subject: Some("run:r1".into()), ..Default::default() })
            .await
            .expect("audit");
        assert!(audit.iter().any(|a| a.action == "run.settle_refused" && a.detail["names"] == 12), "{audit:?}");
    }

    /// #88 review confine-3: processes that keep themselves private are recorded in the audit log with their pids, and
    /// raise no item (an `ssh-agent` started meanwhile would raise one for every run).
    #[tokio::test]
    async fn private_processes_seen_by_a_sweep_are_recorded_not_raised() {
        use hangar_confine::survivors::Survivors;
        let home = tempfile::tempdir().expect("tempdir");
        let r = home.path();
        std::fs::create_dir_all(r.join("automations/vote")).expect("mkdir");
        std::fs::write(r.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::write(r.join("automations/vote/automation.yaml"), "name: Vote\n").expect("automation");
        let e = Engine::builder(r).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        let run = sample_run("r1");
        e.inner.store.save_run(run.clone()).await.expect("run saved");
        let swept = Survivors { hidden: vec![4242, 4243], ..Survivors::default() };
        e.report_survivors("r1", Some(&run), &swept).await;
        assert!(e.inner.store.list_items(hangar_store::ItemFilter::default()).await.expect("items").is_empty());
        let rows = e
            .inner
            .store
            .list_audit(hangar_store::AuditFilter { action_prefix: Some("run.private_processes".into()), ..Default::default() })
            .await
            .expect("audit");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].subject, "run:r1");
        assert_eq!(rows[0].detail["pids"], json!([4242, 4243]));
    }

    /// #88 mcr-7: a store that fails is an error, not "nothing said before": the item is not made twice when it recovers.
    #[tokio::test]
    async fn a_blind_sweep_item_that_could_not_be_saved_is_saved_once_the_store_works() {
        use hangar_confine::survivors::Survivors;
        let home = tempfile::tempdir().expect("tempdir");
        let r = home.path();
        std::fs::create_dir_all(r.join("automations/vote")).expect("mkdir");
        std::fs::write(r.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::write(r.join("automations/vote/automation.yaml"), "name: Vote\n").expect("automation");
        let e = Engine::builder(r).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        let run = sample_run("r1");
        e.inner.store.save_run(run.clone()).await.expect("run saved");
        let blind = Survivors { blind: true, ..Survivors::default() };
        e.inner.store.fail_writes(&["action_items"], true).await.expect("fail");
        e.report_survivors("r1", Some(&run), &blind).await;
        assert!(e.inner.store.list_items(hangar_store::ItemFilter::default()).await.expect("items").is_empty());
        e.inner.store.fail_writes(&["action_items"], false).await.expect("recover");
        e.report_survivors("r1", Some(&run), &blind).await;
        e.report_survivors("r1", Some(&run), &blind).await;
        assert_eq!(e.inner.store.list_items(hangar_store::ItemFilter::default()).await.expect("items").len(), 1);
    }

    /// #40 Z3-F01: a sweep that stopped processes, or could not look, is said once per run.
    #[tokio::test]
    async fn a_sweep_that_found_or_could_not_look_is_reported_once() {
        use hangar_confine::survivors::Survivors;
        let home = tempfile::tempdir().expect("tempdir");
        let r = home.path();
        std::fs::create_dir_all(r.join("automations/vote")).expect("mkdir");
        std::fs::write(r.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::write(r.join("automations/vote/automation.yaml"), "name: Vote\n").expect("automation");
        let e = Engine::builder(r).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        let run = sample_run("r1");
        e.inner.store.save_run(run.clone()).await.expect("run saved");
        let items = || e.inner.store.list_items(hangar_store::ItemFilter { run_id: Some("r1".into()), ..Default::default() });
        e.report_survivors("r1", Some(&run), &Survivors::default()).await;
        assert!(items().await.expect("items").is_empty(), "a clean sweep says nothing");
        let blind = Survivors { blind: true, ..Survivors::default() };
        e.report_survivors("r1", Some(&run), &blind).await;
        e.report_survivors("r1", Some(&run), &blind).await;
        let got = items().await.expect("items");
        assert_eq!(got.len(), 1, "once: {got:?}");
        assert!(
            got[0].title.starts_with("Could not check for processes") && got[0].detail.contains("could not look everywhere"),
            "{got:?}"
        );
        // Another run on the same machine that could not look either: the same cause, one item (#88 T13-F008).
        let other = sample_run("r2");
        e.inner.store.save_run(other.clone()).await.expect("run saved");
        e.report_survivors("r2", Some(&other), &blind).await;
        let all = e.inner.store.list_items(hangar_store::ItemFilter::default()).await.expect("items");
        assert_eq!(all.iter().filter(|i| i.title.starts_with("Could not check for processes")).count(), 1, "one cause, one item: {all:?}");
        assert!(!all[0].detail.contains("Health"), "it does not promise a row that may not exist: {:?}", all[0].detail);
        // Two runs settling at once raise one (the database's once, #88 mcr-7); a resolved one lets the next be new.
        let third = sample_run("r3");
        let fourth = sample_run("r4");
        let (a, b) = tokio::join!(e.report_survivors("r3", Some(&third), &blind), e.report_survivors("r4", Some(&fourth), &blind));
        let _ = (a, b);
        let open = || e.inner.store.list_items(hangar_store::ItemFilter::unresolved());
        let held =
            open().await.expect("items").into_iter().filter(|i| i.title.starts_with("Could not check for processes")).collect::<Vec<_>>();
        assert_eq!(held.len(), 1, "{held:?}");
        e.inner
            .store
            .modify_item(&held[0].id, |i| {
                i.status = hangar_core::enums::ItemStatus::Done;
                i.resolved_at = Some(chrono::Utc::now());
                Ok(())
            })
            .await
            .expect("modify")
            .expect("done");
        e.report_survivors("r2", Some(&other), &blind).await;
        let again = open().await.expect("items").into_iter().filter(|i| i.title.starts_with("Could not check for processes")).count();
        assert_eq!(again, 1, "a resolved one is raised again");
        let found = Survivors { killed: vec![4242], ..Survivors::default() };
        e.report_survivors("r1", Some(&run), &found).await;
        let got = items().await.expect("items");
        assert!(got.iter().any(|i| i.title.starts_with("Processes of the run kept running")), "{got:?}");
        let audit = e
            .inner
            .store
            .list_audit(hangar_store::AuditFilter {
                subject: Some("run:r1".into()),
                action_prefix: Some("run.".into()),
                ..Default::default()
            })
            .await
            .expect("audit");
        assert_eq!(audit.iter().filter(|a| a.action == "run.survivors").count(), 2, "{audit:?}");
        // Without a run (a folder with no record) only the log says it.
        e.report_survivors("gone", None, &found).await;
        // A quarantine that could not look everywhere says so too (#40 Z3-F05).
        let partial = hangar_confine::confinement::Quarantine { complete: false, ..Default::default() };
        e.scope_of(&run).report_quarantined(&run, &partial).await;
        assert!(
            items().await.expect("items").iter().any(|i| i.detail.contains("too large to look through")),
            "an incomplete look is reported"
        );
    }

    /// #40 X1-F02: a transcript that could not be fully written holds the run,
    /// instead of scanning a truncated file and finding nothing.
    #[test]
    fn a_transcript_that_could_not_be_written_is_a_signal_that_holds() {
        use std::sync::Arc;
        let home = tempfile::tempdir().expect("tempdir");
        let r = home.path();
        std::fs::create_dir_all(r.join("automations/vote")).expect("mkdir");
        std::fs::write(r.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::write(r.join("automations/vote/automation.yaml"), "name: Vote\n").expect("automation");
        let e = Engine::builder(r)
            .store(hangar_store::Store::in_memory().expect("store"))
            .notifier(Arc::new(crate::notify::RecordingNotifier::default()))
            .build()
            .expect("engine");
        let run = |id: &str| Run {
            id: id.into(),
            automation_id: "vote".into(),
            case_id: None,
            trigger: hangar_core::enums::TriggerKind::Manual,
            title: "t".into(),
            status: RunStatus::Running,
            closure: hangar_core::enums::Closure::Open,
            summary: None,
            error: None,
            inputs: json!({}),
            event: None,
            findings: vec![],
            cost_usd: None,
            agent: None,
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
        };
        // A writer that cannot write (a read-only handle): the line is lost, and said so.
        let dir = tempfile::tempdir().expect("tempdir");
        let ro = std::fs::File::open(dir.path()).expect("a handle that rejects writes");
        let mut sink = e.scope_of(&run("r1")).recording_sink("r1", Some(ro));
        sink("{\"line\":1}");
        let signals = e.scope_of(&run("r1")).transcript_tripwires(&run("r1"));
        assert_eq!(signals.iter().map(|s| (s.kind, s.trips())).collect::<Vec<_>>(), [(crate::tripwire::Kind::Unrecorded, true)]);
        assert!(e.scope_of(&run("r1")).transcript_tripwires(&run("r1")).is_empty(), "said once, then forgotten");
        // A transcript file that could not be opened counts the same; a writable one does not.
        drop(e.scope_of(&run("r1")).recording_sink("r2", None::<std::fs::File>));
        assert_eq!(e.scope_of(&run("r1")).transcript_tripwires(&run("r2")).len(), 1);
        let mut ok = e.scope_of(&run("r1")).recording_sink("r3", Some(Vec::<u8>::new()));
        ok("{}");
        assert!(e.scope_of(&run("r1")).transcript_tripwires(&run("r3")).is_empty());
        // T10-F001: past its cap a transcript keeps its start and one marker line, drops the rest, and holds the run.
        #[derive(Clone, Default)]
        struct Shared(Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Shared {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("lock").extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buf = Shared::default();
        let mut capped = e.scope_of(&run("r1")).capped_recording_sink("r4", Some(buf.clone()), 20);
        capped("{\"line\":1}"); // 11 bytes with its newline
        capped("{\"line\":2}"); // would pass 20
        capped("{\"line\":3}"); // dropped
        let text = String::from_utf8(buf.0.lock().expect("lock").clone()).expect("utf8");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert_eq!(lines[0], "{\"line\":1}");
        assert!(lines[1].contains("transcript_truncated"), "{}", lines[1]);
        let signals = e.scope_of(&run("r1")).transcript_tripwires(&run("r4"));
        assert_eq!(signals.iter().map(|s| (s.kind, s.trips())).collect::<Vec<_>>(), [(crate::tripwire::Kind::Unrecorded, true)]);
    }
}
