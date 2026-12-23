//! Deciding a draft from the desktop notification (#72), against a stand-in notification service
//! (`RecordingNotifier::with_actions`) that records the offers it is given and reports presses. The
//! D-Bus side (who may press) is tested in `notify_dbus` against an in-test service; these tests
//! start from what the notifier hands the engine.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::alerts::ChannelKind;
use hangar_core::enums::{Agent, CheckStatus, DraftStatus};
use hangar_core::model::Draft;
use hangar_core::remote::{self, Via};
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::{ActionsStatus, DesktopEvent, DesktopOffer, RecordingNotifier};
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::{AuditFilter, DraftFilter, Store};
use serde_json::{Map, json};

/// The unique bus name of the stand-in notification service.
const SERVICE: &str = ":1.50";

/// A fake Claude Code at `<home>/fake-claude` (the only tool installed: Codex and Antigravity point nowhere), and what
/// `hangar.yaml` says about it.
fn yaml(r: &Path, notifications: bool) -> String {
    let bin = r.join("fake-claude");
    common::tool_saying(&bin, "9.8.7 (Claude Code)", r#"{"loggedIn":true}"#);
    format!(
        "notifications: {notifications}\nclaude_binary: {}\nmin_free_disk_gb: 0\nagents:\n  codex: {{ binary: no-codex-here }}\n  antigravity: {{ binary: no-agy-here }}\n",
        bin.display()
    )
}

/// What Verify safety recorded for the fake Claude Code on its current version: every line passed, and the session
/// bus line as `bus` (none: the line was never run, as for a version verified before it existed).
async fn verified(e: &Engine, bus: Option<CheckStatus>) {
    let check = |id: &str, status| hangar_core::model::CheckResult {
        id: id.into(),
        category: "x".into(),
        label: id.into(),
        status,
        detail: String::new(),
        remedy: None,
    };
    let mut checks = vec![check("ran", CheckStatus::Pass)];
    checks.extend(bus.map(|s| check(hangar_confine::probe::SESSION_BUS_CHECK, s)));
    checks.push(hangar_engine::agents::standin_hard_link_check("refused"));
    let v = hangar_engine::agents::Verification {
        agent: Agent::Claude,
        version: "9.8.7".into(),
        probe: hangar_engine::agents::PROBE,
        at: chrono::Utc::now(),
        passed: !checks.iter().any(|c| c.status == CheckStatus::Fail),
        checks,
        tokens: None,
        cost_usd: None,
        started_by: Default::default(),
    };
    e.save_agent_verification(&v).await.expect("saved");
}

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
    notifier: RecordingNotifier,
    clock: hangar_engine::Clock,
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

async fn harness() -> H {
    harness_with(|_| {}, hangar_engine::Clock::system()).await
}

async fn harness_with(extra: impl FnOnce(&Path), clock: hangar_engine::Clock) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", &yaml(r, false));
    write(
        r,
        "actions.yaml",
        "reply:\n  name: Reply\n  type: manual\nsecret:\n  name: Secret reply\n  type: manual\n  never_remote: true\nstrict:\n  name: Strict reply\n  type: manual\n  contract: { must_not_contain: [forbidden] }\n",
    );
    write(r, "automations/vote/automation.yaml", "name: Vote\ninputs: [{ name: rc, required: true }]\npermissions: { default: approve }\n");
    extra(r);
    let exec = ScriptedExecutor::new();
    let notifier = RecordingNotifier::with_actions(SERVICE);
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(notifier.clone()))
        .clock(clock.clone())
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    // Every installed tool has shown it cannot reach the session bus: buttons may be offered.
    verified(&e, Some(CheckStatus::Pass)).await;
    H { home, e, exec, notifier, clock }
}

/// Buttons turned on, and the engine listening to the service.
async fn on(h: &H) {
    h.e.set_desktop_decide(true).await.expect("turned on");
    h.e.spawn_chat();
}

async fn until(f: impl Fn() -> bool) {
    for _ in 0..3000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out");
}

