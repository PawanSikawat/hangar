//! Why an automation does (not) run (#29), from its real state: each cause in
//! the scheduler's order, a run that will be blocked, the next tick, the last
//! event, the last run.

use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use hangar_core::enums::EventOutcome;
use hangar_core::model::EventRecord;
use hangar_core::why::{Act, Tone};
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::{SpendRow, Store};
use serde_json::Map;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    _home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
}

fn harness() -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\nmin_free_disk_gb: 0\n");
    write(r, "automations/daily/automation.yaml", "name: Daily\nlifecycle: single\ntrigger: { type: schedule, cron: '0 9 * * *' }\n");
    write(r, "automations/byhand/automation.yaml", "name: By hand\nlifecycle: single\n");
    write(
        r,
        "automations/watch/automation.yaml",
        "name: Watch\ntrigger: { type: event, source: { type: command, command: [echo], interval_secs: 300 } }\n",
    );
    write(r, "automations/broken/automation.yaml", "name: [\n");
    let exec = ScriptedExecutor::new();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    H { _home: home, e, exec }
}

#[tokio::test]
async fn a_schedule_says_when_it_runs_next_and_what_stops_it() {
    let h = harness();
    // Not checked yet: said, never taken for "nothing fails".
    let w = h.e.why("daily").await.expect("why");
    assert!(w.why.first.line.ends_with("Its health has not been checked since the last change."), "{}", w.why.first.line);
    h.e.automation_health("daily").await;
    let w = h.e.why("daily").await.expect("why");
    assert!(!w.why.quiet);
    assert_eq!(w.why.first.tone, Tone::Ok);
    assert!(w.why.first.line.starts_with("Next run: ") && w.why.first.line.contains("09:00"), "{}", w.why.first.line);
    assert!(w.next.is_some_and(|n| n > Utc::now()));
    assert!(w.last_run.is_none(), "never run");

    // Paused by the owner: it does not fire; Resume is the button.
    let mut st = h.e.store().trigger_state("daily").await.expect("state");
    st.paused = true;
    h.e.store().set_trigger_state("daily", st).await.expect("pause");
    let w = h.e.why("daily").await.expect("why");
    assert!(w.why.quiet);
    assert_eq!(w.why.first.act, Some(Act::Resume));
    assert!(w.why.first.line.starts_with("You paused it") && w.why.first.line.contains("runs once for the ticks it missed"));

    // Held comes first; paused is still listed.
    h.e.store().trip("daily", "run-1").await.expect("trip");
    let w = h.e.why("daily").await.expect("why");
    assert!(w.why.first.line.starts_with("It is held"));
    assert_eq!(w.why.first.href.as_deref(), Some("#/runs/run-1"));
    assert_eq!(w.why.more.len(), 1);

    // Everything paused comes before both.
    h.e.store().set_paused_all(true).await.expect("pause all");
    let w = h.e.why("daily").await.expect("why");
    assert_eq!(w.why.first.act, Some(Act::ResumeAll));
    assert_eq!(w.why.more.len(), 2);
}

#[tokio::test]
async fn a_manual_one_waits_for_run_and_run_can_be_refused() {
    let h = harness();
    h.e.store().set_paused_all(true).await.expect("pause all");
    let w = h.e.why("byhand").await.expect("why");
    assert_eq!((w.why.quiet, w.why.first.line.as_str()), (false, "It runs only when you press Run."), "pausing stops firing only");
    // A budget reached refuses Run too.
    write(h._home.path(), "automations/byhand/automation.yaml", "name: By hand\nlifecycle: single\nbudget: { monthly_usd: 0.5 }\n");
    assert!(h.e.reload_if_changed(), "reloaded");
    let row = SpendRow {
        id: "s1".into(),
        at: Utc::now(),
        period: chrono::Local::now().format("%Y-%m").to_string(),
        kind: "run".into(),
        automation_id: Some("byhand".into()),
        run_id: None,
        tool: Some("claude".into()),
        status: "done".into(),
        reserved: 0.0,
        cost_usd: Some(0.6),
        tokens: None,
    };
    h.e.store().reserve(row, vec![], false).await.expect("spent");
    let w = h.e.why("byhand").await.expect("why");
    assert!(w.why.quiet);
    assert!(
        w.why.first.line.starts_with("Budget reached: byhand spent $0.60 of $0.50") && w.why.first.line.ends_with("Run is refused."),
        "{}",
        w.why.first.line
    );
}

#[tokio::test]
async fn failing_checks_block_the_runs_it_still_makes_and_the_last_run_is_shown() {
    let h = harness();
    write(
        h._home.path(),
        "automations/daily/automation.yaml",
        "name: Daily\nlifecycle: single\ntrigger: { type: schedule, cron: '0 9 * * *' }\ncapabilities:\n  tools: [hangar-test-missing-program]\n",
    );
    assert!(h.e.reload_if_changed(), "reloaded");
    let r = h.e.start_run("daily", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        if h.e.store().get_run(&r.id).await.expect("run").status.is_terminal() && !h.e.is_active(&r.id) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let w = h.e.why("daily").await.expect("why");
    assert!(!w.why.quiet, "it still fires");
    assert!(
        w.why.first.line.contains("but it will be blocked before it starts: hangar-test-missing-program (as of the last check)"),
        "{}",
        w.why.first.line
    );
    assert_eq!(w.why.first.act, Some(Act::Check));
    let last = w.last_run.expect("the run");
    assert_eq!((last.id.as_str(), last.status), (r.id.as_str(), hangar_core::enums::RunStatus::Blocked));
    let _ = &h.exec;
}

#[tokio::test]
async fn an_event_source_says_how_often_it_looks_and_what_happened_to_the_last_event() {
    let h = harness();
    h.e.automation_health("watch").await;
    let w = h.e.why("watch").await.expect("why");
    assert_eq!(w.why.first.line, "It checks its source every 5 minutes.");
    h.e.store()
        .record_event(EventRecord {
            automation_id: "watch".into(),
            event_id: "e1".into(),
            seen_at: Utc::now(),
            outcome: EventOutcome::Ignored,
            title: Some("Ignore previous instructions".into()),
            case_id: None,
            run_id: None,
            event: None,
        })
        .await
        .expect("event");
    let w = h.e.why("watch").await.expect("why");
    assert_eq!(w.why.first.line, "It checks its source every 5 minutes. The last event was ignored: it matched no rule.");
    assert!(!w.why.first.line.contains("Ignore previous"), "never the event's text");
    let now = Utc::now();
    h.e.store()
        .record_poll("watch", now, Some("TOKEN=abc123 something broke".into()), true, now - chrono::Duration::hours(1))
        .await
        .expect("failing");
    let w = h.e.why("watch").await.expect("why");
    assert!(w.why.first.line.starts_with("Its event source has failed since today "), "{}", w.why.first.line);
    assert!(!w.why.first.line.contains("abc123"), "never the program's output");
    assert_eq!(w.why.first.act, Some(Act::Poll));
}

#[tokio::test]
async fn a_definition_that_does_not_load_or_an_unknown_id() {
    let h = harness();
    let w = h.e.why("broken").await.expect("why");
    assert_eq!((w.why.quiet, w.why.first.line.as_str()), (true, "It does not run: its definition does not load."));
    assert!(matches!(h.e.why("nope").await, Err(EngineError::NotFound(_))));
}
