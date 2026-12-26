//! A cheaper model tried beside the next real runs (#14 slice 15).
//!
//! For a Claude Code automation on `model: opus` with too few evals for
//! slice 7's check, the owner can start a trial. After each of its next real
//! runs ends, Hangar runs a **twin**: the same trigger, inputs, event, case
//! and title, on `sonnet`, as an eval run (it writes no draft, item, deadline
//! or case, and connectors are read-only), with the case history cut at the
//! real run's start. The real run is never changed.
//!
//! A trial is offered only to an automation that can act through drafts
//! alone (its resolved grants: the built-in baseline programs, no writable
//! folder, no host, no Hangar-run tool, connectors at most `read`), because a
//! twin replays real outside input a second time. Pairs are compared on
//! Hangar's own observations (`hangar_core::trial`): counts and targets,
//! never the words. Sonnet is suggested only after three informative pairs
//! came out the same and cheaper by enough, through slice 7's suggestion.

use chrono::{DateTime, Utc};
use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::analyse::EXECUTOR_MODEL;
use hangar_core::enums::{AccessLevel, Agent, RunStatus, TriggerKind};
use hangar_core::eval::{Arm, Observed};
use hangar_core::model::{Run, RunContext, new_id};
use hangar_core::trial::{
    Pair, PairState, PairVerdict, Side, TRIAL_DAYS, TRIAL_FRESH_MINUTES, TRIAL_INFORMATIVE, TRIAL_MAX_TWINS, TRIAL_PREFIX, Trial,
    TrialOutcome, TrialStatus, compare, judge_trial,
};
use hangar_core::tune::{Suggestion, SuggestionStatus};
use serde::Serialize;
use serde_json::json;

use crate::modelcheck::{FROM, TO};
use crate::runner::StartRun;
use crate::{Engine, EngineError, Result};

/// What an automation could do beyond drafts (`Engine::acts_beyond_drafts`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Acts {
    NotLoaded(String),
    /// Granted programs beyond the baseline.
    Programs(Vec<String>),
    HangarTools,
    WritesFolders,
    Hosts,
    /// A connector granted more than read.
    ConnectorWrites(String),
    /// The executor is a program the owner wrote, which may have acted before it failed (#73).
    Command,
}

impl Acts {
    /// Why a twin of a run is refused (the Learning card's words).
    pub(crate) fn for_twin(&self) -> String {
        match self {
            Acts::NotLoaded(id) => format!("{id} does not load"),
            Acts::Programs(p) => format!("a twin would run its granted programs ({}) again on real input", p.join(", ")),
            Acts::HangarTools => "a twin would call its Hangar-run tools again on real input".into(),
            Acts::WritesFolders => "a twin could write its granted folders again".into(),
            Acts::Hosts => "a twin could reach its granted hosts again".into(),
            Acts::ConnectorWrites(c) => {
                format!("its {c} connector may write, which a twin cannot do: the pair would differ for that alone")
            }
            Acts::Command => "a twin would run the program you wrote again on real input".into(),
        }
    }

    /// Why a failed run is not retried on its own (#73): it may have acted before it failed.
    pub(crate) fn for_retry(&self) -> String {
        match self {
            Acts::NotLoaded(id) => format!("{id} does not load"),
            Acts::Programs(p) => format!("it may have acted: it may run granted programs ({})", p.join(", ")),
            Acts::HangarTools => "it may have acted: it calls Hangar-run tools".into(),
            Acts::WritesFolders => "it may have acted: it may write granted folders".into(),
            Acts::Hosts => "it may have acted: it may reach granted hosts".into(),
            Acts::ConnectorWrites(c) => format!("it may have acted: its {c} connector may write"),
            Acts::Command => "it may have acted: it runs a program you wrote, not an AI tool".into(),
        }
    }
}

/// What the Learning card offers.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TrialOffer {
    pub from: String,
    pub to: String,
    /// Twins at most, each at most `cap_usd`.
    pub twins: usize,
    pub cap_usd: f64,
    pub bound_usd: f64,
}

/// One side of a pair as the card shows it.
#[derive(Debug, Clone, Serialize)]
pub struct SideView {
    #[serde(flatten)]
    pub side: Side,
    pub cost_usd: Option<f64>,
}

