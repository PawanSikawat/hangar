//! A cheaper model, checked by the automation's own evals (#14 slice 7):
//! offered only for `model: opus` with real evals, run only on the owner's
//! click, judged by Hangar's checks, and suggested only on clean, cheaper
//! evidence.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hangar_core::eval::{ModelOutcome, SetStatus};
use hangar_core::spec::automation::ExecutorSpec;
use hangar_core::tune::SuggestionStatus;
use hangar_engine::executor::{ExecError, ExecOutput, ExecRequest, Executor, Executors, LineSink};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

/// Answers by model: `ok` unless the eval's title is in `fails` for that
/// model; opus costs 0.50 a run, sonnet `sonnet_cost`. Records each model asked.
#[derive(Debug, Clone, Default)]
struct ByModel {
    fails: Arc<Mutex<Vec<(String, String)>>>,
    sonnet_cost: Arc<Mutex<Option<f64>>>,
    asked: Arc<Mutex<Vec<String>>>,
    /// Titles whose sonnet run fails only the first time (flaky).
    flaky: Arc<Mutex<Vec<String>>>,
    /// Report opus whatever was asked (a `--model` that was not honoured).
    ignores_model: Arc<Mutex<bool>>,
    /// Something to do during the n-th run (counting from 1): hold the
    /// automation, or change an eval file, as the world might mid-check.
    during: Arc<Mutex<Option<(usize, During)>>>,
    /// Wait this long in each run (so a check can be seen running).
    slow: Arc<Mutex<Option<Duration>>>,
}

#[derive(Debug, Clone)]
enum During {
    Hold(Store),
    Write(std::path::PathBuf, String),
    /// Another suggestion for the same facet is stored first, as one made by hand would be.
    Suggest(Store, hangar_core::tune::Suggestion),
}

#[async_trait::async_trait]
impl Executor for ByModel {
    async fn execute(&self, req: ExecRequest, _c: CancellationToken, mut on_line: LineSink) -> Result<ExecOutput, ExecError> {
        let model = match &req.spec {
            ExecutorSpec::Claude { model, .. } => model.clone().unwrap_or_default(),
            _ => String::new(),
        };
        self.asked.lock().expect("asked").push(model.clone());
        let n = self.asked.lock().expect("asked").len();
        let act = self.during.lock().expect("during").clone().filter(|(at, _)| *at == n).map(|(_, d)| d);
        match act {
            Some(During::Hold(store)) => {
                store.trip("vote", "run-x").await.expect("held");
            }
            Some(During::Write(p, text)) => std::fs::write(p, text).expect("write"),
            Some(During::Suggest(store, s)) => assert!(store.add_suggestion(s).await.expect("added")),
            None => {}
        }
        let slow = *self.slow.lock().expect("slow");
        if let Some(d) = slow {
            tokio::time::sleep(d).await;
        }
        let reported = if *self.ignores_model.lock().expect("ignores") { "opus".to_string() } else { model.clone() };
        on_line(&json!({ "type": "system", "subtype": "init", "model": format!("claude-{reported}-5-5") }).to_string());
        // The run's title, fenced as data under the heading (#40 X2-F04).
        let title = req.prompt.lines().skip_while(|l| !l.starts_with("Title (data from outside")).nth(2).unwrap_or_default().to_string();
        let mut fails = self.fails.lock().expect("fails").iter().any(|(m, t)| *m == model && title.contains(t.as_str()));
        if model == "sonnet" {
            let mut f = self.flaky.lock().expect("flaky");
            if let Some(i) = f.iter().position(|t| title.contains(t.as_str())) {
                f.remove(i);
                fails = true;
            }
        }
        let cost = if model == "sonnet" { *self.sonnet_cost.lock().expect("cost") } else { Some(0.5) };
        Ok(ExecOutput {
            structured: Some(json!({ "summary": if fails { "nothing" } else { "ok, verified" } })),
            cost_usd: cost,
            ..Default::default()
        })
    }
}

const VOTE: &str = "name: Vote\ntrigger:\n  type: event\n  source: { type: command, command: [cat, ev.jsonl] }\nexecutor: { type: claude, model: opus, effort: high }  # the best\n";

