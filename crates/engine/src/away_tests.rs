//! Away mode (#71) against the alert engine with a recording sender and notifier, a manual clock and a second
//! engine on the same database file for "a restart". The state is a file and the one-time messages are rows, so a
//! second engine on the same home and database sees exactly what a restarted Hangar would.

use chrono::Duration as Dur;
use hangar_core::alerts::{Alert, ChannelKind, Kind, Quiet, Rules, Secret};
use hangar_core::away::Away;

use crate::quiet_tests::{H, engine, home, quiet_now, raise, slack, text, until};

const TELEGRAM: &str = "123456789:AAEabcdefghijklmnopqrstuvwxyz0123";

async fn telegram(h: &H, kinds: Vec<Kind>) {
    h.e.set_alert_channel(ChannelKind::Telegram, Some(Secret::Telegram { token: TELEGRAM.into(), chat: "5123456789".into() }), kinds)
        .await
        .expect("telegram");
}

/// Move the engine's manual clock on by `d`.
fn advance(h: &H, d: Dur) {
    h.clock.advance(d.to_std().expect("a positive span"));
}

/// Back now, naming the period the page showed (an ending that names none is refused).
async fn end(h: &H) -> Away {
    let episode = h.e.away_state().expect("state").expect("a period").episode;
    h.e.end_away(Some(&episode)).await.expect("back")
}

fn titles(h: &H) -> Vec<String> {
    h.notes.sent.lock().expect("lock").iter().map(|(t, _)| t.clone()).collect()
}

#[tokio::test]
async fn away_holds_normal_and_low_alerts_everywhere_and_lets_critical_through() {
    let dir = home(true);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::RunFailed, Kind::Held, Kind::Learning]).await;
    telegram(&h, vec![Kind::RunFailed]).await;
    h.e.set_digest_at(Some("09:00".into())).await.expect("digest");
    h.e.store().trip("vote", "r1").await.expect("held");
    h.e.set_away(h.clock.now() + Dur::days(3), true, None).await.expect("away");

    raise(&h, Kind::RunFailed).await; // normal
    raise(&h, Kind::Learning).await; // low, waits for the one digest
    raise(&h, Kind::Held).await; // critical
    // Critical went at once to the channel that takes it and to this Mac; nothing else was sent.
    until(|| async { h.sender.requests().len() == 1 }).await;
    assert!(text(&h.sender.requests()[0].body).contains("signs of prompt injection"), "{:?}", h.sender.requests());
    assert_eq!(titles(&h), ["Title"], "this Mac was told of the critical one only");
    // The normal alert is held on both channels and this Mac, in the quiet-hours state; the low one waits for the digest.
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("held"), 1);
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Telegram).await.expect("held"), 1);
    assert_eq!(h.e.alerts_view().await.macos_quiet_waiting, 1);
    // However many passes run while away: nothing is released.
    assert_eq!(h.e.send_digests_at(h.clock.local() + Dur::days(1)).await, 0);
    assert_eq!(h.sender.requests().len(), 1);
    assert!(h.e.away_view().await.on);
}

#[tokio::test]
async fn the_owner_can_turn_critical_breakthrough_off_for_the_period() {
    let dir = home(true);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::Held]).await;
    h.e.store().trip("vote", "r1").await.expect("held");
    h.e.set_away(h.clock.now() + Dur::days(1), false, None).await.expect("away");
    raise(&h, Kind::Held).await;
    assert!(h.sender.requests().is_empty(), "held with the rest");
    assert!(h.notes.sent.lock().expect("lock").is_empty());
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("held"), 1);
    // Back: the critical alert goes out as critical, on its own, and the channel is told the owner is back.
    end(&h).await;
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 2, "the channel's and this Mac's messages");
    let reqs = h.sender.requests();
    assert!(text(&reqs[0].body).contains("signs of prompt injection"), "{reqs:?}");
}

#[tokio::test]
async fn a_deadline_inside_the_period_breaks_through_by_default() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::Deadline]).await;
    h.e.set_away(h.clock.now() + Dur::days(2), true, None).await.expect("away");
    // A deadline far off is normal and held; one that is near is critical by its own rule and goes.
    h.e.alert(Alert::new(Kind::Deadline, Rules::deadline(h.clock.now() + Dur::days(1))).at("items"), "Deadline", "later");
    until(|| async { h.e.store().quiet_waiting(ChannelKind::Slack).await.unwrap_or(0) == 1 }).await;
    assert!(h.sender.requests().is_empty());
    h.e.alert(Alert::new(Kind::Deadline, Rules::deadline(h.clock.now() + Dur::minutes(30))).at("items"), "Deadline", "now");
    until(|| async { h.sender.requests().len() == 1 }).await;
    assert!(text(&h.sender.requests()[0].body).contains("eadline"), "{:?}", h.sender.requests());
}

