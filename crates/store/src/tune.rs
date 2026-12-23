//! Suggested settings (#14 slice 5) and the run records they are judged
//! from. Statuses change only by compare-and-set; at most one suggestion per
//! automation and facet is open at a time (a unique index).

use chrono::{DateTime, Utc};
use hangar_core::model::Run;
use hangar_core::tune::{Suggestion, SuggestionStatus, TooEarly};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{json, placeholders, to_json, vocab};
use crate::{Result, Store, StoreError};

const COLUMNS: &str =
    "id, automation_id, facet, from_value, to_value, runs, evidence, days, cost_usd, status, reason, created_at, decided_at";

fn from_row(r: &Row<'_>) -> rusqlite::Result<Suggestion> {
    Ok(Suggestion {
        id: r.get("id")?,
        automation_id: r.get("automation_id")?,
        facet: r.get("facet")?,
        from: r.get("from_value")?,
        to: r.get("to_value")?,
        runs: r.get("runs")?,
        evidence: json(r, "evidence")?,
        days: r.get("days")?,
        cost_usd: r.get("cost_usd")?,
        status: vocab(r, "status")?,
        reason: r.get("reason")?,
        created_at: r.get("created_at")?,
        decided_at: r.get("decided_at")?,
    })
}

/// A run and what it left behind besides its findings.
#[derive(Debug, Clone)]
pub struct RunYield {
    pub run: Run,
    pub items: usize,
    pub drafts: usize,
}

impl RunYield {
    /// It left nothing: no finding, item or draft (an `auto` action is a draft too).
    pub fn is_empty(&self) -> bool {
        self.run.findings.is_empty() && self.items == 0 && self.drafts == 0
    }
}

impl Store {
    /// Save a new suggestion. `false` when one for the same automation and
    /// facet is already open (the unique index decides, so two checks at
    /// once make one).
    /// Change what a pending suggestion would write (`to`), only while it is still pending. True when it was.
    pub async fn set_suggestion_to(&self, id: &str, to: &str) -> Result<bool> {
        let (id, to) = (id.to_string(), to.to_string());
        self.call(move |c| {
            Ok(c.execute("UPDATE suggestions SET to_value = ?2 WHERE id = ?1 AND status = 'pending'", rusqlite::params![id, to])? == 1)
        })
        .await
    }

    pub async fn add_suggestion(&self, s: Suggestion) -> Result<bool> {
        self.call(move |c| {
            let n = c.execute(
                &format!("INSERT OR IGNORE INTO suggestions ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"),
                params![
                    s.id,
                    s.automation_id,
                    s.facet,
                    s.from,
                    s.to,
                    s.runs,
                    to_json(&s.evidence),
                    s.days,
                    s.cost_usd,
                    s.status.as_str(),
                    s.reason,
                    s.created_at,
                    s.decided_at
                ],
            )?;
            Ok(n == 1)
        })
        .await
    }

