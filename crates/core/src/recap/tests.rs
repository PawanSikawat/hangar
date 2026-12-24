use super::*;
use crate::friction::{Kind, Tag};
use chrono::TimeZone;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).expect("a date")
}

fn utc(n: NaiveDateTime) -> DateTime<Utc> {
    Utc.from_utc_datetime(&n)
}

/// A zone like New York's in 2026: UTC-5, and UTC-4 from 8 March 02:00 to 1 November 02:00 local time.
fn new_york(n: NaiveDateTime) -> DateTime<Utc> {
    let spring = d(2026, 3, 8).and_hms_opt(2, 0, 0).expect("time");
    let autumn = d(2026, 11, 1).and_hms_opt(1, 0, 0).expect("time");
    let offset = if n >= spring && n < autumn { 4 } else { 5 };
    utc(n) + Duration::hours(offset)
}

#[test]
fn the_days_are_the_settings_words() {
    for (i, name) in DAYS.iter().enumerate() {
        let w = parse_day(name).expect("a day");
        assert_eq!((w.num_days_from_monday() as usize, day_name(w)), (i, *name));
    }
    assert_eq!(parse_day("Monday"), None, "settings write them in lower case");
    assert_eq!(parse_day(""), None);
    let s = Settings { day: Some("friday".into()), channel: None };
    assert_eq!(s.weekday(), Some(Weekday::Fri));
    assert!(!s.is_off() && Settings::default().is_off());
    assert_eq!(Settings { day: Some("someday".into()), channel: None }.weekday(), None);
    // Off, it is not written at all: an old file and a new one with nothing picked are the same.
    assert_eq!(serde_json::to_string(&Settings::default()).expect("json"), "{}");
    assert_eq!(serde_json::from_str::<Settings>("{}").expect("old"), Settings::default());
}

#[test]
fn a_week_is_seven_dates_ending_at_the_start_of_the_picked_day() {
    // Thursday 24 December 2026, recap on Mondays: the latest Monday on or before today is the 21st, so the recap
    // covers the 14th to the 20th, and last week the 7th to the 13th.
    let w = weeks(d(2026, 12, 24), Weekday::Mon, utc);
    assert_eq!((w.this.first_day, w.this.last_day), (d(2026, 12, 14), d(2026, 12, 20)));
    assert_eq!((w.last.first_day, w.last.last_day), (d(2026, 12, 7), d(2026, 12, 13)));
    assert_eq!(w.this.to, utc(d(2026, 12, 21).and_hms_opt(0, 0, 0).expect("time")));
    assert_eq!(w.last.to, w.this.from, "the weeks meet exactly: nothing is counted twice or missed");
    assert_eq!(w.key(), "2026-12-21");
    // On the picked day itself the week ends at that day's midnight; the day before it, at the previous one.
    assert_eq!(weeks(d(2026, 12, 21), Weekday::Mon, utc).this.last_day, d(2026, 12, 20));
    assert_eq!(weeks(d(2026, 12, 20), Weekday::Mon, utc).this.last_day, d(2026, 12, 13));
    // Any weekday, and a year's end and a leap day are only dates.
    assert_eq!(weeks(d(2027, 1, 2), Weekday::Thu, utc).this.last_day, d(2026, 12, 30));
    assert_eq!(weeks(d(2028, 3, 1), Weekday::Wed, utc).this.first_day, d(2028, 2, 23));
}

#[test]
fn a_week_across_a_daylight_saving_change_keeps_its_days() {
    // Spring: the clocks went forward on Sunday 8 March, so the week of 2 to 8 March is 167 hours, not 168.
    let w = weeks(d(2026, 3, 9), Weekday::Mon, new_york);
    assert_eq!((w.this.first_day, w.this.last_day), (d(2026, 3, 2), d(2026, 3, 8)));
    assert_eq!((w.this.to - w.this.from).num_hours(), 167);
    assert_eq!((w.last.to - w.last.from).num_hours(), 168);
    // Midnight on the 2nd is 05:00 UTC, on the 9th 04:00 UTC: each day starts at a local midnight.
    assert_eq!(w.this.from, Utc.with_ymd_and_hms(2026, 3, 2, 5, 0, 0).single().expect("time"));
    assert_eq!(w.this.to, Utc.with_ymd_and_hms(2026, 3, 9, 4, 0, 0).single().expect("time"));
    // Autumn: 169 hours.
    let w = weeks(d(2026, 11, 2), Weekday::Mon, new_york);
    assert_eq!((w.this.first_day, w.this.last_day), (d(2026, 10, 26), d(2026, 11, 1)));
    assert_eq!((w.this.to - w.this.from).num_hours(), 169);
    // A run at 23:30 local on the last Sunday is in this week, and one at 00:30 on Monday is not.
    let at = |day: NaiveDate, h, m| new_york(day.and_hms_opt(h, m, 0).expect("time"));
    assert!(at(d(2026, 3, 8), 23, 30) < w_spring_end() && at(d(2026, 3, 9), 0, 30) >= w_spring_end());
}

