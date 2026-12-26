//! What happens once when the owner is back from being away (#71): the folded "you are back" message of each
//! target (a channel or this Mac) and the record of the return. "Once" is the database's: a row per period and
//! target, moved by compare-and-set, and the caller acts on whether its own update took the row (AGENTS.md, rule 8).
//!
//! A target's message is `due` from the moment the return is recorded (for the channels set up then, so a channel
//! connected later is not greeted), `sending` while one pass has it, and `sent` after. A post that failed puts it
//! back to `due`, and a start puts back what a crash cut off, so it is at-least-once, like the digests.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::{Result, Store};

/// One recorded return.
#[derive(Debug, Clone, PartialEq)]
pub struct Return {
    pub episode: String,
    pub returned_at: DateTime<Utc>,
    /// Rows that waited in the Inbox at that moment.
    pub waiting: usize,
    /// How long the period lasted.
    pub away_ms: u64,
    pub cleared_at: Option<DateTime<Utc>>,
}

impl Store {
    /// The targets that are to be told `episode` is over: made `due`, once each (a target already there keeps its state).
    pub async fn add_away_back(&self, episode: &str, targets: Vec<String>, at: DateTime<Utc>) -> Result<()> {
        let episode = episode.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for t in &targets {
                tx.execute(
                    "INSERT INTO away_back (episode, target, state, at) VALUES (?1, ?2, 'due', ?3) ON CONFLICT DO NOTHING",
                    params![episode, t, at],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// The targets of `episode` whose message has not been sent and is not being sent.
    pub async fn due_away_back(&self, episode: &str) -> Result<Vec<String>> {
        let episode = episode.to_string();
        self.call(move |c| {
            let mut q = c.prepare("SELECT target FROM away_back WHERE episode = ?1 AND state = 'due' ORDER BY target")?;
            let rows = q.query_map(params![episode], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Take `target`'s message for `episode`: true when this call moved it from `due` to `sending`, so the caller sends
    /// it; false when it is not due (sent, being sent elsewhere, or never asked for).
    pub async fn claim_away_back(&self, episode: &str, target: &str, at: DateTime<Utc>) -> Result<bool> {
        let (episode, target) = (episode.to_string(), target.to_string());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE away_back SET state = 'sending', at = ?3 WHERE episode = ?1 AND target = ?2 AND state = 'due'",
                params![episode, target, at],
            )? > 0)
        })
        .await
    }

    /// The post went (or was refused for good): `sent`; it failed and may be tried again: back to `due`.
    pub async fn finish_away_back(&self, episode: &str, target: &str, sent: bool) -> Result<()> {
        let (episode, target) = (episode.to_string(), target.to_string());
        self.call(move |c| {
            c.execute(
                "UPDATE away_back SET state = ?3 WHERE episode = ?1 AND target = ?2 AND state = 'sending'",
                params![episode, target, if sent { "sent" } else { "due" }],
            )?;
            Ok(())
        })
        .await
    }

    /// At a start: a message a stopped process was sending may or may not have gone, so it is sent again.
    pub async fn reset_away_back(&self) -> Result<usize> {
        self.call(move |c| Ok(c.execute("UPDATE away_back SET state = 'due' WHERE state = 'sending'", [])?)).await
    }

    /// A message claimed before `cutoff` whose sender never settled it (its process died) is due again: the lease (#68).
    pub async fn reset_stale_away_back(&self, cutoff: DateTime<Utc>) -> Result<usize> {
        self.call(move |c| {
            Ok(c.execute("UPDATE away_back SET state = 'due' WHERE state = 'sending' AND julianday(at) < julianday(?1)", params![cutoff])?)
        })
        .await
    }

    /// The state of `target`'s message for `episode`: `due`, `sending` or `sent`; none when it was never asked for.
    pub async fn away_back_state(&self, episode: &str, target: &str) -> Result<Option<String>> {
        let (episode, target) = (episode.to_string(), target.to_string());
        self.call(move |c| {
            Ok(c.query_row("SELECT state FROM away_back WHERE episode = ?1 AND target = ?2", params![episode, target], |r| r.get(0))
                .optional()?)
        })
        .await
    }

    /// Record a return, once, and make its greeting due for `targets`, in one transaction: either both are written or
    /// neither, so a stop or an error between them never leaves a return with nobody to greet (the next pass tries
    /// both again). True when this call recorded the return. A return that waited on nothing is cleared at once.
    pub async fn record_return(&self, r: Return, targets: Vec<String>) -> Result<bool> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let cleared = if r.waiting == 0 { Some(r.returned_at) } else { None };
            let recorded = tx.execute(
                "INSERT INTO away_returns (episode, returned_at, waiting, away_ms, cleared_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT DO NOTHING",
                params![
                    r.episode,
                    r.returned_at,
                    i64::try_from(r.waiting).unwrap_or(i64::MAX),
                    i64::try_from(r.away_ms).unwrap_or(i64::MAX),
                    cleared
                ],
            )? > 0;
            if recorded {
                for t in &targets {
                    tx.execute(
                        "INSERT INTO away_back (episode, target, state, at) VALUES (?1, ?2, 'due', ?3) ON CONFLICT DO NOTHING",
                        params![r.episode, t, r.returned_at],
                    )?;
                }
            }
            tx.commit()?;
            Ok(recorded)
        })
        .await
    }