    pub async fn get_suggestion(&self, id: &str) -> Result<Suggestion> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row(&format!("SELECT {COLUMNS} FROM suggestions WHERE id = ?"), [&id], from_row)
                .optional()?
                .ok_or_else(|| StoreError::NotFound(format!("suggestion {id}")))
        })
        .await
    }

    /// Suggestions, newest first: one automation's or all, in any of
    /// `statuses` (empty: every status).
    pub async fn suggestions(&self, automation_id: Option<&str>, statuses: &[SuggestionStatus]) -> Result<Vec<Suggestion>> {
        let a = automation_id.map(str::to_string);
        let st: Vec<String> = statuses.iter().map(|s| s.as_str().to_string()).collect();
        self.call(move |c| {
            let mut sql = format!("SELECT {COLUMNS} FROM suggestions WHERE (?1 IS NULL OR automation_id = ?1)");
            if !st.is_empty() {
                sql.push_str(&format!(" AND status IN ({})", placeholders(st.len())));
            }
            sql.push_str(" ORDER BY created_at DESC, id DESC");
            let mut args: Vec<rusqlite::types::Value> = vec![a.map_or(rusqlite::types::Value::Null, rusqlite::types::Value::Text)];
            args.extend(st.into_iter().map(rusqlite::types::Value::Text));
            let mut q = c.prepare(&sql)?;
            Ok(q.query_map(rusqlite::params_from_iter(args), from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Move a suggestion from `from` to `to`, only if it is still `from`.
    /// Leaving `pending` stamps `decided_at`; going back to it clears it. A move that brings no
    /// reason drops an old one (an apply failure's text must not become a later decision's).
    pub async fn transition_suggestion(
        &self,
        id: &str,
        from: SuggestionStatus,
        to: SuggestionStatus,
        reason: Option<String>,
    ) -> Result<bool> {
        let now = self.now();
        let id = id.to_string();
        self.call(move |c| {
            let decided = (to != SuggestionStatus::Pending).then_some(now);
            let n = c.execute(
                "UPDATE suggestions SET status = ?3, reason = CASE WHEN ?4 IS NOT NULL THEN ?4 WHEN ?3 = 'pending' THEN reason ELSE NULL END, decided_at = ?5 WHERE id = ?1 AND status = ?2",
                params![id, from.as_str(), to.as_str(), reason, decided],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// An automation's real runs started by its schedule since `since`
    /// (never eval runs), newest first, with what each left behind.
    pub async fn scheduled_yields(&self, automation_id: &str, since: DateTime<Utc>) -> Result<Vec<RunYield>> {
        self.yields(automation_id, since, true).await
    }

    /// An automation's real runs from any trigger since `since` (never eval
    /// runs), newest first, with what each left behind (#14 slice 11).
    pub async fn run_yields(&self, automation_id: &str, since: DateTime<Utc>) -> Result<Vec<RunYield>> {
        self.yields(automation_id, since, false).await
    }

    async fn yields(&self, automation_id: &str, since: DateTime<Utc>, scheduled: bool) -> Result<Vec<RunYield>> {
        let a = automation_id.to_string();
        self.call(move |c| {
            let mut q = c.prepare(&format!(
                "SELECT {}, (SELECT count(*) FROM action_items i WHERE i.run_id = runs.id) AS n_items,
                        (SELECT count(*) FROM drafts d WHERE d.run_id = runs.id) AS n_drafts
                 FROM runs WHERE automation_id = ?1 AND (?3 = 0 OR trigger = 'schedule') AND kind = 'real' AND created_at >= ?2
                 ORDER BY created_at DESC, id DESC",
                crate::runs::COLUMNS
            ))?;
            let rows = q.query_map(params![a, since, scheduled], |r| {
                Ok(RunYield {
                    run: crate::runs::from_row(r)?,
                    items: r.get::<_, i64>("n_items")?.try_into().unwrap_or(0),
                    drafts: r.get::<_, i64>("n_drafts")?.try_into().unwrap_or(0),
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The owner's own manual starts of an automation since `since`, newest first (#77): real runs of the
    /// `manual` trigger with no case and no event whose creation Hangar audited as the owner's, made in the app (`run.queued` by
    /// `me` with `via: ui`, which only the app's Run button writes: `hangar run` says `cli`, so a crontab line never counts). A re-run, a retry (trigger `retry`), an eval,
    /// a twin, a try of a draft, a scheduled, event or automatic run is never among them.
    pub async fn manual_starts(&self, automation_id: &str, since: DateTime<Utc>) -> Result<Vec<Run>> {
        let a = automation_id.to_string();
        self.call(move |c| {
            let mut q = c.prepare(&format!(
                "SELECT {} FROM runs WHERE automation_id = ?1 AND kind = 'real' AND trigger = 'manual'
                   AND case_id IS NULL AND event IS NULL AND created_at >= ?2
                   AND EXISTS (SELECT 1 FROM audit a WHERE a.subject = 'run:' || runs.id AND a.action = 'run.queued' AND a.actor = 'me'
                        AND json_extract(a.detail, '$.via') = 'ui')
                 ORDER BY created_at DESC, id DESC",
                crate::runs::COLUMNS
            ))?;
            let rows = q.query_map(params![a, since], crate::runs::from_row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The real runs of automations other than `automation_id` that finished in `[from, to]`, oldest first, as the
    /// automation and the time (#77). One range over `finished_at` (migration 49).
    pub async fn finished_in(&self, automation_id: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Vec<(String, DateTime<Utc>)>> {
        let a = automation_id.to_string();
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT automation_id, finished_at FROM runs WHERE kind = 'real' AND automation_id <> ?1 AND finished_at >= ?2 AND finished_at <= ?3
                 ORDER BY finished_at",
            )?;
            let rows = q.query_map(params![a, from, to], |r| Ok((r.get::<_, String>(0)?, r.get::<_, DateTime<Utc>>(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Whether any real run of the automation created in `[since, before)`
    /// left a finding, an item or a draft.
    pub async fn found_between(&self, automation_id: &str, since: DateTime<Utc>, before: DateTime<Utc>) -> Result<bool> {
        let a = automation_id.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM runs WHERE automation_id = ?1 AND kind = 'real' AND created_at >= ?2 AND created_at < ?3
                   AND (findings <> '[]' OR EXISTS (SELECT 1 FROM action_items i WHERE i.run_id = runs.id)
                        OR EXISTS (SELECT 1 FROM drafts d WHERE d.run_id = runs.id)))",
                params![a, since, before],
                |r| r.get::<_, bool>(0),
            )?)
        })
        .await
    }

    /// The ids of runs that tripped (#2) since `since`, from the audit log.
    pub async fn tripped_since(&self, since: DateTime<Utc>) -> Result<std::collections::HashSet<String>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT subject FROM audit WHERE action = 'run.tripped' AND at >= ?1")?;
            let rows = q.query_map(params![since], |r| r.get::<_, String>(0))?;
            Ok(rows.filter_map(|s| s.ok().and_then(|s| s.strip_prefix("run:").map(str::to_string))).collect())
        })
        .await
    }
}

impl Store {
    /// The owner said this case reminder came too early (#14 slice 6): in one
    /// transaction the item is dropped with `reason`, only while it is still
    /// unresolved (compare-and-set), and the click is recorded. `false` when
    /// the item was already resolved (nothing written).
    pub async fn record_too_early(&self, row: TooEarly, reason: String) -> Result<bool> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let changed = tx.execute(
                "UPDATE action_items SET status = 'dropped', drop_reason = ?2, resolved_at = ?3, updated_at = ?3
                 WHERE id = ?1 AND status IN ('open', 'in_progress', 'blocked')",
                params![row.item_id, reason, row.at],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO reminder_feedback (item_id, case_id, automation_id, after_days, at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![row.item_id, row.case_id, row.automation_id, row.after_days, row.at],
            )?;
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// An automation's "Too early" clicks since `since`, newest first.
    pub async fn too_early(&self, automation_id: &str, since: DateTime<Utc>) -> Result<Vec<TooEarly>> {
        let id = automation_id.to_string();
        self.call(move |c| {
            let mut st = c.prepare(
                "SELECT item_id, case_id, automation_id, after_days, at FROM reminder_feedback
                 WHERE automation_id = ?1 AND at >= ?2 ORDER BY at DESC",
            )?;
            let rows = st.query_map(params![id, since], |r| {
                Ok(TooEarly { item_id: r.get(0)?, case_id: r.get(1)?, automation_id: r.get(2)?, after_days: r.get(3)?, at: r.get(4)? })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        })
        .await
    }
}
