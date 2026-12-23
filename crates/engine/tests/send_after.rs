//! Send unless you stop it (#75): a draft of a trusted action goes out after its delay unless the owner stops it, through
//! the approval gate; every exclusion waits in the Inbox; the countdown never runs out unseen; a stop, an approval and
//! an undo each end it once; and each draft sent this way counts toward earned autopilot.
//!
//! The engine's clock is a manual one the test moves; passes are called by the test, never waited for. Time the engine
//! is watching passes in small steps with a pass each (`run_for`, like the scheduler's tick); a jump with no pass in
//! between is time Hangar was not running.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{Local, Utc};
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
  undo_secs: 30
  instructions: Reply.
log:
  name: Log
  type: command
  command: [sh, -c, 'cat >> FILE && echo logged']
  stdin: body
  contract: { max_chars: 120 }
solo:
  name: Solo
  type: command
  command: [sh, -c, 'cat >> FILE && echo logged']
  stdin: body
  review_alone: true
locked:
  name: Locked
  type: command
  command: [sh, -c, 'cat >> FILE && echo logged']
  stdin: body
  never_auto: true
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
  type: command
  command: [sh, -c, 'cat >> FILE && echo logged']
  stdin: body
  never_remote: true
purge:
  name: Purge
  type: agent
  connector: gmail
  send: mcp__g__delete
  instructions: Delete.
search:
  name: Search
  type: agent
  connector: gmail
  find: [mcp__g__search]
  send: mcp__g__reply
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
    e: Engine,
    exec: ScriptedExecutor,
    sender: RecordingSender,
    clock: Clock,
    out: PathBuf,
}

fn harness() -> H {
    harness_with(FILE, RecordingNotifier::showing())
}

fn harness_with(file: &str, notes: RecordingNotifier) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: true\nclaude_binary: sh\nfriction_log: true\n");
    let out = r.join("out.log");
    write(r, "actions.yaml", &ACTIONS.replace("FILE", &out.display().to_string()));
    write(r, "connectors.yaml", CONNECTORS);
    write(r, "automations/digest/automation.yaml", file);
    write(r, "automations/shadowy/automation.yaml", &file.replace("name: Digest", "name: Shadowy\nshadow: 3"));
    let exec = ScriptedExecutor::new();
    let sender = RecordingSender::answering(200);
    let clock = Clock::manual();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(notes))
        .alert_sender(Arc::new(sender.clone()))
        .clock(clock.clone())
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, exec, sender, clock, out }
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

fn logged(h: &H) -> String {
    std::fs::read_to_string(&h.out).unwrap_or_default()
}

async fn audits(h: &H, prefix: &str) -> Vec<AuditEntry> {
    h.e.store().list_audit(AuditFilter { action_prefix: Some(prefix.into()), limit: Some(500), ..Default::default() }).await.expect("audit")
}

async fn friction(h: &H) -> Vec<hangar_core::friction::Event> {
    h.e.friction_flush().await;
    h.e.store().friction_since(Utc::now() - chrono::Duration::days(1)).await.expect("friction")
}

