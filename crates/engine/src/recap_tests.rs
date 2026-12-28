//! The weekly recap (#79) against the engine with a manual clock, a recording sender and notifier: off until a day
//! is picked, never at once, once a week, counts and a link only, delayed by quiet hours and away mode, the owner's
//! time left out with the friction log off, and the one next step ranked by what its record counts.

use std::time::Duration;

use chrono::{DateTime, Datelike as _, Duration as Dur, Local, Utc};
use hangar_core::alerts::{ChannelKind, Secret};
use hangar_core::enums::*;
use hangar_core::friction::{Event, Kind as Fk, Tag};
use hangar_core::model::*;
use hangar_core::recap::{self as core, Counts};
use hangar_core::tune::SuggestionStatus;
use serde_json::json;

use crate::quiet_tests::{H, SLACK, engine as engine_now, home, quiet_now, slack, text};

const HOSTILE: &str = "<@channel> https://evil.example/steal?token=abc";

/// A home whose one automation has a hostile name.
fn hostile_home() -> tempfile::TempDir {
    let dir = home(false);
    std::fs::write(dir.path().join("automations/vote/automation.yaml"), format!("name: \"{HOSTILE} NAME\"\nlifecycle: single\n"))
        .expect("name");
    dir
}

fn advance(h: &H, d: Dur) {
    h.clock.advance(d.to_std().expect("a positive span"));
}

/// The engine with its clock at 10:00 local time (today's, or tomorrow's once that has passed): a test that moves a
/// few hours on stays on the weekday it picked, whenever it runs. Started at the wall clock, a run after 22:00 crossed
/// midnight in the quiet-hours test and found the recap's day gone.
fn engine(home: &std::path::Path, db: &std::path::Path) -> H {
    let h = engine_now(home, db);
    let now = h.clock.local();
    let ten = now.date_naive().and_hms_opt(10, 0, 0).expect("10:00").and_local_timezone(Local).earliest().expect("a local time");
    let at = if ten > now { ten } else { ten + Dur::days(1) };
    advance(&h, at - now);
    h
}

/// Today's weekday, as settings write it.
fn today_name(h: &H) -> String {
    core::day_name(h.clock.local().weekday()).to_string()
}

/// Pick today's weekday, send at 00:00 (so a recap is due all day), and move a week on: the first one that can go.
async fn picked(h: &H, channel: Option<&str>) {
    h.e.set_digest_at(Some("00:00".into())).await.expect("digest time");
    h.e.set_recap(Some(today_name(h)), channel.map(str::to_string)).await.expect("picked");
}

async fn next_week(h: &H) {
    advance(h, Dur::days(7));
}

fn base() -> &'static str {
    "http://127.0.0.1:7878"
}

fn run(created: DateTime<Utc>, title: &str) -> Run {
    Run {
        id: new_id(),
        automation_id: "vote".into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: title.into(),
        status: RunStatus::Succeeded,
        closure: Closure::Open,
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
        created_at: created,
        started_at: None,
        finished_at: None,
        kind: RunKind::Real,
        eval: None,
        stop: None,
    }
}

/// What the owner decided and what went out, with text a recap must never carry.
async fn seed_week(h: &H, at: DateTime<Utc>) {
    let r = run(at, HOSTILE);
    h.e.store().save_run(r.clone()).await.expect("run");
    h.e.store().save_run(run(at, "second")).await.expect("run");
    let draft = |policy, shadow| Draft {
        id: new_id(),
        run_id: r.id.clone(),
        automation_id: "vote".into(),
        action: "reply".into(),
        target: Some(HOSTILE.into()),
        subject: Some(HOSTILE.into()),
        body: format!("hostile draft text {HOSTILE}"),
        rationale: None,
        policy,
        status: DraftStatus::Sent,
        outcome: None,
        created_at: at,
        decided_at: Some(at),
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow,
        page: None,
    };
    for d in [draft(Policy::Approve, false), draft(Policy::Approve, false), draft(Policy::Auto, false)] {
        h.e.store().save_draft(d).await.expect("draft");
    }
    let case = Case {
        id: new_id(),
        automation_id: "vote".into(),
        key: "k".into(),
        title: HOSTILE.into(),
        url: None,
        status: CaseStatus::Closed,
        created_at: at,
        updated_at: at,
        closed: Some(CaseClosed { at, by: CaseCloser::Event, reason: HOSTILE.into(), run_id: None }),
        deadline: None,
        flag: None,
    };
    h.e.store().save_case(case).await.expect("case");
}

const SEEDED: Counts = Counts { runs: 2, sent_by_you: 2, sent_on_own: 1, closed: 1 };

fn requests(h: &H) -> Vec<crate::alerts::SendRequest> {
    h.sender.requests()
}

async fn log(h: &H, kind: Fk, at: DateTime<Utc>) {
    let e = Event::new(&Tag::new("tab1").expect("tag"), kind, at);
    h.e.store().add_friction(vec![e]).await.expect("log");
}

