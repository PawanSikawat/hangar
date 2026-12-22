//! Autopilot stops (#44): one row per automation and action while the owner's
//! doubt (an undo or a rejection of an automatic draft) is in force. It is
//! written before the decision is, read before any automatic send, and removed
//! only once the file says `approve` (or the owner turns the autopilot on
//! again), so a switch-back that could not be written still stops the sending.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::{Result, Store};

impl Store {
    /// Record that the autopilot of `action` in `automation_id` is stopped. The
    /// first stop stays (its reason and draft are the ones that mattered).
    pub async fn stop_autopilot(&self, automation_id: &str, action: &str, why: &str, draft_id: &str) -> Result<()> {
        let now = self.now();
        let (a, x, w, d) = (automation_id.to_string(), action.to_string(), why.to_string(), draft_id.to_string());
        self.call(move |c| {
            c.execute(
                "INSERT OR IGNORE INTO autopilot_stops (automation_id, action, at, why, draft_id) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![a, x, now, w, d],
            )?;
            Ok(())
        })
        .await
    }

    /// When and why an autopilot was stopped, while it is.
    pub async fn autopilot_stop(&self, automation_id: &str, action: &str) -> Result<Option<(DateTime<Utc>, String, String)>> {
        let (a, x) = (automation_id.to_string(), action.to_string());
        self.call(move |c| {
            Ok(c.query_row("SELECT at, why, draft_id FROM autopilot_stops WHERE automation_id = ?1 AND action = ?2", params![a, x], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?)
        })
        .await
    }

    /// Note the error a failing switch-back last reported. True when it is news
    /// (the first report of this stop, or a different error): only then is it
    /// told again, so a retry that keeps failing the same way stays quiet.
    pub async fn note_autopilot_error(&self, automation_id: &str, action: &str, error: &str) -> Result<bool> {
        let (a, x, e) = (automation_id.to_string(), action.to_string(), error.to_string());
        self.call(move |c| {
            // One statement decides: only the writer that changes `reported` has news.
            let changed = c.execute(
                "UPDATE autopilot_stops SET reported = ?3 WHERE automation_id = ?1 AND action = ?2 AND reported IS NOT ?3",
                params![a, x, e],
            )?;
            if changed > 0 {
                return Ok(true);
            }
            // Nothing changed: the same error was told, or there is no stop to remember it on (then it is news).
            let stop: bool = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM autopilot_stops WHERE automation_id = ?1 AND action = ?2)",
                params![a, x],
                |r| r.get(0),
            )?;
            Ok(!stop)
        })
        .await
    }

    /// The autopilot is switched back (or on again): nothing is in force.
    pub async fn clear_autopilot_stop(&self, automation_id: &str, action: &str) -> Result<()> {
        let (a, x) = (automation_id.to_string(), action.to_string());
        self.call(move |c| {
            c.execute("DELETE FROM autopilot_stops WHERE automation_id = ?1 AND action = ?2", params![a, x])?;
            Ok(())
        })
        .await
    }

    /// Every stop in force.
    pub async fn autopilot_stops(&self) -> Result<Vec<(String, String)>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT automation_id, action FROM autopilot_stops ORDER BY at")?;
            Ok(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use crate::Store;

    #[tokio::test]
    async fn a_stop_is_recorded_once_read_listed_and_lifted() {
        let s = Store::in_memory().expect("store");
        assert!(s.autopilot_stop("a", "x").await.expect("read").is_none());
        s.stop_autopilot("a", "x", "first", "d1").await.expect("stopped");
        s.stop_autopilot("a", "x", "second", "d2").await.expect("again");
        let (_, why, draft) = s.autopilot_stop("a", "x").await.expect("read").expect("in force");
        assert_eq!((why.as_str(), draft.as_str()), ("first", "d1"), "the first doubt is the one kept");
        assert_eq!(s.autopilot_stops().await.expect("list"), [("a".to_string(), "x".to_string())]);
        s.clear_autopilot_stop("a", "x").await.expect("lifted");
        assert!(s.autopilot_stop("a", "x").await.expect("read").is_none());
    }
}
