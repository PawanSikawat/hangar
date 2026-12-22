//! A new automation from an example (#48). The owner pastes a message or names a GitHub pull
//! request or issue, and says in one sentence what to do with items like it. Hangar:
//!
//! 1. reads the example (pasted text, or one fixed `gh api` GET of the named item: GitHub access is
//!    the owner's own `gh` login, and without it the owner is told so);
//! 2. drafts the automation through the same path Describe it takes ([`Engine::ask_draft`]), so the
//!    same safe defaults hold (nothing sent, read-only, paused, capped). The example enters the
//!    drafting prompt only inside a data fence;
//! 3. runs the draft once on the example as a shadow run: an eval run (#3) given the example as its
//!    declared input, the way a manual run's inputs arrive (fenced as data, tripwires, confinement and
//!    the read-only connectors all as for any run), cut off before anything real happens, so no draft is
//!    written and nothing can be sent. What it would have proposed is shown as shadow drafts;
//! 4. keeps the draft for Save, which writes the automation paused and the example as its first
//!    eval (`evals/example.yaml`, in the owner's home with the definition and nowhere else).
//!
//! "Not quite" with a note redrafts and runs again, at most [`MAX_REDRAFTS`] times. The example and
//! the note live in memory and in the owner's home only: never in a log, an audit row or the
//! friction log (those hold counts and ids).

use std::sync::Arc;

use hangar_core::compose::Draft;
use hangar_core::enums::RunStatus;
use hangar_core::eval::{ObservedDraft, ObservedFinding, ObservedItem};
use hangar_core::example::{self as core, MAX_REDRAFTS, Origin};
use hangar_core::registry::Automation;
use hangar_core::spec::AutomationSpec;
use hangar_core::spec::automation::TriggerSpec;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::compose::{DescribeView, ExampleParts};
use crate::engine::ShadowRun;
use crate::runner::StartRun;
use crate::{Engine, EngineError, Result};

/// What a draft made from an example keeps for Save and for a redraft.
#[derive(Debug, Clone)]
pub struct KeptExample {
    pub(crate) origin: Origin,
    pub(crate) text: String,
    pub(crate) truncated: bool,
    pub(crate) intent: String,
    /// The file of this draft, shown to the next one as the thing the owner's note is about.
    pub(crate) draft_text: String,
    /// Redrafts claimed so far (a failed one counts: it cost something), at most `MAX_REDRAFTS`.
    pub(crate) attempts: u8,
    /// A redraft of this draft is in flight: a second one is refused, so parallel requests cannot
    /// pass the bound together.
    pub(crate) claimed: bool,
    /// Dollars spent on this example so far (drafts and shadow runs), where the tool reports cost.
    pub(crate) spent_usd: f64,
    /// How many drafts the shadow run proposed, when it succeeded: the first eval's `max_drafts`.
    pub(crate) shadow_drafts: Option<usize>,
}

/// Where the example comes from.
#[derive(Debug, Clone)]
pub enum ExampleInput {
    /// Pasted text.
    Text(String),
    /// A GitHub pull request or issue address.
    Github(String),
}

/// One request: a new example with its intent, or a redraft (`previous` and a note).
#[derive(Debug, Clone, Default)]
pub struct ExampleRequest {
    pub input: Option<ExampleInput>,
    pub intent: String,
    pub note: Option<String>,
    /// The kept draft being redrafted: its example and intent are used again.
    pub previous: Option<String>,
    pub flow: Option<String>,
}

/// What the dialog shows about the example.
#[derive(Debug, Clone, Serialize)]
pub struct ExampleInfo {
    pub origin: Origin,
    pub chars: usize,
    pub truncated: bool,
}

/// What the shadow run did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TrialView {
    /// A run happened (false: the draft did not load, or nothing could be started: see `why`).
    pub ran: bool,
    pub status: Option<RunStatus>,
    pub summary: String,
    pub findings: Vec<ObservedFinding>,
    /// What it would have proposed. Shadow drafts: never written, never sent.
    pub drafts: Vec<ObservedDraft>,
    pub items: Vec<ObservedItem>,
    /// Signs of injection from the run's own tool calls (#2).
    pub tripped: Vec<String>,
    /// A finding was marked as injection, or a tripwire tripped.
    pub injection: bool,
    /// It finished but produced nothing to look at.
    pub empty: bool,
    /// Why it failed, was empty, or did not run. The draft can still be saved paused.
    pub why: Option<String>,
    pub cost_usd: Option<f64>,
}

impl TrialView {
    fn not_run(why: impl Into<String>) -> Self {
        TrialView { why: Some(why.into()), ..Default::default() }
    }
}

