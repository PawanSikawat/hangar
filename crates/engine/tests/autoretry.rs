//! Runs that failed for a passing reason are retried on their own (#73): decided from the
//! executor's error kind, only for automations that act through drafts alone, never held or
//! tripped, metered like any run, giving way to the automation's next run, surviving a restart and
//! never run twice. Every wait is the engine's manual `Clock`: nothing here waits for time to pass.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hangar_core::enums::{RunStatus, TriggerKind};
use hangar_core::model::{Passing, Run};
use hangar_engine::executor::{ExecError, ExecOutput, Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Clock, Engine};
use hangar_store::{ItemFilter, RunFilter, Store};
use serde_json::{Map, json};

const JOB: &str = "name: Job\ntags: [x]\n";

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
    clock: Clock,
    sent: Arc<Mutex<Vec<(String, String)>>>,
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn build(root: &Path, store: Store, exec: &ScriptedExecutor, clock: &Clock, sent: &Arc<Mutex<Vec<(String, String)>>>) -> Engine {
    let notifier = RecordingNotifier::sharing(Arc::clone(sent));
    let e = Engine::builder(root)
        .store(store)
        .executors(Executors::default().with("claude", Arc::new(exec.clone())).with("command", Arc::new(exec.clone())))
        .notifier(Arc::new(notifier))
        .clock(clock.clone())
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    e
}

fn harness_with(exec: ScriptedExecutor, automation: &str, settings: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", &format!("notifications: false\nclaude_binary: sh\n{settings}"));
    write(home.path(), "automations/job/automation.yaml", automation);
    write(
        home.path(),
        "connectors.yaml",
        "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__gmail__search]\n    write: [mcp__gmail__send]\n",
    );
    let clock = Clock::manual();
    let sent = Arc::new(Mutex::new(vec![]));
    let e = build(home.path(), Store::in_memory().expect("store"), &exec, &clock, &sent);
    H { home, e, exec, clock, sent }
}

fn harness(automation: &str, settings: &str) -> H {
    harness_with(ScriptedExecutor::new(), automation, settings)
}

impl H {
    fn alerts(&self) -> Vec<(String, String)> {
        self.sent.lock().expect("sent").iter().filter(|(t, _)| t.starts_with("Failed:")).cloned().collect()
    }

    async fn settle(&self, id: &str) -> Run {
        settle(&self.e, id).await
    }

    /// Start a run by hand and let it finish.
    async fn start(&self) -> Run {
        let run = self.e.start_run("job", StartRun::manual(Map::new())).await.expect("starts");
        self.settle(&run.id).await
    }

    /// Every run of the automation, oldest first.
    async fn runs(&self) -> Vec<Run> {
        let mut runs = self.e.store().list_runs(RunFilter { automation_id: Some("job".into()), ..Default::default() }).await.expect("runs");
        runs.sort_by_key(|r| r.created_at);
        runs
    }

    /// Move the clock on and run one pass of the scheduler.
    async fn after(&self, secs: u64) {
        self.clock.advance(Duration::from_secs(secs));
        self.e.tick().await;
    }

    async fn failure_items(&self) -> usize {
        self.e
            .store()
            .list_items(ItemFilter { automation_id: Some("job".into()), ..Default::default() })
            .await
            .expect("items")
            .iter()
            .filter(|i| i.title.starts_with("Investigate failed run"))
            .count()
    }

    /// The retry that follows `run`, as the database holds it.
    async fn row_after(&self, run: &str) -> hangar_store::AutoRetryRow {
        self.e.store().auto_retry_after(run).await.expect("row").expect("a retry was planned")
    }
}

async fn settle(e: &Engine, id: &str) -> Run {
    for _ in 0..500 {
        let r = e.store().get_run(id).await.expect("run");
        if r.status.is_terminal() && !e.is_active(id) {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("run {id} did not finish");
}

fn rate_limited() -> Result<ExecOutput, ExecError> {
    Err(ExecError::Temporary { message: "Claude stopped: API Error: Request rejected (429)".into(), cause: Passing::RateLimited })
}

fn tool_call(command: &str) -> String {
    json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "name": "Bash", "input": { "command": command } }] } })
        .to_string()
}

