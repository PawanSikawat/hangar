//! Notification timing from your habits (#76), against the engine with a manual clock: the owner's own times in
//! the friction log in, a suggestion out, written only by a click, put back exactly, and never in the way of a
//! critical alert.

use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Duration as Dur, Local, TimeZone as _, Utc};
use hangar_core::alerts::{ChannelKind, Kind as AlertKind, Quiet, Settings};
use hangar_core::friction::{Event, Kind, Tag};
use hangar_core::tune::SuggestionStatus;
use hangar_store::Store;

use crate::alerts::RecordingSender;
use crate::notify::RecordingNotifier;
use crate::quiet_tests::{SLACK, raise, slack, until};
use crate::{Clock, Engine, EngineError};

struct H {
    e: Engine,
    clock: Clock,
    sender: RecordingSender,
    home: tempfile::TempDir,
}

/// Thursday 24 December at 10:00 in the machine's own time zone.
fn start() -> DateTime<Utc> {
    Local.with_ymd_and_hms(2026, 12, 24, 10, 0, 0).single().expect("a local time").with_timezone(&Utc)
}

fn engine(settings: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    std::fs::write(home.path().join("hangar.yaml"), format!("notifications: true\nclaude_binary: sh\n{settings}")).expect("settings");
    std::fs::create_dir_all(home.path().join("automations/vote")).expect("mkdir");
    std::fs::write(home.path().join("automations/vote/automation.yaml"), "name: Vote\nlifecycle: single\n").expect("automation");
    let sender = RecordingSender::answering(200);
    let clock = Clock::manual_at(start());
    let e = Engine::builder(home.path())
        .store(Store::in_memory().expect("store"))
        .notifier(Arc::new(RecordingNotifier::default()))
        .alert_sender(Arc::new(sender.clone()))
        .clock(clock.clone())
        .build()
        .expect("engine");
    H { e, clock, sender, home }
}

/// The local time `days_ago` days before the clock's today.
fn at(h: &H, days_ago: i64, hour: u32, minute: u32) -> DateTime<Utc> {
    let day = h.clock.local().date_naive() - Dur::days(days_ago);
    Local.from_local_datetime(&day.and_hms_opt(hour, minute, 0).expect("time")).earliest().expect("a local time").with_timezone(&Utc)
}

async fn log(h: &H, kind: Kind, element: Option<&str>, when: DateTime<Utc>) {
    let mut e = Event::new(&Tag::new("s1").expect("tag"), kind, when);
    e.element = element.and_then(|t| Tag::new(t).ok());
    h.e.store().add_friction(vec![e]).await.expect("log");
}

/// The first draft decision of each of the last `n` days at about `hour:10`, spread over 40 minutes.
async fn decide(h: &H, n: i64, hour: u32) {
    for d in 1..=n {
        log(h, Kind::DraftDecided, Some("inbox"), at(h, d, hour, 10 + (d as u32 * 7) % 40)).await;
    }
}

/// Hourly acts from 08:00 to 21:00 on each of the last `n` days: nobody acts from 21:30 to 08:00.
async fn work_days(h: &H, n: i64) {
    for d in 1..=n {
        for hour in 8..=21 {
            log(h, Kind::Click, None, at(h, d, hour, 0)).await;
        }
    }
}

/// `n` notifications to `target` at 23:00 on the last `n` days.
async fn notify(h: &H, target: &str, n: i64) {
    for d in 1..=n {
        log(h, Kind::NotificationSent, Some(&format!("{target}.run_failed")), at(h, d, 23, 0)).await;
    }
}

fn settings(h: &H) -> Settings {
    h.e.alert_settings().expect("settings")
}

async fn pending(h: &H) -> Vec<crate::tune::SuggestionView> {
    h.e.suggestions(Some(hangar_core::rhythm::HOME), &[SuggestionStatus::Pending]).await.expect("list")
}

