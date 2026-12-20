//! Soft limits for a run's cost and time (#25). A run stops at its hard limit
//! (`executor.max_budget_usd`, `budget.per_run_usd`, `timeout_secs`); past a
//! soft limit it is only marked. When that keeps happening, Health warns and
//! Hangar may suggest a new soft limit, never a hard one. Pure: the engine
//! reads the runs and the files.

use chrono::NaiveDate;
use serde::Serialize;

use crate::yaml::Value;

/// The measured runs looked at: the latest this many.
pub const WINDOW: usize = 10;
/// Runs over the soft limit, and different days among them, for a warning.
pub const MIN_OVER: usize = 3;
pub const MIN_DAYS: usize = 3;
/// A suggested soft limit is at most this times the current one ...
pub const MAX_STEP: f64 = 1.5;
/// ... and below this share of the hard limit: a soft limit at the hard one
/// would warn too late.
pub const HARD_SHARE: f64 = 0.9;
/// The longest a time limit can be written: a sanity bound against overflow,
/// not a policy. `timeout_secs` is held to it too (#40 Z2-F01), and a soft limit
/// below it must load (#40 X3-F03).
pub const MAX_SECS: u64 = 366 * 24 * 3600;
/// The most a cost limit can be written, in cents ($1,000,000), for the same reason.
pub const MAX_CENTS: f64 = 100_000_000.0;

/// Which limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Cost,
    Time,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Cost, Kind::Time];

    /// The key inside `limits:`.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Cost => "cost",
            Kind::Time => "time",
        }
    }

    /// The facet a suggestion for it changes.
    pub fn facet(self) -> &'static str {
        match self {
            Kind::Cost => "limits.cost.soft",
            Kind::Time => "limits.time.soft",
        }
    }

    pub fn of_facet(facet: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.facet() == facet)
    }

    /// Where its hard limit is set, in words.
    pub fn hard_keys(self) -> &'static str {
        match self {
            Kind::Cost => "`executor.max_budget_usd` (or `budget.per_run_usd` in hangar.yaml)",
            Kind::Time => "`timeout_secs`",
        }
    }

    /// A value (cents or seconds) as written in a file and shown.
    pub fn text(self, v: u64) -> String {
        match self {
            Kind::Cost => format!("{}.{:02}", v / 100, v % 100),
            Kind::Time => duration_text(v),
        }
    }

    /// A value in words for the owner: `$1.50`, `20 min`.
    pub fn words(self, v: u64) -> String {
        match self {
            Kind::Cost => format!("${}", self.text(v)),
            Kind::Time => duration_words(v),
        }
    }

    /// A written value (USD, or a duration) in cents or seconds.
    pub fn parse(self, v: &Value) -> Result<u64, String> {
        match self {
            Kind::Cost => parse_usd(v),
            Kind::Time => parse_duration(v),
        }
    }

    /// The step a suggested value is rounded up to: 10 cents, a minute.
    fn step(self) -> u64 {
        match self {
            Kind::Cost => 10,
            Kind::Time => 60,
        }
    }
}

/// A dollar amount above 0, in cents.
pub fn parse_usd(v: &Value) -> Result<u64, String> {
    let n = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_start_matches('$').parse::<f64>().ok(),
        _ => None,
    }
    .ok_or("must be a dollar amount, such as 1.50")?;
    if !n.is_finite() || n <= 0.0 {
        return Err("must be above 0".into());
    }
    let cents = (n * 100.0).round();
    if !(1.0..=MAX_CENTS).contains(&cents) {
        return Err("must be between $0.01 and $1,000,000".into());
    }
    Ok(cents as u64)
}

