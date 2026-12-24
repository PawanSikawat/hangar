//! The weekly recap (#79): the pure rules for what a week is, which figures it holds, which one change to
//! suggest, and the words that leave the machine.
//!
//! No model is involved, and nothing here is an estimate. Every figure is a count or a sum of Hangar's own
//! records (`hangar_engine::recap` reads them); the owner's time is a sum of the time the app was in use, from the
//! friction log, and is left out when the log is off.
//!
//! - **A week** is seven local calendar days, counted in dates and then turned into instants, so a daylight-saving
//!   change makes a week 167 or 169 hours long and moves no day. The recap covers the seven days that end at the
//!   start of the owner's picked weekday (the days before it), and "last week" is the seven days before those.
//! - **The one next step** is the open suggestion with the largest *measured* effect: the owner's decisions it
//!   would have taken away (drafts approved unchanged that an autopilot or a delayed send would have sent), then
//!   the runs it would have taken away (empty runs a slower schedule would not make). A suggestion with no such
//!   count is never picked; a lower connector level is not ranked at all (it does not make the owner do less).
//! - **What leaves the machine** is [`text`]: four counts, one fixed sentence and a link. Never a title, a name, a
//!   draft, or the owner's own time.

use chrono::{DateTime, Datelike as _, Duration, NaiveDate, NaiveDateTime, NaiveTime, Utc, Weekday};
use serde::{Deserialize, Serialize};

use crate::friction::{Event, SITTING_GAP_SECS};

/// The page the recap's card is on, and the link a channel message carries.
pub const LINK: &str = "today";
/// The target a recap goes to besides the channels: this computer's notification.
pub const MAC: &str = "macos";
/// Pending suggestions of these kinds can be the one next step: each has a measured count (see [`Measure`]).
pub const RANKED: [&str; 3] = ["autopilot.", "send_after.", "trigger.schedule"];
/// The title of this Mac's notification.
pub const MAC_TITLE: &str = "Hangar: your weekly recap";
/// A failed post is tried again at most this many times a week.
pub const MAX_TRIES: u32 = 8;

/// The owner's choice, kept in the alert settings: off until a day is picked.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Settings {
    /// The weekday the recap is made on (`monday` … `sunday`); none: no recap at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<String>,
    /// Where it is also sent: `macos` or a channel kind that is set up; none: the Today card only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
}

impl Settings {
    /// Nothing picked: the default, and what an old settings file reads as.
    pub fn is_off(&self) -> bool {
        self.day.is_none() && self.channel.is_none()
    }

    /// The picked weekday, when it is one.
    pub fn weekday(&self) -> Option<Weekday> {
        self.day.as_deref().and_then(parse_day)
    }
}

/// The weekdays as written in settings, Monday first.
pub const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

/// A weekday as settings write it.
pub fn parse_day(s: &str) -> Option<Weekday> {
    DAYS.iter().position(|d| *d == s).map(|i| Weekday::try_from(i as u8).unwrap_or(Weekday::Mon))
}

/// A weekday as settings write it.
pub fn day_name(w: Weekday) -> &'static str {
    DAYS[w.num_days_from_monday() as usize]
}

/// One week: seven local dates, as the instants they start and end at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Span {
    pub from: DateTime<Utc>,
    /// Exclusive: the start of the day after the last one.
    pub to: DateTime<Utc>,
    /// The first and the last local date.
    pub first_day: NaiveDate,
    pub last_day: NaiveDate,
}

/// The recap's week and the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Weeks {
    pub this: Span,
    pub last: Span,
}

impl Weeks {
    /// The date the recap's week ended on (the picked weekday): its identity, so it is made once per week.
    pub fn ends_on(&self) -> NaiveDate {
        self.this.last_day + Duration::days(1)
    }

    pub fn key(&self) -> String {
        self.ends_on().to_string()
    }
}

/// The weeks as of local date `today` for a recap on `day`: this week ends at the start of the latest `day` that is
/// today or before it. `at` turns a local date and time into an instant (a midnight that does not exist in the
/// owner's zone is the caller's to resolve, as schedules do).
pub fn weeks(today: NaiveDate, day: Weekday, at: impl Fn(NaiveDateTime) -> DateTime<Utc>) -> Weeks {
    let back = (today.weekday().num_days_from_monday() + 7 - day.num_days_from_monday()) % 7;
    let end = today - Duration::days(i64::from(back));
    let midnight = |d: NaiveDate| at(d.and_time(NaiveTime::MIN));
    let span = |start: NaiveDate| {
        let stop = start + Duration::days(7);
        Span { from: midnight(start), to: midnight(stop), first_day: start, last_day: stop - Duration::days(1) }
    };
    Weeks { this: span(end - Duration::days(7)), last: span(end - Duration::days(14)) }
}

/// When a recap is sent: the local time, on the day its week ended (the digest's time, or its default).
pub fn send_at(weeks: &Weeks, time: NaiveTime) -> NaiveDateTime {
    weeks.ends_on().and_time(time)
}

/// Whether a recap whose week ended on `weeks.ends_on()` may still be sent for the first time at `now` (local): on that
/// day only. A week that was not sent by the end of its day is left: Hangar being restarted, or a channel set up
/// again, days later never sends an old week (what quiet hours or away mode held is kept by its own row).
pub fn in_grace(weeks: &Weeks, now: NaiveDateTime) -> bool {
    now.date() == weeks.ends_on()
}