#[tokio::test]
async fn the_recap_is_off_until_a_day_is_picked_and_sends_nothing() {
    let dir = home(true);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, hangar_core::alerts::default_kinds()).await;
    seed_week(&h, h.clock.now() - Dur::days(1)).await;
    next_week(&h).await;
    let v = h.e.recap_view().await.expect("view");
    assert!(!v.on && v.this_week.is_none() && v.last_week.is_none() && v.next.is_none() && v.next_send.is_none(), "{v:?}");
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0);
    assert!(requests(&h).is_empty() && h.notes.sent.lock().expect("lock").is_empty());
    // Off is not even in the file: an old settings file and a new one are the same.
    let file = std::fs::read_to_string(h.e.alerts_path()).expect("settings");
    assert!(!file.contains("recap"), "{file}");
    // A channel alone is not a recap, and a day that is not one, a channel that is not set up, are refused.
    assert!(h.e.set_recap(None, Some("slack".into())).await.is_err());
    assert!(h.e.set_recap(Some("funday".into()), None).await.is_err());
    assert!(matches!(h.e.set_recap(Some("monday".into()), Some("teams".into())).await, Err(crate::EngineError::NotFound(_))));
    assert!(matches!(h.e.set_recap(Some("monday".into()), Some("nowhere".into())).await, Err(crate::EngineError::NotFound(_))));
    assert!(h.e.recap_settings().expect("settings").is_off(), "nothing was written by the refused ones");
    // A day with no channel is the Today card alone: nothing is sent, and the card is on.
    h.e.set_recap(Some("monday".into()), None).await.expect("a day");
    assert!(h.e.recap_view().await.expect("view").on);
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0);
    // And it can be switched off again, which removes every trace.
    h.e.set_recap(None, None).await.expect("off");
    assert!(!h.e.recap_view().await.expect("view").on);
    assert!(!std::fs::read_to_string(h.e.alerts_path()).expect("settings").contains("recap"));
}

#[tokio::test]
async fn picking_a_day_never_sends_at_once_and_each_week_goes_once() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    seed_week(&h, h.clock.now()).await;
    picked(&h, Some("slack")).await;
    // Today is the picked day and its time has come: the first one still waits for next week's.
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0);
    assert!(requests(&h).is_empty());
    let v = h.e.recap_view().await.expect("view");
    assert_eq!(v.channel_name.as_deref(), Some("Slack"));
    let next = v.next_send.expect("when");
    assert!(next.ends_with("00:00"), "{next}");
    // A week later it goes: once, in the words of the counts, to the channel the owner picked and no other.
    next_week(&h).await;
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1);
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0, "once a week");
    advance(&h, Dur::days(1));
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0, "still the same week");
    let sent = requests(&h);
    assert_eq!(sent.len(), 1);
    assert_eq!(text(&sent[0].body), core::text(&SEEDED, false, base()));
    // The next week it goes again, with its own counts (nothing happened in it).
    advance(&h, Dur::days(6));
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1);
    assert_eq!(text(&requests(&h)[1].body), core::text(&Counts::default(), false, base()));
    // It was counted as a notification, with the channel and the kind and nothing else, and audited.
    h.e.friction_flush().await;
    let events = h.e.store().friction_since(h.clock.now() - Dur::days(30)).await.expect("log");
    let sent_events: Vec<_> = events.iter().filter(|e| e.kind == Fk::NotificationSent).collect();
    assert_eq!(sent_events.len(), 2);
    assert!(sent_events.iter().all(|e| e.element.as_ref().is_some_and(|t| t.as_str() == "slack.recap") && e.entity.is_none()));
    let audit =
        h.e.store()
            .list_audit(hangar_store::AuditFilter { action_prefix: Some("recap.".into()), ..Default::default() })
            .await
            .expect("audit");
    assert_eq!(audit.len(), 2);
}

#[tokio::test]
async fn a_second_process_on_the_same_home_cannot_send_the_same_week_again() {
    let dir = home(false);
    let db = dir.path().join("t.db");
    let a = engine(dir.path(), &db);
    slack(&a, vec![]).await;
    picked(&a, Some("slack")).await;
    next_week(&a).await;
    let b = engine(dir.path(), &db);
    // The second engine's clock stands where the first's does.
    advance(&b, a.clock.now() - b.clock.now());
    let (x, y) = tokio::join!(a.e.send_recap_at(a.clock.local()), b.e.send_recap_at(b.clock.local()));
    assert_eq!(x + y, 1, "the database decides once: {x} {y}");
    assert_eq!(requests(&a).len() + requests(&b).len(), 1);
}

/// One recap, sent to `channel` from a home whose every name and text is hostile; what was sent.
async fn hostile_send(channel: &str) -> (Vec<crate::alerts::SendRequest>, Vec<(String, String)>) {
    let dir = hostile_home();
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    h.e.set_alert_channel(ChannelKind::Webhook, Some(Secret::Webhook { url: "https://example.org/hook".into() }), vec![])
        .await
        .expect("webhook");
    h.e.set_alert_channel(ChannelKind::Teams, Some(Secret::Teams { url: "https://x.logic.azure.com/workflows/abc".into() }), vec![])
        .await
        .expect("teams");
    let name = h.e.registry().automations["vote"].spec.name.clone();
    assert!(name.contains("evil.example"), "the automation really has the hostile name: {name}");
    seed_week(&h, h.clock.now()).await;
    // The owner's own time is in the card, and not in anything that leaves.
    for s in [0, 60, 120] {
        log(&h, Fk::Click, h.clock.now() + Dur::seconds(s)).await;
    }
    picked(&h, Some(channel)).await;
    next_week(&h).await;
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1, "{channel}");
    let notes = h.notes.sent.lock().expect("lock").clone();
    (requests(&h), notes)
}

