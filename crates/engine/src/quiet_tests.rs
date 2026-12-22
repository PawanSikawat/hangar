//! Interrupting only when it is worth it (#50): quiet hours, the one digest and snooze, against
//! the engine with a recording notifier and sender. Held notifications and snoozes are rows in the
//! database, so "a restart" here is a second engine on the same database file.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Duration as Dur, Local, Utc};
use hangar_core::alerts::{Alert, ChannelKind, Kind, Quiet, Secret};
use hangar_store::Store;

use crate::Engine;
use crate::alerts::RecordingSender;
use crate::notify::RecordingNotifier;
use crate::quiet::window_around;
use crate::snooze::SnoozeFor;

const SLACK: &str = "https://hooks.slack.com/services/T0/B0/secretpart";
const TELEGRAM: &str = "123456789:AAEabcdefghijklmnopqrstuvwxyz0123";

fn home(notifications: bool) -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("tempdir");
    std::fs::write(home.path().join("hangar.yaml"), format!("notifications: {notifications}\nclaude_binary: sh\n")).expect("settings");
    std::fs::create_dir_all(home.path().join("automations/vote")).expect("mkdir");
    std::fs::write(home.path().join("automations/vote/automation.yaml"), "name: Vote\nlifecycle: single\n").expect("automation");
    home
}

struct H {
    e: Engine,
    notes: RecordingNotifier,
    sender: RecordingSender,
}

/// An engine on `home`, its records in `db` (a second one on the same file is a restart).
fn engine(home: &Path, db: &Path) -> H {
    let notes = RecordingNotifier::default();
    let sender = RecordingSender::answering(200);
    let e = Engine::builder(home)
        .store(Store::open(db).expect("store"))
        .notifier(Arc::new(notes.clone()))
        .alert_sender(Arc::new(sender.clone()))
        .build()
        .expect("engine");
    H { e, notes, sender }
}

async fn until<F: std::future::Future<Output = bool>>(mut f: impl FnMut() -> F) {
    for _ in 0..500 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out");
}

/// Raise `kind` for `vote` and wait until its record is saved (the alert task has then written its holds).
async fn raise(h: &H, kind: Kind) {
    let before = h.e.store().list_alerts(None, None, 100).await.expect("alerts").len();
    h.e.alert(Alert::new(kind).of("vote").at("runs/r1"), "Title", "Body");
    until(|| async { h.e.store().list_alerts(None, None, 100).await.expect("alerts").len() == before + 1 }).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
}

async fn slack(h: &H, kinds: Vec<Kind>) {
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), kinds).await.expect("slack");
}

/// A draft of the `vote` automation in `status`.
fn draft(id: &str, status: hangar_core::enums::DraftStatus) -> hangar_core::model::Draft {
    hangar_core::model::Draft {
        id: id.into(),
        run_id: "r".into(),
        automation_id: "vote".into(),
        action: "reply".into(),
        target: None,
        subject: Some("Re: x".into()),
        body: "text".into(),
        rationale: None,
        policy: hangar_core::enums::Policy::Approve,
        status,
        outcome: None,
        created_at: Utc::now(),
        decided_at: None,
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: false,
    }
}

/// A finished run `r` of `vote` (what a draft belongs to), reporting `deadline` when given.
async fn save_run(h: &H, deadline: Option<chrono::DateTime<Utc>>) {
    let run: hangar_core::model::Run = serde_json::from_value(serde_json::json!({
        "id": "r", "automation_id": "vote", "case_id": null, "trigger": "manual", "title": "Vote", "status": "succeeded",
        "closure": "closed", "summary": null, "error": null, "inputs": {}, "event": null, "findings": [], "cost_usd": null,
        "deadline": deadline.map(|at| serde_json::json!({ "at": at, "what": "the vote closes" })),
        "created_at": Utc::now(), "started_at": null, "finished_at": null,
    }))
    .expect("a run");
    h.e.store().save_run(run).await.expect("run");
}

/// Raise `kind` for `vote` about the page `link`, and wait until its record is saved.
async fn raise_at(h: &H, kind: Kind, link: &str) {
    let before = h.e.store().list_alerts(None, None, 100).await.expect("alerts").len();
    h.e.alert(Alert::new(kind).of("vote").at(link), "Title", "Body");
    until(|| async { h.e.store().list_alerts(None, None, 100).await.expect("alerts").len() == before + 1 }).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
}

