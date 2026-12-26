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
    /// What was spent: known cost, plus the reservation of every settled call that reported none. Never what calls
    /// still going hold (`held`).
    pub usd: f64,
    pub tokens: u64,
    pub calls: usize,
    /// Calls that reported no cost (tools without dollars, or killed).
    pub unknown: usize,
    pub skipped: usize,
    /// What calls still going have reserved: not spent, but kept back from other calls until they settle.
    pub held: f64,
}

/// What a reservation came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Reservation {
    /// Reserved this much (the bound the call is handed).
    Held(f64),
    /// A cap's month is spent: `(cap, spent)`. Nothing was written.
    Spent(Cap, f64),
    /// The month is not spent, but calls still going hold what this one needs: wait for one to settle.
    Full { cap: Cap, spent: f64, held: f64 },
}

/// The least a call without a cap of its own is handed (USD). Claude checks its budget between turns, so a smaller
/// share stops the run on its first turn (a real run with $0.05 stopped at $0.11). A month with less left than this
/// counts as spent; a share that is free only in part waits for more room.
pub const MIN_SHARE_USD: f64 = 0.25;

const SUM: &str = "coalesce(sum(CASE WHEN status IN ('skipped', 'pending') THEN 0 ELSE coalesce(cost_usd, reserved) END), 0), coalesce(sum(tokens), 0), \
    count(CASE WHEN status != 'skipped' THEN 1 END), count(CASE WHEN status != 'skipped' AND cost_usd IS NULL THEN 1 END), count(CASE WHEN status = 'skipped' THEN 1 END), \
    coalesce(sum(CASE WHEN status = 'pending' THEN reserved ELSE 0 END), 0)";

fn totals(c: &rusqlite::Connection, period: &str, automation: Option<&str>) -> rusqlite::Result<Totals> {
    let row = |r: &rusqlite::Row<'_>| {
        Ok(Totals {
            usd: r.get(0)?,
            tokens: r.get::<_, i64>(1)?.max(0) as u64,
            calls: r.get::<_, i64>(2)? as usize,
            unknown: r.get::<_, i64>(3)? as usize,
            skipped: r.get::<_, i64>(4)? as usize,
            held: r.get(5)?,
        })
    };
    match automation {
        Some(a) => c.query_row(&format!("SELECT {SUM} FROM spend WHERE period = ?1 AND automation_id = ?2"), params![period, a], row),
        None => c.query_row(&format!("SELECT {SUM} FROM spend WHERE period = ?1"), params![period], row),
    }
}

/// The caps that apply to a row: the home's and its own automation's.
fn applicable<'a>(caps: &'a [Cap], row: &'a SpendRow) -> impl Iterator<Item = &'a Cap> {
    caps.iter().filter(|c| c.automation_id.is_none() || c.automation_id == row.automation_id)
}

fn insert(tx: &rusqlite::Transaction<'_>, row: &SpendRow) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO spend (id, at, period, kind, automation_id, run_id, tool, status, reserved, cost_usd, tokens) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![row.id, row.at, row.period, row.kind, row.automation_id, row.run_id, row.tool, row.status, row.reserved, row.cost_usd, row.tokens.map(|t| t as i64)],
    )?;
    Ok(())
}

impl Store {
    /// Record a call as `pending`, atomically. With `check`, a cap whose month is spent refuses it (`Some((cap,
    /// spent))`, nothing written); what calls going hold is not spent and never refuses here (a call that reserves
    /// uses [`Store::reserve_share`]). `check: false` records without checking (calls a cap never stops).
    pub async fn reserve(&self, row: SpendRow, caps: Vec<Cap>, check: bool) -> Result<Option<(Cap, f64)>> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if check {
                for cap in applicable(&caps, &row) {
                    let spent = totals(&tx, &row.period, cap.automation_id.as_deref())?.usd;
                    if spent >= cap.monthly_usd {
                        return Ok(Some((cap.clone(), spent)));
                    }
                }
            }
            insert(&tx, &row)?;
            tx.commit()?;
            Ok(None)
        })
        .await
    }

    /// Reserve what a Claude call may spend, and record it as `pending`, in one transaction: `own` when the call has a
    /// cap of its own, else an equal share of what each cap leaves (the remainder over `slots`, the runs that may go
    /// together, and no more than is free beside calls going), never more than a cap leaves. The call is told that amount, so calls going together cannot pass a cap
    /// between them. A month that is spent, or has less than [`MIN_SHARE_USD`] left (or, for a cap smaller than that, less than the whole cap), refuses it; one whose room is held by calls going
    /// makes it wait (a share is never handed smaller than that floor).
    pub async fn reserve_share(&self, row: SpendRow, caps: Vec<Cap>, own: Option<f64>, slots: usize) -> Result<Reservation> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let mut seen = Vec::new();
            for cap in applicable(&caps, &row) {
                let t = totals(&tx, &row.period, cap.automation_id.as_deref())?;
                if t.usd >= cap.monthly_usd {
                    return Ok(Reservation::Spent(cap.clone(), t.usd));
                }
                seen.push((cap, t));
            }
            let mut amount = own;
            for (cap, t) in seen {
                let room = cap.monthly_usd - t.usd;
                // The smallest share is the floor, or the whole cap when the cap is smaller than the floor.
                let floor = MIN_SHARE_USD.min(cap.monthly_usd);
                // Too little is left for a run that can work: the month counts as spent, not as a wait.
                if room < floor - 1e-9 && own.is_none_or(|o| o > room) {
                    return Ok(Reservation::Spent(cap.clone(), t.usd));
                }
                let free = (room - t.held).max(0.0);
                let (this, fits) = match own {
                    // A cap of its own is reserved whole, as far as the month goes.
                    Some(o) => (o.min(room), t.held + o.min(room) <= room + 1e-9),
                    // A share of what is left, as much of it as is free: it waits when calls going hold most of it.
                    None => {
                        let share = (room / slots.max(1) as f64).max(floor);
                        (share.min(free), free >= floor - 1e-9 && free >= share / 2.0 - 1e-9)
                    }
                };
                if !fits {
                    return Ok(Reservation::Full { cap: cap.clone(), spent: t.usd, held: t.held });
                }
                amount = Some(amount.map_or(this, |a| a.min(this)));
            }
            let amount = amount.unwrap_or(0.0);
            insert(&tx, &SpendRow { reserved: amount, ..row })?;
            tx.commit()?;
            Ok(Reservation::Held(amount))
        })
        .await
    }

    /// What the home's (or an automation's) caps leave this period, spent only (calls going hold more): `None`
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

    /// Give a reservation back unused: a call that was reserved but never made (it was stopped, or its wait ran out
    /// as the reservation landed) is `skipped` and holds nothing. Only a `pending` row is touched.
    pub async fn release_spend(&self, id: &str) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| {
            Ok(c.execute("UPDATE spend SET status = 'skipped', reserved = 0 WHERE id = ?1 AND status = 'pending'", [&id])? == 1)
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
                            held: r.get(6)?,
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