fn w_spring_end() -> DateTime<Utc> {
    weeks(d(2026, 3, 9), Weekday::Mon, new_york).this.to
}

#[test]
fn a_recap_is_sent_at_the_digest_time_on_the_day_its_week_ended() {
    let w = weeks(d(2026, 12, 24), Weekday::Mon, utc);
    let nine = NaiveTime::from_hms_opt(9, 0, 0).expect("time");
    assert_eq!(send_at(&w, nine), d(2026, 12, 21).and_time(nine));
}

fn event(kind: Kind, secs: i64, session: &str) -> Event {
    Event::new(&Tag::new(session).expect("tag"), kind, utc(d(2026, 12, 14).and_hms_opt(9, 0, 0).expect("time")) + Duration::seconds(secs))
}

#[test]
fn the_owners_time_is_the_sittings_of_the_app_in_use() {
    let from = utc(d(2026, 12, 14).and_hms_opt(0, 0, 0).expect("time"));
    let to = from + Duration::days(7);
    // Two tabs overlapping count once; a gap of more than 30 minutes ends a sitting; one event is no time.
    let events = vec![
        event(Kind::Click, 0, "a"),
        event(Kind::Key, 120, "b"),
        event(Kind::ViewEnter, 300, "a"),
        event(Kind::Click, 300 + 31 * 60, "a"),
        event(Kind::DecisionInput, 300 + 31 * 60 + 90, "a"),
        event(Kind::Click, 5 * 3600, "a"),
    ];
    assert_eq!(owner_secs(&events, from, to), 300 + 90);
    // What the engine records itself is not the owner's time, and neither is what is outside the week.
    let mut mixed = events.clone();
    mixed.push(event(Kind::DraftDecided, 400, "engine"));
    mixed.push(event(Kind::NotificationSent, 500, "engine"));
    assert_eq!(owner_secs(&mixed, from, to), 390);
    assert_eq!(owner_secs(&events, from + Duration::days(1), to), 0);
    let nine = from + Duration::hours(9);
    assert_eq!(owner_secs(&events, nine, nine + Duration::seconds(121)), 120);
    assert_eq!(owner_secs(&events, nine, nine + Duration::seconds(120)), 0, "the end is exclusive");
    assert_eq!(owner_secs(&[], from, to), 0);
    // A gap of exactly 30 minutes is still one sitting.
    let edge = vec![event(Kind::Click, 0, "a"), event(Kind::Click, SITTING_GAP_SECS, "a")];
    assert_eq!(owner_secs(&edge, from, to), SITTING_GAP_SECS as u64);
}

#[test]
fn the_owners_time_in_words() {
    // Under a minute is said so; otherwise the nearest minute, never rounded up to "1 minute" from a few seconds.
    assert_eq!(duration_words(0), "under a minute");
    assert_eq!(duration_words(1), "under a minute");
    assert_eq!(duration_words(59), "under a minute");
    assert_eq!(duration_words(60), "1 minute");
    assert_eq!(duration_words(89), "1 minute");
    assert_eq!(duration_words(90), "2 minutes");
    assert_eq!(duration_words(3600), "1 hour");
    assert_eq!(duration_words(3600 * 2 + 60 * 5 + 20), "2 hours 5 minutes");
    assert_eq!(duration_words(u64::MAX), "71582788 hours 15 minutes");
}

#[test]
fn a_week_not_sent_on_its_day_is_never_sent_for_the_first_time_later() {
    let w = weeks(d(2026, 12, 24), Weekday::Mon, utc);
    let at = |day: NaiveDate, h| day.and_hms_opt(h, 0, 0).expect("time");
    assert!(in_grace(&w, at(d(2026, 12, 21), 0)) && in_grace(&w, at(d(2026, 12, 21), 23)), "all of its day");
    assert!(!in_grace(&w, at(d(2026, 12, 22), 0)), "not the day after");
    assert!(!in_grace(&w, at(d(2026, 12, 24), 9)));
}

fn cand(id: &str, facet: &str, measure: Option<Measure>, day: u32) -> Candidate {
    Candidate { id: id.into(), facet: facet.into(), measure, created_at: utc(d(2026, 12, day).and_hms_opt(8, 0, 0).expect("time")) }
}

#[test]
fn the_largest_measured_effect_is_the_one_next_step() {
    let auto = |id, n, day| cand(id, "autopilot.reply", Some(Measure::Decisions(n)), day);
    let sched = |id, n, day| cand(id, "trigger.schedule", Some(Measure::Runs(n)), day);
    // More decisions beat fewer, and any decisions beat any number of runs.
    let all = vec![
        sched("s1", 90, 1),
        auto("a1", 9, 2),
        auto("a2", 14, 3),
        cand("g1", "capabilities.connectors.mail", Some(Measure::Runs(40)), 4),
    ];
    assert_eq!(pick(&all).map(|c| c.id.as_str()), Some("a2"));
    // With no decisions, the larger count of runs.
    let runs = vec![sched("s1", 6, 1), sched("s2", 40, 2)];
    assert_eq!(pick(&runs).map(|c| c.id.as_str()), Some("s2"));
    // A tie goes to the older suggestion, then to the id, whatever the order of the list.
    let tie = vec![auto("b", 5, 3), auto("a", 5, 3), auto("c", 5, 2)];
    assert_eq!(pick(&tie).map(|c| c.id.as_str()), Some("c"));
    let mut same_day = vec![auto("b", 5, 3), auto("a", 5, 3)];
    assert_eq!(pick(&same_day).map(|c| c.id.as_str()), Some("a"));
    same_day.reverse();
    assert_eq!(pick(&same_day).map(|c| c.id.as_str()), Some("a"));
    // send unless you stop it counts as decisions too.
    assert_eq!(pick(&[cand("d", "send_after.reply", Some(Measure::Decisions(3)), 1)]).map(|c| c.id.as_str()), Some("d"));
}