#[tokio::test]
async fn on_return_every_channel_and_this_mac_get_one_folded_message_once_and_across_a_restart() {
    let dir = home(true);
    let db = dir.path().join("t.db");
    let h = engine(dir.path(), &db);
    slack(&h, vec![Kind::RunFailed, Kind::Budget]).await;
    telegram(&h, vec![Kind::RunFailed]).await;
    h.e.set_away(h.clock.now() + Dur::days(3), true, None).await.expect("away");
    raise(&h, Kind::RunFailed).await;
    raise(&h, Kind::RunFailed).await;
    raise(&h, Kind::Budget).await;
    assert!(h.sender.requests().is_empty());
    drop(h);

    // Hangar is stopped through the end of the period: the first pass after the start says it, once per target.
    let h = engine(dir.path(), &db);
    advance(&h, Dur::days(3) + Dur::minutes(1));
    assert!(!h.e.away_view().await.on, "the clock ended it");
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 3, "slack, telegram and this Mac");
    let reqs = h.sender.requests();
    assert_eq!(reqs.len(), 2);
    let (slack_text, telegram_text) = (text(&reqs[0].body), text(&reqs[1].body));
    assert_eq!(
        slack_text,
        "Hangar, welcome back: held while you were away, A run failed: 2 (vote 2); Budget: 1 (vote 1). Nothing waits for you. Open: http://127.0.0.1:7878/#/today"
    );
    assert_eq!(
        telegram_text,
        "Hangar, welcome back: held while you were away, A run failed: 2 (vote 2). Nothing waits for you. Open: http://127.0.0.1:7878/#/today"
    );
    let mac = h.notes.sent.lock().expect("lock").clone();
    assert_eq!(mac.len(), 1);
    assert_eq!(mac[0].0, "Hangar: welcome back");
    assert!(mac[0].1.starts_with("Hangar, welcome back: held while you were away, A run failed: 2"), "{}", mac[0].1);
    // Nothing is lost and nothing goes twice, also across another restart.
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 0);
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("none"), 0);
    drop(h);
    let h = engine(dir.path(), &db);
    advance(&h, Dur::days(3) + Dur::minutes(2));
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 0, "claimed in the database: a restart never says it twice");
    assert!(h.sender.requests().is_empty() && h.notes.sent.lock().expect("lock").is_empty());
}

#[tokio::test]
async fn a_channel_with_nothing_held_still_hears_that_the_owner_is_back_and_what_waits() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::RunFailed]).await;
    // Two drafts wait in the Inbox.
    crate::quiet_tests::save_run(&h, None).await;
    for id in ["a", "b"] {
        h.e.store().save_draft(crate::quiet_tests::draft(id, hangar_core::enums::DraftStatus::Pending)).await.expect("draft");
    }
    h.e.set_away(h.clock.now() + Dur::hours(5), true, None).await.expect("away");
    end(&h).await;
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 2, "the channel and this Mac");
    assert_eq!(h.sender.requests().len(), 1);
    assert_eq!(
        text(&h.sender.requests()[0].body),
        "Hangar, welcome back: nothing was held. 2 things wait for you. Open: http://127.0.0.1:7878/#/today"
    );
}

