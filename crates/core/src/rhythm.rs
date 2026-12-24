//! Notification timing from your habits (#76): the pure rules for suggesting
//! the digest's time and quiet hours from when the owner actually decides.
//!
//! No model is involved, and the evidence is only the owner's own times from
//! the friction log (`hangar_engine::rhythm` reads it; this module only reads
//! times):
//!
//! - **The digest** goes where the owner first decides something on most days:
//!   the first decision of each local day, the 25th percentile of those times
//!   rounded down to [`STEP_MINUTES`], when [`DIGEST_SHARE`] percent of the days
//!   fall within [`DIGEST_SPAN`] minutes after it and it differs from the
//!   current time by at least [`DIGEST_SHIFT`] minutes.
//! - **Quiet hours** are the longest run of half-hours in which the owner did
//!   nothing on almost every day (at most [`SLOT_PERCENT`] percent of them), 4 to
//!   12 hours long, on the weekdays a window starts on where it held every time
//!   it was seen (at least [`WEEKDAY_NIGHTS`] times), and only for a target that
//!   had notifications arrive in it. The notifications only say there is
//!   something to hold; they are never evidence of the owner's habit.
//!
//! Times are read on the owner's wall clock (a closure maps an instant to the
//! local date and time, as schedules read them), so a daylight-saving change
//! shifts nothing and a window across midnight is one window that belongs to
//! the day it starts on. A suggestion never changes how a critical alert goes:
//! the window it writes lets critical alerts through.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Datelike as _, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike as _, Utc};
use serde::Serialize;

use crate::alerts::Quiet;

/// The digest facet.
pub const DIGEST_FACET: &str = "alerts.digest";
/// The quiet hours family; a target's is `alerts.quiet.<target>` (`macos`, `slack`, …).
pub const QUIET_FACET: &str = "alerts.quiet";
/// The "automation" a home-wide suggestion belongs to: it is no automation's.
pub const HOME: &str = "home:alerts";
/// The element a skip offer and the history use for it.
pub const ELEMENT: &str = HOME;
/// The file all of it is kept in.
pub const FILE: &str = "state/alerts.json";

/// The local dates, ending today, that evidence is looked for in.
pub const WINDOW_DAYS: i64 = 28;
/// Different days with a decision, before a digest time is suggested.
pub const DIGEST_MIN_DAYS: usize = 8;
/// Of those days, the share whose first decision falls within [`DIGEST_SPAN`] of the time suggested (percent).
pub const DIGEST_SHARE: usize = 70;
/// …this many minutes after it.
pub const DIGEST_SPAN: u32 = 120;
/// A digest time is rounded down to this many minutes.
pub const STEP_MINUTES: u32 = 30;
/// The suggestion must differ from the current time by at least this many minutes.
pub const DIGEST_SHIFT: u32 = 60;
/// Complete days observed before quiet hours are suggested.
pub const QUIET_MIN_DAYS: usize = 14;
/// Actions of the owner's, and days with one, before quiet hours are suggested.
pub const QUIET_MIN_ACTIONS: usize = 30;
pub const QUIET_MIN_ACTIVE_DAYS: usize = 10;
/// A half-hour is quiet when the owner acted in it on at most this share of the days (percent).
pub const SLOT_PERCENT: usize = 10;
/// The shortest and longest window, in hours.
pub const QUIET_MIN_HOURS: u32 = 4;
pub const QUIET_MAX_HOURS: u32 = 12;
/// A weekday is part of the window when it was seen at least this many times and was quiet every time.
pub const WEEKDAY_NIGHTS: usize = 3;
/// Weekdays a window must hold on, at least.
pub const QUIET_MIN_WEEKDAYS: usize = 5;
/// Notifications, on this many days, that arrived in the window for a target before it is offered one.
pub const NOTIFIED_MIN: usize = 5;
pub const NOTIFIED_MIN_DAYS: usize = 3;

