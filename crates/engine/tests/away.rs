//! Away mode (#71): nothing waiting is decided by being away, runs and drafts on autopilot go on, stale-case
//! reminders wait for the return, and Today tells the return as one list.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Duration as Dur, Utc};
use hangar_core::enums::{CaseStatus, DraftStatus};
use hangar_core::model::{Case, Run, new_id};
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Clock, Engine, EngineError};
use hangar_store::{DraftFilter, ItemFilter, Store};
use serde_json::{Map, json};

/// Back now, naming the period running (an ending that names none is refused).
async fn end(h: &H) {
    let episode = h.e.away_state().expect("state").expect("a period").episode;
    h.e.end_away(Some(&episode)).await.expect("back");
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
    notes: RecordingNotifier,
    clock: Clock,
}

fn harness() -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(
        r,
        "actions.yaml",
        "reply:\n  name: Reply\n  type: manual\nlog:\n  name: Log\n  type: command\n  command: [sh, -c, 'cat >> \"$0\"; echo logged', '{target}']\n  stdin: body\n",
    );
    write(r, "automations/vote/automation.yaml", "name: Vote\npermissions: { default: approve, log: auto }\n");
    write(
        r,
        "automations/discuss/automation.yaml",
        "name: Discuss\ntrigger:\n  type: event\n  source: { type: command, command: [cat, ev.jsonl] }\n  match: { title: '^\\[DISCUSS\\]' }\nlifecycle:\n  case: one thread\n  done_when: a decision is posted\n  stale_after_days: 14\n",
    );
    let exec = ScriptedExecutor::new();
    let notes = RecordingNotifier::default();
    let clock = Clock::system();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(notes.clone()))
        .clock(clock.clone())
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, exec, notes, clock }
}

