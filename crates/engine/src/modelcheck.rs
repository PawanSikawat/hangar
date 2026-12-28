//! A cheaper model, checked by the automation's own evals (#14 slice 7).
//!
//! The Learning card offers "Check sonnet instead of opus" for a Claude Code
//! automation whose file says exactly `model: opus`. Only on the owner's
//! click, each eval runs on opus (control) and on sonnet (candidate), in
//! alternating order. The candidate arm is an ordinary eval run with
//! `StartRun.model`, the owner's own "Run with" mechanism: no new override,
//! and the value is Hangar's constant, never text. Hangar's own checks judge
//! each arm (`hangar_core::eval::judge_model`). Sonnet is suggested only when
//! at least three evals that pass on opus pass on sonnet too, none is worse
//! or flaky, no run stopped early, and it costs at least 20% less. Change is
//! slice 5's path: one key, `model` inside `executor:`, with the previewed
//! hash and Undo.

use chrono::Utc;
use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::analyse::EXECUTOR_MODEL;
use hangar_core::enums::RunStatus;
use hangar_core::eval::{Arm, EvalResult, EvalSet, ModelEval, ModelOutcome, SetStatus, judge_model};
use hangar_core::model::{Run, new_id};
use hangar_core::spec::automation::ExecutorSpec;
use hangar_core::tune::{Suggestion, SuggestionStatus};
use serde::Serialize;
use serde_json::json;

use crate::evals::{EvalFile, eval_files};
use crate::{Engine, EngineError, Result};

/// The one step this slice checks.
pub const FROM: &str = "opus";
pub const TO: &str = "sonnet";
/// Effort levels `--model sonnet` took without error (checked 2026-12-17,
/// Claude Code 2.1.332).
pub const SONNET_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
/// Whether `--model sonnet` takes this effort (every level Claude Code has
/// today; a level added later is refused until checked).
pub fn sonnet_takes(effort: Option<&str>) -> bool {
    effort.is_none_or(|e| SONNET_EFFORTS.contains(&e))
}

/// Runs an eval may take in a check: control, candidate, one repeat.
const RUNS_PER_EVAL: usize = 3;

/// What the Learning card offers.
#[derive(Debug, Clone, Serialize)]
pub struct ModelOffer {
    pub from: String,
    pub to: String,
    pub evals: usize,
    /// At most this many runs, and this much (each run's cap).
    pub runs: usize,
    pub bound_usd: f64,
}

/// One arm as the card shows it.
#[derive(Debug, Clone, Serialize)]
pub struct ArmView {
    pub run_id: String,
    pub passed: bool,
    pub finished: bool,
    pub cost_usd: Option<f64>,
    /// The model Claude Code reported running (`claude-sonnet-5-5`).
    pub resolved: Option<String>,
}

/// One eval of a check.
#[derive(Debug, Clone, Serialize)]
pub struct ModelEvalView {
    pub name: String,
    /// What it checks, in Hangar's words (the check names).
    pub checks: Vec<String>,
    pub control: Option<ArmView>,
    pub candidate: Option<ArmView>,
    pub repeat: Option<ArmView>,
    pub problem: Option<String>,
}

/// A check and what it shows.
#[derive(Debug, Clone, Serialize)]
pub struct ModelCheckView {
    pub set: EvalSet,
    /// Evals the check covers (for progress while it runs).
    pub total: usize,
    pub evals: Vec<ModelEvalView>,
    /// `None` while it runs.
    pub outcome: Option<ModelOutcome>,
}

/// The Learning card's model section.
#[derive(Debug, Clone, Serialize)]
pub struct ModelView {
    pub offer: Option<ModelOffer>,
    /// Why there is no offer, in words (`None` when the automation is not a candidate at all).
    pub why_not: Option<String>,
    pub latest: Option<ModelCheckView>,
    /// With too few evals (#14 slice 15): sonnet tried beside its next real runs.
    pub trial_offer: Option<crate::modeltrial::TrialOffer>,
    /// Its latest trial, running or ended.
    pub trial: Option<crate::modeltrial::TrialView>,
}

