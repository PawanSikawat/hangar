//! Send unless you stop it (#75): a draft of a trusted action goes out after its delay unless the owner stops it, through
//! the approval gate; every exclusion waits in the Inbox; the countdown never runs out unseen; a stop, an approval and
//! an undo each end it once; and each draft sent this way counts toward earned autopilot.
//!
//! The engine's clock is a manual one the test moves; passes are called by the test, never waited for. Time the engine
//! is watching passes in small steps with a pass each (`run_for`, like the scheduler's tick); a jump with no pass in
//! between is time Hangar was not running.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use hangar_core::alerts::{ChannelKind, Kind as AlertKind, Secret};
use hangar_core::analyse::SignalKind;
use hangar_core::enums::{Closure, DraftStatus, Policy, RunStatus, TriggerKind};
use hangar_core::friction::Kind;
use hangar_core::model::{AuditEntry, DeliveryTarget, Draft, Run, new_id};
use hangar_core::tune::SuggestionStatus;
use hangar_engine::alerts::RecordingSender;
use hangar_engine::deliver::Deliver;
use hangar_engine::drafts::DraftEdit;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::remote::Origin;
use hangar_engine::runner::StartRun;
use hangar_engine::{Clock, Engine, EngineError};
use hangar_store::{AuditFilter, Countdown, Store};
use serde_json::{Map, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

const ACTIONS: &str = "\
reply:
  name: Reply
  type: agent
  connector: gmail
  send: mcp__g__reply
  destination: [thread_id]
  undo_secs: 30
  instructions: Reply.
log:
  name: Log
  type: agent
  connector: gmail
  send: mcp__g__reply
  destination: [thread_id]
  undo_secs: 3600
  instructions: Reply.
  contract: { max_chars: 120 }
solo:
  name: Solo
  type: agent
  connector: gmail
  send: mcp__g__reply
  destination: [thread_id]
  undo_secs: 3600
  instructions: Reply.
  review_alone: true
locked:
  name: Locked
  type: agent
  connector: gmail
  send: mcp__g__reply
  destination: [thread_id]
  undo_secs: 3600
  instructions: Reply.
  never_auto: true
nowait:
  name: No wait
  type: agent
  connector: gmail
  send: mcp__g__reply
  undo_secs: 0
  instructions: Reply.
outbox:
  name: Outbox
  type: agent
  connector: gmail
  draft: mcp__g__draft
  instructions: Draft.
hand:
  name: By hand
  type: manual
private:
  name: Private
  type: agent
  connector: gmail
  send: mcp__g__reply
  destination: [thread_id]
  undo_secs: 3600
  instructions: Reply.
  never_remote: true
purge:
  name: Purge
  type: agent
  connector: gmail
  send: mcp__g__delete
  destination: [thread_id]
  undo_secs: 3600
  instructions: Delete.
search:
  name: Search
  type: agent
  connector: gmail
  find: [mcp__g__search]
  send: mcp__g__reply
  destination: [thread_id]
  undo_secs: 3600
  instructions: Reply.
";
const CONNECTORS: &str = "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search]\n    write: [mcp__g__reply]\n    draft: [mcp__g__draft]\n    destructive: [mcp__g__delete]\n";
const TARGET: &str = "example/lumen#7";
const FILE: &str = "\
name: Digest
permissions: { default: approve }
send_after:
  log: { delay: 30m, contract: { max_chars: 100, targets: [\"example/lumen#7\"] } }
  solo: { delay: 30m }
  locked: { delay: 30m }
  private: { delay: 30m, contract: { targets: [\"example/lumen#7\"] } }
  purge: { delay: 30m }
  search: { delay: 30m }
  reply: { delay: 30m, contract: { to: [\"dev@example.org\"] } }
";
const PLAIN: &str = "name: Digest\npermissions: { default: approve }\n";

struct H {
    home: tempfile::TempDir,
    notes: RecordingNotifier,
    e: Engine,
    exec: ScriptedExecutor,
    sender: RecordingSender,
    clock: Clock,
}

fn harness() -> H {
    harness_with(FILE, RecordingNotifier::showing())
}

fn harness_with(file: &str, notes: RecordingNotifier) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: true\nclaude_binary: sh\nfriction_log: true\n");
    write(r, "actions.yaml", ACTIONS);
    write(r, "connectors.yaml", CONNECTORS);
    write(r, "automations/digest/automation.yaml", file);
    write(r, "automations/shadowy/automation.yaml", &file.replace("name: Digest", "name: Shadowy\nshadow: 3"));
    let exec = ScriptedExecutor::new();
    let sender = RecordingSender::answering(200);
    let clock = Clock::manual();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(notes.clone()))
        .alert_sender(Arc::new(sender.clone()))
        .clock(clock.clone())
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, notes, e, exec, sender, clock }
}

/// Time Hangar was not watching: a stop, a laptop asleep.
fn advance(h: &H, secs: u64) {
    h.clock.advance(Duration::from_secs(secs));
}

/// Time Hangar is watching: the scheduler's passes, every 30 seconds. Returns how many drafts it sent.
async fn run_for(h: &H, secs: u64) -> usize {
    let mut sent = 0;
    for _ in 0..secs / 30 {
        advance(h, 30);
        sent += h.e.pass_countdowns().await;
    }
    sent
}

fn base_run(h: &H, automation: &str) -> Run {
    let at = h.clock.now();
    Run {
        id: new_id(),
        automation_id: automation.into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: "Digest".into(),
        status: RunStatus::Succeeded,
        closure: Closure::Closed,
        summary: None,
        error: None,
        inputs: json!({}),
        event: None,
        findings: vec![],
        cost_usd: None,
        agent: None,
        model: None,
        tokens: None,
        steps: vec![],
        deadline: None,
        context: Default::default(),
        created_at: at,
        started_at: Some(at),
        finished_at: Some(at),
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
    }
}

/// A draft written to the store directly, as a run leaves one.
async fn make(h: &H, automation: &str, action: &str, body: &str, status: DraftStatus) -> Draft {
    let at = h.clock.now();
    make_at(h, automation, action, body, status, at, (status != DraftStatus::Pending).then_some(at)).await
}

/// [`make`] for a draft made at `at` and decided at `decided`.
async fn make_at(
    h: &H,
    automation: &str,
    action: &str,
    body: &str,
    status: DraftStatus,
    at: chrono::DateTime<Utc>,
    decided: Option<chrono::DateTime<Utc>>,
) -> Draft {
    let mut run = base_run(h, automation);
    run.created_at = at;
    run.started_at = Some(at);
    run.finished_at = Some(at);
    let run_id = run.id.clone();
    h.e.store().save_run(run).await.expect("run");
    let agent = matches!(action, "reply" | "purge" | "search");
    let mut d = Draft {
        id: new_id(),
        run_id,
        automation_id: automation.into(),
        action: action.into(),
        target: (!agent).then(|| TARGET.to_string()),
        subject: Some("Weekly digest".into()),
        body: body.into(),
        rationale: None,
        policy: Policy::Approve,
        status,
        outcome: None,
        created_at: at,
        decided_at: decided,
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: false,
        page: None,
    };
    // A reply to people the run named; the action that searches the mailbox names nobody.
    if agent && action != "search" {
        d.delivery = Some(DeliveryTarget { to: vec!["dev@example.org".into()], ..Default::default() });
    }
    let hash = h.e.registry().actions.get(action).map(|a| a.fingerprint());
    h.e.store().save_draft_for(d.clone(), hash).await.expect("draft");
    d
}

/// A waiting draft with a countdown row, whose place is known (an earlier draft went there).
async fn waiting(h: &H, action: &str, body: &str) -> Draft {
    make(h, "digest", action, "earlier", DraftStatus::Sent).await;
    let d = make(h, "digest", action, body, DraftStatus::Pending).await;
    h.e.register_countdown(&d).await;
    d
}

/// A run of `digest` that proposes one `log` draft, as the scheduler's would; the draft once its run ended. Its place
/// is known. The approval notification is raised by then (and delivered or not, as the home is set up).
async fn propose(h: &H, body: &str) -> Draft {
    make(h, "digest", "log", "earlier", DraftStatus::Sent).await;
    h.exec
        .push_json(json!({ "summary": "s", "drafts": [{ "action": "log", "target": TARGET, "subject": "Weekly digest", "body": body }] }));
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    until("the run to end", || async { h.e.store().get_run(&run.id).await.expect("run").status.is_terminal() && !h.e.is_active(&run.id) })
        .await;
    h.e.store().list_drafts(Default::default()).await.expect("drafts").into_iter().find(|d| d.run_id == run.id).expect("its draft")
}

async fn row(h: &H, d: &Draft) -> Countdown {
    h.e.store().countdown(&d.id).await.expect("read").expect("a countdown")
}

async fn state(h: &H, d: &Draft) -> String {
    row(h, d).await.state
}

async fn draft(h: &H, d: &Draft) -> Draft {
    h.e.store().get_draft(&d.id).await.expect("draft")
}

/// The bodies of the drafts that have left the Inbox (gone, or waiting out their undo window) since the seeded ones.
async fn logged(h: &H) -> String {
    let gone = [DraftStatus::Sending, DraftStatus::Approved, DraftStatus::Sent, DraftStatus::Drafted];
    let all = h.e.store().list_drafts(Default::default()).await.expect("drafts");
    all.into_iter().filter(|d| d.body != "earlier" && gone.contains(&d.status)).map(|d| d.body).collect()
}

/// A send that waited out its undo window: the draft is Sent.
async fn settle(h: &H, d: &Draft) {
    let mut x = draft(h, d).await;
    let was = x.status;
    x.status = DraftStatus::Sent;
    x.decided_at = Some(h.clock.now());
    h.e.store().update_draft(x, was).await.expect("settled");
}

/// The owner opens a draft in the Inbox, as the page draws it: it names the fingerprint it holds.
async fn open(h: &H, d: &Draft) -> hangar_engine::send_after::SeenAnswer {
    let seen = h.e.draft_seen(&draft(h, d).await).await;
    h.e.note_seen_in_inbox(&d.id, &seen).await.expect("opened")
}

/// A transcript in which the send tool was called once and answered.
fn delivered_once() -> Vec<String> {
    vec![
        json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1", "name": "mcp__g__reply", "input": {}}]}}).to_string(),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "is_error": false, "content": "msg-1"}]}}).to_string(),
    ]
}

/// What was asked of the AI tool to send (a delivery carries the approver), as the tool got it: the proposing runs are not.
fn sends(h: &H) -> Vec<hangar_engine::executor::ExecRequest> {
    h.exec.requests().into_iter().filter(|r| r.approver.is_some()).collect()
}

/// The undo window of a draft in it ends and its delivery runs, if it goes: the AI tool is asked once per send.
async fn let_deliveries_run(h: &H) {
    for _ in 0..3 {
        advance(h, 3601);
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

async fn audits(h: &H, prefix: &str) -> Vec<AuditEntry> {
    h.e.store().list_audit(AuditFilter { action_prefix: Some(prefix.into()), limit: Some(500), ..Default::default() }).await.expect("audit")
}

async fn friction(h: &H) -> Vec<hangar_core::friction::Event> {
    h.e.friction_flush().await;
    h.e.store().friction_since(Utc::now() - chrono::Duration::days(1)).await.expect("friction")
}

async fn until<F: std::future::Future<Output = bool>>(what: &str, f: impl Fn() -> F) {
    for _ in 0..60_000 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

/// A countdown that has started: its draft, told on this computer.
async fn running(h: &H, action: &str, body: &str) -> Draft {
    let d = waiting(h, action, body).await;
    h.e.note_delivered(&d.id, "macos", None).await;
    assert_eq!(state(h, &d).await, "running");
    d
}

/// The owner's own approval in the Inbox, against what they saw.
async fn approve(h: &H, d: &Draft) {
    let seen = h.e.draft_seen(&draft(h, d).await).await;
    h.e.decide_draft_via(&d.id, DraftEdit::default(), Deliver::Send, Origin { via: hangar_core::remote::Via::Inbox, expect: Some(seen) })
        .await
        .expect("approved");
}

// ---- the happy path, through the real flow ---------------------------------------------------

#[tokio::test]
async fn a_trusted_actions_draft_is_sent_after_the_delay_through_the_approval_gate() {
    let h = harness();
    let d = propose(&h, "Digest ready").await;
    // It waits as any draft does. A desktop notification was shown and starts nothing; opening it in the Inbox does.
    assert_eq!(d.status, DraftStatus::Pending);
    until("the alert", || async { !h.notes.sent.lock().expect("notes").is_empty() }).await;
    assert_eq!(state(&h, &d).await, "awaiting", "a desktop notification is only handed to the operating system");
    open(&h, &d).await;
    let c = row(&h, &d).await;
    assert_eq!((c.state.as_str(), c.delivered_via.as_deref(), c.delay_secs), ("running", Some("inbox"), 1800));
    assert_eq!(c.due_at, Some(h.clock.now() + chrono::Duration::seconds(1800)));
    // Not before its time, however many passes.
    assert_eq!(run_for(&h, 29 * 60).await, 0);
    assert_eq!(draft(&h, &d).await.status, DraftStatus::Pending);
    assert_eq!(logged(&h).await, "");
    // At its time it goes, once, as Hangar's send and never as the owner's decision, against what was shown.
    assert_eq!(run_for(&h, 60).await, 1);
    assert_eq!(h.e.pass_countdowns().await, 0, "a second pass finds nothing to send");
    assert_eq!(draft(&h, &d).await.status, DraftStatus::Sending, "it waits out its undo window as an approval's does");
    assert_eq!(logged(&h).await, "Digest ready");
    assert_eq!(state(&h, &d).await, "sent");
    let approved = audits(&h, "draft.sending").await;
    let mine = approved.iter().find(|a| a.subject == format!("draft:{}", d.id)).expect("approved");
    assert_eq!((mine.actor.as_str(), mine.detail["channel"].as_str()), ("hangar", Some("countdown")));
    assert_eq!(audits(&h, "countdown.sent").await.len(), 1);
    // Nothing has reached the AI tool yet (the undo window is open); once it ends, exactly one send goes, with the text shown.
    assert!(sends(&h).is_empty());
    h.exec.push_transcript(delivered_once());
    let_deliveries_run(&h).await;
    run_for(&h, 7200).await;
    let made = sends(&h);
    assert_eq!(made.len(), 1, "one send request");
    assert!(made[0].prompt.contains("Digest ready"), "it carries the text that was shown: {}", made[0].prompt);
    let f = friction(&h).await;
    assert_eq!(f.iter().filter(|e| e.kind == Kind::CountdownSent).count(), 1);
    assert!(!f.iter().any(|e| e.kind == Kind::DraftDecided), "a send nobody stopped is not a decision of the owner's");
    // It counts toward earned autopilot as an unchanged approval.
    let signals = h.e.store().signals("automation:digest", Utc::now() - chrono::Duration::days(1)).await.expect("signals");
    assert!(signals.iter().any(|s| s.kind == SignalKind::DraftAsWritten && s.draft_id.as_deref() == Some(d.id.as_str())), "{signals:?}");
}

// ---- stop, approve, undo ---------------------------------------------------------------------

#[tokio::test]
async fn stop_turns_it_into_an_ordinary_waiting_draft_and_only_once() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    run_for(&h, 600).await;
    let stopped = h.e.stop_countdown(&d.id).await.expect("stopped");
    assert_eq!(stopped.status, DraftStatus::Pending);
    assert_eq!(state(&h, &d).await, "stopped");
    assert!(matches!(h.e.stop_countdown(&d.id).await, Err(EngineError::Conflict(m)) if m.contains("already stopped")));
    // Its time passes and nothing goes.
    assert_eq!(run_for(&h, 3600).await, 0);
    assert_eq!(draft(&h, &d).await.status, DraftStatus::Pending);
    assert_eq!(logged(&h).await, "");
    // Stopped, it is never sent to the tool either: not after its time, and not by anything later.
    h.exec.push_transcript(delivered_once());
    let_deliveries_run(&h).await;
    assert!(sends(&h).is_empty(), "a stopped countdown reached the tool: {}", sends(&h).len());
    let f = friction(&h).await;
    let stop = f.iter().find(|e| e.kind == Kind::CountdownStopped).expect("a stop is counted");
    assert_eq!(stop.duration_ms, Some(600_000), "how long it had counted");
    // It is an ordinary draft now: the owner's own approval sends it and counts as a decision.
    approve(&h, &d).await;
    assert_eq!(logged(&h).await, "Digest ready");
    assert!(friction(&h).await.iter().any(|e| e.kind == Kind::DraftDecided));
    // A draft with no countdown cannot be stopped.
    let plain = make(&h, "digest", "log", "x", DraftStatus::Pending).await;
    assert!(matches!(h.e.stop_countdown(&plain.id).await, Err(EngineError::Conflict(m)) if m.contains("no countdown")));
}

#[tokio::test]
async fn approve_sends_at_once_and_ends_the_countdown() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    run_for(&h, 60).await;
    approve(&h, &d).await;
    assert_eq!((state(&h, &d).await.as_str(), logged(&h).await.as_str()), ("approved", "Digest ready"));
    // Its time comes and nothing is sent twice.
    assert_eq!(run_for(&h, 3600).await, 0);
    assert_eq!(logged(&h).await, "Digest ready");
    // A rejection ends it too.
    let r = running(&h, "log", "Another").await;
    h.e.reject_draft(&r.id, None).await.expect("rejected");
    assert_eq!(state(&h, &r).await, "ended");
    assert_eq!(row(&h, &r).await.why.as_deref(), Some("you rejected it"));
}

#[tokio::test]
async fn a_stop_cannot_take_a_send_already_made_and_the_draft_is_sent_once_whoever_wins() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    run_for(&h, 1740).await;
    advance(&h, 60);
    // The send has been claimed (the countdown is `firing`): a Stop is too late, and says so.
    assert!(h.e.store().claim_countdown_fire(&d.id, h.clock.now()).await.expect("claimed"));
    assert!(matches!(h.e.stop_countdown(&d.id).await, Err(EngineError::Conflict(m)) if m.contains("being sent")));
    // A pass leaves a send in progress alone.
    assert_eq!(h.e.pass_countdowns().await, 0);
    // A send that was never made (a stop cut it off) is not sent unseen later: it waits for the owner.
    advance(&h, 3600);
    h.e.pass_countdowns().await;
    assert_eq!((state(&h, &d).await.as_str(), draft(&h, &d).await.status), ("ended", DraftStatus::Pending));
    assert_eq!(logged(&h).await, "");
    // The owner decided first: the countdown finds nothing to send.
    let e = running(&h, "log", "Second").await;
    run_for(&h, 1740).await;
    approve(&h, &e).await;
    assert_eq!(run_for(&h, 120).await, 0);
    assert_eq!(logged(&h).await, "Second", "once");
    // Once at the tool, too: the owner's send is the only one, and nothing was made of the countdown's claim that was cut off.
    h.exec.push_transcript(delivered_once());
    let_deliveries_run(&h).await;
    let made = sends(&h);
    assert_eq!(made.len(), 1, "the owner's approval reached the tool once, and no countdown sent it again");
    assert!(made[0].prompt.contains("Second") && !made.iter().any(|r| r.prompt.contains("Digest ready")));
}

// ---- every exclusion waits -------------------------------------------------------------------

/// `d`'s countdown ended for `why`: the draft waits in the Inbox and nothing went, however long it is left.
async fn waits(h: &H, d: &Draft, why: &str) {
    h.e.note_delivered(&d.id, "macos", None).await;
    run_for(h, 3600).await;
    let c = row(h, d).await;
    assert_eq!(c.state, "ended", "{why}: {c:?}");
    assert!(c.why.as_deref().is_some_and(|w| w.contains(why)), "{why}: {:?}", c.why);
    assert_eq!(draft(h, d).await.status, DraftStatus::Pending, "{why}: it waits in the Inbox");
    assert_eq!(logged(h).await, "", "{why}: nothing went");
}

#[tokio::test]
async fn every_exclusion_waits_in_the_inbox() {
    let h = harness();
    // A review-alone, a never-auto, and a destructive action.
    for (action, why) in [("solo", "review_alone"), ("locked", "never_auto"), ("purge", "destructive")] {
        let d = waiting(&h, action, "Digest ready").await;
        waits(&h, &d, why).await;
    }
    // An action that would search the mailbox for the message it replies to.
    let d = waiting(&h, "search", "Reply").await;
    waits(&h, &d, "search the mailbox").await;
    // An action nobody could send this way is never offered it either: by hand, or only an outbox draft.
    assert_eq!(h.e.check_send_afters().await, 0);
    // Over the entry's own contract (the action's allows 120 characters, the entry 100).
    let d = waiting(&h, "log", &"x".repeat(110)).await;
    waits(&h, &d, "outside what goes this way").await;
    // Over the action's own contract.
    let d = waiting(&h, "log", &"x".repeat(200)).await;
    waits(&h, &d, "contract").await;
    // To somebody new: nothing earlier went there.
    let mut d = make(&h, "digest", "log", "Digest ready", DraftStatus::Pending).await;
    d.target = Some("example/other#9".into());
    h.e.store().update_draft(d.clone(), DraftStatus::Pending).await.expect("saved");
    h.e.register_countdown(&d).await;
    waits(&h, &d, "has not sent this action to before").await;
    // Where it goes could not be checked.
    let d = waiting(&h, "reply", "Reply").await;
    let unchecked =
        DeliveryTarget { to: vec!["dev@example.org".into()], unchecked: Some("could not read it".into()), ..Default::default() };
    h.e.store().set_delivery(&d.id, &unchecked).await.expect("saved");
    waits(&h, &d, "not checked where it goes").await;
    // A flagged case.
    let case = hangar_core::model::Case {
        id: "case-1".into(),
        automation_id: "digest".into(),
        key: "k".into(),
        title: "A thread".into(),
        url: None,
        status: hangar_core::enums::CaseStatus::Active,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        closed: None,
        deadline: None,
        flag: None,
    };
    h.e.store().save_case(case).await.expect("case");
    h.e.store().set_case_flag("case-1", Some("tripped".into())).await.expect("flag");
    let d = waiting(&h, "log", "Digest ready").await;
    let mut run = h.e.store().get_run(&d.run_id).await.expect("run");
    run.case_id = Some("case-1".into());
    h.e.store().save_run(run).await.expect("run");
    waits(&h, &d, "flagged").await;
    // A snoozed draft.
    let d = waiting(&h, "log", "Digest ready").await;
    h.e.snooze("draft", &d.id, hangar_engine::snooze::SnoozeFor::Preset("3h".into()), false).await.expect("snoozed");
    waits(&h, &d, "snoozed").await;
    // Shadow mode: its automation has not earned its drafts yet.
    make(&h, "shadowy", "log", "earlier", DraftStatus::Sent).await;
    let d = make(&h, "shadowy", "log", "Digest ready", DraftStatus::Pending).await;
    h.e.register_countdown(&d).await;
    waits(&h, &d, "shadow mode").await;
    // A held automation, even with its countdown running.
    let d = running(&h, "log", "Digest ready").await;
    h.e.store().trip("digest", "some-run").await.expect("trip");
    assert_eq!(run_for(&h, 3600).await, 0);
    assert_eq!(state(&h, &d).await, "ended");
    assert!(row(&h, &d).await.why.is_some_and(|w| w.contains("held")));
    assert_eq!((draft(&h, &d).await.status, logged(&h).await.as_str()), (DraftStatus::Pending, ""));
}

#[tokio::test]
async fn a_draft_still_being_checked_waits_for_the_check_and_is_never_ended_by_it() {
    let h = harness();
    let d = waiting(&h, "reply", "Reply").await;
    let named = DeliveryTarget { message_id: Some("m1".into()), to: vec!["dev@example.org".into()], ..Default::default() };
    h.e.store().set_delivery(&d.id, &named).await.expect("saved");
    h.e.note_delivered(&d.id, "macos", None).await;
    run_for(&h, 60).await;
    assert_eq!(state(&h, &d).await, "awaiting", "told, and waiting for Hangar to finish reading where it goes");
}

// ---- never unseen ----------------------------------------------------------------------------

#[tokio::test]
async fn quiet_hours_and_away_time_do_not_count_and_what_was_left_is_kept() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    run_for(&h, 20 * 60).await;
    assert_eq!(state(&h, &d).await, "running");
    // Quiet hours begin on this computer: it pauses with what was left (10 minutes), and never sends meanwhile.
    let around = hangar_engine::quiet::window_around(h.clock.local(), chrono::Duration::hours(0), chrono::Duration::hours(3));
    h.e.set_alert_quiet(None, around).await.expect("quiet hours");
    run_for(&h, 30).await;
    let c = row(&h, &d).await;
    assert_eq!((c.state.as_str(), c.paused_for.as_deref(), c.remaining_secs), ("paused", Some("quiet"), Some(600)));
    assert_eq!(run_for(&h, 2 * 3600).await, 0);
    assert_eq!(logged(&h).await, "");
    // After them (they ended three hours after they began) it counts again from what was left, and sends once that is up.
    // (A quiet window is written in whole minutes, so it ends within a minute of three hours.)
    run_for(&h, 3600).await;
    for _ in 0..4 {
        if state(&h, &d).await == "running" {
            break;
        }
        run_for(&h, 30).await;
    }
    let c = row(&h, &d).await;
    assert_eq!(c.state, "running");
    let left = (c.due_at.expect("due") - h.clock.now()).num_seconds();
    assert!((420..=600).contains(&left), "{left}");
    assert_eq!(run_for(&h, 600).await, 1);
    assert_eq!(logged(&h).await, "Digest ready");

    // Away time is the same: a countdown pauses while away and counts again on return.
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    let away = h.e.set_away(h.clock.now() + chrono::Duration::hours(5), true, None).await.expect("away");
    run_for(&h, 30).await;
    assert_eq!((state(&h, &d).await.as_str(), row(&h, &d).await.paused_for.as_deref()), ("paused", Some("away")));
    assert_eq!(run_for(&h, 4 * 3600).await, 0);
    h.e.end_away(Some(&away.episode)).await.expect("back");
    run_for(&h, 30).await;
    assert_eq!(state(&h, &d).await, "running");
    assert_eq!(run_for(&h, 1800).await, 1);

    // With everything paused it does not count either.
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    h.e.store().set_paused_all(true).await.expect("paused");
    run_for(&h, 30).await;
    assert_eq!(row(&h, &d).await.paused_for.as_deref(), Some("paused"));
    assert_eq!(run_for(&h, 3600).await, 0);
}

#[tokio::test]
async fn a_time_that_passed_while_hangar_was_stopped_waits_for_the_owner() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    // Hangar is stopped for an hour (or the laptop sleeps): no pass sees it, and its time passes.
    advance(&h, 3600);
    h.e.pass_countdowns().await;
    let c = row(&h, &d).await;
    assert_eq!(c.state, "ended");
    assert!(c.why.is_some_and(|w| w.contains("not running")), "said why");
    assert_eq!((draft(&h, &d).await.status, logged(&h).await.as_str()), (DraftStatus::Pending, ""));
    // A stop that left time over does not count the gap: what was left is still left.
    let e = running(&h, "log", "Second").await;
    run_for(&h, 600).await;
    advance(&h, 600);
    h.e.pass_countdowns().await;
    let c = row(&h, &e).await;
    assert_eq!(c.state, "running");
    assert_eq!(c.due_at, Some(h.clock.now() + chrono::Duration::seconds(1200)), "20 minutes were left when it was last seen");
    // A new engine over the same records (a restart) reads the stored time on its own clock.
    let fresh = Engine::builder(h.home.path())
        .store(h.e.store().clone())
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::showing()))
        .clock(Clock::manual_at(h.clock.now() + chrono::Duration::hours(2)))
        .build()
        .expect("engine");
    fresh.pass_countdowns().await;
    assert_eq!(state(&h, &e).await, "ended");
    assert_eq!(logged(&h).await, "");
}

#[tokio::test]
async fn a_draft_that_changed_since_the_countdown_started_waits_and_never_restarts() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    let mut changed = draft(&h, &d).await;
    changed.body = "Something else entirely".into();
    h.e.store().update_draft(changed, DraftStatus::Pending).await.expect("changed");
    run_for(&h, 60).await;
    let c = row(&h, &d).await;
    assert_eq!(c.state, "ended");
    assert!(c.why.is_some_and(|w| w.contains("changed since")));
    assert_eq!(run_for(&h, 7200).await, 0);
    assert_eq!((draft(&h, &d).await.status, logged(&h).await.as_str()), (DraftStatus::Pending, ""));
    // The owner's own approval still works on what they read.
    approve(&h, &d).await;
    assert_eq!(logged(&h).await, "Something else entirely");
}

#[tokio::test]
async fn a_step_switched_off_while_it_counts_ends_it_and_a_later_draft_gets_none() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    write(h.home.path(), "automations/digest/automation.yaml", PLAIN);
    h.e.reload();
    assert_eq!(run_for(&h, 3600).await, 0);
    assert_eq!(state(&h, &d).await, "ended");
    assert_eq!(logged(&h).await, "");
    let e = make(&h, "digest", "log", "Later", DraftStatus::Pending).await;
    h.e.register_countdown(&e).await;
    assert!(h.e.store().countdown(&e.id).await.expect("read").is_none());
}

// ---- undo ------------------------------------------------------------------------------------

#[tokio::test]
async fn an_undo_of_a_countdowns_send_puts_it_back_switches_the_step_off_and_it_never_counts_down_again() {
    let h = harness();
    let d = running(&h, "reply", "Thanks, merged.").await;
    assert_eq!(run_for(&h, 1800).await, 1);
    // An agent action waits out its undo window: Hangar's send, in the window.
    assert_eq!(draft(&h, &d).await.status, DraftStatus::Sending);
    assert_eq!(state(&h, &d).await, "sent");
    let undone = h.e.undo_send(&d.id).await.expect("undone");
    assert_eq!(undone.status, DraftStatus::Pending);
    // The step is switched back in the file, the countdown is over for good, and the owner is told.
    let file = std::fs::read_to_string(h.home.path().join("automations/digest/automation.yaml")).expect("file");
    assert!(!file.contains("reply:"), "{file}");
    assert!(file.contains("log:"), "only the action that was undone: {file}");
    assert_eq!(state(&h, &d).await, "undone_off");
    assert_eq!(audits(&h, "send_after.reverted").await.len(), 1);
    assert_eq!(run_for(&h, 7200).await, 0);
    assert_eq!(draft(&h, &d).await.status, DraftStatus::Pending);
    let notes = h.e.needs_all().await;
    assert!(notes.iter().any(|n| n.key.starts_with("send_after:") && n.title.contains("went back to approval")), "{notes:?}");
    let note = notes.iter().find(|n| n.key.starts_with("send_after:")).expect("the note");
    let said = note.question.as_ref().map(|q| q.choices[0].effect.clone()).unwrap_or_default();
    assert!(said.contains("send unless you stop it") && !said.contains("autopilot"), "{said}");
    // A later draft of that action is an ordinary one.
    let e = make(&h, "digest", "reply", "Next", DraftStatus::Pending).await;
    h.e.register_countdown(&e).await;
    assert!(h.e.store().countdown(&e.id).await.expect("read").is_none());
}

#[tokio::test]
async fn an_undo_that_could_not_be_written_stops_new_countdowns_until_it_is() {
    // The entry is written in flow form, which Hangar does not edit: the switch-back cannot be written.
    let h = harness_with(
        "name: Digest\npermissions: { default: approve }\nsend_after: { reply: { delay: 30m, contract: { to: [\"dev@example.org\"] } } }\n",
        RecordingNotifier::showing(),
    );
    let d = running(&h, "reply", "Thanks, merged.").await;
    assert_eq!(run_for(&h, 1800).await, 1);
    h.e.undo_send(&d.id).await.expect("undone");
    assert_eq!(state(&h, &d).await, "undone", "still owed");
    let e = waiting(&h, "reply", "Next").await;
    h.e.note_delivered(&e.id, "macos", None).await;
    assert_eq!(state(&h, &e).await, "ended", "no new countdown while the switch-back is owed");
    assert!(row(&h, &e).await.why.is_some_and(|w| w.contains("undid an earlier send")));
    assert_eq!(run_for(&h, 3600).await, 0);
    // Written in block form it can be, and the next pass does it.
    write(
        h.home.path(),
        "automations/digest/automation.yaml",
        "name: Digest\npermissions: { default: approve }\nsend_after:\n  reply: { delay: 30m, contract: { to: [\"dev@example.org\"] } }\n",
    );
    h.e.reload();
    h.e.countdown_tick().await;
    assert_eq!(state(&h, &d).await, "undone_off");
    assert!(!std::fs::read_to_string(h.home.path().join("automations/digest/automation.yaml")).expect("file").contains("send_after"));
}

// ---- earned autopilot ------------------------------------------------------------------------

/// `n` approvals the owner made as written, one a day, ending `ends` days ago.
async fn approvals(h: &H, n: i64, ends: i64) {
    approvals_of(h, "log", n, ends).await;
}

async fn approvals_of(h: &H, action: &str, n: i64, ends: i64) {
    let print = h.e.autopilot_print("digest").await.expect("print");
    for i in 0..n {
        let at = h.clock.now() - chrono::Duration::days(ends + n - i);
        let d = make_at(h, "digest", action, "Digest ready", DraftStatus::Sent, at, Some(at + chrono::Duration::hours(1))).await;
        let mut run = h.e.store().get_run(&d.run_id).await.expect("run");
        run.context.print = Some(print.clone());
        h.e.store().save_run(run).await.expect("run");
        h.e.store()
            .add_signal(hangar_core::analyse::Signal {
                id: new_id(),
                element: "automation:digest".into(),
                facet: "guideline.text".into(),
                kind: SignalKind::DraftAsWritten,
                run_id: Some(d.run_id.clone()),
                draft_id: Some(d.id.clone()),
                before: None,
                after: None,
                detail: action.into(),
                at: at + chrono::Duration::hours(1),
                used_by: None,
            })
            .await
            .expect("signal");
    }
}

#[tokio::test]
async fn sends_nobody_stopped_count_toward_earned_autopilot() {
    // Seven approvals the owner made over ten days, then three sends nobody stopped: ten in a row.
    let h = harness();
    approvals(&h, 7, 4).await;
    assert!(h.e.suggest_autopilot("digest", "log").await.expect("judged").is_none(), "seven are not enough");
    for i in 0..3 {
        let d = propose(&h, &format!("Digest {i}")).await;
        open(&h, &d).await;
        assert_eq!(state(&h, &d).await, "running");
        assert_eq!(run_for(&h, 1800).await, 1);
        settle(&h, &d).await;
    }
    h.e.suggest_autopilot("digest", "log").await.expect("judged");
    let offers = h.e.suggestions(Some("digest"), &[SuggestionStatus::Pending]).await.expect("suggestions");
    let auto =
        offers.iter().find(|s| s.suggestion.facet == "autopilot.log").expect("autopilot offered once ten unchanged approvals are in");
    assert_eq!(auto.autopilot.as_ref().map(|a| a.count), Some(10));
}

// ---- the offer -------------------------------------------------------------------------------

#[tokio::test]
async fn the_offer_is_made_from_five_unchanged_approvals_written_narrowly_and_replaced_by_an_autopilot() {
    let h = harness_with(PLAIN, RecordingNotifier::showing());
    approvals_of(&h, "reply", 5, 1).await;
    assert_eq!(h.e.check_send_afters().await, 1);
    assert_eq!(h.e.check_send_afters().await, 0, "once");
    let offers = h.e.suggestions(Some("digest"), &[SuggestionStatus::Pending]).await.expect("suggestions");
    let offer = offers.iter().find(|s| s.suggestion.facet == "send_after.reply").expect("offered");
    let view = offer.send_after.as_ref().expect("its view");
    assert_eq!((view.count, view.delay_secs, view.record.len()), (5, 1800, 5));
    assert!(offer.question.as_ref().is_some_and(|q| q.choices.iter().any(|c| c.widens)), "it widens: Hangar says so");
    // Accepting writes one entry, narrow, and the policy stays approve.
    let dry = h.e.apply_suggestion(&offer.suggestion.id, None, true).await.expect("preview");
    h.e.apply_suggestion(&offer.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    let path = h.home.path().join("automations/digest/automation.yaml");
    let file = std::fs::read_to_string(&path).expect("file");
    assert!(file.contains("send_after:\n  reply:\n    delay: 30m\n"), "{file}");
    assert!(file.contains("to: [\"dev@example.org\"]") && file.contains("max_chars: 50"), "narrow: only what was used\n{file}");
    assert!(!file.contains("reply: auto") && !file.contains("autopilot:"), "{file}");
    let on = h.e.send_afters().await.expect("on");
    assert_eq!((on.len(), on[0].delay_secs), (1, 1800));
    // Five more approvals earn an autopilot, which replaces it in one edit: the file never holds both.
    approvals_of(&h, "reply", 5, 8).await;
    let auto = h.e.suggest_autopilot("digest", "reply").await.expect("judged").expect("an autopilot is offered");
    let dry = h.e.apply_suggestion(&auto.id, None, true).await.expect("preview");
    h.e.apply_suggestion(&auto.id, Some(&dry.hash), false).await.expect("applied");
    let file = std::fs::read_to_string(&path).expect("file");
    assert!(file.contains("reply: auto") && !file.contains("send_after:") && file.contains("autopilot:"), "{file}");
    assert!(h.e.registry().problems.is_empty(), "{:?}", h.e.registry().problems);
}

#[tokio::test]
async fn a_hand_written_entry_on_an_action_that_is_not_approve_does_not_load() {
    let h = harness();
    write(
        h.home.path(),
        "automations/digest/automation.yaml",
        "name: Digest\npermissions: { default: approve, log: auto }\nsend_after: { log: { delay: 30m } }\n",
    );
    h.e.reload();
    let problems = format!("{:?}", h.e.registry().problems);
    assert!(problems.contains("policy must be approve"), "{problems}");
    // And one that names an action nobody defined does not either.
    write(h.home.path(), "automations/digest/automation.yaml", "name: Digest\nsend_after: { ghost: { delay: 30m } }\n");
    h.e.reload();
    let problems = format!("{:?}", h.e.registry().problems);
    assert!(problems.contains("send_after names action `ghost`"), "{problems}");
}

// ---- what else a countdown meets -------------------------------------------------------------

#[tokio::test]
async fn a_countdown_ends_with_its_draft_however_it_was_decided_elsewhere() {
    let h = harness();
    let superseded = running(&h, "log", "One").await;
    let failed = running(&h, "log", "Two").await;
    let sent = running(&h, "log", "Three").await;
    let store = h.e.store();
    for (d, to) in [(&superseded, DraftStatus::Superseded), (&failed, DraftStatus::Failed), (&sent, DraftStatus::Sent)] {
        assert!(store.transition_draft(&d.id, DraftStatus::Pending, to).await.expect("moved"));
    }
    run_for(&h, 30).await;
    assert_eq!(
        (row(&h, &superseded).await.state, row(&h, &superseded).await.why.as_deref().map(str::to_string)),
        ("ended".into(), Some("a newer draft replaced it".into()))
    );
    assert_eq!(row(&h, &failed).await.why.as_deref(), Some("it was decided"));
    assert_eq!((state(&h, &sent).await.as_str(), row(&h, &sent).await.why.as_deref()), ("approved", Some("you approved it")));
}

#[tokio::test]
async fn a_paused_countdown_ends_when_it_is_not_allowed_any_more() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    let around = hangar_engine::quiet::window_around(h.clock.local(), chrono::Duration::hours(0), chrono::Duration::hours(3));
    h.e.set_alert_quiet(None, around).await.expect("quiet hours");
    run_for(&h, 30).await;
    assert_eq!(state(&h, &d).await, "paused");
    write(h.home.path(), "automations/digest/automation.yaml", PLAIN);
    h.e.reload();
    run_for(&h, 30).await;
    assert_eq!(state(&h, &d).await, "ended");
}

#[tokio::test]
async fn a_send_that_is_refused_the_way_a_chat_press_would_be_leaves_the_draft_waiting_and_stop_says_why_it_cannot() {
    let h = harness();
    // `never_remote`: this action is never decided away from the Inbox, and a countdown's send is such a decision.
    let d = running(&h, "private", "Digest ready").await;
    assert_eq!(run_for(&h, 1800).await, 0);
    let c = row(&h, &d).await;
    assert_eq!(c.state, "ended");
    assert!(c.why.is_some_and(|w| w.contains("could not be sent this way")), "said why");
    assert_eq!((draft(&h, &d).await.status, logged(&h).await.as_str()), (DraftStatus::Pending, ""));
    // Stop after a send, and Stop on what already ended, say what happened.
    let e = running(&h, "log", "Second").await;
    assert_eq!(run_for(&h, 1800).await, 1);
    assert!(matches!(h.e.stop_countdown(&e.id).await, Err(EngineError::Conflict(m)) if m.contains("it was sent")));
    assert!(matches!(h.e.stop_countdown(&d.id).await, Err(EngineError::Conflict(m)) if m.contains("there is no countdown to stop")));
}

#[tokio::test]
async fn today_shows_the_countdown_and_what_went_because_nobody_stopped_it() {
    let h = harness();
    let counting = running(&h, "log", "Counting").await;
    let paused = running(&h, "log", "Paused").await;
    let view = h.e.countdown_view(&counting).await.expect("view");
    assert_eq!(
        (view.state.as_str(), view.stoppable, view.delay.as_str(), view.delivered_via.as_deref()),
        ("running", true, "30 min", Some("macos"))
    );
    assert!(view.sends_at.is_some() && view.left_secs.is_some_and(|s| s > 1700));
    let around = hangar_engine::quiet::window_around(h.clock.local(), chrono::Duration::hours(0), chrono::Duration::hours(3));
    h.e.set_alert_quiet(None, around).await.expect("quiet hours");
    run_for(&h, 30).await;
    let p = h.e.countdown_view(&paused).await.expect("view");
    assert_eq!((p.state.as_str(), p.paused_for.as_deref()), ("paused", Some("quiet")));
    assert!(p.paused_until.is_some() && p.sends_at.is_none() && p.left_secs.is_some());
    let t = h.e.today(Some(h.clock.now() - chrono::Duration::days(1))).await;
    let line = t.now.lines.iter().find(|l| l.href.ends_with(&counting.id)).expect("its line");
    assert_eq!(line.countdown.as_ref().map(|c| c.state.as_str()), Some("paused"));
    // Something that went after its countdown is news, said so.
    let h = harness();
    let sent = running(&h, "log", "Digest ready").await;
    assert_eq!(run_for(&h, 1800).await, 1);
    settle(&h, &sent).await;
    let t = h.e.today(Some(h.clock.now() - chrono::Duration::days(1))).await;
    let news = t.news.lines.iter().find(|l| l.kind == "auto_sent" && l.href.contains(&sent.id)).expect("news");
    assert!(news.detail.contains("sent because nobody stopped it"), "{}", news.detail);
}

#[tokio::test]
async fn an_offer_is_withdrawn_when_the_record_breaks_undone_and_never_made_where_it_cannot_be() {
    let h = harness_with(PLAIN, RecordingNotifier::showing());
    approvals_of(&h, "reply", 5, 1).await;
    // A hold keeps it from being offered at all.
    h.e.store().trip("digest", "some-run").await.expect("trip");
    assert_eq!(h.e.check_send_afters().await, 0);
    h.e.store().release_trip("digest", None).await.expect("released");
    assert_eq!(h.e.check_send_afters().await, 1);
    // A rejection after it was offered ends the record: the offer is withdrawn with the reason.
    let rejected = make(&h, "digest", "reply", "Digest ready", DraftStatus::Rejected).await;
    h.e.store()
        .add_signal(hangar_core::analyse::Signal {
            id: new_id(),
            element: "automation:digest".into(),
            facet: "guideline.text".into(),
            kind: SignalKind::DraftRejected,
            run_id: Some(rejected.run_id.clone()),
            draft_id: Some(rejected.id.clone()),
            before: None,
            after: None,
            detail: "no".into(),
            at: h.clock.now() + chrono::Duration::hours(1),
            used_by: None,
        })
        .await
        .expect("signal");
    assert!(h.e.suggestions(Some("digest"), &[SuggestionStatus::Pending]).await.expect("list").is_empty());
    let stale = h.e.suggestions(Some("digest"), &[SuggestionStatus::Stale]).await.expect("list");
    assert!(stale[0].suggestion.reason.as_deref().is_some_and(|r| r.contains("record")), "{:?}", stale[0].suggestion.reason);

    // An accepted one is undone from its page: the file is as it was.
    let h = harness_with(PLAIN, RecordingNotifier::showing());
    approvals_of(&h, "reply", 5, 1).await;
    assert_eq!(h.e.check_send_afters().await, 1);
    let offer = h.e.suggestions(Some("digest"), &[SuggestionStatus::Pending]).await.expect("list").remove(0);
    let dry = h.e.apply_suggestion(&offer.suggestion.id, None, true).await.expect("preview");
    h.e.apply_suggestion(&offer.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    // An action that has one is not offered it again.
    assert_eq!(h.e.check_send_afters().await, 0);
    h.e.undo_suggestion(&offer.suggestion.id).await.expect("undone");
    assert_eq!(std::fs::read_to_string(h.home.path().join("automations/digest/automation.yaml")).expect("file"), PLAIN);
    // Gone from the file by hand, it is not undone twice.
    assert!(h.e.undo_suggestion(&offer.suggestion.id).await.is_err());

    // Kept as is, it is not offered again; and an offer whose action got its entry by hand meanwhile is withdrawn.
    let h = harness_with(PLAIN, RecordingNotifier::showing());
    approvals_of(&h, "reply", 5, 1).await;
    assert_eq!(h.e.check_send_afters().await, 1);
    let offer = h.e.suggestions(Some("digest"), &[SuggestionStatus::Pending]).await.expect("list").remove(0);
    h.e.dismiss_suggestion(&offer.suggestion.id).await.expect("kept as is");
    assert_eq!(h.e.check_send_afters().await, 0, "kept as is is remembered");
    let h = harness_with(PLAIN, RecordingNotifier::showing());
    approvals_of(&h, "reply", 5, 1).await;
    assert_eq!(h.e.check_send_afters().await, 1);
    write(h.home.path(), "automations/digest/automation.yaml", FILE);
    h.e.reload();
    let stale = h.e.suggestions(Some("digest"), &[SuggestionStatus::Stale]).await.expect("list");
    assert!(stale[0].suggestion.reason.as_deref().is_some_and(|r| r.contains("delayed send")), "{:?}", stale[0].suggestion.reason);
}

// ---- what starts a countdown ------------------------------------------------------------------

#[tokio::test]
async fn only_a_draft_shown_with_a_way_to_stop_it_starts_a_countdown() {
    // A desktop notification, a plain Slack alert the channel accepted and a folded summary start nothing.
    let h = harness();
    h.e.set_alert_channel(
        ChannelKind::Slack,
        Some(Secret::Slack { url: "https://hooks.slack.com/services/T0/B0/x".into() }),
        vec![AlertKind::Approval],
    )
    .await
    .expect("set up");
    let d = propose(&h, "Digest ready").await;
    until("the plain alert", || async { !h.sender.requests().is_empty() }).await;
    until("the desktop notification", || async { !h.notes.sent.lock().expect("notes").is_empty() }).await;
    assert_eq!(run_for(&h, 3 * 3600).await, 0);
    assert_eq!((state(&h, &d).await.as_str(), row(&h, &d).await.delivered_at), ("awaiting", None));
    // Opening it in the Inbox does, and the page then has a Stop to show.
    open(&h, &d).await;
    let c = row(&h, &d).await;
    assert_eq!((c.state.as_str(), c.delivered_via.as_deref()), ("running", Some("inbox")));
    let view = h.e.countdown_view(&draft(&h, &d).await).await.expect("view");
    assert!(view.stoppable);
    // A countdown that has not started has nothing to stop.
    let e = waiting(&h, "log", "Second").await;
    assert!(!h.e.countdown_view(&e).await.expect("view").stoppable);
    assert!(matches!(h.e.stop_countdown(&e.id).await, Err(EngineError::Conflict(m)) if m.contains("nothing to stop")));
    // Opening it in quiet hours or away time shows nothing a countdown could be seen in: no start, and no record.
    let h = harness();
    let around = hangar_engine::quiet::window_around(h.clock.local(), chrono::Duration::hours(1), chrono::Duration::hours(2));
    h.e.set_alert_quiet(None, around).await.expect("quiet hours");
    let d = waiting(&h, "log", "Digest ready").await;
    open(&h, &d).await;
    assert_eq!((state(&h, &d).await.as_str(), row(&h, &d).await.delivered_at), ("awaiting", None));
    advance(&h, 3 * 3600);
    open(&h, &d).await;
    assert_eq!(state(&h, &d).await, "running");
    // A draft that is not waiting any more is not started by being opened.
    let gone = waiting(&h, "log", "Third").await;
    h.e.reject_draft(&gone.id, None).await.expect("rejected");
    open(&h, &gone).await;
    assert_eq!(row(&h, &gone).await.delivered_at, None);
}

#[tokio::test]
async fn an_unreadable_setting_or_any_quiet_window_stops_the_count() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    // Settings that cannot be read say nothing about whether the owner can be reached: it fails closed.
    write(h.home.path(), "state/alerts.json", "not json");
    run_for(&h, 30).await;
    let c = row(&h, &d).await;
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("paused", Some("unreadable")));
    std::fs::remove_file(h.home.path().join("state/alerts.json")).expect("removed");
    run_for(&h, 30).await;
    assert_eq!(state(&h, &d).await, "running");
    // Any channel's quiet window pauses it, not only the one that was used to tell the owner.
    h.e.set_alert_channel(
        ChannelKind::Slack,
        Some(Secret::Slack { url: "https://hooks.slack.com/services/T0/B0/x".into() }),
        vec![AlertKind::Approval],
    )
    .await
    .expect("set up");
    let around = hangar_engine::quiet::window_around(h.clock.local(), chrono::Duration::hours(0), chrono::Duration::hours(2));
    h.e.set_alert_quiet(Some(ChannelKind::Slack), around).await.expect("quiet hours");
    run_for(&h, 30).await;
    let c = row(&h, &d).await;
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("paused", Some("quiet")));
}

