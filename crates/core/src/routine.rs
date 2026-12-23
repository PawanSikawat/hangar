//! Routines become schedules (#77): the pure rules for noticing that the
//! owner starts one automation by hand at about the same time on most days,
//! and for the schedule that would take it over.
//!
//! No model is involved. The evidence is the owner's own manual starts (the
//! engine decides which starts those are, `hangar_engine::routine`); this
//! module only reads their times. The schedule written is a fixed shape
//! (`trigger: { type: schedule, cron: "…", catch_up: skip }`) so a change and
//! its Undo are exact.

use chrono::{DateTime, Datelike as _, Duration, NaiveDate, NaiveDateTime, Timelike as _, Utc, Weekday};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// The facet this suggestion is for.
pub const FACET: &str = "trigger.routine";
/// Different days of manual starts needed.
pub const MIN_DAYS: usize = 5;
/// The window those starts are looked for in.
pub const WINDOW_DAYS: i64 = 21;
/// Starts count as "at a similar time" when they fall within this many minutes.
pub const SIMILAR_MINUTES: u32 = 60;
/// The schedule's time is rounded down to this many minutes (09:07 becomes 09:00).
pub const ROUND_MINUTES: u32 = 15;
/// Weekend days (distinct) of starts that make the schedule daily rather than weekdays.
pub const MIN_WEEKEND_DAYS: usize = 2;
/// Of these starts, the share that must follow one other automation for it to be pointed out (percent).
pub const CHAIN_PERCENT: usize = 80;
/// An automation's run counts as "just before" a start when it finished this many minutes earlier at most.
pub const CHAIN_MINUTES: i64 = 10;
/// The days a month has, on average, for a monthly estimate.
pub const MONTH_DAYS: f64 = 30.4;

/// One of the owner's own manual starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub run_id: String,
    pub at: DateTime<Utc>,
}

/// What the owner's starts show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Routine {
    /// The schedule: five fields, in the owner's local time.
    pub cron: String,
    /// Weekdays only, or every day.
    pub weekdays: bool,
    /// The starts that fit (the newest on each day), newest first.
    pub runs: Vec<String>,
    /// Different days they were on.
    pub days: u32,
}

/// The `trigger:` entry a schedule is written as.
pub fn trigger_entry(cron: &str) -> String {
    format!("trigger: {{ type: schedule, cron: \"{cron}\", catch_up: skip }}")
}

/// The cron a [`trigger_entry`] holds.
pub fn cron_of_entry(entry: &str) -> Option<&str> {
    let rest = entry.strip_prefix("trigger: { type: schedule, cron: \"")?;
    let (cron, tail) = rest.split_once('"')?;
    (tail == ", catch_up: skip }").then_some(cron)
}

/// `weekdays at 09:00`, `every day at 09:15`, or the cron itself for a shape Hangar did not write.
pub fn words(cron: &str) -> String {
    let f: Vec<&str> = cron.split_whitespace().collect();
    let [min, hour, "*", "*", dow] = f.as_slice() else { return cron.to_string() };
    let (Ok(m), Ok(h)) = (min.parse::<u32>(), hour.parse::<u32>()) else { return cron.to_string() };
    let at = format!("{h:02}:{m:02}");
    match *dow {
        "1-5" => format!("weekdays at {at}"),
        "*" => format!("every day at {at}"),
        _ => cron.to_string(),
    }
}

fn is_weekend(d: NaiveDate) -> bool {
    matches!(d.weekday(), Weekday::Sat | Weekday::Sun)
}

/// How many days of the [`WINDOW_DAYS`] ending on `today` the schedule would run on.
pub fn expected_days(today: NaiveDate, weekdays: bool) -> usize {
    (0..WINDOW_DAYS).filter(|i| !weekdays || !is_weekend(today - Duration::days(*i))).count()
}

/// Runs a month a schedule makes (weekdays: about 21.7, every day: about 30.4).
pub fn runs_per_month(weekdays: bool) -> f64 {
    if weekdays { MONTH_DAYS * 5.0 / 7.0 } else { MONTH_DAYS }
}

type Local<'a> = (u32, NaiveDate, &'a Start);

