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
                "SELECT count(*) FROM runs WHERE kind = 'real' AND created_at >= ?1 AND created_at < ?2",
                from,
                to,
            )?;
            let sent = |own: &str| {
                n(
                    c,
                    &format!(
                        "SELECT count(*) FROM drafts WHERE +status IN ('sent', 'drafted') AND decided_at IS NOT NULL
                           AND decided_at >= ?1 AND decided_at < ?2 AND {own}"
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
                   AND at >= ?1 AND at < ?2",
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

    /// Take `target`'s recap for `week` to send it: true when this call inserted the row, or moved it from `held` (what
    /// quiet hours or away mode held), or from `retry` once its wait (`retry_before`) is over and it has been tried
    /// fewer than `max_tries` times, to `sending`; false when it was sent, skipped, refused, is being sent elsewhere,
    /// or waits for its retry. Each claim counts as a try.
    pub async fn claim_recap(
        &self,
        week: &str,
        target: &str,
        at: DateTime<Utc>,
        retry_before: DateTime<Utc>,
        max_tries: u32,
    ) -> Result<bool> {
        let (week, target) = (week.to_string(), target.to_string());
        self.call(move |c| {
            let inserted = c.execute(
                "INSERT INTO recaps (week, target, state, at, tries) VALUES (?1, ?2, 'sending', ?3, 1) ON CONFLICT DO NOTHING",
                params![week, target, at],
            )?;
            if inserted > 0 {
                return Ok(true);
            }
            Ok(c.execute(
                "UPDATE recaps SET state = 'sending', at = ?3, tries = tries + 1
                  WHERE week = ?1 AND target = ?2 AND (state = 'held' OR (state = 'retry' AND at <= ?4 AND tries < ?5))",
                params![week, target, at, retry_before, max_tries],
            )? > 0)
        })
        .await
    }

    /// Record that `target`'s recap for `week` is owed but held by quiet hours or away mode: once, and never over a row
    /// that is there. It is what lets the send pass send it after the pick day has gone by.
    pub async fn hold_recap(&self, week: &str, target: &str, at: DateTime<Utc>) -> Result<()> {
        let (week, target) = (week.to_string(), target.to_string());
        self.call(move |c| {
            c.execute(
                "INSERT INTO recaps (week, target, state, at) VALUES (?1, ?2, 'held', ?3) ON CONFLICT DO NOTHING",
                params![week, target, at],
            )?;
            Ok(())
        })
        .await
    }

    /// Settle a claimed recap: `sent`, `refused` (the target said no for good) or `retry` (it failed and may be tried again;
    /// after its last try it is `failed`).
    pub async fn finish_recap(&self, week: &str, target: &str, state: &str, at: DateTime<Utc>, max_tries: u32) -> Result<()> {
        let (week, target, state) = (week.to_string(), target.to_string(), state.to_string());
        self.call(move |c| {
            // A recap that has used its last try is `failed`, not waiting for one more.
            c.execute(
                "UPDATE recaps SET state = CASE WHEN ?3 = 'retry' AND tries >= ?5 THEN 'failed' ELSE ?3 END, at = ?4
                  WHERE week = ?1 AND target = ?2 AND state = 'sending'",
                params![week, target, state, at, max_tries],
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

    /// A recap claimed before `cutoff` whose sender never settled it (its process died; the claim's time is `at`) is tried
    /// again: the lease of the one record (#68), for a claim that is not at a start.
    pub async fn reset_stale_recaps(&self, cutoff: DateTime<Utc>) -> Result<usize> {
        self.call(move |c| {
            Ok(c.execute("UPDATE recaps SET state = 'retry' WHERE state = 'sending' AND julianday(at) < julianday(?1)", params![cutoff])?)
        })
        .await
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