#[tokio::test]
async fn a_send_that_lost_its_record_is_settled_from_its_draft_and_an_undo_finds_it() {
    let h = harness();
    let sent = running(&h, "log", "One").await;
    let failed = running(&h, "log", "Two").await;
    advance(&h, 1800);
    for d in [&sent, &failed] {
        assert!(h.e.store().claim_countdown_fire(&d.id, h.clock.now()).await.expect("claimed"));
    }
    // Hangar stopped after the draft was claimed and before the row said so.
    h.e.store().transition_draft(&sent.id, DraftStatus::Pending, DraftStatus::Sent).await.expect("sent");
    h.e.store().transition_draft(&failed.id, DraftStatus::Pending, DraftStatus::Failed).await.expect("failed");
    h.e.pass_countdowns().await;
    assert_eq!((state(&h, &sent).await.as_str(), state(&h, &failed).await.as_str()), ("sent", "ended"));
    // An Undo that lands while the row still says `firing` is the countdown's own.
    let g = running(&h, "log", "Three").await;
    advance(&h, 1800);
    assert!(h.e.store().claim_countdown_fire(&g.id, h.clock.now()).await.expect("claimed"));
    assert!(h.e.store().countdown_undone(&g.id).await.expect("undone"));
}

#[tokio::test]
async fn the_undo_windows_end_asks_again_and_a_draft_that_went_back_is_not_taken_for_an_undo_of_the_countdown() {
    // The entry is taken out of the file while the draft waits out its undo window: at its end it goes back to the owner.
    let h = harness();
    let d = running(&h, "reply", "Thanks, merged.").await;
    assert_eq!(run_for(&h, 1800).await, 1);
    assert_eq!(draft(&h, &d).await.status, DraftStatus::Sending);
    write(h.home.path(), "automations/digest/automation.yaml", PLAIN);
    h.e.reload();
    h.clock.advance(Duration::from_secs(31));
    until("the draft to go back", || async { draft(&h, &d).await.status == DraftStatus::Pending }).await;
    assert!(draft(&h, &d).await.outcome.is_some_and(|o| o.contains("not on for this action")), "said why");
    assert_eq!(state(&h, &d).await, "returned");
    // A stop of Hangar in the window puts it back too; the owner's own approval and Undo then leave the file alone.
    let h = harness();
    let d = running(&h, "reply", "Thanks, merged.").await;
    assert_eq!(run_for(&h, 1800).await, 1);
    assert_eq!(h.e.restore_sending_drafts().await, 1);
    assert_eq!(state(&h, &d).await, "returned");
    h.e.approve_draft(&d.id, DraftEdit::default()).await.expect("approved by the owner");
    h.e.undo_send(&d.id).await.expect("undone");
    let file = std::fs::read_to_string(h.home.path().join("automations/digest/automation.yaml")).expect("file");
    assert!(file.contains("reply:"), "the owner's own undo does not switch the step off\n{file}");
    assert_eq!(state(&h, &d).await, "returned");
}

