//! Settings Hangar suggests from its own records (#14, slice 5): the pure
//! rules. Which value comes next is decided here, from a fixed ladder, never
//! by a model, and every step only makes an automation run **less often**.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

crate::str_enum! {
    /// Where a suggested setting is. Statuses change only by compare-and-set.
    pub enum SuggestionStatus {
        /// Waiting for the owner (the Inbox, the Learning card).
        Pending => "pending",
        /// Claimed by a Change; being written (settled at startup from the file).
        Applying => "applying",
        /// Written to the file.
        Applied => "applied",
        /// The owner kept the setting as it is: this value is never suggested again.
        Dismissed => "dismissed",
        /// The evidence or the file changed before a decision: nothing was written.
        Stale => "stale",
        /// Applied, then put back by the owner: never suggested again either.
        Undone => "undone",
    }
}

/// A setting Hangar suggests changing, from its own records (never a model).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub id: String,
    pub automation_id: String,
    /// The facet (`trigger.schedule`).
    pub facet: String,
    /// The value in the file when it was suggested, and the one suggested.
    pub from: String,
    pub to: String,
    /// How many empty runs it is based on.
    pub runs: u32,
    /// The newest of them (at most [`MAX_EVIDENCE`]), newest first.
    pub evidence: Vec<String>,
    /// How many different days those runs were on.
    pub days: u32,
    /// What they cost together, when every one of them reported a cost.
    pub cost_usd: Option<f64>,
    pub status: SuggestionStatus,
    /// Why it went stale, or why applying it failed.
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

/// The owner said a case reminder came too early (#14 slice 6): written only
/// by the owner's own click, with the value the reminder was made under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TooEarly {
    pub item_id: String,
    pub case_id: String,
    pub automation_id: String,
    pub after_days: u32,
    pub at: DateTime<Utc>,
}

/// Different cases the owner must have said "Too early" on.
pub const TOO_EARLY_CASES: usize = 3;
/// …within this many days.
pub const TOO_EARLY_WINDOW_DAYS: i64 = 90;
/// One suggestion adds this many days, never more than [`STALE_MAX_DAYS`].
pub const STALE_STEP_DAYS: u32 = 7;
pub const STALE_MAX_DAYS: u32 = 90;

/// The next, later reminder: one week more, at most 90 days. Never shorter.
pub fn later_reminder(days: u32) -> Option<u32> {
    (days < STALE_MAX_DAYS).then(|| (days + STALE_STEP_DAYS).min(STALE_MAX_DAYS))
}

/// The cases (newest first) that show reminders at `current` days come too
/// early: at least [`TOO_EARLY_CASES`] different ones since `since`, from
/// rows made under the value now in the file. Any of them on a flagged case
/// means no suggestion. Pure; the rows are only the owner's clicks.
pub fn judge_too_early(
    rows: &[TooEarly],
    current: u32,
    since: DateTime<Utc>,
    flagged: &std::collections::HashSet<String>,
) -> Option<Vec<String>> {
    let mut rows: Vec<&TooEarly> = rows.iter().filter(|r| r.after_days == current && r.at >= since).collect();
    if rows.iter().any(|r| flagged.contains(&r.case_id)) {
        return None;
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.at));
    let mut cases: Vec<String> = Vec::new();
    for r in rows {
        if !cases.contains(&r.case_id) {
            cases.push(r.case_id.clone());
        }
    }
    (cases.len() >= TOO_EARLY_CASES).then_some(cases)
}

/// How many of the evidence runs a suggestion keeps by id.
pub const MAX_EVIDENCE: usize = 20;
/// Scheduled runs needed before a slower schedule is suggested.
pub const MIN_EMPTY_RUNS: usize = 8;
/// …on at least this many different days, so a catch-up burst counts once.
pub const MIN_EMPTY_DAYS: usize = 5;
/// The window those runs are looked for in.
pub const WINDOW_DAYS: i64 = 14;
/// How far back an automation must have found something, to be one that finds things.
pub const FOUND_DAYS: i64 = 90;

/// Minute steps on the schedule ladder (`*/N` in the minute field).
const MINUTES: &[u32] = &[1, 5, 10, 15, 30];
/// Hour steps (`M */N * * *`).
const HOURS: &[u32] = &[2, 3, 4, 6, 12];
/// The hour a daily schedule gets when it comes from an hourly one.
const DAILY_HOUR: u32 = 9;

