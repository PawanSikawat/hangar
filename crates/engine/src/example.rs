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
    /// Not tried because another try held the gate (#47 waits and tries again; it is not a result).
    #[serde(default)]
    pub busy: bool,
    /// What the run produced, as an eval judges it (#83 judges the evals of a proposed change on it). Never sent to the page.
    #[serde(skip)]
    pub observed: hangar_core::eval::Observed,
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

/// What a shadow try runs: a verified definition, the request that starts it, and what to say when
/// another try holds the gate. Built by the caller, after the definition passed its own checks.
pub(crate) struct ShadowDef {
    pub id: String,
    pub spec: AutomationSpec,
    /// The name of its scratch folder.
    pub scratch: &'static str,
    pub req: StartRun,
    pub busy: &'static str,
    /// The automation to try as it is (a proposed change, #83), with its folder and its own skills and guidelines; without
    /// one the try builds a bare automation from `spec`.
    pub automation: Option<Automation>,
}

/// A run of the shadow try of an example (#48): decided by its kind (#64), never by its set's name.
pub(crate) fn is_shadow(run: &hangar_core::model::Run) -> bool {
    run.kind == hangar_core::model::RunKind::Shadow
}

/// What a shadow run's row keeps: its status and cost, nothing the model wrote from the example.
fn clear_text(run: &mut hangar_core::model::Run) {
    run.summary = None;
    run.error = None;
    run.findings.clear();
    run.steps.clear();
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
}

impl<S: crate::Scope> Engine<S> {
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
}

impl Engine {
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

    /// Try a draft made from an example: it is verified as a described draft, then tried on the example.
    async fn shadow_trial(&self, draft: &Draft, text: &str) -> TrialView {
        let spec = match hangar_core::compose::verify_with(&draft.text, &[], true) {
            Ok(s) => s,
            Err(e) => return TrialView::not_run(e),
        };
        let mut req = StartRun::manual(core::inputs(text));
        req.title = Some("Example".into());
        req.actor = "example".into();
        self.shadow_trial_of(ShadowDef {
            id: draft.id.clone(),
            spec,
            scratch: "example",
            req,
            busy: "another example is being tried: wait for it to finish, then draft again",
            automation: None,
        })
        .await
    }

    /// One shadow run at a time: a second asks the owner to wait. The run is owned by a task of its
    /// own, which holds the gate until the run has ended; this request only waits for its answer.
    /// If the request is dropped (the client went away), `stop` cancels the run, and the task
    /// cleans up and releases the gate after it has ended: the cost bound and "one at a time" hold.
    ///
    /// The one way anything is tried before it is switched on (#48, #47): an example's draft and a
    /// first-run starter both come through here, so both get the private registry snapshot, the gate,
    /// the drop guard and the purge.
    pub(crate) async fn shadow_trial_of(&self, def: ShadowDef) -> TrialView {
        let Ok(gate) = Arc::clone(&self.inner.trial_gate).try_lock_owned() else {
            return TrialView { busy: true, ..TrialView::not_run(def.busy) };
        };
        let stop = CancellationToken::new();
        let owned_by_request = stop.clone().drop_guard();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let engine = self.clone();
        tokio::spawn(async move {
            let view = engine.shadow_task(def, &stop).await;
            // The run has ended and its traces are gone: only now may another try start.
            drop(gate);
            let _ = tx.send(view);
        });
        let view = rx.await.unwrap_or_else(|_| TrialView::not_run("the try ended unexpectedly"));
        owned_by_request.disarm();
        view
    }