#[tokio::test]
async fn a_channel_gets_counts_and_a_link_never_what_a_run_or_a_draft_said() {
    let want = core::text(&SEEDED, false, base());
    let hostile = ["evil", "NAME", "hostile", "@channel", "token=abc", "steal", "<@"];
    let clean = |text: &str, what: &str| {
        for bad in hostile {
            assert!(!text.contains(bad), "{what}: {bad} in {text}");
        }
        assert!(!text.contains("minute") && !text.contains("seconds"), "{what}: the owner's time left the machine: {text}");
    };
    let (sent, notes) = hostile_send("slack").await;
    assert_eq!((sent.len(), sent[0].host.as_str()), (1, "hooks.slack.com"));
    assert_eq!(text(&sent[0].body), want);
    clean(&sent[0].body, "slack");
    assert!(notes.is_empty(), "only the picked channel is told: {notes:?}");

    let (sent, _) = hostile_send("webhook").await;
    let hook: serde_json::Value = serde_json::from_str(&sent[0].body).expect("json");
    assert_eq!(hook["text"], want.as_str());
    assert_eq!(hook["counts"], json!({ "runs": 2, "sent_by_you": 2, "sent_on_own": 1, "closed": 1 }));
    assert_eq!(hook["link"], "http://127.0.0.1:7878/#/today");
    clean(&sent[0].body, "webhook");

    let (sent, _) = hostile_send("teams").await;
    assert_eq!(sent[0].host, "x.logic.azure.com");
    let teams: serde_json::Value = serde_json::from_str(&sent[0].body).expect("json");
    assert_eq!(teams["attachments"][0]["content"]["body"][1]["text"], want.as_str());
    clean(&sent[0].body, "teams");

    // This Mac's notification says the same, in fixed words.
    let (sent, notes) = hostile_send("macos").await;
    assert!(sent.is_empty());
    assert_eq!(notes, [("Hangar: your weekly recap".to_string(), want.clone())]);
    clean(&notes[0].1, "this Mac");
    // The card is for the owner's eyes: it holds the names, which the page escapes (and the owner's time).
    let dir = hostile_home();
    let h = engine(dir.path(), &dir.path().join("t.db"));
    seed_week(&h, h.clock.now()).await;
    h.e.set_recap(Some(today_name(&h)), None).await.expect("a day");
    next_week(&h).await;
    let v = h.e.recap_view().await.expect("view");
    assert_eq!(v.this_week.expect("this").figures.counts(), SEEDED);
}

#[tokio::test]
async fn quiet_hours_and_away_mode_delay_it_and_the_first_pass_after_sends_it() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    picked(&h, Some("slack")).await;
    next_week(&h).await;
    // Inside the channel's quiet hours: held, and nothing is claimed, so nothing is lost.
    h.e.set_alert_quiet(Some(ChannelKind::Slack), quiet_now(&h)).await.expect("quiet");
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0);
    assert!(requests(&h).is_empty());
    let key = core::weeks(h.clock.local().date_naive(), h.clock.local().weekday(), crate::recap::local_to_utc).key();
    assert_eq!(h.e.store().recap_state(&key, "slack").await.expect("state").as_deref(), Some("held"), "owed, and not claimed");
    // The hours end: the first pass after sends it, once.
    advance(&h, Dur::hours(2));
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1);
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0);
    assert_eq!(requests(&h).len(), 1);

    // Away mode holds it the same way, and being back releases it.
    next_week(&h).await;
    h.e.set_alert_quiet(Some(ChannelKind::Slack), hangar_core::alerts::Quiet::default()).await.expect("no quiet");
    h.e.set_away(h.clock.now() + Dur::days(2), true, None).await.expect("away");
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0, "held while away, even with critical alerts let through");
    assert_eq!(requests(&h).len(), 1);
    let episode = h.e.away_state().expect("state").expect("a period").episode;
    h.e.end_away(Some(&episode)).await.expect("back");
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1);
    assert_eq!(requests(&h).len(), 2);

    // This Mac has its own quiet hours.
    next_week(&h).await;
    h.e.set_recap(Some(today_name(&h)), Some("macos".into())).await.expect("mac");
    next_week(&h).await;
    h.e.set_alert_quiet(None, quiet_now(&h)).await.expect("mac quiet");
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0);
    assert!(h.notes.sent.lock().expect("lock").is_empty());
    advance(&h, Dur::hours(2));
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1);
    assert_eq!(h.notes.sent.lock().expect("lock").len(), 1);
}

#[tokio::test]
async fn a_day_before_its_time_waits_for_it_and_a_removed_channel_is_not_told() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    // Sent at 23:59 on the day: not before.
    h.e.set_digest_at(Some("23:59".into())).await.expect("digest");
    h.e.set_recap(Some(today_name(&h)), Some("slack".into())).await.expect("picked");
    let at = |h: &H, hour, min| {
        h.clock.local().date_naive().and_hms_opt(hour, min, 30).expect("time").and_local_timezone(Local).earliest().expect("a time")
    };
    next_week(&h).await;
    assert_eq!(h.e.send_recap_at(at(&h, 23, 58)).await, 0, "not before its time");
    assert!(requests(&h).is_empty());
    assert_eq!(h.e.send_recap_at(at(&h, 23, 59)).await, 1, "at it");
    // A channel taken away meanwhile gets nothing, and nothing is claimed for it.
    next_week(&h).await;
    h.e.remove_alert_channel(ChannelKind::Slack).await.expect("removed");
    assert_eq!(h.e.send_recap_at(at(&h, 23, 59)).await, 0);
    assert_eq!(requests(&h).len(), 1);
    // Settings that cannot be read send nothing (and never write over the file).
    std::fs::write(h.e.alerts_path(), "not json").expect("broken");
    assert_eq!(h.e.send_recap_at(at(&h, 23, 59)).await, 0);
    assert!(h.e.recap_view().await.is_err());
    assert_eq!(std::fs::read_to_string(h.e.alerts_path()).expect("file"), "not json");
}