const SLOT: u32 = 30;
const SLOTS: usize = (24 * 60 / SLOT) as usize;

/// What the owner's times show for a digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestPick {
    /// The digest time.
    pub at: NaiveTime,
    /// Days with a decision, and the ones whose first decision fell within the span after `at`.
    pub days: usize,
    pub fit: usize,
}

/// What the owner's times show for quiet hours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuietPick {
    /// The window, written the way the owner would write it (critical alerts break through).
    pub quiet: Quiet,
    /// Nights it was seen to hold on.
    pub nights: usize,
}

/// How much evidence there is, for the page that says why nothing is suggested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Have {
    /// Days in the window with a decision, and with any action of the owner's.
    pub decision_days: usize,
    pub action_days: usize,
    pub actions: usize,
    /// Complete days seen so far (from the first action to yesterday).
    pub days_seen: usize,
}

fn minutes(t: NaiveTime) -> u32 {
    t.hour() * 60 + t.minute()
}

/// `HH:MM` of a minute of the day.
pub fn clock(m: u32) -> String {
    format!("{:02}:{:02}", (m / 60) % 24, m % 60)
}

fn parse(s: &str) -> Option<u32> {
    (s.len() == 5).then(|| NaiveTime::parse_from_str(s, "%H:%M").ok()).flatten().map(minutes)
}

type Local<'a> = &'a dyn Fn(DateTime<Utc>) -> NaiveDateTime;

fn in_window(times: &[DateTime<Utc>], today: NaiveDate, local: Local<'_>) -> Vec<NaiveDateTime> {
    let first = today - Duration::days(WINDOW_DAYS - 1);
    let mut out: Vec<NaiveDateTime> = times.iter().map(|t| local(*t)).filter(|t| t.date() >= first && t.date() <= today).collect();
    out.sort();
    out
}

/// How much evidence there is.
pub fn have(decisions: &[DateTime<Utc>], actions: &[DateTime<Utc>], today: NaiveDate, local: Local<'_>) -> Have {
    let (d, a) = (in_window(decisions, today, local), in_window(actions, today, local));
    let days = |v: &[NaiveDateTime]| v.iter().map(|t| t.date()).collect::<BTreeSet<_>>().len();
    Have {
        decision_days: days(&d),
        action_days: days(&a),
        actions: a.len(),
        days_seen: a.first().map_or(0, |t| usize::try_from((today - t.date()).num_days()).unwrap_or(0)),
    }
}

/// The digest time the owner's first decisions of each day suggest, when it differs from `current`.
/// `decisions` are the owner's own decisions (any order).
pub fn judge_digest(decisions: &[DateTime<Utc>], today: NaiveDate, current: NaiveTime, local: Local<'_>) -> Option<DigestPick> {
    let mut first: BTreeMap<NaiveDate, u32> = BTreeMap::new();
    for t in in_window(decisions, today, local) {
        let m = t.hour() * 60 + t.minute();
        first.entry(t.date()).and_modify(|f| *f = (*f).min(m)).or_insert(m);
    }
    if first.len() < DIGEST_MIN_DAYS {
        return None;
    }
    let mut times: Vec<u32> = first.into_values().collect();
    times.sort_unstable();
    let at = times[times.len() / 4] / STEP_MINUTES * STEP_MINUTES;
    let fit = times.iter().filter(|m| (at..=at + DIGEST_SPAN).contains(m)).count();
    if fit * 100 < DIGEST_SHARE * times.len() || at.abs_diff(minutes(current)) < DIGEST_SHIFT {
        return None;
    }
    Some(DigestPick { at: NaiveTime::from_hms_opt(at / 60, at % 60, 0)?, days: times.len(), fit })
}