#[tokio::test]
async fn a_run_failing_with_a_temporary_cause_is_retried_up_to_twice_and_alerts_only_after_the_last() {
    let h = harness(JOB, "");
    for _ in 0..3 {
        h.exec.push(rate_limited());
    }
    let first = h.start().await;
    assert_eq!(first.status, RunStatus::Failed);
    // It will be retried: no alert, no item, a pending retry in 5 minutes.
    assert!(h.alerts().is_empty() && h.failure_items().await == 0, "{:?}", h.alerts());
    let row = h.row_after(&first.id).await;
    assert_eq!((row.attempt, row.state.as_str(), row.cause.as_str()), (1, "pending", "rate_limited"));
    assert_eq!(row.due_at - h.clock.now(), chrono::Duration::seconds(300));
    // Not before its time.
    h.after(299).await;
    assert_eq!(h.runs().await.len(), 1);
    h.after(1).await;
    let runs = h.runs().await;
    assert_eq!(runs.len(), 2, "the retry started");
    let second = h.settle(&runs[1].id).await;
    assert_eq!((second.trigger, second.status), (TriggerKind::Retry, RunStatus::Failed));
    assert_eq!(second.context.auto_retry.as_ref().map(|a| (a.attempt, a.root.as_str())), Some((1, first.id.as_str())));
    // Still silent; the second wait is 30 minutes.
    assert!(h.alerts().is_empty() && h.failure_items().await == 0);
    let row = h.row_after(&second.id).await;
    assert_eq!((row.attempt, row.due_at - h.clock.now()), (2, chrono::Duration::seconds(1800)));
    h.after(1799).await;
    assert_eq!(h.runs().await.len(), 2);
    h.after(1).await;
    let runs = h.runs().await;
    assert_eq!(runs.len(), 3);
    let third = h.settle(&runs[2].id).await;
    assert_eq!(third.context.auto_retry.as_ref().map(|a| a.attempt), Some(2));
    // The last attempt alerts, once, naming the retries; its item is the only one.
    let alerts = h.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].1.contains("Retried automatically 2 times first") && alerts[0].1.contains("the automatic retries were used up"),
        "{alerts:?}"
    );
    assert_eq!(h.failure_items().await, 1);
    // No third retry, however long it waits.
    h.after(24 * 3600).await;
    assert_eq!(h.runs().await.len(), 3);
    assert_eq!(h.exec.requests().len(), 3);
    // The run page's view: three attempts in order, the last one says why it was not retried again.
    let view = h.e.auto_retry_view(&third).await.expect("view").expect("a chain");
    assert_eq!((view.max, view.attempt), (2, 2));
    assert_eq!(view.attempts.iter().map(|a| a.attempt).collect::<Vec<_>>(), [0, 1, 2]);
    assert!(view.next.is_none());
    assert_eq!(view.why_not.as_deref(), Some("the automatic retries were used up"));
    let first_view = h.e.auto_retry_view(&h.e.store().get_run(&first.id).await.expect("run")).await.expect("view").expect("chain");
    assert_eq!((first_view.attempt, first_view.cause), (0, Some(Passing::RateLimited)));
}

#[tokio::test]
async fn a_retry_that_succeeds_ends_the_chain_without_an_alert() {
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    h.after(300).await;
    let retry = h.settle(&h.runs().await[1].id).await;
    assert_eq!(retry.status, RunStatus::Succeeded);
    assert!(h.alerts().is_empty() && h.failure_items().await == 0);
    h.after(3600).await;
    assert_eq!(h.runs().await.len(), 2, "nothing more is retried");
    // Counted, so "failed-run alerts per week, before and after" can be read: one retried, one recovered, none alerted.
    let s = h.e.friction_view().await.expect("friction").summary;
    let tally = |k: &str| s.tallies.iter().find(|t| t.key == k).map(|t| (t.n, t.of));
    assert_eq!(tally("retry.planned"), Some((1, None)));
    assert_eq!(tally("retry.recovered"), Some((1, Some(1))));
    assert_eq!(tally("notify.failed_after_retries"), None, "no failed-run alert was raised at all");
    let per_week = s.measures.iter().find(|m| m.key == "notify.failed_per_week").expect("measure");
    assert_eq!(per_week.weekly.last(), Some(&Some(0)));
    let view = h.e.auto_retry_view(&first).await.expect("view").expect("chain");
    assert_eq!(view.attempts.len(), 2);
}

#[tokio::test]
async fn a_failure_that_does_not_pass_on_its_own_is_announced_at_once() {
    let h = harness(JOB, "");
    h.exec.push(Err(ExecError::Failed("Claude stopped after 40 turns: it reached its turn limit".into())));
    h.exec.push(Err(ExecError::BudgetStopped { message: "over".into(), cap_usd: None, cap_from: None }));
    for _ in 0..2 {
        let run = h.start().await;
        assert!(run.context.auto_retry.is_none());
        assert!(h.e.store().auto_retry_after(&run.id).await.expect("row").is_none());
    }
    assert_eq!((h.alerts().len(), h.failure_items().await), (2, 2));
    h.after(3600).await;
    assert_eq!(h.runs().await.len(), 2);
}