#[tokio::test]
async fn an_offer_is_for_actions_with_an_undo_window_and_its_delay_is_picked_before_accepting() {
    let h = harness_with(PLAIN, RecordingNotifier::showing());
    // Approvals of an action with no undo window are never offered a countdown.
    approvals_of(&h, "nowait", 5, 1).await;
    assert_eq!(h.e.check_send_afters().await, 0);
    approvals_of(&h, "reply", 5, 1).await;
    assert_eq!(h.e.check_send_afters().await, 1);
    let offer = h.e.suggestions(Some("digest"), &[SuggestionStatus::Pending]).await.expect("list").remove(0);
    assert_eq!(offer.suggestion.facet, "send_after.reply");
    assert!(h.e.set_offer_delay(&offer.suggestion.id, 123).await.is_err(), "only the three offered delays");
    h.e.set_offer_delay(&offer.suggestion.id, 3600).await.expect("picked");
    let dry = h.e.apply_suggestion(&offer.suggestion.id, None, true).await.expect("preview");
    assert!(dry.diff.contains("delay: 1h"), "{}", dry.diff);
    h.e.apply_suggestion(&offer.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    assert!(h.e.set_offer_delay(&offer.suggestion.id, 600).await.is_err(), "decided offers keep what was accepted");
    // The entry can be changed and turned off from its card, previewed and written with the hash, hand-written or not.
    let change = hangar_engine::send_after::SendAfterChange::Delay(600);
    let preview = h.e.edit_send_after("digest", "reply", change, None, true).await.expect("preview");
    assert!(preview.diff.contains("delay: 10m"), "{}", preview.diff);
    assert!(h.e.edit_send_after("digest", "reply", change, Some("stale"), false).await.is_err(), "the file must be as previewed");
    h.e.edit_send_after("digest", "reply", change, Some(&preview.hash), false).await.expect("written");
    assert_eq!(h.e.send_afters().await.expect("on")[0].delay_secs, 600);
    let off = h.e.edit_send_after("digest", "reply", hangar_engine::send_after::SendAfterChange::Off, None, true).await.expect("preview");
    let turned_off =
        h.e.edit_send_after("digest", "reply", hangar_engine::send_after::SendAfterChange::Off, Some(&off.hash), false).await.expect("off");
    assert!(h.e.send_afters().await.expect("on").is_empty());
    // Undo of the turn-off (#85) puts the entry back and the accepted offer is applied again, as it was.
    h.e.undo_send_after("digest", &turned_off.audit.expect("row")).await.expect("undone");
    assert_eq!(h.e.send_afters().await.expect("on")[0].delay_secs, 600);
    let again = h.e.suggestions(Some("digest"), &[SuggestionStatus::Applied]).await.expect("list");
    assert!(again.iter().any(|s| s.suggestion.facet == "send_after.reply"), "the offer is applied again");
    let off = h.e.edit_send_after("digest", "reply", hangar_engine::send_after::SendAfterChange::Off, None, true).await.expect("preview");
    h.e.edit_send_after("digest", "reply", hangar_engine::send_after::SendAfterChange::Off, Some(&off.hash), false).await.expect("off");
    assert!(h.e.send_afters().await.expect("on").is_empty());
    assert!(h.e.edit_send_after("digest", "reply", change, None, true).await.is_err(), "nothing left to change");
    assert_eq!(audits(&h, "send_after.changed").await.len(), 3);
    // A hand-written entry works the same.
    write(h.home.path(), "automations/digest/automation.yaml", FILE);
    h.e.reload();
    let off = h.e.edit_send_after("digest", "solo", hangar_engine::send_after::SendAfterChange::Off, None, true).await.expect("preview");
    h.e.edit_send_after("digest", "solo", hangar_engine::send_after::SendAfterChange::Off, Some(&off.hash), false).await.expect("off");
    assert!(!std::fs::read_to_string(h.home.path().join("automations/digest/automation.yaml")).expect("file").contains("solo:"));
}

#[tokio::test]
async fn an_action_with_a_delayed_send_can_be_skipped_by_name_and_a_made_up_one_is_said_to_be_ignored() {
    let h = harness_with(
        "name: Digest\npermissions: { default: approve }\nanalyse: { skip: [send_after.reply, send_after.ghost] }\n",
        RecordingNotifier::showing(),
    );
    let report = h.e.automation_health("digest").await;
    let warnings: Vec<String> = report.checks.iter().filter(|c| c.id.starts_with("analyse:")).map(|c| c.detail.clone()).collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("send_after.ghost"), "{warnings:?}");
}