/// How a model change did since: the owner's decisions on drafts written
/// before and after it (as for a learned rule), and cost per run.
#[derive(Debug, Clone, Serialize)]
pub struct ModelMeasure {
    pub approvals: hangar_core::analyse::Measure,
    /// Runs since the change, and the average cost per run before (30 days) and after.
    pub runs: usize,
    pub cost_before: Option<f64>,
    pub cost_after: Option<f64>,
}

fn average(xs: &[f64]) -> Option<f64> {
    (!xs.is_empty()).then(|| (xs.iter().sum::<f64>() / xs.len() as f64 * 100.0).round() / 100.0)
}

/// The fingerprint a check is made at: the automation as its runs see it,
/// its eval files, and the candidate.
fn check_print(base: &str, files: &[EvalFile]) -> String {
    let mut hashes: Vec<&str> = files.iter().map(|f| f.hash.as_str()).collect();
    hashes.sort_unstable();
    format!("{base}+{}+{TO}", hashes.join(","))
}

/// What a check cost: every arm (control, candidate, repeat).
fn model_cost(results: &[EvalResult]) -> Option<f64> {
    let arms = results.iter().flat_map(|r| [Some(r), r.control.as_deref(), r.repeat.as_deref()]).flatten();
    let costs: Vec<f64> = arms.filter(|a| a.run_id.is_some()).filter_map(|a| a.observed.cost_usd).collect();
    (!costs.is_empty()).then(|| (costs.iter().sum::<f64>() * 100.0).round() / 100.0)
}

/// A transcript's first lines (the `init` event is near the top), never the
/// whole file.
fn first_lines(path: &std::path::Path) -> Option<String> {
    use std::io::BufRead as _;
    let f = std::fs::File::open(path).ok()?;
    Some(std::io::BufReader::new(f).lines().take(50).map_while(std::result::Result::ok).collect::<Vec<_>>().join("\n"))
}

/// The model a run reported, from its transcript file.
pub(crate) fn resolved_in(path: &std::path::Path) -> Option<String> {
    first_lines(path).and_then(|t| resolved_model(&t))
}

/// The model a run reported in its transcript's `init` event.
fn resolved_model(transcript: &str) -> Option<String> {
    transcript.lines().take(50).find_map(|l| {
        let v: serde_json::Value = serde_json::from_str(l).ok()?;
        (v["type"] == "system" && v["subtype"] == "init").then(|| v["model"].as_str().map(String::from)).flatten()
    })
}

impl<S: crate::Scope> Engine<S> {
    /// The fingerprint a model check of this automation would be made at now.
    pub(crate) async fn model_print(&self, automation_id: &str) -> Result<String> {
        Ok(check_print(&self.eval_fingerprint(automation_id).await?, &self.model_files(automation_id)))
    }

