//! Pending automatic retries (#73): one row per failed run that Hangar will try again, kept in the
//! database so it survives a restart. Settling a row is the database's: the primary key allows one
//! retry per failed run, `(root_id, attempt)` is unique, and `pending -> started` and
//! `pending|started -> dropped` are single compare-and-set updates the caller acts on only when its
//! own update took the row (AGENTS.md rule 8), so a retry is never started twice.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use crate::{Result, Store};

/// A row's states: waiting for its time, claimed and started, or given up on (with a reason).
pub const PENDING: &str = "pending";
pub const STARTED: &str = "started";
pub const DROPPED: &str = "dropped";

/// One automatic retry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AutoRetryRow {
    /// The failed run it follows: at most one retry per failed run.
    pub run_id: String,
    pub automation_id: String,
    /// The first attempt of the chain.
    pub root_id: String,
    /// This retry's number: 1 or 2.
    pub attempt: u8,
    /// The passing cause (`hangar_core::model::Passing`) the failed run ended with.
    pub cause: String,
    pub due_at: DateTime<Utc>,
    pub state: String,
    /// Why a dropped retry was dropped.
    pub why: Option<String>,
    /// The run the retry became.
    pub new_run_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub settled_at: Option<DateTime<Utc>>,
}

fn from_row(r: &Row<'_>) -> rusqlite::Result<AutoRetryRow> {
    Ok(AutoRetryRow {
        run_id: r.get("run_id")?,
        automation_id: r.get("automation_id")?,
        root_id: r.get("root_id")?,
        attempt: r.get("attempt")?,
        cause: r.get("cause")?,
        due_at: r.get("due_at")?,
        state: r.get("state")?,
        why: r.get("why")?,
        new_run_id: r.get("new_run_id")?,
        created_at: r.get("created_at")?,
        settled_at: r.get("settled_at")?,
    })
}