async fn status_is(e: &Engine, id: &str, want: DraftStatus) {
    for _ in 0..3000 {
        if e.store().get_draft(id).await.expect("draft").status == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("draft {id} never became {want}");
}

/// A run of `vote` that proposes one draft; the draft, waiting.
async fn propose(h: &H, action: &str, subject: &str, body: &str) -> Draft {
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": action, "subject": subject, "body": body, "rationale": "You asked to weigh in." }] }));
    let run =
        h.e.start_run("vote", StartRun::manual(json!({ "rc": "1" }).as_object().cloned().unwrap_or_else(Map::new))).await.expect("starts");
    for _ in 0..3000 {
        let r = h.e.store().get_run(&run.id).await.expect("run");
        if r.status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.e.store().list_drafts(DraftFilter { run_id: Some(run.id), ..Default::default() }).await.expect("drafts").remove(0)
}

/// The `n`th offer the service was given: its id and what it shows.
fn offer(h: &H, n: usize) -> (u32, DesktopOffer) {
    h.notifier.offers.lock().expect("offers")[n].clone()
}

fn offers(h: &H) -> usize {
    h.notifier.offers.lock().expect("offers").len()
}

fn key_of(o: &DesktopOffer, label: &str) -> Option<String> {
    o.buttons.iter().find(|(_, l)| l == label).map(|(k, _)| k.clone())
}

fn labels(o: &DesktopOffer) -> Vec<&str> {
    o.buttons.iter().map(|(_, l)| l.as_str()).collect()
}

fn press(h: &H, id: u32, key: &str, from: &str) {
    h.notifier.emit(DesktopEvent::Action { id, key: key.to_string(), owner: from.to_string() });
}

/// What the owner was told in notifications of their own (not offers).
fn told(h: &H) -> Vec<String> {
    h.notifier.sent.lock().expect("sent").iter().map(|(t, b)| format!("{t}: {b}")).collect()
}

async fn told_has(h: &H, part: &str) {
    for _ in 0..3000 {
        if told(h).iter().any(|t| t.contains(part)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never told {part:?}; told {:?}", told(h));
}

async fn audit_of(e: &Engine, subject: &str) -> Vec<hangar_core::model::AuditEntry> {
    e.store().list_audit(AuditFilter { subject: Some(subject.to_string()), ..Default::default() }).await.expect("audit")
}

fn base() -> &'static str {
    "http://127.0.0.1:7878"
}

#[tokio::test]
async fn approving_from_the_notification_decides_once_through_the_inbox_gate_with_the_text_shown() {
    let h = harness().await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: [VOTE] 1.0", "+1 (non-binding)").await;
    until(|| offers(&h) == 1).await;
    let (id, shown) = offer(&h, 0);

    // What the notification says is what the chats say: the draft in full, and where to open it.
    let notice = remote::notice(&d, "Reply", base());
    assert_eq!((shown.summary.as_str(), shown.body.as_str()), (notice.summary.as_str(), notice.body.as_str()));
    for part in ["vote proposes: Reply", "Subject: Re: [VOTE] 1.0", "┃ +1 (non-binding)", &format!("#/inbox/{}", d.id)] {
        assert!(format!("{}\n{}", shown.summary, shown.body).contains(part), "{part}");
    }
    assert_eq!(labels(&shown), ["Approve", "Reject", "Open", "Open"], "Open also answers a click on the notification (`default`)");
    assert!(told(&h).is_empty(), "the offer replaces the plain notification: one notification, not two");

    let approve = key_of(&shown, "Approve").expect("approve");
    press(&h, id, &approve, SERVICE);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
    told_has(&h, "Hangar: decided: Approved.").await;
    assert!(h.notifier.closed.lock().expect("closed").contains(&id), "a decision closes the notification");

    // Named in the audit log, and shown by the Inbox.
    let approved = audit_of(&h.e, &format!("draft:{}", d.id)).await.into_iter().find(|a| a.action == "draft.approved").expect("approved");
    assert_eq!(approved.detail["channel"], "desktop");
    assert_eq!(h.e.store().decided_via(&d.id).await.expect("via"), Some(Via::Desktop));
    let view = h.e.remote_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await;
    assert_eq!(view.decided_via, Some(Via::Desktop));
    assert!(offered(&h.e, &d.id).await == 0, "no offer of it is open now");

    // Replayed, or through the sibling button: the notification is gone and nothing is open for its id, so
    // the signal is ignored. Nothing is decided twice.
    press(&h, id, &approve, SERVICE);
    press(&h, id, &key_of(&shown, "Reject").expect("reject"), SERVICE);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(told(&h).len(), 1);
    assert_eq!(audit_of(&h.e, &format!("draft:{}", d.id)).await.iter().filter(|a| a.action == "draft.approved").count(), 1, "decided once");
}

/// How many offers of the draft are open.
async fn offered(e: &Engine, draft: &str) -> usize {
    e.store().offers_for(draft).await.expect("offers").iter().filter(|o| o.state == "open").count()
}

#[tokio::test]
async fn rejecting_from_the_notification_rejects() {
    let h = harness().await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| offers(&h) == 1).await;
    let (id, shown) = offer(&h, 0);
    press(&h, id, &key_of(&shown, "Reject").expect("reject"), SERVICE);
    status_is(&h.e, &d.id, DraftStatus::Rejected).await;
    told_has(&h, "Hangar: decided: Rejected.").await;
    assert_eq!(h.e.store().decided_via(&d.id).await.expect("via"), Some(Via::Desktop));
}

#[tokio::test]
async fn only_the_notification_service_that_was_offered_to_counts_and_nothing_is_burned_by_others() {
    let h = harness().await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| offers(&h) == 1).await;
    let (id, shown) = offer(&h, 0);
    let approve = key_of(&shown, "Approve").expect("approve");

    // The notifier already drops a signal from any other sender; if one named another service than the
    // offer was made to, the engine drops it too, and records it. The token is not touched.
    press(&h, id, &approve, ":1.99");
    until(|| true).await;
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    let why: Vec<String> = audit_of(&h.e, &format!("draft:{}", d.id))
        .await
        .iter()
        .filter(|a| a.action == "remote.refused")
        .filter_map(|a| a.detail["why"].as_str().map(str::to_string))
        .collect();
    assert_eq!(why, ["wrong_service"]);

    // A notification Hangar did not make (an id no offer has) decides nothing, and says nothing.
    press(&h, id + 100, &approve, SERVICE);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    assert!(told(&h).is_empty());

    // The button still works for the right service: it was not burned.
    press(&h, id, &approve, SERVICE);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
}

#[tokio::test]
async fn a_changed_or_already_decided_draft_is_refused_with_a_reason_and_nothing_is_sent() {
    let h = harness().await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: x", "the text the owner saw").await;
    until(|| offers(&h) == 1).await;
    let (id, shown) = offer(&h, 0);

    let mut changed = d.clone();
    changed.body = "a different text".into();
    assert!(h.e.store().update_draft(changed, DraftStatus::Pending).await.expect("edited"));
    press(&h, id, &key_of(&shown, "Approve").expect("approve"), SERVICE);
    told_has(&h, "changed after it was shown").await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    assert!(h.notifier.closed.lock().expect("closed").contains(&id), "its buttons are taken away");

    // Decided in the Inbox meanwhile: refused, and the notification is gone with its buttons dead.
    let d2 = propose(&h, "reply", "Re: y", "second").await;
    until(|| offers(&h) == 2).await;
    let (id2, shown2) = offer(&h, 1);
    h.e.approve_draft(&d2.id, Default::default()).await.expect("approved in the Inbox");
    until(|| h.notifier.closed.lock().expect("closed").contains(&id2)).await;
    press(&h, id2, &key_of(&shown2, "Approve").expect("approve"), SERVICE);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(audit_of(&h.e, &format!("draft:{}", d2.id)).await.iter().filter(|a| a.action == "draft.approved").count(), 1);

    // The gate itself refuses a stale hash, whoever asks.
    let stale =
        h.e.decide_draft_via(
            &d.id,
            Default::default(),
            hangar_engine::deliver::Deliver::Send,
            hangar_engine::remote::Origin { via: Via::Desktop, expect: Some(h.e.draft_seen(&d).await) },
        )
        .await;
    assert!(matches!(stale, Err(EngineError::Conflict(m)) if m.contains("changed")));
}

#[tokio::test]
async fn a_text_too_long_to_read_in_the_notification_offers_reject_and_open_only() {
    let h = harness().await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: long", &"word ".repeat(2000)).await;
    until(|| offers(&h) == 1).await;
    let (id, shown) = offer(&h, 0);
    assert_eq!(labels(&shown), ["Reject", "Open", "Open"], "no Approve for text that was not shown whole");
    assert!(shown.body.contains("Too long to approve here") && shown.body.contains(&format!("#/inbox/{}", d.id)));
    // Not even a token for it was made.
    let o = h.e.store().offers_for(&d.id).await.expect("offers").remove(0);
    assert_eq!(o.channel, ChannelKind::Desktop);
    press(&h, id, "a.0123456789abcdef0123456789abcdef", SERVICE);
    told_has(&h, "Hangar does not know this button").await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    press(&h, id, &key_of(&shown, "Reject").expect("reject"), SERVICE);
    status_is(&h.e, &d.id, DraftStatus::Rejected).await;
}

#[tokio::test]
async fn text_with_hidden_characters_never_reaches_a_notification_with_buttons() {
    let h = harness().await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: hidden", "pay\u{202e}now").await;
    // The contract check refuses such a draft when it is proposed, so it never waits and is never offered
    // (`notice` also refuses to approve it, tested in core).
    assert_ne!(d.status, DraftStatus::Pending);
    assert_eq!(h.e.remote_refusal(&d).await, Some(remote::Refusal::Contract));
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(offers(&h), 0);
}

#[tokio::test]
async fn the_same_exclusions_as_chat_keep_buttons_off_and_the_plain_notification_goes() {
    let h = harness_with(
        |r| {
            write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search]\n    destructive: [mcp__g__delete_thread]\n");
            write(
                r,
                "actions.yaml",
                "reply:\n  name: Reply\n  type: manual\nsecret:\n  name: Secret reply\n  type: manual\n  never_remote: true\npurge:\n  name: Delete a thread\n  type: agent\n  connector: gmail\n  find: [mcp__g__search]\n  send: mcp__g__delete_thread\n  instructions: Delete.\n",
            );
        },
        hangar_engine::Clock::system(),
    )
    .await;
    on(&h).await;
    let secret = propose(&h, "secret", "Re: a", "text").await;
    assert_eq!(h.e.remote_refusal(&secret).await, Some(remote::Refusal::NeverRemote));
    // The Inbox says why, though no chat is set up: the desktop carries buttons.
    assert!(h.e.remote_view(&secret).await.inbox_only.is_some_and(|w| w.contains("never_remote")));
    let purge = propose(&h, "purge", "Delete", "text").await;
    assert_eq!(h.e.remote_refusal(&purge).await, Some(remote::Refusal::Destructive));
    until(|| told(&h).len() == 2).await;
    assert_eq!(offers(&h), 0, "their text never reached a notification with buttons");

    // Held after it was offered: the press is refused at the gate.
    let ok = propose(&h, "reply", "Re: ok", "fine").await;
    until(|| offers(&h) == 1).await;
    let (id, shown) = offer(&h, 0);
    h.e.store().trip("vote", &ok.run_id).await.expect("held");
    press(&h, id, &key_of(&shown, "Approve").expect("approve"), SERVICE);
    told_has(&h, "Not decided here").await;
    assert_eq!(h.e.store().get_draft(&ok.id).await.expect("draft").status, DraftStatus::Pending);
    let not_offered = audit_of(&h.e, &format!("draft:{}", secret.id)).await;
    assert!(not_offered.iter().any(|a| a.action == "remote.not_offered" && a.detail["channel"] == "desktop"));
}