/// What Hangar did in one week, and what it asked of the owner.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Figures {
    /// Real runs started (evals are left out), whatever their end.
    pub runs: u32,
    /// Drafts the owner decided that went out.
    pub sent_by_you: u32,
    /// Drafts that went out on their own: an autopilot's, or a delayed send nobody stopped.
    pub sent_on_own: u32,
    pub closed: u32,
    /// What the AI-tool calls cost, from the ledger: none when no call reported a cost.
    pub spend_usd: Option<f64>,
    /// The owner's time in the app, in seconds, from the friction log; none when it was not recorded.
    pub owner_secs: Option<u64>,
}

/// The four counts a channel is told.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub runs: u32,
    pub sent_by_you: u32,
    pub sent_on_own: u32,
    pub closed: u32,
}

impl Figures {
    pub fn counts(&self) -> Counts {
        Counts { runs: self.runs, sent_by_you: self.sent_by_you, sent_on_own: self.sent_on_own, closed: self.closed }
    }

    /// Nothing at all happened: a week an automation never ran in.
    pub fn is_empty(&self) -> bool {
        self.counts() == Counts::default()
    }
}

/// The owner's time in the app between `from` and `to`: the app's own events (what the page posts, never the
/// engine's), in one timeline across tabs, split where the gap passes [`SITTING_GAP_SECS`]; each sitting counts from
/// its first event to its last. A single event is no time.
pub fn owner_secs(events: &[Event], from: DateTime<Utc>, to: DateTime<Utc>) -> u64 {
    sitting_secs(events.iter().filter(|e| e.kind.from_page() && e.at >= from && e.at < to).map(|e| e.at).collect())
}

/// The kinds of friction event the page posts: the only ones that are the owner's time.
pub fn page_kinds() -> Vec<crate::friction::Kind> {
    crate::friction::Kind::ALL.iter().copied().filter(|k| k.from_page()).collect()
}

/// The sittings in `times` (any order): one timeline, split where the gap passes [`SITTING_GAP_SECS`], each counted
/// from its first time to its last.
pub fn sitting_secs(mut times: Vec<DateTime<Utc>>) -> u64 {
    times.sort();
    let mut total = 0;
    let mut sitting: Option<(DateTime<Utc>, DateTime<Utc>)> = None;
    for t in times {
        sitting = match sitting {
            Some((s, last)) if (t - last).num_seconds() <= SITTING_GAP_SECS => Some((s, t)),
            Some((s, last)) => {
                total += (last - s).num_seconds().max(0) as u64;
                Some((t, t))
            }
            None => Some((t, t)),
        };
    }
    if let Some((s, last)) = sitting {
        total += (last - s).num_seconds().max(0) as u64;
    }
    total
}

/// What a suggestion's own record counts, in one unit. Never an estimate of time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    /// Drafts the owner approved unchanged that it would have sent without them.
    Decisions(u32),
    /// Empty runs it would not have made.
    Runs(u32),
}

impl Measure {
    /// The order: decisions before runs, then the larger count. A decision is the owner's attention; a run is
    /// only the machine's.
    fn rank(self) -> (u32, u32) {
        match self {
            Measure::Decisions(n) => (n, 0),
            Measure::Runs(n) => (0, n),
        }
    }

    pub fn count(self) -> u32 {
        match self {
            Measure::Decisions(n) | Measure::Runs(n) => n,
        }
    }
}

/// An open suggestion, as the ranking sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub facet: String,
    pub measure: Option<Measure>,
    pub created_at: DateTime<Utc>,
}

/// The suggestion with the largest measured effect, or none when no suggestion has one. Ties go to the one made
/// first (the owner has had it longest), then to the id, so the answer never depends on the order of the list.
pub fn pick(candidates: &[Candidate]) -> Option<&Candidate> {
    candidates.iter().filter(|c| c.measure.is_some_and(|m| m.count() > 0) && RANKED.iter().any(|f| c.facet.starts_with(f))).min_by(
        |a, b| {
            let (ra, rb) = (a.measure.map(Measure::rank), b.measure.map(Measure::rank));
            rb.cmp(&ra).then(a.created_at.cmp(&b.created_at)).then_with(|| a.id.cmp(&b.id))
        },
    )
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The owner's time in words: under a minute, else to the nearest minute, as minutes or hours and minutes.
pub fn duration_words(secs: u64) -> String {
    if secs < 60 {
        return "under a minute".into();
    }
    let m = u32::try_from((secs / 60 + u64::from(secs % 60 >= 30)).min(u64::from(u32::MAX))).unwrap_or(u32::MAX);
    match (m / 60, m % 60) {
        (0, 0) => "under a minute".into(),
        (0, m) => plural(m, "minute", "minutes"),
        (h, 0) => plural(h, "hour", "hours"),
        (h, m) => format!("{} {}", plural(h, "hour", "hours"), plural(m, "minute", "minutes")),
    }
}

/// The message a channel gets: four counts, one fixed sentence about a waiting change when there is one, and a link
/// into the app. Written from numbers only, so nothing a run, a draft or a definition says can be in it.
pub fn text(c: &Counts, change_waits: bool, base: &str) -> String {
    let step = if change_waits { " A change that could need you less is suggested." } else { "" };
    format!(
        "Hangar's weekly recap: {}, {} sent by you, {} sent on their own, {} closed.{step} Open: {}/#/{LINK}",
        plural(c.runs, "run", "runs"),
        plural(c.sent_by_you, "draft", "drafts"),
        plural(c.sent_on_own, "draft", "drafts"),
        plural(c.closed, "case", "cases"),
        base.trim_end_matches('/'),
    )
}

#[cfg(test)]
mod tests;
