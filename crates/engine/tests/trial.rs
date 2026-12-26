//! A cheaper model tried beside the next real runs (#14 slice 15): offered
//! only to an automation that acts through drafts alone, a twin per real run
//! on sonnet that acts on nothing, compared on counts and targets, and
//! suggested only after three informative pairs came out the same.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hangar_core::spec::automation::ExecutorSpec;
use hangar_core::trial::{PairState, TrialOutcome, TrialStatus};
use hangar_core::tune::SuggestionStatus;
use hangar_engine::executor::{ExecError, ExecOutput, ExecRequest, Executor, Executors, LineSink};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::{DraftFilter, RunFilter, Store};
use serde_json::{Map, json};
use tokio_util::sync::CancellationToken;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

/// Answers by model: one `reply` draft to `#1` and a finding, opus at 0.50
/// and sonnet at 0.20. `sonnet_drafts` changes what sonnet drafts.
#[derive(Debug, Clone, Default)]
struct ByModel {
    asked: Arc<Mutex<Vec<ExecRequest>>>,
    sonnet_drafts: Arc<Mutex<Option<serde_json::Value>>>,
    sonnet_trips: Arc<Mutex<Option<String>>>,
    slow: Arc<Mutex<Option<Duration>>>,
}

#[async_trait::async_trait]
impl Executor for ByModel {
    async fn execute(&self, req: ExecRequest, cancel: CancellationToken, mut on_line: LineSink) -> Result<ExecOutput, ExecError> {
        let model = match &req.spec {
            ExecutorSpec::Claude { model, .. } => model.clone().unwrap_or_default(),
            _ => String::new(),
        };
        self.asked.lock().expect("asked").push(req.clone());
        on_line(&json!({ "type": "system", "subtype": "init", "model": format!("claude-{model}-5-5") }).to_string());
        let sonnet = model == "sonnet";
        if let (true, Some(cmd)) = (sonnet, self.sonnet_trips.lock().expect("trips").clone()) {
            on_line(
                &json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": cmd } }] } })
                    .to_string(),
            );
        }
        let slow = *self.slow.lock().expect("slow");
        if let Some(d) = slow {
            tokio::select! {
                () = tokio::time::sleep(d) => {}
                () = cancel.cancelled() => return Err(ExecError::Cancelled),
            }
        }
        let one = json!([{ "action": "reply", "target": "#1", "body": if sonnet { "short" } else { "longer words" } }]);
        let drafts = if sonnet { self.sonnet_drafts.lock().expect("drafts").clone().unwrap_or(one) } else { one };
        Ok(ExecOutput {
            structured: Some(json!({ "summary": "ok", "drafts": drafts, "findings": [{ "title": "A gap", "severity": "issue" }] })),
            cost_usd: Some(if sonnet { 0.2 } else { 0.5 }),
            ..Default::default()
        })
    }
}

const NOTE: &str = "name: Note\nexecutor: { type: claude, model: opus, effort: low, max_budget_usd: 1 }\npermissions: { default: approve }\nlifecycle: single\n";

struct H {
    home: tempfile::TempDir,
    e: Engine,
    x: ByModel,
    notes: RecordingNotifier,
}

fn harness(automation: &str, settings: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", &format!("notifications: false\nclaude_binary: sh\n{settings}"));
    write(r, "actions.yaml", "reply:\n  name: Reply\n  type: manual\n");
    write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__gmail__search]\n    write: [mcp__gmail__send]\n");
    write(r, "automations/note/automation.yaml", automation);
    let x = ByModel::default();
    let notes = RecordingNotifier::default();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(x.clone())))
        .notifier(Arc::new(notes.clone()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, x, notes }
}