#[test]
fn a_suggestion_without_a_measured_count_is_never_picked() {
    // No count; a count of nothing; and facets whose record is no count of the owner's decisions or of runs.
    let none = vec![
        cand("n", "autopilot.reply", None, 1),
        cand("z", "autopilot.reply", Some(Measure::Decisions(0)), 1),
        cand("r", "alerts.digest", Some(Measure::Runs(30)), 1),
        cand("q", "alerts.quiet.slack", Some(Measure::Decisions(30)), 1),
        cand("m", "executor.model", Some(Measure::Runs(30)), 1),
        // A lower connector level does not make the owner do less: it is never ranked, whatever its count.
        cand("g", "capabilities.connectors.mail", Some(Measure::Runs(300)), 1),
    ];
    assert_eq!(pick(&none), None);
    assert_eq!(pick(&[]), None);
}

#[test]
fn what_leaves_the_machine_is_counts_a_fixed_sentence_and_a_link() {
    let c = Counts { runs: 42, sent_by_you: 7, sent_on_own: 1, closed: 0 };
    assert_eq!(
        text(&c, false, "http://127.0.0.1:7878/"),
        "Hangar's weekly recap: 42 runs, 7 drafts sent by you, 1 draft sent on their own, 0 cases closed. Open: http://127.0.0.1:7878/#/today"
    );
    assert!(text(&c, true, "http://127.0.0.1:7878").contains(" A change that could need you less is suggested. Open: "));
    assert!(!text(&c, false, "http://127.0.0.1:7878").contains("suggested"));
    let one = Counts { runs: 1, sent_by_you: 1, sent_on_own: 0, closed: 1 };
    assert!(text(&one, false, "http://h").contains("1 run, 1 draft sent by you, 0 drafts sent on their own, 1 case closed."));
}

#[test]
fn figures_know_when_nothing_happened() {
    let mut f = Figures::default();
    assert!(f.is_empty());
    f.spend_usd = Some(1.0);
    f.owner_secs = Some(60);
    assert!(f.is_empty(), "only Hangar's own work is counted as something happening");
    f.closed = 1;
    assert!(!f.is_empty());
    assert_eq!(f.counts(), Counts { runs: 0, sent_by_you: 0, sent_on_own: 0, closed: 1 });
}

#[test]
fn every_channel_gets_the_same_counts_and_link_in_its_own_shape() {
    use crate::alerts::Secret;
    let c = Counts { runs: 3, sent_by_you: 2, sent_on_own: 1, closed: 4 };
    let base = "http://127.0.0.1:7878";
    let line = text(&c, true, base);
    let at = "2026-12-21T09:00:00Z";
    let json = |body: &str| serde_json::from_str::<serde_json::Value>(body).expect("json");
    let slack = Secret::Slack { url: "https://hooks.slack.com/services/T/B/x".into() };
    let (_, body) = slack.recap_request(&c, true, base, at);
    assert_eq!(json(&body)["text"], line.as_str());
    let tg = Secret::Telegram { token: "123456:ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghij".into(), chat: "42".into() };
    let (_, body) = tg.recap_request(&c, true, base, at);
    assert_eq!(json(&body)["text"], line.as_str());
    let teams = Secret::Teams { url: "https://x.logic.azure.com/workflows/abc".into() };
    let (_, body) = teams.recap_request(&c, true, base, at);
    let v = json(&body);
    let blocks = &v["attachments"][0]["content"]["body"];
    assert_eq!((blocks[0]["text"].as_str(), blocks[1]["text"].as_str()), (Some("Hangar \u{b7} Weekly recap"), Some(line.as_str())));
    let hook = Secret::Webhook { url: "https://example.org/hook".into() };
    let (_, body) = hook.recap_request(&c, false, base, at);
    let v = json(&body);
    assert_eq!(v["kind"], "recap");
    assert_eq!(v["counts"], serde_json::json!({ "runs": 3, "sent_by_you": 2, "sent_on_own": 1, "closed": 4 }));
    assert_eq!(v["link"], "http://127.0.0.1:7878/#/today");
    assert_eq!(v["text"], text(&c, false, base).as_str());
    let mut keys: Vec<&str> = v.as_object().expect("object").keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["at", "counts", "kind", "link", "severity", "text"], "nothing else is in it");
}