#[tokio::test]
async fn a_digest_time_is_offered_from_your_decisions_changed_only_by_click_and_put_back_exactly() {
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    assert_eq!(h.e.suggest_rhythm().await.expect("judged").len(), 1);
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "one open offer per facet");
    assert_eq!(settings(&h).digest_at.as_deref(), Some("09:00"), "nothing is written without the click");

    let v = &pending(&h).await[0];
    assert_eq!((v.suggestion.facet.as_str(), v.suggestion.from.as_str(), v.suggestion.to.as_str()), ("alerts.digest", "09:00", "08:00"));
    assert_eq!((v.name.as_str(), v.file.as_str()), ("Digest time", "state/alerts.json"));
    let facts = v.rhythm.as_ref().expect("facts");
    assert_eq!(facts.reason, "on 12 of 12 days you first decided something between 08:00 and 10:00");
    let q = v.question.as_ref().expect("question");
    assert!(q.choices.iter().all(|c| !c.widens), "a digest time widens nothing: {q:?}");
    assert_eq!(q.recommended, Some("change"));

    let dry = h.e.apply_suggestion(&v.suggestion.id, None, true).await.expect("preview");
    assert_eq!((dry.file.as_str(), dry.diff.as_str()), ("state/alerts.json", "- digest_at: 09:00\n+ digest_at: 08:00"));
    assert_eq!(settings(&h).digest_at.as_deref(), Some("09:00"));
    assert!(matches!(h.e.apply_suggestion(&v.suggestion.id, Some("stale"), false).await, Err(EngineError::Conflict(_))));
    let done = h.e.apply_suggestion(&v.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    assert_eq!(done.suggestion.status, SuggestionStatus::Applied);
    assert_eq!(settings(&h).digest_at.as_deref(), Some("08:00"));
    assert!(matches!(h.e.apply_suggestion(&v.suggestion.id, Some(&dry.hash), false).await, Err(EngineError::Conflict(_))), "once");

    // The audit log and History say who, what and from which suggestion.
    let audit = h.e.store().list_audit(hangar_store::AuditFilter::default()).await.expect("audit");
    let tuned = audit.iter().find(|a| a.action == "definition.tuned").expect("tuned");
    assert_eq!((tuned.actor.as_str(), tuned.detail["from"].as_str(), tuned.detail["to"].as_str()), ("me", Some("09:00"), Some("08:00")));
    let history = h.e.history(hangar_core::rhythm::HOME, None).await.expect("history");
    assert_eq!((history.rows[0].by, history.rows[0].what.as_str()), ("you", "Digest time: 09:00 → 08:00"));
    assert_eq!(history.rows[0].name, "Alerts");

    // Undo puts the old time back, and only while the setting still holds what Hangar wrote.
    h.e.set_digest_at(Some("08:15".into())).await.expect("changed by hand");
    assert!(matches!(h.e.undo_suggestion(&v.suggestion.id).await, Err(EngineError::Conflict(_))));
    assert_eq!(settings(&h).digest_at.as_deref(), Some("08:15"), "the owner's own change is never undone over");
    h.e.set_digest_at(Some("08:00".into())).await.expect("back");
    let undone = h.e.undo_suggestion(&v.suggestion.id).await.expect("undone");
    assert_eq!(undone.status, SuggestionStatus::Undone);
    assert_eq!(settings(&h).digest_at.as_deref(), Some("09:00"));
    let history = h.e.history(hangar_core::rhythm::HOME, None).await.expect("history");
    assert_eq!(history.rows[0].what, "Digest time undone: 08:00 → 09:00");
    assert!(h.e.undo_suggestion(&v.suggestion.id).await.is_err(), "only an applied change can be undone");
    // An undone value is never offered again.
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty());
}

#[tokio::test]
async fn nothing_is_suggested_without_the_log_without_enough_days_or_a_digest_the_owner_set() {
    // The friction log off: no evidence, and the page says why.
    let off = engine("friction_log: false\n");
    off.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&off, 12, 8).await;
    assert!(off.e.suggest_rhythm().await.expect("judged").is_empty());
    let status = off.e.rhythm_status().await.expect("status");
    assert!(!status.log_on && status.have.is_none() && status.digest_set);

    // Too little data: 7 days with a decision are too few, and the page says how many there are.
    let few = engine("");
    few.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&few, 7, 8).await;
    assert!(few.e.suggest_rhythm().await.expect("judged").is_empty());
    let status = few.e.rhythm_status().await.expect("status");
    assert!(status.log_on);
    assert_eq!((status.have.expect("have").decision_days, status.need_digest_days), (7, 8));
    decide(&few, 8, 8).await;
    assert_eq!(few.e.suggest_rhythm().await.expect("judged").len(), 1, "the eighth day is enough");

    // No digest set: moving it is the owner's to start; nothing is offered.
    let none = engine("");
    decide(&none, 12, 8).await;
    assert!(none.e.suggest_rhythm().await.expect("judged").is_empty());
    assert!(!none.e.rhythm_status().await.expect("status").digest_set);

    // Only the owner's own acts count: what a run or an event wrote (a draft that was only ready or seen, an
    // alert) is no decision.
    let other = engine("");
    other.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    for d in 1..=12 {
        log(&other, Kind::DraftReady, None, at(&other, d, 7, 0)).await;
        log(&other, Kind::DraftSeen, None, at(&other, d, 7, 5)).await;
        log(&other, Kind::DraftAutoSent, None, at(&other, d, 7, 10)).await;
        log(&other, Kind::RunWaiting, None, at(&other, d, 7, 15)).await;
        log(&other, Kind::NotificationSent, Some("macos.approval"), at(&other, d, 7, 20)).await;
    }
    assert!(other.e.suggest_rhythm().await.expect("judged").is_empty());
    log(&other, Kind::NotificationSent, None, at(&other, 1, 7, 0)).await;
    assert!(other.e.rhythm_status().await.expect("status").have.is_some_and(|h| h.actions == 0), "a notification is no act of yours");
}