#[tokio::test]
async fn a_failed_post_gives_the_claim_back_and_the_next_pass_says_it() {
    let dir = home(false);
    let h = crate::quiet_tests::engine_answering(dir.path(), &dir.path().join("t.db"), 500);
    slack(&h, vec![Kind::RunFailed]).await;
    h.e.set_away(h.clock.now() + Dur::hours(5), true, None).await.expect("away");
    raise(&h, Kind::RunFailed).await;
    end(&h).await;
    // The sender retries with waits on the engine's clock; the test moves it on whenever one is waiting.
    let now = h.clock.local();
    let ticker = async {
        loop {
            if h.clock.timers_waiting() > 0 {
                advance(&h, Dur::seconds(200));
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    let sent = tokio::select! { n = h.e.send_digests_at(now) => n, () = ticker => unreachable!() };
    assert_eq!(sent, 1, "only this Mac's message: the channel's post failed");
    let episode = h.e.away_state().expect("state").expect("period").episode;
    assert_eq!(h.e.store().away_back_state(&episode, "slack").await.expect("read").as_deref(), Some("due"), "due again, not lost");
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("kept"), 1, "the held alert is back too");
}

#[tokio::test]
async fn away_and_quiet_hours_are_one_rule_so_an_alert_is_held_once_and_released_once() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::RunFailed]).await;
    h.e.set_alert_quiet(Some(ChannelKind::Slack), quiet_now(&h)).await.expect("quiet");
    h.e.set_away(h.clock.now() + Dur::hours(2), true, None).await.expect("away");
    raise(&h, Kind::RunFailed).await;
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Slack).await.expect("held"), 1, "one delivery row, whichever holds");
    // Away ends first: quiet hours still hold it, so it is not released and the channel is not told yet.
    end(&h).await;
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 1, "only this Mac, which has no quiet hours of its own");
    assert!(h.sender.requests().is_empty(), "the channel is inside its quiet hours: nothing is sent, held or said");
    // Quiet hours end: released once, as the one message that also says the owner is back.
    assert_eq!(h.e.send_digests_at(h.clock.local() + Dur::hours(3)).await, 1);
    assert_eq!(h.sender.requests().len(), 1);
    assert!(text(&h.sender.requests()[0].body).starts_with("Hangar, welcome back: held while you were away, A run failed: 1"));
    assert_eq!(h.e.send_digests_at(h.clock.local() + Dur::hours(4)).await, 0);
    // Critical alerts break through only when every hold in force lets them: quiet hours that opted out win.
    let both = |through| Quiet { critical_through: through, ..quiet_now(&h) };
    h.e.set_alert_quiet(None, both(false)).await.expect("mac quiet");
    let hold = h.e.hold_for(&both(false), h.clock.now());
    assert!(hold.held && !hold.through);
    h.e.set_away(h.clock.now() + Dur::hours(2), true, None).await.expect("away again");
    assert!(!h.e.hold_for(&both(false), h.clock.now()).through, "away lets them, quiet hours do not");
    assert!(h.e.hold_for(&both(true), h.clock.now()).through, "both let them");
    let plain = Quiet::default();
    assert_eq!(h.e.hold_for(&plain, h.clock.now()), crate::away::Hold { held: true, through: true }, "away alone");
}