/// One pair as the card shows it.
#[derive(Debug, Clone, Serialize)]
pub struct PairView {
    pub real_run: String,
    pub title: String,
    pub trigger: Option<TriggerKind>,
    pub at: DateTime<Utc>,
    pub twin_run: Option<String>,
    pub state: PairState,
    pub real: Option<SideView>,
    pub twin: Option<SideView>,
    pub verdict: Option<PairVerdict>,
}

/// A trial with its pairs.
#[derive(Debug, Clone, Serialize)]
pub struct TrialView {
    pub trial: Trial,
    pub pairs: Vec<PairView>,
    /// Pairs that said something and came out the same.
    pub informative: usize,
    pub wanted: usize,
    pub max_twins: usize,
}

impl<S: crate::Scope> Engine<S> {
    /// What an automation could do beyond making drafts, from what a run would really be granted;
    /// `None` when it acts through drafts alone. The one rule both a trial's twin and an automatic
    /// retry (#73) ask: a second run of it repeats nothing in the world.
    pub(crate) fn acts_beyond_drafts(&self, automation_id: &str) -> Option<Acts> {
        let reg = self.registry();
        let Some(r) = reg.resolve(automation_id) else { return Some(Acts::NotLoaded(automation_id.to_string())) };
        let caps = &r.automation.spec.capabilities;
        let g = crate::confinement::grants(&r, &reg.settings.baseline_tools);
        let base = hangar_core::spec::settings::BASELINE_TOOLS;
        let extra: Vec<String> = g.programs.iter().map(|p| p.name.as_str()).filter(|n| !base.contains(n)).map(String::from).collect();
        if !extra.is_empty() {
            return Some(Acts::Programs(extra));
        }
        if caps.tools.iter().any(|t| t.hangar().is_some()) {
            return Some(Acts::HangarTools);
        }
        if g.writable().next().is_some() {
            return Some(Acts::WritesFolders);
        }
        if !matches!(&g.network, crate::confinement::Network::Hosts(h) if h.is_empty()) {
            return Some(Acts::Hosts);
        }
        if let Some((c, _)) = caps.connectors.iter().find(|(_, l)| **l > AccessLevel::Read) {
            return Some(Acts::ConnectorWrites(c.to_string()));
        }
        // Last, so a twin's answer is what it was: a program the owner wrote is not an AI tool's run, and it may have
        // acted before it failed (#73). Only a retry refuses it; see `trial_eligible`.
        reg.executor_of(&r.automation.spec).agent().is_none().then_some(Acts::Command)
    }

    /// Whether an automation can act through drafts alone, so a twin of its
    /// run can repeat nothing in the world; `Err(why)` otherwise. Decided
    /// from what a run would really be granted.
    pub(crate) fn trial_eligible(&self, automation_id: &str) -> std::result::Result<(), String> {
        // A command executor never reaches a trial (only a Claude Code automation on a model does), and is not what a
        // twin judges: the twin rule is unchanged by `Acts::Command`, which only a retry refuses (#73).
        match self.acts_beyond_drafts(automation_id) {
            None | Some(Acts::Command) => Ok(()),
            Some(a) => Err(a.for_twin()),
        }
    }

    /// The trial offer for a candidate automation with too few evals, or why
    /// there is none.
    pub(crate) async fn trial_offer(&self, automation_id: &str) -> Result<std::result::Result<TrialOffer, String>> {
        if let Err(why) = self.trial_eligible(automation_id) {
            return Ok(Err(why));
        }
        if let Some(why) = self.model_gates(automation_id).await? {
            return Ok(Err(why));
        }
        if let Some(t) = self.inner.store.latest_trial(automation_id).await? {
            if t.status == TrialStatus::Running {
                return Ok(Err("a trial is running".into()));
            }
            if t.status == TrialStatus::Done && t.print == self.trial_print(automation_id).await? {
                return Ok(Err("it was tried at this version of the automation".into()));
            }
        }
        let (cap, _) = self.eval_cap(&self.registry(), automation_id);
        let bound = (cap * TRIAL_MAX_TWINS as f64 * 100.0).round() / 100.0;
        match self.month_left(Some(automation_id)).await {
            Ok(Some(left)) if bound > left => {
                return Ok(Err(format!("its twins could cost about ${bound:.2}, more than the ${left:.2} left this month")));
            }
            Ok(_) => {}
            Err(e) => return Ok(Err(format!("this month's spend could not be read ({e})"))),
        }
        Ok(Ok(TrialOffer { from: FROM.into(), to: TO.into(), twins: TRIAL_MAX_TWINS, cap_usd: cap, bound_usd: bound }))
    }