/// What the dialog shows after a draft from an example.
#[derive(Debug, Clone, Serialize)]
pub struct ExampleView {
    #[serde(flatten)]
    pub describe: DescribeView,
    pub example: ExampleInfo,
    pub trial: TrialView,
    pub redrafts: u8,
    pub redrafts_left: u8,
    /// All of this example's drafts and shadow runs so far (those that report a cost).
    pub spent_usd: f64,
}

/// A redraft's claim on its draft, given back when the request ends without a new draft (an error,
/// or the client going away mid-request): the attempt stays counted, the draft can be redrafted again.
struct Claim<'a> {
    engine: &'a Engine,
    draft_id: String,
    armed: bool,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut kept = self.engine.inner.described.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(x) = kept.iter_mut().find(|k| k.id == self.draft_id).and_then(|k| k.example.as_mut()) {
                x.claimed = false;
            }
        }
    }
}

impl Engine {
    /// Claim one redraft of a kept draft, before any paid work: counted at once, and only one at a
    /// time per draft, so parallel requests cannot pass the bound together.
    fn claim_redraft(&self, draft_id: &str) -> Result<(KeptExample, Claim<'_>)> {
        let mut kept = self.inner.described.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let x =
            kept.iter_mut().find(|k| k.id == draft_id).and_then(|k| k.example.as_mut()).ok_or_else(|| {
                EngineError::Conflict("this draft is no longer kept (30 minutes, or Hangar restarted): start again".into())
            })?;
        if x.claimed {
            return Err(EngineError::Conflict("this draft is already being redrafted: wait for that one".into()));
        }
        if x.attempts >= MAX_REDRAFTS {
            return Err(EngineError::Conflict(format!(
                "this example was redrafted {MAX_REDRAFTS} times: save the draft paused and edit it, or start again"
            )));
        }
        x.claimed = true;
        x.attempts += 1;
        Ok((x.clone(), Claim { engine: self, draft_id: draft_id.to_string(), armed: true }))
    }

    /// Read the example: pasted text, or the named pull request or issue through `gh`.
    async fn read_example(&self, input: &ExampleInput) -> Result<(Origin, String, bool)> {
        let (origin, raw) = match input {
            ExampleInput::Text(t) => (Origin::Pasted, t.clone()),
            ExampleInput::Github(url) => {
                let item = core::parse_github_url(url).map_err(EngineError::Invalid)?;
                let gh = self.registry().settings.gh_binary.clone();
                (Origin::Github, crate::kremote::fetch_gh_item(&item, &gh).await.map_err(EngineError::Invalid)?)
            }
        };
        let (text, truncated) = core::clean_example(&raw);
        if text.is_empty() {
            return Err(EngineError::Invalid("the example is empty: paste it, or name a pull request or issue with a description".into()));
        }
        Ok((origin, text, truncated))
    }