#[tokio::test]
async fn the_state_is_kept_across_a_restart_audited_and_ends_by_the_clock() {
    let dir = home(false);
    let db = dir.path().join("t.db");
    let h = engine(dir.path(), &db);
    let until = h.clock.now() + Dur::days(2);
    assert!(h.e.set_away(h.clock.now() - Dur::hours(1), true, None).await.is_err(), "a time ahead");
    assert!(h.e.set_away(h.clock.now() + Dur::days(91), true, None).await.is_err(), "within the limit");
    assert!(matches!(h.e.end_away(None).await, Err(crate::EngineError::Conflict(_))), "not away");
    let first = h.e.set_away(until, false, None).await.expect("away");
    // Changing the running period keeps it the same period, so the return is said once.
    let changed = h.e.set_away(until + Dur::days(1), true, Some(&first.episode)).await.expect("changed");
    assert_eq!((changed.episode.as_str(), changed.started_at), (first.episode.as_str(), first.started_at));
    assert!(changed.critical_through && changed.until == until + Dur::days(1));
    // Compare-and-set (#71 review): a form drawn from another period, or with none running, or drawn "off" while one
    // runs, changes nothing and says so.
    let conflict =
        |r: Result<Away, crate::EngineError>| matches!(r, Err(crate::EngineError::Conflict(m)) if m.contains("changed elsewhere"));
    assert!(conflict(h.e.set_away(until, true, None).await), "drawn off while one runs");
    assert!(conflict(h.e.set_away(until, true, Some("someone-elses")).await), "drawn from another period");
    assert!(matches!(h.e.end_away(Some("someone-elses")).await, Err(crate::EngineError::Conflict(_))), "ending another period");
    assert!(
        matches!(h.e.end_away(None).await, Err(crate::EngineError::Conflict(m)) if m.contains("changed elsewhere")),
        "ending without naming one"
    );
    assert!(h.e.away_state().expect("state").expect("period").is_on(h.clock.now()), "still running after both refusals");
    assert_eq!(h.e.away_state().expect("state").expect("period").until, until + Dur::days(1), "nothing changed");
    drop(h);
    let h = engine(dir.path(), &db);
    let view = h.e.away_view().await;
    assert!(view.on && view.away.as_ref().is_some_and(|a| a.episode == first.episode), "a restart keeps it");
    advance(&h, Dur::days(3) + Dur::minutes(1));
    let view = h.e.away_view().await;
    assert!(!view.on && view.over_at == Some(until + Dur::days(1)), "the clock ended it: {view:?}");
    let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
    let actions: Vec<&str> = audit.iter().map(|a| a.action.as_str()).filter(|a| a.starts_with("away.")).collect();
    assert_eq!(actions.iter().filter(|a| **a == "away.on").count(), 1);
    assert_eq!(actions.iter().filter(|a| **a == "away.changed").count(), 1);
    // A state file that cannot be read is said, never written over, and holds nothing.
    std::fs::write(dir.path().join("state/away.json"), "{ not json").expect("corrupt");
    let view = h.e.away_view().await;
    assert!(!view.on && view.error.as_deref().is_some_and(|e| e.contains("away.json")), "{view:?}");
    assert!(h.e.set_away(h.clock.now() + Dur::days(1), true, None).await.is_err(), "not written over");
    // The file's own time is the end: an early end is recorded as such.
    std::fs::remove_file(dir.path().join("state/away.json")).expect("remove");
    h.e.set_away(h.clock.now() + Dur::days(1), true, None).await.expect("away");
    assert!(conflict(h.e.set_away(h.clock.now() + Dur::days(1), true, Some("a-period-that-never-ran")).await), "nothing runs");
    let ended = end(&h).await;
    assert_eq!(ended.ended_at, Some(h.clock.now()));
    assert!(h.e.away_view().await.away.is_some_and(|a: Away| a.ended_at.is_some()));
}

#[tokio::test]
async fn the_return_is_recorded_once_and_cleared_when_the_inbox_is_empty() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    crate::quiet_tests::save_run(&h, None).await;
    h.e.store().save_draft(crate::quiet_tests::draft("a", hangar_core::enums::DraftStatus::Pending)).await.expect("draft");
    h.e.set_away(h.clock.now() + Dur::hours(5), true, None).await.expect("away");
    advance(&h, Dur::hours(6));
    h.e.send_digests_at(h.clock.local()).await;
    h.e.send_digests_at(h.clock.local()).await;
    h.e.friction_flush().await;
    let events = || async { h.e.store().friction_since(h.clock.now() - Dur::days(2)).await.expect("friction") };
    let kind = |k| async move { events().await.into_iter().filter(|e| e.kind == k).collect::<Vec<_>>() };
    let returned = kind(hangar_core::friction::Kind::AwayReturned).await;
    assert_eq!((returned.len(), returned[0].count), (1, Some(1)), "recorded once, with how many waited");
    assert!(kind(hangar_core::friction::Kind::AwayCleared).await.is_empty());
    // The owner decides the one draft: the return is cleared, and the time it took is recorded.
    advance(&h, Dur::minutes(7));
    h.e.reject_draft("a", None).await.expect("reject");
    h.e.overview().await.expect("overview");
    h.e.friction_flush().await;
    let cleared = kind(hangar_core::friction::Kind::AwayCleared).await;
    assert_eq!((cleared.len(), cleared[0].duration_ms, cleared[0].count), (1, Some(7 * 60 * 1000), Some(1)));
    h.e.overview().await.expect("overview");
    h.e.friction_flush().await;
    assert_eq!(kind(hangar_core::friction::Kind::AwayCleared).await.len(), 1, "once");
}

/// A period that ended and a pass that recorded its return: the channels set up then are to be greeted.
async fn returned(h: &H) {
    h.e.set_away(h.clock.now() + Dur::hours(5), true, None).await.expect("away");
    end(h).await;
    h.e.away_upkeep(h.clock.now()).await;
}

