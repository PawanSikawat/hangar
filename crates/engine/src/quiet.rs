//! Quiet hours (#50): when a window of the owner's wall clock holds interruptions. The window is
//! read exactly as a schedule is (`triggers::instant_of`): a time that happens twice when the
//! clocks go back means its first moment, and one that never happens (the clocks went forward over
//! it) means the moment they jump, so a daylight-saving change neither loses a window nor repeats
//! one. Nothing here reads or writes anything: it only answers "is this moment inside one, and
//! when does it end".

use chrono::{DateTime, Datelike as _, Duration, Local, TimeZone, Utc};
use hangar_core::alerts::Quiet;

use crate::triggers::instant_of;

/// When the window that contains `now` ends, in the zone `tz`; `None` outside every window.
/// A window starts on one of `q.days` at `q.start` and ends at the next `q.end` (the same day
/// when it is later than the start, the next day when it is not), so one that began yesterday is
/// still found today.
pub fn quiet_end_in<Z: TimeZone>(tz: &Z, q: &Quiet, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let (start, end) = q.times()?;
    let today = now.with_timezone(tz).date_naive();
    let mut found: Option<DateTime<Utc>> = None;
    // Windows are at most a day long, so the one that holds `now` began today or yesterday.
    for back in [1i64, 0] {
        let day = today - Duration::days(back);
        if !q.days.contains(&u8::try_from(day.weekday().num_days_from_monday()).unwrap_or(u8::MAX)) {
            continue;
        }
        let ends_on = if end > start { day } else { day + Duration::days(1) };
        let from = instant_of(tz, day.and_time(start), false).first().copied();
        let to = instant_of(tz, ends_on.and_time(end), false).first().copied();
        if let (Some(from), Some(to)) = (from, to)
            && from <= now
            && now < to
        {
            found = found.max(Some(to));
        }
    }
    found
}

/// [`quiet_end_in`] in the owner's local time, as schedules are read.
pub fn quiet_end(q: &Quiet, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    quiet_end_in(&Local, q, now)
}