    /// Whether the automation is a candidate: Claude Code with exactly
    /// `model: opus` (`None` when it is not one at all), and an effort sonnet
    /// takes (`Some(Err(why))` when it is not).
    pub(crate) fn model_candidate(&self, automation_id: &str) -> Result<Option<std::result::Result<(), String>>> {
        let reg = self.registry();
        let a = reg.automations.get(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        Ok(match &a.spec.executor {
            Some(ExecutorSpec::Claude { model: Some(m), effort, .. }) if m == FROM => {
                Some(if sonnet_takes(effort.as_deref()) { Ok(()) } else { Err("its effort is not one sonnet was checked with".into()) })
            }
            _ => None,
        })
    }

    pub(crate) fn model_files(&self, automation_id: &str) -> Vec<EvalFile> {
        eval_files(&self.registry(), automation_id)
            .into_iter()
            .filter(|f| f.spec.as_ref().is_ok_and(|s| s.expect.checks_more_than_status()))
            .collect()
    }

    /// The Learning card's model section: the offer, or why not, and the latest check.
    pub async fn model_view(&self, automation_id: &str) -> Result<ModelView> {
        let latest = match self.inner.store.model_eval_sets(automation_id).await?.into_iter().next() {
            Some(set) => Some(self.model_check_view(set).await),
            None => None,
        };
        self.settle_trial(automation_id).await;
        let trial = match self.inner.store.latest_trial(automation_id).await? {
            Some(t) => Some(self.trial_view(t).await),
            None => None,
        };
        let few = self.model_files(automation_id).len() < hangar_core::eval::MODEL_MIN_INFORMATIVE;
        let (mut offer, mut why_not, mut trial_offer) = (None, None, None);
        match self.model_candidate(automation_id)? {
            _ if self.skipped(automation_id, EXECUTOR_MODEL.id) => {}
            None => {}
            Some(Err(why)) => why_not = Some(why),
            // Too few evals: a trial beside its real runs instead (#14 slice 15).
            Some(Ok(())) if few => match self.trial_offer(automation_id).await? {
                Ok(o) => trial_offer = Some(o),
                Err(_) if trial.as_ref().is_some_and(|t| t.trial.status == hangar_core::trial::TrialStatus::Running) => {}
                Err(why) => why_not = Some(why),
            },
            Some(Ok(())) => match self.model_offer(automation_id, latest.as_ref()).await? {
                Ok(o) => offer = Some(o),
                Err(why) => why_not = Some(why),
            },
        }
        Ok(ModelView { offer, why_not, latest, trial_offer, trial })
    }

    /// What stops any offer of sonnet now (a check or a trial): held, evals
    /// running, a suggestion waiting, or the owner kept opus.
    pub(crate) async fn model_gates(&self, automation_id: &str) -> Result<Option<String>> {
        if self.inner.store.trigger_state(automation_id).await?.tripped_by.is_some() {
            return Ok(Some("it is held after a possible prompt injection".into()));
        }
        if self.inner.store.eval_set_running(automation_id).await? {
            return Ok(Some("its evals are running".into()));
        }
        let past = self.inner.store.suggestions(Some(automation_id), &[]).await?;
        if past.iter().any(|s| s.facet == EXECUTOR_MODEL.id && matches!(s.status, SuggestionStatus::Pending | SuggestionStatus::Applying)) {
            return Ok(Some("sonnet is suggested: decide in the Inbox".into()));
        }
        if past.iter().any(|s| {
            s.facet == EXECUTOR_MODEL.id && s.to == TO && matches!(s.status, SuggestionStatus::Dismissed | SuggestionStatus::Undone)
        }) {
            return Ok(Some("you kept opus: sonnet is not offered again".into()));
        }
        Ok(None)
    }

    /// The offer, or why there is none, for a candidate automation.
    async fn model_offer(&self, automation_id: &str, latest: Option<&ModelCheckView>) -> Result<std::result::Result<ModelOffer, String>> {
        let files = self.model_files(automation_id);
        if files.len() < hangar_core::eval::MODEL_MIN_INFORMATIVE {
            return Ok(Err(format!(
                "it needs at least {} evals that check more than the run's status (it has {})",
                hangar_core::eval::MODEL_MIN_INFORMATIVE,
                files.len()
            )));
        }
        if let Some(why) = self.model_gates(automation_id).await? {
            return Ok(Err(why));
        }
        let print = check_print(&self.eval_fingerprint(automation_id).await?, &files);
        if let Some(l) = latest.filter(|l| l.set.fingerprint == print && l.outcome.as_ref().is_some_and(ModelOutcome::settles)) {
            let _ = l;
            return Ok(Err("it was checked at this version of the automation and its evals".into()));
        }
        let (cap, _) = self.eval_cap(&self.registry(), automation_id);
        let runs = files.len() * RUNS_PER_EVAL;
        let bound = (cap * runs as f64 * 100.0).round() / 100.0;
        match self.month_left(Some(automation_id)).await {
            Ok(Some(left)) if bound > left => {
                return Ok(Err(format!("checking could cost about ${bound:.2}, more than the ${left:.2} left this month")));
            }
            Ok(_) => {}
            Err(e) => return Ok(Err(format!("this month's spend could not be read ({e})"))),
        }
        Ok(Ok(ModelOffer { from: FROM.into(), to: TO.into(), evals: files.len(), runs, bound_usd: bound }))
    }
}

impl Engine {
    /// Check sonnet with the automation's evals, on the owner's click.
    pub async fn check_model(&self, automation_id: &str, actor: &str) -> Result<EvalSet> {
        if self.skipped(automation_id, EXECUTOR_MODEL.id) {
            return Err(EngineError::Conflict(crate::analyse::SKIPPED.into()));
        }
        match self.model_candidate(automation_id)? {
            None => return Err(EngineError::Invalid("not checked: it does not run on Claude Code with `model: opus`".into())),
            Some(Err(why)) => return Err(EngineError::Invalid(format!("not checked: {why}"))),
            Some(Ok(())) => {}
        }
        let latest = match self.inner.store.model_eval_sets(automation_id).await?.into_iter().next() {
            Some(set) => Some(self.model_check_view(set).await),
            None => None,
        };
        if let Err(why) = self.model_offer(automation_id, latest.as_ref()).await? {
            return Err(EngineError::Conflict(format!("not checked: {why}")));
        }
        self.refuse_if_held(automation_id).await?;
        let files = self.model_files(automation_id);
        let set = EvalSet {
            id: new_id(),
            automation_id: automation_id.to_string(),
            status: SetStatus::Running,
            actor: actor.to_string(),
            fingerprint: check_print(&self.eval_fingerprint(automation_id).await?, &files),
            results: vec![],
            cost_usd: None,
            error: None,
            started_at: self.now(),
            finished_at: None,
            accepted_at: None,
            proposal: None,
            rule: None,
            candidate_model: Some(TO.into()),
        };
        // Registered before it is saved, so the sweep for dead processes never sees it unclaimed.
        let own = crate::engine::OwnSet::new(&self.inner, &set.id);
        if !self.inner.store.start_eval_set(set.clone()).await? {
            return Err(EngineError::Conflict(format!("{automation_id}'s evals are already running")));
        }
        self.audit(actor, "model.check_started", format!("automation:{automation_id}"), json!({ "set": set.id, "from": FROM, "to": TO }))
            .await;
        self.inner.bus.publish("eval", Some(automation_id));
        let (engine, id, a) = (self.clone(), set.id.clone(), automation_id.to_string());
        tokio::spawn(async move {
            let _own = own;
            engine.run_model_set(&a, &id, files).await
        });
        Ok(set)
    }

