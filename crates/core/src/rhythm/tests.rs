use super::*;
use chrono::TimeZone;

fn now() -> DateTime<Utc> {
    // A Thursday.
    Utc.with_ymd_and_hms(2026, 12, 24, 10, 0, 0).single().expect("a valid time")
}

fn today() -> NaiveDate {
    now().date_naive()
}

fn utc(t: DateTime<Utc>) -> NaiveDateTime {
    t.naive_utc()
}

/// `days_ago` days before today at `h:m` (UTC, which these tests read as local time).
fn at(days_ago: i64, h: u32, m: u32) -> DateTime<Utc> {
    let day = today() - Duration::days(days_ago);
    Utc.from_utc_datetime(&day.and_hms_opt(h, m, 0).expect("a valid time"))
}

fn t(h: u32, m: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(h, m, 0).expect("a time")
}

/// A first decision each day for `n` days, `minute` minutes after 08:00 spread by `spread`.
fn decisions(n: i64, spread: u32) -> Vec<DateTime<Utc>> {
    (1..=n).map(|d| at(d, 8, (d as u32 * 7) % spread.max(1))).collect()
}

#[test]
fn a_digest_goes_where_you_first_decide_when_that_differs_from_now() {
    let p = judge_digest(&decisions(12, 50), today(), t(9, 0), &utc).expect("a pick");
    assert_eq!((p.at, p.days, p.fit), (t(8, 0), 12, 12));
    assert_eq!(digest_reason(&p), "on 12 of 12 days you first decided something between 08:00 and 10:00");
    // Only the first decision of a day counts: a late one the same day changes nothing.
    let mut more = decisions(12, 50);
    more.extend((1..=12).map(|d| at(d, 16, 30)));
    assert_eq!(judge_digest(&more, today(), t(9, 0), &utc).map(|p| p.at), Some(t(8, 0)));
}

#[test]
fn a_digest_needs_enough_days_a_real_difference_and_a_steady_habit() {
    assert!(judge_digest(&decisions(7, 50), today(), t(9, 0), &utc).is_none(), "7 days is too few");
    assert!(judge_digest(&decisions(8, 50), today(), t(9, 0), &utc).is_some(), "8 is enough");
    assert!(judge_digest(&decisions(12, 50), today(), t(8, 30), &utc).is_none(), "half an hour from the current time is no difference");
    assert!(judge_digest(&decisions(12, 50), today(), t(7, 0), &utc).is_some(), "an hour is");
    // First decisions all over the day are no habit.
    let scattered: Vec<_> = (1..=12).map(|d| at(d, 6 + (d as u32 * 5) % 14, 0)).collect();
    assert!(judge_digest(&scattered, today(), t(9, 0), &utc).is_none());
    // Nothing older than the window counts.
    let old: Vec<_> = (40..=60).map(|d| at(d, 8, 10)).collect();
    assert!(judge_digest(&old, today(), t(9, 0), &utc).is_none());
    assert!(judge_digest(&[], today(), t(9, 0), &utc).is_none());
}

/// New York in 2026: UTC-5 until 2026-03-08, UTC-4 after, and back on 2026-11-01.
fn new_york(t: DateTime<Utc>) -> NaiveDateTime {
    let edt = t >= Utc.with_ymd_and_hms(2026, 3, 8, 7, 0, 0).single().expect("t")
        && t < Utc.with_ymd_and_hms(2026, 11, 1, 6, 0, 0).single().expect("t");
    t.naive_utc() - Duration::hours(if edt { 4 } else { 5 })
}

#[test]
fn a_digest_is_read_on_the_wall_clock_the_local_mapping_gives_so_an_offset_that_changes_moves_no_time() {
    // The owner decides at 08:30 on the wall clock every day, before and after the clocks go forward on 2026-03-08.
    let today = NaiveDate::from_ymd_opt(2026, 3, 20).expect("date");
    let ds: Vec<_> = (0..20)
        .map(|i| {
            let day = today - Duration::days(i);
            let utc_hour = if day >= NaiveDate::from_ymd_opt(2026, 3, 8).expect("date") { 12 } else { 13 };
            Utc.from_utc_datetime(&day.and_hms_opt(utc_hour, 30, 0).expect("t"))
        })
        .collect();
    let p = judge_digest(&ds, today, t(10, 0), &new_york).expect("a pick");
    assert_eq!(p.at, t(8, 30), "08:30 local on both sides of the change, not 07:30 or 09:30");
    assert_eq!(p.fit, 20);
}

/// Hourly actions from 08:00 to 21:00 on each of the last `n` days.
fn busy_days(n: i64) -> Vec<DateTime<Utc>> {
    (1..=n).flat_map(|d| (8..=21).map(move |h| at(d, h, 0))).collect()
}