#[tokio::test]
async fn a_greeting_cut_off_by_a_crash_is_sent_again_at_the_next_start_and_not_before() {
    let dir = home(true);
    let db = dir.path().join("t.db");
    let h = engine(dir.path(), &db);
    slack(&h, vec![Kind::RunFailed]).await;
    returned(&h).await;
    let episode = h.e.away_state().expect("state").expect("period").episode;
    // A pass took both greetings and the process died before posting or showing either.
    assert!(h.e.claim_back("slack", h.clock.now()).await.is_some());
    assert!(h.e.claim_back(crate::away::MAC, h.clock.now()).await.is_some());
    assert_eq!(h.e.store().away_back_state(&episode, "slack").await.expect("read").as_deref(), Some("sending"));
    drop(h);
    let h = engine(dir.path(), &db);
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 0, "a second pass in a live process does not take what is being sent");
    h.e.resume_alerts().await;
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 2, "the start put them back: the channel and this Mac");
    assert!(text(&h.sender.requests()[0].body).starts_with("Hangar, welcome back"));
    assert_eq!(h.notes.sent.lock().expect("lock").len(), 1);
    assert_eq!(h.e.store().away_back_state(&episode, "slack").await.expect("read").as_deref(), Some("sent"));
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 0, "once");
}

#[tokio::test]
async fn ending_early_and_going_away_again_records_the_first_return_and_greets_nobody_for_it() {
    let dir = home(true);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::RunFailed]).await;
    let first = h.e.set_away(h.clock.now() + Dur::hours(5), true, None).await.expect("away");
    end(&h).await;
    // No pass has run since: the return is not recorded yet.
    assert!(!h.e.store().has_return(&first.episode).await.expect("read"));
    let second = h.e.set_away(h.clock.now() + Dur::hours(8), true, None).await.expect("away again");
    assert_ne!(first.episode, second.episode, "a new period");
    assert!(h.e.store().has_return(&first.episode).await.expect("read"), "the first return was recorded before it was overwritten");
    assert_eq!(
        h.e.store().away_back_state(&first.episode, "slack").await.expect("read"),
        None,
        "and none of its messages is due: the owner is away again"
    );
    h.e.friction_flush().await;
    let events = h.e.store().friction_since(h.clock.now() - Dur::days(1)).await.expect("friction");
    assert_eq!(events.iter().filter(|e| e.kind == hangar_core::friction::Kind::AwayReturned).count(), 1);
    // Nothing is said while away again; the return that ends the second period says everything held meanwhile.
    raise(&h, Kind::RunFailed).await;
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 0);
    h.e.end_away(Some(&second.episode)).await.expect("back");
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 2);
    assert!(text(&h.sender.requests()[0].body).contains("A run failed: 1"));
}

#[tokio::test]
async fn a_channel_connected_after_the_return_is_not_greeted_for_it() {
    let dir = home(true);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    returned(&h).await;
    slack(&h, vec![Kind::RunFailed]).await;
    let episode = h.e.away_state().expect("state").expect("period").episode;
    assert_eq!(h.e.send_digests_at(h.clock.local()).await, 1, "only this Mac, which was there");
    assert!(h.sender.requests().is_empty(), "the channel did not exist when the owner came back");
    assert_eq!(h.e.store().away_back_state(&episode, "slack").await.expect("read"), None);
}

#[tokio::test]
async fn what_this_mac_holds_is_counted_after_back_now_until_it_is_released() {
    let dir = home(true);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    h.e.set_away(h.clock.now() + Dur::hours(5), true, None).await.expect("away");
    raise(&h, Kind::RunFailed).await;
    assert_eq!(h.e.away_view().await.held, 1);
    end(&h).await;
    // Quiet hours are not on and away is over, but the alert is still held until the next pass releases it.
    assert_eq!(h.e.alerts_view().await.macos_quiet_waiting, 1);
    assert_eq!(h.e.away_view().await.held, 1, "the toast after Back now says how many go out");
    h.e.send_digests_at(h.clock.local()).await;
    assert_eq!(h.e.alerts_view().await.macos_quiet_waiting, 0);
}

#[tokio::test]
async fn an_unreadable_state_file_is_said_once_per_problem_and_forgotten_when_it_reads() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    assert!(h.e.note_away_error(Some("one")), "the first time");
    assert!(!h.e.note_away_error(Some("one")), "not again");
    assert!(h.e.note_away_error(Some("two")), "another problem");
    assert!(!h.e.note_away_error(None));
    assert!(h.e.note_away_error(Some("two")), "said again after it read once");
    // Through the real read: every alert asks, and the problem is kept once.
    std::fs::create_dir_all(dir.path().join("state")).expect("state");
    std::fs::write(dir.path().join("state/away.json"), "{ nope").expect("corrupt");
    assert!(h.e.away_on(h.clock.now()).is_none() && h.e.away_on(h.clock.now()).is_none());
    let kept = h.e.inner.away_warned.lock().expect("lock").clone();
    assert!(kept.is_some_and(|m| m.contains("away.json")));
    std::fs::remove_file(dir.path().join("state/away.json")).expect("fixed");
    assert!(h.e.away_on(h.clock.now()).is_none());
    assert!(h.e.inner.away_warned.lock().expect("lock").is_none(), "forgotten once it reads");
}