async fn until<F: std::future::Future<Output = bool>>(what: &str, f: impl Fn() -> F) {
    for _ in 0..600 {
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
    h.e.note_delivered(&d.id, "macos").await;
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
    // It waits as any draft does, and the notification that told the owner started its countdown.
    assert_eq!(d.status, DraftStatus::Pending);
    until("the desktop notification to start the countdown", || async { state(&h, &d).await == "running" }).await;
    let c = row(&h, &d).await;
    assert_eq!((c.delivered_via.as_deref(), c.delay_secs), (Some("macos"), 1800));
    assert_eq!(c.due_at, Some(h.clock.now() + chrono::Duration::seconds(1800)));
    // Not before its time, however many passes.
    assert_eq!(run_for(&h, 29 * 60).await, 0);
    assert_eq!(draft(&h, &d).await.status, DraftStatus::Pending);
    assert_eq!(logged(&h), "");
    // At its time it goes, once, as Hangar's send and never as the owner's decision, against what was shown.
    assert_eq!(run_for(&h, 60).await, 1);
    assert_eq!(h.e.pass_countdowns().await, 0, "a second pass finds nothing to send");
    assert_eq!(draft(&h, &d).await.status, DraftStatus::Sent);
    assert_eq!(logged(&h), "Digest ready");
    assert_eq!(state(&h, &d).await, "sent");
    let approved = audits(&h, "draft.approved").await;
    let mine = approved.iter().find(|a| a.subject == format!("draft:{}", d.id)).expect("approved");
    assert_eq!((mine.actor.as_str(), mine.detail["channel"].as_str()), ("hangar", Some("countdown")));
    assert_eq!(audits(&h, "countdown.sent").await.len(), 1);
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
    assert_eq!(logged(&h), "");
    let f = friction(&h).await;
    let stop = f.iter().find(|e| e.kind == Kind::CountdownStopped).expect("a stop is counted");
    assert_eq!(stop.duration_ms, Some(600_000), "how long it had counted");
    // It is an ordinary draft now: the owner's own approval sends it and counts as a decision.
    approve(&h, &d).await;
    assert_eq!(logged(&h), "Digest ready");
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
    assert_eq!((state(&h, &d).await.as_str(), logged(&h).as_str()), ("approved", "Digest ready"));
    // Its time comes and nothing is sent twice.
    assert_eq!(run_for(&h, 3600).await, 0);
    assert_eq!(logged(&h), "Digest ready");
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
    assert_eq!(logged(&h), "");
    // The owner decided first: the countdown finds nothing to send.
    let e = running(&h, "log", "Second").await;
    run_for(&h, 1740).await;
    approve(&h, &e).await;
    assert_eq!(run_for(&h, 120).await, 0);
    assert_eq!(logged(&h), "Second", "once");
}

// ---- every exclusion waits -------------------------------------------------------------------

/// `d`'s countdown ended for `why`: the draft waits in the Inbox and nothing went, however long it is left.
async fn waits(h: &H, d: &Draft, why: &str) {
    h.e.note_delivered(&d.id, "macos").await;
    run_for(h, 3600).await;
    let c = row(h, d).await;
    assert_eq!(c.state, "ended", "{why}: {c:?}");
    assert!(c.why.as_deref().is_some_and(|w| w.contains(why)), "{why}: {:?}", c.why);
    assert_eq!(draft(h, d).await.status, DraftStatus::Pending, "{why}: it waits in the Inbox");
    assert_eq!(logged(h), "", "{why}: nothing went");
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
    assert_eq!((draft(&h, &d).await.status, logged(&h).as_str()), (DraftStatus::Pending, ""));
}

#[tokio::test]
async fn a_draft_still_being_checked_waits_for_the_check_and_is_never_ended_by_it() {
    let h = harness();
    let d = waiting(&h, "reply", "Reply").await;
    let named = DeliveryTarget { message_id: Some("m1".into()), to: vec!["dev@example.org".into()], ..Default::default() };
    h.e.store().set_delivery(&d.id, &named).await.expect("saved");
    h.e.note_delivered(&d.id, "macos").await;
    run_for(&h, 60).await;
    assert_eq!(state(&h, &d).await, "awaiting", "told, and waiting for Hangar to finish reading where it goes");
}

// ---- never unseen ----------------------------------------------------------------------------

#[tokio::test]
async fn a_countdown_does_not_start_until_a_notification_reached_the_owner() {
    // No desktop that can show one, and no channel: nobody was told.
    let h = harness_with(FILE, RecordingNotifier::default());
    let d = propose(&h, "Digest ready").await;
    until("the alert", || async { !h.e.store().list_alerts(Some(AlertKind::Approval), None, 10).await.expect("alerts").is_empty() }).await;
    assert_eq!(run_for(&h, 6 * 3600).await, 0);
    assert_eq!((state(&h, &d).await.as_str(), draft(&h, &d).await.status), ("awaiting", DraftStatus::Pending));
    assert_eq!(row(&h, &d).await.delivered_at, None);
    assert_eq!(logged(&h), "");
}

#[tokio::test]
async fn a_post_a_channel_refused_is_not_a_delivery_and_one_it_took_is() {
    let h = harness_with(FILE, RecordingNotifier::default());
    *h.sender.code.lock().expect("code") = 403;
    h.e.set_alert_channel(
        ChannelKind::Slack,
        Some(Secret::Slack { url: "https://hooks.slack.com/services/T0/B0/x".into() }),
        vec![AlertKind::Approval],
    )
    .await
    .expect("set up");
    let d = propose(&h, "Digest ready").await;
    until("the refused post", || async { !h.sender.requests().is_empty() }).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(state(&h, &d).await, "awaiting", "a refused post told nobody");
    // The next draft's post is taken.
    *h.sender.code.lock().expect("code") = 200;
    let e = propose(&h, "Second").await;
    until("the countdown to start", || async { state(&h, &e).await == "running" }).await;
    assert_eq!(row(&h, &e).await.delivered_via.as_deref(), Some("slack"));
}

#[tokio::test]
async fn a_message_held_for_quiet_hours_counts_when_it_is_sent_not_when_it_was_held() {
    let h = harness_with(FILE, RecordingNotifier::default());
    h.e.set_alert_channel(
        ChannelKind::Slack,
        Some(Secret::Slack { url: "https://hooks.slack.com/services/T0/B0/x".into() }),
        vec![AlertKind::Approval],
    )
    .await
    .expect("set up");
    let around = hangar_engine::quiet::window_around(Local::now(), chrono::Duration::hours(1), chrono::Duration::hours(2));
    h.e.set_alert_quiet(Some(ChannelKind::Slack), around).await.expect("quiet hours");
    let d = propose(&h, "Digest ready").await;
    until("the alert", || async { !h.e.store().list_alerts(Some(AlertKind::Approval), None, 10).await.expect("alerts").is_empty() }).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(h.sender.requests().is_empty(), "held for quiet hours");
    // While the hours last, nothing is sent and nothing starts.
    advance(&h, 3600);
    h.e.send_digests_at(h.clock.local()).await;
    h.e.pass_countdowns().await;
    assert_eq!(state(&h, &d).await, "awaiting");
    // Once they are over, the folded message goes, and that is when it starts.
    advance(&h, 2 * 3600);
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 1);
    let c = row(&h, &d).await;
    assert_eq!((c.state.as_str(), c.delivered_via.as_deref()), ("running", Some("slack")));
    assert_eq!(c.started_at, Some(h.clock.now()));
    assert_eq!(run_for(&h, 1800).await, 1);
    assert_eq!(logged(&h), "Digest ready");
}

