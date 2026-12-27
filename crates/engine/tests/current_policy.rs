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

/// #88: the page says a waiting draft's action is now never, so Approve is not offered for what would be refused.
#[tokio::test]
async fn a_waiting_draft_whose_action_is_now_never_is_shown_as_never() {
    let h = harness(LOG, "name: Vote\npermissions: { default: approve }\n", |_| {});
    let log = h.home.path().join("sent.log");
    let id = run_held(&h, &log).await;
    h.exec.release();
    settle(&h.engine, &id).await;
    let d = drafts(&h).await.remove(0);
    assert_eq!(d.status, DraftStatus::Pending);
    let before = h.engine.draft_shown(&d).await;
    assert!(!before.never, "approve: nothing to say");
    write(h.home.path(), "automations/vote/automation.yaml", "name: Vote\npermissions: { default: approve, log: never }\n");
    h.engine.reload();
    let after = h.engine.draft_shown(&d).await;
    assert!(after.never, "its action is never now");
    assert_ne!(h.engine.draft_seen(&d).await, hangar_core::seen::draft(&d, &before), "a page drawn before the change is stale");
    assert!(serde_json::to_value(&after).expect("json")["never"].as_bool().unwrap_or(false), "the view carries it");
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

/// An agent action with no undo window, so an approval is carried out at once.
const AGENT: &str = "reply:\n  name: Reply\n  type: agent\n  connector: gmail\n  find: [mcp__g__search]\n  send: mcp__g__reply\n  verify: mcp__g__get\n  undo_secs: 0\n  instructions: Reply to dev@example.org.\n";

/// A run that proposes one `reply` draft (with `delivery`), then ends; returns that draft.
async fn pending_reply(h: &H, delivery: serde_json::Value) -> hangar_core::model::Draft {
    h.exec.push_json(
        json!({ "summary": "Done.", "outcome": "findings", "drafts": [{ "action": "reply", "body": "ok", "delivery": delivery }] }),
    );
    let run = h.engine.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the run to reach the tool", || h.exec.requests().len() == 1).await;
    h.exec.release();
    settle(&h.engine, &run.id).await;
    let d = drafts(h).await;
    assert_eq!((d.len(), d[0].status), (1, DraftStatus::Pending));
    d[0].clone()
}

fn gmail_removed(h: &H) {
    write(h.home.path(), "connectors.yaml", "other:\n  name: Other\n  levels:\n    read: [mcp__o__get]\n");
    h.engine.reload();
}

fn gmail(r: &Path) {
    write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search, mcp__g__get]\n    write: [mcp__g__reply]\n");
}

#[tokio::test]
async fn a_connector_removed_before_the_owner_approves_means_the_send_does_not_happen() {
    let h = harness(AGENT, "name: Vote\npermissions: { default: approve }\n", gmail);
    let d = pending_reply(&h, json!({ "to": ["dev@example.org"] })).await;
    gmail_removed(&h);
    // A delivery run for the removed connector would wait on the held tool: that is a failure, not a hang.
    let decided = tokio::time::timeout(Duration::from_secs(15), h.engine.approve_draft(&d.id, hangar_engine::drafts::DraftEdit::default()));
    let done = decided.await.expect("the refusal is immediate, no delivery run is waited for").expect("decided");
    assert_eq!(h.exec.requests().len(), 1, "no delivery run was started for the removed connector");
    let outcome = done.outcome.as_deref().unwrap_or_default();
    assert!(outcome.contains("connector `gmail` is no longer defined") && outcome.contains("Nothing was sent"), "{outcome}");
    assert_ne!(done.status, DraftStatus::Sent);
    let stored = h.engine.store().get_draft(&d.id).await.expect("draft");
    assert_eq!((stored.status, stored.outcome), (done.status, done.outcome));
}

