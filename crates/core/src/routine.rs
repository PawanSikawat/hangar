//! Routines become schedules (#77): the pure rules for noticing that the
//! owner starts one automation by hand at about the same time on most days,
//! and for the schedule that would take it over.
//!
//! No model is involved. The evidence is the owner's own manual starts (the
//! engine decides which starts those are, `hangar_engine::routine`); this
//! module only reads their times. The schedule written is a fixed shape
//! (`trigger: { type: schedule, cron: "…", catch_up: skip }`) so a change and
//! its Undo are exact.
//!
//! The bar is "most days": the starts must fall on more than half of the
//! days the schedule would run on in the last [`WINDOW_DAYS`] days. [`MIN_DAYS`]
//! is only a floor under that.

use chrono::{DateTime, Datelike as _, Duration, NaiveDate, NaiveDateTime, Timelike as _, Utc};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// The facet this suggestion is for.
pub const FACET: &str = "trigger.routine";
/// Different days of manual starts needed (a floor: the real bar is "more than half of the days it would run on").
pub const MIN_DAYS: usize = 5;
/// The window those starts are looked for in: this many local dates, ending today.
pub const WINDOW_DAYS: i64 = 21;
/// Starts count as "at a similar time" when they fall within this many minutes.
pub const SIMILAR_MINUTES: u32 = 60;
/// The schedule's time is rounded down to this many minutes (09:07 becomes 09:00).
pub const ROUND_MINUTES: u32 = 15;
/// A weekday is part of the schedule when starts show on it in at least this many of the weeks of the window.
pub const MIN_WEEKS: usize = 2;
/// Of these starts, the share that must follow one other automation for it to be pointed out (percent).
pub const CHAIN_PERCENT: usize = 80;
/// An automation's run counts as "just before" a start when it finished this many minutes earlier at most.
pub const CHAIN_MINUTES: i64 = 10;
/// Weeks in a month, on average, for a monthly estimate.
pub const WEEKS_PER_MONTH: f64 = 4.35;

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
    /// The weekdays it runs on (1 Monday … 7 Sunday).
    pub dow: BTreeSet<u32>,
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

