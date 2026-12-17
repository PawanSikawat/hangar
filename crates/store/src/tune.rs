//! Suggested settings (#14 slice 5) and the run records they are judged
//! from. Statuses change only by compare-and-set; at most one suggestion per
//! automation and facet is open at a time (a unique index).

use chrono::{DateTime, Utc};
use hangar_core::model::Run;
use hangar_core::tune::{Suggestion, SuggestionStatus};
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
    /// Leaving `pending` stamps `decided_at`; going back to it clears it.
    pub async fn transition_suggestion(
        &self,
        id: &str,
        from: SuggestionStatus,
        to: SuggestionStatus,
        reason: Option<String>,
    ) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| {
            let decided = (to != SuggestionStatus::Pending).then(Utc::now);
            let n = c.execute(
                "UPDATE suggestions SET status = ?3, reason = coalesce(?4, reason), decided_at = ?5 WHERE id = ?1 AND status = ?2",
                params![id, from.as_str(), to.as_str(), reason, decided],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// An automation's real runs started by its schedule since `since`
    /// (never eval runs), newest first, with what each left behind.
    pub async fn scheduled_yields(&self, automation_id: &str, since: DateTime<Utc>) -> Result<Vec<RunYield>> {
        let a = automation_id.to_string();
        self.call(move |c| {
            let mut q = c.prepare(&format!(
                "SELECT {}, (SELECT count(*) FROM action_items i WHERE i.run_id = runs.id) AS n_items,
                        (SELECT count(*) FROM drafts d WHERE d.run_id = runs.id) AS n_drafts
                 FROM runs WHERE automation_id = ?1 AND trigger = 'schedule' AND eval_set IS NULL AND created_at >= ?2
                 ORDER BY created_at DESC, id DESC",
                crate::runs::COLUMNS
            ))?;
            let rows = q.query_map(params![a, since], |r| {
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

    /// Whether any real run of the automation created in `[since, before)`
    /// left a finding, an item or a draft.
    pub async fn found_between(&self, automation_id: &str, since: DateTime<Utc>, before: DateTime<Utc>) -> Result<bool> {
        let a = automation_id.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM runs WHERE automation_id = ?1 AND eval_set IS NULL AND created_at >= ?2 AND created_at < ?3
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