#[tokio::test]
async fn a_removed_connectors_verify_tool_is_never_granted_to_a_check_run() {
    let h = harness(AGENT, "name: Vote\npermissions: { default: approve, reply: auto }\n", gmail);
    h.exec.push_json(json!({ "summary": "Done.", "outcome": "findings", "drafts": [
        { "action": "reply", "body": "ok", "delivery": { "message_id": "m1", "to": ["dev@example.org"] } }
    ] }));
    let run = h.engine.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the run to reach the tool", || h.exec.requests().len() == 1).await;
    // The connector is removed while the run goes on; its automatic draft names a message to check.
    gmail_removed(&h);
    h.exec.release();
    settle(&h.engine, &run.id).await;
    assert_eq!(h.exec.requests().len(), 1, "no check run was spawned: the verify tool of a removed connector is not granted");
    let d = drafts(&h).await;
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].status, DraftStatus::Pending, "an unchecked automatic send waits for the owner");
    let why = d[0].delivery.as_ref().and_then(|t| t.unchecked.as_deref()).unwrap_or_default();
    assert!(why.contains("no longer defined"), "the check says why it was not run: {why}");
}

async fn audit_actions(h: &H, draft_id: &str) -> Vec<String> {
    let filter = hangar_store::AuditFilter { subject: Some(format!("draft:{draft_id}")), ..Default::default() };
    h.engine.store().list_audit(filter).await.expect("audit").into_iter().map(|e| e.action).collect()
}

/// Two automatic drafts of one slow action: the owner changes the action's policy while the first is
/// being carried out, and the second must not go out under the old one (#64).
async fn second_of_two_slow_drafts(after: &str) -> (H, std::path::PathBuf, std::path::PathBuf, Vec<hangar_core::model::Draft>) {
    // The command marks when it has started: from then on the first send is under way, past the read of the policy that
    // an automatic send makes just before it goes (#64), which a reload before then would rightly turn against it too.
    let slow = "slow:\n  name: Slow\n  type: command\n  command: [sh, -c, 'touch \"$0.started\"; sleep 2; cat >> \"$0\"', '{target}']\n  stdin: body\n";
    let h = harness(slow, "name: Vote\npermissions: { default: approve, slow: auto }\n", |_| {});
    let (one, two) = (h.home.path().join("one.log"), h.home.path().join("two.log"));
    h.exec.push_json(json!({ "summary": "Done.", "outcome": "findings", "drafts": [
        { "action": "slow", "target": one.display().to_string(), "body": "first" },
        { "action": "slow", "target": two.display().to_string(), "body": "second" }
    ] }));
    let run = h.engine.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the run to reach the tool", || h.exec.requests().len() == 1).await;
    h.exec.release();
    let started = one.with_extension("log.started");
    until("the first send to start", || started.exists()).await;
    write(h.home.path(), "automations/vote/automation.yaml", after);
    h.engine.reload();
    settle(&h.engine, &run.id).await;
    let all = drafts(&h).await;
    (h, one, two, all)
}

#[tokio::test]
async fn an_automatic_draft_after_the_first_waits_when_its_action_is_switched_to_approve_meanwhile() {
    let (_h, one, two, all) = second_of_two_slow_drafts("name: Vote\npermissions: { default: approve }\n").await;
    let second = all.iter().find(|d| d.body == "second").expect("second");
    assert_eq!(second.status, DraftStatus::Pending, "{:?}", second.outcome);
    assert!(second.outcome.as_deref().is_some_and(|o| o.contains("set to approve now")), "{:?}", second.outcome);
    assert!(one.exists() && !two.exists(), "the first, already under way, was sent; the second was not");
    let audited = audit_actions(&_h, &second.id).await;
    assert!(audited.contains(&"draft.waiting".to_string()), "{audited:?}");
}