fn distinct_days(of: &[&Local<'_>]) -> usize {
    of.iter().map(|(_, d, _)| *d).collect::<BTreeSet<_>>().len()
}

/// Judge the owner's manual starts (any order) of one automation. `local` maps
/// a time to the owner's local date and time, as existing schedules read it.
/// The starts must fall in a window of [`SIMILAR_MINUTES`], on at least
/// [`MIN_DAYS`] different days and on more than half of the days the schedule
/// would run on in the last [`WINDOW_DAYS`]. A stray weekend start is
/// ignored: only [`MIN_WEEKEND_DAYS`] weekend days make the schedule daily.
pub fn judge(starts: &[Start], now: DateTime<Utc>, local: impl Fn(DateTime<Utc>) -> NaiveDateTime) -> Option<Routine> {
    let since = now - Duration::days(WINDOW_DAYS);
    let mut mine: Vec<Local<'_>> = starts
        .iter()
        .filter(|s| s.at >= since && s.at <= now)
        .map(|s| {
            let t = local(s.at);
            (t.hour() * 60 + t.minute(), t.date(), s)
        })
        .collect();
    mine.sort_by_key(|(m, d, s)| (*m, *d, s.at));
    // The window that begins at a start and holds the most different days (the earliest on a tie).
    let mut best: Option<(usize, u32, Vec<&Local<'_>>)> = None;
    for (from, _, _) in &mine {
        let inside: Vec<&Local<'_>> = mine.iter().filter(|(m, _, _)| m >= from && *m <= from + SIMILAR_MINUTES).collect();
        let n = distinct_days(&inside);
        if best.as_ref().is_none_or(|(bn, _, _)| n > *bn) {
            best = Some((n, *from, inside));
        }
    }
    let (_, first, inside) = best?;
    let weekend: BTreeSet<_> = inside.iter().filter(|(_, d, _)| is_weekend(*d)).map(|(_, d, _)| *d).collect();
    let weekdays = weekend.len() < MIN_WEEKEND_DAYS;
    let kept: Vec<&Local<'_>> = inside.into_iter().filter(|(_, d, _)| !weekdays || !is_weekend(*d)).collect();
    let days = distinct_days(&kept);
    if days < MIN_DAYS || days * 2 <= expected_days(local(now).date(), weekdays) {
        return None;
    }
    let minute = first / ROUND_MINUTES * ROUND_MINUTES;
    let cron = format!("{} {} * * {}", minute % 60, minute / 60, if weekdays { "1-5" } else { "*" });
    // The newest start on each day, newest first.
    let mut per_day: BTreeMap<NaiveDate, &Start> = BTreeMap::new();
    for (_, d, s) in &kept {
        if per_day.get(d).is_none_or(|x| x.at < s.at) {
            per_day.insert(*d, s);
        }
    }
    let mut runs: Vec<&Start> = per_day.into_values().collect();
    runs.sort_by_key(|s| std::cmp::Reverse(s.at));
    Some(Routine {
        cron,
        weekdays,
        runs: runs.iter().take(crate::tune::MAX_EVIDENCE).map(|s| s.run_id.clone()).collect(),
        days: u32::try_from(days).unwrap_or(u32::MAX),
    })
}

/// What a schedule would cost a month: the average cost of recent runs times
/// the runs a month. `None` unless some recent run reported a cost.
pub fn monthly_cost(costs: &[f64], weekdays: bool) -> Option<f64> {
    if costs.is_empty() {
        return None;
    }
    let avg = costs.iter().sum::<f64>() / costs.len() as f64;
    Some((avg * runs_per_month(weekdays) * 100.0).round() / 100.0)
}

/// The automation that nearly always finished just before the starts: its id and
/// how many of `total` starts it did. `before[i]` holds the automations that
/// finished just before start `i` (see [`CHAIN_MINUTES`]).
pub fn chained(before: &[Vec<String>], total: usize) -> Option<(String, usize)> {
    let mut counts: BTreeMap<&String, usize> = BTreeMap::new();
    for ids in before {
        for id in ids.iter().collect::<BTreeSet<_>>() {
            *counts.entry(id).or_default() += 1;
        }
    }
    let (id, n) = counts.into_iter().max_by_key(|(_, n)| *n)?;
    (total > 0 && n * 100 >= total * CHAIN_PERCENT).then(|| (id.clone(), n))
}

/// What the card shows beyond the suggestion itself.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Facts {
    /// Runs a month the schedule would make.
    pub per_month: f64,
    /// The estimate per month, when recent runs reported a cost.
    pub cost_usd: Option<f64>,
    /// The tightest monthly cap that applies (the automation's, the home's).
    pub cap_usd: Option<f64>,
    /// "You usually start this right after …" (information only).
    pub after: Option<After>,
}

/// The automation the owner usually starts this one right after.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct After {
    pub automation_id: String,
    pub name: String,
    pub starts: usize,
    pub of: usize,
}

#[cfg(test)]
mod tests;
