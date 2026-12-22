//! Away mode (#71): one switch, "Away until <time>". While it is on Hangar keeps working and stops asking:
//! the alerts that would interrupt are held by the same rule quiet hours use, and on return one list and one
//! folded message per channel say what happened and what waits. This module is the state and its arithmetic;
//! it does no I/O. Being away decides nothing: it never approves, rejects or releases anything.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// The longest an away period may be set for.
pub const MAX_DAYS: i64 = 90;

/// One away period, from the moment it was switched on to `until` or the moment the owner ended it, whichever
/// is first. It is kept after it ends: the return (the list, the folded messages) is built from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Away {
    /// Names this period; the one-time messages on return are claimed against it.
    pub episode: String,
    pub started_at: DateTime<Utc>,
    pub until: DateTime<Utc>,
    /// Whether critical alerts break through while away. On unless the owner turned it off for this period.
    pub critical_through: bool,
    /// When the owner ended it early.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
}

impl Away {
    /// Whether the period is running at `now`: read on the clock, so it ends by itself, also in a Hangar that was
    /// stopped through `until`.
    pub fn is_on(&self, now: DateTime<Utc>) -> bool {
        self.ended_at.is_none() && now < self.until
    }

    /// When the period was or will be over: `until`, or the early end.
    pub fn over_at(&self) -> DateTime<Utc> {
        self.ended_at.map_or(self.until, |e| e.min(self.until))
    }

    /// Checked when the owner sets it: a time ahead, within [`MAX_DAYS`].
    pub fn validate_until(now: DateTime<Utc>, until: DateTime<Utc>) -> Result<(), String> {
        if until <= now {
            return Err("away until must be a time ahead".into());
        }
        if until - now > Duration::days(MAX_DAYS) {
            return Err(format!("away can be set for at most {MAX_DAYS} days at a time"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    fn at(h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 2, h, 0, 0).single().expect("time")
    }

    fn away() -> Away {
        Away { episode: "e".into(), started_at: at(8), until: at(18), critical_through: true, ended_at: None }
    }

    #[test]
    fn it_is_on_until_its_time_and_ends_early_when_ended() {
        let mut a = away();
        assert!(a.is_on(at(8)) && a.is_on(at(17)));
        assert!(!a.is_on(at(18)), "its time is the first moment it is over");
        assert_eq!(a.over_at(), at(18));
        a.ended_at = Some(at(12));
        assert!(!a.is_on(at(13)));
        assert_eq!(a.over_at(), at(12));
        a.ended_at = Some(at(20));
        assert_eq!(a.over_at(), at(18), "an end after its time is its time");
    }

    #[test]
    fn a_time_must_be_ahead_and_within_the_limit() {
        assert!(Away::validate_until(at(8), at(9)).is_ok());
        assert!(Away::validate_until(at(8), at(8)).is_err());
        assert!(Away::validate_until(at(8), at(7)).is_err());
        assert!(Away::validate_until(at(8), at(8) + Duration::days(MAX_DAYS)).is_ok());
        assert!(Away::validate_until(at(8), at(8) + Duration::days(MAX_DAYS) + Duration::minutes(1)).is_err());
    }
}