    async fn run_model_set(&self, automation_id: &str, set_id: &str, files: Vec<EvalFile>) {
        let mut results: Vec<EvalResult> = Vec::new();
        let mut stopped: Option<String> = None;
        let started_print = self.store_print(set_id).await;
        for (n, f) in files.into_iter().enumerate() {
            let Ok(spec) = f.spec.clone() else { continue };
            if stopped.is_none() {
                let now = check_print(&self.eval_fingerprint(automation_id).await.unwrap_or_default(), &self.model_files(automation_id));
                if Some(now) != started_print {
                    stopped = Some("the automation or its evals changed while it ran".into());
                }
            }
            if let Some(why) = &stopped {
                results.push(self.not_run(&f, why));
                continue;
            }
            // Alternate which model goes first, so neither always meets a warm
            // cache. Arms that ran are kept even when a later one cannot start.
            let order: [Option<&str>; 2] = if n % 2 == 0 { [None, Some(TO)] } else { [Some(TO), None] };
            let (mut control, mut candidate, mut failure) = (None, None, None);
            for model in order {
                match self.run_one_eval(automation_id, set_id, &f, &spec, None, model).await {
                    Ok(r) if model.is_some() => candidate = Some(r),
                    Ok(r) => control = Some(r),
                    Err(e) => {
                        failure = Some(e);
                        break;
                    }
                }
            }
            let mut repeat = None;
            if let (Some(c), Some(k), None) = (&control, &candidate, &failure)
                && c.passed
                && !k.passed
                && c.run_id.is_some()
                && k.run_id.is_some()
            {
                match self.run_one_eval(automation_id, set_id, &f, &spec, None, Some(TO)).await {
                    Ok(r) => repeat = Some(r),
                    Err(e) => failure = Some(e),
                }
            }
            let why = failure.map(|e| match e {
                EngineError::Conflict(w) => {
                    stopped = Some(w.clone());
                    w
                }
                e => e.to_string(),
            });
            let verdict = match (&control, &candidate) {
                (Some(c), Some(k)) => hangar_core::eval::verdict(c, k, repeat.as_ref()),
                _ => None,
            };
            let mut r = match candidate {
                Some(k) => k,
                None => self.not_run(&f, why.as_deref().unwrap_or("it did not start")),
            };
            r.control = control.map(Box::new);
            r.verdict = verdict;
            r.repeat = repeat.map(Box::new);
            if r.problem.is_none() {
                r.problem = why.map(|w| format!("stopped: {w}"));
            }
            results.push(r);
            let _ = self.inner.store.update_eval_set(set_id, SetStatus::Running, results.clone(), model_cost(&results), None).await;
            self.inner.bus.publish("eval", Some(automation_id));
        }
        let status = if stopped.is_some() { SetStatus::Stopped } else { SetStatus::Done };
        // Judge and suggest first: a set seen as done already has its suggestion.
        if let Ok(mut set) = self.inner.store.get_eval_set(set_id).await {
            (set.status, set.results, set.error) = (status, results.clone(), stopped.clone());
            let view = self.model_check_view(set).await;
            self.audit("hangar", "model.checked", format!("automation:{automation_id}"), json!({ "set": set_id, "outcome": view.outcome }))
                .await;
            if let Some(ModelOutcome::Suggest { saving_per_run, informative, .. }) = view.outcome {
                self.suggest_model(automation_id, set_id, saving_per_run, informative).await;
            }
        }
        let _ = self.inner.store.update_eval_set(set_id, status, results.clone(), model_cost(&results), stopped).await;
        self.inner.bus.publish("eval", Some(automation_id));
        self.evals_in_background();
    }
}

impl<S: crate::Scope> Engine<S> {
    async fn store_print(&self, set_id: &str) -> Option<String> {
        self.inner.store.get_eval_set(set_id).await.ok().map(|s| s.fingerprint)
    }