/// A duration: a whole number of seconds, or `90s`, `20m`, `1h30m`.
pub fn parse_duration(v: &Value) -> Result<u64, String> {
    const HOW: &str = "must be a duration such as 90s, 20m or 1h30m, or a whole number of seconds";
    let secs = match v {
        Value::Number(n) => n.as_u64().ok_or(HOW)?,
        Value::String(s) => {
            let s = s.trim();
            let mut total: u64 = 0;
            let mut num = String::new();
            let mut last = u64::MAX;
            for c in s.chars() {
                if c.is_ascii_digit() {
                    num.push(c);
                    continue;
                }
                let unit = match c {
                    'h' => 3600,
                    'm' => 60,
                    's' => 1,
                    _ => return Err(HOW.into()),
                };
                // Units in order, each once: `1h30m`, never `30m1h`.
                if num.is_empty() || unit >= last {
                    return Err(HOW.into());
                }
                total = num.parse::<u64>().map_err(|_| HOW)?.checked_mul(unit).and_then(|x| total.checked_add(x)).ok_or(HOW)?;
                num.clear();
                last = unit;
            }
            if !num.is_empty() {
                return Err(HOW.into());
            }
            total
        }
        _ => return Err(HOW.into()),
    };
    if secs == 0 {
        return Err("must be above 0".into());
    }
    if secs > MAX_SECS {
        return Err(format!("must be at most {}", duration_words(MAX_SECS)));
    }
    Ok(secs)
}

/// `90s`, `20m`, `1h30m`.
pub fn duration_text(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    let mut out = String::new();
    for (n, u) in [(h, "h"), (m, "m"), (s, "s")] {
        if n > 0 {
            out.push_str(&format!("{n}{u}"));
        }
    }
    if out.is_empty() { "0s".into() } else { out }
}

/// `90 s`, `20 min`, `1 h 30 min`.
pub fn duration_words(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    let parts: Vec<String> =
        [(h, "h"), (m, "min"), (s, "s")].into_iter().filter(|(n, _)| *n > 0).map(|(n, u)| format!("{n} {u}")).collect();
    if parts.is_empty() { "0 s".into() } else { parts.join(" ") }
}

/// One measured run: its cost in cents or its time in seconds, and its day.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measure {
    pub value: u64,
    pub day: NaiveDate,
}

/// The window judged against a soft limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Judgement {
    pub measured: usize,
    pub over: usize,
    /// Different days among the runs over it.
    pub days: usize,
    /// The median and highest of the runs over it.
    pub median_over: Option<u64>,
    pub max_over: Option<u64>,
}

impl Judgement {
    /// Passed again and again: a warning.
    pub fn repeated(&self) -> bool {
        self.over >= MIN_OVER && self.days >= MIN_DAYS
    }
}

/// The newest [`WINDOW`] measures (newest first) against `soft`.
pub fn judge(measures: &[Measure], soft: u64) -> Judgement {
    let window = &measures[..measures.len().min(WINDOW)];
    let mut over: Vec<&Measure> = window.iter().filter(|m| m.value > soft).collect();
    let mut days: Vec<NaiveDate> = over.iter().map(|m| m.day).collect();
    days.sort();
    days.dedup();
    over.sort_by_key(|m| m.value);
    Judgement {
        measured: window.len(),
        over: over.len(),
        days: days.len(),
        median_over: over.get(over.len() / 2).map(|m| m.value),
        max_over: over.last().map(|m| m.value),
    }
}