/// The next, less frequent step for a five-field cron, keeping its minute,
/// hour and weekday where they still apply. `None` for a shape not on the
/// ladder (lists, ranges in the hour, day-of-month or month fields, six
/// fields) and for a weekly schedule, the floor.
///
/// The ladder: every minute → every 5, 10, 15, 30 minutes → hourly → every 2,
/// 3, 4, 6, 12 hours → daily → weekly on its first weekday.
pub fn slower_cron(cron: &str) -> Option<String> {
    let f: Vec<&str> = cron.split_whitespace().collect();
    let [min, hour, dom, mon, dow] = f.as_slice() else { return None };
    if *dom != "*" || *mon != "*" || !plain_dow(dow) {
        return None;
    }
    let num = |s: &str| s.parse::<u32>().ok();
    let every = |s: &str| if s == "*" { Some(1) } else { s.strip_prefix("*/").and_then(num) };
    match (num(min), num(hour)) {
        // Every N minutes, every hour.
        (None, None) if *hour == "*" => {
            let n = every(min)?;
            Some(match MINUTES.iter().find(|&&m| m > n) {
                Some(m) => format!("*/{m} * * * {dow}"),
                None => format!("0 * * * {dow}"),
            })
        }
        // At minute M of every N hours.
        (Some(m), None) if m < 60 => {
            let n = every(hour)?;
            Some(match HOURS.iter().find(|&&h| h > n) {
                Some(h) => format!("{m} */{h} * * {dow}"),
                None => format!("{m} {DAILY_HOUR} * * {dow}"),
            })
        }
        // Daily at H:M → weekly, on its first weekday.
        (Some(m), Some(h)) if m < 60 && h < 24 => {
            let first = first_weekday(dow)?;
            Some(format!("{m} {h} * * {first}"))
        }
        _ => None,
    }
}

/// A cron on the ladder in words ("every 30 minutes", "hourly", "every 2
/// hours", "daily at 09:30", "weekly on Monday at 09:30"), with its weekdays
/// when it is not every day; any other cron as itself.
pub fn describe_cron(cron: &str) -> String {
    let f: Vec<&str> = cron.split_whitespace().collect();
    let [min, hour, "*", "*", dow] = f.as_slice() else { return cron.to_string() };
    let days = match *dow {
        "*" => String::new(),
        "1-5" | "mon-fri" | "MON-FRI" => " on weekdays".into(),
        d => format!(" on days {d}"),
    };
    let at = |h: &str, m: &str| format!("{:0>2}:{:0>2}", h, m);
    let num = |s: &str| s.parse::<u32>().ok();
    let text = match (num(min), num(hour), *min, *hour) {
        (None, None, "*", "*") => "every minute".into(),
        (None, None, m, "*") => match m.strip_prefix("*/").and_then(num) {
            Some(n) => format!("every {n} minutes"),
            None => return cron.to_string(),
        },
        (Some(_), None, _, "*") => "hourly".into(),
        (Some(_), None, _, h) => match h.strip_prefix("*/").and_then(num) {
            Some(n) => format!("every {n} hours"),
            None => return cron.to_string(),
        },
        (Some(_), Some(_), m, h) if !dow.contains([',', '-']) && *dow != "*" => {
            return format!("weekly on {} at {}", day_name(dow), at(h, m));
        }
        (Some(_), Some(_), m, h) => format!("daily at {}", at(h, m)),
        _ => return cron.to_string(),
    };
    format!("{text}{days}")
}

/// One weekday's name, from its number (0 and 7 are Sunday) or its short name.
fn day_name(d: &str) -> String {
    const NAMES: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    let by_num = d.parse::<usize>().ok().map(|n| NAMES[n % 7]);
    let by_name = NAMES.iter().find(|n| d.len() == 3 && n[..3].eq_ignore_ascii_case(d)).copied();
    by_num.or(by_name).map_or_else(|| d.to_string(), str::to_string)
}

/// A weekday field Hangar can keep: `*`, a day, a range or a list of days.
fn plain_dow(dow: &str) -> bool {
    dow == "*" || dow.split(',').all(|p| p.split('-').all(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_alphanumeric())))
}