    fn not_run(&self, f: &EvalFile, why: &str) -> EvalResult {
        EvalResult {
            name: f.name.clone(),
            file_hash: f.hash.clone(),
            run_id: None,
            passed: false,
            checks: vec![],
            observed: Default::default(),
            problem: Some(format!("not run: {why}")),
            control: None,
            verdict: None,
            repeat: None,
        }
    }

    /// One arm as recorded: its run's stop, status and tripwires, never its words.
    async fn arm(&self, r: &EvalResult) -> Option<(Arm, ArmView)> {
        let id = r.run_id.clone()?;
        let run: Option<Run> = self.inner.store.get_run(&id).await.ok();
        let finished = run.as_ref().is_some_and(|run| {
            run.stop.is_none() && matches!(run.status, RunStatus::Succeeded | RunStatus::Failed) && r.observed.tripped.is_empty()
        });
        let resolved =
            first_lines(&self.inner.layout.run_dir(&id).join(crate::workspace::TRANSCRIPT_FILE)).and_then(|t| resolved_model(&t));
        // The arm ran on the model it asked for: `None` asked for the file's (opus).
        let family = run.as_ref().and_then(|run| run.model.clone()).unwrap_or_else(|| FROM.into());
        let on_model = resolved.as_deref().is_some_and(|m| m.contains(family.as_str()));
        let cost = run.as_ref().and_then(|run| run.cost_usd);
        Some((
            Arm { passed: r.passed, finished, cost_usd: cost, on_model },
            ArmView { run_id: id, passed: r.passed, finished, cost_usd: cost, resolved },
        ))
    }