#[tokio::test]
async fn a_pending_offer_goes_stale_when_the_log_goes_off_the_setting_changes_or_the_habit_goes() {
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let id = h.e.suggest_rhythm().await.expect("judged")[0].id.clone();
    // The owner moved the digest to the suggested time by hand: nothing left to change.
    h.e.set_digest_at(Some("08:00".into())).await.expect("by hand");
    let v = h.e.suggestion(&id).await.expect("suggestion");
    assert_eq!((v.suggestion.status, v.suggestion.reason.as_deref()), (SuggestionStatus::Stale, Some("it was changed since")));
    // A stale offer is not a turned-down one: back at 09:00 the same habit is offered again, after a day.
    h.e.set_digest_at(Some("09:00".into())).await.expect("back");
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "not at once");
    h.clock.advance(std::time::Duration::from_secs(25 * 3600));
    decide(&h, 12, 8).await;
    assert_eq!(h.e.suggest_rhythm().await.expect("judged").len(), 1);

    // The log turned off.
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let id = h.e.suggest_rhythm().await.expect("judged")[0].id.clone();
    h.e.set_friction_log(false).await.expect("off");
    let v = h.e.suggestion(&id).await.expect("suggestion");
    assert_eq!((v.suggestion.status, v.suggestion.reason.as_deref()), (SuggestionStatus::Stale, Some("the friction log is off")));

    // A day later the evidence is looked at again: with the decisions gone there is no habit to show.
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let id = h.e.suggest_rhythm().await.expect("judged")[0].id.clone();
    h.clock.advance(std::time::Duration::from_secs(25 * 3600));
    assert_eq!(
        h.e.suggestion(&id).await.expect("suggestion").suggestion.status,
        SuggestionStatus::Pending,
        "still shown by the same evidence"
    );
    h.e.store().delete_friction().await.expect("deleted");
    let v = h.e.suggestion(&id).await.expect("suggestion");
    assert_eq!((v.suggestion.status, v.suggestion.reason.as_deref()), (SuggestionStatus::Stale, Some("your own times no longer show it")));
    // And the digest removed altogether.
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let id = h.e.suggest_rhythm().await.expect("judged")[0].id.clone();
    h.e.set_digest_at(None).await.expect("removed");
    assert_eq!(h.e.suggestion(&id).await.expect("suggestion").suggestion.reason.as_deref(), Some("no digest time is set"));
}

#[tokio::test]
async fn a_turned_down_offer_does_not_come_back_but_a_different_habit_can_after_a_quiet_period() {
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let id = h.e.suggest_rhythm().await.expect("judged")[0].id.clone();
    let kept = h.e.dismiss_suggestion(&id).await.expect("kept as is");
    assert_eq!(kept.status, SuggestionStatus::Dismissed);
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "turned down: not offered again");
    assert_eq!(settings(&h).digest_at.as_deref(), Some("09:00"));
    // 61 days later, with the same habit: the same value is never offered again.
    h.clock.advance(std::time::Duration::from_secs(61 * 24 * 3600));
    decide(&h, 12, 8).await;
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty());
    // A different habit (07:00) is another value, and the quiet period is over: offered once more.
    for d in 1..=12 {
        log(&h, Kind::DraftDecided, Some("inbox"), at(&h, d, 6, 5)).await;
    }
    let again = h.e.suggest_rhythm().await.expect("judged");
    assert_eq!((again.len(), again[0].to.as_str()), (1, "06:00"));

    // Within the quiet period, a different value waits.
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let id = h.e.suggest_rhythm().await.expect("judged")[0].id.clone();
    h.e.dismiss_suggestion(&id).await.expect("kept");
    for d in 1..=12 {
        log(&h, Kind::DraftDecided, Some("inbox"), at(&h, d, 6, 5)).await;
    }
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "60 days of quiet after Keep as is");
}

#[tokio::test]
async fn quiet_hours_are_offered_per_channel_written_with_critical_alerts_through_and_put_back_exactly() {
    let h = engine("");
    slack(
        &crate::quiet_tests::H { e: h.e.clone(), clock: h.clock.clone(), notes: RecordingNotifier::default(), sender: h.sender.clone() },
        vec![AlertKind::Held, AlertKind::RunFailed],
    )
    .await;
    work_days(&h, 25).await;
    // Slack has notifications in the window; this Mac has none to hold; Teams is not set up.
    notify(&h, "slack", 25).await;
    let made = h.e.suggest_rhythm().await.expect("judged");
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!((made[0].facet.as_str(), made[0].automation_id.as_str()), ("alerts.quiet.slack", "home:alerts"));
    let before = settings(&h);
    assert_eq!(before, settings(&h), "nothing is written without the click");

    let v = &pending(&h).await[0];
    assert_eq!(v.name, "Quiet hours for Slack");
    assert_eq!(v.to_words, "21:30 to 08:00 every night");
    assert_eq!(v.from_words, "off");
    assert!(v.rhythm.as_ref().expect("facts").reason.starts_with("you did nothing in Hangar between 21:30 and 08:00"));
    let dry = h.e.apply_suggestion(&v.suggestion.id, None, true).await.expect("preview");
    assert_eq!(dry.diff, "- slack_quiet: off\n+ slack_quiet: 21:30 to 08:00 every night");
    h.e.apply_suggestion(&v.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    let now = settings(&h);
    let q = &now.channels[&ChannelKind::Slack].quiet;
    assert!(q.is_on() && q.critical_through, "{q:?}");
    assert_eq!((q.start.as_str(), q.end.as_str(), q.days.len()), ("21:30", "08:00", 7));
    assert_eq!(now.macos_quiet, Quiet::default(), "no other target changed");

    // A critical alert inside the new window still goes at once; a normal one is held.
    h.clock.advance(std::time::Duration::from_secs(13 * 3600));
    let probe =
        crate::quiet_tests::H { e: h.e.clone(), clock: h.clock.clone(), notes: RecordingNotifier::default(), sender: h.sender.clone() };
    assert!(crate::quiet::quiet_end(q, h.clock.now()).is_some(), "23:00 is inside the window");
    h.e.store().trip("vote", "r1").await.expect("held");
    raise(&probe, AlertKind::Held).await;
    raise(&probe, AlertKind::RunFailed).await;
    until(|| async { h.sender.requests().len() == 1 }).await;
    assert!(h.sender.requests()[0].body.contains("signs of prompt injection"), "{:?}", h.sender.requests()[0]);
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("held"), 1, "the normal one waits for the hours to end");

    // Undo puts the exact previous value back (the whole settings file as it was), and not over a change of the owner's.
    h.e.set_alert_quiet(Some(ChannelKind::Slack), Quiet { days: vec![0], ..q.clone() }).await.expect("by hand");
    assert!(matches!(h.e.undo_suggestion(&v.suggestion.id).await, Err(EngineError::Conflict(_))));
    h.e.set_alert_quiet(Some(ChannelKind::Slack), q.clone()).await.expect("back");
    h.e.undo_suggestion(&v.suggestion.id).await.expect("undone");
    assert_eq!(settings(&h), before, "exact");
    let history = h.e.history(hangar_core::rhythm::HOME, None).await.expect("history");
    assert_eq!(history.rows[0].what, "Quiet hours: slack undone: 21:30 to 08:00 every night → off");
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "an undone window is not offered again");
}