/// The first weekday of a field that names more than one (`*` is Monday);
/// `None` when it names exactly one day already (weekly is the floor).
fn first_weekday(dow: &str) -> Option<String> {
    if dow == "*" {
        return Some("1".into());
    }
    if !dow.contains(',') && !dow.contains('-') {
        return None;
    }
    dow.split([',', '-']).next().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_of_the_ladder_runs_less_often() {
        for (from, to) in [
            ("* * * * *", "*/5 * * * *"),
            ("*/2 * * * *", "*/5 * * * *"),
            ("*/5 * * * *", "*/10 * * * *"),
            ("*/15 * * * 1-5", "*/30 * * * 1-5"),
            ("*/30 * * * *", "0 * * * *"),
            ("*/45 * * * *", "0 * * * *"),
            ("7 * * * *", "7 */2 * * *"),
            ("7 */2 * * *", "7 */3 * * *"),
            ("0 */4 * * mon-fri", "0 */6 * * mon-fri"),
            ("0 */8 * * *", "0 */12 * * *"),
            ("30 */12 * * *", "30 9 * * *"),
            ("30 8 * * *", "30 8 * * 1"),
            ("0 9 * * 1-5", "0 9 * * 1"),
            ("0 9 * * 2,4", "0 9 * * 2"),
        ] {
            assert_eq!(slower_cron(from).as_deref(), Some(to), "{from}");
            crate::spec::parse_cron(to).unwrap_or_else(|e| panic!("{to}: {e}"));
        }
    }

    #[test]
    fn shapes_off_the_ladder_and_the_weekly_floor_get_nothing() {
        for cron in [
            "0 9 * * 1",
            "0 9,17 * * *",
            "0 8-18 * * *",
            "0 9 1 * *",
            "0 9 * 1 *",
            "0 0 9 * * *",
            "every day",
            "5/10 * * * *",
            "60 * * * *",
            "0 24 * * *",
            "0 9 * * */2",
            "x */2 * * *",
        ] {
            assert_eq!(slower_cron(cron), None, "{cron}");
        }
    }

    #[test]
    fn a_cron_on_the_ladder_reads_as_words() {
        for (cron, words) in [
            ("* * * * *", "every minute"),
            ("*/30 * * * *", "every 30 minutes"),
            ("0 * * * 1-5", "hourly on weekdays"),
            ("7 */2 * * *", "every 2 hours"),
            ("30 9 * * *", "daily at 09:30"),
            ("0 9 * * 1,3", "daily at 09:00 on days 1,3"),
            ("0 9 * * 1", "weekly on Monday at 09:00"),
            ("0 9 * * sun", "weekly on Sunday at 09:00"),
            ("0 9 * * 7", "weekly on Sunday at 09:00"),
            ("0 9 * * x", "weekly on x at 09:00"),
            ("0 9 1 * *", "0 9 1 * *"),
            ("0 8-18 * * *", "0 8-18 * * *"),
            ("5/10 * * * *", "5/10 * * * *"),
        ] {
            assert_eq!(describe_cron(cron), words, "{cron}");
        }
    }

    #[test]
    fn reminders_get_later_only_from_three_cases_the_owner_named() {
        assert_eq!((later_reminder(14), later_reminder(86), later_reminder(90)), (Some(21), Some(90), None));
        let now = Utc::now();
        let row = |case: &str, days: u32, ago: i64| TooEarly {
            item_id: format!("i-{case}-{ago}"),
            case_id: case.into(),
            automation_id: "a".into(),
            after_days: days,
            at: now - chrono::Duration::days(ago),
        };
        let since = now - chrono::Duration::days(TOO_EARLY_WINDOW_DAYS);
        let none = std::collections::HashSet::new();
        let three = [row("c1", 14, 1), row("c2", 14, 5), row("c3", 14, 30)];
        assert_eq!(judge_too_early(&three, 14, since, &none), Some(vec!["c1".into(), "c2".into(), "c3".into()]));
        // One case twice is one case; an older value or an old click does not count.
        let same_case = [row("c1", 14, 1), row("c1", 14, 2), row("c2", 14, 3)];
        assert_eq!(judge_too_early(&same_case, 14, since, &none), None);
        let old_value = [row("c1", 14, 1), row("c2", 14, 2), row("c3", 7, 3)];
        assert_eq!(judge_too_early(&old_value, 14, since, &none), None);
        let too_old = [row("c1", 14, 1), row("c2", 14, 2), row("c3", 14, 91)];
        assert_eq!(judge_too_early(&too_old, 14, since, &none), None);
        let flagged: std::collections::HashSet<String> = ["c2".to_string()].into();
        assert_eq!(
            judge_too_early(&[three.as_slice(), &[row("c4", 14, 4)]].concat(), 14, since, &flagged),
            None,
            "a flagged case stops it"
        );
    }
}