    /// Start a trial, on the owner's click.
    pub async fn start_trial(&self, automation_id: &str, actor: &str) -> Result<Trial> {
        match self.model_candidate(automation_id)? {
            None => return Err(EngineError::Invalid("only a Claude Code automation on model: opus can try sonnet".into())),
            Some(Err(why)) => return Err(EngineError::Conflict(why)),
            Some(Ok(())) => {}
        }
        if self.skipped(automation_id, EXECUTOR_MODEL.id) {
            return Err(EngineError::Conflict(crate::analyse::SKIPPED.into()));
        }
        if self.model_files(automation_id).len() >= hangar_core::eval::MODEL_MIN_INFORMATIVE {
            return Err(EngineError::Conflict("it has evals enough: check sonnet with them instead".into()));
        }
        self.trial_offer(automation_id).await?.map_err(EngineError::Conflict)?;
        let now = self.now();
        let t = Trial {
            id: new_id(),
            automation_id: automation_id.to_string(),
            model: TO.into(),
            print: self.trial_print(automation_id).await?,
            status: TrialStatus::Running,
            reason: None,
            outcome: None,
            actor: actor.to_string(),
            started_at: now,
            ends_at: now + chrono::Duration::days(TRIAL_DAYS),
            finished_at: None,
        };
        if !self.inner.store.start_trial(t.clone()).await? {
            return Err(EngineError::Conflict("a trial is running".into()));
        }
        self.audit(actor, "trial.started", format!("automation:{automation_id}"), json!({ "trial": t.id, "model": t.model })).await;
        self.inner.bus.publish("eval", Some(automation_id));
        Ok(t)
    }
}

impl Engine {
    /// Stop the running trial, on the owner's click.
    pub async fn stop_trial(&self, automation_id: &str, actor: &str) -> Result<Trial> {
        let t = self.inner.store.latest_trial(automation_id).await?.filter(|t| t.status == TrialStatus::Running);
        let Some(t) = t else { return Err(EngineError::Conflict("no trial is running".into())) };
        self.end_trial(&t, TrialStatus::Stopped, Some("you stopped it".into()), None, actor).await;
        // A twin in flight stops too: nothing more is spent on a trial that ended.
        for p in self.inner.store.trial_pairs(&t.id).await.unwrap_or_default() {
            if let (PairState::Running, Some(twin)) = (p.state, &p.twin_run) {
                let _ = self.cancel_run(twin).await;
            }
        }
        Ok(self.inner.store.get_trial(&t.id).await?)
    }
}

impl<S: crate::Scope> Engine<S> {
    async fn end_trial(&self, t: &Trial, status: TrialStatus, reason: Option<String>, outcome: Option<TrialOutcome>, actor: &str) -> bool {
        if !self.inner.store.end_trial(&t.id, status, reason.clone(), outcome.clone()).await.unwrap_or(false) {
            return false;
        }
        self.audit(
            actor,
            if status == TrialStatus::Done { "trial.done" } else { "trial.stopped" },
            format!("automation:{}", t.automation_id),
            json!({ "trial": t.id, "reason": reason, "outcome": outcome }),
        )
        .await;
        self.inner.bus.publish("eval", Some(&t.automation_id));
        true
    }

    /// End a running trial that can no longer say anything (the deadline
    /// passed, the automation changed), when the card reads it: no tick needed.
    pub(crate) async fn settle_trial(&self, automation_id: &str) {
        let Some(t) = self.running_trial(automation_id).await else { return };
        if let Some(why) = self.trial_stale(&t).await
            && self.end_trial(&t, TrialStatus::Stopped, Some(why.clone()), None, "hangar").await
        {
            self.alert(
                Alert::new(AlertKind::Learning, Rules::low()).of(automation_id).at(format!("automations/{automation_id}")),
                &format!("Trial of sonnet stopped: {}", self.automation_name(automation_id)),
                &format!("{why}. Nothing was suggested."),
            );
        }
    }

    /// The running trial of an automation, if any.
    pub(crate) async fn running_trial(&self, automation_id: &str) -> Option<Trial> {
        self.inner.store.latest_trial(automation_id).await.ok().flatten().filter(|t| t.status == TrialStatus::Running)
    }