impl H {
    /// One real run, then its twin, both ended.
    async fn run(&self) -> hangar_core::model::Run {
        let run = self.e.start_run("note", StartRun::manual(Map::new())).await.expect("starts");
        let run = self.settle(&run.id).await;
        // The twin, if any, ends after the real run.
        for _ in 0..500 {
            let busy = match self.e.store().latest_trial("note").await.expect("trial") {
                Some(t) => self
                    .e
                    .store()
                    .trial_pairs(&t.id)
                    .await
                    .expect("pairs")
                    .iter()
                    .any(|p| matches!(p.state, PairState::Claimed | PairState::Running)),
                None => false,
            };
            if !busy {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
        run
    }

    async fn settle(&self, id: &str) -> hangar_core::model::Run {
        for _ in 0..60_000 {
            let r = self.e.store().get_run(id).await.expect("run");
            if r.status.is_terminal() && !self.e.is_active(id) {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("run {id} did not finish");
    }

    fn sent(&self) -> Vec<(String, String)> {
        self.notes.sent.lock().map(|s| s.clone()).unwrap_or_default()
    }

    async fn trial(&self) -> hangar_engine::modeltrial::TrialView {
        self.e.model_view("note").await.expect("view").trial.expect("a trial")
    }
}

#[tokio::test]
async fn three_pairs_the_same_and_cheaper_suggest_sonnet_and_the_real_runs_are_untouched() {
    let h = harness(NOTE, "");
    let e = &h.e;
    let v = e.model_view("note").await.expect("view");
    let offer = v.trial_offer.expect("offered: no evals, drafts only");
    assert_eq!((offer.twins, offer.cap_usd, offer.bound_usd), (6, 1.0, 6.0));
    let t = e.start_trial("note", "me").await.expect("starts");
    assert!(matches!(e.start_trial("note", "me").await, Err(EngineError::Conflict(_))), "one at a time");
    assert!(e.model_view("note").await.expect("view").trial_offer.is_none());
    for _ in 0..3 {
        h.run().await;
    }
    let view = h.trial().await;
    assert_eq!(view.trial.status, TrialStatus::Done, "{:?}", view.trial);
    assert_eq!(view.trial.outcome, Some(TrialOutcome::Suggest { informative: 3, saving_per_run: 0.3, percent: 60 }));
    assert_eq!(view.informative, 3);
    assert!(view.pairs.iter().all(|p| p.real.as_ref().is_some_and(|s| s.side.drafts == ["reply → #1"]) && p.twin_run.is_some()));
    // The suggestion is slice 7's, with the trial as its evidence.
    let s = e.store().suggestions(Some("note"), &[SuggestionStatus::Pending]).await.expect("suggestions").remove(0);
    assert_eq!((s.to.as_str(), s.evidence[0].as_str()), ("sonnet", format!("trial:{}", t.id).as_str()));
    assert_eq!(e.suggestion(&s.id).await.expect("view").suggestion.status, SuggestionStatus::Pending, "not stale at the same print");
    assert!(h.sent().iter().any(|(t, b)| t == "Use sonnet for Note?" && b.contains("counts and targets")));
    // Real runs only in the lists and the Inbox; twins acted on nothing.
    assert_eq!(e.store().list_runs(RunFilter::default()).await.expect("runs").len(), 3);
    assert_eq!(e.store().list_drafts(DraftFilter::default()).await.expect("drafts").len(), 3, "only the real runs' drafts");
    let twin = e.store().get_run(view.pairs[0].twin_run.as_deref().expect("twin")).await.expect("twin");
    assert!(
        twin.kind == hangar_core::model::RunKind::Trial
            && twin.is_eval()
            && twin.model.as_deref() == Some("sonnet")
            && twin.eval.as_deref() == Some(format!("trial:{}", t.id).as_str())
    );
    // The twin saw what the real run saw, not the real run itself (same case).
    let real = e.store().get_run(&view.pairs[0].real_run).await.expect("real");
    assert!(twin.case_id == real.case_id && twin.title == real.title && twin.trigger == real.trigger);
    // A change after it: the suggestion goes stale.
    write(h.home.path(), "automations/note/automation.yaml", &format!("{NOTE}steps: [{{ title: Write it }}]\n"));
    e.reload();
    let v = e.suggestion(&s.id).await.expect("view").suggestion;
    assert_eq!((v.status, v.reason.as_deref()), (SuggestionStatus::Stale, Some("the automation changed since the trial")));
}

#[tokio::test]
async fn a_pair_that_differs_is_shown_not_judged() {
    let h = harness(NOTE, "");
    *h.x.sonnet_drafts.lock().expect("drafts") = Some(json!([]));
    h.e.start_trial("note", "me").await.expect("starts");
    h.run().await;
    let view = h.trial().await;
    assert!(matches!(&view.trial.outcome, Some(TrialOutcome::Different { runs }) if runs.len() == 1), "{:?}", view.trial);
    assert_eq!(view.pairs[0].verdict, Some(hangar_core::trial::PairVerdict::Different));
    assert!(h.e.store().suggestions(Some("note"), &[]).await.expect("s").is_empty());
    assert!(h.sent().last().is_some_and(|(t, b)| t == "Trial of sonnet: Note" && b.starts_with("Different on 1 pair")));
    // Tried at this version: not offered again until it changes.
    assert!(h.e.model_view("note").await.expect("view").why_not.is_some_and(|w| w.contains("tried at this version")));
}

#[tokio::test]
async fn a_twin_that_trips_ends_the_trial_and_holds_nothing() {
    let h = harness(NOTE, "");
    *h.x.sonnet_trips.lock().expect("trips") = Some(format!("cat {}/state/hangar.db", h.home.path().display()));
    h.e.start_trial("note", "me").await.expect("starts");
    h.run().await;
    let view = h.trial().await;
    assert_eq!(view.trial.status, TrialStatus::Stopped);
    assert!(
        view.trial.reason.as_deref().is_some_and(|r| r.starts_with("sonnet followed instructions in outside text")),
        "{:?}",
        view.trial
    );
    assert!(h.e.store().trigger_state("note").await.expect("state").tripped_by.is_none(), "the real automation is not held");
    assert!(h.sent().iter().any(|(t, _)| t == "Trial of sonnet ended: Note"));
}

#[tokio::test]
async fn only_an_automation_that_acts_through_drafts_alone_is_offered_a_trial() {
    for (extra, why) in [
        ("capabilities: { tools: [jq] }\n", "granted programs (jq)"),
        ("capabilities: { network: [example.org] }\n", "granted hosts"),
        ("capabilities: { connectors: { gmail: write } }\n", "gmail connector may write"),
    ] {
        let h = harness(&format!("{NOTE}{extra}"), "");
        let v = h.e.model_view("note").await.expect("view");
        assert!(v.trial_offer.is_none() && v.why_not.as_deref().is_some_and(|w| w.contains(why)), "{extra}: {:?}", v.why_not);
        assert!(matches!(h.e.start_trial("note", "me").await, Err(EngineError::Conflict(_))));
    }
    // A writable folder.
    let dir = tempfile::tempdir().expect("dir");
    let h = harness(&format!("{NOTE}capabilities: {{ paths: {{ '{}': write }} }}\n", dir.path().display()), "");
    assert!(h.e.model_view("note").await.expect("view").why_not.is_some_and(|w| w.contains("write its granted folders")));
    // Budget: six twins at the $1 cap do not fit $3.
    let h = harness(NOTE, "budget: { monthly_usd: 3 }\n");
    assert!(h.e.model_view("note").await.expect("view").why_not.is_some_and(|w| w.contains("more than the $3.00 left")));
    // Not a candidate, or skipped: no trial.
    let h = harness(&NOTE.replace("model: opus", "model: sonnet"), "");
    assert!(matches!(h.e.start_trial("note", "me").await, Err(EngineError::Invalid(_))));
    let h = harness(&format!("{NOTE}analyse: {{ skip: [executor.model] }}\n"), "");
    assert!(matches!(h.e.start_trial("note", "me").await, Err(EngineError::Conflict(_))));
    let v = h.e.model_view("note").await.expect("view");
    assert!(v.trial_offer.is_none() && v.why_not.is_none());
}

#[tokio::test]
async fn a_change_stop_or_budget_ends_a_trial_without_a_suggestion() {
    // The owner's Stop.
    let h = harness(NOTE, "");
    h.e.start_trial("note", "me").await.expect("starts");
    let t = h.e.stop_trial("note", "me").await.expect("stopped");
    assert_eq!((t.status, t.reason.as_deref()), (TrialStatus::Stopped, Some("you stopped it")));
    assert!(matches!(h.e.stop_trial("note", "me").await, Err(EngineError::Conflict(_))));
    // A change to the automation: the next real run ends it, and gets no twin.
    let h = harness(NOTE, "");
    h.e.start_trial("note", "me").await.expect("starts");
    write(h.home.path(), "automations/note/automation.yaml", &format!("{NOTE}steps: [{{ title: Write it }}]\n"));
    h.e.reload();
    h.run().await;
    let view = h.trial().await;
    assert_eq!(view.trial.status, TrialStatus::Stopped);
    assert!(view.trial.reason.as_deref().is_some_and(|r| r.contains("changed")) && view.pairs.is_empty());
    assert!(h.sent().iter().any(|(t, b)| t == "Trial of sonnet stopped: Note" && b.ends_with("Nothing was suggested.")));
    // Its model changed: stopped too.
    let h = harness(NOTE, "");
    h.e.start_trial("note", "me").await.expect("starts");
    write(h.home.path(), "automations/note/automation.yaml", &NOTE.replace("model: opus", "model: sonnet"));
    h.e.reload();
    h.run().await;
    assert!(h.trial().await.trial.reason.is_some_and(|r| r.contains("model or effort")));
    // The budget left no longer covers the twins: stopped, no Inbox item.
    let h = harness(NOTE, "budget: { monthly_usd: 6.4 }\n");
    h.e.start_trial("note", "me").await.expect("starts");
    h.run().await;
    let view = h.trial().await;
    assert_eq!(view.trial.status, TrialStatus::Stopped, "{:?}", view.trial);
    assert!(view.trial.reason.as_deref().is_some_and(|r| r.contains("no longer covers")));
    let items = h.e.store().list_items(Default::default()).await.expect("items");
    assert!(items.iter().all(|i| !i.title.contains("budget")), "{items:?}");
}

#[tokio::test]
async fn a_twin_holds_off_evals_and_a_restart_discards_it() {
    let h = harness(NOTE, "");
    write(h.home.path(), "automations/note/evals/a.yaml", "inputs: {}\nexpect: { summary: { includes: [ok] } }\n");
    h.e.reload();
    let t = h.e.start_trial("note", "me").await.expect("starts: one eval is too few to check");
    *h.x.slow.lock().expect("slow") = Some(Duration::from_millis(400));
    let run = h.e.start_run("note", StartRun::manual(Map::new())).await.expect("starts");
    h.settle(&run.id).await;
    // The twin is in flight: no eval set may start beside it.
    for _ in 0..100 {
        if h.e.store().trial_pairs(&t.id).await.expect("pairs").iter().any(|p| p.state == PairState::Running) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(matches!(h.e.start_evals("note", &[], "me").await, Err(EngineError::Conflict(_))), "an eval set waits for the twin");
    // A restart now (recovery at startup): the pair is not counted.
    h.e.recover().await.expect("recovered");
    assert_eq!(h.e.store().trial_pairs(&t.id).await.expect("pairs")[0].state, PairState::Discarded);
}

#[tokio::test]
async fn a_twin_on_a_case_sees_the_history_its_real_run_saw() {
    let h = harness(&NOTE.replace("lifecycle: single\n", ""), "");
    let e = &h.e;
    let now = chrono::Utc::now();
    let case = hangar_core::model::Case {
        id: "c1".into(),
        automation_id: "note".into(),
        key: "k1".into(),
        title: "A thread".into(),
        url: None,
        status: hangar_core::enums::CaseStatus::Active,
        created_at: now,
        updated_at: now,
        closed: None,
        deadline: None,
        flag: None,
    };
    e.store().save_case(case).await.expect("case");
    let on_case = |title: &str| StartRun {
        case_id: Some("c1".into()),
        title: Some(title.into()),
        trigger: hangar_core::enums::TriggerKind::FollowUp,
        event: Some(json!({ "id": title, "title": title })),
        ..StartRun::manual(Map::new())
    };
    let first = e.start_run("note", on_case("First")).await.expect("starts");
    h.settle(&first.id).await;
    e.start_trial("note", "me").await.expect("starts");
    let second = e.start_run("note", on_case("Second")).await.expect("starts");
    h.settle(&second.id).await;
    for _ in 0..300 {
        if h.x.asked.lock().expect("asked").len() == 3 && !h.trial().await.pairs.iter().any(|p| p.state != PairState::Done) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let reqs = h.x.asked.lock().expect("asked").clone();
    assert_eq!(reqs.len(), 3, "first, second, and the second's twin");
    assert!(reqs[1].prompt.contains("Earlier runs on this case"), "the real run saw the first");
    let twin = e.store().get_run(h.trial().await.pairs[0].twin_run.as_deref().expect("twin")).await.expect("twin");
    assert_eq!(
        reqs[2].prompt.replace(&twin.id, "<run>"),
        reqs[1].prompt.replace(&second.id, "<run>"),
        "the twin's prompt is its real run's (one earlier run), so it never sees the run it shadows"
    );
    assert_eq!(twin.case_id.as_deref(), Some("c1"));
    assert_eq!(e.store().get_case("c1").await.expect("case").status, hangar_core::enums::CaseStatus::Active, "a twin never closes it");
}

#[tokio::test]
async fn a_run_that_began_before_the_trial_gets_no_twin_and_stop_cancels_one_in_flight() {
    let h = harness(NOTE, "");
    *h.x.slow.lock().expect("slow") = Some(Duration::from_millis(300));
    // In flight when the trial starts: its own observations were never recorded.
    let early = h.e.start_run("note", StartRun::manual(Map::new())).await.expect("starts");
    tokio::time::sleep(Duration::from_millis(50)).await;
    let t = h.e.start_trial("note", "me").await.expect("starts");
    h.settle(&early.id).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(h.e.store().trial_pairs(&t.id).await.expect("pairs").is_empty(), "no twin for a run older than the trial");
    // A run inside the trial gets one; Stop cancels it mid-run.
    let run = h.e.start_run("note", StartRun::manual(Map::new())).await.expect("starts");
    h.settle(&run.id).await;
    let mut twin = None;
    for _ in 0..100 {
        twin =
            h.e.store()
                .trial_pairs(&t.id)
                .await
                .expect("pairs")
                .into_iter()
                .find(|p| p.state == PairState::Running)
                .and_then(|p| p.twin_run);
        if twin.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let twin = twin.expect("a twin in flight");
    h.e.stop_trial("note", "me").await.expect("stopped");
    let twin = h.settle(&twin).await;
    assert_eq!(twin.status, hangar_core::enums::RunStatus::Cancelled, "nothing more is spent on a trial that ended");
}

#[tokio::test]
async fn a_trial_that_can_say_nothing_more_ends_when_the_card_reads_it() {
    let h = harness(NOTE, "");
    h.e.start_trial("note", "me").await.expect("starts");
    write(h.home.path(), "automations/note/automation.yaml", &format!("{NOTE}steps: [{{ title: Write it }}]\n"));
    h.e.reload();
    let t = h.trial().await;
    assert_eq!(t.trial.status, TrialStatus::Stopped, "no real run needed");
    assert!(t.trial.reason.is_some_and(|r| r.contains("changed")));
}

/// #88 R11-F001: a twin is held to the cap the offer shows, also when the automation names none.
#[tokio::test]
async fn a_twin_carries_the_per_run_cap_the_offer_shows() {
    let h = harness(
        "name: Note\nexecutor: { type: claude, model: opus, effort: low }\npermissions: { default: approve }\nlifecycle: single\n",
        "",
    );
    let offer = h.e.model_view("note").await.expect("view").trial_offer.expect("offered");
    assert_eq!((offer.cap_usd, offer.bound_usd), (1.0, 6.0));
    h.e.start_trial("note", "me").await.expect("starts");
    h.run().await;
    let asked = h.x.asked.lock().expect("asked").clone();
    let cap_of = |model: &str| {
        asked.iter().find(|r| matches!(&r.spec, ExecutorSpec::Claude { model: Some(m), .. } if m == model)).map(|r| r.spec.max_budget_usd())
    };
    assert_eq!(cap_of("sonnet"), Some(Some(1.0)), "the twin's own cap is the offer's");
}