// ---- the second review ------------------------------------------------------------------------

#[tokio::test]
async fn a_page_names_what_it_drew_and_a_countdown_starts_only_on_what_was_shown() {
    let h = harness();
    let d = waiting(&h, "log", "Digest ready").await;
    let drawn = h.e.draft_seen(&draft(&h, &d).await).await;
    let mut changed = draft(&h, &d).await;
    changed.body = "Something else entirely".into();
    h.e.store().update_draft(changed, DraftStatus::Pending).await.expect("changed");
    // The page drew another text than the draft is now: nothing starts on it.
    let refused = h.e.note_seen_in_inbox(&d.id, &drawn).await;
    assert!(matches!(refused, Err(EngineError::Conflict(_))), "{refused:?}");
    let c = row(&h, &d).await;
    assert_eq!((c.state.as_str(), c.delivered_at), ("awaiting", None));
    // Shown as it was, then changed before it could start: the showing is forgotten, and an hour of waiting sends nothing.
    let e = waiting(&h, "log", "Second").await;
    h.e.note_delivered(&e.id, "macos", Some("what-it-was-before-it-changed")).await;
    let c = row(&h, &e).await;
    assert_eq!((c.state.as_str(), c.delivered_at, c.delivered_seen), ("awaiting", None, None));
    assert_eq!(audits(&h, "countdown.untold").await.len(), 1);
    assert_eq!(run_for(&h, 3600).await, 0);
    // What was shown, as it is, starts it, and the fingerprint is kept.
    let seen = h.e.draft_seen(&draft(&h, &e).await).await;
    h.e.note_delivered(&e.id, "macos", Some(&seen)).await;
    let c = row(&h, &e).await;
    assert_eq!((c.state.as_str(), c.delivered_seen.as_deref()), ("running", Some(seen.as_str())));
}