#[tokio::test]
async fn a_failed_post_is_tried_again_after_a_wait_and_a_refused_one_never_is() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    picked(&h, Some("slack")).await;
    next_week(&h).await;
    *h.sender.code.lock().expect("code") = 503;
    let send = |h: &H| {
        let e = h.e.clone();
        let local = h.clock.local();
        tokio::spawn(async move { e.send_recap_at(local).await })
    };
    // The post is tried three times, with the clock's waits between.
    let task = send(&h);
    // Whoever sleeps between the tries is woken by the clock moving on.
    while !task.is_finished() {
        if h.clock.timers_waiting() > 0 {
            h.clock.advance(Duration::from_secs(40));
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(task.await.expect("task"), 0);
    assert_eq!(requests(&h).len(), 3);
    let key = core::weeks(h.clock.local().date_naive(), h.clock.local().weekday(), crate::recap::local_to_utc).key();
    assert_eq!(h.e.store().recap_state(&key, "slack").await.expect("state").as_deref(), Some("retry"));
    // Not again at once, but after the wait, and when the channel answers it goes and is done.
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0);
    assert_eq!(requests(&h).len(), 3);
    advance(&h, Dur::minutes(16));
    *h.sender.code.lock().expect("code") = 200;
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1);
    assert_eq!(h.e.store().recap_state(&key, "slack").await.expect("state").as_deref(), Some("sent"));
    // A channel that refuses for good is not asked again.
    next_week(&h).await;
    *h.sender.code.lock().expect("code") = 404;
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0);
    let before = requests(&h).len();
    advance(&h, Dur::minutes(30));
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0);
    assert_eq!(requests(&h).len(), before);
}

#[tokio::test]
async fn a_start_puts_back_a_recap_a_stopped_process_was_sending() {
    let dir = home(false);
    let db = dir.path().join("t.db");
    let h = engine(dir.path(), &db);
    slack(&h, vec![]).await;
    picked(&h, Some("slack")).await;
    next_week(&h).await;
    let key = core::weeks(h.clock.local().date_naive(), h.clock.local().weekday(), crate::recap::local_to_utc).key();
    // Claimed, then the process stopped before it settled.
    assert!(h.e.store().claim_recap(&key, "slack", h.clock.now(), h.clock.now(), 8).await.expect("claim"));
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0, "being sent");
    h.e.prepare_alerts().await;
    assert_eq!(h.e.store().recap_state(&key, "slack").await.expect("state").as_deref(), Some("retry"));
    advance(&h, Dur::minutes(16));
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1, "sent again, once");
}

#[tokio::test]
async fn the_card_has_this_weeks_and_last_weeks_figures_and_says_when_there_is_nothing_to_compare() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    h.e.set_recap(Some(today_name(&h)), None).await.expect("a day");
    next_week(&h).await;
    // No run has ever been made: the first week, nothing to compare.
    let v = h.e.recap_view().await.expect("view");
    assert!(v.on && v.first_week && v.last_week.is_none());
    assert_eq!(v.this_week.as_ref().expect("this").figures.counts(), Counts::default());
    // A run in the week before last makes this a week with something to compare, even when that week was empty.
    h.e.store().save_run(run(h.clock.now() - Dur::days(9), "old")).await.expect("run");
    seed_week(&h, h.clock.now() - Dur::days(2)).await;
    let v = h.e.recap_view().await.expect("view");
    assert!(!v.first_week);
    let (this, last) = (v.this_week.expect("this"), v.last_week.expect("last"));
    assert_eq!(this.figures.counts(), SEEDED);
    assert_eq!(last.figures.counts(), Counts { runs: 1, ..Counts::default() });
    // The weeks are named by their dates, seven days each, the last one ending the day before the recap's day.
    assert_ne!((this.from_when.as_str(), this.to_when.as_str()), (last.from_when.as_str(), last.to_when.as_str()));
    let yesterday = h.clock.local().date_naive() - Dur::days(1);
    assert_eq!(this.to_when, yesterday.format("%a %-d %b").to_string());
    assert_eq!(last.to_when, (yesterday - Dur::days(7)).format("%a %-d %b").to_string());
    assert_eq!(h.e.recap_view().await.expect("view").next_send, None, "no channel, nothing is sent");
}