#[tokio::test]
async fn a_run_that_may_have_acted_is_never_retried_on_its_own() {
    let dir = tempfile::tempdir().expect("dir");
    let folder = format!("capabilities: {{ paths: {{ '{}': write }} }}\n", dir.path().display());
    let hangar_tool = "capabilities:\n  tools:\n    - { name: gh, run_by: hangar, commands: [{ id: pr_view, args: [pr, view, '{n}'], params: { n: int } }] }\n";
    for (extra, why) in [
        ("capabilities: { tools: [jq] }\n", "granted programs (jq)"),
        ("capabilities: { network: [example.org] }\n", "granted hosts"),
        ("capabilities: { connectors: { gmail: write } }\n", "gmail connector may write"),
        (folder.as_str(), "write granted folders"),
        (hangar_tool, "Hangar-run tools"),
    ] {
        let h = harness(&format!("{JOB}{extra}"), "");
        h.exec.push(rate_limited());
        let run = h.start().await;
        assert!(h.e.store().auto_retry_after(&run.id).await.expect("row").is_none(), "{extra}");
        let alerts = h.alerts();
        assert!(alerts.len() == 1 && alerts[0].1.contains("it may have acted") && alerts[0].1.contains(why), "{extra}: {alerts:?}");
        assert_eq!(h.failure_items().await, 1);
        h.after(3600).await;
        assert_eq!(h.runs().await.len(), 1, "{extra}");
        let view = h.e.auto_retry_view(&h.e.store().get_run(&run.id).await.expect("run")).await.expect("view").expect("cause known");
        assert!(view.why_not.is_some_and(|w| w.contains(why)), "{extra}");
    }
}

#[tokio::test]
async fn a_held_automation_a_flagged_case_or_a_tripwire_stops_the_retries() {
    // Held while the retry waits: dropped, and the failure announced with the reason.
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let run = h.start().await;
    assert!(h.alerts().is_empty());
    h.e.store().trip("job", "some-run").await.expect("held");
    h.after(300).await;
    assert_eq!(h.runs().await.len(), 1, "nothing was started");
    let row = h.row_after(&run.id).await;
    assert_eq!(row.state, "dropped");
    assert!(row.why.as_deref().is_some_and(|w| w.contains("held or flagged")), "{row:?}");
    let alerts = h.alerts();
    assert!(alerts.len() == 1 && alerts[0].1.contains("Not retried: it is held"), "{alerts:?}");
    assert_eq!(h.failure_items().await, 1);

    // An attempt that showed a sign of injection: held by the trip itself, so never planned.
    let h = harness(JOB, "");
    h.exec.push_transcript(vec![tool_call("cat ../../state/hangar.db")]);
    h.exec.push(rate_limited());
    let run = h.start().await;
    assert!(h.e.store().auto_retry_after(&run.id).await.expect("row").is_none());
    assert!(h.e.store().trigger_state("job").await.expect("state").tripped_by.is_some());
    let alerts = h.alerts();
    assert!(alerts.len() == 1 && alerts[0].1.contains("held or flagged"), "{alerts:?}");
    h.after(3600).await;
    assert_eq!(h.runs().await.len(), 1);
}

#[tokio::test]
async fn a_flagged_case_is_never_retried_and_a_paused_automation_drops_a_pending_retry() {
    // A case flagged for possible injection: the attempt on it is never planned for a retry.
    let h = harness(JOB, "");
    let now = h.clock.now();
    let case = hangar_core::model::Case {
        id: "c1".into(),
        automation_id: "job".into(),
        key: "thread-1".into(),
        title: "Thread".into(),
        url: None,
        status: hangar_core::enums::CaseStatus::Active,
        created_at: now,
        updated_at: now,
        closed: None,
        deadline: None,
        flag: None,
    };
    h.e.store().save_case(case).await.expect("case");
    h.e.store().set_case_flag("c1", Some("it showed signs of injection".into())).await.expect("flag");
    h.exec.push(rate_limited());
    let run = h.e.start_run("job", StartRun { case_id: Some("c1".into()), ..StartRun::manual(Map::new()) }).await.expect("starts");
    let run = h.settle(&run.id).await;
    assert!(h.e.store().auto_retry_after(&run.id).await.expect("row").is_none());
    assert!(h.alerts().len() == 1 && h.alerts()[0].1.contains("held or flagged"), "{:?}", h.alerts());
    // The owner pauses the automation while a retry waits: dropped and announced, never run.
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    h.e.set_paused("job", true).await.expect("pauses");
    h.after(300).await;
    assert_eq!(h.runs().await.len(), 1);
    assert!(h.row_after(&first.id).await.why.is_some_and(|w| w.contains("paused")));
    assert_eq!(h.alerts().len(), 1);
}

