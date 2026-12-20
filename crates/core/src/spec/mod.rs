//! Definition specs: the shape of every user-written file.
//!
//! Each spec deserializes strictly (`deny_unknown_fields` where the shape is
//! closed) so a typo is reported instead of silently ignored, and exposes a
//! `validate()` that returns every problem it finds rather than the first.

pub mod action;
pub mod automation;
pub mod check;
pub mod connector;
pub mod doc;
pub mod knowledge;
pub mod settings;

pub use action::{ActionKind, ActionSpec};
pub use automation::AutomationSpec;
pub use check::CheckSpec;
pub use connector::ConnectorSpec;
pub use doc::{Doc, DocKind};
pub use knowledge::KnowledgeSpec;
pub use settings::Settings;

/// Validate a cron expression. Accepts the common five-field form
/// (`min hour dom month dow`) as well as the six/seven-field forms with seconds.
pub fn parse_cron(expr: &str) -> Result<cron::Schedule, String> {
    use std::str::FromStr;
    let fields: Vec<&str> = expr.split_whitespace().collect();
    // Standard cron fires when EITHER the day of month or the weekday matches
    // once both are restricted; the `cron` crate needs both, in every form.
    // Rather than a schedule that almost never fires, refuse it and say how
    // to write it (#40 Y3-F04). Six and seven fields lead with seconds.
    let restricted = |f: &str| !f.starts_with('*') && !f.starts_with('?');
    let (dom, dow) = match fields.len() {
        5 => (fields[2], fields[4]),
        6 | 7 => (fields[3], fields[5]),
        _ => ("*", "*"),
    };
    if restricted(dom) && restricted(dow) {
        return Err(format!(
            "invalid cron `{expr}`: a day of month and a weekday together fire when either matches in standard cron, which Hangar does not support; use two schedules (one for the days of the month, one for the weekdays)"
        ));
    }
    let normalized = if fields.len() == 5 {
        // Standard cron's weekdays (0 and 7 Sunday, 1 Monday), in the
        // `cron` crate's numbering (1 Sunday … 7 Saturday). Six and seven
        // fields are the crate's own format and are passed as written
        // (#40 DATA-F01: `1-5` fired Sunday to Thursday).
        let dow = standard_weekdays(fields[4]).map_err(|e| format!("invalid cron `{expr}`: {e}"))?;
        format!("0 {} {} {} {} {dow}", fields[0], fields[1], fields[2], fields[3])
    } else {
        expr.to_string()
    };
    cron::Schedule::from_str(&normalized).map_err(|e| format!("invalid cron `{expr}`: {e}"))
}

/// A standard cron day-of-week field (0–7, 0 and 7 Sunday) in the `cron`
/// crate's numbering (1 Sunday … 7 Saturday). Names and `*`/`?` pass as
/// written; every numeric part becomes the explicit list of days it means,
/// so a range that wraps past Saturday (`5-7`) and steps stay exact.
fn standard_weekdays(field: &str) -> Result<String, String> {
    let mut out: Vec<String> = Vec::new();
    for part in field.split(',') {
        if part == "*" || part == "?" || !part.chars().any(|c| c.is_ascii_digit()) {
            out.push(part.to_string());
            continue;
        }
        let (base, step) = match part.split_once('/') {
            Some((b, s)) => (b, s.parse::<u32>().ok().filter(|s| *s > 0).ok_or("the day of week has a bad step")?),
            None => (part, 1),
        };
        let day =
            |t: &str| t.parse::<u32>().ok().filter(|d| *d <= 7).ok_or_else(|| format!("day of week `{t}` is not 0-7 (0 and 7 are Sunday)"));
        let (from, to) = match base.split_once('-') {
            Some((a, b)) => (day(a)?, day(b)?),
            None if base == "*" => (0, 6),
            None if part.contains('/') => (day(base)?, 6),
            None => (day(base)?, day(base)?),
        };
        if from > to {
            return Err(format!("day-of-week range `{base}` runs backwards"));
        }
        let mut days: Vec<u32> = (from..=to).step_by(step as usize).map(|d| d % 7 + 1).collect();
        days.sort_unstable();
        days.dedup();
        out.push(days.iter().map(u32::to_string).collect::<Vec<_>>().join(","));
    }
    Ok(out.join(","))
}

/// Validate a regular expression used in a definition.
pub(crate) fn check_regex(field: &str, pattern: &str, problems: &mut Vec<String>) {
    if let Err(e) = regex::Regex::new(pattern) {
        problems.push(format!("{field}: invalid regex `{pattern}`: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::parse_cron;

    /// #40 DATA-F01: five fields are standard cron, so weekdays mean what
    /// they say. Checked on a known Monday, 2026-12-21.
    #[test]
    fn standard_weekdays_fire_on_the_days_they_name() {
        use chrono::{Datelike, TimeZone, Weekday};
        let monday = chrono::Utc.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).single().expect("date");
        let days = |cron: &str| -> Vec<Weekday> { parse_cron(cron).expect("parses").after(&monday).take(7).map(|t| t.weekday()).collect() };
        use Weekday::*;
        assert_eq!(days("0 9 * * 1-5"), [Mon, Tue, Wed, Thu, Fri, Mon, Tue], "weekdays, never the weekend");
        assert!(days("0 9 * * 0").iter().all(|d| *d == Sun));
        assert!(days("0 9 * * 7").iter().all(|d| *d == Sun));
        assert!(days("0 9 * * 1").iter().all(|d| *d == Mon));
        assert_eq!(days("0 9 * * 5-7")[..3], [Fri, Sat, Sun], "a range up to 7 wraps to Sunday");
        assert_eq!(days("0 9 * * */2")[..4], [Tue, Thu, Sat, Sun], "0,2,4,6");
        assert_eq!(days("0 9 * * 1,3"), days("0 9 * * MON,WED"));
        assert_eq!(days("0 9 * * MON-FRI"), days("0 9 * * 1-5"), "names and numbers agree");
        for bad in ["0 9 * * 8", "0 9 * * 5-2", "0 9 * * 1/0"] {
            assert!(parse_cron(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn five_field_cron_is_accepted() {
        assert!(parse_cron("0 9 * * 1-5").is_ok());
        assert!(parse_cron("0 0 9 * * Mon-Fri").is_ok());
        assert!(parse_cron("every day").is_err());
    }

    /// #40 Y3-F04: standard cron ORs a restricted day of month with a restricted weekday; the
    /// `cron` crate ANDs them (`0 9 1 * 1` would fire once a year), so the pair is refused.
    #[test]
    fn a_day_of_month_and_a_weekday_together_are_refused_not_fired_almost_never() {
        for bad in ["0 9 1 * 1", "0 9 1,15 * 1", "0 9 13 * 5", "0 9 1-7 * MON", "0 0 9 1 * 2", "0 0 9 1 * MON 2027"] {
            let e = parse_cron(bad).expect_err(bad);
            assert!(e.contains("either matches") && e.contains("two schedules"), "{e}");
        }
        // One of them restricted, or a star-led field, stays valid (a star ANDs in standard cron too).
        for ok in ["0 9 * * 1", "0 9 1 * *", "0 9 1 * ?", "0 9 */2 * 1", "0 9 1 * */2", "0 0 9 1 * ?", "0 0 9 * * 2"] {
            assert!(parse_cron(ok).is_ok(), "{ok}");
        }
    }
}