#[tokio::test]
async fn quiet_hours_and_snoozes_never_get_live_buttons_and_a_daily_summary_is_not_a_notification() {
    let h = harness_with(|_| {}, hangar_engine::Clock::manual()).await;
    on(&h).await;
    h.e.set_alert_quiet(None, hangar_engine::quiet::window_around(h.clock.local(), chrono::Duration::hours(1), chrono::Duration::hours(1)))
        .await
        .expect("quiet");
    let d = propose(&h, "reply", "Re: quiet", "text").await;
    // Held for the quiet hours: not shown, no button minted.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!((offers(&h), told(&h).len()), (0, 0));
    assert!(h.e.store().offers_for(&d.id).await.expect("offers").is_empty());
    assert!(matches!(h.e.offer_checked(&d.id).await, ()), "and the delivery check does not offer it either");
    assert_eq!(offers(&h), 0);

    // A snoozed draft is not offered.
    h.e.set_alert_quiet(None, hangar_core::alerts::Quiet::default()).await.expect("no quiet");
    h.e.snooze("draft", &d.id, hangar_engine::snooze::SnoozeFor::Preset("1h".into()), false).await.expect("snoozed");
    h.e.offer_checked(&d.id).await;
    assert_eq!(offers(&h), 0);

    // On a daily summary the desktop shows it in the summary, not as a notification of its own.
    h.e.set_alert_when(None, hangar_core::alerts::When::Daily("21:00".into())).await.expect("daily");
    let d2 = propose(&h, "reply", "Re: daily", "text").await;
    h.e.offer_checked(&d2.id).await;
    assert_eq!(offers(&h), 0);
}