#[tokio::test]
async fn a_countdown_told_in_quiet_hours_can_be_stopped_and_stays_stopped() {
    let h = harness();
    let around = hangar_engine::quiet::window_around(h.clock.local(), chrono::Duration::hours(0), chrono::Duration::hours(3));
    h.e.set_alert_quiet(None, around).await.expect("quiet hours");
    let d = waiting(&h, "log", "Digest ready").await;
    let seen = h.e.draft_seen(&draft(&h, &d).await).await;
    h.e.note_delivered(&d.id, "macos", Some(&seen)).await;
    // Told, but it cannot count while the owner is not to be reached: it waits, and the page offers its Stop.
    let c = row(&h, &d).await;
    assert!((c.state.as_str(), c.delivered_at.is_some()) == ("awaiting", true));
    assert!(h.e.countdown_view(&draft(&h, &d).await).await.expect("view").stoppable);
    h.e.stop_countdown(&d.id).await.expect("stopped");
    assert_eq!(state(&h, &d).await, "stopped");
    // The window ends and nothing is sent.
    assert_eq!(run_for(&h, 4 * 3600).await, 0);
    assert_eq!((draft(&h, &d).await.status, logged(&h).await.as_str()), (DraftStatus::Pending, ""));
}

#[tokio::test]
async fn an_answer_to_an_open_says_why_nothing_started() {
    let h = harness();
    let d = waiting(&h, "reply", "Reply").await;
    let named = DeliveryTarget { message_id: Some("m1".into()), to: vec!["dev@example.org".into()], ..Default::default() };
    h.e.store().set_delivery(&d.id, &named).await.expect("saved");
    assert_eq!(open(&h, &d).await.why, Some("checking"), "where it goes is still being read");
    let around = hangar_engine::quiet::window_around(h.clock.local(), chrono::Duration::hours(0), chrono::Duration::hours(3));
    h.e.set_alert_quiet(None, around).await.expect("quiet hours");
    let e = waiting(&h, "log", "Digest ready").await;
    let a = open(&h, &e).await;
    assert!((a.started, a.why) == (false, Some("quiet")) && a.until.is_some(), "{a:?}");
    assert_eq!(row(&h, &e).await.delivered_at, None, "an open in a quiet window is not kept");
    let x = make(&h, "digest", "nowait", "Reply", DraftStatus::Pending).await;
    assert_eq!(open(&h, &x).await.why, Some("none"), "no countdown, nothing to start");
}