fn spend(h: &H, id: &str, usd: f64) -> hangar_store::SpendRow {
    hangar_store::SpendRow {
        id: id.into(),
        at: h.clock.now(),
        period: h.clock.period(),
        kind: "run".into(),
        automation_id: Some("job".into()),
        run_id: None,
        tool: Some("claude".into()),
        status: "done".into(),
        reserved: 0.0,
        cost_usd: Some(usd),
        tokens: None,
    }
}

#[tokio::test]
async fn retries_are_metered_and_refused_over_a_cap() {
    // A per-run cap keeps what a rate-limited call (no cost report) holds small, so it does not use the month up.
    let capped = format!("{JOB}budget: {{ monthly_usd: 1 }}\n");
    // The cap is reached while the retry waits: it is refused like any run, dropped and announced.
    let per_run = "budget: { per_run_usd: 0.05 }\n";
    let h = harness(&capped, per_run);
    h.e.store().reserve(spend(&h, "s", 0.9), vec![], false).await.expect("spent");
    h.exec.push(rate_limited());
    let run = h.start().await;
    assert_eq!(h.row_after(&run.id).await.state, "pending", "under the cap: planned");
    h.e.store().reserve(spend(&h, "s2", 0.5), vec![], false).await.expect("spent more");
    h.after(300).await;
    assert_eq!(h.runs().await.len(), 1, "no retry run was made");
    let row = h.row_after(&run.id).await;
    assert!(row.state == "dropped" && row.why.as_deref().is_some_and(|w| w.contains("could not start")), "{row:?}");
    assert_eq!((h.alerts().len(), h.failure_items().await), (1, 1));
    // The cap is reached while the run itself is going: not planned at all, and the alert says why.
    let hold = ScriptedExecutor::holding();
    let h = harness_with(hold.clone(), &capped, per_run);
    hold.push(rate_limited());
    let started = h.e.start_run("job", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..500 {
        if !hold.requests().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.e.store().reserve(spend(&h, "s", 1.2), vec![], false).await.expect("spent");
    hold.release();
    let run = h.settle(&started.id).await;
    assert!(h.e.store().auto_retry_after(&run.id).await.expect("row").is_none());
    assert!(h.alerts().len() == 1 && h.alerts()[0].1.contains("Not retried:"), "{:?}", h.alerts());
}

#[tokio::test]
async fn the_next_run_of_the_automation_makes_a_pending_retry_give_way_and_stops_a_running_one() {
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    // A run starts while the retry waits (a schedule, an event or the owner): only one runs.
    let next =
        h.e.start_run("job", StartRun { trigger: TriggerKind::Schedule, actor: "hangar".into(), ..StartRun::manual(Map::new()) })
            .await
            .expect("starts");
    h.settle(&next.id).await;
    let row = h.row_after(&first.id).await;
    assert_eq!(row.state, "dropped");
    assert!(row.why.as_deref().is_some_and(|w| w.contains("only one run goes at a time")), "{row:?}");
    // The failure it would have retried is announced now, since nothing retries it.
    assert_eq!((h.alerts().len(), h.failure_items().await), (1, 1));
    h.after(3600).await;
    assert_eq!(h.runs().await.len(), 2, "the dropped retry never runs");

    // A retry that is running when the next run starts is stopped; its failure is announced once.
    let hold = ScriptedExecutor::holding();
    let h = harness_with(hold.clone(), JOB, "");
    hold.push(rate_limited());
    hold.release();
    let first = h.start().await;
    h.clock.advance(Duration::from_secs(300));
    h.e.tick().await;
    let retry_id = h.runs().await[1].id.clone();
    for _ in 0..500 {
        if hold.requests().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(h.e.is_active(&retry_id), "the retry is running");
    let next =
        h.e.start_run("job", StartRun { trigger: TriggerKind::Schedule, actor: "hangar".into(), ..StartRun::manual(Map::new()) })
            .await
            .expect("starts");
    let stopped = h.settle(&retry_id).await;
    assert_eq!(stopped.status, RunStatus::Cancelled);
    hold.release();
    h.settle(&next.id).await;
    let row = h.row_after(&first.id).await;
    assert_eq!(row.state, "dropped");
    assert_eq!((h.alerts().len(), h.failure_items().await), (1, 1), "announced once, by the one that stopped it");
}

/// T09-F002: the automatic retry runs on the model of the run it follows.
#[tokio::test]
async fn an_automatic_retry_keeps_the_model_of_the_run_it_follows() {
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.e.start_run("job", StartRun { model: Some("opus".into()), ..StartRun::manual(Map::new()) }).await.expect("starts");
    let first = h.settle(&first.id).await;
    assert_eq!(first.model.as_deref(), Some("opus"));
    h.after(3600).await;
    let runs = h.runs().await;
    assert_eq!(runs.len(), 2, "the retry ran");
    let retry = h.settle(&runs[1].id).await;
    assert_eq!((retry.trigger, retry.agent, retry.model.as_deref()), (TriggerKind::Retry, first.agent, Some("opus")));
}

#[tokio::test]
async fn the_owners_own_retry_takes_over_a_pending_one_without_a_word() {
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    assert!(h.alerts().is_empty());
    let mine = h.e.retry_run(&first.id).await.expect("retries");
    assert_eq!(h.settle(&mine.id).await.status, RunStatus::Succeeded);
    let row = h.row_after(&first.id).await;
    assert_eq!(row.state, "dropped");
    assert!(h.alerts().is_empty(), "the owner is looking at it: no alert");
    h.after(3600).await;
    assert_eq!(h.runs().await.len(), 2, "one retry, the owner's");
}

#[tokio::test]
async fn a_pending_retry_survives_a_restart_and_two_engines_never_run_it_twice() {
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    // A second engine on the same home and database (a restart, or another process): the retry is still there.
    let store = h.e.store().clone();
    let again = ScriptedExecutor::new();
    let sent = Arc::new(Mutex::new(vec![]));
    let (a, b) = (build(h.home.path(), store.clone(), &again, &h.clock, &sent), build(h.home.path(), store, &again, &h.clock, &sent));
    h.clock.advance(Duration::from_secs(300));
    tokio::join!(a.tick(), b.tick());
    let runs = h.runs().await;
    assert_eq!(runs.len(), 2, "one retry, never two");
    h.settle(&runs[1].id).await;
    assert_eq!(again.requests().len(), 1);
    assert_eq!(h.row_after(&first.id).await.state, "started");
}

#[tokio::test]
async fn a_retry_due_long_ago_is_dropped_and_reported_not_run_late() {
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    // Hangar was not running for hours: the news is old.
    h.after(3 * 3600).await;
    assert_eq!(h.runs().await.len(), 1);
    let row = h.row_after(&first.id).await;
    assert!(row.state == "dropped" && row.why.as_deref().is_some_and(|w| w.contains("not running")), "{row:?}");
    assert_eq!((h.alerts().len(), h.failure_items().await), (1, 1));
}

#[tokio::test]
async fn a_retry_that_was_claimed_but_never_started_is_reported_after_a_restart() {
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    // Hangar stopped between claiming the retry and making its run.
    assert!(h.e.store().claim_auto_retry(&first.id, h.clock.now()).await.expect("claim"));
    h.after(60).await;
    assert_eq!(h.row_after(&first.id).await.state, "started", "not reported yet");
    h.after(300).await;
    let row = h.row_after(&first.id).await;
    assert!(row.state == "dropped" && row.why.as_deref().is_some_and(|w| w.contains("stopped before")), "{row:?}");
    assert_eq!(h.alerts().len(), 1);
    assert_eq!(h.runs().await.len(), 1, "and never started late");
}

#[tokio::test]
async fn the_waits_are_settings_and_none_turns_retries_off() {
    let h = harness(JOB, "auto_retry_waits_secs: [10]\n");
    h.exec.push(rate_limited());
    h.exec.push(rate_limited());
    let first = h.start().await;
    assert_eq!(h.row_after(&first.id).await.due_at - h.clock.now(), chrono::Duration::seconds(10));
    h.after(10).await;
    h.settle(&h.runs().await[1].id).await;
    // One wait means one retry: the second failure is the last attempt.
    assert_eq!(h.alerts().len(), 1);
    assert!(h.alerts()[0].1.contains("Retried automatically 1 time first"), "{:?}", h.alerts());
    let off = harness(JOB, "auto_retry_waits_secs: []\n");
    off.exec.push(rate_limited());
    let run = off.start().await;
    assert!(off.e.store().auto_retry_after(&run.id).await.expect("row").is_none());
    assert!(off.alerts().len() == 1 && off.alerts()[0].1.contains("automatic retries are off"), "{:?}", off.alerts());
}

#[tokio::test]
async fn a_timeout_is_retried_only_when_no_tool_was_called() {
    // Before any tool call: nothing was done, so it is a passing cause.
    let h = harness(JOB, "");
    h.exec.push(Err(ExecError::TimedOut));
    let run = h.start().await;
    assert_eq!(h.row_after(&run.id).await.cause, "timeout");
    assert!(h.alerts().is_empty());
    // After one: not retried, and the alert is the usual one.
    let h = harness(JOB, "");
    h.exec.push_transcript(vec![tool_call("ls")]);
    h.exec.push(Err(ExecError::TimedOut));
    let run = h.start().await;
    assert!(h.e.store().auto_retry_after(&run.id).await.expect("row").is_none());
    assert_eq!(h.alerts().len(), 1);
    // A line that cannot be read could hide a call: not retried.
    let h = harness(JOB, "");
    h.exec.push_transcript(vec!["{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_u".into()]);
    h.exec.push(Err(ExecError::TimedOut));
    let run = h.start().await;
    assert!(h.e.store().auto_retry_after(&run.id).await.expect("row").is_none());
}

#[tokio::test]
async fn only_an_ai_tools_run_is_retried_on_a_timeout() {
    let h = harness("name: Job\nexecutor: { type: command, command: [sh, ./run.sh] }\n", "");
    h.exec.push(Err(ExecError::TimedOut));
    let run = h.e.start_run("job", StartRun::manual(Map::new())).await.expect("starts");
    // A command that times out is a script's problem, not a provider's: no agent, no passing cause.
    let run = h.settle(&run.id).await;
    assert!(run.agent.is_none() && run.status == RunStatus::Failed, "{run:?}");
    assert!(h.e.store().auto_retry_after(&run.id).await.expect("row").is_none());
    assert_eq!(h.alerts().len(), 1);
}

/// T11-F003: a command executor gets the run's inputs and event as files, never in its environment, where another
/// process of the owner can read them while it runs.
#[tokio::test]
async fn a_command_executor_gets_inputs_and_event_as_files_not_in_its_environment() {
    let h = harness("name: Job\ninputs: [{ name: topic }]\nexecutor: { type: command, command: [sh, ./run.sh] }\n", "");
    h.exec.push_json(json!({ "summary": "ok" }));
    let inputs = json!({ "topic": "private topic" }).as_object().cloned().unwrap_or_default();
    let event = json!({ "title": "private mail text", "body": "x".repeat(100) });
    let run =
        h.e.start_run("job", StartRun { trigger: TriggerKind::Event, event: Some(event.clone()), ..StartRun::manual(inputs) })
            .await
            .expect("starts");
    h.settle(&run.id).await;
    let req = h.exec.requests().pop().expect("ran");
    for (k, v) in &req.env {
        assert!(!v.contains("private"), "{k} carries run text");
        assert!(!matches!(k.as_str(), "HANGAR_INPUTS" | "HANGAR_EVENT"), "{k} is not given inline");
    }
    let inputs_file = std::fs::read_to_string(&req.env["HANGAR_INPUTS_FILE"]).expect("inputs file");
    assert!(inputs_file.contains("private topic"), "{inputs_file}");
    let event_file = std::fs::read_to_string(&req.env["HANGAR_EVENT_FILE"]).expect("event file");
    assert_eq!(serde_json::from_str::<serde_json::Value>(&event_file).expect("json"), event);
}

#[tokio::test]
async fn an_eval_run_is_never_retried() {
    let h = harness(JOB, "");
    write(h.home.path(), "automations/job/evals/e0.yaml", "inputs: {}\nexpect: { summary: { includes: [ok] } }\n");
    h.e.reload();
    h.exec.push(rate_limited());
    h.e.start_evals("job", &[], "me").await.expect("starts");
    for _ in 0..60_000 {
        let runs = h.e.store().list_runs(RunFilter { include_evals: true, ..Default::default() }).await.expect("runs");
        if runs.iter().any(|r| r.status.is_terminal()) && !runs.iter().any(|r| h.e.is_active(&r.id)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let runs = h.e.store().list_runs(RunFilter { include_evals: true, ..Default::default() }).await.expect("runs");
    assert!(runs.iter().any(|r| r.status == RunStatus::Failed && r.is_eval()), "{runs:?}");
    h.after(3600).await;
    assert!(h.e.store().due_auto_retries(h.clock.now()).await.expect("due").is_empty());
    assert!(h.alerts().is_empty() && h.failure_items().await == 0);
    assert_eq!(h.exec.requests().len(), 1);
}

#[tokio::test]
async fn a_failed_run_saved_without_its_place_in_the_chain_is_still_settled_from_its_row() {
    // Hangar stopped after planning the retry and before saving the run's context: the row alone says where it is.
    let h = harness(JOB, "");
    h.exec.push(Err(ExecError::Failed("broke".into())));
    let run = h.start().await;
    assert!(run.context.auto_retry.is_none());
    let row = hangar_store::AutoRetryRow {
        run_id: run.id.clone(),
        automation_id: "job".into(),
        root_id: run.id.clone(),
        attempt: 1,
        cause: "network".into(),
        due_at: h.clock.now() + chrono::Duration::seconds(60),
        state: "pending".into(),
        why: None,
        new_run_id: None,
        created_at: h.clock.now(),
        settled_at: None,
    };
    assert!(h.e.store().plan_auto_retry(row).await.expect("plan"));
    h.e.set_paused("job", true).await.expect("pauses");
    h.after(60).await;
    let saved = h.e.store().get_run(&run.id).await.expect("run");
    let a = saved.context.auto_retry.expect("the row gave it its place");
    assert_eq!((a.root.as_str(), a.attempt, a.of), (run.id.as_str(), 0, 2));
    assert!(a.not_retried.is_some_and(|w| w.contains("paused")));
    // Its failure was announced at the time (it failed for another reason) and again now that the plan fell through.
    assert_eq!(h.alerts().len(), 2);
}

/// Review of #73, finding 9: an attempt that fails before the link to its run is written still finds the row that
/// was dropped for it, by its place in the chain.
#[tokio::test]
async fn an_attempt_that_fails_before_it_is_linked_still_finds_its_dropped_row() {
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    // The retry was claimed and given way to, and its run is not linked yet.
    assert!(h.e.store().claim_auto_retry(&first.id, h.clock.now()).await.expect("claim"));
    assert!(h.e.store().drop_auto_retry(&first.id, "started", "gave way", h.clock.now()).await.expect("dropped"));
    h.exec.push(rate_limited());
    let auto = hangar_core::model::AutoRetry { root: first.id.clone(), attempt: 1, of: 2, cause: None, not_retried: None };
    let req = StartRun {
        trigger: TriggerKind::Retry,
        actor: "hangar".into(),
        retry_of: Some(first.id.clone()),
        context: hangar_core::model::RunContext { auto_retry: Some(auto), ..Default::default() },
        ..StartRun::manual(Map::new())
    };
    let run = h.settle(&h.e.start_run("job", req).await.expect("starts").id).await;
    assert!(h.e.store().auto_retry_at(&first.id, 2).await.expect("row").is_none(), "no further retry after the chain was given way to");
    assert_eq!(run.context.auto_retry.and_then(|a| a.not_retried).as_deref(), Some("gave way"));
    assert!(h.alerts().is_empty(), "announced when it was given way to, not again: {:?}", h.alerts());
}

/// Finding 4: only a run that is not there is gone. A store that cannot be read leaves the retry pending, and a
/// failure that cannot be read is not dropped with its row.
#[tokio::test]
async fn a_store_that_cannot_be_read_never_drops_a_retry_or_loses_a_failure() {
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    h.e.store().hide_tables(&["runs"], true).await.expect("hidden");
    h.after(300).await;
    h.e.store().hide_tables(&["runs"], false).await.expect("back");
    assert_eq!(h.row_after(&first.id).await.state, "pending", "not taken for a run that is gone");
    assert!(h.alerts().is_empty());
    h.after(1).await;
    assert_eq!(h.runs().await.len(), 2, "and it starts once the store reads again");

    // The same for giving a retry up: a failed run that cannot be read keeps its row, so its failure is announced later.
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    h.e.store().break_run(&first.id).await.expect("unreadable");
    let next = h.e.start_run("job", StartRun::manual(Map::new())).await.expect("starts");
    h.settle(&next.id).await;
    assert_eq!(h.row_after(&first.id).await.state, "pending", "not dropped with its failure unannounced");
    assert!(h.alerts().is_empty());

    // A run that is really gone is dropped without a word.
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    h.e.store().hide_tables(&["runs"], true).await.expect("hidden");
    h.e.store().hide_tables(&["runs"], false).await.expect("back");
    let gone = hangar_store::AutoRetryRow {
        run_id: "never-existed".into(),
        automation_id: "job".into(),
        root_id: "never-existed".into(),
        attempt: 1,
        cause: "network".into(),
        due_at: h.clock.now() + chrono::Duration::seconds(10),
        state: "pending".into(),
        why: None,
        new_run_id: None,
        created_at: h.clock.now(),
        settled_at: None,
    };
    assert!(h.e.store().plan_auto_retry(gone).await.expect("plan"));
    h.after(10).await;
    let row = h.row_after("never-existed").await;
    assert!(row.state == "dropped" && row.why.as_deref() == Some("the failed run is gone"), "{row:?}");
    assert_eq!(h.alerts().len(), 0, "{:?}: nothing to announce for a run that is not there", first.id);
}

/// Finding 5: a retry another Hangar process is running is not overlapped by a new run here.
#[tokio::test]
async fn a_new_run_is_refused_beside_a_retry_another_process_is_running() {
    let hold = ScriptedExecutor::holding();
    let h = harness_with(hold.clone(), JOB, "");
    hold.push(rate_limited());
    hold.release();
    h.start().await;
    h.clock.advance(Duration::from_secs(300));
    h.e.tick().await;
    for _ in 0..500 {
        if hold.requests().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Another process on the same home and database (a foreground `hangar run`): it does not run the retry, so it cannot stop it.
    let other = ScriptedExecutor::new();
    let sent = Arc::new(Mutex::new(vec![]));
    let b = build(h.home.path(), h.e.store().clone(), &other, &h.clock, &sent);
    let refused = b.start_run("job", StartRun::manual(Map::new())).await;
    assert!(matches!(&refused, Err(hangar_engine::EngineError::Conflict(m)) if m.contains("another Hangar process")), "{refused:?}");
    assert!(other.requests().is_empty());
    // The retry finishes, and the way is clear.
    let retry_id = h.runs().await[1].id.clone();
    hold.release();
    h.settle(&retry_id).await;
    assert!(b.start_run("job", StartRun::manual(Map::new())).await.is_ok());
}

/// Finding 6: a claim whose run was made but never linked is linked, not announced as "Hangar stopped".
#[tokio::test]
async fn a_claim_whose_run_was_made_is_linked_and_one_that_was_not_is_announced() {
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    assert!(h.e.store().claim_auto_retry(&first.id, h.clock.now()).await.expect("claim"));
    let auto = hangar_core::model::AutoRetry { root: first.id.clone(), attempt: 1, of: 2, cause: None, not_retried: None };
    let req = StartRun {
        trigger: TriggerKind::Retry,
        actor: "hangar".into(),
        retry_of: Some(first.id.clone()),
        context: hangar_core::model::RunContext { auto_retry: Some(auto), ..Default::default() },
        ..StartRun::manual(Map::new())
    };
    let made = h.e.start_run("job", req).await.expect("starts");
    h.settle(&made.id).await;
    h.after(301).await;
    let row = h.row_after(&first.id).await;
    assert_eq!((row.state.as_str(), row.new_run_id.as_deref()), ("started", Some(made.id.as_str())), "linked");
    assert!(h.alerts().is_empty(), "{:?}", h.alerts());

    // A store that cannot be read says nothing wrongly; with no run made, the loss is announced once it can be.
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    assert!(h.e.store().claim_auto_retry(&first.id, h.clock.now()).await.expect("claim"));
    h.e.store().hide_tables(&["runs"], true).await.expect("hidden");
    h.after(301).await;
    h.e.store().hide_tables(&["runs"], false).await.expect("back");
    assert_eq!(h.row_after(&first.id).await.state, "started");
    assert!(h.alerts().is_empty());
    h.after(1).await;
    let row = h.row_after(&first.id).await;
    assert!(row.state == "dropped" && row.why.as_deref().is_some_and(|w| w.contains("stopped before")), "{row:?}");
    assert_eq!(h.alerts().len(), 1);
}

/// Finding 7: a program the owner wrote may have acted, so it is never retried on its own, and a switch to one
/// while a retry waits cancels it.
#[tokio::test]
async fn a_command_executor_is_never_retried_on_its_own() {
    let h = harness("name: Job\nexecutor: { type: command, command: [sh, ./run.sh] }\n", "");
    h.exec.push(rate_limited());
    let run = h.start().await;
    assert!(h.e.store().auto_retry_after(&run.id).await.expect("row").is_none());
    let alerts = h.alerts();
    assert!(alerts.len() == 1 && alerts[0].1.contains("runs a program you wrote"), "{alerts:?}");

    // Switched to a command executor while a retry waits: judged again when it is due.
    let h = harness(JOB, "");
    h.exec.push(rate_limited());
    let first = h.start().await;
    write(h.home.path(), "automations/job/automation.yaml", "name: Job\nexecutor: { type: command, command: [sh, ./run.sh] }\n");
    h.e.reload();
    h.after(300).await;
    assert_eq!(h.runs().await.len(), 1);
    let row = h.row_after(&first.id).await;
    assert!(row.state == "dropped" && row.why.as_deref().is_some_and(|w| w.contains("may now act")), "{row:?}");
    assert_eq!(h.alerts().len(), 1);
}
