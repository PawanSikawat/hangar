use super::*;
use chrono::{TimeZone, Weekday};

fn now() -> DateTime<Utc> {
    // A Thursday.
    Utc.with_ymd_and_hms(2026, 12, 24, 10, 0, 0).single().expect("a valid time")
}

fn utc(t: DateTime<Utc>) -> NaiveDateTime {
    t.naive_utc()
}

/// A start `days_ago` days before today at `h:m`.
fn at(id: &str, days_ago: i64, h: u32, m: u32) -> Start {
    let day = (now() - Duration::days(days_ago)).date_naive();
    Start { run_id: id.into(), at: Utc.from_utc_datetime(&day.and_hms_opt(h, m, 0).expect("a valid time")) }
}

fn weekday_of(days_ago: i64) -> Weekday {
    (now() - Duration::days(days_ago)).date_naive().weekday()
}

fn weekday(days_ago: i64) -> bool {
    !matches!(weekday_of(days_ago), Weekday::Sat | Weekday::Sun)
}

/// A start on each of the last `n` weekdays (ten are two full weeks).
fn weekday_starts(n: usize, h: u32, m: u32) -> Vec<Start> {
    (1..=20).filter(|d| weekday(*d)).take(n).map(|d| at(&format!("r{d}"), d, h, m)).collect()
}

/// The most recent day `n` back or more with this weekday.
fn last(w: Weekday, nth: usize) -> i64 {
    (1..=20).filter(|d| weekday_of(*d) == w).nth(nth).expect("a day")
}

#[test]
fn most_weekdays_at_a_similar_time_make_a_weekday_schedule() {
    let starts = weekday_starts(10, 9, 7);
    let r = judge(&starts, now(), utc).expect("a routine");
    assert_eq!((r.cron.as_str(), r.days), ("0 9 * * 1-5", 10));
    assert_eq!(r.dow, (1..=5).collect());
    assert_eq!(r.runs.len(), 10);
    assert_eq!(words(&r.cron), "weekdays at 09:00");
    assert_eq!(r.runs[0], "r1", "newest first");
}

#[test]
fn the_time_is_the_earliest_start_in_the_window_rounded_down() {
    let mut starts = weekday_starts(10, 9, 40);
    starts[0].at = at("early", 1, 9, 20).at;
    let r = judge(&starts, now(), utc).expect("a routine");
    assert_eq!(r.cron, "15 9 * * 1-5", "09:20 rounded down to 09:15, so it is ready when the owner would start");
    assert_eq!(words(&r.cron), "weekdays at 09:15");
}

#[test]
fn an_early_weekend_start_does_not_move_the_time_of_a_weekday_schedule() {
    // Ten weekdays at 09:20 and one Saturday at 08:30 (inside the same hour window): the Saturday is no part of
    // the schedule, so it must not set its minute either.
    let mut starts = weekday_starts(10, 9, 20);
    starts.push(at("sat", last(Weekday::Sat, 0), 8, 30));
    let r = judge(&starts, now(), utc).expect("a routine");
    assert_eq!(r.cron, "15 9 * * 1-5");
    assert!(!r.runs.contains(&"sat".to_string()));
}

#[test]
fn starts_more_than_an_hour_apart_are_not_a_routine() {
    let mut starts = weekday_starts(4, 9, 0);
    for s in weekday_starts(8, 14, 0).into_iter().skip(4) {
        starts.push(Start { run_id: format!("late-{}", s.run_id), at: s.at });
    }
    assert_eq!(judge(&starts, now(), utc), None, "four days at nine and four in the afternoon: neither is five");
}

#[test]
fn fewer_than_five_days_is_not_a_routine_and_neither_is_a_burst_on_one_day() {
    assert_eq!(judge(&weekday_starts(4, 9, 0), now(), utc), None);
    let burst: Vec<Start> = (0..30).map(|i| at(&format!("b{i}"), 1, 9, i)).collect();
    assert_eq!(judge(&burst, now(), utc), None, "many starts on one day are one day");
}