/// A notification at `h:m` on each of the last `n` days.
fn notes(n: i64, h: u32, m: u32) -> Vec<DateTime<Utc>> {
    (1..=n).map(|d| at(d, h, m)).collect()
}

#[test]
fn quiet_hours_are_the_hours_you_never_act_in_across_midnight() {
    let p = judge_quiet(&busy_days(25), &notes(25, 23, 0), today(), &utc).expect("a pick");
    assert_eq!((p.quiet.start.as_str(), p.quiet.end.as_str()), ("21:30", "08:00"));
    assert_eq!(p.quiet.days, vec![0, 1, 2, 3, 4, 5, 6]);
    assert!(p.quiet.critical_through, "a suggested window never holds a critical alert");
    assert!(p.quiet.is_on() && p.nights >= 21);
    assert_eq!(quiet_words(&p.quiet), "21:30 to 08:00 every night");
    let (n, days) = notified_in(&p, &notes(25, 23, 0), today(), &utc);
    assert!(n >= 23 && days >= 23);
    assert!(quiet_reason(&p, n, "Slack").starts_with("you did nothing in Hangar between 21:30 and 08:00 on any of the"));
}

#[test]
fn quiet_hours_need_data_a_sensible_length_and_something_to_hold() {
    let busy = busy_days(25);
    let n = notes(25, 23, 0);
    assert!(judge_quiet(&busy[..20], &n, today(), &utc).is_none(), "too few actions");
    let few_days: Vec<_> = (1..=9).flat_map(|d| (8..=21).map(move |h| at(d, h, 0))).collect();
    assert!(judge_quiet(&few_days, &n, today(), &utc).is_none(), "too few days seen");
    assert!(judge_quiet(&busy, &notes(4, 23, 0), today(), &utc).is_none(), "nothing arrives in the window to hold");
    assert!(judge_quiet(&busy, &notes(25, 12, 0), today(), &utc).is_none(), "notifications in the day are not held");
    assert!(judge_quiet(&busy, &[], today(), &utc).is_none());
    // A quiet stretch longer than 12 hours (the owner acts only from 10:00 to 13:00) gives its best 12 hours, the ones
    // that end where the owner usually starts to act.
    let short_day: Vec<_> = (1..=25).flat_map(|d| (10..=12).map(move |h| at(d, h, 0))).collect();
    let p = judge_quiet(&short_day, &n, today(), &utc).expect("the best 12 hours");
    assert_eq!((p.quiet.start.as_str(), p.quiet.end.as_str()), ("22:00", "10:00"));
    assert!(judge_quiet(&short_day, &notes(25, 15, 0), today(), &utc).is_none(), "and nothing arrives in them");
    // One shorter than 4 hours is not either: round-the-clock use with a 2-hour gap.
    let round: Vec<_> =
        (1..=25).flat_map(|d| (0..24).filter(|h| !(1..3).contains(h)).flat_map(move |h| [at(d, h, 0), at(d, h, 30)])).collect();
    assert!(judge_quiet(&round, &notes(25, 1, 30), today(), &utc).is_none());
    // A run of used half-hours on more than one day in ten breaks a window up: still the longer part is found.
    let mut late = busy.clone();
    late.extend((1..=25).step_by(3).map(|d| at(d, 22, 15)));
    let p = judge_quiet(&late, &notes(25, 1, 0), today(), &utc).expect("the quiet part");
    assert_eq!((p.quiet.start.as_str(), p.quiet.end.as_str()), ("22:30", "08:00"));
}

#[test]
fn a_weekday_that_was_not_quiet_is_left_out_of_the_days_and_a_night_belongs_to_the_day_it_starts() {
    let mut acts = busy_days(25);
    // One Saturday morning at 02:00 (the night that started on a Friday), seen on a single date.
    let sat = (1..=25).find(|d| (today() - Duration::days(*d)).weekday() == chrono::Weekday::Sat).expect("a Saturday");
    acts.push(at(sat, 2, 0));
    let p = judge_quiet(&acts, &notes(25, 23, 0), today(), &utc).expect("a pick");
    assert_eq!(p.quiet.days, vec![0, 1, 2, 3, 5, 6], "Friday's night was not quiet; Saturday's (that starts on Saturday) was");
    assert_eq!(quiet_words(&p.quiet), "21:30 to 08:00 nights starting Monday, Tuesday, Wednesday, Thursday, Saturday and Sunday");
    // Too few quiet weekdays: nothing.
    let mut many = busy_days(25);
    for d in 1..=25 {
        if matches!((today() - Duration::days(d)).weekday(), chrono::Weekday::Mon | chrono::Weekday::Tue | chrono::Weekday::Wed) {
            many.push(at(d, 23, 0));
            many.push(at(d, 23, 30));
        }
    }
    let p = judge_quiet(&many, &notes(25, 4, 0), today(), &utc).expect("a morning window is still one");
    assert_eq!((p.quiet.start.as_str(), p.quiet.end.as_str()), ("00:00", "08:00"));
}