    /// Run `def` once as an eval run (#3): the run is marked as one before it exists, so
    /// ingest stops after its status, no draft, item, case or notification is written, and connectors
    /// are read-only. The automation exists only in the run's own registry snapshot (the
    /// live registry plus the definition, with a manual trigger): nothing else ever sees it.
    async fn shadow_task(&self, def: ShadowDef, stop: &CancellationToken) -> TrialView {
        let ShadowDef { id, mut spec, scratch, req, automation, .. } = def;
        spec.trigger = TriggerSpec::Manual;
        let dir = self.scratch_dir(scratch);
        let automation = match automation {
            Some(mut a) => {
                a.spec.trigger = TriggerSpec::Manual;
                a
            }
            None => Automation {
                id: id.clone(),
                dir: dir.clone(),
                spec,
                local_skills: Default::default(),
                local_guidelines: Default::default(),
                runbook: None,
            },
        };
        let mut reg = (*self.registry()).clone();
        reg.automations.insert(id.clone(), automation);
        let snapshot = Arc::new(reg);
        let (cap, _) = self.eval_cap(&snapshot, &id);
        let mut req = req;
        req.context.max_budget_usd = Some(cap);
        let set_id = format!("{}{}", core::SHADOW_SET_PREFIX, hangar_core::model::new_id());
        let shadow = ShadowRun { reg: snapshot, inputs: Default::default() };
        let view = match self.start_run_as(&id, req, crate::runner::NewRun::Shadow { set: set_id, run: shadow }).await {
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
}

impl<S: crate::Scope> Engine<S> {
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
            observed: o.clone(),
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
            busy: false,
        }
    }

    /// The example is stored only with the eval Save writes: when the try ends, its run's folder (the
    /// prompt, the transcript, the observed result) is removed, and the row keeps only its status,
    /// cost and size, nothing the model wrote from the example.
    pub(crate) async fn purge_shadow_run(&self, run_id: &str) {
        self.forget_shadow(run_id);
        // A failure is logged: the startup sweep is the backstop.
        if let Err(e) = self.purge_shadow_files(run_id).await {
            tracing::warn!("shadow run {run_id}'s folders are still there: {e}");
        }
        if let Ok(mut run) = self.inner.store.get_run(run_id).await {
            clear_text(&mut run);
            if let Err(e) = self.inner.store.save_run(run).await {
                tracing::warn!("could not clear a shadow run's row: {e}");
            }
        }
    }

    /// Remove a shadow run's folders: its record (`runs/<id>`: prompt, transcript, result,
    /// workspace) and its working folder, if it never moved. A run may have made a folder of its
    /// workspace unreadable: the owner's access is given back (never through a link) and removal is
    /// tried again, as for an old workspace (`disk.rs`). A failure is logged, never silent.
    pub(crate) async fn purge_shadow_files(&self, run_id: &str) -> std::io::Result<()> {
        // Whatever the run left running goes first: it could write into the folders again.
        self.stop_survivors(run_id, None).await?;
        let dirs = [self.layout().run_dir(run_id), self.layout().live_dir(run_id)];
        tokio::task::spawn_blocking(move || {
            let mut first: Option<std::io::Error> = None;
            for d in dirs {
                if !d.exists() && d.symlink_metadata().is_err() {
                    continue;
                }
                let gone = std::fs::remove_dir_all(&d)
                    .or_else(|_| hangar_confine::tree::unlock_tree(&d).and_then(|()| std::fs::remove_dir_all(&d)));
                if let Err(e) = gone {
                    first.get_or_insert(std::io::Error::new(e.kind(), format!("could not remove {}: {e}", d.display())));
                }
            }
            first.map_or(Ok(()), Err)
        })
        .await
        .unwrap_or_else(|e| Err(std::io::Error::other(e)))
    }

    /// What a stop in the middle of a try left (a crash, a kill): the folders of every shadow run and
    /// the text its row may hold. Run at startup, before anything settles `live/`.
    pub(crate) async fn sweep_example_runs(&self) -> usize {
        let filter = hangar_store::RunFilter { include_evals: true, uncapped: true, ..Default::default() };
        let mut swept = 0;
        for mut run in self.inner.store.list_runs(filter).await.unwrap_or_default() {
            if !is_shadow(&run) {
                continue;
            }
            if let Err(e) = self.purge_shadow_files(&run.id).await {
                tracing::warn!("shadow run {}'s folders are still there: {e}", run.id);
            }
            clear_text(&mut run);
            if let Err(e) = self.inner.store.save_run(run).await {
                tracing::warn!("could not clear a shadow run's row: {e}");
            }
            swept += 1;
        }
        swept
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
        let run = |kind: hangar_core::model::RunKind, eval: Option<&str>| hangar_core::model::Run {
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
            kind,
            eval: eval.map(String::from),
            stop: None,
        };
        use hangar_core::model::RunKind;
        // Decided by kind (#64): a shadow or trial run is skipped whatever its set is called, with or without one.
        for r in [
            run(RunKind::Shadow, Some("example-1")),
            run(RunKind::Shadow, Some("plain-set")),
            run(RunKind::Trial, None),
            run(RunKind::Eval, Some("s")),
        ] {
            e.friction_run_waiting(&r, "preflight");
            e.friction_hold_released(&r, chrono::Duration::seconds(5), None);
        }
        e.friction_flush().await;
        let since = chrono::Utc::now() - chrono::Duration::days(1);
        assert!(e.store().friction_since(since).await.expect("log").is_empty(), "nobody waits on an eval run");
        // A real run still does, even one carrying a set that looks like a shadow run's.
        for r in [run(RunKind::Real, None), run(RunKind::Real, Some("example-1"))] {
            e.friction_run_waiting(&r, "preflight");
            e.friction_hold_released(&r, chrono::Duration::seconds(5), None);
        }
        e.friction_flush().await;
        assert_eq!(e.store().friction_since(since).await.expect("log").len(), 4, "a real run still does");
    }