#[tokio::test]
async fn an_automatic_draft_after_the_first_is_refused_when_its_action_is_switched_to_never_meanwhile() {
    let (_h, one, two, all) = second_of_two_slow_drafts("name: Vote\npermissions: { default: approve, slow: never }\n").await;
    let second = all.iter().find(|d| d.body == "second").expect("second");
    assert_eq!(second.status, DraftStatus::Rejected, "{:?}", second.outcome);
    assert!(second.outcome.as_deref().is_some_and(|o| o.contains("set to never now")), "{:?}", second.outcome);
    assert!(one.exists() && !two.exists(), "the first, already under way, was sent; the second was not");
    let audited = audit_actions(&_h, &second.id).await;
    assert!(audited.contains(&"draft.refused".to_string()), "{audited:?}");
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

/// An automatic reply whose delivery names a message to check, with the check run held at the tool. While it
/// is held the owner changes the definitions (`change`); then it is released. The decision to send must read the
/// definitions as they are after the check, not before it (#64: one decision, one read, taken after the check).
async fn auto_reply_changed_during_its_check(automation: &str, change: impl FnOnce(&H)) -> (H, hangar_core::model::Draft) {
    let h = harness(AGENT, automation, gmail);
    h.exec.push_json(json!({ "summary": "Done.", "outcome": "findings", "drafts": [
        { "action": "reply", "body": "ok", "delivery": { "message_id": "m1", "to": ["dev@example.org"] } }
    ] }));
    h.exec.push_json(json!({ "summary": "done" }));
    let run = h.engine.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the run to reach the tool", || h.exec.requests().len() == 1).await;
    h.exec.release();
    until("the delivery check to reach the tool", || h.exec.requests().len() == 2).await;
    change(&h);
    h.engine.reload();
    h.exec.release();
    settle(&h.engine, &run.id).await;
    let d = drafts(&h).await;
    assert_eq!(d.len(), 1);
    assert_eq!(h.exec.requests().len(), 2, "nothing was sent: no delivery run followed the check");
    let draft = d[0].clone();
    (h, draft)
}

#[tokio::test]
async fn a_policy_switched_to_approve_while_the_delivery_is_checked_makes_the_send_wait_for_the_owner() {
    let auto = "name: Vote\npermissions: { default: approve, reply: auto }\n";
    let (h, d) = auto_reply_changed_during_its_check(auto, |h| {
        write(h.home.path(), "automations/vote/automation.yaml", "name: Vote\npermissions: { default: approve }\n");
    })
    .await;
    assert_eq!(d.status, DraftStatus::Pending);
    assert_eq!(d.outcome.as_deref(), Some(hangar_engine::drafts::POLICY_CHANGED_APPROVE), "the new policy decided, not the check's result");
    assert!(audit_actions(&h, &d.id).await.contains(&"draft.waiting".to_string()));
}

#[tokio::test]
async fn a_policy_switched_to_never_while_the_delivery_is_checked_refuses_the_send() {
    let auto = "name: Vote\npermissions: { default: approve, reply: auto }\n";
    let (h, d) = auto_reply_changed_during_its_check(auto, |h| {
        write(h.home.path(), "automations/vote/automation.yaml", "name: Vote\npermissions: { default: approve, reply: never }\n");
    })
    .await;
    assert_eq!(d.status, DraftStatus::Rejected);
    assert_eq!(d.outcome.as_deref(), Some(hangar_engine::drafts::POLICY_CHANGED_NEVER));
    assert!(audit_actions(&h, &d.id).await.contains(&"draft.refused".to_string()));
}

#[tokio::test]
async fn a_contract_tightened_while_the_delivery_is_checked_blocks_the_send() {
    let auto = "name: Vote\npermissions: { default: approve, reply: auto }\n";
    let (_h, d) = auto_reply_changed_during_its_check(auto, |h| {
        write(h.home.path(), "actions.yaml", &format!("{AGENT}  contract: {{ max_chars: 1 }}\n"));
    })
    .await;
    assert_ne!(d.status, DraftStatus::Sent);
    let outcome = d.outcome.as_deref().unwrap_or_default();
    assert!(
        outcome.contains("contract") || outcome.contains("characters") || outcome.contains("Refused"),
        "the tightened contract decided: {outcome}"
    );
    assert!(!outcome.contains("could not check the message"), "not the check's result: {outcome}");
}

#[test]
fn an_error_type_is_in_scope_for_the_helpers_above() {
    // Keeps the import used when a test above is edited out.
    let _ = EngineError::Invalid(String::new());
}