    /// A check with each eval's arms and, once it ended, what it shows.
    pub async fn model_check_view(&self, set: EvalSet) -> ModelCheckView {
        let mut evals = Vec::new();
        let mut judged = Vec::new();
        for r in &set.results {
            let control = match r.control.as_deref() {
                Some(c) => self.arm(c).await,
                None => None,
            };
            let candidate = self.arm(r).await;
            let repeat = match r.repeat.as_deref() {
                Some(x) => self.arm(x).await,
                None => None,
            };
            judged.push(ModelEval {
                name: r.name.clone(),
                control: control.as_ref().map(|a| a.0.clone()),
                candidate: candidate.as_ref().map(|a| a.0.clone()),
                repeat: repeat.as_ref().map(|a| a.0.clone()),
            });
            evals.push(ModelEvalView {
                name: r.name.clone(),
                checks: r.control.as_deref().unwrap_or(r).checks.iter().map(|c| c.what.clone()).collect(),
                control: control.map(|a| a.1),
                candidate: candidate.map(|a| a.1),
                repeat: repeat.map(|a| a.1),
                problem: r.problem.clone(),
            });
        }
        let outcome = match set.status {
            SetStatus::Running => None,
            SetStatus::Done => Some(judge_model(&judged)),
            _ => Some(ModelOutcome::Inconclusive { why: set.error.clone().unwrap_or_else(|| "the check did not finish".into()) }),
        };
        let total =
            if set.status == SetStatus::Running { self.model_files(&set.automation_id).len().max(evals.len()) } else { evals.len() };
        ModelCheckView { set, total, evals, outcome }
    }

    /// How an applied model change did since.
    pub(crate) async fn model_measure(&self, s: &Suggestion) -> Option<ModelMeasure> {
        use hangar_core::analyse::{self as an, Rate, SignalKind};
        let at = s.decided_at?;
        let decisions = self.inner.store.decisions(&format!("automation:{}", s.automation_id)).await.ok()?;
        let rate = |xs: &[&(hangar_core::analyse::Signal, chrono::DateTime<Utc>)]| Rate {
            as_written: xs.iter().filter(|(x, _)| x.kind == SignalKind::DraftAsWritten).count(),
            of: xs.len(),
        };
        let before: Vec<_> = decisions.iter().filter(|(_, w)| *w < at).collect();
        let before = rate(&before[before.len().saturating_sub(an::MEASURE_WINDOW)..]);
        let after = rate(&decisions.iter().filter(|(_, w)| *w >= at).take(an::MEASURE_WINDOW).collect::<Vec<_>>());
        let outcome = an::judge(before, after, self.now() - at > chrono::Duration::days(an::MEASURE_DAYS));
        let f = hangar_store::RunFilter { automation_id: Some(s.automation_id.clone()), limit: Some(500), ..Default::default() };
        let runs = self.inner.store.list_runs(f).await.ok()?;
        let month = at - chrono::Duration::days(30);
        let costs = |keep: &dyn Fn(&Run) -> bool| runs.iter().filter(|r| keep(r)).filter_map(|r| r.cost_usd).collect::<Vec<f64>>();
        Some(ModelMeasure {
            approvals: an::Measure { before, after, outcome },
            runs: runs.iter().filter(|r| r.created_at >= at).count(),
            cost_before: average(&costs(&|r| r.created_at < at && r.created_at >= month)),
            cost_after: average(&costs(&|r| r.created_at >= at)),
        })
    }

