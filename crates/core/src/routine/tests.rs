use super::*;
use chrono::TimeZone;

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

fn weekday(days_ago: i64) -> bool {
    !is_weekend((now() - Duration::days(days_ago)).date_naive())
}

/// A start on each of the last `n` weekdays.
fn weekday_starts(n: usize, h: u32, m: u32) -> Vec<Start> {
    (1..=21).filter(|d| weekday(*d)).take(n).map(|d| at(&format!("r{d}"), d, h, m)).collect()
}

#[test]
fn most_weekdays_at_a_similar_time_make_a_weekday_schedule() {
    let starts = weekday_starts(10, 9, 7);
    let r = judge(&starts, now(), utc).expect("a routine");
    assert_eq!((r.cron.as_str(), r.weekdays, r.days), ("0 9 * * 1-5", true, 10));
    assert_eq!(r.runs.len(), 10);
    assert_eq!(words(&r.cron), "weekdays at 09:00");
    assert_eq!(r.runs[0], "r1", "newest first");
}

#[test]
fn the_time_is_the_earliest_start_in_the_window_rounded_down() {
    let mut starts = weekday_starts(8, 9, 40);
    starts.push(at("early", 1, 9, 20));
    starts.retain(|s| s.run_id != "r1");
    let r = judge(&starts, now(), utc).expect("a routine");
    assert_eq!(r.cron, "15 9 * * 1-5", "09:20 rounded down to 09:15, so it is ready when the owner would start");
    assert_eq!(words(&r.cron), "weekdays at 09:15");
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
fn starts_on_fewer_than_half_of_the_days_are_not_every_day() {
    // Six weekdays of fifteen: five days are enough in number but not most days.
    assert_eq!(judge(&weekday_starts(7, 9, 0), now(), utc), None);
    assert!(judge(&weekday_starts(8, 9, 0), now(), utc).is_some(), "eight of fifteen is more than half");
}

#[test]
fn starts_older_than_the_window_do_not_count() {
    let old: Vec<Start> = (22..=40).filter(|d| weekday(*d)).map(|d| at(&format!("o{d}"), d, 9, 0)).collect();
    assert_eq!(judge(&old, now(), utc), None);
    let future = Start { run_id: "f".into(), at: now() + Duration::hours(1) };
    assert_eq!(judge(&[future], now(), utc), None);
}

#[test]
fn a_stray_weekend_start_is_ignored_and_two_make_it_daily() {
    let mut starts = weekday_starts(10, 9, 0);
    let day = |w: Weekday| (1..=21).find(|d| (now() - Duration::days(*d)).date_naive().weekday() == w).expect("a valid time");
    starts.push(at("sat", day(Weekday::Sat), 9, 0));
    let r = judge(&starts, now(), utc).expect("a routine");
    assert_eq!((r.cron.as_str(), r.days), ("0 9 * * 1-5", 10), "one Saturday does not make weekends part of it");
    assert!(!r.runs.contains(&"sat".to_string()));
    starts.push(at("sun", day(Weekday::Sun), 9, 0));
    // Twelve of twenty-one days is more than half.
    let r = judge(&starts, now(), utc).expect("a routine");
    assert_eq!((r.cron.as_str(), r.weekdays, r.days), ("0 9 * * *", false, 12));
    assert_eq!(words(&r.cron), "every day at 09:00");
}

#[test]
fn a_daily_routine_needs_more_than_half_of_all_days() {
    let every = |n: i64| -> Vec<Start> { (1..=n).map(|d| at(&format!("d{d}"), d, 8, 30)).collect() };
    assert_eq!(judge(&every(10), now(), utc), None, "ten of 21 days is not most days");
    assert_eq!(judge(&every(12), now(), utc).expect("most days").cron, "30 8 * * *");
}

#[test]
fn the_owners_local_time_decides_the_day_and_the_hour() {
    // 23:30 UTC the evening before is 09:30 the next morning at +10: the routine is written in local time.
    let plus10 = |t: DateTime<Utc>| (t + Duration::hours(10)).naive_utc();
    let starts: Vec<Start> = (1..=21)
        .filter(|d| !is_weekend((now() - Duration::days(*d)).date_naive() + Duration::days(1)))
        .take(9)
        .map(|d| at(&format!("z{d}"), d, 23, 30))
        .collect();
    let r = judge(&starts, now(), plus10).expect("a routine in local time");
    assert_eq!(r.cron, "30 9 * * 1-5");
}

#[test]
fn the_cost_is_the_average_run_times_the_runs_in_a_month() {
    assert_eq!(monthly_cost(&[], true), None);
    assert_eq!(monthly_cost(&[0.10, 0.20], false), Some(4.56));
    assert_eq!(monthly_cost(&[0.10, 0.20], true), Some(3.26));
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
fn the_written_line_is_fixed_and_read_back_exactly() {
    let e = trigger_entry("0 9 * * 1-5");
    assert_eq!(e, "trigger: { type: schedule, cron: \"0 9 * * 1-5\", catch_up: skip }");
    assert_eq!(cron_of_entry(&e), Some("0 9 * * 1-5"));
    assert_eq!(cron_of_entry("trigger: { type: manual }"), None);
    assert_eq!(cron_of_entry("trigger: { type: schedule, cron: \"0 9 * * 1-5\" }"), None);
    assert_eq!(words("*/5 * * * *"), "*/5 * * * *");
    assert_eq!(words("0 9 * * 1"), "0 9 * * 1");
    assert_eq!(words("x 9 * * *"), "x 9 * * *");
    assert!(crate::spec::parse_cron("15 9 * * 1-5").is_ok());
}

#[test]
fn the_expected_days_count_weekdays_in_the_window() {
    let today = now().date_naive();
    assert_eq!(expected_days(today, false), 21);
    assert_eq!(expected_days(today, true), 15);
    assert!((runs_per_month(false) - 30.4).abs() < 1e-9 && (runs_per_month(true) - 21.714).abs() < 0.01);
}