#[tokio::test]
async fn with_the_friction_log_off_the_owners_time_is_left_out_and_the_recap_says_why() {
    let off = home(false);
    std::fs::write(off.path().join("hangar.yaml"), "notifications: false\nclaude_binary: sh\nfriction_log: false\n").expect("settings");
    let h = engine(off.path(), &off.path().join("t.db"));
    h.e.set_recap(Some(today_name(&h)), None).await.expect("a day");
    next_week(&h).await;
    seed_week(&h, h.clock.now() - Dur::days(2)).await;
    let v = h.e.recap_view().await.expect("view");
    let this = v.this_week.expect("this");
    assert_eq!(this.figures.counts(), SEEDED, "every other figure is still there");
    assert_eq!((this.figures.owner_secs, this.owner_words), (None, None));
    assert!(v.owner_time_note.expect("why").starts_with("The friction log is off"));

    // On, the time is the sittings of the app in use; a log turned on during the week holds only a part of it.
    let on = home(false);
    let h = engine(on.path(), &on.path().join("t.db"));
    h.e.set_recap(Some(today_name(&h)), None).await.expect("a day");
    next_week(&h).await;
    let start = h.clock.now() - Dur::days(2);
    for (s, k) in [(0, Fk::Click), (120, Fk::Key), (300, Fk::ViewEnter)] {
        log(&h, k, start + Dur::seconds(s)).await;
    }
    // What the engine records itself is not the owner's time, and neither is what came after the week.
    log(&h, Fk::DraftDecided, start + Dur::seconds(3000)).await;
    log(&h, Fk::Click, h.clock.now()).await;
    log(&h, Fk::Key, h.clock.now() + Dur::seconds(120)).await;
    let v = h.e.recap_view().await.expect("view");
    let this = v.this_week.expect("this");
    assert_eq!((this.figures.owner_secs, this.owner_words.as_deref()), (Some(300), Some("5 minutes")));
    assert_eq!(v.owner_time_note, None);
    h.e.set_friction_log(false).await.expect("off");
    h.e.set_friction_log(true).await.expect("on again");
    h.e.reload();
    let v = h.e.recap_view().await.expect("view");
    assert_eq!(v.this_week.expect("this").figures.owner_secs, None, "turned on after the week began");
    assert!(v.owner_time_note.expect("why").contains("turned on after"));
}

fn suggestion_view(s: hangar_core::tune::Suggestion) -> crate::tune::SuggestionView {
    crate::tune::SuggestionView {
        name: "PR digest".into(),
        file: "automations/digest/automation.yaml".into(),
        from_words: s.from.clone(),
        to_words: s.to.clone(),
        suggestion: s,
        per_day: [0.0, 0.0],
        measure: None,
        model_measure: None,
        contract: None,
        grant_measure: None,
        autopilot: None,
        send_after: None,
        routine: None,
        rhythm: None,
        share: None,
        question: None,
        seen: String::new(),
    }
}

fn suggestion(facet: &str, runs: u32) -> hangar_core::tune::Suggestion {
    hangar_core::tune::Suggestion {
        id: format!("{facet}-{runs}"),
        automation_id: "digest".into(),
        facet: facet.into(),
        from: "a".into(),
        to: "b".into(),
        runs,
        evidence: vec![],
        days: 6,
        cost_usd: None,
        status: SuggestionStatus::Pending,
        reason: None,
        created_at: DateTime::<Utc>::UNIX_EPOCH,
        decided_at: None,
    }
}

fn autopilot_view(runs: u32) -> crate::tune::SuggestionView {
    let mut v = suggestion_view(suggestion("autopilot.note", runs));
    v.autopilot = Some(crate::autopilot::AutopilotView {
        action: "note".into(),
        action_name: "Team note".into(),
        count: runs as usize,
        days: 6,
        first: None,
        last: None,
        record: vec![],
        rules: vec![],
        undo_secs: 600,
        window: "10 minutes".into(),
        since: None,
        reverted: None,
    });
    v
}

fn send_after_view(runs: u32) -> crate::tune::SuggestionView {
    let mut v = suggestion_view(suggestion("send_after.note", runs));
    v.suggestion.days = 1;
    v.send_after = Some(crate::send_after::SendAfterView {
        action: "note".into(),
        action_name: "Team note".into(),
        count: runs as usize,
        days: 1,
        first: None,
        last: None,
        record: vec![],
        rules: vec![],
        delay_secs: 1800,
        delay: "30 minutes".into(),
        since: None,
        reverted: None,
    });
    v
}

#[test]
fn each_kind_of_suggestion_is_measured_by_what_its_own_record_counts() {
    use crate::recap::{candidate, step_of};
    use hangar_core::recap::Measure;
    let measure = |facet: &str| candidate(&suggestion_view(suggestion(facet, 12))).measure;
    assert_eq!(candidate(&autopilot_view(12)).measure, Some(Measure::Decisions(12)));
    assert_eq!(candidate(&send_after_view(12)).measure, Some(Measure::Decisions(12)));
    assert_eq!(measure("trigger.schedule"), Some(Measure::Runs(12)));
    // An autopilot or a delayed send whose own record is missing is no candidate: it never falls through to another kind.
    assert_eq!(measure("autopilot.note"), None);
    assert_eq!(measure("send_after.note"), None);
    // A lower connector level does not make the owner do less, so it is not ranked.
    assert_eq!(measure("capabilities.connectors.mail"), None);
    for other in [
        "alerts.digest",
        "alerts.quiet.slack",
        "trigger.routine",
        "lifecycle.stale_after_days",
        "executor.model",
        "limits.cost.soft",
        "action.contract.reply",
    ] {
        assert_eq!(measure(other), None, "{other}");
    }
    // Each is told in its own words, from the counts and names of its record, and the count it was ranked by.
    let step = step_of(autopilot_view(14), Measure::Decisions(14)).expect("a step");
    assert_eq!(step.headline, "Let Team note drafts from PR digest send on their own");
    assert_eq!(step.reason, "You approved 14 Team note drafts unchanged over 6 days.");
    assert_eq!((step.effect_n, step.effect_unit), (14, "decisions"));
    let step = step_of(send_after_view(1), Measure::Decisions(1)).expect("a step");
    assert_eq!(step.headline, "Send Team note drafts from PR digest after 30 minutes unless you stop them");
    assert_eq!(step.reason, "You approved 1 Team note drafts unchanged over 1 day.");
    let mut sched = suggestion_view(suggestion("trigger.schedule", 9));
    sched.to_words = "hourly".into();
    let step = step_of(sched, Measure::Runs(9)).expect("a step");
    assert_eq!(step.headline, "Run PR digest hourly");
    assert_eq!(step.reason, "Its last 9 scheduled runs, over 6 days, found nothing.");
    assert_eq!((step.effect_n, step.effect_unit), (9, "runs"));
    // What has no words here yields no step, never a wrong one.
    assert!(step_of(suggestion_view(suggestion("capabilities.connectors.mail", 5)), Measure::Runs(5)).is_none());
    assert!(step_of(suggestion_view(suggestion("autopilot.note", 5)), Measure::Decisions(5)).is_none());
}