#[tokio::test]
async fn a_hand_written_entry_on_an_action_with_no_undo_window_never_counts_down() {
    let h = harness();
    write(h.home.path(), "automations/digest/automation.yaml", &format!("{FILE}  nowait: {{ delay: 30m }}\n"));
    h.e.reload();
    let problems = h.e.registry().problems.clone();
    assert!(problems.iter().any(|p| p.message.contains("`nowait`") && p.message.contains("no undo window")), "{problems:?}");
    let d = waiting(&h, "nowait", "Digest ready").await;
    let seen = h.e.draft_seen(&draft(&h, &d).await).await;
    h.e.note_delivered(&d.id, "macos", Some(&seen)).await;
    run_for(&h, 3 * 3600).await;
    let counting = h.e.store().countdown(&d.id).await.expect("read").is_some_and(|c| matches!(c.state.as_str(), "running" | "sent"));
    assert!(!counting, "a send nobody can take back is never sent after a countdown");
    assert_eq!(draft(&h, &d).await.status, DraftStatus::Pending);
}

#[tokio::test]
async fn a_countdown_started_by_a_chat_pauses_when_its_stop_is_gone_and_counts_when_a_stop_is_live_again() {
    let h = harness();
    let d = waiting(&h, "log", "Digest ready").await;
    let seen = h.e.draft_seen(&draft(&h, &d).await).await;
    // Telegram was told, but no connection listens and no offer of it is open: its Stop could not be read, so it never starts.
    h.e.note_delivered(&d.id, "telegram", Some(&seen)).await;
    run_for(&h, 30).await;
    let c = row(&h, &d).await;
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("awaiting", None));
    assert_eq!(run_for(&h, 4 * 3600).await, 0, "it never counts without a Stop");
    assert_eq!(draft(&h, &d).await.status, DraftStatus::Pending);
    // Opened in the Inbox, which is a Stop that cannot go dead: it counts again from what was left.
    assert!(open(&h, &d).await.started);
    run_for(&h, 30).await;
    assert_eq!(state(&h, &d).await, "running");
    assert_eq!(row(&h, &d).await.delivered_via.as_deref(), Some("inbox"));
    assert_eq!(run_for(&h, 1900).await, 1);
}