#[tokio::test]
async fn quiet_hours_are_not_offered_where_one_is_set_nothing_arrives_or_the_data_is_thin() {
    let h = engine("");
    slack(
        &crate::quiet_tests::H { e: h.e.clone(), clock: h.clock.clone(), notes: RecordingNotifier::default(), sender: h.sender.clone() },
        vec![AlertKind::RunFailed],
    )
    .await;
    work_days(&h, 25).await;
    // Nothing arrives in the window: nothing to hold, nothing offered.
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty());
    // Only the arrivals in the window count, not their number elsewhere.
    for d in 1..=25 {
        log(&h, Kind::NotificationSent, Some("slack.run_failed"), at(&h, d, 12, 0)).await;
    }
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty());
    // A window the owner set is never replaced.
    notify(&h, "slack", 25).await;
    let own = Quiet { days: vec![0, 1], start: "23:00".into(), end: "06:00".into(), critical_through: true };
    h.e.set_alert_quiet(Some(ChannelKind::Slack), own.clone()).await.expect("own");
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty());
    assert_eq!(settings(&h).channels[&ChannelKind::Slack].quiet, own);
    // Too little data for any window: a handful of acts says nothing about the night.
    let thin = engine("");
    slack(
        &crate::quiet_tests::H {
            e: thin.e.clone(),
            clock: thin.clock.clone(),
            notes: RecordingNotifier::default(),
            sender: thin.sender.clone(),
        },
        vec![AlertKind::RunFailed],
    )
    .await;
    work_days(&thin, 2).await;
    notify(&thin, "slack", 25).await;
    assert!(thin.e.suggest_rhythm().await.expect("judged").is_empty());
    let status = thin.e.rhythm_status().await.expect("status");
    let have = status.have.expect("have");
    assert_eq!((have.action_days, have.actions, status.need_quiet_actions), (2, 28, 30));
    // The log off: nothing, and the setting is never touched.
    let off = engine("friction_log: false\n");
    assert!(off.e.suggest_rhythm().await.expect("judged").is_empty());
    let _ = (SLACK, &h.home, Path::new(""));
}

#[tokio::test]
async fn a_skipped_facet_is_not_suggested_and_three_turned_down_offer_to_stop() {
    let h = engine("analyse: { skip: [alerts.digest] }\n");
    assert!(h.e.registry().problems.is_empty(), "{:#?}", h.e.registry().problems);
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "skipped by the owner");
    assert_eq!(h.e.rhythm_status().await.expect("status").skipped, ["alerts.digest"]);

    // Three turned down in a row: Stop suggesting is offered, writes `analyse: skip` in hangar.yaml and is undone exactly.
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    for (i, to) in ["06:00", "07:00", "08:00"].iter().enumerate() {
        let s = hangar_core::tune::Suggestion {
            id: format!("s{i}"),
            automation_id: "home:alerts".into(),
            facet: "alerts.digest".into(),
            from: "09:00".into(),
            to: (*to).into(),
            runs: 10,
            evidence: vec![],
            days: 12,
            cost_usd: None,
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: h.clock.now() - Dur::days(10 - i as i64),
            decided_at: None,
        };
        assert!(h.e.store().add_suggestion(s).await.expect("added"));
        h.e.dismiss_suggestion(&format!("s{i}")).await.expect("kept");
        h.clock.advance(std::time::Duration::from_secs(3600));
    }
    let offers = h.e.skip_offers("home:alerts").await.expect("offers");
    assert_eq!(offers.len(), 1, "{offers:?}");
    assert_eq!(offers[0].offer.family, "alerts.digest");
    let before = std::fs::read_to_string(h.home.path().join("hangar.yaml")).expect("file");
    let dry = h.e.apply_skip(&offers[0].offer.id, true, None).await.expect("preview");
    assert_eq!(dry.file, "hangar.yaml");
    h.e.apply_skip(&offers[0].offer.id, false, Some(&dry.hash)).await.expect("stopped");
    assert!(h.e.skipped("home:alerts", "alerts.digest") && !h.e.skipped("home:alerts", "alerts.quiet.slack"));
    assert!(h.e.registry().problems.is_empty(), "{:#?}", h.e.registry().problems);
    decide(&h, 12, 6).await;
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "stopped");
    h.e.undo_skip(&offers[0].offer.id).await.expect("undone");
    assert_eq!(std::fs::read_to_string(h.home.path().join("hangar.yaml")).expect("file"), before, "exact");
}