#[test]
fn a_weekday_is_part_of_the_schedule_only_when_it_shows_in_two_weeks() {
    // Seven weekdays: Tuesday and Wednesday twice, the others once: four days, under the floor.
    assert_eq!(judge(&weekday_starts(7, 9, 0), now(), utc), None);
    // Eight: Monday joins, and only Monday, Tuesday and Wednesday are in the schedule.
    let r = judge(&weekday_starts(8, 9, 0), now(), utc).expect("a routine on three days");
    assert_eq!((r.cron.as_str(), r.days), ("0 9 * * 1-3", 6));
}

#[test]
fn monday_wednesday_friday_is_one_comma_three_comma_five() {
    let starts: Vec<Start> = [Weekday::Mon, Weekday::Wed, Weekday::Fri]
        .iter()
        .flat_map(|w| (0..3).map(move |n| (*w, n)))
        .filter_map(|(w, n)| {
            let d = (1..=20).filter(|d| weekday_of(*d) == w).nth(n)?;
            Some(at(&format!("{w}{n}"), d, 9, 0))
        })
        .collect();
    assert_eq!(starts.len(), 9);
    let r = judge(&starts, now(), utc).expect("a routine");
    assert_eq!(r.cron, "0 9 * * 1,3,5");
    assert_eq!(words(&r.cron), "Mondays, Wednesdays and Fridays at 09:00");
    assert_eq!(r.dow, [1, 3, 5].into_iter().collect());
    assert!((runs_per_month(r.dow.len()) - 13.05).abs() < 1e-9, "three days a week");
}

#[test]
fn starts_older_than_the_window_do_not_count() {
    let old: Vec<Start> = (22..=40).filter(|d| weekday(*d)).map(|d| at(&format!("o{d}"), d, 9, 0)).collect();
    assert_eq!(judge(&old, now(), utc), None);
    let future = Start { run_id: "f".into(), at: now() + Duration::hours(1) };
    assert_eq!(judge(&[future], now(), utc), None);
    // The window is the same 21 dates as the denominator: a start 21 days ago is a date outside it.
    let edge: Vec<Start> = weekday_starts(10, 9, 0).into_iter().chain([at("edge", 21, 9, 0)]).collect();
    assert!(!judge(&edge, now(), utc).expect("a routine").runs.contains(&"edge".to_string()));
}

#[test]
fn one_stray_weekend_start_is_ignored_and_a_weekend_seen_twice_joins_it() {
    let mut starts = weekday_starts(10, 9, 0);
    starts.push(at("sat", last(Weekday::Sat, 0), 9, 0));
    starts.push(at("sun", last(Weekday::Sun, 0), 9, 0));
    let r = judge(&starts, now(), utc).expect("a routine");
    assert_eq!((r.cron.as_str(), r.days), ("0 9 * * 1-5", 10), "one Saturday and one Sunday are no part of it");
    // Seen on two weekends each, they join: every day.
    starts.push(at("sat2", last(Weekday::Sat, 1), 9, 0));
    starts.push(at("sun2", last(Weekday::Sun, 1), 9, 0));
    let r = judge(&starts, now(), utc).expect("a routine");
    assert_eq!((r.cron.as_str(), r.days), ("0 9 * * *", 14));
    assert_eq!(words(&r.cron), "every day at 09:00");
    assert!((runs_per_month(r.dow.len()) - 30.45).abs() < 1e-9);
}

#[test]
fn a_run_of_days_that_is_not_two_weeks_long_leaves_most_weekdays_out() {
    let every = |n: i64| -> Vec<Start> { (1..=n).map(|d| at(&format!("d{d}"), d, 8, 30)).collect() };
    assert_eq!(judge(&every(10), now(), utc).expect("three days twice").cron, "30 8 * * 1-3", "only Monday to Wednesday were seen twice");
    assert_eq!(judge(&every(14), now(), utc).expect("every day twice").cron, "30 8 * * *");
}

#[test]
fn the_owners_local_time_decides_the_day_and_the_hour() {
    // 23:30 UTC the evening before is 09:30 the next morning at +10: the routine is written in local time.
    let plus10 = |t: DateTime<Utc>| (t + Duration::hours(10)).naive_utc();
    let starts: Vec<Start> = (1..=20)
        .filter(|d| !matches!((now() - Duration::days(*d)).date_naive().weekday().succ(), Weekday::Sat | Weekday::Sun))
        .take(10)
        .map(|d| at(&format!("z{d}"), d, 23, 30))
        .collect();
    let r = judge(&starts, now(), plus10).expect("a routine in local time");
    assert_eq!(r.cron, "30 9 * * 1-5");
}