#[tokio::test]
async fn a_send_that_lost_its_record_is_closed_by_what_the_draft_became() {
    let h = harness();
    let approved = running(&h, "log", "One").await;
    let rejected = running(&h, "log", "Two").await;
    let superseded = running(&h, "log", "Three").await;
    advance(&h, 1800);
    for d in [&approved, &rejected, &superseded] {
        assert!(h.e.store().claim_countdown_fire(&d.id, h.clock.now()).await.expect("claimed"));
    }
    let store = h.e.store();
    store.transition_draft(&approved.id, DraftStatus::Pending, DraftStatus::Approved).await.expect("approved");
    store.transition_draft(&rejected.id, DraftStatus::Pending, DraftStatus::Rejected).await.expect("rejected");
    store.transition_draft(&superseded.id, DraftStatus::Pending, DraftStatus::Superseded).await.expect("superseded");
    h.e.pass_countdowns().await;
    assert_eq!(state(&h, &approved).await, "sent");
    for d in [&rejected, &superseded] {
        let c = row(&h, d).await;
        assert_eq!((c.state.as_str(), c.why.as_deref()), ("ended", Some("it was decided")));
    }
}

#[tokio::test]
async fn a_stall_only_the_monotonic_clock_sees_is_caught_too() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    run_for(&h, 1770).await;
    // The scheduler stalled for ten minutes while the wall clock did not move on: what the wall clock says is a normal pass,
    // and the time is up. Only the monotonic clock knows Hangar was not looking, so it must not send.
    h.clock.advance_mono_only(Duration::from_secs(600));
    advance(&h, 30);
    assert_eq!(h.e.pass_countdowns().await, 0);
    let c = row(&h, &d).await;
    assert_eq!(c.state, "ended");
    assert!(c.why.is_some_and(|w| w.contains("not running")));
    assert_eq!((draft(&h, &d).await.status, logged(&h).await.as_str()), (DraftStatus::Pending, ""));
}

#[tokio::test]
async fn a_pass_that_finds_a_stall_tells_the_page_where_the_new_time_is() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    run_for(&h, 600).await;
    let mut feed = h.e.bus().subscribe();
    while feed.try_recv().is_ok() {}
    advance(&h, 600);
    h.e.pass_countdowns().await;
    assert_eq!(state(&h, &d).await, "running", "what was left is still left");
    let mut told = false;
    while let Ok(c) = feed.try_recv() {
        told |= c.kind == "draft" && c.id.as_deref() == Some(d.id.as_str());
    }
    assert!(told, "an open page counts to the time it was moved to");
}

#[tokio::test]
async fn a_delay_is_changed_on_its_line_and_only_when_the_file_is_as_previewed() {
    let file = "name: Digest\npermissions: { default: approve }\nsend_after:\n  # trusted since March\n  log:\n    contract:\n      max_chars: 100 # short\n      only_for: [digest]\n    delay: 30m # half an hour\n";
    let h = harness_with(file, RecordingNotifier::showing());
    let change = hangar_engine::send_after::SendAfterChange::Delay(3600);
    let p = h.e.edit_send_after("digest", "log", change, None, true).await.expect("preview");
    assert!(p.diff.contains("delay: 1h") && !p.diff.contains("only_for") && !p.diff.contains("trusted"), "{}", p.diff);
    // The file changes by hand after the preview: the write is refused, and nothing is overwritten.
    let path = h.home.path().join("automations/digest/automation.yaml");
    let edited = format!("{file}# added by hand\n");
    std::fs::write(&path, &edited).expect("edited");
    let late = h.e.edit_send_after("digest", "log", change, Some(&p.hash), false).await;
    assert!(matches!(late, Err(EngineError::Conflict(_))), "{late:?}");
    assert_eq!(std::fs::read_to_string(&path).expect("file"), edited);
    // As previewed it is written: that line only.
    let p = h.e.edit_send_after("digest", "log", change, None, true).await.expect("preview");
    h.e.edit_send_after("digest", "log", change, Some(&p.hash), false).await.expect("written");
    assert_eq!(std::fs::read_to_string(&path).expect("file"), edited.replace("delay: 30m # half", "delay: 1h # half"));
}

