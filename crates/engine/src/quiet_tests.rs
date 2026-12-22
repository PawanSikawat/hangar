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
    h.e.inner
        .store
        .set_snooze(hangar_store::SnoozeRow {
            key: "draft:d1".into(),
            kind: "draft".into(),
            until: Utc::now() + Dur::hours(1),
            silence_critical: false,
            created_at: Utc::now(),
            returned_at: None,
        })
        .await
        .expect("draft snooze");
    assert!(h.e.alert_silenced(&Alert::new(Kind::Approval).at("inbox/d1"), hangar_core::alerts::Urgency::Normal).await);
    assert!(!h.e.alert_silenced(&Alert::new(Kind::Approval).at("inbox/d1"), hangar_core::alerts::Urgency::Critical).await);
    assert!(!h.e.alert_silenced(&Alert::new(Kind::Approval).at("inbox/d2"), hangar_core::alerts::Urgency::Normal).await);
}