#[tokio::test]
async fn hangar_writes_only_a_window_that_lets_critical_alerts_through_and_a_stop_settles_from_the_file() {
    let h = engine("");
    slack(
        &crate::quiet_tests::H { e: h.e.clone(), clock: h.clock.clone(), notes: RecordingNotifier::default(), sender: h.sender.clone() },
        vec![AlertKind::RunFailed],
    )
    .await;
    let from = serde_json::to_string(&Quiet::default()).expect("json");
    let to =
        serde_json::to_string(&Quiet { days: vec![0, 1, 2, 3, 4], start: "22:00".into(), end: "07:00".into(), critical_through: false })
            .expect("json");
    let mut s = hangar_core::tune::Suggestion {
        id: "q1".into(),
        automation_id: "home:alerts".into(),
        facet: "alerts.quiet.slack".into(),
        from: from.clone(),
        to,
        runs: 9,
        evidence: vec![],
        days: 20,
        cost_usd: None,
        status: SuggestionStatus::Pending,
        reason: None,
        created_at: h.clock.now(),
        decided_at: None,
    };
    assert!(h.e.store().add_suggestion(s.clone()).await.expect("added"));
    let dry = h.e.apply_suggestion("q1", None, true).await.expect("preview");
    let refused = h.e.apply_suggestion("q1", Some(&dry.hash), false).await;
    assert!(matches!(&refused, Err(EngineError::Invalid(m)) if m.contains("critical")), "{refused:?}");
    assert_eq!(settings(&h).channels[&ChannelKind::Slack].quiet, Quiet::default());
    assert_eq!(h.e.store().get_suggestion("q1").await.expect("s").status, SuggestionStatus::Pending);

    // A stop in the middle of writing: the claim is settled from the file at the next start.
    s.id = "q2".into();
    s.facet = "alerts.quiet.slack".into();
    s.to = serde_json::to_string(&Quiet { days: vec![0, 1, 2, 3, 4], start: "22:00".into(), end: "07:00".into(), critical_through: true })
        .expect("json");
    h.e.store().transition_suggestion("q1", SuggestionStatus::Pending, SuggestionStatus::Stale, None).await.expect("stale");
    assert!(h.e.store().add_suggestion(s.clone()).await.expect("added"));
    assert!(h.e.store().transition_suggestion("q2", SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claimed"));
    h.clock.advance(std::time::Duration::from_secs(3600));
    // Not written: back to pending.
    assert_eq!(h.e.settle_applying_suggestions_older_than(std::time::Duration::from_secs(60)).await, 1);
    assert_eq!(h.e.store().get_suggestion("q2").await.expect("s").status, SuggestionStatus::Pending);
    // Written: applied, and said so in the audit log.
    assert!(h.e.store().transition_suggestion("q2", SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claimed"));
    h.e.set_alert_quiet(Some(ChannelKind::Slack), serde_json::from_str(&s.to).expect("quiet")).await.expect("written");
    h.clock.advance(std::time::Duration::from_secs(3600));
    assert_eq!(h.e.settle_applying_suggestions_older_than(std::time::Duration::from_secs(60)).await, 1);
    assert_eq!(h.e.store().get_suggestion("q2").await.expect("s").status, SuggestionStatus::Applied);
}

/// An offer for quiet hours of Slack, made and pending.
async fn quiet_offer(h: &H) -> hangar_core::tune::Suggestion {
    let probe =
        crate::quiet_tests::H { e: h.e.clone(), clock: h.clock.clone(), notes: RecordingNotifier::default(), sender: h.sender.clone() };
    slack(&probe, vec![AlertKind::RunFailed]).await;
    work_days(h, 25).await;
    notify(h, "slack", 25).await;
    h.e.suggest_rhythm().await.expect("judged").remove(0)
}

#[tokio::test]
async fn a_pending_quiet_offer_goes_stale_when_the_channel_goes_the_settings_break_or_the_habit_goes() {
    // Judged again after a day: the habit still shows.
    let h = engine("");
    let s = quiet_offer(&h).await;
    h.clock.advance(std::time::Duration::from_secs(25 * 3600));
    assert_eq!(h.e.suggestion(&s.id).await.expect("s").suggestion.status, SuggestionStatus::Pending);
    // And when it no longer does, it goes stale.
    h.e.store().delete_friction().await.expect("deleted");
    let v = h.e.suggestion(&s.id).await.expect("s");
    assert_eq!(v.suggestion.reason.as_deref(), Some("your own times no longer show it"));

    // The channel was removed meanwhile: nothing to write, and Apply says so.
    let h = engine("");
    let s = quiet_offer(&h).await;
    h.e.remove_alert_channel(ChannelKind::Slack).await.expect("removed");
    // (Asked through the page it is stale by now; the write itself refuses too.)
    assert!(matches!(h.e.apply_rhythm(s.clone(), None, true).await, Err(EngineError::Conflict(m)) if m.contains("no longer there")));
    assert_eq!(h.e.suggestion(&s.id).await.expect("s").suggestion.reason.as_deref(), Some("that channel is no longer set up"));

    // The owner set a window of their own meanwhile.
    let h = engine("");
    let s = quiet_offer(&h).await;
    let own = Quiet { days: vec![0], start: "23:00".into(), end: "06:00".into(), critical_through: true };
    h.e.set_alert_quiet(Some(ChannelKind::Slack), own).await.expect("own");
    assert!(matches!(h.e.apply_rhythm(s.clone(), None, true).await, Err(EngineError::Conflict(m)) if m.contains("changed since")));

    // The alert settings cannot be read: fail closed.
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let id = h.e.suggest_rhythm().await.expect("judged")[0].id.clone();
    std::fs::write(h.home.path().join("state/alerts.json"), "not json").expect("broken");
    let v = h.e.suggestion(&id).await.expect("s");
    assert!(v.suggestion.reason.as_deref().is_some_and(|r| r.contains("could not be read")), "{:?}", v.suggestion.reason);
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "nothing is judged over settings that cannot be read");
}

#[tokio::test]
async fn a_decision_made_between_the_check_and_the_claim_changes_nothing() {
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let s = h.e.suggest_rhythm().await.expect("judged").remove(0);
    let seal = h.e.apply_suggestion(&s.id, None, true).await.expect("preview").hash;
    // Decided by someone else between the check and the claim: refused, nothing written.
    h.e.dismiss_suggestion(&s.id).await.expect("kept");
    let raced = h.e.apply_rhythm(s.clone(), Some(&seal), false).await;
    assert!(matches!(raced, Err(EngineError::Conflict(ref m)) if m.contains("just decided")), "{raced:?}");
    assert_eq!(settings(&h).digest_at.as_deref(), Some("09:00"));

    // Applied once the claim is the click's own.
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let s = h.e.suggest_rhythm().await.expect("judged").remove(0);
    let seal = h.e.apply_suggestion(&s.id, None, true).await.expect("preview").hash;
    h.e.apply_suggestion(&s.id, Some(&seal), false).await.expect("applied");

    // Undone by someone else between the write and the record: said, and the old value is back.
    let applied = h.e.store().get_suggestion(&s.id).await.expect("s");
    h.e.store().transition_suggestion(&s.id, SuggestionStatus::Applied, SuggestionStatus::Undone, None).await.expect("undone");
    let raced = h.e.undo_rhythm(applied).await;
    assert!(matches!(raced, Err(EngineError::Conflict(ref m)) if m.contains("just undone")), "{raced:?}");
}

#[tokio::test]
async fn an_offer_made_twice_is_made_once() {
    let h = engine("");
    let first = h.e.rhythm_offer("alerts.digest", "09:00".into(), "08:00".into(), 10, 12, "Move the digest?", "body").await;
    assert!(first.expect("first").is_some());
    let second = h.e.rhythm_offer("alerts.digest", "09:00".into(), "08:00".into(), 10, 12, "Move the digest?", "body").await;
    assert!(second.expect("second").is_none(), "one open offer per facet, the database decides");
}

/// A friction row with the flag set (a notification's "was critical").
async fn log_flagged(h: &H, kind: Kind, element: &str, flag: bool, when: DateTime<Utc>) {
    let mut e = Event::new(&Tag::new("s1").expect("tag"), kind, when);
    e.element = Tag::new(element).ok();
    e.flag = Some(flag);
    h.e.store().add_friction(vec![e]).await.expect("log");
}

fn probe(h: &H) -> crate::quiet_tests::H {
    crate::quiet_tests::H { e: h.e.clone(), clock: h.clock.clone(), notes: RecordingNotifier::default(), sender: h.sender.clone() }
}

#[tokio::test]
async fn only_a_release_the_owner_made_is_an_act_and_a_critical_alert_is_nothing_to_hold() {
    let h = engine("");
    work_days(&h, 25).await;
    // Hangar's own safety check releases a run at 03:10 every night: it is not the owner, and breaks no window.
    for d in 1..=25 {
        log(&h, Kind::HoldReleased, Some("verify"), at(&h, d, 3, 10)).await;
    }
    slack(&probe(&h), vec![AlertKind::RunFailed]).await;
    notify(&h, "slack", 25).await;
    let made = h.e.suggest_rhythm().await.expect("judged");
    assert_eq!(made.len(), 1, "a release by verify is not an act at 03:10");
    let q: Quiet = serde_json::from_str(&made[0].to).expect("quiet");
    assert_eq!((q.start.as_str(), q.end.as_str()), ("21:30", "08:00"));

    // The owner's own release (no element) at 03:10 on enough nights breaks the window up.
    let h = engine("");
    work_days(&h, 25).await;
    for d in 1..=25 {
        log(&h, Kind::HoldReleased, None, at(&h, d, 3, 10)).await;
    }
    slack(&probe(&h), vec![AlertKind::RunFailed]).await;
    notify(&h, "slack", 25).await;
    let made = h.e.suggest_rhythm().await.expect("judged");
    let q: Quiet = serde_json::from_str(&made[0].to).expect("quiet");
    assert_eq!((q.start.as_str(), q.end.as_str()), ("21:30", "03:00"), "the owner was up at 03:10: the window ends before it");

    // Notifications that were critical are not what a window would hold.
    let h = engine("");
    work_days(&h, 25).await;
    slack(&probe(&h), vec![AlertKind::RunFailed, AlertKind::Held]).await;
    for d in 1..=25 {
        log_flagged(&h, Kind::NotificationSent, "slack.held", true, at(&h, d, 23, 0)).await;
    }
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "critical ones only: nothing for quiet hours to hold");
    for d in 1..=25 {
        log_flagged(&h, Kind::NotificationSent, "slack.run_failed", false, at(&h, d, 23, 0)).await;
    }
    assert_eq!(h.e.suggest_rhythm().await.expect("judged").len(), 1, "normal ones are");
}

#[tokio::test]
async fn the_engine_records_whether_a_notification_was_critical() {
    let h = engine("");
    slack(&probe(&h), vec![AlertKind::RunFailed, AlertKind::Held]).await;
    h.e.store().trip("vote", "r1").await.expect("held");
    raise(&probe(&h), AlertKind::Held).await;
    raise(&probe(&h), AlertKind::RunFailed).await;
    h.e.friction_flush().await;
    let events = h.e.store().friction_kinds_since(h.clock.now() - Dur::days(1), &[Kind::NotificationSent]).await.expect("log");
    let flag = |element: &str| events.iter().find(|e| e.element.as_ref().is_some_and(|t| t.as_str() == element)).and_then(|e| e.flag);
    assert_eq!((flag("slack.held"), flag("slack.run_failed")), (Some(true), Some(false)));
}

#[tokio::test]
async fn an_offer_that_went_stale_on_a_passing_error_is_not_made_again_at_once() {
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let id = h.e.suggest_rhythm().await.expect("judged")[0].id.clone();
    let good = std::fs::read_to_string(h.home.path().join("state/alerts.json")).expect("file");
    std::fs::write(h.home.path().join("state/alerts.json"), "not json").expect("broken");
    assert_eq!(h.e.suggestion(&id).await.expect("s").suggestion.status, SuggestionStatus::Stale, "a read error");
    std::fs::write(h.home.path().join("state/alerts.json"), good).expect("fixed");
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "held back for a day");
    h.clock.advance(std::time::Duration::from_secs(25 * 3600));
    decide(&h, 12, 8).await;
    assert_eq!(h.e.suggest_rhythm().await.expect("judged").len(), 1, "and then offered again");
}

#[tokio::test]
async fn an_undo_cut_short_between_the_write_and_the_record_is_settled_at_the_next_start() {
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let s = h.e.suggest_rhythm().await.expect("judged").remove(0);
    let seal = h.e.apply_suggestion(&s.id, None, true).await.expect("preview").hash;
    h.e.apply_suggestion(&s.id, Some(&seal), false).await.expect("applied");
    // The undo wrote the old value and the process stopped before it recorded: the row still says applied.
    h.e.set_digest_at(Some("09:00".into())).await.expect("written back");
    assert_eq!(h.e.store().get_suggestion(&s.id).await.expect("s").status, SuggestionStatus::Applied);
    h.clock.advance(std::time::Duration::from_secs(120));
    assert_eq!(h.e.settle_applying_suggestions_older_than(std::time::Duration::from_secs(60)).await, 1);
    assert_eq!(h.e.store().get_suggestion(&s.id).await.expect("s").status, SuggestionStatus::Undone);
    assert_eq!(h.e.settle_applying_suggestions_older_than(std::time::Duration::from_secs(60)).await, 0, "settled once");

    // An applied one whose setting still holds what Hangar wrote is left alone.
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let s = h.e.suggest_rhythm().await.expect("judged").remove(0);
    let seal = h.e.apply_suggestion(&s.id, None, true).await.expect("preview").hash;
    h.e.apply_suggestion(&s.id, Some(&seal), false).await.expect("applied");
    h.clock.advance(std::time::Duration::from_secs(120));
    assert_eq!(h.e.settle_applying_suggestions_older_than(std::time::Duration::from_secs(60)).await, 0);
    assert_eq!(h.e.store().get_suggestion(&s.id).await.expect("s").status, SuggestionStatus::Applied);
}

fn pending_digest(id: &str, to: &str, created: DateTime<Utc>) -> hangar_core::tune::Suggestion {
    hangar_core::tune::Suggestion {
        id: id.into(),
        automation_id: "home:alerts".into(),
        facet: "alerts.digest".into(),
        from: "09:00".into(),
        to: to.into(),
        runs: 10,
        evidence: vec![],
        days: 12,
        cost_usd: None,
        status: SuggestionStatus::Pending,
        reason: None,
        created_at: created,
        decided_at: None,
    }
}

#[tokio::test]
async fn stop_suggesting_works_on_a_home_with_no_settings_file_and_the_value_written_is_checked() {
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    for (i, to) in ["06:00", "07:00", "07:30"].iter().enumerate() {
        assert!(
            h.e.store()
                .add_suggestion(pending_digest(&format!("s{i}"), to, h.clock.now() - Dur::days(10 - i as i64)))
                .await
                .expect("added")
        );
        h.e.dismiss_suggestion(&format!("s{i}")).await.expect("kept");
        h.clock.advance(std::time::Duration::from_secs(3600));
    }
    std::fs::remove_file(h.home.path().join("hangar.yaml")).expect("no settings file");
    let offer = h.e.skip_offers("home:alerts").await.expect("offers").remove(0).offer;
    let dry = h.e.apply_skip(&offer.id, true, None).await.expect("preview");
    assert_eq!(dry.file, "hangar.yaml");
    h.e.apply_skip(&offer.id, false, Some(&dry.hash)).await.expect("stopped");
    assert!(std::fs::read_to_string(h.home.path().join("hangar.yaml")).expect("written").contains("alerts.digest"));
    assert!(h.e.skipped("home:alerts", "alerts.digest"));
    h.e.undo_skip(&offer.id).await.expect("undone");
    assert!(!h.e.skipped("home:alerts", "alerts.digest"));

    // A value that is not a time of day, or a window that does not validate, is never written.
    let window = |start: &str, days: &str| format!(r#"{{"days":{days},"start":"{start}","end":"07:00","critical_through":true}}"#);
    for (n, (facet, to)) in
        [("alerts.digest", "25:99".to_string()), ("alerts.digest", "8:00".into()), ("alerts.quiet.macos", window("late", "[1]"))]
            .into_iter()
            .enumerate()
    {
        let mut s = pending_digest(&format!("v{n}"), &to, h.clock.now());
        s.facet = facet.into();
        let refused = h.e.apply_rhythm(s, None, true).await;
        assert!(matches!(refused, Err(EngineError::Invalid(_))), "{to}: {refused:?}");
    }
}

#[tokio::test]
async fn evidence_starts_when_the_log_was_turned_back_on_and_a_hand_edited_settings_file_is_not_written_over() {
    // Rows written before the log was turned off and on again are not read.
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    h.e.set_friction_log(false).await.expect("off");
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty());
    h.e.set_friction_log(true).await.expect("on");
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "the 12 days before it was off are not evidence");
    assert_eq!(h.e.rhythm_status().await.expect("status").have.expect("have").decision_days, 0);
    // Turned on, a decision made now is.
    h.clock.advance(std::time::Duration::from_secs(60));
    log(&h, Kind::DraftDecided, Some("inbox"), h.clock.now()).await;
    assert_eq!(h.e.rhythm_status().await.expect("status").have.expect("have").decision_days, 1);

    // A digest time written by hand that is not a time is no digest set; a window with days written by hand is theirs.
    let h = engine("");
    decide(&h, 12, 8).await;
    std::fs::create_dir_all(h.home.path().join("state")).expect("state");
    std::fs::write(
        h.home.path().join("state/alerts.json"),
        r#"{"digest_at":"99:99","macos_quiet":{"days":[1],"start":"late","end":"07:00"}}"#,
    )
    .expect("hand edited");
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "no digest to move");
    work_days(&h, 25).await;
    notify(&h, "macos", 25).await;
    assert!(h.e.suggest_rhythm().await.expect("judged").is_empty(), "a quiet window written by hand, even a broken one, is not replaced");
    assert!(!h.e.rhythm_status().await.expect("status").digest_set);
}