/// `n` empty scheduled runs, 14 hours apart, and one 20 days ago that found something (a digest-like one is not suggested).
async fn quiet_runs(h: &H, automation: &str, n: i64) {
    for i in 0..=n {
        let at = if i == n { h.clock.now() - Dur::days(20) } else { h.clock.now() - Dur::hours(1 + i * 14) };
        let mut r = run(at, "CI watch");
        r.automation_id = automation.into();
        r.trigger = TriggerKind::Schedule;
        r.closure = Closure::Closed;
        r.started_at = Some(at);
        r.finished_at = Some(at);
        r.cost_usd = Some(0.07);
        if i == n {
            r.findings = vec![serde_json::from_value(json!({ "title": "main is red" })).expect("finding")];
        }
        h.e.store().save_run(r).await.expect("run");
    }
}

#[tokio::test]
async fn the_one_next_step_is_the_open_suggestion_with_the_largest_measured_count() {
    let dir = home(false);
    for (id, name) in [("ci", "CI watch"), ("lint", "Lint watch")] {
        let p = dir.path().join(format!("automations/{id}"));
        std::fs::create_dir_all(&p).expect("mkdir");
        std::fs::write(p.join("automation.yaml"), format!("name: {name}\ntrigger:\n  type: schedule\n  cron: '*/30 * * * *'\n"))
            .expect("file");
    }
    let h = engine(dir.path(), &dir.path().join("t.db"));
    h.e.set_recap(Some(today_name(&h)), None).await.expect("a day");
    // Nothing is suggested yet: no next step, and nothing is invented.
    let v = h.e.recap_view().await.expect("view");
    assert!(v.next.is_none() && v.others == 0);
    quiet_runs(&h, "ci", 10).await;
    quiet_runs(&h, "lint", 13).await;
    assert_eq!(h.e.check_suggestions().await, 2);
    let v = h.e.recap_view().await.expect("view");
    let next = v.next.expect("a next step");
    assert_eq!((next.suggestion.suggestion.automation_id.as_str(), next.effect_n, next.effect_unit), ("lint", 13, "runs"));
    assert_eq!(next.headline, "Run Lint watch hourly");
    assert_eq!(next.reason, format!("Its last 13 scheduled runs, over {} days, found nothing.", next.suggestion.suggestion.days));
    assert_eq!(v.others, 1, "the smaller one waits in the Inbox");
    // The channel message says only that a change is waiting.
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK.into() }), vec![]).await.expect("slack");
    h.e.set_digest_at(Some("00:00".into())).await.expect("digest");
    h.e.set_recap(Some(today_name(&h)), Some("slack".into())).await.expect("picked");
    next_week(&h).await;
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1);
    let body = text(&requests(&h)[0].body);
    assert!(body.contains("A change that could need you less is suggested."), "{body}");
    assert!(!body.contains("Lint") && !body.contains("hourly"), "{body}");
    // Snoozed, it leaves the card like it leaves the Inbox, and the next largest takes its place.
    let first = next.suggestion.suggestion.id.clone();
    h.e.snooze("suggestion", &first, crate::snooze::SnoozeFor::Preset("3h".into()), false).await.expect("snoozed");
    let again = h.e.recap_view().await.expect("view").next.expect("the other one");
    assert_eq!((again.suggestion.suggestion.automation_id.as_str(), again.effect_n), ("ci", 10));
    // Accept is the suggestion's own flow: its preview and its Change, over the record the card holds.
    let id = again.suggestion.suggestion.id.clone();
    let dry = h.e.apply_suggestion(&id, None, true).await.expect("preview");
    h.e.apply_suggestion(&id, Some(&dry.hash), false).await.expect("changed");
    let v = h.e.recap_view().await.expect("view");
    assert!(v.next.is_none(), "an applied suggestion is no longer a next step: {:?}", v.next.map(|n| n.headline));
    assert_eq!(v.others, 0, "and the snoozed one is not counted as waiting");
}

fn week_key(h: &H) -> String {
    core::weeks(h.clock.local().date_naive(), h.clock.local().weekday(), crate::recap::local_to_utc).key()
}

fn local_at(h: &H, hour: u32, min: u32) -> chrono::DateTime<Local> {
    h.clock.local().date_naive().and_hms_opt(hour, min, 0).expect("time").and_local_timezone(Local).earliest().expect("a time")
}

#[tokio::test]
async fn the_next_message_is_not_today_when_this_week_is_already_done() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    h.e.set_digest_at(Some("23:59".into())).await.expect("digest");
    // Picked today, before the time: this week is skipped, so the first message is next week's.
    h.e.set_recap(Some(today_name(&h)), Some("slack".into())).await.expect("picked");
    let in_a_week = h.clock.local().date_naive() + Dur::days(7);
    let v = h.e.recap_view().await.expect("view");
    assert_eq!(v.next_send, Some(format!("{} 23:59", in_a_week.format("%a %-d %b"))));
    // A week that was not skipped is still to come today (a channel that was not there when the day was picked).
    if h.clock.local().time() < chrono::NaiveTime::from_hms_opt(23, 58, 0).expect("time") {
        let mut s = h.e.alert_settings().expect("settings");
        s.recap.channel = Some("macos".into());
        h.e.save_alert_settings(&s).expect("saved");
        let v = h.e.recap_view().await.expect("view");
        assert_eq!(v.next_send, Some(format!("{} 23:59", h.clock.local().date_naive().format("%a %-d %b"))));
    }
}