    fn engine_in(home: &std::path::Path) -> Engine {
        std::fs::write(home.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::create_dir_all(home.join("automations")).expect("automations");
        Engine::builder(home).store(Store::in_memory().expect("store")).build().expect("engine")
    }

    fn shadow_row(id: &str) -> hangar_core::model::Run {
        hangar_core::model::Run {
            id: id.into(),
            automation_id: "job".into(),
            case_id: None,
            trigger: hangar_core::enums::TriggerKind::Manual,
            title: "Example".into(),
            status: RunStatus::Running,
            closure: hangar_core::enums::Closure::Open,
            summary: Some(hangar_core::outside::Outside::new("SECRET-EXAMPLE summary".to_string())),
            error: Some("SECRET-EXAMPLE error".into()),
            inputs: serde_json::json!({ "example": "(not kept: 7 characters, sha256 abc)" }),
            event: None,
            findings: vec![],
            cost_usd: None,
            agent: Some(hangar_core::enums::Agent::Claude),
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            created_at: chrono::Utc::now(),
            started_at: None,
            finished_at: None,
            kind: hangar_core::model::RunKind::Shadow,
            eval: Some(format!("{}x", core::SHADOW_SET_PREFIX)),
            stop: None,
        }
    }

    fn write_file(p: &std::path::Path, text: &str) {
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn files_containing(root: &std::path::Path, needle: &str) -> Vec<std::path::PathBuf> {
        let mut found = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let path = e.path();
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    stack.push(path);
                } else if std::fs::read_to_string(&path).is_ok_and(|t| t.contains(needle)) {
                    found.push(path);
                }
            }
        }
        found
    }

    #[tokio::test]
    async fn a_locked_subfolder_does_not_keep_a_shadow_runs_folder() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let locked = home.path().join("runs/r1/workspace/locked");
        write_file(&locked.join("example.txt"), "SECRET-EXAMPLE");
        write_file(&home.path().join("runs/r1/prompt.md"), "SECRET-EXAMPLE");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("lock");
        e.purge_shadow_files("r1").await.expect("purged");
        assert!(!home.path().join("runs/r1").exists(), "removed after the owner's access was given back");
    }

    #[tokio::test]
    async fn a_crash_in_the_middle_of_a_try_leaves_no_example_text_after_recover() {
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        e.inner.store.save_run(shadow_row("r2")).await.expect("row");
        write_file(&home.path().join("runs/r2/prompt.md"), "the item: SECRET-EXAMPLE");
        write_file(&home.path().join("runs/r2/transcript.jsonl"), "SECRET-EXAMPLE");
        write_file(&e.layout().live_dir_in(0, "r2").join("notes.txt"), "SECRET-EXAMPLE");
        // A real run's folder next to it is not touched.
        let mut real = shadow_row("r3");
        real.eval = None;
        real.kind = hangar_core::model::RunKind::Real;
        e.inner.store.save_run(real).await.expect("row");
        write_file(&home.path().join("runs/r3/prompt.md"), "kept");
        e.recover().await.expect("recover");
        assert_eq!(files_containing(home.path(), "SECRET-EXAMPLE"), Vec::<std::path::PathBuf>::new(), "nothing of the example is left");
        assert!(!home.path().join("runs/r2").exists() && !e.layout().live_dir_in(0, "r2").exists());
        let row = e.inner.store.get_run("r2").await.expect("row stays, for its cost");
        assert!(row.summary.is_none() && row.error.as_deref().is_none_or(|e| !e.contains("SECRET-EXAMPLE")));
        assert!(home.path().join("runs/r3/prompt.md").exists(), "a real run keeps its record");
    }

    /// Cleanup decides by a run's kind (#64), never by its set's name: a shadow run whose set lacks the
    /// `example-` prefix is still swept, and a real run is never purged, whatever its set or its
    /// automation is called.
    #[tokio::test]
    async fn cleanup_follows_the_kind_and_not_the_name() {
        use hangar_core::model::RunKind;
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let mut odd = shadow_row("s1");
        odd.eval = Some("plain-set".into());
        // A real run that carries a set which looks like a shadow run's, and one of an automation named like an example.
        let mut lookalike = shadow_row("s2");
        lookalike.kind = RunKind::Real;
        lookalike.eval = Some(format!("{}y", core::SHADOW_SET_PREFIX));
        let mut named = shadow_row("s3");
        named.kind = RunKind::Real;
        named.eval = None;
        named.automation_id = "example-review".into();
        for r in [&odd, &lookalike, &named] {
            e.inner.store.save_run(r.clone()).await.expect("row");
            write_file(&home.path().join("runs").join(&r.id).join("prompt.md"), "the item: SECRET-EXAMPLE");
        }
        assert_eq!(e.sweep_example_runs().await, 1, "only the shadow run is swept");
        assert!(!home.path().join("runs/s1").exists(), "its folder is gone though its set has no prefix");
        assert!(
            home.path().join("runs/s2/prompt.md").exists() && home.path().join("runs/s3/prompt.md").exists(),
            "a real run is never purged"
        );
        let error_of = |id: &str| {
            let store = e.inner.store.clone();
            let id = id.to_string();
            async move { store.get_run(&id).await.expect("row").error }
        };
        assert!(error_of("s1").await.is_none(), "its text is cleared");
        assert!(error_of("s2").await.is_some() && error_of("s3").await.is_some(), "a real run keeps its text");
        // A late settle follows the kind the same way: the shadow run's folder is removed, a real run's moves into `runs/`.
        write_file(&e.layout().live_dir_in(0, "s4").join("work.txt"), "SECRET-EXAMPLE");
        let mut late = shadow_row("s4");
        late.eval = Some("plain-set".into());
        e.scope_of(&late).settle_late(&late).await.expect("late settle");
        assert!(!home.path().join("runs/s4").exists() && !e.layout().live_dir_in(0, "s4").exists());
        write_file(&e.layout().live_dir_in(0, "s5").join("work.txt"), "kept");
        let mut real = shadow_row("s5");
        real.kind = RunKind::Real;
        real.eval = Some(format!("{}z", core::SHADOW_SET_PREFIX));
        e.scope_of(&real).settle_late(&real).await.expect("late settle");
        assert!(home.path().join("runs/s5").exists(), "a real run is never purged");
    }

    /// A run's scope holds the registry the run started with (#64): a reload of the live definitions
    /// does not reach it, a shadow run's own snapshot is the one it gets, and it carries the run's kind and
    /// the executor resolved from that registry.
    #[tokio::test]
    async fn a_runs_scope_keeps_its_own_registry_through_a_reload() {
        use crate::Scope as _;
        use hangar_core::model::RunKind;
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        write_file(&home.path().join("automations/job/automation.yaml"), "name: Job\nlifecycle: single\n");
        e.reload();
        let mut run = shadow_row("c1");
        run.kind = RunKind::Real;
        run.eval = None;
        let scope = e.scope_of(&run);
        let before = scope.registry();
        assert!(Arc::ptr_eq(&before, &e.registry()) && scope.scope.is_current(&before));
        write_file(&home.path().join("automations/other/automation.yaml"), "name: Other\nlifecycle: single\n");
        let fresh = e.reload();
        assert!(fresh.automations.contains_key("other") && !scope.registry().automations.contains_key("other"));
        assert!(Arc::ptr_eq(&before, &scope.registry()) && !scope.scope.is_current(&before), "it keeps what it started with");
        assert_eq!((scope.scope.kind(), scope.scope.run_id()), (RunKind::Real, "c1"));
        assert!(scope.scope.executor().is_ok() && !scope.scope.overridden());
        // A shadow run's private snapshot is what its scope has, though the live registry has no such automation.
        let mut private = (*e.registry()).clone();
        private.automations.insert("draft".into(), private.automations["job"].clone());
        e.inner.shadow.lock().expect("lock").insert("c2".into(), ShadowRun { reg: Arc::new(private), inputs: Default::default() });
        let mut shadow = shadow_row("c2");
        shadow.automation_id = "draft".into();
        let own = e.scope_of(&shadow);
        assert!(own.registry().automations.contains_key("draft") && !e.registry().automations.contains_key("draft"));
        assert_eq!(own.scope.kind(), RunKind::Shadow);
        // An automation that is not in the snapshot has no executor: the run fails, it does not guess.
        let mut gone = shadow_row("c3");
        gone.automation_id = "ghost".into();
        let nowhere = e.scope_of(&gone);
        assert!(nowhere.scope.executor().is_err() && !nowhere.scope.overridden());
    }

    #[tokio::test]
    async fn a_late_settle_of_a_shadow_run_recreates_nothing() {
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let run = shadow_row("r4");
        write_file(&e.layout().live_dir_in(0, "r4").join("work.txt"), "SECRET-EXAMPLE");
        e.scope_of(&run).settle_late(&run).await.expect("late settle");
        assert!(!home.path().join("runs/r4").exists(), "nothing is moved into runs/");
        assert!(!e.layout().live_dir_in(0, "r4").exists());
        // A real run's late settle still moves its workspace into its record.
        let mut real = shadow_row("r5");
        real.eval = None;
        real.kind = hangar_core::model::RunKind::Real;
        write_file(&e.layout().live_dir_in(0, "r5").join("work.txt"), "kept");
        e.scope_of(&real).settle_late(&real).await.expect("late settle");
        assert!(home.path().join("runs/r5").exists());
    }

    #[tokio::test]
    async fn a_shadow_runs_folders_are_looked_at_before_it_runs_from_its_own_snapshot() {
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        // The draft is in no home: only in this run's snapshot, with a folder it may write.
        let folder = tempfile::tempdir().expect("folder");
        write_file(&folder.path().join(".claude/settings.json"), "{}");
        let other = tempfile::tempdir().expect("other");
        write_file(
            &other.path().join("automations/job/automation.yaml"),
            &format!("name: Job\nlifecycle: single\ncapabilities:\n  paths: {{ \"{}\": write }}\n", folder.path().display()),
        );
        let drafted = hangar_core::registry::Registry::load(other.path()).automations["job"].clone();
        let mut reg = (*e.registry()).clone();
        reg.automations.insert("job".into(), drafted);
        e.inner.shadow.lock().expect("lock").insert("r6".into(), ShadowRun { reg: Arc::new(reg), inputs: Default::default() });
        let run = shadow_row("r6");
        let configs = e.scope_of(&run).config_before(&run).await;
        let links = e.scope_of(&run).links_before(&run, home.path().join("ws")).await;
        let real = folder.path().canonicalize().unwrap_or_else(|_| folder.path().to_path_buf());
        let has = |dirs: Vec<std::path::PathBuf>| dirs.iter().any(|d| d == folder.path() || *d == real);
        assert!(has(configs.into_iter().map(|(d, _)| d).collect()), "the tool-config baseline covers the draft's folder");
        assert!(has(links.dirs.into_iter().map(|(d, _)| d).collect()), "so does the links baseline");
    }

    #[tokio::test]
    async fn a_purge_that_fails_is_an_error_the_late_settle_retries_until_nothing_is_left() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let run = shadow_row("r7");
        write_file(&home.path().join("runs/r7/prompt.md"), "SECRET-EXAMPLE");
        // The parent cannot be written to: the folder cannot be removed, which no unlocking of the
        // folder itself changes.
        let runs = home.path().join("runs");
        std::fs::set_permissions(&runs, std::fs::Permissions::from_mode(0o555)).expect("lock");
        assert!(e.scope_of(&run).settle_late(&run).await.is_err(), "not settled: the loop keeps trying");
        assert!(home.path().join("runs/r7").exists(), "the folder itself is still there");
        std::fs::set_permissions(&runs, std::fs::Permissions::from_mode(0o755)).expect("unlock");
        e.scope_of(&run).settle_late(&run).await.expect("settled at the next try");
        assert!(!home.path().join("runs/r7").exists());
    }
}