/// The longest circular run of quiet half-hours: `(start slot, length)`.
fn longest_run(quiet: &[bool; SLOTS]) -> Option<(usize, usize)> {
    if quiet.iter().all(|q| *q) {
        return None;
    }
    let mut best: Option<(usize, usize)> = None;
    for start in 0..SLOTS {
        // A run begins at a quiet half-hour that follows a busy one.
        if !quiet[start] || quiet[(start + SLOTS - 1) % SLOTS] {
            continue;
        }
        let len = (0..SLOTS).take_while(|i| quiet[(start + i) % SLOTS]).count();
        if best.is_none_or(|(_, l)| len > l) {
            best = Some((start, len));
        }
    }
    best
}

/// The quiet hours the owner's actions suggest, for a target that `notes` (the times notifications arrived for it)
/// reached. `actions` are the owner's own (any order).
pub fn judge_quiet(actions: &[DateTime<Utc>], notes: &[DateTime<Utc>], today: NaiveDate, local: Local<'_>) -> Option<QuietPick> {
    let acts = in_window(actions, today, local);
    let first_day = acts.first()?.date();
    let active_days = acts.iter().map(|t| t.date()).collect::<BTreeSet<_>>().len();
    // Complete days only: today is still going.
    let seen = usize::try_from((today - first_day).num_days()).unwrap_or(0);
    if acts.len() < QUIET_MIN_ACTIONS || active_days < QUIET_MIN_ACTIVE_DAYS || seen < QUIET_MIN_DAYS {
        return None;
    }
    let mut used = vec![BTreeSet::new(); SLOTS];
    for t in acts.iter().filter(|t| t.date() < today) {
        used[((t.hour() * 60 + t.minute()) / SLOT) as usize].insert(t.date());
    }
    let mut quiet = [false; SLOTS];
    for (q, u) in quiet.iter_mut().zip(&used) {
        *q = u.len() * 100 <= SLOT_PERCENT * seen;
    }
    let (s0, len) = longest_run(&quiet)?;
    let slots_per_hour = (60 / SLOT) as usize;
    let (shortest, longest) = (QUIET_MIN_HOURS as usize * slots_per_hour, QUIET_MAX_HOURS as usize * slots_per_hour);
    if len < shortest {
        return None;
    }
    // A longer quiet run is not one window: the best part is the longest that is allowed, the one that ends where the
    // owner usually starts to act, so it is over when they are back.
    let (s0, len) = if len > longest { ((s0 + len - longest) % SLOTS, longest) } else { (s0, len) };
    let start = s0 as u32 * SLOT;
    let end = (start + len as u32 * SLOT) % (24 * 60);
    let crosses = end <= start;
    let window = |day: NaiveDate| {
        let from = day.and_hms_opt(start / 60, start % 60, 0)?;
        let to = (if crosses { day + Duration::days(1) } else { day }).and_hms_opt(end / 60, end % 60, 0)?;
        Some((from, to))
    };
    // Each start date whose whole window is over, by weekday: how many were seen, and how many held an action.
    let last = today - Duration::days(if crosses { 2 } else { 1 });
    let mut by_day: BTreeMap<u32, (usize, usize)> = BTreeMap::new();
    let mut day = first_day;
    while day <= last {
        let (from, to) = window(day)?;
        let busy = acts.iter().any(|t| *t >= from && *t < to);
        let e = by_day.entry(day.weekday().num_days_from_monday()).or_default();
        e.0 += 1;
        e.1 += usize::from(busy);
        day += Duration::days(1);
    }
    let days: Vec<u8> =
        by_day.iter().filter(|(_, (n, busy))| *n >= WEEKDAY_NIGHTS && *busy == 0).filter_map(|(d, _)| u8::try_from(*d).ok()).collect();
    if days.len() < QUIET_MIN_WEEKDAYS {
        return None;
    }
    let nights: usize = by_day.iter().filter(|(d, _)| days.contains(&u8::try_from(**d).unwrap_or(u8::MAX))).map(|(_, (n, _))| *n).sum();
    let pick = QuietPick { quiet: Quiet { days, start: clock(start), end: clock(end), critical_through: true }, nights };
    // Notifications that reached the target in the window: something for quiet hours to hold.
    let (notified, notified_days) = notified_in(&pick, notes, today, local);
    (notified >= NOTIFIED_MIN && notified_days >= NOTIFIED_MIN_DAYS).then_some(pick)
}