#[test]
fn a_window_inside_one_day_and_a_night_read_on_a_wall_clock_whose_offset_changes() {
    // Nobody acts 12:00 to 17:00: a window that does not cross midnight.
    let acts: Vec<_> = (1..=25).flat_map(|d| (0..=11).chain(17..=23).map(move |h| at(d, h, 0))).collect();
    let p = judge_quiet(&acts, &notes(25, 14, 0), today(), &utc).expect("an afternoon");
    assert_eq!((p.quiet.start.as_str(), p.quiet.end.as_str()), ("11:30", "17:00"));
    assert_eq!(quiet_words(&p.quiet), "11:30 to 17:00 every day");
    // Across the change to summer time the wall clock is what is read: the night is 22:30 to 08:00 on both sides.
    let today = NaiveDate::from_ymd_opt(2026, 3, 25).expect("date");
    let at_local = |day: NaiveDate, h: u32, m: u32| {
        let utc_offset = if day >= NaiveDate::from_ymd_opt(2026, 3, 8).expect("date") { 4 } else { 5 };
        Utc.from_utc_datetime(&(day.and_hms_opt(h, m, 0).expect("t") + Duration::hours(utc_offset)))
    };
    let acts: Vec<_> =
        (1..=24).flat_map(|d| (8..=22).map(move |h| (today - Duration::days(d), h))).map(|(day, h)| at_local(day, h, 0)).collect();
    let notes: Vec<_> = (1..=24).map(|d| at_local(today - Duration::days(d), 23, 45)).collect();
    let p = judge_quiet(&acts, &notes, today, &new_york).expect("a pick");
    assert_eq!((p.quiet.start.as_str(), p.quiet.end.as_str()), ("22:30", "08:00"));
}

#[test]
fn the_evidence_so_far_is_counted_for_the_page() {
    let h = have(&decisions(5, 50), &busy_days(3), today(), &utc);
    assert_eq!((h.decision_days, h.action_days, h.actions, h.days_seen), (5, 3, 42, 3));
    let none = have(&[], &[], today(), &utc);
    assert_eq!((none.decision_days, none.days_seen), (0, 0));
}

#[test]
fn values_are_in_words_and_a_target_is_read_from_its_facet() {
    assert_eq!(value_words(DIGEST_FACET, "08:00"), "08:00");
    assert_eq!(value_words("alerts.quiet.slack", "not json"), "not json");
    assert_eq!(value_words("alerts.quiet.slack", &serde_json::to_string(&Quiet::default()).expect("json")), "off");
    let weeknights = Quiet { days: (0..5).collect(), start: "22:00".into(), end: "07:00".into(), critical_through: true };
    assert_eq!(quiet_words(&weeknights), "22:00 to 07:00 weeknights");
    let lunch = Quiet { days: (0..5).collect(), start: "12:00".into(), end: "13:00".into(), critical_through: true };
    assert_eq!(quiet_words(&lunch), "12:00 to 13:00 weekdays");
    let monday = Quiet { days: vec![0], start: "12:00".into(), end: "13:00".into(), critical_through: true };
    assert_eq!(quiet_words(&monday), "12:00 to 13:00 on Monday");
    assert_eq!(target_of("alerts.quiet.slack"), Some("slack"));
    assert_eq!((target_of("alerts.quiet"), target_of("alerts.digest")), (None, None));
    assert_eq!(clock(7 * 60 + 5), "07:05");
}

#[test]
fn nothing_acted_in_on_most_days_and_too_few_nights_seen_per_weekday_give_no_window() {
    // Thirty acts on ten days, each day in another half-hour, none in the days between: every half-hour is "quiet",
    // so there is no window to speak of.
    let spread: Vec<_> = (0..10).flat_map(|i| (0..3).map(move |k| at(2 * i + 3, (i as u32) + 8, 15 * k as u32))).collect();
    assert!(judge_quiet(&spread, &notes(25, 23, 0), today(), &utc).is_none());
    // Fourteen days of use leave at most two nights of any weekday: not enough to say a weekday holds.
    assert!(judge_quiet(&busy_days(14), &notes(25, 23, 0), today(), &utc).is_none());
}