fn quiet_now() -> Quiet {
    window_around(Local::now(), Dur::hours(1), Dur::hours(1))
}

fn text(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body).expect("json")["text"].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn quiet_hours_hold_in_the_database_then_deliver_folded_even_after_a_restart() {
    let dir = home(false);
    let db = dir.path().join("test.db");
    let h = engine(dir.path(), &db);
    slack(&h, vec![Kind::RunFailed, Kind::Budget]).await;
    h.e.set_alert_quiet(Some(ChannelKind::Slack), quiet_now()).await.expect("quiet");
    raise(&h, Kind::RunFailed).await;
    raise(&h, Kind::RunFailed).await;
    raise(&h, Kind::Budget).await;
    assert!(h.sender.requests().is_empty(), "nothing is sent in quiet hours");
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("held"), 3);
    let view = h.e.alerts_view().await;
    assert_eq!(view.channels.iter().find(|c| c.channel == ChannelKind::Slack).map(|c| c.quiet_waiting), Some(3));
    let rows = h.e.store().list_alerts(None, None, 10).await.expect("alerts");
    assert!(rows.iter().all(|r| r.sent_to == ["slack (quiet)"]), "{rows:?}");
    // Still inside the window: still nothing, however many passes.
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::minutes(10)).await, 0);
    drop(h);

    // Hangar was stopped through the end of the hours: the first pass after the start delivers, folded.
    let h = engine(dir.path(), &db);
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("kept"), 3, "held in the database, not in memory");
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::hours(3)).await, 1);
    let reqs = h.sender.requests();
    assert_eq!(reqs.len(), 1, "one message for everything held");
    assert_eq!(
        text(&reqs[0].body),
        "Hangar, held during quiet hours: A run failed: 2 (vote 2); Budget: 1 (vote 1). Open: http://127.0.0.1:7878/#/alerts"
    );
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::hours(4)).await, 0, "once");
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("none"), 0);
    // The record of what happened: held three, folded three into one message.
    h.e.friction_flush().await;
    let events = h.e.store().friction_since(Utc::now() - Dur::days(1)).await.expect("friction");
    let n = |k| events.iter().filter(|f| f.kind == k).count();
    assert_eq!(n(hangar_core::friction::Kind::NotificationHeld), 3, "each held notification was counted, and the count is in the database");
    let folded: Vec<_> = events.iter().filter(|f| f.kind == hangar_core::friction::Kind::NotificationFolded).collect();
    assert_eq!((folded.len(), folded[0].count), (1, Some(3)));
    assert_eq!(folded[0].element.as_ref().map(|t| t.as_str()), Some("slack.quiet"));
}

#[tokio::test]
async fn held_and_folded_are_counted_by_the_process_that_held_them() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::RunFailed]).await;
    h.e.set_alert_quiet(Some(ChannelKind::Slack), quiet_now()).await.expect("quiet");
    raise(&h, Kind::RunFailed).await;
    h.e.friction_flush().await;
    let events = h.e.store().friction_since(Utc::now() - Dur::days(1)).await.expect("friction");
    let held: Vec<_> = events.iter().filter(|f| f.kind == hangar_core::friction::Kind::NotificationHeld).collect();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].element.as_ref().map(|t| t.as_str()), Some("slack.run_failed"), "ids only, no text");
    assert!(!events.iter().any(|f| f.kind == hangar_core::friction::Kind::NotificationSent), "nothing was sent");
}

#[tokio::test]
async fn critical_alerts_break_quiet_hours_unless_the_channel_opted_out() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::Held, Kind::RunFailed]).await;
    h.e.store().trip("vote", "r1").await.expect("held");
    h.e.set_alert_quiet(Some(ChannelKind::Slack), quiet_now()).await.expect("quiet");
    // By default: critical goes at once, normal is held.
    raise(&h, Kind::Held).await;
    raise(&h, Kind::RunFailed).await;
    until(|| async { h.sender.requests().len() == 1 }).await;
    assert!(text(&h.sender.requests()[0].body).contains("signs of prompt injection"));
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("held"), 1);
    // The explicit opt-out: critical waits too.
    h.e.set_alert_quiet(Some(ChannelKind::Slack), Quiet { critical_through: false, ..quiet_now() }).await.expect("opt out");
    raise(&h, Kind::Held).await;
    assert_eq!(h.sender.requests().len(), 1, "held with the rest");
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("held"), 2);
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::hours(3)).await, 1);
    assert!(text(&h.sender.requests()[1].body).contains("Possible prompt injection: 1"), "{:?}", h.sender.requests()[1]);
}