/// How many of the notifications in `notes` reached the window in `pick` (see [`judge_quiet`]): the count the
/// suggestion shows.
pub fn notified_in(pick: &QuietPick, notes: &[DateTime<Utc>], today: NaiveDate, local: Local<'_>) -> (usize, usize) {
    let (Some(start), Some(end)) = (parse(&pick.quiet.start), parse(&pick.quiet.end)) else { return (0, 0) };
    let crosses = end <= start;
    let mut days = BTreeSet::new();
    let mut n = 0;
    for t in in_window(notes, today, local) {
        let m = t.hour() * 60 + t.minute();
        let inside = if crosses { m >= start || m < end } else { m >= start && m < end };
        let began = if crosses && m < end { t.date() - Duration::days(1) } else { t.date() };
        let wd = u8::try_from(began.weekday().num_days_from_monday()).unwrap_or(u8::MAX);
        if inside && pick.quiet.days.contains(&wd) {
            n += 1;
            days.insert(began);
        }
    }
    (n, days.len())
}

fn day_name(d: u8) -> &'static str {
    ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"][usize::from(d) % 7]
}

/// A quiet window in words: `22:00 to 07:00 every night`, `22:00 to 07:00 on weeknights`, or `off`.
pub fn quiet_words(q: &Quiet) -> String {
    if !q.is_on() {
        return "off".into();
    }
    let (s, e) = (&q.start, &q.end);
    let crosses = parse(e) <= parse(s);
    let set: BTreeSet<u8> = q.days.iter().copied().collect();
    let on = if set.len() == 7 {
        if crosses { "every night".to_string() } else { "every day".to_string() }
    } else if set == (0..5).collect() {
        if crosses { "weeknights".to_string() } else { "weekdays".to_string() }
    } else {
        let names: Vec<&str> = set.iter().map(|d| day_name(*d)).collect();
        let (last, rest) = names.split_last().map_or(("", &[][..]), |(l, r)| (*l, r));
        let list = if rest.is_empty() { last.to_string() } else { format!("{} and {last}", rest.join(", ")) };
        if crosses { format!("nights starting {list}") } else { format!("on {list}") }
    };
    format!("{s} to {e} {on}")
}

/// A stored quiet value (the JSON of a [`Quiet`]) in words.
pub fn value_words(facet: &str, value: &str) -> String {
    if facet.starts_with(QUIET_FACET) {
        serde_json::from_str::<Quiet>(value).map_or_else(|_| value.to_string(), |q| quiet_words(&q))
    } else {
        value.to_string()
    }
}

/// The target a quiet facet is for (`alerts.quiet.slack` is `slack`).
pub fn target_of(facet: &str) -> Option<&str> {
    facet.strip_prefix(QUIET_FACET)?.strip_prefix('.').filter(|t| !t.is_empty())
}

/// Why the digest is suggested, as the card says it.
pub fn digest_reason(p: &DigestPick) -> String {
    let end = p.at.hour() * 60 + p.at.minute() + DIGEST_SPAN;
    format!("on {} of {} days you first decided something between {} and {}", p.fit, p.days, p.at.format("%H:%M"), clock(end))
}

/// Why quiet hours are suggested, as the card says it.
pub fn quiet_reason(p: &QuietPick, notified: usize, target: &str) -> String {
    format!(
        "you did nothing in Hangar between {} and {} on any of the {} nights it was looked at, and {notified} notifications to {target} arrived then",
        p.quiet.start, p.quiet.end, p.nights
    )
}

#[cfg(test)]
mod tests;