#[tokio::test]
async fn one_alert_held_for_several_targets_is_counted_once() {
    let dir = home(true);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    slack(&h, vec![Kind::RunFailed, Kind::Budget]).await;
    telegram(&h, vec![Kind::RunFailed]).await;
    h.e.set_away(h.clock.now() + Dur::hours(5), true, None).await.expect("away");
    raise(&h, Kind::RunFailed).await; // Slack, Telegram and this Mac
    assert_eq!(h.e.away_view().await.held, 1, "one alert, three deliveries");
    raise(&h, Kind::Budget).await; // Slack and this Mac
    assert_eq!(h.e.away_view().await.held, 2);
    // After Back now, until a pass releases them, they are still held and still two.
    end(&h).await;
    assert_eq!(h.e.away_view().await.held, 2);
    h.e.send_digests_at(h.clock.local()).await;
    assert_eq!(h.e.away_view().await.held, 0);
}

#[tokio::test]
async fn the_start_puts_claims_back_in_prepare_and_a_later_send_never_flips_one_a_pass_holds() {
    let dir = home(true);
    let db = dir.path().join("t.db");
    let h = engine(dir.path(), &db);
    slack(&h, vec![Kind::RunFailed]).await;
    returned(&h).await;
    let episode = h.e.away_state().expect("state").expect("period").episode;
    assert!(h.e.claim_back("slack", h.clock.now()).await.is_some(), "a pass holds the greeting");
    // Sending what waits (the background half of a start) touches no claim: a pass that is mid-send keeps its row.
    h.e.send_pending_alerts().await;
    assert_eq!(h.e.store().away_back_state(&episode, "slack").await.expect("read").as_deref(), Some("sending"));
    // Preparing (before the scheduler starts) is what puts a stopped process's claims back.
    h.e.prepare_alerts().await;
    assert_eq!(h.e.store().away_back_state(&episode, "slack").await.expect("read").as_deref(), Some("due"));
}

#[tokio::test]
async fn the_away_view_reads_every_waiting_draft_and_says_what_it_could_not_read() {
    let dir = home(false);
    let h = engine(dir.path(), &dir.path().join("t.db"));
    crate::quiet_tests::save_run(&h, Some(h.clock.now() + Dur::hours(20))).await;
    let mut plain = h.e.store().get_run("r").await.expect("run");
    plain.id = "plain".into();
    plain.deadline = None;
    h.e.store().save_run(plain).await.expect("run");
    // The oldest waiting draft is the one with the deadline; 250 newer ones come after it.
    let mut oldest = crate::quiet_tests::draft("d-old", hangar_core::enums::DraftStatus::Pending);
    oldest.created_at = chrono::Utc::now() - Dur::days(3);
    h.e.store().save_draft(oldest).await.expect("draft");
    for i in 0..250 {
        let mut d = crate::quiet_tests::draft(&format!("d{i:03}"), hangar_core::enums::DraftStatus::Pending);
        d.run_id = "plain".into();
        h.e.store().save_draft(d).await.expect("draft");
    }
    let view = h.e.away_view().await;
    assert_eq!(view.deadlines.iter().map(|d| d.draft.as_str()).collect::<Vec<_>>(), ["d-old"], "{view:?}");
    assert!(view.unread.is_empty());
    // A read that fails is said, never shown as "nothing will lapse".
    h.e.store().hide_tables(&["drafts"], true).await.expect("hidden");
    let view = h.e.away_view().await;
    assert!(view.deadlines.is_empty() && view.unread == ["waiting drafts"], "{view:?}");
    h.e.store().hide_tables(&["drafts"], false).await.expect("back");
    h.e.store().hide_tables(&["alert_deliveries"], true).await.expect("hidden");
    assert_eq!(h.e.away_view().await.unread, ["held alerts"]);
}