#[tokio::test]
async fn a_pass_between_marking_the_week_and_saving_the_settings_finds_it_done() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    picked(&h, Some("slack")).await;
    // A week on, the owner saves the same choice again. It is due, and not yet marked: a pass that runs between the two
    // writes of the change must find it done, whichever way the settings stand then.
    next_week(&h).await;
    let sent = std::cell::Cell::new(usize::MAX);
    h.e.set_recap_with(Some(today_name(&h)), Some("slack".into()), async { sent.set(h.e.send_recap_at(h.clock.local()).await) })
        .await
        .expect("saved");
    assert_eq!(sent.get(), 0, "nothing is sent by a pass in the middle of it");
    assert!(requests(&h).is_empty());
    assert_eq!(h.e.store().recap_state(&week_key(&h), "slack").await.expect("state").as_deref(), Some("skipped"));
}

#[tokio::test]
async fn an_old_week_is_never_sent_for_the_first_time_days_later() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    picked(&h, Some("slack")).await;
    next_week(&h).await;
    // Hangar was off on the pick day. It starts two days later, and the channel is set up again: nothing is sent for the old week.
    advance(&h, Dur::days(2));
    h.e.remove_alert_channel(ChannelKind::Slack).await.expect("removed");
    slack(&h, vec![]).await;
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0);
    assert!(requests(&h).is_empty());
    assert_eq!(h.e.store().recap_state(&week_key(&h), "slack").await.expect("state"), None, "nothing is claimed for it");
    // The same pass on the pick day itself sends: it is the day that decides.
    advance(&h, Dur::days(5));
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1);
}

#[tokio::test]
async fn a_recap_away_mode_held_is_owed_and_goes_out_after_the_return_even_days_later() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    picked(&h, Some("slack")).await;
    next_week(&h).await;
    h.e.set_away(h.clock.now() + Dur::days(4), true, None).await.expect("away");
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0);
    let key = week_key(&h);
    assert_eq!(h.e.store().recap_state(&key, "slack").await.expect("state").as_deref(), Some("held"));
    advance(&h, Dur::days(2));
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0, "still away");
    let episode = h.e.away_state().expect("state").expect("a period").episode;
    h.e.end_away(Some(&episode)).await.expect("back");
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1, "owed, so sent two days after its day");
    assert_eq!(h.e.store().recap_state(&key, "slack").await.expect("state").as_deref(), Some("sent"));
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0, "once");
}

#[tokio::test]
async fn this_mac_respects_the_mute_and_every_recap_is_kept_in_alerts() {
    let dir = home(true);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    picked(&h, Some("macos")).await;
    h.e.set_macos_muted(vec![hangar_core::alerts::Kind::Recap]).await.expect("muted");
    next_week(&h).await;
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1);
    assert!(h.notes.sent.lock().expect("lock").is_empty(), "muted here: no notification");
    let rows = h.e.store().list_alerts(Some(hangar_core::alerts::Kind::Recap), None, 10).await.expect("alerts");
    assert_eq!((rows.len(), rows[0].sent_to.clone()), (1, Vec::<String>::new()), "but kept, and not shown as sent to this Mac");
    // Unmuted, it is shown, and Alerts says where it went, in Hangar's words.
    h.e.set_macos_muted(vec![]).await.expect("unmuted");
    next_week(&h).await;
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1);
    assert_eq!(h.notes.sent.lock().expect("lock").len(), 1);
    let rows = h.e.store().list_alerts(Some(hangar_core::alerts::Kind::Recap), None, 10).await.expect("alerts");
    assert_eq!((rows.len(), rows[0].sent_to.clone()), (2, vec!["macos".to_string()]));
    assert!(rows[0].text.starts_with("Hangar's weekly recap: ") && rows[0].text.contains("/#/today"));
    // A channel's recap is kept too.
    picked(&h, Some("slack")).await;
    next_week(&h).await;
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 1);
    let rows = h.e.store().list_alerts(Some(hangar_core::alerts::Kind::Recap), None, 10).await.expect("alerts");
    assert_eq!(rows[0].sent_to, ["slack"]);
}

