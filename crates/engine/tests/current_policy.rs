//! What a run executes from, and what may leave (#64): a run executes from the definitions as they are when it
//! starts executing, but every decision about what may leave reads the owner's current definitions at the moment of
//! the decision, so an edit made while a run was going applies to that run's drafts.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::*;
use hangar_core::model::Run;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::{DraftFilter, Store};
use serde_json::{Map, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    home: tempfile::TempDir,
    engine: Engine,
    exec: ScriptedExecutor,
}

const LOG: &str = "log:\n  name: Log\n  type: command\n  command: [sh, -c, 'cat >> \"$0\"; echo logged', '{target}']\n  stdin: body\n";

fn harness(actions: &str, automation: &str, extra: impl FnOnce(&Path)) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\nmax_concurrent_runs: 1\n");
    write(r, "actions.yaml", actions);
    write(r, "automations/vote/automation.yaml", automation);
    extra(r);
    let exec = ScriptedExecutor::holding();
    let engine = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(engine.registry().problems.is_empty(), "{:#?}", engine.registry().problems);
    H { home, engine, exec }
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

async fn settle(e: &Engine, id: &str) -> Run {
    for _ in 0..1000 {
        let r = e.store().get_run(id).await.expect("run");
        if r.status.is_terminal() && !e.is_active(id) {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("run {id} did not finish");
}

const AUTOMATION: &str = "name: Vote\npermissions: { default: approve, log: auto }\n";

/// Start a run that has reached the executor, and is held there. Returns the run's id.
async fn run_held(h: &H, log: &Path) -> String {
    h.exec.push_json(json!({
        "summary": "Done.",
        "outcome": "findings",
        "drafts": [{ "action": "log", "target": log.display().to_string(), "body": "auto-logged" }]
    }));
    let run = h.engine.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the run to reach the tool", || h.exec.requests().len() == 1).await;
    run.id
}

async fn drafts(h: &H) -> Vec<hangar_core::model::Draft> {
    h.engine.store().list_drafts(DraftFilter::default()).await.expect("drafts")
}

#[tokio::test]
async fn a_policy_left_at_auto_still_sends_so_the_tests_below_mean_something() {
    let h = harness(LOG, AUTOMATION, |_| {});
    let log = h.home.path().join("sent.log");
    let id = run_held(&h, &log).await;
    h.exec.release();
    settle(&h.engine, &id).await;
    assert!(log.exists(), "unchanged definitions: the auto draft is carried out");
}

#[tokio::test]
async fn an_action_switched_to_approve_while_the_run_went_on_makes_its_draft_wait() {
    let h = harness(LOG, AUTOMATION, |_| {});
    let log = h.home.path().join("sent.log");
    let id = run_held(&h, &log).await;
    write(h.home.path(), "automations/vote/automation.yaml", "name: Vote\npermissions: { default: approve }\n");
    h.engine.reload();
    h.exec.release();
    settle(&h.engine, &id).await;
    assert!(!log.exists(), "nothing was carried out under the old definitions");
    let d = drafts(&h).await;
    assert_eq!((d.len(), d[0].status, d[0].policy), (1, DraftStatus::Pending, Policy::Approve), "it waits for the owner");
}

#[tokio::test]
async fn an_action_switched_to_never_while_the_run_went_on_is_refused() {
    let h = harness(LOG, AUTOMATION, |_| {});
    let log = h.home.path().join("sent.log");
    let id = run_held(&h, &log).await;
    write(h.home.path(), "automations/vote/automation.yaml", "name: Vote\npermissions: { default: approve, log: never }\n");
    h.engine.reload();
    h.exec.release();
    settle(&h.engine, &id).await;
    assert!(!log.exists());
    let d = drafts(&h).await;
    assert_eq!((d.len(), d[0].policy), (1, Policy::Never));
    assert_ne!(d[0].status, DraftStatus::Sent);
}

#[tokio::test]
async fn a_contract_tightened_while_the_run_went_on_blocks_the_draft_that_breaks_it() {
    let h = harness(LOG, AUTOMATION, |_| {});
    let log = h.home.path().join("sent.log");
    let id = run_held(&h, &log).await;
    write(h.home.path(), "actions.yaml", &format!("{LOG}  contract: {{ max_chars: 3 }}\n"));
    h.engine.reload();
    assert!(h.engine.registry().problems.is_empty(), "{:#?}", h.engine.registry().problems);
    h.exec.release();
    settle(&h.engine, &id).await;
    assert!(!log.exists(), "the draft breaks the contract as it is now");
    let d = drafts(&h).await;
    assert_eq!(d.len(), 1);
    assert_ne!(d[0].status, DraftStatus::Sent);
}

#[tokio::test]
async fn an_action_removed_while_the_run_went_on_is_never_carried_out_under_the_old_one() {
    let h = harness(LOG, AUTOMATION, |_| {});
    let log = h.home.path().join("sent.log");
    let id = run_held(&h, &log).await;
    write(h.home.path(), "actions.yaml", "other:\n  name: Other\n  type: manual\n");
    h.engine.reload();
    h.exec.release();
    settle(&h.engine, &id).await;
    assert!(!log.exists());
    let d = drafts(&h).await;
    assert_eq!(d.len(), 1);
    assert_ne!(d[0].status, DraftStatus::Sent);
    assert_eq!(d[0].policy, Policy::Never, "an action that is gone is refused, not run");
}

#[tokio::test]
async fn a_connector_removed_before_the_owner_approves_means_the_send_does_not_happen() {
    let agent =
        "reply:\n  name: Reply\n  type: agent\n  connector: gmail\n  send: mcp__g__reply\n  instructions: Reply to dev@example.org.\n";
    let h = harness(agent, "name: Vote\npermissions: { default: approve }\n", |r| {
        write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    write: [mcp__g__reply]\n");
    });
    h.exec.push_json(json!({ "summary": "Done.", "outcome": "findings", "drafts": [{ "action": "reply", "body": "ok" }] }));
    let run = h.engine.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the run to reach the tool", || h.exec.requests().len() == 1).await;
    h.exec.release();
    settle(&h.engine, &run.id).await;
    let d = drafts(&h).await;
    assert_eq!((d.len(), d[0].status), (1, DraftStatus::Pending));
    write(h.home.path(), "connectors.yaml", "other:\n  name: Other\n  levels:\n    read: [mcp__o__get]\n");
    h.engine.reload();
    let _ = h.engine.approve_draft(&d[0].id, hangar_engine::drafts::DraftEdit::default()).await;
    assert_eq!(h.exec.requests().len(), 1, "no delivery run was started for the removed connector");
    let after = h.engine.store().get_draft(&d[0].id).await.expect("draft");
    assert_ne!(after.status, DraftStatus::Sent);
}

#[tokio::test]
async fn a_run_executes_from_the_definitions_at_the_moment_it_starts_not_when_it_was_queued() {
    let granted = tempfile::tempdir().expect("granted folder");
    let g = granted.path().display().to_string();
    let job = |instructions: &str, caps: &str| {
        format!("name: Job\nlifecycle: single\nsteps: [{{ title: Look, instructions: \"{instructions}\" }}]\n{caps}")
    };
    let h = harness(LOG, AUTOMATION, |r| {
        write(r, "automations/job/automation.yaml", &job("Old instructions.", &format!("capabilities:\n  paths: {{ \"{g}\": write }}\n")));
    });
    // The first run holds the only slot; the second waits for it.
    h.exec.push_json(json!({ "summary": "First.", "outcome": "clean" }));
    h.exec.push_json(json!({ "summary": "Second.", "outcome": "clean" }));
    let first = h.engine.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the first run to reach the tool", || h.exec.requests().len() == 1).await;
    let second = h.engine.start_run("job", StartRun::manual(Map::new())).await.expect("queued");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(h.exec.requests().len(), 1, "it waits for the slot");
    // The owner changes the automation and revokes its grant while it waits.
    write(h.home.path(), "automations/job/automation.yaml", &job("New instructions.", ""));
    h.engine.reload();
    h.exec.release();
    settle(&h.engine, &first.id).await;
    until("the second run to reach the tool", || h.exec.requests().len() == 2).await;
    let req = &h.exec.requests()[1];
    assert!(req.prompt.contains("New instructions.") && !req.prompt.contains("Old instructions."), "{}", req.prompt);
    assert!(!req.grants.writable().any(|p| p.starts_with(granted.path())), "a grant revoked while it waited is not in effect");
    h.exec.release();
    settle(&h.engine, &second.id).await;
}

#[test]
fn an_error_type_is_in_scope_for_the_helpers_above() {
    // Keeps the import used when a test above is edited out.
    let _ = EngineError::Invalid(String::new());
}