impl Store {
    /// Plan a retry. True when this call made the row; false when the failed run already has one,
    /// or its chain already has that attempt (an insert that did not take).
    pub async fn plan_auto_retry(&self, row: AutoRetryRow) -> Result<bool> {
        self.call(move |c| {
            let n = c.execute(
                "INSERT INTO auto_retries (run_id, automation_id, root_id, attempt, cause, due_at, state, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7) ON CONFLICT DO NOTHING",
                params![row.run_id, row.automation_id, row.root_id, row.attempt, row.cause, row.due_at, row.created_at],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Claim a pending retry to start it. True only for the one caller whose update took it.
    pub async fn claim_auto_retry(&self, run_id: &str, now: DateTime<Utc>) -> Result<bool> {
        let run_id = run_id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE auto_retries SET state = 'started', settled_at = ?2 WHERE run_id = ?1 AND state = 'pending'",
                params![run_id, now],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Give a retry up (`from` is `pending` or `started`), saying why. True only for the caller
    /// whose update took it.
    pub async fn drop_auto_retry(&self, run_id: &str, from: &str, why: &str, now: DateTime<Utc>) -> Result<bool> {
        let (run_id, from, why) = (run_id.to_string(), from.to_string(), why.to_string());
        self.call(move |c| {
            let n = c.execute(
                "UPDATE auto_retries SET state = 'dropped', why = ?3, settled_at = ?4 WHERE run_id = ?1 AND state = ?2",
                params![run_id, from, why, now],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Record the run a claimed retry became.
    pub async fn set_auto_retry_run(&self, run_id: &str, new_run_id: &str) -> Result<()> {
        let (run_id, new_run_id) = (run_id.to_string(), new_run_id.to_string());
        self.call(move |c| {
            c.execute("UPDATE auto_retries SET new_run_id = ?2 WHERE run_id = ?1", params![run_id, new_run_id])?;
            Ok(())
        })
        .await
    }

    /// Pending retries whose time has come, the earliest first.
    pub async fn due_auto_retries(&self, now: DateTime<Utc>) -> Result<Vec<AutoRetryRow>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT * FROM auto_retries WHERE state = 'pending' AND due_at <= ?1 ORDER BY due_at, run_id")?;
            Ok(q.query_map(params![now], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// When each pending retry is due, by the failed run it follows (the Runs list's "retrying at").
    pub async fn pending_auto_retry_times(&self) -> Result<std::collections::BTreeMap<String, DateTime<Utc>>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT run_id, due_at FROM auto_retries WHERE state = 'pending'")?;
            Ok(q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, DateTime<Utc>>(1)?)))?.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    /// Every retry of one automation in a state (`pending`, `started`), oldest first.
    pub async fn auto_retries_in(&self, automation_id: &str, state: &str) -> Result<Vec<AutoRetryRow>> {
        let (automation_id, state) = (automation_id.to_string(), state.to_string());
        self.call(move |c| {
            let mut q = c.prepare("SELECT * FROM auto_retries WHERE automation_id = ?1 AND state = ?2 ORDER BY created_at, run_id")?;
            Ok(q.query_map(params![automation_id, state], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Claimed retries that never became a run (Hangar stopped between the two), claimed before `before`.
    pub async fn lost_auto_retries(&self, before: DateTime<Utc>) -> Result<Vec<AutoRetryRow>> {
        self.call(move |c| {
            let mut q =
                c.prepare("SELECT * FROM auto_retries WHERE state = 'started' AND new_run_id IS NULL AND settled_at < ?1 ORDER BY run_id")?;
            Ok(q.query_map(params![before], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The retry planned after a failed run.
    pub async fn auto_retry_after(&self, run_id: &str) -> Result<Option<AutoRetryRow>> {
        let run_id = run_id.to_string();
        self.call(move |c| Ok(c.query_row("SELECT * FROM auto_retries WHERE run_id = ?1", params![run_id], from_row).optional()?)).await
    }

    /// The retry at a place in a chain: how an attempt finds its own row even before its run is linked to it.
    pub async fn auto_retry_at(&self, root_id: &str, attempt: u8) -> Result<Option<AutoRetryRow>> {
        let root_id = root_id.to_string();
        self.call(move |c| {
            Ok(c.query_row("SELECT * FROM auto_retries WHERE root_id = ?1 AND attempt = ?2", params![root_id, attempt], from_row)
                .optional()?)
        })
        .await
    }

    /// The retry that became this run.
    pub async fn auto_retry_that_started(&self, new_run_id: &str) -> Result<Option<AutoRetryRow>> {
        let new_run_id = new_run_id.to_string();
        self.call(move |c| Ok(c.query_row("SELECT * FROM auto_retries WHERE new_run_id = ?1", params![new_run_id], from_row).optional()?))
            .await
    }

    /// Every retry of a chain, in attempt order.
    pub async fn auto_retries_of(&self, root_id: &str) -> Result<Vec<AutoRetryRow>> {
        let root_id = root_id.to_string();
        self.call(move |c| {
            let mut q = c.prepare("SELECT * FROM auto_retries WHERE root_id = ?1 ORDER BY attempt")?;
            Ok(q.query_map(params![root_id], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(run: &str, root: &str, attempt: u8, due: DateTime<Utc>) -> AutoRetryRow {
        AutoRetryRow {
            run_id: run.into(),
            automation_id: "a".into(),
            root_id: root.into(),
            attempt,
            cause: "rate_limited".into(),
            due_at: due,
            state: PENDING.into(),
            why: None,
            new_run_id: None,
            created_at: due,
            settled_at: None,
        }
    }

    #[tokio::test]
    async fn a_retry_is_planned_once_and_settled_once() {
        let s = Store::in_memory().expect("store");
        let t = chrono::DateTime::parse_from_rfc3339("2026-12-23T10:00:00Z").expect("time").with_timezone(&Utc);
        assert!(s.plan_auto_retry(row("r1", "r1", 1, t)).await.expect("plan"));
        // The same failed run, or the same attempt of the chain, is never planned again.
        assert!(!s.plan_auto_retry(row("r1", "r1", 1, t)).await.expect("again"));
        assert!(!s.plan_auto_retry(row("other", "r1", 1, t)).await.expect("same attempt"));
        assert!(s.plan_auto_retry(row("r2", "r1", 2, t)).await.expect("next attempt"));
        // Not due before its time.
        assert!(s.due_auto_retries(t - chrono::Duration::seconds(1)).await.expect("due").is_empty());
        assert_eq!(s.due_auto_retries(t).await.expect("due").len(), 2);
        assert_eq!(
            s.pending_auto_retry_times().await.expect("times").into_iter().collect::<Vec<_>>(),
            [("r1".to_string(), t), ("r2".to_string(), t)]
        );
        // One claim wins; a drop of what was claimed from `pending` finds nothing.
        assert!(s.claim_auto_retry("r1", t).await.expect("claim"));
        assert!(!s.claim_auto_retry("r1", t).await.expect("claimed"));
        assert!(!s.drop_auto_retry("r1", PENDING, "late", t).await.expect("not pending"));
        assert_eq!(s.due_auto_retries(t).await.expect("due").len(), 1, "a claimed one is no longer due");
        assert_eq!(s.auto_retries_in("a", STARTED).await.expect("started").len(), 1);
        // A claimed retry that never became a run is found once it is old enough.
        assert!(s.lost_auto_retries(t).await.expect("lost").is_empty());
        let later = t + chrono::Duration::minutes(5);
        assert_eq!(s.lost_auto_retries(later).await.expect("lost").len(), 1);
        s.set_auto_retry_run("r1", "n1").await.expect("run");
        assert!(s.lost_auto_retries(later).await.expect("lost").is_empty());
        assert_eq!(s.auto_retry_that_started("n1").await.expect("by run").map(|r| r.run_id), Some("r1".into()));
        assert!(s.auto_retry_that_started("zzz").await.expect("none").is_none());
        // A running retry can be given up on once; a pending one too.
        assert!(s.drop_auto_retry("r1", STARTED, "gave way", t).await.expect("drop"));
        assert!(!s.drop_auto_retry("r1", STARTED, "again", t).await.expect("dropped"));
        assert!(s.drop_auto_retry("r2", PENDING, "held", t).await.expect("drop pending"));
        let chain = s.auto_retries_of("r1").await.expect("chain");
        assert_eq!(
            chain.iter().map(|r| (r.attempt, r.state.as_str(), r.why.as_deref())).collect::<Vec<_>>(),
            [(1, DROPPED, Some("gave way")), (2, DROPPED, Some("held"))]
        );
        assert_eq!(s.auto_retry_after("r2").await.expect("after").map(|r| r.attempt), Some(2));
        assert_eq!(s.auto_retry_at("r1", 2).await.expect("at").map(|r| r.run_id), Some("r2".into()));
        assert!(s.auto_retry_at("r1", 3).await.expect("none").is_none());
        assert!(s.auto_retry_after("nope").await.expect("none").is_none());
    }

    #[tokio::test]
    async fn two_claims_at_once_start_one() {
        let s = Store::in_memory().expect("store");
        let t = chrono::DateTime::parse_from_rfc3339("2026-12-23T10:00:00Z").expect("time").with_timezone(&Utc);
        assert!(s.plan_auto_retry(row("r1", "r1", 1, t)).await.expect("plan"));
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let s = s.clone();
                tokio::spawn(async move { s.claim_auto_retry("r1", t).await.expect("claim") })
            })
            .collect();
        let mut won = 0;
        for t in tasks {
            won += usize::from(t.await.expect("task"));
        }
        assert_eq!(won, 1);
    }
}