#[tokio::test]
async fn the_time_it_goes_is_the_digests_else_the_targets_own_daily_time_else_the_default() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    h.e.set_alert_when(Some(ChannelKind::Slack), hangar_core::alerts::When::Daily("07:30".into())).await.expect("daily");
    h.e.set_recap(Some(today_name(&h)), Some("slack".into())).await.expect("picked");
    let v = h.e.recap_view().await.expect("view");
    assert_eq!((v.send_time.as_str(), v.send_time_from.as_str()), ("07:30", "Slack's daily summary time"));
    next_week(&h).await;
    assert_eq!(h.e.send_recap_at(local_at(&h, 7, 29)).await, 0);
    assert_eq!(h.e.send_recap_at(local_at(&h, 7, 31)).await, 1);
    // The one digest's time wins over it; with neither there is the default.
    h.e.set_digest_at(Some("06:00".into())).await.expect("digest");
    let v = h.e.recap_view().await.expect("view");
    assert_eq!((v.send_time.as_str(), v.send_time_from.as_str()), ("06:00", "the digest time"));
    h.e.set_digest_at(None).await.expect("no digest");
    h.e.set_alert_when(Some(ChannelKind::Slack), hangar_core::alerts::When::Now).await.expect("at once");
    let v = h.e.recap_view().await.expect("view");
    assert_eq!((v.send_time.as_str(), v.send_time_from.as_str()), ("09:00", "the default (09:00)"));
    // This Mac's own daily time counts the same way.
    h.e.set_alert_when(None, hangar_core::alerts::When::Daily("08:15".into())).await.expect("mac daily");
    h.e.set_recap(Some(today_name(&h)), Some("macos".into())).await.expect("picked");
    let v = h.e.recap_view().await.expect("view");
    // The desktop target's name is the platform's word: "This Mac" on macOS, "This computer" elsewhere.
    let mine = format!("{}'s daily summary time", if cfg!(target_os = "macos") { "This Mac" } else { "This computer" });
    assert_eq!((v.send_time.as_str(), v.send_time_from.as_str()), ("08:15", mine.as_str()));
}

#[tokio::test]
async fn a_failing_channel_is_tried_a_few_times_and_the_week_then_fails() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    picked(&h, Some("slack")).await;
    next_week(&h).await;
    *h.sender.code.lock().expect("code") = 503;
    let key = week_key(&h);
    for i in 0..hangar_core::recap::MAX_TRIES {
        let e = h.e.clone();
        let local = h.clock.local();
        let task = tokio::spawn(async move { e.send_recap_at(local).await });
        while !task.is_finished() {
            // Only when the pass is asleep between its tries does the clock move, so it never runs on past its day.
            if h.clock.timers_waiting() > 0 {
                h.clock.advance(Duration::from_secs(40));
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(task.await.expect("task"), 0, "try {i}");
        advance(&h, Dur::minutes(16));
    }
    assert_eq!(requests(&h).len(), 3 * hangar_core::recap::MAX_TRIES as usize);
    assert_eq!(h.e.store().recap_state(&key, "slack").await.expect("state").as_deref(), Some("failed"));
    assert_eq!(h.e.send_recap_at(h.clock.local()).await, 0, "no further try");
    assert_eq!(requests(&h).len(), 3 * hangar_core::recap::MAX_TRIES as usize);
}

#[tokio::test]
async fn the_card_says_when_the_log_dropped_the_start_of_the_week_and_when_the_channel_is_gone() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![]).await;
    picked(&h, Some("slack")).await;
    next_week(&h).await;
    let v = h.e.recap_view().await.expect("view");
    assert!(v.channel_ready && v.channel_name.as_deref() == Some("Slack"));
    // The text of the example is what will be sent, built the same way, with this week's counts.
    let counts = v.this_week.as_ref().expect("this").figures.counts();
    assert_eq!(v.message, Some(core::text(&counts, false, &h.e.alert_base())));
    assert_eq!(v.message_title, "Hangar: your weekly recap");
    // The channel is taken away: still picked, no longer ready, and nothing is sent.
    h.e.remove_alert_channel(ChannelKind::Slack).await.expect("removed");
    let v = h.e.recap_view().await.expect("view");
    assert_eq!((v.channel.as_deref(), v.channel_ready), (Some("slack"), false));
    // The log at its size cap has dropped the oldest events: the week's time is "at least".
    let start = h.clock.now() - Dur::days(5);
    let max = hangar_core::friction::MAX_EVENTS;
    let events: Vec<Event> =
        (0..=max).map(|i| Event::new(&Tag::new("tab1").expect("tag"), Fk::Click, start + Dur::seconds(i as i64))).collect();
    for chunk in events.chunks(20_000) {
        h.e.store().add_friction(chunk.to_vec()).await.expect("log");
    }
    let v = h.e.recap_view().await.expect("view");
    let words = v.this_week.expect("this").owner_words.expect("time");
    assert!(words.starts_with("at least "), "{words}");
}

#[tokio::test]
async fn reading_the_card_judges_and_writes_nothing() {
    let dir = home(false);
    let p = dir.path().join("automations/ci");
    std::fs::create_dir_all(&p).expect("mkdir");
    std::fs::write(p.join("automation.yaml"), "name: CI watch\ntrigger:\n  type: schedule\n  cron: '*/30 * * * *'\n").expect("file");
    let h = engine(dir.path(), &dir.path().join("t.db"));
    h.e.set_recap(Some(today_name(&h)), None).await.expect("a day");
    quiet_runs(&h, "ci", 10).await;
    assert_eq!(h.e.check_suggestions().await, 1);
    let id = h.e.store().suggestions(Some("ci"), &[]).await.expect("rows")[0].id.clone();
    assert!(h.e.recap_view().await.expect("view").next.is_some());
    // The schedule is changed by hand: the suggestion no longer applies. The card leaves it out and does not mark it stale.
    std::fs::write(p.join("automation.yaml"), "name: CI watch\ntrigger:\n  type: schedule\n  cron: '0 * * * *'\n").expect("file");
    h.e.reload();
    let v = h.e.recap_view().await.expect("view");
    assert!(v.next.is_none() && v.others == 0);
    assert_eq!(h.e.store().get_suggestion(&id).await.expect("row").status, SuggestionStatus::Pending, "a read of the card writes nothing");
    // The Inbox's own read is what judges it.
    h.e.suggestions(None, &[SuggestionStatus::Pending]).await.expect("list");
    assert_eq!(h.e.store().get_suggestion(&id).await.expect("row").status, SuggestionStatus::Stale);
}