/// The soft limit to suggest after a repeated warning: the highest of the
/// runs over it, rounded up (so the warning does not come straight back), at
/// most [`MAX_STEP`] times today's and below [`HARD_SHARE`] of the hard
/// limit. `None` when no value fits.
pub fn suggest(kind: Kind, j: &Judgement, soft: u64, hard: Option<u64>) -> Option<u64> {
    if !j.repeated() {
        return None;
    }
    let step = kind.step();
    let to = j.max_over?.div_ceil(step) * step;
    let to = to.min((soft as f64 * MAX_STEP).floor() as u64 / step * step);
    let fits = to > soft && hard.is_none_or(|h| (to as f64) < h as f64 * HARD_SHARE);
    fits.then_some(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Value {
        crate::yaml::from_str(s).expect("yaml")
    }

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, d).expect("date")
    }

    #[test]
    fn values_parse_and_print() {
        assert_eq!(parse_usd(&v("1.5")), Ok(150));
        assert_eq!(parse_usd(&v("2")), Ok(200));
        assert_eq!(parse_usd(&v("'$0.25'")), Ok(25));
        // X3-F03: a ceiling is only a sanity bound; $2000 is a valid soft limit.
        assert_eq!(parse_usd(&v("2000")), Ok(200_000));
        for bad in ["0", "-1", "abc", "[1]", "2000000"] {
            assert!(parse_usd(&v(bad)).is_err(), "{bad}");
        }
        assert_eq!(parse_duration(&v("6h")), Ok(21_600), "above 4 h: a soft limit under a 10 h timeout");
        assert_eq!(parse_duration(&v("1200")), Ok(1200));
        assert_eq!(parse_duration(&v("20m")), Ok(1200));
        assert_eq!(parse_duration(&v("1h30m")), Ok(5400));
        assert_eq!(parse_duration(&v("90s")), Ok(90));
        for bad in ["0m", "0", "1.5", "30m1h", "m", "20x", "1h1h", "9000h", "[1]", "''"] {
            assert!(parse_duration(&v(bad)).is_err(), "{bad}");
        }
        assert_eq!(duration_text(5400), "1h30m");
        assert_eq!(duration_text(90), "1m30s");
        assert_eq!(duration_text(0), "0s");
        assert_eq!(duration_words(5400), "1 h 30 min");
        assert_eq!(duration_words(0), "0 s");
        assert_eq!(Kind::Cost.text(150), "1.50");
        assert_eq!(Kind::Time.text(5400), "1h30m");
        assert_eq!(Kind::Cost.words(205), "$2.05");
        assert_eq!(Kind::Time.words(1200), "20 min");
        assert_eq!(Kind::of_facet("limits.time.soft"), Some(Kind::Time));
        assert_eq!(Kind::of_facet("trigger.schedule"), None);
        assert!(Kind::Time.hard_keys().contains("timeout_secs"));
    }

    #[test]
    fn only_a_soft_limit_passed_on_enough_runs_and_days_warns() {
        let soft = 150;
        let runs = |vals: &[(u64, u32)]| vals.iter().map(|&(value, d)| Measure { value, day: day(d) }).collect::<Vec<_>>();
        let j = judge(&runs(&[(180, 1), (230, 2), (160, 3), (120, 3), (100, 4)]), soft);
        assert_eq!((j.measured, j.over, j.days, j.median_over, j.max_over), (5, 3, 3, Some(180), Some(230)));
        assert!(j.repeated());
        assert!(!judge(&runs(&[(180, 1), (230, 1), (160, 2)]), soft).repeated(), "two days only");
        assert!(!judge(&runs(&[(180, 1), (230, 2), (100, 3)]), soft).repeated(), "two runs only");
        // Only the newest WINDOW count.
        let mut many = runs(&[(100, 9); WINDOW]);
        many.extend(runs(&[(500, 1), (500, 2), (500, 3)]));
        assert_eq!(judge(&many, soft).over, 0);
        assert_eq!(judge(&[], soft), Judgement { measured: 0, over: 0, days: 0, median_over: None, max_over: None });
    }

    #[test]
    fn a_suggestion_moves_the_warning_a_bounded_step_and_stays_under_hard() {
        let j = |max: u64| Judgement { measured: 10, over: 4, days: 4, median_over: Some(max / 2), max_over: Some(max) };
        assert_eq!(suggest(Kind::Cost, &j(181), 150, Some(500)), Some(190), "rounded up to 10 cents");
        assert_eq!(suggest(Kind::Cost, &j(400), 150, Some(1000)), Some(220), "at most 1.5x");
        assert_eq!(suggest(Kind::Cost, &j(181), 150, Some(200)), None, "not near the hard limit");
        assert_eq!(suggest(Kind::Cost, &j(181), 150, None), Some(190), "no hard limit known");
        assert_eq!(suggest(Kind::Time, &j(1250), 1200, Some(7200)), Some(1260), "rounded up to the minute");
        assert_eq!(suggest(Kind::Time, &j(1201), 1200, Some(1300)), None);
        let quiet = Judgement { measured: 10, over: 2, days: 2, median_over: Some(300), max_over: Some(300) };
        assert_eq!(suggest(Kind::Cost, &quiet, 150, None), None, "no warning, no suggestion");
        let none = Judgement { max_over: None, ..j(1) };
        assert_eq!(suggest(Kind::Cost, &none, 150, None), None);
    }
}