#[tokio::test]
async fn quiet_hours_and_away_time_do_not_count_and_what_was_left_is_kept() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    run_for(&h, 20 * 60).await;
    assert_eq!(state(&h, &d).await, "running");
    // Quiet hours begin on this computer: it pauses with what was left (10 minutes), and never sends meanwhile.
    let around = hangar_engine::quiet::window_around(Local::now(), chrono::Duration::hours(0), chrono::Duration::hours(3));
    h.e.set_alert_quiet(None, around).await.expect("quiet hours");
    run_for(&h, 30).await;
    let c = row(&h, &d).await;
    assert_eq!((c.state.as_str(), c.paused_for.as_deref(), c.remaining_secs), ("paused", Some("quiet"), Some(600)));
    assert_eq!(run_for(&h, 2 * 3600).await, 0);
    assert_eq!(logged(&h), "");
    // After them (they ended three hours after they began) it counts again from what was left, and sends once that is up.
    // (A quiet window is written in whole minutes, so it ends within a minute of three hours.)
    run_for(&h, 2400).await;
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
    assert_eq!(logged(&h), "Digest ready");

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
    assert_eq!((draft(&h, &d).await.status, logged(&h).as_str()), (DraftStatus::Pending, ""));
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
    assert_eq!(logged(&h), "");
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
    assert_eq!((draft(&h, &d).await.status, logged(&h).as_str()), (DraftStatus::Pending, ""));
    // The owner's own approval still works on what they read.
    approve(&h, &d).await;
    assert_eq!(logged(&h), "Something else entirely");
}

