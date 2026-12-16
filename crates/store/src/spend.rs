//! The spend ledger (#5): one row per AI-tool call Hangar makes, reserved
//! before the call and settled after it, so caps see calls in flight.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use crate::{Result, Store};

/// One AI-tool call's spend.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpendRow {
    pub id: String,
    pub at: DateTime<Utc>,
    /// `YYYY-MM` in local time, fixed when the row is written.
    pub period: String,
    /// `run`, `triage`, `describe`, `analyse`, `resolve`, `deliver`, `verify`.
    pub kind: String,
    pub automation_id: Option<String>,
    pub run_id: Option<String>,
    pub tool: Option<String>,
    /// `pending` (the call is going), `done`, `unknown` (no cost was seen), `skipped` (refused by a cap).
    pub status: String,
    /// What the call may spend at most, counted while its cost is unknown.
    pub reserved: f64,
    pub cost_usd: Option<f64>,
    pub tokens: Option<u64>,
}

/// A cap a reservation is checked against: the home (`None`) or an automation.
#[derive(Debug, Clone, PartialEq)]
pub struct Cap {
    pub automation_id: Option<String>,
    pub monthly_usd: f64,
}

/// Spend in one period, by scope.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Totals {
    /// Known cost plus reservations of calls whose cost is not known.
    pub usd: f64,
    pub tokens: u64,
    pub calls: usize,
    /// Calls that reported no cost (tools without dollars, or killed).
    pub unknown: usize,
    pub skipped: usize,
}

const SUM: &str = "coalesce(sum(CASE WHEN status = 'skipped' THEN 0 ELSE coalesce(cost_usd, reserved) END), 0), coalesce(sum(tokens), 0), \
    count(CASE WHEN status != 'skipped' THEN 1 END), count(CASE WHEN status != 'skipped' AND cost_usd IS NULL THEN 1 END), count(CASE WHEN status = 'skipped' THEN 1 END)";

fn totals(c: &rusqlite::Connection, period: &str, automation: Option<&str>) -> rusqlite::Result<Totals> {
    let row = |r: &rusqlite::Row<'_>| {
        Ok(Totals {
            usd: r.get(0)?,
            tokens: r.get::<_, i64>(1)?.max(0) as u64,
            calls: r.get::<_, i64>(2)? as usize,
            unknown: r.get::<_, i64>(3)? as usize,
            skipped: r.get::<_, i64>(4)? as usize,
        })
    };
    match automation {
        Some(a) => c.query_row(&format!("SELECT {SUM} FROM spend WHERE period = ?1 AND automation_id = ?2"), params![period, a], row),
        None => c.query_row(&format!("SELECT {SUM} FROM spend WHERE period = ?1"), params![period], row),
    }
}

impl Store {
    /// Reserve a call: atomically, check each cap (its period's spend so far
    /// must be under it), then record the row as `pending`. Returns the cap
    /// that refused it, with what was spent, when one did (nothing is written).
    /// `check: false` records without checking (calls a cap never stops).
    pub async fn reserve(&self, row: SpendRow, caps: Vec<Cap>, check: bool) -> Result<Option<(Cap, f64)>> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if check {
                // Only the home's cap and the row's own automation's apply.
                for cap in caps.iter().filter(|c| c.automation_id.is_none() || c.automation_id == row.automation_id) {
                    let spent = totals(&tx, &row.period, cap.automation_id.as_deref())?.usd;
                    if spent >= cap.monthly_usd {
                        return Ok(Some((cap.clone(), spent)));
                    }
                }
            }
            tx.execute(
                "INSERT INTO spend (id, at, period, kind, automation_id, run_id, tool, status, reserved, cost_usd, tokens) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![row.id, row.at, row.period, row.kind, row.automation_id, row.run_id, row.tool, row.status, row.reserved, row.cost_usd, row.tokens.map(|t| t as i64)],
            )?;
            tx.commit()?;
            Ok(None)
        })
        .await
    }

    /// What the home's (or an automation's) caps leave this period: `None`
    /// when no cap applies.
    pub async fn remaining(&self, period: &str, caps: Vec<Cap>) -> Result<Option<f64>> {
        let period = period.to_string();
        self.call(move |c| {
            let mut left: Option<f64> = None;
            for cap in &caps {
                let spent = totals(c, &period, cap.automation_id.as_deref())?.usd;
                let l = (cap.monthly_usd - spent).max(0.0);
                left = Some(left.map_or(l, |x: f64| x.min(l)));
            }
            Ok(left)
        })
        .await
    }

    /// Settle a reserved call with what it cost (`done`), or as `unknown`.
    pub async fn settle_spend(&self, id: &str, cost_usd: Option<f64>, tokens: Option<u64>) -> Result<()> {
        let id = id.to_string();
        self.call(move |c| {
            let status = if cost_usd.is_some() { "done" } else { "unknown" };
            c.execute(
                "UPDATE spend SET status = ?2, cost_usd = ?3, tokens = ?4 WHERE id = ?1",
                params![id, status, cost_usd, tokens.map(|t| t as i64)],
            )?;
            Ok(())
        })
        .await
    }

    /// At startup: calls a stop interrupted become `unknown`, still counted
    /// at what they reserved.
    pub async fn settle_interrupted_spend(&self) -> Result<usize> {
        self.call(|c| Ok(c.execute("UPDATE spend SET status = 'unknown' WHERE status = 'pending'", [])?)).await
    }

    /// Spend in a period, for the home (`None`) or one automation.
    pub async fn spend_totals(&self, period: &str, automation: Option<&str>) -> Result<Totals> {
        let (p, a) = (period.to_string(), automation.map(String::from));
        self.call(move |c| Ok(totals(c, &p, a.as_deref())?)).await
    }

    /// Spend in a period grouped by `automation_id`, `tool` or `kind`.
    pub async fn spend_by(&self, period: &str, by: &'static str) -> Result<Vec<(String, Totals)>> {
        let p = period.to_string();
        self.call(move |c| {
            let col = match by {
                "tool" => "tool",
                "kind" => "kind",
                _ => "automation_id",
            };
            let mut st =
                c.prepare(&format!("SELECT coalesce({col}, ''), {SUM} FROM spend WHERE period = ?1 GROUP BY 1 ORDER BY 2 DESC, 1"))?;
            let rows = st
                .query_map([&p], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        Totals {
                            usd: r.get(1)?,
                            tokens: r.get::<_, i64>(2)?.max(0) as u64,
                            calls: r.get::<_, i64>(3)? as usize,
                            unknown: r.get::<_, i64>(4)? as usize,
                            skipped: r.get::<_, i64>(5)? as usize,
                        },
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// One row, for tests and the run page.
    pub async fn spend_row(&self, id: &str) -> Result<Option<SpendRow>> {
        let id = id.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT id, at, period, kind, automation_id, run_id, tool, status, reserved, cost_usd, tokens FROM spend WHERE id = ?",
                [&id],
                |r| {
                    Ok(SpendRow {
                        id: r.get(0)?,
                        at: r.get(1)?,
                        period: r.get(2)?,
                        kind: r.get(3)?,
                        automation_id: r.get(4)?,
                        run_id: r.get(5)?,
                        tool: r.get(6)?,
                        status: r.get(7)?,
                        reserved: r.get(8)?,
                        cost_usd: r.get(9)?,
                        tokens: r.get::<_, Option<i64>>(10)?.map(|t| t.max(0) as u64),
                    })
                },
            )
            .optional()?)
        })
        .await
    }
}