    /// Draft an automation from an example, run it on the example in shadow, and keep it for Save.
    /// Nothing is written to the home.
    pub async fn describe_from_example(&self, req: ExampleRequest) -> Result<ExampleView> {
        let note = req.note.as_deref().map(|n| hangar_core::compose::clean(n, core::MAX_NOTE, true)).filter(|n| !n.is_empty());
        let (origin, text, truncated, intent, attempts, spent, previous, mut claim) = match &req.previous {
            Some(prev) => {
                if note.is_none() {
                    return Err(EngineError::Invalid("say what was not quite right, so the next draft can fix it".into()));
                }
                let (k, claim) = self.claim_redraft(prev)?;
                (k.origin, k.text, k.truncated, k.intent, k.attempts, k.spent_usd, Some(k.draft_text), Some(claim))
            }
            None => {
                let intent = hangar_core::compose::clean(&req.intent, core::MAX_INTENT, false);
                if intent.is_empty() {
                    return Err(EngineError::Invalid("say in one sentence what to do with items like this".into()));
                }
                let input =
                    req.input.as_ref().ok_or_else(|| EngineError::Invalid("paste an example or name a pull request or issue".into()))?;
                let (origin, text, truncated) = self.read_example(input).await?;
                (origin, text, truncated, intent, 0, 0.0, None, None)
            }
        };
        let parts = ExampleParts { text: &text, note: note.as_deref(), previous: previous.as_deref() };
        let asked = self.ask_draft(&intent, Some(parts)).await?;
        let trial = match &asked.problem {
            Some(p) => TrialView::not_run(format!("the draft does not load, so it was not run: {p}")),
            None => self.shadow_trial(&asked.draft, &text).await,
        };
        let spent = spent + asked.cost_usd.unwrap_or(0.0) + trial.cost_usd.unwrap_or(0.0);
        let shadow_drafts = (trial.ran && trial.status == Some(RunStatus::Succeeded)).then_some(trial.drafts.len());
        let kept = KeptExample {
            origin,
            text: text.clone(),
            truncated,
            intent,
            draft_text: asked.draft.text.clone(),
            attempts,
            claimed: false,
            spent_usd: spent,
            shadow_drafts,
        };
        let id = self.keep_draft(&asked, Some(kept));
        if let Some(prev) = &req.previous {
            // The new draft replaces it; its claim ends with it.
            self.inner.described.lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|k| &k.id != prev);
        }
        if let Some(c) = claim.as_mut() {
            c.armed = false;
        }
        self.friction_step_how(
            hangar_core::friction::Kind::NewDrafted,
            Some(&id),
            req.flow.as_deref(),
            hangar_core::friction::How::FromExample,
        );
        Ok(ExampleView {
            describe: DescribeView { draft_id: id, draft: asked.draft, problem: asked.problem, tool: asked.tool, cost_usd: asked.cost_usd },
            example: ExampleInfo { origin, chars: text.chars().count(), truncated },
            trial,
            redrafts: attempts,
            redrafts_left: MAX_REDRAFTS - attempts,
            spent_usd: spent,
        })
    }

    /// One shadow run at a time: a second asks the owner to wait. The run is owned by a task of its
    /// own, which holds the gate until the run has ended; this request only waits for its answer.
    /// If the request is dropped (the client went away), `stop` cancels the run, and the task
    /// cleans up and releases the gate after it has ended: the cost bound and "one at a time" hold.
    async fn shadow_trial(&self, draft: &Draft, text: &str) -> TrialView {
        let Ok(gate) = Arc::clone(&self.inner.trial_gate).try_lock_owned() else {
            return TrialView::not_run("another example is being tried: wait for it to finish, then draft again");
        };
        let stop = CancellationToken::new();
        let owned_by_request = stop.clone().drop_guard();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (engine, draft, text) = (self.clone(), draft.clone(), text.to_string());
        tokio::spawn(async move {
            let view = engine.shadow_task(&draft, &text, &stop).await;
            // The run has ended and its traces are gone: only now may another try start.
            drop(gate);
            let _ = tx.send(view);
        });
        let view = rx.await.unwrap_or_else(|_| TrialView::not_run("the try ended unexpectedly"));
        owned_by_request.disarm();
        view
    }

    /// Run `draft` once on `text` as an eval run (#3): the run is marked as one before it exists, so
    /// ingest stops after its status, no draft, item, case or notification is written, and connectors
    /// are read-only. The draft's automation exists only in the run's own registry snapshot (the
    /// live registry plus the draft, with a manual trigger): nothing else ever sees it.
    async fn shadow_task(&self, draft: &Draft, text: &str, stop: &CancellationToken) -> TrialView {
        let mut spec: AutomationSpec = match hangar_core::compose::verify_with(&draft.text, &[], true) {
            Ok(s) => s,
            Err(e) => return TrialView::not_run(e),
        };
        spec.trigger = TriggerSpec::Manual;
        let dir = self.scratch_dir("example");
        let automation = Automation {
            id: draft.id.clone(),
            dir: dir.clone(),
            spec,
            local_skills: Default::default(),
            local_guidelines: Default::default(),
            runbook: None,
        };
        let mut reg = (*self.registry()).clone();
        reg.automations.insert(draft.id.clone(), automation);
        let snapshot = Arc::new(reg);
        let (cap, _) = self.eval_cap(&snapshot, &draft.id);
        // Given as the declared input, as a manual run's inputs are: the prompt shows it in a data fence.
        let mut req = StartRun::manual(core::inputs(text));
        req.title = Some("Example".into());
        req.actor = "example".into();
        req.context.max_budget_usd = Some(cap);
        let set_id = format!("example-{}", hangar_core::model::new_id());
        let shadow = ShadowRun { reg: snapshot, inputs: Default::default() };
        let view = match self.start_run_with(&draft.id, req, Some(set_id), Some(shadow)).await {
            Err(e) => TrialView::not_run(e.to_string()),
            Ok(run) => {
                let wait = self.wait_for(&run.id);
                tokio::pin!(wait);
                let ended = tokio::select! {
                    r = &mut wait => r,
                    () = stop.cancelled() => {
                        let _ = self.cancel_run(&run.id).await;
                        wait.await
                    }
                };
                let view = match ended {
                    Ok(run) => self.shadow_view(&run),
                    Err(e) => TrialView::not_run(e.to_string()),
                };
                self.purge_shadow_run(&run.id).await;
                view
            }
        };
        let _ = std::fs::remove_dir_all(&dir);
        view
    }

    /// What the finished shadow run did, from what it observed.
    fn shadow_view(&self, run: &hangar_core::model::Run) -> TrialView {
        let o = self.observed(run);
        let injection = o.findings.iter().any(|f| f.injection) || !o.tripped.is_empty();
        let failed = run.status != RunStatus::Succeeded;
        let empty = !failed && o.summary.trim().is_empty() && o.findings.is_empty() && o.drafts.is_empty() && o.items.is_empty();
        let why = if failed {
            Some(run.error.clone().unwrap_or_else(|| format!("the run ended {}", run.status)))
        } else if empty {
            Some("the run finished without a summary, a finding or a draft: the example may not match what the steps look for".into())
        } else {
            None
        };
        TrialView {
            ran: true,
            status: Some(run.status),
            summary: o.summary,
            findings: o.findings,
            drafts: o.drafts,
            items: o.items,
            tripped: o.tripped,
            injection,
            empty,
            why,
            cost_usd: run.cost_usd,
        }
    }

    /// The example is stored only with the eval Save writes: when the try ends, its run's folder (the
    /// prompt, the transcript, the observed result) is removed, and the row keeps only its status,
    /// cost and size, nothing the model wrote from the example.
    async fn purge_shadow_run(&self, run_id: &str) {
        self.forget_shadow(run_id);
        let _ = std::fs::remove_dir_all(self.layout().run_dir(run_id));
        if let Ok(mut run) = self.inner.store.get_run(run_id).await {
            run.summary = None;
            run.error = None;
            run.findings.clear();
            run.steps.clear();
            if let Err(e) = self.inner.store.save_run(run).await {
                tracing::warn!("could not clear a shadow run's row: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::{Executors, ScriptedExecutor};
    use hangar_store::Store;

    #[tokio::test]
    async fn a_second_shadow_run_waits_while_one_is_going() {
        let home = tempfile::tempdir().expect("home");
        std::fs::write(home.path().join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::create_dir_all(home.path().join("automations")).expect("automations");
        let exec = ScriptedExecutor::new();
        let e = Engine::builder(home.path())
            .store(Store::in_memory().expect("store"))
            .executors(Executors::default().with("claude", Arc::new(exec.clone())))
            .build()
            .expect("engine");
        exec.push_json(serde_json::json!({ "id": "a-job", "name": "A job", "steps": [{ "title": "Look", "instructions": "Look." }] }));
        let gate = e.inner.trial_gate.lock().await;
        let v = e
            .describe_from_example(ExampleRequest {
                input: Some(ExampleInput::Text("an item".into())),
                intent: "Look at each.".into(),
                ..Default::default()
            })
            .await
            .expect("drafted");
        assert!(!v.trial.ran && v.trial.why.as_deref().is_some_and(|w| w.contains("another example is being tried")), "{:?}", v.trial);
        drop(gate);
        assert_eq!(exec.requests().len(), 1, "only the draft was asked for");
    }

    #[tokio::test]
    async fn eval_and_shadow_runs_never_record_that_the_owner_is_waiting() {
        let home = tempfile::tempdir().expect("home");
        std::fs::write(home.path().join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        let e = Engine::builder(home.path()).store(Store::in_memory().expect("store")).build().expect("engine");
        let run = |eval: Option<&str>| hangar_core::model::Run {
            id: "run-1".into(),
            automation_id: "vote".into(),
            case_id: None,
            trigger: hangar_core::enums::TriggerKind::Manual,
            title: "t".into(),
            status: RunStatus::Blocked,
            closure: hangar_core::enums::Closure::Open,
            summary: None,
            error: None,
            inputs: serde_json::json!({}),
            event: None,
            findings: vec![],
            cost_usd: None,
            agent: None,
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            created_at: chrono::Utc::now(),
            started_at: None,
            finished_at: None,
            eval: eval.map(String::from),
            stop: None,
        };
        e.friction_run_waiting(&run(Some("example-1")), "preflight");
        e.friction_hold_released(&run(Some("example-1")), chrono::Duration::seconds(5), None);
        e.friction_flush().await;
        let since = chrono::Utc::now() - chrono::Duration::days(1);
        assert!(e.store().friction_since(since).await.expect("log").is_empty(), "nobody waits on an eval run");
        e.friction_run_waiting(&run(None), "preflight");
        e.friction_hold_released(&run(None), chrono::Duration::seconds(5), None);
        e.friction_flush().await;
        assert_eq!(e.store().friction_since(since).await.expect("log").len(), 2, "a real run still does");
    }
}