/// Some notification daemons let any bus client invoke a notification's action, and the signal then comes from the
/// real service, so the sender check is not enough: Approve exists only while every installed tool has shown, on its
/// current version, that a run cannot reach the bus.
#[tokio::test]
async fn buttons_need_every_installed_tool_to_have_passed_the_session_bus_line_on_its_current_version() {
    let h = harness().await;
    for (bus, label) in [
        (None, "never run (a version verified before the line existed)"),
        (Some(CheckStatus::Warn), "could not run"),
        (Some(CheckStatus::Fail), "failed"),
    ] {
        verified(&h.e, bus).await;
        // The switch cannot be turned on, and says which tool to verify.
        let Err(EngineError::Invalid(m)) = h.e.set_desktop_decide(true).await else { panic!("turned on: {label}") };
        assert!(m.contains("verify Claude Code again first"), "{label}: {m}");
        let view = h.e.alerts_view().await.desktop_decide;
        assert!(!view.on && view.verify_first == ["Claude Code"], "{label}: {view:?}");
    }
    // A pass for another version of the tool is not this one's.
    let mut other = h.e.agent_verification(Agent::Claude).await.expect("recorded");
    other.version = "9.8.6".into();
    other.checks.push(hangar_core::model::CheckResult {
        id: hangar_confine::probe::SESSION_BUS_CHECK.into(),
        category: "x".into(),
        label: "x".into(),
        status: CheckStatus::Pass,
        detail: String::new(),
        remedy: None,
    });
    h.e.save_agent_verification(&other).await.expect("saved");
    assert!(h.e.set_desktop_decide(true).await.is_err(), "a pass for an older version counts for nothing");
    verified(&h.e, Some(CheckStatus::Pass)).await;
    on(&h).await;
    assert!(h.e.alerts_view().await.desktop_decide.verify_first.is_empty());

    // Verified, offered; then the tool's line stops holding (a new version, or a verify that failed): no new offer, the open
    // one is taken away on the next tick, and a press that still arrives is refused without touching its token.
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| offers(&h) == 1).await;
    let (id, shown) = offer(&h, 0);
    verified(&h.e, Some(CheckStatus::Fail)).await;
    let d2 = propose(&h, "reply", "Re: y", "text").await;
    until(|| told(&h).len() == 1).await;
    assert_eq!(offers(&h), 1, "no new offer: the plain notification went");
    assert!(h.e.store().offers_for(&d2.id).await.expect("offers").is_empty());
    press(&h, id, &key_of(&shown, "Approve").expect("approve"), SERVICE);
    told_has(&h, "verify Claude Code again first").await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    assert_eq!(offered(&h.e, &d.id).await, 1, "the refusal burned nothing");
    h.e.remote_upkeep().await;
    assert!(h.notifier.closed.lock().expect("closed").contains(&id));
    assert_eq!(offered(&h.e, &d.id).await, 0);
    // Verified again: offered again (the delivery check path), with a fresh button.
    verified(&h.e, Some(CheckStatus::Pass)).await;
    h.e.offer_checked(&d.id).await;
    assert_eq!(offers(&h), 2);
}

/// The card says which program answers as the notification service.
#[tokio::test]
async fn the_view_says_which_program_answers_as_the_service_only_while_it_is_available() {
    let h = harness().await;
    *h.notifier.program.lock().expect("program") = Some("/usr/bin/mako".into());
    assert_eq!(h.e.alerts_view().await.desktop_decide.answered_by.as_deref(), Some("/usr/bin/mako"));
    h.notifier.set_status(ActionsStatus::NoActions("no buttons".into()));
    assert_eq!(h.e.alerts_view().await.desktop_decide.answered_by, None);
}