#[tokio::test]
async fn a_misspelt_skip_word_for_the_home_shows_in_health_and_a_real_target_does_not() {
    let h = engine("analyse: { skip: [alerts.dgest, alerts.quiet.pager, alerts.quiet.slack, alerts.quiet.macos, alerts.digest] }\n");
    let report = h.e.health_all().await.remove(0);
    let said: Vec<&str> = report.checks.iter().filter(|c| c.label == "analyse:").map(|c| c.detail.as_str()).collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said.iter().any(|d| d.contains("alerts.dgest")) && said.iter().any(|d| d.contains("alerts.quiet.pager")), "{said:?}");
    assert!(report.checks.iter().filter(|c| c.label == "analyse:").all(|c| c.status == hangar_core::enums::CheckStatus::Warn));
}

#[tokio::test]
async fn an_applied_row_says_whether_its_setting_still_holds_what_was_written() {
    let h = engine("");
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    decide(&h, 12, 8).await;
    let s = h.e.suggest_rhythm().await.expect("judged").remove(0);
    let seal = h.e.apply_suggestion(&s.id, None, true).await.expect("preview").hash;
    assert_eq!(h.e.suggestion(&s.id).await.expect("s").rhythm.expect("facts").holds, None, "only an applied one says");
    h.e.apply_suggestion(&s.id, Some(&seal), false).await.expect("applied");
    assert_eq!(h.e.suggestion(&s.id).await.expect("s").rhythm.expect("facts").holds, Some(true));
    h.e.set_digest_at(Some("08:15".into())).await.expect("by hand");
    assert_eq!(h.e.suggestion(&s.id).await.expect("s").rhythm.expect("facts").holds, Some(false), "nothing to undo any more");
}