#[tokio::test]
async fn quiet_hours_are_set_and_checked_per_target() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    let bad = Quiet { days: vec![1], start: "late".into(), ..Quiet::default() };
    assert!(h.e.set_alert_quiet(None, bad).await.is_err());
    assert!(h.e.set_alert_quiet(Some(ChannelKind::Teams), quiet_now()).await.is_err(), "a channel that is not set up");
    h.e.set_alert_quiet(None, quiet_now()).await.expect("this Mac");
    assert!(h.e.alerts_view().await.macos_quiet.is_on());
    h.e.set_alert_quiet(None, Quiet::default()).await.expect("off again");
    assert!(!h.e.alerts_view().await.macos_quiet.is_on());
    assert!(h.e.set_digest_at(Some("9am".into())).await.is_err());
    h.e.set_digest_at(Some("08:30".into())).await.expect("digest");
    assert_eq!(h.e.alerts_view().await.digest_at.as_deref(), Some("08:30"));
    h.e.set_digest_at(None).await.expect("cleared");
    assert_eq!(h.e.alerts_view().await.digest_at, None);
}

#[tokio::test]
async fn this_mac_holds_in_quiet_hours_and_shows_one_note_after_a_restart() {
    let dir = home(true);
    let db = dir.path().join("t.db");
    let h = engine(dir.path(), &db);
    h.e.set_alert_quiet(None, quiet_now()).await.expect("quiet");
    raise(&h, Kind::RunFailed).await;
    raise(&h, Kind::RunFailed).await;
    raise(&h, Kind::Disk).await;
    let titles: Vec<String> = h.notes.sent.lock().expect("lock").iter().map(|(t, _)| t.clone()).collect();
    assert_eq!(titles, ["Title"], "only the critical one was shown: {titles:?}");
    assert_eq!(h.e.alerts_view().await.macos_quiet_waiting, 2);
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::minutes(5)).await, 0);
    drop(h);
    let h = engine(dir.path(), &db);
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::hours(3)).await, 1);
    let sent = h.notes.sent.lock().expect("lock").clone();
    assert_eq!(sent[0].0, "Hangar: 2 alerts held during quiet hours");
    assert!(sent[0].1.starts_with("Hangar, held during quiet hours: A run failed: 2 (vote 2)"), "{}", sent[0].1);
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::hours(4)).await, 0, "once");
}

#[tokio::test]
async fn low_alerts_wait_for_the_one_digest_which_every_channel_gets_alike() {
    let dir = home(true);
    let db = dir.path().join("t.db");
    let h = engine(dir.path(), &db);
    slack(&h, vec![Kind::Learning, Kind::RunFailed]).await;
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TELEGRAM.into(), chat: "5123456789".into() }),
        vec![Kind::Learning],
    )
    .await
    .expect("telegram");
    // No digest set yet: a suggestion goes at once, as before.
    raise(&h, Kind::Learning).await;
    until(|| async { h.sender.requests().len() == 2 }).await;
    h.sender.sent.lock().expect("lock").clear();
    h.notes.sent.lock().expect("lock").clear();
    // With the one digest set, low waits for it, on this Mac and in every channel.
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    raise(&h, Kind::Learning).await;
    raise(&h, Kind::RunFailed).await;
    until(|| async { h.sender.requests().len() == 1 }).await;
    assert!(text(&h.sender.requests()[0].body).contains("a run failed"), "normal goes at once");
    h.sender.sent.lock().expect("lock").clear();
    let at = |hh, mm| {
        use chrono::TimeZone;
        Local.from_local_datetime(&Local::now().date_naive().and_hms_opt(hh, mm, 0).expect("t")).single().expect("local")
    };
    assert_eq!(h.e.send_digests_at(at(8, 59)).await, 0, "before the digest");
    assert_eq!(h.e.send_digests_at(at(9, 1)).await, 3, "slack, telegram and this Mac");
    let reqs = h.sender.requests();
    assert_eq!(reqs.len(), 2);
    let (a, b) = (text(&reqs[0].body), text(&reqs[1].body));
    assert_eq!(a, b, "one digest: the same words for every channel");
    assert!(a.starts_with("Hangar's daily summary: ") && a.contains("Suggestions and proposals: 1"), "{a}");
    assert!(!a.contains("Body") && !a.contains("Title"), "counts and a link, never text");
    assert_eq!(h.e.send_digests_at(at(9, 30)).await, 0, "once a day");
}