#[test]
fn the_cost_is_the_average_run_times_the_runs_in_a_month() {
    assert_eq!(monthly_cost(&[], 5), None);
    assert_eq!(monthly_cost(&[0.10, 0.20], 7), Some(4.57));
    assert_eq!(monthly_cost(&[0.10, 0.20], 5), Some(3.26));
}

#[test]
fn chaining_needs_one_automation_before_nearly_every_start() {
    let a = || vec!["a".to_string()];
    assert_eq!(chained(&[a(), a(), a(), a(), vec![]], 5), Some(("a".into(), 4)));
    assert_eq!(chained(&[a(), a(), a(), vec![], vec![]], 5), None, "three of five is not nearly always");
    assert_eq!(chained(&[vec!["a".into(), "a".into()], a()], 2), Some(("a".into(), 2)), "once per start");
    assert_eq!(chained(&[], 0), None);
}

#[test]
fn an_automation_that_finishes_all_the_time_is_no_predecessor() {
    // A poller on the clock that finished 400 runs in the span is before every start by chance.
    assert!(!plausible_predecessor(400, 10, true));
    assert!(plausible_predecessor(20, 10, true), "twice the starts is still rare");
    assert!(!plausible_predecessor(21, 10, true));
    assert!(plausible_predecessor(400, 10, false), "started by hand or by events: it ran for a reason");
}

#[test]
fn the_written_line_is_fixed_and_read_back_exactly() {
    let e = trigger_entry("0 9 * * 1-5");
    assert_eq!(e, "trigger: { type: schedule, cron: \"0 9 * * 1-5\", catch_up: skip }");
    assert_eq!(cron_of_entry(&e), Some("0 9 * * 1-5"));
    assert_eq!(cron_of_entry("trigger: { type: manual }"), None);
    assert_eq!(cron_of_entry("trigger: { type: schedule, cron: \"0 9 * * 1-5\" }"), None);
    assert_eq!(words("*/5 * * * *"), "*/5 * * * *");
    assert_eq!(words("0 9 * * 1"), "Mondays at 09:00");
    assert_eq!(words("0 9 * * 6,7"), "weekends at 09:00");
    assert_eq!(words("0 9 * * 0"), "Sundays at 09:00");
    assert_eq!(words("x 9 * * *"), "x 9 * * *");
    assert_eq!(words("0 9 * * MON"), "0 9 * * MON", "a shape Hangar did not write stays as written");
}

#[test]
fn every_weekday_set_hangar_writes_is_a_cron_it_loads() {
    for (set, field) in [
        (vec![1, 2, 3, 4, 5], "1-5"),
        (vec![1, 3, 5], "1,3,5"),
        (vec![1, 2], "1,2"),
        (vec![2, 3, 4], "2-4"),
        (vec![5, 6, 7], "5-7"),
        (vec![1, 2, 3, 5], "1-3,5"),
        (vec![7], "7"),
        (vec![1, 2, 3, 4, 5, 6, 7], "*"),
    ] {
        let set: BTreeSet<u32> = set.into_iter().collect();
        assert_eq!(dow_field(&set), field);
        assert_eq!(dow_set(field), Some(set), "{field}");
        assert!(crate::spec::parse_cron(&format!("15 9 * * {field}")).is_ok(), "{field}");
    }
    assert_eq!(dow_set("x"), None);
    assert_eq!(dow_set("9"), None);
    assert_eq!(dow_set("0,6"), Some([6, 7].into_iter().collect()));
}

#[test]
fn the_expected_days_count_the_dates_of_the_window() {
    let today = now().date_naive();
    assert_eq!(expected_days(today, &(1..=7).collect()), 21);
    assert_eq!(expected_days(today, &(1..=5).collect()), 15);
    assert_eq!(expected_days(today, &[1, 3, 5].into_iter().collect()), 9);
}
