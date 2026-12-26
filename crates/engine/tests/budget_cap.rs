//! A monthly cap bounds what Claude calls may spend (#88 A03-F001, R11-F004): a call with no cap of its own
//! reserves a share of what the month leaves (the remainder over `max_concurrent_runs`), so runs going together fit
//! and never pass the cap between them; one that does not fit waits for a reservation; "Budget reached" is for a
//! month really spent; a call cut off before its cost report counts at its share.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_engine::executor::{ExecError, ExecOutput, Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Clock, Engine};
use hangar_store::Store;
use serde_json::Map;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn harness(exec: &ScriptedExecutor, settings: &str) -> (tempfile::TempDir, Engine) {
    harness_on(exec, settings, Clock::system())
}

fn harness_on(exec: &ScriptedExecutor, settings: &str, clock: Clock) -> (tempfile::TempDir, Engine) {
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", &format!("notifications: false\nclaude_binary: sh\n{settings}"));
    for id in ["a", "b"] {
        write(home.path(), &format!("automations/{id}/automation.yaml"), &format!("name: {id}\n"));
    }
    let e = Engine::builder(home.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .clock(clock)
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    (home, e)
}

async fn settle(e: &Engine, id: &str) -> hangar_core::model::Run {
    for _ in 0..200_000 {
        let r = e.store().get_run(id).await.expect("run");
        if r.status.is_terminal() && !e.is_active(id) {
            return r;
        }
        tokio::task::yield_now().await;
    }
    panic!("run {id} did not finish");
}

async fn totals(e: &Engine) -> hangar_store::Totals {
    e.store().spend_totals(&Clock::system().period(), None).await.expect("totals")
}

async fn in_flight(exec: &ScriptedExecutor, n: usize) {
    for _ in 0..200_000 {
        if exec.requests().len() >= n {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(exec.requests().len(), n, "calls in flight");
}

fn cap_of(exec: &ScriptedExecutor, i: usize) -> Option<f64> {
    exec.requests()[i].spec.max_budget_usd()
}

fn reported(cost: f64) -> Result<ExecOutput, ExecError> {
    Ok(ExecOutput { structured: Some(serde_json::json!({ "summary": "s" })), cost_usd: Some(cost), ..ExecOutput::default() })
}

async fn budget_items(e: &Engine) -> usize {
    let all = e.store().list_items(hangar_store::ItemFilter::default()).await.expect("items");
    all.iter().filter(|i| i.title.starts_with("Budget")).count()
}

#[tokio::test]
async fn runs_going_together_under_a_monthly_cap_each_get_a_share_and_none_is_refused() {
    let exec = ScriptedExecutor::holding();
    let (_home, e) = harness(&exec, "budget: { monthly_usd: 10 }\n");
    exec.push(reported(0.5));
    exec.push(reported(0.5));
    let first = e.start_run("a", StartRun::manual(Map::new())).await.expect("starts");
    let second = e.start_run("b", StartRun::manual(Map::new())).await.expect("a second run is not refused");
    in_flight(&exec, 2).await;
    // Each is handed half of the month: together they cannot pass the cap.
    assert_eq!((cap_of(&exec, 0), cap_of(&exec, 1)), (Some(5.0), Some(5.0)));
    // What they hold is shown apart from what is spent, and raises no "Budget reached" or 80% notice.
    let t = totals(&e).await;
    assert_eq!((t.usd, t.held, t.calls), (0.0, 10.0, 2));
    assert_eq!(budget_items(&e).await, 0);
    exec.release();
    exec.release();
    settle(&e, &first.id).await;
    settle(&e, &second.id).await;
    let t = totals(&e).await;
    assert_eq!((t.usd, t.held, t.calls), (1.0, 0.0, 2));
    assert_eq!(budget_items(&e).await, 0, "nothing was reached, held money is not spend");
}

fn held_row(id: &str, period: String, reserved: f64) -> hangar_store::SpendRow {
    hangar_store::SpendRow {
        id: id.into(),
        at: chrono::Utc::now(),
        period,
        kind: "triage".into(),
        automation_id: None,
        run_id: None,
        tool: Some("claude".into()),
        status: "pending".into(),
        reserved,
        cost_usd: None,
        tokens: None,
    }
}

#[tokio::test]
async fn a_call_that_does_not_fit_waits_for_a_reservation_instead_of_being_refused() {
    let clock = Clock::manual();
    let exec = ScriptedExecutor::holding();
    let (_home, e) = harness_on(&exec, "budget: { monthly_usd: 10 }\n", clock.clone());
    exec.push(reported(1.0));
    exec.push(reported(1.0));
    let first = e.start_run("a", StartRun::manual(Map::new())).await.expect("starts");
    in_flight(&exec, 1).await;
    // Another call (a triage, say) holds $3 beside it: the second run's share does not fit yet.
    e.store().reserve(held_row("other", clock.period(), 3.0), vec![], false).await.expect("held");
    let second = e.start_run("b", StartRun::manual(Map::new())).await.expect("queued, not refused");
    // The waiter's timers (its timeout and its poll) exist only once the reservation came back Full: no clock to race.
    clock.until_timers(2).await;
    assert_eq!(exec.requests().len(), 1, "it waits for room");
    assert_eq!(budget_items(&e).await, 0, "waiting is not a reached budget");
    exec.release();
    settle(&e, &first.id).await;
    // a settled at $1: b is handed what is free beside the $3 still held, not refused.
    in_flight(&exec, 2).await;
    assert_eq!(cap_of(&exec, 1), Some(4.5));
    exec.release();
    assert_eq!(settle(&e, &second.id).await.status, hangar_core::enums::RunStatus::Succeeded);
}

#[tokio::test]
async fn room_freed_by_another_process_wakes_a_waiting_call_and_the_wait_counts_against_its_timeout() {
    let clock = Clock::manual();
    let exec = ScriptedExecutor::new();
    let (_home, e) = harness_on(&exec, "budget: { monthly_usd: 10 }\n", clock.clone());
    exec.push(reported(0.5));
    // A foreground process holds the whole month; this engine's store is the same ledger, but settling there never
    // notifies this engine.
    e.store().reserve(held_row("other", clock.period(), 10.0), vec![], false).await.expect("held");
    let run = e.start_run("a", StartRun::manual(Map::new())).await.expect("queued");
    clock.until_timers(2).await;
    let before = clock.timers_started();
    clock.advance(Duration::from_secs(100));
    clock.until_started(before + 1).await;
    assert!(exec.requests().is_empty(), "still held: it keeps waiting");
    e.store().settle_spend("other", Some(1.0), None).await.expect("settled elsewhere");
    clock.advance(Duration::from_secs(2));
    assert_eq!(settle(&e, &run.id).await.status, hangar_core::enums::RunStatus::Succeeded);
    assert_eq!(exec.requests().len(), 1, "the poll saw the room");
    // It waited 102 s of its 2 h: the tool is given what is left, so the whole call stays within `timeout_secs`.
    assert_eq!(exec.requests()[0].timeout, Duration::from_secs(2 * 60 * 60 - 102));
}

#[tokio::test]
async fn a_month_with_less_left_than_a_run_can_use_is_reached_not_started_on_a_sliver() {
    let exec = ScriptedExecutor::new();
    let (_home, e) = harness(&exec, "budget: { monthly_usd: 10, per_run_usd: 20 }\n");
    exec.push(reported(9.9));
    settle(&e, &e.start_run("a", StartRun::manual(Map::new())).await.expect("starts").id).await;
    // $0.10 is left: a share of that cannot get through one turn.
    let next = e.start_run("b", StartRun::manual(Map::new())).await.expect("queued");
    let failed = settle(&e, &next.id).await.error.unwrap_or_default();
    assert!(failed.contains("Budget reached"), "{failed}");
    assert_eq!(exec.requests().len(), 1, "no tool was started with a sliver of budget");
}

#[tokio::test]
async fn a_call_waiting_for_budget_gives_up_at_its_timeout_and_can_be_stopped() {
    let clock = Clock::manual();
    let exec = ScriptedExecutor::holding();
    let (_home, e) = harness_on(&exec, "budget: { monthly_usd: 10 }\n", clock.clone());
    let hold = held_row("other", clock.period(), 10.0);
    e.store().reserve(hold, vec![], false).await.expect("held");
    let timed = e.start_run("a", StartRun::manual(Map::new())).await.expect("queued");
    let stopped = e.start_run("b", StartRun::manual(Map::new())).await.expect("queued");
    // Each waiter has two timers: its timeout and its poll.
    clock.until_timers(4).await;
    e.cancel_run(&stopped.id).await.expect("stop");
    assert_eq!(settle(&e, &stopped.id).await.status, hangar_core::enums::RunStatus::Cancelled);
    clock.advance(Duration::from_secs(24 * 3600));
    let r = settle(&e, &timed.id).await;
    assert_eq!(r.status, hangar_core::enums::RunStatus::Failed);
    assert!(r.error.as_deref().is_some_and(|m| m.contains("Waited for budget")), "{:?}", r.error);
    assert!(exec.requests().is_empty(), "no tool call was made");
    assert_eq!(budget_items(&e).await, 0);
    assert_eq!(totals(&e).await.skipped, 1);
}

#[tokio::test]
async fn a_call_cut_off_before_its_cost_report_counts_at_its_share_only() {
    let exec = ScriptedExecutor::new();
    let (_home, e) = harness(&exec, "budget: { monthly_usd: 10 }\n");
    exec.push(Err(ExecError::TimedOut));
    settle(&e, &e.start_run("a", StartRun::manual(Map::new())).await.expect("starts").id).await;
    let t = totals(&e).await;
    assert_eq!((t.usd, t.held, t.unknown), (5.0, 0.0, 1), "a timeout may have spent what the tool was told it could, a share");
    assert_eq!(cap_of(&exec, 0), Some(5.0));
    // The month is not used up: the next run goes, with a share of what is left.
    exec.push(reported(0.1));
    settle(&e, &e.start_run("b", StartRun::manual(Map::new())).await.expect("not refused").id).await;
    assert_eq!(cap_of(&exec, 1), Some(2.5));
    assert_eq!(budget_items(&e).await, 0);
}

#[tokio::test]
async fn a_month_really_spent_is_refused_as_budget_reached() {
    let exec = ScriptedExecutor::new();
    let (_home, e) = harness(&exec, "budget: { monthly_usd: 1 }\n");
    exec.push(reported(1.2));
    settle(&e, &e.start_run("a", StartRun::manual(Map::new())).await.expect("starts").id).await;
    let next = e.start_run("b", StartRun::manual(Map::new())).await.expect_err("the month is spent");
    assert!(next.to_string().contains("Budget reached") && next.to_string().contains("spent $1.20 of $1.00"), "{next}");
    assert_eq!(exec.requests().len(), 1);
}

/// #88 A03-F002: "one required item and one notification per cap per month" is a unique claim, not a read of the audit log
/// before a write: starts racing on a spent month make one item.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn starts_racing_on_a_spent_month_make_one_budget_item() {
    let exec = ScriptedExecutor::new();
    let (_home, e) = harness(&exec, "budget: { monthly_usd: 1 }\n");
    exec.push(reported(2.0));
    settle(&e, &e.start_run("a", StartRun::manual(Map::new())).await.expect("starts").id).await;
    let tasks: Vec<_> = (0..16)
        .map(|_| {
            let e = e.clone();
            tokio::spawn(async move { e.start_run("b", StartRun::manual(Map::new())).await.is_err() })
        })
        .collect();
    for t in tasks {
        assert!(t.await.expect("task"), "refused");
    }
    assert_eq!(budget_items(&e).await, 1);
    let told = e.store().list_audit(hangar_store::AuditFilter::default()).await.expect("audit");
    assert_eq!(told.iter().filter(|a| a.action == "budget.reached").count(), 1);
}

/// #88 R11-F006: a ledger that cannot be read refuses what a cap would have stopped, and counts nothing as room.
#[tokio::test]
async fn a_ledger_that_cannot_be_read_stops_runs_under_a_cap_and_none_without_one() {
    let exec = ScriptedExecutor::new();
    let (_home, e) = harness(&exec, "budget: { monthly_usd: 10 }\n");
    e.store().hide_tables(&["spend"], true).await.expect("hide");
    let err = e.start_run("a", StartRun::manual(Map::new())).await.expect_err("refused");
    assert!(err.to_string().contains("spend ledger could not be read"), "{err}");
    assert!(e.over_budget(Some("a")).await.is_some_and(|r| r.message.contains("could not be read")));
    assert_eq!(budget_items(&e).await, 0, "no 'Budget reached' item for a ledger nobody could read");
    assert!(exec.requests().is_empty(), "no call was made");
    // No cap anywhere: nothing to enforce, so the run goes ahead (its spend cannot be recorded).
    let exec = ScriptedExecutor::new();
    let (_home, e) = harness(&exec, "");
    e.store().hide_tables(&["spend"], true).await.expect("hide");
    exec.push(reported(0.1));
    let run = e.start_run("a", StartRun::manual(Map::new())).await.expect("no cap: starts");
    settle(&e, &run.id).await;
    assert_eq!(exec.requests().len(), 1);
}

/// #88 review (runner2-3): the month's notice is claimed together with its item, so a save that fails (the failing
/// database an unreadable ledger points to) does not use the notice up: the next tick tells the owner once it can.
#[tokio::test]
async fn an_unreadable_ledger_notice_that_could_not_be_saved_is_made_on_the_next_tick() {
    let exec = ScriptedExecutor::new();
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\nbudget: { monthly_usd: 10 }\n");
    write(home.path(), "automations/a/automation.yaml", "name: a\ntrigger: { type: schedule, cron: \"* * * * *\", catch_up: skip }\n");
    let clock = Clock::manual();
    let e = Engine::builder(home.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .clock(clock.clone())
        .build()
        .expect("engine");
    e.store().hide_tables(&["spend"], true).await.expect("hide");
    e.store().fail_writes(&["action_items"], true).await.expect("full disk");
    clock.advance(Duration::from_secs(120));
    e.tick().await;
    e.store().fail_writes(&["action_items"], false).await.expect("space again");
    for _ in 0..2 {
        clock.advance(Duration::from_secs(120));
        e.tick().await;
    }
    let all = e.store().list_items(hangar_store::ItemFilter::default()).await.expect("items");
    assert_eq!(all.iter().filter(|i| i.title == "Spend ledger unreadable").count(), 1, "{all:#?}");
}

/// #88 review (runner-budget-3): a ledger that cannot be read halts every scheduled start under a cap, and the owner is told
/// in the Inbox, once for the month, however many automations it stops and however many ticks pass.
#[tokio::test]
async fn an_unreadable_ledger_halting_scheduled_starts_raises_one_item() {
    let exec = ScriptedExecutor::new();
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\nbudget: { monthly_usd: 10 }\n");
    for id in ["a", "b"] {
        write(
            home.path(),
            &format!("automations/{id}/automation.yaml"),
            &format!("name: {id}\ntrigger: {{ type: schedule, cron: \"* * * * *\", catch_up: skip }}\n"),
        );
    }
    let clock = Clock::manual();
    let e = Engine::builder(home.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .clock(clock.clone())
        .build()
        .expect("engine");
    e.store().hide_tables(&["spend"], true).await.expect("hide");
    for _ in 0..3 {
        clock.advance(Duration::from_secs(120));
        e.tick().await;
    }
    let all = e.store().list_items(hangar_store::ItemFilter::default()).await.expect("items");
    let told: Vec<_> = all.iter().filter(|i| i.title == "Spend ledger unreadable").collect();
    assert_eq!(told.len(), 1, "{all:#?}");
    assert!(told[0].detail.contains("could not be read") && told[0].automation_id.is_none());
    let audit = e.store().list_audit(hangar_store::AuditFilter::default()).await.expect("audit");
    assert_eq!(audit.iter().filter(|a| a.action == "budget.unreadable").count(), 1);
    assert!(exec.requests().is_empty(), "nothing started");
    // No "Budget reached" item for a ledger nobody could read.
    assert_eq!(budget_items(&e).await, 0);
}