/// A decision that lands while the service is still answering `Notify` closes the offer before it has a message:
/// the notification is taken away by the id the service then gives it. And the alert is recorded, and the chats'
/// offers are made, without waiting on a service that is slow.
#[tokio::test]
async fn a_draft_decided_while_its_notification_is_being_shown_has_it_taken_away_and_a_slow_service_holds_nothing_up() {
    let h = harness().await;
    on(&h).await;
    let slow = h.notifier.gate.clone().lock_owned().await;
    let d = propose(&h, "reply", "Re: slow", "text").await;
    // The offer is claimed and waiting on the service; the alert is recorded all the same.
    for _ in 0..3000 {
        let claimed = !h.e.store().offers_for(&d.id).await.expect("offers").is_empty();
        let recorded = !h.e.store().list_alerts(Some(hangar_core::alerts::Kind::Approval), None, 10).await.expect("alerts").is_empty();
        if claimed && recorded {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!h.e.store().list_alerts(Some(hangar_core::alerts::Kind::Approval), None, 10).await.expect("alerts").is_empty());
    h.e.approve_draft(&d.id, Default::default()).await.expect("approved in the Inbox");
    assert!(h.notifier.closed.lock().expect("closed").is_empty(), "nothing to close yet: the service has not answered");
    drop(slow);
    until(|| h.notifier.closed.lock().expect("closed").contains(&1)).await;
    assert_eq!(offered(&h.e, &d.id).await, 0);
}

/// A switch-off (or a tool that stopped being verified) while the service is still answering `Notify` finds the
/// claim without a message, which `close_channel_offers` leaves alone: the offer closes itself when the answer comes.
#[tokio::test]
async fn turning_it_off_or_losing_verification_while_a_notification_is_being_shown_leaves_nothing_open() {
    for lose_verification in [false, true] {
        let h = harness().await;
        on(&h).await;
        let slow = h.notifier.gate.clone().lock_owned().await;
        let d = propose(&h, "reply", "Re: x", "text").await;
        for _ in 0..3000 {
            if !h.e.store().offers_for(&d.id).await.expect("offers").is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(h.e.store().offers_for(&d.id).await.expect("offers").len(), 1, "claimed, the service has not answered");
        if lose_verification {
            verified(&h.e, Some(CheckStatus::Fail)).await;
        } else {
            h.e.set_desktop_decide(false).await.expect("off");
        }
        drop(slow);
        until(|| h.notifier.closed.lock().expect("closed").contains(&1)).await;
        assert_eq!(offered(&h.e, &d.id).await, 0, "no live token is left (verification lost: {lose_verification})");
        // The plain notification went instead, and nothing can decide the draft from the one that was shown.
        until(|| told(&h).len() == 1).await;
        let (id, shown) = offer(&h, 0);
        press(&h, id, &key_of(&shown, "Approve").expect("approve"), SERVICE);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    }
}

/// Approve only for a text a banner can show whole (at most 400 characters and 8 lines): the server is sent all of it,
/// but daemons clip, and a longer draft goes to the Inbox.
#[tokio::test]
async fn approve_is_offered_only_for_a_text_a_banner_can_show_whole() {
    let h = harness().await;
    on(&h).await;
    let chars = hangar_core::remote::DESKTOP_TEXT_CHARS;
    let lines = hangar_core::remote::DESKTOP_TEXT_LINES;
    let cases = [
        ("x".repeat(chars), true),
        ("x".repeat(chars + 1), false),
        (vec!["line"; lines].join("\n"), true),
        (vec!["line"; lines + 1].join("\n"), false),
    ];
    for (n, (body, approvable)) in cases.iter().enumerate() {
        propose(&h, "reply", &format!("Re: {n}"), body).await;
        until(|| offers(&h) == n + 1).await;
        let shown = offer(&h, n).1;
        assert_eq!(key_of(&shown, "Approve").is_some(), *approvable, "{n}: {}", shown.body);
        assert_eq!(shown.body.contains("Too long to approve here: open it in Hangar."), !approvable, "{n}");
        assert!(key_of(&shown, "Reject").is_some() && key_of(&shown, "Open").is_some());
    }
}

/// With the switch on, the card says when nothing will be offered for a reason the owner set.
#[tokio::test]
async fn the_view_says_why_nothing_will_be_offered_while_the_switch_is_on() {
    let h = harness().await;
    assert_eq!(h.e.alerts_view().await.desktop_decide.held_back, None, "off: nothing to say");
    on(&h).await;
    assert_eq!(h.e.alerts_view().await.desktop_decide.held_back, None);
    h.e.set_alert_when(None, hangar_core::alerts::When::Daily("18:30".into())).await.expect("daily");
    let v = h.e.alerts_view().await.desktop_decide;
    assert!(v.held_back.as_deref().is_some_and(|w| w.contains("daily summary at 18:30") && w.contains("no buttons")), "{v:?}");
    h.e.set_alert_when(None, hangar_core::alerts::When::Now).await.expect("at once");
    h.e.set_macos_muted(vec![hangar_core::alerts::Kind::Approval]).await.expect("muted");
    let v = h.e.alerts_view().await.desktop_decide;
    assert!(v.held_back.as_deref().is_some_and(|w| w.contains("muted")), "{v:?}");
    h.notifier.set_status(ActionsStatus::NoActions("no buttons".into()));
    assert_eq!(h.e.alerts_view().await.desktop_decide.held_back, None, "the state says it then");
}

/// A close that cannot be made yet (the service is still being asked, or just failed) is tried again, a few times.
#[tokio::test]
async fn closing_a_notification_is_tried_again_when_the_service_could_not_be_asked_yet() {
    let h = harness_with(|_| {}, hangar_engine::Clock::manual()).await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| offers(&h) == 1).await;
    let (id, _) = offer(&h, 0);
    h.notifier.set_status(ActionsStatus::Checking);
    h.e.approve_draft(&d.id, Default::default()).await.expect("approved");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(h.notifier.closed.lock().expect("closed").is_empty(), "the service could not be asked");
    // Still failing at the first retry, then it answers.
    h.notifier.set_status(ActionsStatus::Unavailable("just failed".into()));
    h.clock.until_timers(1).await;
    h.clock.advance(Duration::from_secs(10));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(h.notifier.closed.lock().expect("closed").is_empty());
    h.notifier.set_status(ActionsStatus::Available { owner: SERVICE.into() });
    h.clock.until_timers(1).await;
    h.clock.advance(Duration::from_secs(10));
    until(|| h.notifier.closed.lock().expect("closed").contains(&id)).await;
    // A service that will never carry buttons is not retried.
    let d2 = propose(&h, "reply", "Re: y", "text").await;
    until(|| offers(&h) == 2).await;
    h.notifier.set_status(ActionsStatus::NoActions("no buttons".into()));
    let waiting = h.clock.timers_waiting();
    h.e.approve_draft(&d2.id, Default::default()).await.expect("approved");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(h.clock.timers_waiting(), waiting, "nothing new waits to try again");
}

/// Away mode (#71) holds like quiet hours: no button is minted while it runs, and a draft that still waits when
/// the owner is back is offered fresh, once, instead of being folded into the "welcome back" notification.
#[tokio::test]
async fn no_buttons_are_minted_while_away_and_a_waiting_draft_is_offered_fresh_once_after_the_return() {
    // Notifications on: this Mac's alerts are recorded, so what the hold kept is there to be released.
    let h = harness_with(|r| write(r, "hangar.yaml", &yaml(r, true)), hangar_engine::Clock::manual()).await;
    on(&h).await;
    h.e.set_away(h.clock.now() + chrono::Duration::days(1), true, None).await.expect("away");
    let d = propose(&h, "reply", "Re: away", "text").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!((offers(&h), told(&h).len()), (0, 0), "held: nothing shown, no button");
    assert!(h.e.store().offers_for(&d.id).await.expect("offers").is_empty());
    h.e.offer_checked(&d.id).await;
    h.e.send_digests_at(h.clock.local()).await;
    assert_eq!(offers(&h), 0, "still away: no button, by any path");

    // Back: the draft waits still, so it is offered fresh, once, and is not also in the folded message.
    let episode = h.e.away_state().expect("state").expect("a period").episode;
    h.e.end_away(Some(&episode)).await.expect("back");
    h.e.send_digests_at(h.clock.local()).await;
    until(|| offers(&h) == 1).await;
    assert_eq!(labels(&offer(&h, 0).1), ["Approve", "Reject", "Open", "Open"]);
    h.e.send_digests_at(h.clock.local()).await;
    h.e.offer_checked(&d.id).await;
    assert_eq!(offers(&h), 1, "once");
    assert!(!told(&h).iter().any(|t| t.contains("held during quiet hours") && t.contains("Re: away")), "{:?}", told(&h));
    // The fresh notification is one the owner was sent: counted once, as sent, by the pass that offered it.
    h.e.friction_flush().await;
    let events = h.e.store().friction_since(chrono::Utc::now() - chrono::Duration::days(2)).await.expect("friction");
    let sent = |e: &&hangar_core::friction::Event| {
        e.kind == hangar_core::friction::Kind::NotificationSent
            && e.element.as_ref().is_some_and(|t| t.as_str() == "macos.approval")
            && e.entity.as_ref().is_some_and(|t| t.as_str() == d.id)
    };
    assert_eq!(events.iter().filter(sent).count(), 1, "{events:?}");
    // And the button decides through the gate.
    let (id, shown) = offer(&h, 0);
    press(&h, id, &key_of(&shown, "Approve").expect("approve"), SERVICE);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
}

#[tokio::test]
async fn the_kind_muted_on_the_desktop_and_the_switch_off_keep_it_plain() {
    let h = harness().await;
    // Off (the default): the plain notification, as before.
    propose(&h, "reply", "Re: x", "text").await;
    until(|| told(&h).len() == 1).await;
    assert_eq!(offers(&h), 0);
    // On, but the owner muted this kind on the desktop.
    on(&h).await;
    h.e.set_macos_muted(vec![hangar_core::alerts::Kind::Approval]).await.expect("muted");
    let d2 = propose(&h, "reply", "Re: y", "text").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(offers(&h), 0, "{}", d2.id);
    assert_eq!(told(&h).len(), 1, "nothing is shown for a muted kind");
}

#[tokio::test]
async fn a_service_that_refuses_or_changed_owner_falls_back_to_the_plain_notification() {
    let h = harness().await;
    on(&h).await;
    h.notifier.refuse_offers(true);
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| told(&h).len() == 1).await;
    assert!(h.e.store().offers_for(&d.id).await.expect("offers").is_empty(), "the claim was released");
    h.notifier.refuse_offers(false);

    // Another service owns the name by the time it takes the offer: its buttons could not be answered.
    h.notifier.shown_by(Some(":1.77"));
    let d2 = propose(&h, "reply", "Re: y", "text").await;
    until(|| told(&h).len() == 2).await;
    assert_eq!(offered(&h.e, &d2.id).await, 0);
    assert!(h.notifier.closed.lock().expect("closed").contains(&1), "its notification was taken away");
    h.notifier.shown_by(None);
}