#[tokio::test]
async fn a_snooze_hides_a_need_by_the_clock_and_comes_back_after_a_restart_with_a_note() {
    let dir = home(false);
    let db = dir.path().join("t.db");
    let h = engine(dir.path(), &db);
    h.e.store().trip("vote", "r1").await.expect("held");
    let keys = || async { h.e.needs().await.into_iter().map(|n| n.key).collect::<Vec<_>>() };
    assert_eq!(keys().await, ["held:vote"]);
    // A hold is snoozed at most four hours, whatever is asked, and says so.
    let out = h.e.snooze("need", "held:vote", SnoozeFor::Preset("monday".into()), false).await.expect("snoozed");
    assert!(out.clamped.is_some(), "{out:?}");
    assert!(out.until <= Utc::now() + Dur::hours(4) + Dur::seconds(5) && out.until > Utc::now() + Dur::hours(3));
    assert!(keys().await.is_empty(), "left out of the list");
    assert_eq!(h.e.needs_all().await.len(), 1, "the need itself is untouched");
    assert!(h.e.is_snoozed("need", "held:vote").await);
    let rows = h.e.snoozed_rows().await;
    assert_eq!((rows.len(), rows[0].returned, rows[0].id.as_str()), (1, false, "held:vote"));
    // Snoozing never lifts the hold: the automation stays blocked.
    let blocked = h.e.start_run("vote", crate::runner::StartRun::manual(serde_json::Map::new())).await;
    assert!(matches!(&blocked, Err(crate::EngineError::Conflict(m)) if m.contains("held after possible prompt injection")), "{blocked:?}");
    assert_eq!(h.e.store().held_automations().await.expect("holds").len(), 1);
    // The snooze ends while Hangar is stopped: nothing needs a timer, the row is simply back at the next read.
    h.e.store()
        .set_snooze(hangar_store::SnoozeRow {
            key: "need:held:vote".into(),
            kind: "need".into(),
            until: Utc::now() - Dur::minutes(1),
            silence_critical: false,
            created_at: Utc::now() - Dur::hours(4),
            cause: "r1".into(),
            returned_at: None,
        })
        .await
        .expect("ended");
    drop(h);
    let h = engine(dir.path(), &db);
    assert_eq!(h.e.needs().await.len(), 1, "back after the restart");
    let rows = h.e.snoozed_rows().await;
    assert_eq!((rows.len(), rows[0].returned), (1, true), "with its note");
    assert_eq!(h.e.return_snoozes(Utc::now()).await, 1);
    assert_eq!(h.e.return_snoozes(Utc::now()).await, 0, "noted once");
    h.e.friction_flush().await;
    let events = h.e.store().friction_since(Utc::now() - Dur::days(1)).await.expect("friction");
    assert_eq!(events.iter().filter(|f| f.kind == hangar_core::friction::Kind::SnoozeReturned).count(), 1);
    // Bringing it back early, and snoozing what is not there.
    h.e.snooze("need", "held:vote", SnoozeFor::Preset("1h".into()), false).await.expect("again");
    assert!(h.e.needs().await.is_empty());
    h.e.unsnooze("need", "held:vote").await.expect("back now");
    assert_eq!(h.e.needs().await.len(), 1);
    assert!(h.e.unsnooze("need", "held:vote").await.is_err());
    assert!(h.e.snooze("need", "nothing", SnoozeFor::Preset("1h".into()), false).await.is_err());
    assert!(h.e.snooze("run", "x", SnoozeFor::Preset("1h".into()), false).await.is_err());
    assert!(h.e.snooze("need", "held:vote", SnoozeFor::Preset("soon".into()), false).await.is_err());
    assert!(h.e.snooze("need", "held:vote", SnoozeFor::Until(Utc::now() - Dur::hours(1)), false).await.is_err());
    h.e.friction_flush().await;
    let events = h.e.store().friction_since(Utc::now() - Dur::days(1)).await.expect("friction");
    assert_eq!(events.iter().filter(|f| f.kind == hangar_core::friction::Kind::SnoozeSet).count(), 2, "counts only, no text");
}