#[tokio::test]
async fn a_step_switched_off_while_it_counts_ends_it_and_a_later_draft_gets_none() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    write(h.home.path(), "automations/digest/automation.yaml", PLAIN);
    h.e.reload();
    assert_eq!(run_for(&h, 3600).await, 0);
    assert_eq!(state(&h, &d).await, "ended");
    assert_eq!(logged(&h), "");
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
    h.e.note_delivered(&e.id, "macos").await;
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
    let print = h.e.autopilot_print("digest").await.expect("print");
    for i in 0..n {
        let at = h.clock.now() - chrono::Duration::days(ends + n - i);
        let d = make_at(h, "digest", "log", "Digest ready", DraftStatus::Sent, at, Some(at + chrono::Duration::hours(1))).await;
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
                detail: "log".into(),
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
        until("the countdown to start", || async { state(&h, &d).await == "running" }).await;
        assert_eq!(run_for(&h, 1800).await, 1);
    }
    let offers = h.e.suggestions(Some("digest"), &[SuggestionStatus::Pending]).await.expect("suggestions");
    let auto =
        offers.iter().find(|s| s.suggestion.facet == "autopilot.log").expect("autopilot offered once ten unchanged approvals are in");
    assert_eq!(auto.autopilot.as_ref().map(|a| a.count), Some(10));
}

// ---- the offer -------------------------------------------------------------------------------