#[tokio::test]
async fn turning_it_on_needs_a_service_with_buttons_and_off_takes_the_notifications_away() {
    let h = harness().await;
    for (status, why) in [
        (ActionsStatus::Unsupported, "macOS notifications cannot carry buttons"),
        (ActionsStatus::Off, "notifications: false"),
        (ActionsStatus::Unavailable("no session bus".into()), "no session bus"),
        (ActionsStatus::NoActions("the notification server has no buttons".into()), "has no buttons"),
    ] {
        h.notifier.set_status(status);
        let Err(EngineError::Invalid(m)) = h.e.set_desktop_decide(true).await else { panic!("turned on") };
        assert!(m.contains(why), "{m}");
        assert!(!h.e.alerts_view().await.desktop_decide.on);
    }
    h.notifier.set_status(ActionsStatus::Checking);
    h.e.set_desktop_decide(true).await.expect("while it is still being asked");
    h.notifier.set_status(ActionsStatus::Available { owner: SERVICE.into() });
    let view = h.e.alerts_view().await.desktop_decide;
    assert!(view.on && view.state == "available" && view.last_press.is_none(), "{view:?}");
    assert!(h.e.alerts_view().await.channels.iter().all(|c| c.channel != ChannelKind::Desktop), "it is not a channel");

    h.e.spawn_chat();
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| offers(&h) == 1).await;
    let (id, shown) = offer(&h, 0);
    h.e.set_desktop_decide(false).await.expect("off");
    assert!(h.notifier.closed.lock().expect("closed").contains(&id));
    assert!(!h.e.alerts_view().await.desktop_decide.on);
    // A press on the notification that was there: refused, nothing decided.
    press(&h, id, &key_of(&shown, "Approve").expect("approve"), SERVICE);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    let audit = audit_of(&h.e, "alerts:macos").await;
    assert!(audit.iter().any(|a| a.action == "alert.macos.decide" && a.detail["enabled"] == true));
    assert!(audit.iter().any(|a| a.action == "alert.macos.decide" && a.detail["enabled"] == false));
}