fn eval(title: &str) -> String {
    format!(
        "description: {title}\nevent: {{ id: e-{title}, title: \"[VOTE] {title}\" }}\nexpect: {{ summary: {{ includes: [verified] }} }}\n"
    )
}

struct H {
    home: tempfile::TempDir,
    e: Engine,
    x: ByModel,
}

fn harness(automation: &str, evals: &[&str]) -> H {
    harness_with(automation, evals, Store::in_memory().expect("store"))
}

fn harness_with(automation: &str, evals: &[&str], store: Store) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "automations/vote/automation.yaml", automation);
    for t in evals {
        write(r, &format!("automations/vote/evals/{t}.yaml"), &eval(t));
    }
    let x = ByModel::default();
    *x.sonnet_cost.lock().expect("cost") = Some(0.3);
    let e = Engine::builder(r)
        .store(store)
        .executors(Executors::default().with("claude", Arc::new(x.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, x }
}

async fn checked(e: &Engine) -> hangar_engine::modelcheck::ModelCheckView {
    let set = e.check_model("vote", "me").await.expect("started");
    // Hang guards only: a busy machine may take long, a stuck one fails after 10 minutes.
    tokio::time::timeout(Duration::from_secs(600), e.wait_for_evals(&set.id)).await.expect("not stuck").expect("set");
    for _ in 0..60_000 {
        let v = e.model_view("vote").await.expect("view");
        if let Some(l) = v.latest.filter(|l| l.outcome.is_some()) {
            return l;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no outcome")
}

#[tokio::test]
async fn sonnet_is_offered_checked_on_click_and_suggested_only_on_clean_cheaper_evidence() {
    let h = harness(VOTE, &["one", "two", "three", "four"]);
    let e = &h.e;
    // Opus fails "four" too: it says nothing, and blocks nothing.
    h.x.fails.lock().expect("fails").extend([("opus".to_string(), "four".to_string()), ("sonnet".to_string(), "four".to_string())]);
    let v = e.model_view("vote").await.expect("view");
    let offer = v.offer.expect("offered");
    assert_eq!((offer.from.as_str(), offer.to.as_str(), offer.evals, offer.runs), ("opus", "sonnet", 4, 12));
    assert!(h.x.asked.lock().expect("asked").is_empty(), "nothing runs before the owner clicks");
    let l = checked(e).await;
    assert_eq!(l.set.candidate_model.as_deref(), Some("sonnet"));
    assert_eq!(l.outcome, Some(ModelOutcome::Suggest { informative: 3, saving_per_run: 0.2, percent: 40 }));
    let first = &l.evals[0];
    assert_eq!(first.candidate.as_ref().and_then(|a| a.resolved.as_deref()), Some("claude-sonnet-5-5"));
    assert_eq!(first.control.as_ref().and_then(|a| a.resolved.as_deref()), Some("claude-opus-5-5"));
    let asked = h.x.asked.lock().expect("asked").clone();
    assert_eq!(asked.iter().filter(|m| *m == "sonnet").count(), 4);
    assert_eq!(&asked[..4], ["opus", "sonnet", "sonnet", "opus"], "the order alternates");
    // Never the evals' latest set or baseline.
    assert!(e.evals_view("vote").await.expect("evals").latest.is_none());
    // The suggestion: Change writes only the model; Undo puts opus back.
    let s = e.suggestions(Some("vote"), &[SuggestionStatus::Pending]).await.expect("list")[0].suggestion.clone();
    assert_eq!((s.facet.as_str(), s.from.as_str(), s.to.as_str(), s.cost_usd), ("executor.model", "opus", "sonnet", Some(0.2)));
    let v = e.model_view("vote").await.expect("view");
    assert!(v.offer.is_none() && v.why_not.as_deref().is_some_and(|w| w.contains("decide in the Inbox")), "{:?}", v.why_not);
    let dry = e.apply_suggestion(&s.id, None, true).await.expect("dry");
    let path = h.home.path().join("automations/vote/automation.yaml");
    e.apply_suggestion(&s.id, Some(&dry.hash), false).await.expect("applied");
    assert_eq!(std::fs::read_to_string(&path).expect("file"), VOTE.replace("model: opus", "model: sonnet"));
    e.undo_suggestion(&s.id).await.expect("undone");
    assert_eq!(std::fs::read_to_string(&path).expect("file"), VOTE);
    e.reload();
    let v = e.model_view("vote").await.expect("view");
    assert!(v.why_not.as_deref().is_some_and(|w| w.contains("you kept opus")), "{:?}", v.why_not);
}

#[tokio::test]
async fn worse_flaky_dear_or_unfinished_means_keep_opus() {
    // Worse: sonnet fails one opus passes, twice.
    let h = harness(VOTE, &["one", "two", "three"]);
    h.x.fails.lock().expect("fails").push(("sonnet".into(), "two".into()));
    let l = checked(&h.e).await;
    assert_eq!(l.outcome, Some(ModelOutcome::Worse { evals: vec!["two".into()] }));
    assert!(l.evals.iter().any(|x| x.repeat.is_some()), "the failing side ran once more");
    assert!(h.e.suggestions(Some("vote"), &[]).await.expect("list").is_empty());
    let v = h.e.model_view("vote").await.expect("view");
    assert!(v.why_not.as_deref().is_some_and(|w| w.contains("checked at this version")), "{:?}", v.why_not);
    assert!(matches!(h.e.check_model("vote", "me").await, Err(EngineError::Conflict(_))));
    // Flaky: passes on the repeat.
    let h = harness(VOTE, &["one", "two", "three"]);
    h.x.flaky.lock().expect("flaky").push("two".into());
    assert_eq!(checked(&h.e).await.outcome, Some(ModelOutcome::Flaky { evals: vec!["two".into()] }));
    // Not cheaper by 20%.
    let h = harness(VOTE, &["one", "two", "three"]);
    *h.x.sonnet_cost.lock().expect("cost") = Some(0.45);
    assert_eq!(checked(&h.e).await.outcome, Some(ModelOutcome::NotCheaper { percent: 10 }));
    // A run that did not report the model it asked for: no evidence.
    let h = harness(VOTE, &["one", "two", "three"]);
    *h.x.ignores_model.lock().expect("ignores") = true;
    assert!(matches!(checked(&h.e).await.outcome, Some(ModelOutcome::Inconclusive { why }) if why.contains("did not report the model")));
    // No cost reported: inconclusive, and it can be checked again.
    let h = harness(VOTE, &["one", "two", "three"]);
    *h.x.sonnet_cost.lock().expect("cost") = None;
    assert!(matches!(checked(&h.e).await.outcome, Some(ModelOutcome::Inconclusive { .. })));
    assert!(h.e.model_view("vote").await.expect("view").offer.is_some(), "inconclusive is not an answer");
}

#[tokio::test]
async fn only_an_exact_opus_with_real_evals_is_offered() {
    // Two evals only: no check, but a trial beside its real runs (#14 slice 15).
    let h = harness(VOTE, &["one", "two"]);
    let v = h.e.model_view("vote").await.expect("view");
    assert!(v.offer.is_none() && v.why_not.is_none() && v.trial_offer.as_ref().is_some_and(|t| t.twins == 6), "{:?}", v.why_not);
    // Evals that only check the status do not count.
    let h = harness(VOTE, &["one", "two"]);
    write(
        h.home.path(),
        "automations/vote/evals/bare.yaml",
        "description: bare\nevent: { id: b, title: \"[VOTE] bare\" }\nexpect: { status: succeeded }\n",
    );
    h.e.reload();
    assert!(h.e.model_view("vote").await.expect("view").offer.is_none());
    // Not opus, a full id, an effort sonnet was not checked with, another tool: not a candidate.
    for exec in [
        "executor: { type: claude, model: sonnet }",
        "executor: { type: claude, model: claude-opus-5-5 }",
        "executor: { type: codex, model: opus }",
    ] {
        let h = harness(&VOTE.replace("executor: { type: claude, model: opus, effort: high }  # the best", exec), &["one", "two", "three"]);
        let v = h.e.model_view("vote").await.expect("view");
        assert!(v.offer.is_none(), "{exec}");
        assert!(matches!(h.e.check_model("vote", "me").await, Err(EngineError::Invalid(_))), "{exec}");
    }
    // Held: no offer.
    let h = harness(VOTE, &["one", "two", "three"]);
    h.e.store().trip("vote", "run-1").await.expect("held");
    let v = h.e.model_view("vote").await.expect("view");
    assert!(v.why_not.as_deref().is_some_and(|w| w.contains("held")), "{:?}", v.why_not);
    // Over what is left this month: no offer.
    let h = harness(&format!("{VOTE}budget: {{ monthly_usd: 1 }}\n"), &["one", "two", "three"]);
    let v = h.e.model_view("vote").await.expect("view");
    assert!(v.why_not.as_deref().is_some_and(|w| w.contains("left this month")), "{:?}", v.why_not);
}

#[tokio::test]
async fn a_suggestion_goes_stale_when_the_model_or_the_evals_change() {
    let h = harness(VOTE, &["one", "two", "three"]);
    let e = &h.e;
    checked(e).await;
    let s = e.suggestions(Some("vote"), &[SuggestionStatus::Pending]).await.expect("list")[0].suggestion.clone();
    // An eval file changed since the check.
    write(h.home.path(), "automations/vote/evals/one.yaml", &eval("one").replace("description: one", "description: one, again"));
    e.reload();
    let v = e.suggestion(&s.id).await.expect("view").suggestion;
    assert_eq!((v.status, v.reason.as_deref()), (SuggestionStatus::Stale, Some("the automation or its evals changed since the check")));
    // A check of the changed evals suggests again; then the model changes by hand.
    checked(e).await;
    let s = e.suggestions(Some("vote"), &[SuggestionStatus::Pending]).await.expect("list")[0].suggestion.clone();
    write(h.home.path(), "automations/vote/automation.yaml", &VOTE.replace("effort: high", "effort: max"));
    e.reload();
    assert_eq!(e.suggestion(&s.id).await.expect("view").suggestion.status, SuggestionStatus::Stale);
    // Held after a possible injection while it waits.
    checked(e).await;
    let s = e.suggestions(Some("vote"), &[SuggestionStatus::Pending]).await.expect("list")[0].suggestion.clone();
    e.store().trip("vote", "run-1").await.expect("held");
    let v = e.suggestion(&s.id).await.expect("view").suggestion;
    assert_eq!(v.reason.as_deref(), Some("it is held after a possible prompt injection"));
    e.store().release_trip("vote", None).await.expect("released");
    // The model changed by hand.
    checked(e).await;
    let s = e.suggestions(Some("vote"), &[SuggestionStatus::Pending]).await.expect("list")[0].suggestion.clone();
    write(h.home.path(), "automations/vote/automation.yaml", &VOTE.replace("model: opus", "model: haiku"));
    e.reload();
    assert_eq!(e.suggestion(&s.id).await.expect("view").suggestion.reason.as_deref(), Some("its model is haiku now"));
    assert!(matches!(e.apply_suggestion(&s.id, None, true).await, Err(EngineError::Conflict(_))));
    assert_eq!(SetStatus::Done, e.store().model_eval_sets("vote").await.expect("sets")[0].status);
}

#[tokio::test]
async fn after_a_change_decisions_and_cost_are_measured_and_a_worse_result_is_flagged_once() {
    use hangar_core::analyse::{Outcome, Signal, SignalKind};
    let h = harness(VOTE, &["one", "two", "three"]);
    let e = &h.e;
    checked(e).await;
    let s = e.suggestions(Some("vote"), &[SuggestionStatus::Pending]).await.expect("list")[0].suggestion.clone();
    let dry = e.apply_suggestion(&s.id, None, true).await.expect("dry");
    e.apply_suggestion(&s.id, Some(&dry.hash), false).await.expect("applied");
    let at = e.store().get_suggestion(&s.id).await.expect("s").decided_at.expect("decided");
    // Five decisions before (all as written), five after (two as written).
    for (n, (hours, kind)) in
        [(-5, true), (-4, true), (-3, true), (-2, true), (-1, true), (1, true), (2, false), (3, true), (4, false), (5, false)]
            .into_iter()
            .enumerate()
    {
        e.store()
            .add_signal(Signal {
                id: format!("sig{n}"),
                element: "automation:vote".into(),
                facet: "guideline.text".into(),
                kind: if kind { SignalKind::DraftAsWritten } else { SignalKind::DraftEdited },
                run_id: None,
                draft_id: None,
                before: None,
                after: None,
                detail: String::new(),
                at: at + chrono::Duration::hours(hours),
                used_by: None,
            })
            .await
            .expect("signal");
    }
    let v = e.suggestion(&s.id).await.expect("view");
    let m = v.model_measure.expect("measured");
    assert_eq!((m.approvals.before.as_written, m.approvals.after.as_written, m.approvals.outcome), (5, 2, Outcome::Worse));
    assert_eq!((m.runs, m.cost_before, m.cost_after), (0, None, None), "the check's eval runs are never real runs");
    e.check_model_measures("vote").await;
    e.check_model_measures("vote").await;
    let audit = e.store().list_audit(Default::default()).await.expect("audit");
    assert_eq!(audit.iter().filter(|a| a.action == "model.worse").count(), 1, "told once");
}

#[tokio::test]
async fn a_check_stopped_mid_way_keeps_what_ran_and_concludes_nothing() {
    // An eval file changes during the first eval: the rest are not run.
    let h = harness(VOTE, &["one", "two", "three"]);
    let path = h.home.path().join("automations/vote/evals/three.yaml");
    *h.x.during.lock().expect("during") =
        Some((1, During::Write(path, eval("three").replace("description: three", "description: three, edited"))));
    let l = checked(&h.e).await;
    assert_eq!(l.set.status, SetStatus::Stopped);
    assert!(matches!(&l.outcome, Some(ModelOutcome::Inconclusive { why }) if why.contains("changed while it ran")), "{:?}", l.outcome);
    assert!(l.evals.iter().skip(1).all(|e| e.problem.as_deref().is_some_and(|p| p.contains("not run"))), "{:?}", l.evals);
    // Held between the two arms: the arm that ran is kept, the check stops.
    let store = Store::in_memory().expect("store");
    let h = harness_with(VOTE, &["one", "two", "three"], store.clone());
    *h.x.during.lock().expect("during") = Some((1, During::Hold(store)));
    let l = checked(&h.e).await;
    assert_eq!(l.set.status, SetStatus::Stopped);
    let first = &l.evals[0];
    assert!(
        first.control.is_some() && first.candidate.is_none() && first.problem.as_deref().is_some_and(|p| p.contains("held")),
        "{first:?}"
    );
    assert!(l.set.cost_usd.is_some_and(|c| c > 0.0), "the run that happened is counted");
}

#[tokio::test]
async fn while_a_check_runs_it_is_not_offered_again() {
    let h = harness(VOTE, &["one", "two", "three"]);
    *h.x.slow.lock().expect("slow") = Some(Duration::from_millis(150));
    let set = h.e.check_model("vote", "me").await.expect("started");
    let v = h.e.model_view("vote").await.expect("view");
    assert!(v.offer.is_none() && v.why_not.as_deref() == Some("its evals are running"), "{:?}", v.why_not);
    let running = v.latest.expect("latest");
    assert!(running.outcome.is_none() && running.total == 3, "progress over all its evals");
    tokio::time::timeout(Duration::from_secs(20), h.e.wait_for_evals(&set.id)).await.expect("in time").expect("set");
}

#[tokio::test]
async fn undo_never_overwrites_a_model_changed_by_hand() {
    let h = harness(VOTE, &["one", "two", "three"]);
    let e = &h.e;
    checked(e).await;
    let s = e.suggestions(Some("vote"), &[SuggestionStatus::Pending]).await.expect("list")[0].suggestion.clone();
    let dry = e.apply_suggestion(&s.id, None, true).await.expect("dry");
    e.apply_suggestion(&s.id, Some(&dry.hash), false).await.expect("applied");
    let path = h.home.path().join("automations/vote/automation.yaml");
    std::fs::write(&path, VOTE.replace("model: opus", "model: haiku")).expect("edit");
    e.reload();
    assert!(matches!(e.undo_suggestion(&s.id).await, Err(EngineError::Conflict(m)) if m.contains("names model haiku now")));
    std::fs::write(&path, VOTE.replace("executor: { type: claude, model: opus, effort: high }  # the best\n", "")).expect("edit");
    e.reload();
    assert!(matches!(e.undo_suggestion(&s.id).await, Err(EngineError::Conflict(m)) if m.contains("no longer names a Claude Code model")));
}

#[tokio::test]
async fn analyse_skip_hides_the_offer_and_refuses_the_check() {
    let h = harness(&format!("{VOTE}analyse: {{ skip: [executor.model] }}\n"), &["one", "two", "three"]);
    let v = h.e.model_view("vote").await.expect("view");
    assert!(v.offer.is_none() && v.why_not.is_none(), "not offered, not explained away");
    assert!(matches!(h.e.check_model("vote", "me").await, Err(EngineError::Conflict(m)) if m.contains("analyse: skip")));
}

/// The VOTE automation reading a knowledge pack over a folder, so its fingerprint includes that pack's version.
fn harness_with_knowledge() -> (H, hangar_core::registry::Knowledge, tempfile::TempDir) {
    let notes = tempfile::tempdir().expect("notes");
    write(notes.path(), "guide.md", "# Guide\n");
    let h = harness(VOTE, &["one", "two", "three"]);
    write(h.home.path(), "automations/vote/automation.yaml", &VOTE.replace("executor:", "knowledge: [notes]\nexecutor:"));
    write(
        h.home.path(),
        "knowledge/notes/knowledge.yaml",
        &format!("name: Notes\nsources: [{{ type: dir, path: {} }}]\naccess: lookup\n", notes.path().display()),
    );
    h.e.reload();
    assert!(h.e.registry().problems.is_empty(), "{:#?}", h.e.registry().problems);
    let k = h.e.registry().knowledge.get("notes").expect("pack").clone();
    (h, k, notes)
}

/// Wait until `n` looks are parked on the held read (a hang guard, not a pause).
async fn parked_on(held: &hangar_engine::knowledge::HeldRead, n: usize) {
    for _ in 0..60_000 {
        if held.waiting() >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("nothing waited for the read");
}

/// A model suggestion is not staled because something else was reading its knowledge folder at the moment it was
/// checked again: that read answered "unknown", which made the fingerprint differ (the intermittent UI-walk failure).
#[tokio::test]
async fn a_suggestion_is_not_staled_by_a_fingerprint_taken_during_another_read() {
    let (h, k, _notes) = harness_with_knowledge();
    let e = h.e.clone();
    checked(&e).await;
    let s = e.suggestions(Some("vote"), &[SuggestionStatus::Pending]).await.expect("list")[0].suggestion.clone();
    let real = hangar_engine::knowledge::version(&k).await.expect("a version");
    let held = hangar_engine::knowledge::hold_read(&k).expect("held");
    let again = tokio::spawn({
        let e = e.clone();
        async move { e.suggestions(Some("vote"), &[SuggestionStatus::Pending]).await.expect("list") }
    });
    parked_on(&held, 1).await;
    // The read in flight ends with the real version: the look that waited for it agrees with the check's print.
    held.release(&real);
    assert_eq!(again.await.expect("joined").len(), 1, "still pending");
    assert_eq!(e.suggestion(&s.id).await.expect("view").suggestion.status, SuggestionStatus::Pending);
}

/// A check that earned a suggestion and could not store it says so, where the owner can find out why.
#[tokio::test]
async fn a_suggestion_that_is_not_stored_is_audited() {
    let h = harness(VOTE, &["one", "two", "three"]);
    let e = &h.e;
    let open = hangar_core::tune::Suggestion {
        id: "open-one".into(),
        automation_id: "vote".into(),
        facet: "executor.model".into(),
        from: "opus".into(),
        to: "sonnet".into(),
        runs: 1,
        evidence: vec!["gone".into()],
        days: 0,
        cost_usd: None,
        status: SuggestionStatus::Pending,
        reason: None,
        created_at: chrono::Utc::now(),
        decided_at: None,
    };
    *h.x.during.lock().expect("during") = Some((1, During::Suggest(e.store().clone(), open)));
    let set = e.check_model("vote", "me").await.expect("started");
    tokio::time::timeout(Duration::from_secs(600), e.wait_for_evals(&set.id)).await.expect("not stuck").expect("set");
    let mut rows = vec![];
    for _ in 0..60_000 {
        rows = e
            .store()
            .list_audit(Default::default())
            .await
            .expect("audit")
            .into_iter()
            .filter(|a| a.action == "suggestion.not_made")
            .collect();
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(rows.len(), 1, "said once");
    assert!(rows[0].detail.to_string().contains("already open"), "{}", rows[0].detail);
}
