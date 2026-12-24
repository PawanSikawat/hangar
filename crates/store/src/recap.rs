//! The weekly recap (#79): what a week held, counted from Hangar's own records, and the record of which recaps were
//! sent. "Once" is the database's: a row per week and target, claimed by an insert that does nothing when the row is
//! there, and the caller sends only when its own insert (or its own compare-and-set from `retry`) took the row
//! (AGENTS.md, rule 8). A post that failed is `retry` and is claimed again after a wait; a start puts back what a
//! crash cut off, so it is at-least-once, like the digests.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::{Result, Store};

/// What a week held, as counted in the records.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WeekCounts {
    /// Real runs created in the week (evals, trials and shadow tries are not Hangar's work for the owner).
    pub runs: u32,
    /// Drafts that went out, decided in the week, by the owner.
    pub sent_by_you: u32,
    /// Drafts that went out on their own: policy `auto` earned (not a shadow draft), or a countdown nobody stopped.
    pub sent_on_own: u32,
    /// Cases closed in the week.
    pub closed: u32,
    /// The known cost of the AI-tool calls made in the week; none when no call reported one.
    pub spend_usd: Option<f64>,
}

fn n(c: &rusqlite::Connection, sql: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> rusqlite::Result<u32> {
    c.query_row(sql, params![from, to], |r| r.get::<_, i64>(0)).map(|v| u32::try_from(v).unwrap_or(u32::MAX))
}

/// A draft that went out on its own, as the Inbox's "Decided" tab and Today read it.
const ON_OWN: &str =
    "((policy = 'auto' AND shadow = 0) OR id IN (SELECT draft_id FROM send_countdowns WHERE state IN ('sent', 'undone', 'undone_off')))";

impl Store {
    /// What happened between `from` (inclusive) and `to` (exclusive).
    pub async fn week_counts(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<WeekCounts> {
        self.call(move |c| {
            let runs = n(
                c,
                "SELECT count(*) FROM runs WHERE kind = 'real' AND julianday(created_at) >= julianday(?1) AND julianday(created_at) < julianday(?2)",
                from,
                to,
            )?;
            let sent = |own: &str| {
                n(
                    c,
                    &format!(
                        "SELECT count(*) FROM drafts WHERE status IN ('sent', 'drafted') AND decided_at IS NOT NULL
                           AND julianday(decided_at) >= julianday(?1) AND julianday(decided_at) < julianday(?2) AND {own}"
                    ),
                    from,
                    to,
                )
            };
            let sent_on_own = sent(ON_OWN)?;
            let sent_by_you = sent(&format!("NOT {ON_OWN}"))?;
            let closed = n(
                c,
                "SELECT count(*) FROM cases WHERE closed IS NOT NULL
                   AND julianday(json_extract(closed, '$.at')) >= julianday(?1) AND julianday(json_extract(closed, '$.at')) < julianday(?2)",
                from,
                to,
            )?;
            let spend_usd = c.query_row(
                "SELECT sum(cost_usd) FROM spend WHERE cost_usd IS NOT NULL AND status != 'skipped'
                   AND julianday(at) >= julianday(?1) AND julianday(at) < julianday(?2)",
                params![from, to],
                |r| r.get::<_, Option<f64>>(0),
            )?;
            Ok(WeekCounts { runs, sent_by_you, sent_on_own, closed, spend_usd: spend_usd.map(|v| (v * 100.0).round() / 100.0) })
        })
        .await
    }

    /// The date of the oldest real run: a recap has nothing to compare with before it.
    pub async fn first_run_at(&self) -> Result<Option<DateTime<Utc>>> {
        self.call(|c| {
            Ok(c.query_row("SELECT created_at FROM runs WHERE kind = 'real' ORDER BY julianday(created_at) LIMIT 1", [], |r| r.get(0))
                .optional()?)
        })
        .await
    }

    /// Take `target`'s recap for `week` to send it: true when this call inserted the row, or moved it from `retry` to
    /// `sending` because its wait (`retry_before`) is over; false when it was sent, skipped, refused, is being sent
    /// elsewhere, or waits for its retry.
    pub async fn claim_recap(&self, week: &str, target: &str, at: DateTime<Utc>, retry_before: DateTime<Utc>) -> Result<bool> {
        let (week, target) = (week.to_string(), target.to_string());
        self.call(move |c| {
            let inserted = c.execute(
                "INSERT INTO recaps (week, target, state, at) VALUES (?1, ?2, 'sending', ?3) ON CONFLICT DO NOTHING",
                params![week, target, at],
            )?;
            if inserted > 0 {
                return Ok(true);
            }
            Ok(c.execute(
                "UPDATE recaps SET state = 'sending', at = ?3 WHERE week = ?1 AND target = ?2 AND state = 'retry' AND julianday(at) <= julianday(?4)",
                params![week, target, at, retry_before],
            )? > 0)
        })
        .await
    }

    /// Settle a claimed recap: `sent`, `refused` (the target said no for good) or `retry` (it failed and may be tried again).
    pub async fn finish_recap(&self, week: &str, target: &str, state: &str, at: DateTime<Utc>) -> Result<()> {
        let (week, target, state) = (week.to_string(), target.to_string(), state.to_string());
        self.call(move |c| {
            c.execute(
                "UPDATE recaps SET state = ?3, at = ?4 WHERE week = ?1 AND target = ?2 AND state = 'sending'",
                params![week, target, state, at],
            )?;
            Ok(())
        })
        .await
    }

    /// Record that `week` is not to be sent (the owner picked the day during it): once, and never over a row that is there.
    pub async fn skip_recap(&self, week: &str, target: &str, at: DateTime<Utc>) -> Result<()> {
        let (week, target) = (week.to_string(), target.to_string());
        self.call(move |c| {
            c.execute(
                "INSERT INTO recaps (week, target, state, at) VALUES (?1, ?2, 'skipped', ?3) ON CONFLICT DO NOTHING",
                params![week, target, at],
            )?;
            Ok(())
        })
        .await
    }

    /// At a start: a recap a stopped process was sending may or may not have gone, so it is tried again.
    pub async fn reset_recaps(&self) -> Result<usize> {
        self.call(|c| Ok(c.execute("UPDATE recaps SET state = 'retry' WHERE state = 'sending'", [])?)).await
    }

    /// The state of `target`'s recap for `week`; none when it was never claimed.
    pub async fn recap_state(&self, week: &str, target: &str) -> Result<Option<String>> {
        let (week, target) = (week.to_string(), target.to_string());
        self.call(move |c| {
            Ok(c.query_row("SELECT state FROM recaps WHERE week = ?1 AND target = ?2", params![week, target], |r| r.get(0)).optional()?)
        })
        .await
    }
}