#[tokio::test]
async fn the_offer_is_made_from_five_unchanged_approvals_written_narrowly_and_replaced_by_an_autopilot() {
    let h = harness_with(PLAIN, RecordingNotifier::showing());
    approvals(&h, 5, 1).await;
    assert_eq!(h.e.check_send_afters().await, 1);
    assert_eq!(h.e.check_send_afters().await, 0, "once");
    let offers = h.e.suggestions(Some("digest"), &[SuggestionStatus::Pending]).await.expect("suggestions");
    let offer = offers.iter().find(|s| s.suggestion.facet == "send_after.log").expect("offered");
    let view = offer.send_after.as_ref().expect("its view");
    assert_eq!((view.count, view.delay_secs, view.record.len()), (5, 1800, 5));
    assert!(offer.question.as_ref().is_some_and(|q| q.choices.iter().any(|c| c.widens)), "it widens: Hangar says so");
    // Accepting writes one entry, narrow, and the policy stays approve.
    let dry = h.e.apply_suggestion(&offer.suggestion.id, None, true).await.expect("preview");
    h.e.apply_suggestion(&offer.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    let path = h.home.path().join("automations/digest/automation.yaml");
    let file = std::fs::read_to_string(&path).expect("file");
    assert!(file.contains("send_after:\n  log:\n    delay: 30m\n"), "{file}");
    assert!(file.contains("targets: [\"example/lumen#7\"]") && file.contains("max_chars: 50"), "narrow: only what was used\n{file}");
    assert!(!file.contains("log: auto") && !file.contains("autopilot:"), "{file}");
    let on = h.e.send_afters().await.expect("on");
    assert_eq!((on.len(), on[0].delay_secs), (1, 1800));
    // Five more approvals earn an autopilot, which replaces it in one edit: the file never holds both.
    approvals(&h, 5, 8).await;
    let auto = h.e.suggest_autopilot("digest", "log").await.expect("judged").expect("an autopilot is offered");
    let dry = h.e.apply_suggestion(&auto.id, None, true).await.expect("preview");
    h.e.apply_suggestion(&auto.id, Some(&dry.hash), false).await.expect("applied");
    let file = std::fs::read_to_string(&path).expect("file");
    assert!(file.contains("log: auto") && !file.contains("send_after:") && file.contains("autopilot:"), "{file}");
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
async fn a_paused_countdown_ends_when_it_is_not_allowed_any_more_and_one_through_a_removed_channel_does_not_start() {
    let h = harness();
    let d = running(&h, "log", "Digest ready").await;
    let around = hangar_engine::quiet::window_around(Local::now(), chrono::Duration::hours(0), chrono::Duration::hours(3));
    h.e.set_alert_quiet(None, around).await.expect("quiet hours");
    run_for(&h, 30).await;
    assert_eq!(state(&h, &d).await, "paused");
    write(h.home.path(), "automations/digest/automation.yaml", PLAIN);
    h.e.reload();
    run_for(&h, 30).await;
    assert_eq!(state(&h, &d).await, "ended");
    // A notification through a channel that is not set up any more tells nothing: it does not start.
    let h = harness();
    let e = waiting(&h, "log", "Second").await;
    h.e.note_delivered(&e.id, "slack").await;
    run_for(&h, 60).await;
    assert_eq!(state(&h, &e).await, "awaiting");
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
    assert_eq!((draft(&h, &d).await.status, logged(&h).as_str()), (DraftStatus::Pending, ""));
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
    let around = hangar_engine::quiet::window_around(Local::now(), chrono::Duration::hours(0), chrono::Duration::hours(3));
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
    let t = h.e.today(Some(h.clock.now() - chrono::Duration::days(1))).await;
    let news = t.news.lines.iter().find(|l| l.kind == "auto_sent" && l.href.contains(&sent.id)).expect("news");
    assert!(news.detail.contains("sent because nobody stopped it"), "{}", news.detail);
}

#[tokio::test]
async fn an_offer_is_withdrawn_when_the_record_breaks_undone_and_never_made_where_it_cannot_be() {
    let h = harness_with(PLAIN, RecordingNotifier::showing());
    approvals(&h, 5, 1).await;
    // A hold keeps it from being offered at all.
    h.e.store().trip("digest", "some-run").await.expect("trip");
    assert_eq!(h.e.check_send_afters().await, 0);
    h.e.store().release_trip("digest", None).await.expect("released");
    assert_eq!(h.e.check_send_afters().await, 1);
    // A rejection after it was offered ends the record: the offer is withdrawn with the reason.
    let rejected = make(&h, "digest", "log", "Digest ready", DraftStatus::Rejected).await;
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
    approvals(&h, 5, 1).await;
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
    approvals(&h, 5, 1).await;
    assert_eq!(h.e.check_send_afters().await, 1);
    let offer = h.e.suggestions(Some("digest"), &[SuggestionStatus::Pending]).await.expect("list").remove(0);
    h.e.dismiss_suggestion(&offer.suggestion.id).await.expect("kept as is");
    assert_eq!(h.e.check_send_afters().await, 0, "kept as is is remembered");
    let h = harness_with(PLAIN, RecordingNotifier::showing());
    approvals(&h, 5, 1).await;
    assert_eq!(h.e.check_send_afters().await, 1);
    write(h.home.path(), "automations/digest/automation.yaml", FILE);
    h.e.reload();
    let stale = h.e.suggestions(Some("digest"), &[SuggestionStatus::Stale]).await.expect("list");
    assert!(stale[0].suggestion.reason.as_deref().is_some_and(|r| r.contains("delayed send")), "{:?}", stale[0].suggestion.reason);
}

#[tokio::test]
async fn what_this_computer_held_counts_when_its_summary_or_quiet_message_is_shown() {
    // Quiet hours on this computer hold the notification; the message shown when they end is the one that tells you.
    let h = harness();
    let around = hangar_engine::quiet::window_around(Local::now(), chrono::Duration::hours(1), chrono::Duration::hours(2));
    h.e.set_alert_quiet(None, around).await.expect("quiet hours");
    let d = propose(&h, "Digest ready").await;
    until("the alert", || async { !h.e.store().list_alerts(Some(AlertKind::Approval), None, 10).await.expect("alerts").is_empty() }).await;
    run_for(&h, 600).await;
    assert_eq!(state(&h, &d).await, "awaiting", "held, not shown");
    advance(&h, 3 * 3600);
    h.e.send_digests_at(h.clock.local()).await;
    assert_eq!(row(&h, &d).await.delivered_via.as_deref(), Some("macos"));
    assert_eq!(state(&h, &d).await, "running");

    // A daily summary on this computer is the same: it counts when it is shown.
    let h = harness();
    h.e.set_alert_when(None, hangar_core::alerts::When::Daily("00:00".into())).await.expect("daily");
    let d = propose(&h, "Digest ready").await;
    until("the alert", || async { !h.e.store().list_alerts(Some(AlertKind::Approval), None, 10).await.expect("alerts").is_empty() }).await;
    run_for(&h, 600).await;
    assert_eq!(state(&h, &d).await, "awaiting", "held for the summary");
    advance(&h, 24 * 3600);
    h.e.send_digests_at(h.clock.local()).await;
    assert_eq!(state(&h, &d).await, "running");
}