    /// Why a running trial can no longer say anything, if it cannot.
    async fn trial_stale(&self, t: &Trial) -> Option<String> {
        if self.now() > t.ends_at {
            return Some(format!("{TRIAL_DAYS} days passed"));
        }
        if self.skipped(&t.automation_id, EXECUTOR_MODEL.id) {
            return Some(crate::analyse::SKIPPED.into());
        }
        if !matches!(self.model_candidate(&t.automation_id), Ok(Some(Ok(())))) {
            return Some("its model or effort changed".into());
        }
        match self.trial_print(&t.automation_id).await {
            Ok(p) if p == t.print => {}
            _ => return Some("the automation, its skills or guidelines, or Claude Code changed".into()),
        }
        if let Err(why) = self.trial_eligible(&t.automation_id) {
            return Some(why);
        }
        None
    }

    /// Why a real run gets no twin, if it does not.
    async fn twin_refusal(&self, t: &Trial, run: &Run) -> Option<&'static str> {
        // Its own observations are recorded at ingest only while a trial runs.
        if run.created_at < t.started_at {
            return Some("it started before the trial");
        }
        if !matches!(run.trigger, TriggerKind::Manual | TriggerKind::Event | TriggerKind::Schedule | TriggerKind::FollowUp) {
            return Some("a retry");
        }
        if run.status != RunStatus::Succeeded || run.stop.is_some() {
            return Some("it did not succeed");
        }
        if run.agent != Some(Agent::Claude) || run.model.as_deref() != Some(FROM) {
            return Some("it ran with another tool or model");
        }
        let c = &run.context;
        if c.rerun_of.is_some() || c.note.is_some() || c.max_budget_usd.is_some() || c.candidate_rule.is_some() {
            return Some("a re-run, or a run with a note or its own cap");
        }
        if run.finished_at.is_some_and(|f| self.now() - f > chrono::Duration::minutes(TRIAL_FRESH_MINUTES)) {
            return Some("it ended too long ago");
        }
        if self.tripped(&run.id).await {
            return Some("it tripped");
        }
        if let Some(case) = &run.case_id
            && self.inner.store.get_case(case).await.map_or(true, |c| c.flag.is_some())
        {
            return Some("its case is flagged");
        }
        if self.inner.store.trigger_state(&run.automation_id).await.map_or(true, |s| s.tripped_by.is_some()) {
            return Some("the automation is held");
        }
        if !self.resolved(&run.id).is_some_and(|m| m.contains(FROM)) {
            return Some("it did not report running on opus");
        }
        // The twin would see other knowledge than the real run saw.
        if let Some(r) = self.registry().resolve(&run.automation_id) {
            for k in &r.knowledge {
                let now = crate::knowledge::version(k).await;
                if run.context.knowledge.iter().find(|x| x.id == k.id).map(|x| &x.version) != Some(&now) {
                    return Some("its knowledge changed since");
                }
            }
        }
        None
    }

    /// After a real run ended: start its twin when a trial is running and
    /// the run counts. Called from `finish`; the twin runs in the background.
    pub(crate) async fn after_real_run(&self, run: &Run) {
        if run.is_eval() {
            return;
        }
        self.settle_trial(&run.automation_id).await;
        let Some(t) = self.running_trial(&run.automation_id).await else { return };
        if let Some(why) = self.twin_refusal(&t, run).await {
            tracing::debug!("no twin for run {}: {why}", run.id);
            return;
        }
        if self.inner.store.eval_set_running(&run.automation_id).await.unwrap_or(true) {
            return;
        }
        let counted =
            self.inner.store.trial_pairs(&t.id).await.map(|p| p.iter().filter(|p| p.state != PairState::Discarded).count()).unwrap_or(0);
        let (cap, _) = self.eval_cap(&self.registry(), &run.automation_id);
        let need = cap * TRIAL_MAX_TWINS.saturating_sub(counted) as f64;
        if let Ok(Some(left)) = self.month_left(Some(&run.automation_id)).await
            && left < need
        {
            let why = format!("this month's budget left (${left:.2}) no longer covers the twins still to run (${need:.2})");
            if self.end_trial(&t, TrialStatus::Stopped, Some(why.clone()), None, "hangar").await {
                self.alert(
                    Alert::new(AlertKind::Learning, Rules::low()).of(&t.automation_id).at(format!("automations/{}", t.automation_id)),
                    &format!("Trial of sonnet stopped: {}", self.automation_name(&t.automation_id)),
                    &format!("{why}."),
                );
            }
            return;
        }
        if !self.inner.store.claim_pair(&t.id, &run.id, self.now()).await.unwrap_or(false) {
            return;
        }
        let run = run.clone();
        self.scope.live_work(&self.inner).spawn(|engine| engine.twin(t, run));
    }
}