#[tokio::test]
async fn snoozing_never_silences_a_critical_alert_unless_the_owner_says_so() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::Held]).await;
    h.e.store().trip("vote", "r1").await.expect("held");
    h.e.snooze("need", "held:vote", SnoozeFor::Preset("1h".into()), false).await.expect("snoozed");
    raise(&h, Kind::Held).await;
    until(|| async { h.sender.requests().len() == 1 }).await;
    // The owner explicitly said to silence critical alerts about this row too.
    h.e.snooze("need", "held:vote", SnoozeFor::Preset("1h".into()), true).await.expect("silenced");
    raise(&h, Kind::Held).await;
    assert_eq!(h.sender.requests().len(), 1, "recorded, not sent");
    assert_eq!(h.e.store().list_alerts(Some(Kind::Held), None, 10).await.expect("alerts").len(), 2);
    // A snooze of some other row does not touch it.
    h.e.unsnooze("need", "held:vote").await.expect("back");
    raise(&h, Kind::Held).await;
    until(|| async { h.sender.requests().len() == 2 }).await;
}

#[tokio::test]
async fn a_snoozed_mac_notification_waits_for_the_check_and_a_critical_one_still_shows() {
    let dir = home(true);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    h.e.store().trip("vote", "r1").await.expect("held");
    h.e.snooze("need", "held:vote", SnoozeFor::Preset("3h".into()), false).await.expect("snoozed");
    raise(&h, Kind::Held).await;
    until(|| async { !h.notes.sent.lock().expect("lock").is_empty() }).await;
    // A row with no snooze is not silenced; a snoozed draft's routine alerts are, its critical ones are not.
    assert!(h.e.snooze("need", "disk", SnoozeFor::Preset("3h".into()), false).await.is_err(), "there is no disk need");
    assert!(!h.e.alert_silenced(&Alert::new(Kind::RunFailed).at("inbox/d1"), hangar_core::alerts::Urgency::Normal).await);
    save_run(&h, None).await;
    h.e.store().save_draft(draft("d1", hangar_core::enums::DraftStatus::Pending)).await.expect("draft");
    h.e.snooze("draft", "d1", SnoozeFor::Preset("1h".into()), false).await.expect("draft snooze");
    assert!(h.e.alert_silenced(&Alert::new(Kind::Approval).at("inbox/d1"), hangar_core::alerts::Urgency::Normal).await);
    assert!(!h.e.alert_silenced(&Alert::new(Kind::Approval).at("inbox/d1"), hangar_core::alerts::Urgency::Critical).await);
    assert!(!h.e.alert_silenced(&Alert::new(Kind::Approval).at("inbox/d2"), hangar_core::alerts::Urgency::Normal).await);
}

// ---- #50 review: a snooze covers only what it was set on, while it waits ----

use hangar_core::enums::DraftStatus;

/// SNZ-F01: a snooze hides a draft only while it is pending. Decided elsewhere (and then sent, failed or in its
/// undo window) it is back in every list, its snooze is gone, and what happens to it is never silenced.
#[tokio::test]
async fn a_decided_draft_is_never_covered_by_its_old_snooze() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    save_run(&h, None).await;
    h.e.store().save_draft(draft("d1", DraftStatus::Pending)).await.expect("draft");
    h.e.snooze("draft", "d1", SnoozeFor::Preset("1h".into()), false).await.expect("snoozed");
    let listed = |h: &H| {
        let e = h.e.clone();
        async move {
            let all = e.store().list_drafts(hangar_store::DraftFilter::default()).await.expect("drafts");
            e.awake_drafts(all).await.len()
        }
    };
    assert_eq!(listed(&h).await, 0, "away while it waits");
    assert_eq!(h.e.overview().await.expect("overview").waiting_drafts, 0, "and not counted");
    // Approved elsewhere (a chat, another window): sending, with its undo window open.
    assert!(h.e.store().transition_draft("d1", DraftStatus::Pending, DraftStatus::Sending).await.expect("sending"));
    assert_eq!(listed(&h).await, 1, "back in the list: it is not the state it was snoozed in");
    assert!(!h.e.is_snoozed("draft", "d1").await);
    assert!(h.e.store().active_snooze("draft:d1", Utc::now()).await.expect("row").is_none(), "the snooze is gone");
    assert_eq!(h.e.overview().await.expect("overview").waiting_drafts, 1, "counted again");
    // Then it fails: the failure is news, whatever was once snoozed.
    assert!(h.e.store().transition_draft("d1", DraftStatus::Sending, DraftStatus::Failed).await.expect("failed"));
    assert!(!h.e.alert_silenced(&Alert::new(Kind::Delivery).at("inbox/d1"), hangar_core::alerts::Urgency::Normal).await);
    // A snooze cannot be set on what is not waiting.
    assert!(h.e.snooze("draft", "d1", SnoozeFor::Preset("1h".into()), false).await.is_err());
}