#[tokio::test]
async fn a_press_after_it_was_turned_off_is_refused_and_each_state_has_its_words() {
    let h = harness().await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| offers(&h) == 1).await;
    let (id, shown) = offer(&h, 0);
    // The setting is turned off behind the offer's back (the file, not the switch).
    let file = h.home.path().join("state/alerts.json");
    let mut s: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("read")).expect("json");
    s.as_object_mut().expect("object").remove("macos_decide");
    std::fs::write(&file, s.to_string()).expect("write");
    press(&h, id, &key_of(&shown, "Approve").expect("approve"), SERVICE);
    told_has(&h, "turned off").await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);

    for (status, state) in [
        (ActionsStatus::Unsupported, "macos"),
        (ActionsStatus::Off, "off"),
        (ActionsStatus::Checking, "checking"),
        (ActionsStatus::Unavailable("x".into()), "unavailable"),
        (ActionsStatus::NoActions("y".into()), "no_actions"),
    ] {
        h.notifier.set_status(status);
        assert_eq!(h.e.desktop_decide_view().await.state, state);
    }
}

#[tokio::test]
async fn open_opens_the_inbox_and_decides_nothing_and_a_dismissed_notification_kills_its_buttons() {
    let h = harness().await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| offers(&h) == 1).await;
    let (id, shown) = offer(&h, 0);
    for key in ["open", "default"] {
        press(&h, id, key, SERVICE);
    }
    until(|| h.notifier.opened.lock().expect("opened").len() == 2).await;
    assert!(h.notifier.opened.lock().expect("opened").iter().all(|u| *u == format!("{}/#/inbox/{}", base(), d.id)));
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    assert_eq!(offered(&h.e, &d.id).await, 1, "Open uses nothing up");

    // Expired on screen (1) leaves it in the notification centre, where the buttons still work.
    h.notifier.emit(DesktopEvent::Closed { id, reason: 1, owner: SERVICE.into() });
    // From another service: ignored.
    h.notifier.emit(DesktopEvent::Closed { id, reason: 2, owner: ":1.99".into() });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(offered(&h.e, &d.id).await, 1);
    // Dismissed by the owner (2): gone, and so are its tokens.
    h.notifier.emit(DesktopEvent::Closed { id, reason: 2, owner: SERVICE.into() });
    until_offers_closed(&h, &d.id).await;
    press(&h, id, &key_of(&shown, "Approve").expect("approve"), SERVICE);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    assert!(told(&h).is_empty(), "nothing is open for that id any more");
}

/// A notification id means something only to the service that issued it: after the name changed hands, the
/// old offer is retired and the draft offered again to the new service, and nothing is closed on the new one
/// under an id it never issued.
#[tokio::test]
async fn an_offer_made_to_another_service_is_retired_and_its_id_is_never_closed_on_the_new_one() {
    let h = harness().await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| offers(&h) == 1).await;
    let (old_id, old) = offer(&h, 0);
    h.notifier.set_status(ActionsStatus::Available { owner: ":1.77".into() });
    h.e.offer_checked(&d.id).await;
    assert_eq!(offers(&h), 2, "offered again, to the service that owns the name now");
    assert!(h.notifier.closed.lock().expect("closed").is_empty(), "nothing closed under an id the new service never issued");
    let offers_of = h.e.store().offers_for(&d.id).await.expect("offers");
    assert_eq!(offers_of.iter().filter(|o| o.state == "open").count(), 1);
    // A press the old service reports is ignored, and so is the old notification's id at the new one.
    press(&h, old_id, &key_of(&old, "Approve").expect("approve"), SERVICE);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    // Decided in the Inbox: the new notification is closed, on the service that has it.
    h.e.approve_draft(&d.id, Default::default()).await.expect("approved");
    until(|| h.notifier.closed.lock().expect("closed").contains(&offer(&h, 1).0)).await;
}

/// A server that closes a notification right after its button was pressed (the usual sequence) must not
/// close the offer before the press has used its token: what is reported about one notification is handled in order.
#[tokio::test]
async fn a_dismissal_that_follows_a_press_does_not_take_the_press_away() {
    let h = harness().await;
    on(&h).await;
    for n in 0..5 {
        let d = propose(&h, "reply", &format!("Re: {n}"), "text").await;
        until(|| offers(&h) == n + 1).await;
        let (id, shown) = offer(&h, n);
        press(&h, id, &key_of(&shown, "Approve").expect("approve"), SERVICE);
        h.notifier.emit(DesktopEvent::Closed { id, reason: 2, owner: SERVICE.into() });
        status_is(&h.e, &d.id, DraftStatus::Sent).await;
    }
}

async fn until_offers_closed(h: &H, draft: &str) {
    for _ in 0..3000 {
        if offered(&h.e, draft).await == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("still open");
}

#[tokio::test]
async fn an_offer_the_service_expired_closes_on_the_tick_undo_and_replacement_take_the_notification_away() {
    let h = harness().await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| offers(&h) == 1).await;
    let (id, _) = offer(&h, 0);
    h.e.store().age_offers(25).await.expect("aged");
    h.e.remote_upkeep().await;
    assert!(h.notifier.closed.lock().expect("closed").contains(&id), "its own 24 hours ran out");
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending, "an expiry decides nothing");
}