    /// After a decision: tell the owner, once, when a model change made
    /// drafts clearly worse (Undo stays theirs; nothing is changed).
    pub async fn check_model_measures(&self, automation_id: &str) {
        let Ok(applied) = self.inner.store.suggestions(Some(automation_id), &[SuggestionStatus::Applied]).await else { return };
        for s in applied.iter().filter(|s| s.facet == EXECUTOR_MODEL.id) {
            let Some(m) = self.model_measure(s).await else { continue };
            if m.approvals.outcome != hangar_core::analyse::Outcome::Worse {
                continue;
            }
            let subject = format!("suggestion:{}", s.id);
            if !self.claim_once(&subject, "model.worse").await {
                continue;
            }
            self.audit("hangar", "model.worse", subject, json!({ "from": s.from, "to": s.to, "measure": m.approvals })).await;
            let name = self.registry().automations.get(automation_id).map_or_else(|| automation_id.to_string(), |a| a.spec.name.clone());
            self.alert(Alert::new(AlertKind::Learning, Rules::low()).of(automation_id).at(format!("automations/{automation_id}")), 
                &format!("{name} drafts got worse on {}", s.to),
                &format!(
                    "{} of the last {} drafts were approved as written on {}, {} of {} before. Undo it from the Learning card if you agree.",
                    m.approvals.after.as_written, m.approvals.after.of, s.to, m.approvals.before.as_written, m.approvals.before.of
                ),
            );
            self.inner.bus.publish("suggestion", Some(&s.id));
        }
    }

    /// Store the suggestion a clean check earned.
    async fn suggest_model(&self, automation_id: &str, set_id: &str, saving_per_run: f64, informative: usize) {
        let s = Suggestion {
            id: new_id(),
            automation_id: automation_id.to_string(),
            facet: EXECUTOR_MODEL.id.into(),
            from: FROM.into(),
            to: TO.into(),
            runs: u32::try_from(informative).unwrap_or(u32::MAX),
            evidence: vec![set_id.to_string()],
            days: 0,
            cost_usd: Some(saving_per_run),
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: self.now(),
            decided_at: None,
        };
        // Never silently: a check that earned a suggestion and lost it is said where the owner can find out why.
        let why = match self.inner.store.add_suggestion(s.clone()).await {
            Ok(true) => None,
            Ok(false) => Some("one is already open for it, or it was decided before".to_string()),
            Err(e) => Some(format!("it could not be stored ({e})")),
        };
        if let Some(why) = why {
            tracing::warn!("no suggestion made for {automation_id} after its model check {set_id}: {why}");
            self.audit(
                "hangar",
                "suggestion.not_made",
                format!("automation:{automation_id}"),
                json!({ "facet": s.facet, "set": set_id, "why": why }),
            )
            .await;
            return;
        }
        let name = self.registry().automations.get(automation_id).map_or_else(|| automation_id.to_string(), |a| a.spec.name.clone());
        self.audit(
            "hangar",
            "suggestion.made",
            format!("suggestion:{}", s.id),
            json!({ "automation": automation_id, "facet": s.facet, "from": FROM, "to": TO, "set": set_id }),
        )
        .await;
        self.alert(
            Alert::new(AlertKind::Learning, Rules::learning_suggestion(&s.id)).of(automation_id).at(format!("inbox/{}", s.id)),
            &format!("Use sonnet for {name}?"),
            &format!("No difference found in {informative} of its evals, about ${saving_per_run:.2} less a run. Decide in the Inbox."),
        );
        self.inner.bus.publish("suggestion", Some(&s.id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_resolved_model_comes_from_the_init_event() {
        let t = "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"claude-sonnet-5-5\"}\n{\"type\":\"result\"}";
        assert_eq!(resolved_model(t).as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(resolved_model("not json\n{}"), None);
        assert!(sonnet_takes(None) && sonnet_takes(Some("max")) && !sonnet_takes(Some("turbo")));
    }
}