/// SNZ-F05: a snooze set on one hold never covers the next one, nor its alert.
#[tokio::test]
async fn a_new_hold_is_never_pre_snoozed() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::Held]).await;
    h.e.store().trip("vote", "r1").await.expect("held");
    h.e.snooze("need", "held:vote", SnoozeFor::Preset("1h".into()), true).await.expect("snoozed, critical silenced too");
    assert!(h.e.needs().await.is_empty());
    assert!(h.e.alert_silenced(&Alert::new(Kind::Held).of("vote").at("runs/r1"), hangar_core::alerts::Urgency::Critical).await);
    // The owner clears the hold; a new run trips it again.
    h.e.store().release_trip("vote", None).await.expect("released");
    h.e.store().trip("vote", "r2").await.expect("held again");
    assert_eq!(h.e.needs().await.len(), 1, "the new hold is in the list at once");
    assert!(!h.e.is_snoozed("need", "held:vote").await);
    raise_at(&h, Kind::Held, "runs/r2").await;
    until(|| async { h.sender.requests().len() == 1 }).await;
    // Even before anything read the list: the alert of a different hold is not silenced by the old snooze.
    h.e.store().release_trip("vote", None).await.expect("released");
    h.e.store().trip("vote", "r3").await.expect("held");
    h.e.snooze("need", "held:vote", SnoozeFor::Preset("1h".into()), true).await.expect("snoozed");
    h.e.store().release_trip("vote", None).await.expect("released");
    h.e.store().trip("vote", "r4").await.expect("held again");
    assert!(!h.e.alert_silenced(&Alert::new(Kind::Held).of("vote").at("runs/r4"), hangar_core::alerts::Urgency::Critical).await);
}

/// OUT-F02: what a held alert said is checked when it is released, and what no longer applies is left out: an
/// approval whose draft was decided or snoozed meanwhile. A hold that was lifted still happened, and is said.
#[tokio::test]
async fn held_alerts_that_no_longer_apply_are_dropped_when_quiet_hours_end() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::Approval, Kind::Held, Kind::RunFailed]).await;
    save_run(&h, None).await;
    for id in ["gone", "snoozed", "waits"] {
        h.e.store().save_draft(draft(id, DraftStatus::Pending)).await.expect("draft");
    }
    h.e.store().trip("vote", "r1").await.expect("held");
    h.e.set_alert_quiet(Some(ChannelKind::Slack), Quiet { critical_through: false, ..quiet_now() }).await.expect("quiet");
    for (kind, link) in [
        (Kind::Approval, "inbox/gone"),
        (Kind::Approval, "inbox/snoozed"),
        (Kind::Approval, "inbox/waits"),
        (Kind::Held, "runs/r1"),
        (Kind::RunFailed, "runs/rx"),
    ] {
        raise_at(&h, kind, link).await;
    }
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("held"), 5);
    // Meanwhile: one draft is rejected, one is snoozed, the hold is lifted.
    assert!(h.e.store().transition_draft("gone", DraftStatus::Pending, DraftStatus::Rejected).await.expect("rejected"));
    h.e.snooze("draft", "snoozed", SnoozeFor::Preset("3h".into()), false).await.expect("snoozed");
    h.e.store().release_trip("vote", None).await.expect("released");
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::hours(3)).await, 1);
    let words = text(&h.sender.requests()[0].body);
    assert_eq!(
        words,
        "Hangar, held during quiet hours: A draft waits: 1 (vote 1); A run failed: 1 (vote 1); Possible prompt injection: 1 (vote 1). Open: http://127.0.0.1:7878/#/alerts"
    );
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("none"), 0, "all settled, the dropped ones too");
}