/// A quiet window on every day that runs from `before` to `after` around `now` (local time): the
/// owner's "quiet from now for a while", and what a test uses to be inside one.
pub fn window_around(now: DateTime<Local>, before: Duration, after: Duration) -> Quiet {
    Quiet {
        days: (0..7).collect(),
        start: (now - before).format("%H:%M").to_string(),
        end: (now + after).format("%H:%M").to_string(),
        critical_through: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::triggers::tests::NewYork;

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).single().expect("valid date")
    }

    fn q(days: &[u8], start: &str, end: &str) -> Quiet {
        Quiet { days: days.to_vec(), start: start.into(), end: end.into(), critical_through: true }
    }

    #[test]
    fn a_window_that_crosses_midnight_belongs_to_the_day_it_starts() {
        // Saturday night only (5 = Saturday): 22:00 to 07:00 UTC.
        let sat = q(&[5], "22:00", "07:00");
        // 2026-03-07 is a Saturday.
        assert_eq!(quiet_end_in(&Utc, &sat, utc(2026, 3, 7, 21, 59)), None);
        assert_eq!(quiet_end_in(&Utc, &sat, utc(2026, 3, 7, 22, 0)), Some(utc(2026, 3, 8, 7, 0)));
        assert_eq!(quiet_end_in(&Utc, &sat, utc(2026, 3, 8, 6, 59)), Some(utc(2026, 3, 8, 7, 0)), "still inside after midnight");
        assert_eq!(quiet_end_in(&Utc, &sat, utc(2026, 3, 8, 7, 0)), None, "the end is outside");
        assert_eq!(quiet_end_in(&Utc, &sat, utc(2026, 3, 8, 22, 30)), None, "Sunday night is not a window");
        // A window inside one day.
        let lunch = q(&[0, 1, 2, 3, 4], "12:00", "13:00");
        assert_eq!(quiet_end_in(&Utc, &lunch, utc(2026, 3, 9, 12, 30)), Some(utc(2026, 3, 9, 13, 0)));
        assert_eq!(quiet_end_in(&Utc, &lunch, utc(2026, 3, 8, 12, 30)), None, "Sunday is not in its days");
        // No days, or no valid times: never quiet.
        assert_eq!(quiet_end_in(&Utc, &q(&[], "22:00", "07:00"), utc(2026, 3, 7, 23, 0)), None);
        assert_eq!(quiet_end_in(&Utc, &q(&[5], "late", "07:00"), utc(2026, 3, 7, 23, 0)), None);
        assert_eq!(quiet_end(&Quiet::default(), Utc::now()), None);
    }

    /// A window is cut to the minute, so one built from a later reading than the clock it is meant for starts after it: a
    /// test on a frozen clock builds it from that clock's own reading, never from the system's.
    #[test]
    fn a_window_built_from_the_frozen_clock_holds_it_whatever_the_system_clock_says() {
        let frozen = utc(2026, 3, 9, 12, 15) + Duration::milliseconds(59_982);
        let own = window_around(frozen.with_timezone(&Local), Duration::hours(0), Duration::hours(3));
        assert!(quiet_end(&own, frozen).is_some(), "inside a window built from its own reading");
        let later = window_around((frozen + Duration::milliseconds(100)).with_timezone(&Local), Duration::hours(0), Duration::hours(3));
        assert!(quiet_end(&later, frozen).is_none(), "outside one built a moment later: the race a system reading allows");
    }

    /// #50: the same wall-clock rules as schedules across a daylight-saving change, in New York in 2026
    /// (UTC-5, UTC-4 from 2026-03-08 07:00Z to 2026-11-01 06:00Z).
    #[test]
    fn a_window_across_a_daylight_saving_change_ends_at_its_wall_clock_time() {
        let ny = NewYork;
        let night = q(&[0, 1, 2, 3, 4, 5, 6], "22:00", "07:00");
        // Spring forward: Saturday 22:00 EST (03:00Z) to Sunday 07:00 EDT (11:00Z), eight real hours.
        assert_eq!(quiet_end_in(&ny, &night, utc(2026, 3, 8, 3, 0)), Some(utc(2026, 3, 8, 11, 0)));
        assert_eq!(quiet_end_in(&ny, &night, utc(2026, 3, 8, 6, 30)), Some(utc(2026, 3, 8, 11, 0)), "01:30 EST, before the jump");
        assert_eq!(quiet_end_in(&ny, &night, utc(2026, 3, 8, 10, 59)), Some(utc(2026, 3, 8, 11, 0)));
        assert_eq!(quiet_end_in(&ny, &night, utc(2026, 3, 8, 11, 0)), None, "07:00 EDT: over, not an hour late");
        // Fall back: Saturday 22:00 EDT (02:00Z) to Sunday 07:00 EST (12:00Z), ten real hours.
        assert_eq!(quiet_end_in(&ny, &night, utc(2026, 11, 1, 2, 0)), Some(utc(2026, 11, 1, 12, 0)));
        assert_eq!(quiet_end_in(&ny, &night, utc(2026, 11, 1, 5, 30)), Some(utc(2026, 11, 1, 12, 0)), "01:30 EDT, the first pass");
        assert_eq!(
            quiet_end_in(&ny, &night, utc(2026, 11, 1, 6, 30)),
            Some(utc(2026, 11, 1, 12, 0)),
            "01:30 EST, the second pass: still quiet"
        );
        assert_eq!(quiet_end_in(&ny, &night, utc(2026, 11, 1, 11, 59)), Some(utc(2026, 11, 1, 12, 0)));
        assert_eq!(quiet_end_in(&ny, &night, utc(2026, 11, 1, 12, 0)), None);
        // A window that starts in the hour that never happens starts when the clocks jump (03:00 EDT = 07:00Z).
        let gap = q(&[6], "02:30", "03:30");
        assert_eq!(quiet_end_in(&ny, &gap, utc(2026, 3, 8, 6, 59)), None);
        assert_eq!(quiet_end_in(&ny, &gap, utc(2026, 3, 8, 7, 10)), Some(utc(2026, 3, 8, 7, 30)));
        // The day after, nothing has shifted: Sunday's window starts at 22:00 EDT, which is 02:00Z.
        assert_eq!(quiet_end_in(&ny, &night, utc(2026, 3, 9, 1, 59)), None);
        assert_eq!(quiet_end_in(&ny, &night, utc(2026, 3, 9, 2, 0)), Some(utc(2026, 3, 9, 11, 0)));
    }
}