#[tokio::test]
async fn a_delivery_checked_later_is_offered_then_once_and_a_second_look_adds_no_second_notification() {
    let h = harness().await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| told(&h).len() == 1).await;
    on(&h).await;
    // The reply Hangar reads first is checked: now it can be offered with buttons.
    h.e.offer_checked(&d.id).await;
    assert_eq!(offers(&h), 1);
    h.e.offer_checked(&d.id).await;
    assert_eq!(offers(&h), 1, "already offered: the shortcut");
    // And an alert for it raised again finds it offered.
    assert_eq!(offered(&h.e, &d.id).await, 1);
    assert!(h.home.path().exists());
}

#[tokio::test]
async fn presses_while_busy_are_told_to_wait() {
    let h = harness().await;
    on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| offers(&h) == 1).await;
    let (id, shown) = offer(&h, 0);
    let approve = key_of(&shown, "Approve").expect("approve");
    // Far more presses at once than there are slots: the ones past the slots are told to wait, the first decides.
    for _ in 0..40 {
        press(&h, id, &approve, SERVICE);
    }
    told_has(&h, "Hangar is busy").await;
    told_has(&h, "Hangar: decided: Approved.").await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Sent, "decided once");
}

// ---- with send unless you stop it (#75) --------------------------------------------------------

/// A home whose `log` action is carried out by a command and has a 30 minute countdown, on a clock the test moves.
async fn countdown_home() -> H {
    harness_with(
        |r| {
            write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search]\n    write: [mcp__g__reply]\n");
            write(
                r,
                "actions.yaml",
                "log:\n  name: Log\n  type: agent\n  connector: gmail\n  send: mcp__g__reply\n  destination: [thread_id]\n  undo_secs: 3600\n  instructions: Reply.\n",
            );
            write(
                r,
                "automations/vote/automation.yaml",
                "name: Vote\ninputs: [{ name: rc, required: true }]\npermissions: { default: approve }\nsend_after:\n  log: { delay: 30m, contract: { targets: [\"example/lumen#7\"] } }\n",
            );
        },
        hangar_engine::Clock::manual(),
    )
    .await
}

/// A draft with a countdown is offered on the desktop with Approve and Reject only. Nothing in the notification
/// stops the countdown, so it neither names a delay nor starts one, and it is not replaced as it nears its expiry:
/// it is taken away.
#[tokio::test]
async fn a_notification_never_carries_a_stop_starts_a_countdown_or_is_replaced_before_it_expires() {
    use hangar_core::enums::{Closure, Policy, RunStatus, TriggerKind};
    let h = countdown_home().await;
    on(&h).await;
    // A draft that already went to the same place, so the place is known.
    let now = h.clock.now();
    let run = hangar_core::model::Run {
        id: hangar_core::model::new_id(),
        automation_id: "vote".into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: "Earlier".into(),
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
        created_at: now,
        started_at: Some(now),
        finished_at: Some(now),
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
    };
    h.e.store().save_run(run.clone()).await.expect("run");
    let earlier = Draft {
        id: hangar_core::model::new_id(),
        run_id: run.id,
        automation_id: "vote".into(),
        action: "log".into(),
        target: Some("example/lumen#7".into()),
        subject: Some("Earlier".into()),
        body: "earlier".into(),
        rationale: None,
        policy: Policy::Approve,
        status: DraftStatus::Sent,
        outcome: None,
        created_at: now,
        decided_at: Some(now),
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: false,
    };
    h.e.store().save_draft(earlier).await.expect("draft");

    h.exec.push_json(
        json!({ "summary": "s", "drafts": [{ "action": "log", "target": "example/lumen#7", "subject": "Digest", "body": "Digest ready" }] }),
    );
    let run =
        h.e.start_run("vote", StartRun::manual(json!({ "rc": "1" }).as_object().cloned().unwrap_or_else(Map::new))).await.expect("starts");
    until(|| offers(&h) == 1).await;
    let d = h.e.store().list_drafts(DraftFilter { run_id: Some(run.id), ..Default::default() }).await.expect("drafts").remove(0);
    let (id, shown) = offer(&h, 0);

    // Approve and Reject, and no Stop, nor a word about a delay.
    assert!(!labels(&shown).contains(&"Stop"), "{:?}", labels(&shown));
    assert!(key_of(&shown, "Approve").is_some() && key_of(&shown, "Reject").is_some());
    let text = format!("{}\n{}", shown.summary, shown.body);
    assert!(!text.contains("Stop") && !text.contains("30 min") && !text.contains("unless"), "{text}");

    // A notification handed to the desktop is not a delivery that can be stopped: the countdown does not start,
    // and a long wait sends nothing.
    h.clock.advance(Duration::from_secs(31 * 60));
    assert_eq!(h.e.pass_countdowns().await, 0);
    let c = h.e.store().countdown(&d.id).await.expect("read");
    assert!(c.as_ref().is_some_and(|c| c.delivered_via.is_none() && c.state == "awaiting"), "{c:?}");
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);

    // As the offer nears its expiry it is not retired and replaced (that is a Stop's rule): it stays as it is, and
    // is taken away once it expires.
    h.clock.advance(Duration::from_secs(23 * 3600 + 20 * 60));
    h.e.remote_upkeep().await;
    let open = h.e.store().offers_for(&d.id).await.expect("offers");
    assert!(open.iter().all(|o| !o.retiring), "{open:?}");
    assert_eq!(offers(&h), 1, "no fresh notification");
    assert!(h.notifier.closed.lock().expect("closed").is_empty());
    h.clock.advance(Duration::from_secs(30 * 60));
    h.e.remote_upkeep().await;
    until(|| h.notifier.closed.lock().expect("closed").contains(&id)).await;
    assert_eq!(offered(&h.e, &d.id).await, 0);
}