/// ST-F02: a digest that claims what quiet hours held counts it. The counts are exactly what the pass claimed.
#[tokio::test]
async fn a_digest_counts_what_quiet_hours_held_that_it_claimed() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::RunFailed, Kind::Budget]).await;
    h.e.set_alert_channel_with(
        ChannelKind::Slack,
        None,
        vec![Kind::RunFailed, Kind::Budget],
        Some(hangar_core::alerts::When::Daily("00:00".into())),
    )
    .await
    .expect("daily");
    h.e.set_alert_quiet(Some(ChannelKind::Slack), quiet_now()).await.expect("quiet");
    raise(&h, Kind::RunFailed).await; // held by quiet hours
    h.e.set_alert_quiet(Some(ChannelKind::Slack), Quiet::default()).await.expect("no quiet");
    raise(&h, Kind::Budget).await; // held for the daily summary
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::hours(3)).await, 1);
    let words = text(&h.sender.requests()[0].body);
    assert!(words.contains("A run failed: 1") && words.contains("Budget: 1"), "both claimed, both counted: {words}");
}

/// ST-F01: this Mac's digest counts only what it has not shown yet, however old the table.
#[tokio::test]
async fn this_macs_digest_never_recounts_what_it_already_showed() {
    use chrono::TimeZone;
    let dir = home(true);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    h.e.set_alert_when(None, hangar_core::alerts::When::Daily("09:00".into())).await.expect("daily");
    let at = |days: i64| {
        Local.from_local_datetime(&(Local::now().date_naive() + Dur::days(days)).and_hms_opt(9, 5, 0).expect("t")).single().expect("local")
    };
    raise(&h, Kind::RunFailed).await;
    assert_eq!(h.e.send_digests_at(at(0)).await, 1);
    raise(&h, Kind::RunFailed).await;
    assert_eq!(h.e.send_digests_at(at(1)).await, 1);
    let notes = h.notes.sent.lock().expect("lock").clone();
    let digests: Vec<_> = notes.iter().filter(|(t, _)| t.starts_with("Hangar: ")).collect();
    assert_eq!(digests.len(), 2);
    assert!(digests[1].1.contains("A run failed: 1 (vote 1)"), "only the new one: {}", digests[1].1);
}

/// The claim, send and settle order loses nothing: a stop after a send and before its settling puts the rows
/// back, and they go again (once more, which is the documented price of never losing one).
#[tokio::test]
async fn a_stop_between_the_send_and_the_settling_loses_nothing_and_repeats_it_once() {
    let dir = home(false);
    let db = dir.path().join("t.db");
    let h = engine(dir.path(), &db);
    slack(&h, vec![Kind::RunFailed]).await;
    h.e.set_alert_quiet(Some(ChannelKind::Slack), quiet_now()).await.expect("quiet");
    raise(&h, Kind::RunFailed).await;
    // A pass claimed the row and sent, and Hangar died before settling it.
    let rows = h.e.store().claim_held(ChannelKind::Slack, "nod:crashed", &["quiet"], None).await.expect("claim");
    assert_eq!(rows.len(), 1);
    drop(h);
    let h = engine(dir.path(), &db);
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::hours(3)).await, 0, "claimed rows are not sent by a second pass");
    h.e.resume_alerts().await;
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("back"), 1, "put back at the start");
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::hours(3)).await, 1, "sent again");
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::hours(4)).await, 0, "and settled this time");
}

// ---- #50 review 2: what a held alert may be dropped for, and what ends a need's snooze ----

/// DIG-F01: only a kind that announces a waiting item may be dropped, and only when the item no longer waits. A
/// delivery that failed is about a decided draft by its nature, and is always said; a failing read says it too.
#[tokio::test]
async fn a_held_delivery_alert_about_a_decided_draft_is_delivered_and_so_is_one_whose_item_cannot_be_read() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::Delivery, Kind::Approval]).await;
    save_run(&h, None).await;
    h.e.store().save_draft(draft("failed", DraftStatus::Failed)).await.expect("draft");
    h.e.set_alert_quiet(Some(ChannelKind::Slack), quiet_now()).await.expect("quiet");
    raise_at(&h, Kind::Delivery, "inbox/failed").await;
    // An approval whose draft cannot be read at all (not there): said, never dropped for a read that failed.
    raise_at(&h, Kind::Approval, "inbox/missing").await;
    assert_eq!(h.e.send_digests_at(Local::now() + Dur::hours(3)).await, 1);
    let words = text(&h.sender.requests()[0].body);
    assert!(words.contains("An approved action failed: 1") && words.contains("A draft waits: 1"), "{words}");
}