    /// Whether the return of `episode` is recorded.
    pub async fn has_return(&self, episode: &str) -> Result<bool> {
        let episode = episode.to_string();
        self.call(move |c| {
            Ok(c.query_row("SELECT 1 FROM away_returns WHERE episode = ?1", params![episode], |_| Ok(())).optional()?.is_some())
        })
        .await
    }

    /// The returns whose rows have not all been cleared yet.
    pub async fn open_returns(&self) -> Result<Vec<Return>> {
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT episode, returned_at, waiting, away_ms, cleared_at FROM away_returns WHERE cleared_at IS NULL ORDER BY returned_at",
            )?;
            let rows = q.query_map([], |r| {
                Ok(Return {
                    episode: r.get(0)?,
                    returned_at: r.get(1)?,
                    waiting: usize::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
                    away_ms: u64::try_from(r.get::<_, i64>(3)?).unwrap_or(0),
                    cleared_at: r.get(4)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The rows of a return are all decided: noted once. True when this call noted it.
    pub async fn clear_return(&self, episode: &str, at: DateTime<Utc>) -> Result<bool> {
        let episode = episode.to_string();
        self.call(move |c| {
            Ok(c.execute("UPDATE away_returns SET cleared_at = ?2 WHERE episode = ?1 AND cleared_at IS NULL", params![episode, at])? > 0)
        })
        .await
    }

    /// Forget records older than `before`: nothing needs a return after the list has been seen and a while has passed.
    pub async fn prune_away(&self, before: DateTime<Utc>) -> Result<()> {
        self.call(move |c| {
            c.execute("DELETE FROM away_back WHERE at < ?1", params![before])?;
            c.execute("DELETE FROM away_returns WHERE returned_at < ?1", params![before])?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[tokio::test]
    async fn a_back_message_moves_due_to_sending_to_sent_once_and_a_failed_post_makes_it_due_again() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        s.add_away_back("e1", vec!["slack".into(), "macos".into()], now).await.expect("add");
        s.add_away_back("e1", vec!["slack".into(), "telegram".into()], now).await.expect("again keeps what is there");
        assert_eq!(s.due_away_back("e1").await.expect("due"), ["macos", "slack", "telegram"]);
        assert!(s.claim_away_back("e1", "slack", now).await.expect("claim"));
        assert!(!s.claim_away_back("e1", "slack", now).await.expect("again"), "the second asker does nothing");
        assert!(
            !s.claim_away_back("e1", "pager", now).await.expect("never asked for"),
            "a target that was not greeted when it was recorded"
        );
        assert!(!s.claim_away_back("e2", "slack", now).await.expect("other period"));
        s.finish_away_back("e1", "slack", false).await.expect("failed post");
        assert_eq!(s.away_back_state("e1", "slack").await.expect("read").as_deref(), Some("due"));
        assert!(s.claim_away_back("e1", "slack", now).await.expect("claim again"));
        s.finish_away_back("e1", "slack", true).await.expect("sent");
        assert_eq!(s.away_back_state("e1", "slack").await.expect("read").as_deref(), Some("sent"));
        assert!(!s.claim_away_back("e1", "slack", now).await.expect("never again once sent"));
        s.finish_away_back("e1", "slack", false).await.expect("a late failure cannot undo a send");
        assert_eq!(s.away_back_state("e1", "slack").await.expect("read").as_deref(), Some("sent"));
        assert_eq!(s.away_back_state("e1", "pager").await.expect("read"), None);
    }

    #[tokio::test]
    async fn a_start_puts_back_what_a_crash_cut_off_and_nothing_else() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        s.add_away_back("e1", vec!["slack".into(), "telegram".into(), "macos".into()], now).await.expect("add");
        assert!(s.claim_away_back("e1", "slack", now).await.expect("claim"));
        assert!(s.claim_away_back("e1", "telegram", now).await.expect("claim"));
        s.finish_away_back("e1", "telegram", true).await.expect("sent");
        assert_eq!(s.reset_away_back().await.expect("reset"), 1, "only the one that was being sent");
        assert_eq!(s.due_away_back("e1").await.expect("due"), ["macos", "slack"]);
        assert_eq!(s.away_back_state("e1", "telegram").await.expect("read").as_deref(), Some("sent"));
    }

    #[tokio::test]
    async fn a_return_is_recorded_once_and_cleared_once() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        let r = |waiting| Return { episode: "e1".into(), returned_at: now, waiting, away_ms: 5_000, cleared_at: None };
        assert!(!s.has_return("e1").await.expect("read"));
        assert!(s.record_return(r(3), vec![]).await.expect("record"));
        assert!(s.has_return("e1").await.expect("read"));
        assert!(!s.record_return(r(9), vec![]).await.expect("again"), "once per period");
        let open = s.open_returns().await.expect("open");
        assert_eq!((open.len(), open[0].waiting, open[0].away_ms), (1, 3, 5_000));
        assert!(s.clear_return("e1", now + Duration::minutes(4)).await.expect("clear"));
        assert!(!s.clear_return("e1", now + Duration::minutes(5)).await.expect("twice"));
        assert!(s.open_returns().await.expect("open").is_empty());
        // Nothing waited: it is cleared at once and never open.
        let mut empty = r(0);
        empty.episode = "e2".into();
        assert!(s.record_return(empty, vec![]).await.expect("record"));
        assert!(s.open_returns().await.expect("open").is_empty());
    }

    #[tokio::test]
    async fn a_return_and_its_greetings_are_written_together_or_not_at_all() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        let r = Return { episode: "e1".into(), returned_at: now, waiting: 2, away_ms: 1, cleared_at: None };
        // A second write that fails halfway: the return must not be left behind without its greeting.
        s.call(|c| {
            c.execute_batch(
                "CREATE TRIGGER poison BEFORE INSERT ON away_back WHEN NEW.target = 'poison' BEGIN SELECT RAISE(ABORT, 'no'); END;",
            )?;
            Ok(())
        })
        .await
        .expect("trigger");
        assert!(s.record_return(r.clone(), vec!["slack".into(), "poison".into()]).await.is_err());
        assert!(!s.has_return("e1").await.expect("read"), "not recorded: the next pass tries both again");
        assert_eq!(s.away_back_state("e1", "slack").await.expect("read"), None, "and no greeting is left half-made");
        assert!(s.record_return(r.clone(), vec!["slack".into(), "macos".into()]).await.expect("both"));
        assert_eq!(s.due_away_back("e1").await.expect("due"), ["macos", "slack"]);
        assert!(!s.record_return(r, vec!["telegram".into()]).await.expect("again"), "once: a second asker adds nothing");
        assert_eq!(s.away_back_state("e1", "telegram").await.expect("read"), None);
    }

    #[tokio::test]
    async fn old_records_are_pruned() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        s.add_away_back("old", vec!["slack".into()], now - Duration::days(10)).await.expect("add");
        s.add_away_back("new", vec!["slack".into()], now).await.expect("add");
        s.record_return(
            Return { episode: "old".into(), returned_at: now - Duration::days(10), waiting: 2, away_ms: 1, cleared_at: None },
            vec![],
        )
        .await
        .expect("record");
        s.prune_away(now - Duration::days(7)).await.expect("prune");
        assert_eq!(s.away_back_state("old", "slack").await.expect("read"), None);
        assert_eq!(s.away_back_state("new", "slack").await.expect("read").as_deref(), Some("due"));
        assert!(s.open_returns().await.expect("open").is_empty());
    }
}