#[tokio::test]
async fn a_delay_that_cannot_be_changed_in_place_is_refused_by_the_preview_too_and_the_real_key_is_the_one_edited() {
    let change = hangar_engine::send_after::SendAfterChange::Delay(3600);
    let file = |entry: &str| format!("name: Digest\npermissions: {{ default: approve }}\nsend_after:\n  log: {entry}\n");
    // `delay:` only in a comment, none at all, or a map over several lines: the owner is told to edit it by hand, at once.
    for entry in ["{ replies: true } # delay: 30m", "{ replies: true }", "{\n    replies: true,\n    delay: 30m }"] {
        let h = harness_with(&file(entry), RecordingNotifier::showing());
        let refused = h.e.edit_send_after("digest", "log", change, None, true).await;
        assert!(matches!(&refused, Err(EngineError::Invalid(m)) if m.contains("by hand")), "{entry}: {refused:?}");
    }
    // A `delay:` inside a quoted string earlier on the line is not the key: the real one changes.
    let entry = r#"{ contract: { must_not_contain: ["delay: x"] }, delay: 30m }"#;
    let h = harness_with(&file(entry), RecordingNotifier::showing());
    let p = h.e.edit_send_after("digest", "log", change, None, true).await.expect("preview");
    assert!(p.diff.contains("delay: 1h") && p.diff.contains("delay: x"), "{}", p.diff);
    h.e.edit_send_after("digest", "log", change, Some(&p.hash), false).await.expect("written");
    let text = std::fs::read_to_string(h.home.path().join("automations/digest/automation.yaml")).expect("file");
    assert_eq!(text, file(entry).replace("delay: 30m }", "delay: 1h }"));
}

#[tokio::test]
async fn opening_a_chat_started_countdown_here_makes_the_inbox_its_stop_so_it_never_pauses_for_a_dead_chat_stop() {
    let h = harness();
    let d = waiting(&h, "log", "Digest ready").await;
    let seen = h.e.draft_seen(&draft(&h, &d).await).await;
    h.e.note_delivered(&d.id, "telegram", Some(&seen)).await;
    assert_eq!(state(&h, &d).await, "awaiting", "no listening connection, so the chat's Stop does not count");
    // Opened here before the chat's Stop is missed: the Inbox is its Stop now, so no pass pauses it for want of one.
    let a = open(&h, &d).await;
    assert!(a.started, "{a:?}");
    assert_eq!(row(&h, &d).await.delivered_via.as_deref(), Some("inbox"));
    run_for(&h, 30).await;
    assert_eq!(state(&h, &d).await, "running");
    assert_eq!(run_for(&h, 1800).await, 1);
}

/// A change of delay, and a turn-off, have a History row and an Undo (#85): the undo puts back exactly the old delay
/// or the entry, once, and only while nothing changed it since.
#[tokio::test]
async fn a_changed_delay_or_a_turn_off_is_in_history_and_can_be_undone_once() {
    use hangar_engine::send_after::SendAfterChange::{Delay, Off};
    let h = harness();
    write(h.home.path(), "automations/digest/automation.yaml", FILE);
    h.e.reload();
    let file = |h: &H| std::fs::read_to_string(h.home.path().join("automations/digest/automation.yaml")).expect("file");
    let before = file(&h);
    let write_change = |change| {
        let h = &h;
        async move {
            let p = h.e.edit_send_after("digest", "solo", change, None, true).await.expect("preview");
            assert!(p.audit.is_none(), "a preview wrote nothing");
            h.e.edit_send_after("digest", "solo", change, Some(&p.hash), false).await.expect("written").audit.expect("names its row")
        }
    };
    // A delay change, undone: the file is as it was.
    let first = write_change(Delay(600)).await;
    assert_ne!(file(&h), before);
    h.e.undo_send_after("digest", &first).await.expect("undone");
    assert_eq!(file(&h), before);
    assert!(matches!(h.e.undo_send_after("digest", &first).await, Err(EngineError::Conflict(m)) if m.contains("already undone")));
    assert!(matches!(h.e.undo_send_after("digest", "nope").await, Err(EngineError::NotFound(_))));
    // A turn-off, undone: the entry is back as it was.
    let off = write_change(Off).await;
    assert!(!file(&h).contains("solo:"));
    // Another change of the same action in between: this one can no longer be undone.
    h.e.undo_send_after("digest", &off).await.expect("entry back");
    let spec = hangar_core::send_after::entry_in(&file(&h), "solo").expect("back");
    assert_eq!(spec, hangar_core::send_after::entry_in(&before, "solo").expect("was"));
    let a = write_change(Delay(600)).await;
    let b = write_change(Delay(1800)).await;
    assert!(matches!(h.e.undo_send_after("digest", &a).await, Err(EngineError::Conflict(m)) if m.contains("changed again")));
    // The file changed by hand since: nothing is undone.
    std::fs::write(h.home.path().join("automations/digest/automation.yaml"), file(&h).replace("delay: 30m", "delay: 1h"))
        .expect("hand edit");
    h.e.reload();
    assert!(matches!(h.e.undo_send_after("digest", &b).await, Err(EngineError::Conflict(m)) if m.contains("as that change left it")));
    // All of it is in History, in words.
    let rows = h.e.history("automation:digest", None).await.expect("history").rows;
    let words: Vec<&str> = rows.iter().map(|r| r.what.as_str()).collect();
    for want in [
        "Send unless you stop it, delay of solo: 30 min → 10 min",
        "Send unless you stop it, delay of solo put back to 30 min",
        "Send unless you stop it turned off for solo: its drafts wait for you again",
        "Send unless you stop it turned back on for solo, after 30 min",
    ] {
        assert!(words.contains(&want), "{want} in {words:?}");
    }
}

/// A row that did not record what it replaced is never guessed at (#85).
#[tokio::test]
async fn an_undo_of_a_change_that_recorded_nothing_to_put_back_is_refused() {
    let h = harness();
    write(h.home.path(), "automations/digest/automation.yaml", FILE);
    h.e.reload();
    let row = hangar_core::model::AuditEntry::new(
        "me",
        "send_after.changed",
        "automation:digest",
        json!({ "automation": "digest", "action": "solo", "off": true }),
    );
    let id = row.id.clone();
    h.e.store().audit(row).await.expect("audited");
    assert!(matches!(h.e.undo_send_after("digest", &id).await, Err(EngineError::Invalid(m)) if m.contains("will not guess")));
}

/// Undo of an earlier change works once the later one was undone, in the order C1, C2, Undo(C2), Undo(C1) (#85), and a
/// change whose audit row could not be written offers no Undo.
#[tokio::test]
async fn an_earlier_change_can_be_undone_after_the_later_one_was_and_no_row_means_no_undo() {
    use hangar_engine::send_after::SendAfterChange::Delay;
    let h = harness();
    write(h.home.path(), "automations/digest/automation.yaml", FILE);
    h.e.reload();
    let file = |h: &H| std::fs::read_to_string(h.home.path().join("automations/digest/automation.yaml")).expect("file");
    let before = file(&h);
    let go = |change| {
        let h = &h;
        async move {
            let p = h.e.edit_send_after("digest", "solo", change, None, true).await.expect("preview");
            h.e.edit_send_after("digest", "solo", change, Some(&p.hash), false).await.expect("written").audit
        }
    };
    let c1 = go(Delay(600)).await.expect("row 1");
    let c2 = go(Delay(3600)).await.expect("row 2");
    assert!(matches!(h.e.undo_send_after("digest", &c1).await, Err(EngineError::Conflict(m)) if m.contains("changed again")));
    h.e.undo_send_after("digest", &c2).await.expect("C2 undone");
    h.e.undo_send_after("digest", &c1).await.expect("then C1 undone");
    assert_eq!(file(&h), before);
    // The log cannot be written: the change is written, and nothing names a row, so nothing offers an Undo.
    h.e.store().fail_writes(&["audit"], true).await.expect("breaks");
    assert_eq!(go(Delay(600)).await, None);
    h.e.store().fail_writes(&["audit"], false).await.expect("heals");
}

#[tokio::test]
async fn a_draft_whose_run_cannot_be_read_is_drawn_flagged() {
    let h = harness();
    let d = waiting(&h, "log", "Digest ready").await;
    assert!(!h.e.draft_flagged(&draft(&h, &d).await).await, "a readable, unflagged case is not flagged");
    // The run cannot be read.
    let mut gone = draft(&h, &d).await;
    gone.run_id = "no-such-run".into();
    assert!(h.e.draft_flagged(&gone).await, "an unreadable run fails closed");
    // A flagged case is still flagged.
    let case = hangar_core::model::Case {
        id: "case-9".into(),
        automation_id: "digest".into(),
        key: "k9".into(),
        title: "A thread".into(),
        url: None,
        status: hangar_core::enums::CaseStatus::Active,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        closed: None,
        deadline: None,
        flag: None,
    };
    h.e.store().save_case(case).await.expect("case");
    let mut run = h.e.store().get_run(&d.run_id).await.expect("run");
    run.case_id = Some("case-9".into());
    h.e.store().save_run(run).await.expect("run");
    assert!(!h.e.draft_flagged(&draft(&h, &d).await).await);
    h.e.store().set_case_flag("case-9", Some("tripped".into())).await.expect("flag");
    assert!(h.e.draft_flagged(&draft(&h, &d).await).await);
}