/// A held alert of every kind but the two that announce a waiting item always applies, whatever has changed since.
#[tokio::test]
async fn only_approval_and_learning_alerts_can_stop_applying() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    save_run(&h, None).await;
    h.e.store().save_draft(draft("done", DraftStatus::Sent)).await.expect("draft");
    let row = |kind: Kind, link: &str| hangar_store::AlertRow {
        id: "a".into(),
        at: Utc::now(),
        kind,
        automation: Some("vote".into()),
        link: Some(link.into()),
        text: "t".into(),
        sent_to: vec![],
    };
    for k in Kind::ALL {
        let applies = h.e.alert_still_applies(&row(*k, "inbox/done")).await;
        assert_eq!(applies, !matches!(k, Kind::Approval), "{k}: only an approval about a draft that was decided stops applying");
    }
    // A learning alert about a suggestion no longer pending stops; one about something unreadable does not.
    assert!(h.e.alert_still_applies(&row(Kind::Learning, "inbox/unknown")).await);
    assert!(h.e.alert_still_applies(&row(Kind::Approval, "automations/vote")).await, "no item named: applies");
}

/// The disk at `level` (`pass`, `warn` or `fail`), as the check sees it: the home's own setting is what moves.
async fn disk_at(h: &H, dir: &std::path::Path, level: &str) {
    let free = h.e.free_disk(true).await.expect("the disk can be measured here");
    let min = match level {
        "pass" => 0,
        "warn" => (free * 2.0) as u64 + 2,
        _ => (free * 10.0) as u64 + 10,
    };
    std::fs::write(dir.join("hangar.yaml"), format!("notifications: false\nclaude_binary: sh\nmin_free_disk_gb: {min}\n"))
        .expect("settings");
    h.e.reload();
    h.e.check_disk().await;
}

/// SNZ-F01: reading never ends a snooze. A reload empties the health cache (the disk need is not there until the next
/// check), and the snooze is still there, and covers the need again when it is back.
#[tokio::test]
async fn a_reload_keeps_a_need_snoozed() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    disk_at(&h, dir.path(), "warn").await;
    assert!(h.e.needs().await.iter().any(|n| n.key == "disk"), "the disk is low");
    h.e.snooze("need", "disk", SnoozeFor::Preset("3h".into()), false).await.expect("snoozed");
    assert!(!h.e.needs().await.iter().any(|n| n.key == "disk"));
    // A definition saved: the cache is empty, so the need is missing from what a read sees.
    h.e.reload();
    assert!(h.e.needs_all().await.iter().all(|n| n.key != "disk"), "not there until it is checked again");
    assert!(!h.e.snoozed_with(Some(&[])).await.iter().any(|s| s.key == "need:disk"), "not covering what is not there");
    assert!(h.e.store().active_snooze("need:disk", Utc::now()).await.expect("row").is_some(), "but kept");
    h.e.check_disk().await;
    assert!(h.e.needs_all().await.iter().any(|n| n.key == "disk"));
    assert!(!h.e.needs().await.iter().any(|n| n.key == "disk"), "snoozed still: the same episode");
}

/// A new episode after the check passed is not covered, and neither is a worse one.
#[tokio::test]
async fn a_new_or_worse_episode_is_not_covered_by_the_old_snooze() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    disk_at(&h, dir.path(), "warn").await;
    h.e.snooze("need", "disk", SnoozeFor::Preset("tomorrow".into()), false).await.expect("snoozed at Warn");
    assert!(!h.e.needs().await.iter().any(|n| n.key == "disk"));
    // It gets worse: a different cause (and a critical one), so it shows.
    disk_at(&h, dir.path(), "fail").await;
    let shown = h.e.needs().await;
    assert!(shown.iter().any(|n| n.key == "disk" && n.critical), "an escalation is a new cause");
    // Snoozed at Fail it is capped at four hours, and hidden.
    let out = h.e.snooze("need", "disk", SnoozeFor::Preset("monday".into()), false).await.expect("snoozed at Fail");
    assert!(out.clamped.is_some() && !h.e.needs().await.iter().any(|n| n.key == "disk"));
    // The check passes: the episode is over, and so is its snooze. The next low is a new episode.
    disk_at(&h, dir.path(), "pass").await;
    assert!(h.e.store().active_snooze("need:disk", Utc::now()).await.expect("row").is_none());
    disk_at(&h, dir.path(), "fail").await;
    assert!(h.e.needs().await.iter().any(|n| n.key == "disk"), "never pre-snoozed");
}