/// The weekday field of a cron Hangar writes (`*`, numbers, ranges and lists; 0 and 7 are Sunday), as weekdays 1 to 7.
pub fn dow_set(field: &str) -> Option<BTreeSet<u32>> {
    if field == "*" {
        return Some((1..=7).collect());
    }
    let mut out = BTreeSet::new();
    for part in field.split(',') {
        let day = |d: &str| d.parse::<u32>().ok().filter(|n| *n <= 7).map(|n| if n == 0 { 7 } else { n });
        match part.split_once('-') {
            Some((a, b)) => out.extend(day(a)?..=day(b)?),
            None => {
                out.insert(day(part)?);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// A weekday set as a cron field: `*`, or numbers where three or more in a row are a range (`1-5`, `1,3,5`).
pub fn dow_field(set: &BTreeSet<u32>) -> String {
    if set.len() == 7 {
        return "*".into();
    }
    let days: Vec<u32> = set.iter().copied().collect();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < days.len() {
        let mut j = i;
        while j + 1 < days.len() && days[j + 1] == days[j] + 1 {
            j += 1;
        }
        if j - i >= 2 {
            parts.push(format!("{}-{}", days[i], days[j]));
        } else {
            parts.extend(days[i..=j].iter().map(u32::to_string));
        }
        i = j + 1;
    }
    parts.join(",")
}

fn day_name(d: u32) -> &'static str {
    ["Mondays", "Tuesdays", "Wednesdays", "Thursdays", "Fridays", "Saturdays", "Sundays"][(d as usize - 1) % 7]
}

/// `weekdays at 09:00`, `every day at 09:15`, `Mondays, Wednesdays and Fridays at 09:00`, or the cron itself for a
/// shape Hangar did not write.
pub fn words(cron: &str) -> String {
    let f: Vec<&str> = cron.split_whitespace().collect();
    let [min, hour, "*", "*", dow] = f.as_slice() else { return cron.to_string() };
    let (Ok(m), Ok(h), Some(set)) = (min.parse::<u32>(), hour.parse::<u32>(), dow_set(dow)) else { return cron.to_string() };
    let at = format!("{h:02}:{m:02}");
    let on = if set.len() == 7 {
        "every day".to_string()
    } else if set == (1..=5).collect() {
        "weekdays".to_string()
    } else if set == (6..=7).collect() {
        "weekends".to_string()
    } else {
        let names: Vec<&str> = set.iter().map(|d| day_name(*d)).collect();
        match names.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => names.join(""),
        }
    };
    format!("{on} at {at}")
}

/// How many of the [`WINDOW_DAYS`] dates ending on `today` fall on one of `set`'s weekdays.
pub fn expected_days(today: NaiveDate, set: &BTreeSet<u32>) -> usize {
    (0..WINDOW_DAYS).filter(|i| set.contains(&(today - Duration::days(*i)).weekday().number_from_monday())).count()
}

/// Runs a month for a schedule on `days` weekdays.
pub fn runs_per_month(days: usize) -> f64 {
    days as f64 * WEEKS_PER_MONTH
}

type Local<'a> = (u32, NaiveDate, &'a Start);

fn distinct_days(of: &[&Local<'_>]) -> usize {
    of.iter().map(|(_, d, _)| *d).collect::<BTreeSet<_>>().len()
}

/// The weekdays that starts show on in at least [`MIN_WEEKS`] different weeks of the window.
fn weekdays_shown(inside: &[&Local<'_>]) -> BTreeSet<u32> {
    let mut dates: BTreeMap<u32, BTreeSet<NaiveDate>> = BTreeMap::new();
    for (_, d, _) in inside {
        dates.entry(d.weekday().number_from_monday()).or_default().insert(*d);
    }
    dates.into_iter().filter(|(_, d)| d.len() >= MIN_WEEKS).map(|(w, _)| w).collect()
}

/// Judge the owner's manual starts (any order) of one automation. `local` maps
/// a time to the owner's local date and time, as existing schedules read it.
///
/// The window is the [`WINDOW_DAYS`] local dates ending today, and the same
/// dates are the denominator. The starts must fall in a window of
/// [`SIMILAR_MINUTES`]; the schedule's weekdays are those that show in at
/// least [`MIN_WEEKS`] weeks (so Monday, Wednesday and Friday give `1,3,5`, and
/// one stray weekend start is no part of it); and the kept starts must be on at
/// least [`MIN_DAYS`] different days and on more than half of the days the
/// schedule would run on. The time is the earliest kept start, rounded down.
pub fn judge(starts: &[Start], now: DateTime<Utc>, local: impl Fn(DateTime<Utc>) -> NaiveDateTime) -> Option<Routine> {
    let today = local(now).date();
    let first_day = today - Duration::days(WINDOW_DAYS - 1);
    let mut mine: Vec<Local<'_>> = starts
        .iter()
        .filter(|s| s.at <= now)
        .map(|s| {
            let t = local(s.at);
            (t.hour() * 60 + t.minute(), t.date(), s)
        })
        .filter(|(_, d, _)| *d >= first_day && *d <= today)
        .collect();
    mine.sort_by_key(|(m, d, s)| (*m, *d, s.at));
    // For each window that begins at a start: its weekdays, then the starts that fit them. The window with the most
    // different days of kept starts wins (the earliest on a tie).
    let mut best: Option<(usize, BTreeSet<u32>, Vec<&Local<'_>>)> = None;
    for (from, _, _) in &mine {
        let inside: Vec<&Local<'_>> = mine.iter().filter(|(m, _, _)| m >= from && *m <= from + SIMILAR_MINUTES).collect();
        let set = weekdays_shown(&inside);
        let kept: Vec<&Local<'_>> = inside.into_iter().filter(|(_, d, _)| set.contains(&d.weekday().number_from_monday())).collect();
        let n = distinct_days(&kept);
        if best.as_ref().is_none_or(|(bn, _, _)| n > *bn) {
            best = Some((n, set, kept));
        }
    }
    let (days, set, kept) = best?;
    if set.is_empty() || days < MIN_DAYS || days * 2 <= expected_days(today, &set) {
        return None;
    }
    let minute = kept.iter().map(|(m, _, _)| *m).min()? / ROUND_MINUTES * ROUND_MINUTES;
    let cron = format!("{} {} * * {}", minute % 60, minute / 60, dow_field(&set));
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
        dow: set,
        runs: runs.iter().take(crate::tune::MAX_EVIDENCE).map(|s| s.run_id.clone()).collect(),
        days: u32::try_from(days).unwrap_or(u32::MAX),
    })
}

/// What a schedule would cost a month: the average cost of recent runs times
/// the runs a month. `None` unless some recent run reported a cost.
pub fn monthly_cost(costs: &[f64], days_a_week: usize) -> Option<f64> {
    if costs.is_empty() {
        return None;
    }
    let avg = costs.iter().sum::<f64>() / costs.len() as f64;
    Some((avg * runs_per_month(days_a_week) * 100.0).round() / 100.0)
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

/// Whether an automation that finished `finishes` runs in the span of `starts` starts can be said to come "just
/// before" them: one that finishes all the time (a poller every few minutes) is before every start by chance, so
/// only an automation that is started by hand or by events, or whose own finishes are rare next to the starts (at
/// most twice as many), counts.
pub fn plausible_predecessor(finishes: usize, starts: usize, by_clock: bool) -> bool {
    !by_clock || finishes <= 2 * starts
}

/// What the card shows beyond the suggestion itself.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Facts {
    /// Runs a month the schedule would make.
    pub per_month: f64,
    /// The estimate per month, when recent runs reported a cost.
    pub cost_usd: Option<f64>,
    /// The tightest monthly cap that applies, and the file it is in (`automation.yaml` or `hangar.yaml`).
    pub cap_usd: Option<f64>,
    pub cap_in: Option<String>,
    /// The next time the schedule would run.
    pub next_run: Option<DateTime<Utc>>,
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