async fn settle(e: &Engine, id: &str) -> Run {
    for _ in 0..60_000 {
        let r = e.store().get_run(id).await.expect("run");
        if r.status.is_terminal() && !e.is_active(id) {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("run {id} did not finish");
}

#[tokio::test]
async fn runs_and_autopilot_drafts_go_on_and_nothing_waiting_is_decided() {
    let h = harness();
    let log = h.home.path().join("sent.log");
    h.e.set_away(h.clock.now() + Dur::days(3), true, None).await.expect("away");
    h.exec.push_json(json!({
        "summary": "Checked.", "outcome": "findings", "findings": [],
        "drafts": [
            { "action": "reply", "subject": "Re: vote", "body": "+1" },
            { "action": "log", "target": log.display().to_string(), "body": "auto-logged" }
        ]
    }));
    let run = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("a run starts while away");
    let run = settle(&h.e, &run.id).await;
    assert_eq!(run.status, hangar_core::enums::RunStatus::Succeeded);
    let drafts = h.e.store().list_drafts(DraftFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("drafts");
    let by = |a: &str| drafts.iter().find(|d| d.action == a).expect("draft").clone();
    assert_eq!(by("log").status, DraftStatus::Sent, "the draft on auto went out on its own");
    assert_eq!(std::fs::read_to_string(&log).expect("written"), "auto-logged");
    assert_eq!(by("reply").status, DraftStatus::Pending, "the one that needs you was not approved by being away");
    // Being away is not heard by this Mac for what would only interrupt.
    assert!(!h.notes.sent.lock().expect("lock").iter().any(|(t, _)| t.starts_with("Approval needed")), "held, not shown");
    // Nothing is decided later either: a pass in the middle of the period changes no draft.
    h.e.send_digests_at(chrono::Local::now()).await;
    assert_eq!(h.e.store().get_draft(&by("reply").id).await.expect("draft").status, DraftStatus::Pending);
}

#[tokio::test]
async fn a_held_automation_stays_held_while_away_and_after() {
    let h = harness();
    h.e.store().trip("vote", "r1").await.expect("held");
    h.e.set_away(h.clock.now() + Dur::days(1), true, None).await.expect("away");
    let blocked = h.e.start_run("vote", StartRun::manual(Map::new())).await;
    assert!(matches!(&blocked, Err(EngineError::Conflict(m)) if m.contains("held after possible prompt injection")), "{blocked:?}");
    end(&h).await;
    h.e.send_digests_at(chrono::Local::now()).await;
    assert_eq!(h.e.store().held_automations().await.expect("holds").len(), 1, "being away never released it");
    assert!(h.e.start_run("vote", StartRun::manual(Map::new())).await.is_err());
}

#[tokio::test]
async fn stale_case_reminders_are_not_raised_while_away_and_come_back_on_return() {
    let h = harness();
    let then = Utc::now() - Dur::days(20);
    let case = Case {
        id: new_id(),
        automation_id: "discuss".into(),
        key: "thread".into(),
        title: "[DISCUSS] Topic".into(),
        url: None,
        status: CaseStatus::Active,
        created_at: then,
        updated_at: then,
        closed: None,
        deadline: None,
        flag: None,
    };
    h.e.store().save_case(case.clone()).await.expect("case");
    h.e.set_away(h.clock.now() + Dur::days(3), true, None).await.expect("away");
    assert_eq!(h.e.check_stale_cases().await, 0, "no reminder while away");
    let items =
        || async { h.e.store().list_items(ItemFilter { case_id: Some(case.id.clone()), ..Default::default() }).await.expect("items") };
    assert!(items().await.is_empty());
    end(&h).await;
    assert_eq!(h.e.check_stale_cases().await, 1, "it comes back on return");
    assert_eq!(items().await.len(), 1);
}

#[tokio::test]
async fn today_tells_the_return_as_one_list_until_the_owner_has_looked() {
    let h = harness();
    let log = h.home.path().join("sent.log");
    let before = h.clock.now() - Dur::hours(1);
    h.e.set_away(h.clock.now() + Dur::days(3), true, None).await.expect("away");
    // While away: the banner's facts, and the page is otherwise as it was.
    let t = h.e.today_since(Some(before), true).await;
    let away = t.away.expect("away");
    assert_eq!((away.state, away.critical_through), ("on", true));
    // A run finishes and one draft goes out on its own while away, another waits with a deadline.
    h.exec.push_json(json!({
        "summary": "Checked.", "outcome": "findings", "findings": [],
        "drafts": [
            { "action": "reply", "subject": "Re: vote", "body": "+1" },
            { "action": "log", "target": log.display().to_string(), "body": "auto-logged" }
        ]
    }));
    let run = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    let run = settle(&h.e, &run.id).await;
    let mut done = h.e.store().get_run(&run.id).await.expect("run");
    done.deadline = Some(hangar_core::model::Deadline { at: Utc::now() + Dur::days(2), what: "the vote closes".into() });
    h.e.store().save_run(done).await.expect("deadline");
    end(&h).await;
    // The owner last looked before the period began: the list counts from when they left, in the return's order.
    let t = h.e.today_since(Some(before), true).await;
    let away = t.away.expect("back");
    assert_eq!((away.state, away.ended_early), ("back", true));
    assert!(t.since < before + Dur::hours(2) && t.since <= away.started_at, "counted from when they left");
    let kinds: Vec<&str> = t.news.lines.iter().map(|l| l.kind).collect();
    assert_eq!(kinds.first(), Some(&"auto_sent"), "what went out on its own comes first: {kinds:?}");
    let draft = t.now.lines.iter().find(|l| l.kind == "draft").expect("the waiting draft");
    assert!(draft.deadline.is_some() && draft.deadline_when.is_some(), "it carries the deadline that puts it first");
    assert_eq!(t.now.lines.first().map(|l| l.kind), Some("draft"), "a draft with a deadline is first");
    // Once they have looked after the return, it is the ordinary page again.
    let later = h.e.today_since(Some(Utc::now() + Dur::minutes(1)), true).await;
    assert!(later.away.is_none());
}