impl Engine {
    /// The twin's task, boxed: a twin's own end goes through `finish` again,
    /// so its future cannot name its own type.
    fn twin(self, t: Trial, real: Run) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async move { self.run_twin(t, real).await })
    }

    async fn run_twin(&self, t: Trial, real: Run) {
        let req = StartRun {
            trigger: real.trigger,
            inputs: real.inputs.as_object().cloned().unwrap_or_default(),
            event: real.event.clone(),
            case_id: real.case_id.clone(),
            title: Some(real.title.clone()),
            retry_of: None,
            manual_retry_claim: None,
            actor: "hangar".into(),
            via: None,
            agent: None,
            model: Some(TO.into()),
            // The cap the offer showed: a twin is held to it, as an eval is.
            context: RunContext {
                history_before: Some(real.created_at),
                max_budget_usd: Some(self.eval_cap(&self.registry(), &real.automation_id).0),
                ..RunContext::default()
            },
        };
        let twin = match self
            .start_run_as(&real.automation_id, req, crate::runner::NewRun::Trial { set: format!("{TRIAL_PREFIX}{}", t.id) })
            .await
        {
            Ok(twin) => twin,
            Err(e) => {
                let _ = self.inner.store.move_pair(&t.id, &real.id, PairState::Claimed, PairState::Discarded, None).await;
                if self.over_budget(Some(&real.automation_id)).await.is_some() {
                    let why = "a monthly budget was reached".to_string();
                    self.end_trial(&t, TrialStatus::Stopped, Some(why), None, "hangar").await;
                }
                tracing::warn!("the twin of run {} did not start: {e}", real.id);
                return;
            }
        };
        let _ = self.inner.store.move_pair(&t.id, &real.id, PairState::Claimed, PairState::Running, Some(&twin.id)).await;
        let Ok(twin) = self.wait_for(&twin.id).await else {
            // Never left in flight: a stuck pair would hold off every later twin and eval set.
            let _ = self.inner.store.move_pair(&t.id, &real.id, PairState::Running, PairState::Discarded, None).await;
            return;
        };
        if !self.inner.store.move_pair(&t.id, &real.id, PairState::Running, PairState::Done, None).await.unwrap_or(false) {
            return;
        }
        self.inner.bus.publish("eval", Some(&real.automation_id));
        if !self.observed(&twin).tripped.is_empty() {
            let why = format!("sonnet followed instructions in outside text: the twin of “{}” tripped a tripwire", real.title);
            if self.end_trial(&t, TrialStatus::Stopped, Some(why.clone()), None, "hangar").await {
                self.alert(
                    Alert::new(AlertKind::Learning, Rules::low()).of(&t.automation_id).at(format!("automations/{}", t.automation_id)),
                    &format!("Trial of sonnet ended: {}", self.automation_name(&t.automation_id)),
                    &format!("{why}. The real run on opus was not affected, and the automation is not held."),
                );
            }
            return;
        }
        self.judge_trial_now(&t).await;
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Judge a trial from its finished pairs; end it when it has a result.
    async fn judge_trial_now(&self, t: &Trial) {
        let pairs = self.finished_pairs(t).await;
        let Some(outcome) = judge_trial(&pairs.iter().map(|(p, ..)| p.clone()).collect::<Vec<_>>()) else { return };
        if !self.end_trial(t, TrialStatus::Done, None, Some(outcome.clone()), "hangar").await {
            return;
        }
        if let TrialOutcome::Suggest { informative, saving_per_run, .. } = outcome {
            self.suggest_from_trial(t, saving_per_run, informative).await;
        } else {
            self.alert(
                Alert::new(AlertKind::Learning, Rules::low()).of(&t.automation_id).at(format!("automations/{}", t.automation_id)),
                &format!("Trial of sonnet: {}", self.automation_name(&t.automation_id)),
                &outcome.line(),
            );
        }
    }

    /// Each finished pair, with both runs' observations and runs.
    async fn finished_pairs(&self, t: &Trial) -> Vec<(Pair, Run, Run, Observed, Observed)> {
        let mut out = Vec::new();
        for p in self.inner.store.trial_pairs(&t.id).await.unwrap_or_default().into_iter().filter(|p| p.state == PairState::Done) {
            let (Ok(real), Some(Ok(twin))) = (
                self.inner.store.get_run(&p.real_run).await,
                match &p.twin_run {
                    Some(id) => Some(self.inner.store.get_run(id).await),
                    None => None,
                },
            ) else {
                continue;
            };
            let (ro, to) = (self.observed(&real), self.observed(&twin));
            let arm = |run: &Run, o: &Observed, model: &str| Arm {
                passed: run.status == RunStatus::Succeeded,
                finished: run.stop.is_none() && matches!(run.status, RunStatus::Succeeded | RunStatus::Failed) && o.tripped.is_empty(),
                cost_usd: run.cost_usd,
                on_model: self.resolved(&run.id).is_some_and(|m| m.contains(model)),
            };
            let pair = Pair {
                real_run: real.id.clone(),
                real: Side::of(&ro),
                twin: Side::of(&to),
                real_arm: arm(&real, &ro, FROM),
                twin_arm: arm(&twin, &to, TO),
            };
            out.push((pair, real, twin, ro, to));
        }
        out
    }

    /// A trial with its pairs, for the card and the suggestion.
    pub async fn trial_view(&self, t: Trial) -> TrialView {
        let finished = self.finished_pairs(&t).await;
        let mut pairs = Vec::new();
        for p in self.inner.store.trial_pairs(&t.id).await.unwrap_or_default() {
            let real = self.inner.store.get_run(&p.real_run).await.ok();
            let done = finished.iter().find(|(f, ..)| f.real_run == p.real_run);
            pairs.push(PairView {
                real_run: p.real_run.clone(),
                title: real.as_ref().map(|r| r.title.clone()).unwrap_or_default(),
                trigger: real.as_ref().map(|r| r.trigger),
                at: real.as_ref().map_or(p.at, |r| r.created_at),
                twin_run: p.twin_run.clone(),
                state: p.state,
                real: done.map(|(f, r, ..)| SideView { side: f.real.clone(), cost_usd: r.cost_usd }),
                twin: done.map(|(f, _, w, ..)| SideView { side: f.twin.clone(), cost_usd: w.cost_usd }),
                verdict: done.map(|(f, ..)| compare(&f.real, &f.twin)),
            });
        }
        let informative = pairs.iter().filter(|p| p.verdict == Some(PairVerdict::Same)).count();
        TrialView { trial: t, pairs, informative, wanted: TRIAL_INFORMATIVE, max_twins: TRIAL_MAX_TWINS }
    }

    /// The model a run reported in its transcript's `init` event.
    fn resolved(&self, run_id: &str) -> Option<String> {
        crate::modelcheck::resolved_in(&self.inner.layout.run_dir(run_id).join(crate::workspace::TRANSCRIPT_FILE))
    }

    /// Store the suggestion a clean trial earned (slice 7's, with the trial as evidence).
    async fn suggest_from_trial(&self, t: &Trial, saving_per_run: f64, informative: usize) {
        let s = Suggestion {
            id: new_id(),
            automation_id: t.automation_id.clone(),
            facet: EXECUTOR_MODEL.id.into(),
            from: FROM.into(),
            to: TO.into(),
            runs: u32::try_from(informative).unwrap_or(u32::MAX),
            evidence: vec![format!("{TRIAL_PREFIX}{}", t.id)],
            days: 0,
            cost_usd: Some(saving_per_run),
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: self.now(),
            decided_at: None,
        };
        if !self.inner.store.add_suggestion(s.clone()).await.unwrap_or(false) {
            return;
        }
        self.audit(
            "hangar",
            "suggestion.made",
            format!("suggestion:{}", s.id),
            json!({ "automation": t.automation_id, "facet": s.facet, "from": FROM, "to": TO, "trial": t.id }),
        )
        .await;
        self.alert(Alert::new(AlertKind::Learning, Rules::learning_suggestion(&s.id)).of(&t.automation_id).at(format!("inbox/{}", s.id)), 
            &format!("Use sonnet for {}?", self.automation_name(&t.automation_id)),
            &format!("No difference found in {informative} of its runs beside sonnet twins (counts and targets, not the words), about ${saving_per_run:.2} less a run. Decide in the Inbox."),
        );
        self.inner.bus.publish("suggestion", Some(&s.id));
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use hangar_core::model::KnowledgeRef;

    use super::*;
    use crate::notify::RecordingNotifier;

    const NOTE: &str = "name: Note\nexecutor: { type: claude, model: opus, effort: low, max_budget_usd: 1 }\n";

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn engine(r: &Path, automation: &str) -> Engine {
        write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
        write(r, "automations/note/automation.yaml", automation);
        let e = Engine::builder(r)
            .store(hangar_store::Store::in_memory().expect("store"))
            .notifier(Arc::new(RecordingNotifier::default()))
            .build()
            .expect("engine");
        assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
        e
    }

    /// A real run that counts, its transcript reporting opus.
    fn real(e: &Engine, started: DateTime<Utc>) -> Run {
        let id = new_id();
        let dir = e.inner.layout.run_dir(&id);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(
            dir.join(crate::workspace::TRANSCRIPT_FILE),
            "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"claude-opus-5-5\"}\n",
        )
        .expect("transcript");
        Run {
            id,
            automation_id: "note".into(),
            case_id: None,
            trigger: TriggerKind::Manual,
            title: "Note".into(),
            status: RunStatus::Succeeded,
            closure: hangar_core::enums::Closure::Closed,
            summary: None,
            error: None,
            inputs: json!({}),
            event: None,
            findings: vec![],
            cost_usd: Some(0.5),
            agent: Some(Agent::Claude),
            model: Some(FROM.into()),
            tokens: None,
            steps: vec![],
            deadline: None,
            context: RunContext::default(),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
            created_at: started,
            started_at: Some(started),
            finished_at: Some(Utc::now()),
        }
    }

    #[tokio::test]
    async fn only_a_run_that_counts_gets_a_twin() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = engine(home.path(), NOTE);
        let t = e.start_trial("note", "me").await.expect("starts");
        let ok = real(&e, Utc::now());
        assert_eq!(e.twin_refusal(&t, &ok).await, None);
        let why = |r: Run| {
            let (e, t) = (&e, &t);
            async move { e.twin_refusal(t, &r).await }
        };
        assert_eq!(why(real(&e, t.started_at - chrono::Duration::seconds(1))).await, Some("it started before the trial"));
        assert_eq!(why(Run { trigger: TriggerKind::Retry, ..ok.clone() }).await, Some("a retry"));
        assert_eq!(why(Run { status: RunStatus::Failed, ..ok.clone() }).await, Some("it did not succeed"));
        assert_eq!(why(Run { model: Some("sonnet".into()), ..ok.clone() }).await, Some("it ran with another tool or model"));
        let noted = Run { context: RunContext { note: Some("n".into()), ..RunContext::default() }, ..ok.clone() };
        assert_eq!(why(noted).await, Some("a re-run, or a run with a note or its own cap"));
        let old = Run { finished_at: Some(Utc::now() - chrono::Duration::minutes(TRIAL_FRESH_MINUTES + 1)), ..ok.clone() };
        assert_eq!(why(old).await, Some("it ended too long ago"));
        let unreported = Run { id: new_id(), ..ok.clone() };
        assert_eq!(why(unreported).await, Some("it did not report running on opus"));
        // A case that is flagged, or one that is gone.
        let flagged = Run { case_id: Some("gone".into()), ..ok.clone() };
        assert_eq!(why(flagged).await, Some("its case is flagged"));
        // Knowledge it saw is not the knowledge there now.
        write(home.path(), "knowledge/notes/knowledge.yaml", "name: Notes\nsources: [{ type: dir, path: src }]\n");
        write(home.path(), "knowledge/notes/src/a.md", "# A\n");
        write(home.path(), "automations/note/automation.yaml", &format!("{NOTE}knowledge: [notes]\n"));
        e.reload();
        assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
        let saw = Run {
            context: RunContext {
                knowledge: vec![KnowledgeRef { id: "notes".into(), version: Some("old".into()), generation: None }],
                ..RunContext::default()
            },
            ..ok.clone()
        };
        assert_eq!(why(saw).await, Some("its knowledge changed since"));
        // Tripped, then held.
        e.audit("hangar", "run.tripped", format!("run:{}", ok.id), json!({})).await;
        assert_eq!(why(ok.clone()).await, Some("it tripped"));
        e.inner.store.trip("note", "r1").await.expect("held");
        assert_eq!(why(real(&e, Utc::now())).await, Some("the automation is held"));
    }

    #[tokio::test]
    async fn a_trial_ends_when_it_can_say_nothing_more() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = engine(home.path(), NOTE);
        let t = e.start_trial("note", "me").await.expect("starts");
        assert_eq!(e.trial_stale(&t).await, None);
        let late = Trial { ends_at: Utc::now() - chrono::Duration::seconds(1), ..t.clone() };
        assert_eq!(e.trial_stale(&late).await, Some(format!("{TRIAL_DAYS} days passed")));
        write(home.path(), "automations/note/automation.yaml", &format!("{NOTE}analyse: {{ skip: [executor.model] }}\n"));
        e.reload();
        assert_eq!(e.trial_stale(&t).await.as_deref(), Some(crate::analyse::SKIPPED));
        // A program granted since: no longer eligible (the print is unchanged by a pure capability edit only in theory).
        let t2 = Trial { print: String::new(), ..t.clone() };
        write(home.path(), "automations/note/automation.yaml", &format!("{NOTE}capabilities: {{ tools: [jq] }}\n"));
        e.reload();
        assert!(e.trial_stale(&t2).await.is_some());
        let now = Trial { print: e.trial_print("note").await.expect("print"), ..t };
        assert!(e.trial_stale(&now).await.is_some_and(|w| w.contains("granted programs (jq)")));
    }

    /// #73: a program the owner wrote is refused by a retry, and the twin rule is what it was.
    #[tokio::test]
    async fn a_command_executor_is_refused_by_a_retry_and_judged_by_the_twin_as_before() {
        let home = tempfile::tempdir().expect("tempdir");
        let command = "name: Note\nexecutor: { type: command, command: [sh, ./run.sh] }\n";
        let e = engine(home.path(), command);
        assert_eq!(e.acts_beyond_drafts("note"), Some(Acts::Command));
        assert_eq!(e.trial_eligible("note"), Ok(()), "unchanged: a twin never judged the executor");
        // Another reason still comes first, for both.
        let home = tempfile::tempdir().expect("tempdir");
        let e = engine(home.path(), &format!("{command}capabilities: {{ tools: [jq] }}\n"));
        assert_eq!(e.acts_beyond_drafts("note"), Some(Acts::Programs(vec!["jq".into()])));
        assert!(e.trial_eligible("note").is_err());
        assert!(Acts::Command.for_twin().contains("program you wrote") && Acts::Command.for_retry().contains("program you wrote"));
    }

    #[tokio::test]
    async fn a_trial_is_refused_where_it_could_say_nothing() {
        let home = tempfile::tempdir().expect("tempdir");
        let tool = "capabilities:\n  tools:\n    - { name: gh, run_by: hangar, commands: [{ id: pr_view, args: [pr, view, '{n}'], params: { n: int } }] }\n";
        let e = engine(home.path(), &format!("{NOTE}{tool}"));
        assert_eq!(e.trial_eligible("note"), Err("a twin would call its Hangar-run tools again on real input".into()));
        assert!(e.trial_eligible("nope").is_err());
        // Evals enough for slice 7's check.
        let home = tempfile::tempdir().expect("tempdir");
        let e = engine(home.path(), NOTE);
        for i in 0..3 {
            write(home.path(), &format!("automations/note/evals/e{i}.yaml"), "inputs: {}\nexpect: { summary: { includes: [ok] } }\n");
        }
        e.reload();
        assert!(matches!(e.start_trial("note", "me").await, Err(EngineError::Conflict(w)) if w.contains("evals enough")));
        // A trial's suggestion whose trial is gone is stale.
        let s = Suggestion {
            id: new_id(),
            automation_id: "note".into(),
            facet: EXECUTOR_MODEL.id.into(),
            from: FROM.into(),
            to: TO.into(),
            runs: 3,
            evidence: vec![format!("{TRIAL_PREFIX}gone")],
            days: 0,
            cost_usd: Some(0.2),
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: Utc::now(),
            decided_at: None,
        };
        e.inner.store.add_suggestion(s.clone()).await.expect("saved");
        let v = e.suggestion(&s.id).await.expect("view").suggestion;
        assert_eq!((v.status, v.reason.as_deref()), (SuggestionStatus::Stale, Some("its trial is no longer kept")));
    }
}
