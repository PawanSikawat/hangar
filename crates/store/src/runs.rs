//! Runs.

use chrono::{DateTime, Utc};
use hangar_core::enums::{Closure, RunStatus};
use hangar_core::model::Run;
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};

use crate::codec::{json, json_opt, placeholders, to_json, vocab, vocab_opt};
use crate::{Result, Store, StoreError};

/// Which runs to list. Empty fields match everything.
#[derive(Debug, Clone, Default)]
pub struct RunFilter {
    pub automation_id: Option<String>,
    pub case_id: Option<String>,
    pub statuses: Vec<RunStatus>,
    pub closures: Vec<Closure>,
    pub limit: Option<usize>,
    /// Eval runs (#3) are left out unless asked for: no list of real work
    /// can forget to filter them.
    pub include_evals: bool,
    /// Only the runs of this eval set.
    pub eval_set: Option<String>,
    /// Only runs with a reported deadline.
    pub with_deadline: bool,
    /// No limit at all: a check that must see every matching run (#40 Y3-F03).
    pub uncapped: bool,
    /// Only runs created at or before this moment: a window that ends at a given run (#46).
    pub created_until: Option<DateTime<Utc>>,
    /// Only runs that finished after this moment, newest finish first: "what ended since" (#49), so a
    /// cap applies to the news itself and never hides an old run that only just finished.
    pub finished_after: Option<DateTime<Utc>>,
}

/// Ids bound in one `IN (…)` lookup.
const IDS_PER_QUERY: usize = 500;

pub(crate) const COLUMNS: &str = "id, automation_id, case_id, trigger, title, status, closure, summary, error, inputs, event, findings, cost_usd, created_at, started_at, finished_at, agent, model, tokens, steps, deadline, context, eval_set, stop, kind";

pub(crate) fn from_row(r: &Row<'_>) -> rusqlite::Result<Run> {
    Ok(Run {
        id: r.get("id")?,
        automation_id: r.get("automation_id")?,
        case_id: r.get("case_id")?,
        trigger: vocab(r, "trigger")?,
        title: r.get("title")?,
        status: vocab(r, "status")?,
        closure: vocab(r, "closure")?,
        summary: crate::codec::outside(r, "summary")?,
        error: r.get("error")?,
        inputs: json(r, "inputs")?,
        event: json_opt(r, "event")?,
        findings: json(r, "findings")?,
        cost_usd: r.get("cost_usd")?,
        created_at: r.get("created_at")?,
        started_at: r.get("started_at")?,
        finished_at: r.get("finished_at")?,
        agent: vocab_opt(r, "agent")?,
        model: r.get("model")?,
        tokens: r.get::<_, Option<i64>>("tokens")?.and_then(|t| u64::try_from(t).ok()),
        steps: json_opt(r, "steps")?.unwrap_or_default(),
        deadline: json_opt(r, "deadline")?,
        context: json_opt(r, "context")?.unwrap_or_default(),
        eval: r.get("eval_set")?,
        kind: vocab(r, "kind")?,
        stop: json_opt(r, "stop")?,
    })
}

pub(crate) fn get(c: &Connection, id: &str) -> rusqlite::Result<Option<Run>> {
    c.query_row(&format!("SELECT {COLUMNS} FROM runs WHERE id = ?"), [id], from_row).optional()
}

pub(crate) fn save(c: &Connection, run: &Run) -> rusqlite::Result<()> {
    c.execute(
        &format!(
            "INSERT INTO runs ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)
             ON CONFLICT(id) DO UPDATE SET
               case_id = excluded.case_id, title = excluded.title, status = excluded.status,
               closure = excluded.closure, summary = excluded.summary, error = excluded.error,
               findings = excluded.findings, cost_usd = excluded.cost_usd,
               agent = excluded.agent, model = excluded.model, tokens = excluded.tokens,
               steps = excluded.steps, deadline = excluded.deadline, context = excluded.context, stop = excluded.stop,
               started_at = excluded.started_at, finished_at = excluded.finished_at"
        ),
        params![
            run.id,
            run.automation_id,
            run.case_id,
            run.trigger.as_str(),
            run.title,
            run.status.as_str(),
            run.closure.as_str(),
            crate::codec::outside_raw(run.summary.as_ref()),
            run.error,
            to_json(&run.inputs),
            run.event.as_ref().map(to_json),
            to_json(&run.findings),
            run.cost_usd,
            run.created_at,
            run.started_at,
            run.finished_at,
            run.agent.map(|a| a.as_str()),
            run.model,
            run.tokens.and_then(|t| i64::try_from(t).ok()),
            to_json(&run.steps),
            run.deadline.as_ref().map(to_json),
            to_json(&run.context),
            run.eval,
            run.stop.as_ref().map(to_json),
            run.kind.as_str(),
        ],
    )?;
    Ok(())
}

impl Store {
    pub async fn save_run(&self, run: Run) -> Result<()> {
        self.call(move |c| Ok(save(c, &run)?)).await
    }

    /// Set a run's closure while its status is still `status` (the one the
    /// closure was worked out from): a run that finished meanwhile is left
    /// alone, never written back from a stale copy. Whether it was set.
    pub async fn set_run_closure(
        &self,
        id: &str,
        status: hangar_core::enums::RunStatus,
        closure: hangar_core::enums::Closure,
    ) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE runs SET closure = ?3 WHERE id = ?1 AND status = ?2",
                rusqlite::params![id, status.as_str(), closure.as_str()],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Save a run only while its stored status is not final yet (or it is
    /// not stored), in one call: a late save never overwrites a status a
    /// restart's recovery or the owner set meanwhile. Whether it saved.
    pub async fn save_run_if_open(&self, run: Run) -> Result<bool> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if get(&tx, &run.id)?.is_some_and(|r| r.status.is_terminal()) {
                return Ok(false);
            }
            save(&tx, &run)?;
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    pub async fn get_run(&self, id: &str) -> Result<Run> {
        let id = id.to_string();
        self.call(move |c| get(c, &id)?.ok_or_else(|| StoreError::NotFound(format!("run {id}")))).await
    }

    /// The runs with these ids that still exist, in one call (ids are looked
    /// up in chunks, under SQLite's limit on bound values).
    pub async fn runs_by_ids(&self, ids: Vec<String>) -> Result<std::collections::HashMap<String, Run>> {
        self.call(move |c| {
            let mut out = std::collections::HashMap::new();
            for chunk in ids.chunks(IDS_PER_QUERY) {
                let mut q = c.prepare(&format!("SELECT {COLUMNS} FROM runs WHERE id IN ({})", placeholders(chunk.len())))?;
                for r in q.query_map(params_from_iter(chunk), from_row)? {
                    let r = r?;
                    out.insert(r.id.clone(), r);
                }
            }
            Ok(out)
        })
        .await
    }

    pub async fn list_runs(&self, f: RunFilter) -> Result<Vec<Run>> {
        self.call(move |c| {
            let mut sql = format!("SELECT {COLUMNS} FROM runs WHERE 1 = 1");
            let mut args: Vec<Sql> = Vec::new();
            if let Some(set) = f.eval_set {
                sql.push_str(" AND eval_set = ?");
                args.push(Sql::Text(set));
            } else if !f.include_evals {
                sql.push_str(" AND kind = 'real'");
            }
            if let Some(a) = f.automation_id {
                sql.push_str(" AND automation_id = ?");
                args.push(Sql::Text(a));
            }
            if let Some(cid) = f.case_id {
                sql.push_str(" AND case_id = ?");
                args.push(Sql::Text(cid));
            }
            if !f.statuses.is_empty() {
                sql.push_str(&format!(" AND status IN ({})", placeholders(f.statuses.len())));
                args.extend(f.statuses.iter().map(|s| Sql::Text(s.as_str().into())));
            }
            if !f.closures.is_empty() {
                sql.push_str(&format!(" AND closure IN ({})", placeholders(f.closures.len())));
                args.extend(f.closures.iter().map(|s| Sql::Text(s.as_str().into())));
            }
            if f.with_deadline {
                sql.push_str(" AND deadline IS NOT NULL");
            }
            if let Some(until) = f.created_until {
                sql.push_str(" AND created_at <= ?");
                // Bound the way `created_at` was stored, so the two compare as the same text.
                args.push(Sql::Text(until.format("%F %T%.f%:z").to_string()));
            }
            let order = if let Some(t) = f.finished_after {
                sql.push_str(" AND finished_at IS NOT NULL AND julianday(finished_at) > julianday(?)");
                args.push(Sql::Text(t.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)));
                " ORDER BY julianday(finished_at) DESC, id DESC LIMIT ?"
            } else {
                " ORDER BY created_at DESC, id DESC LIMIT ?"
            };
            sql.push_str(order);
            args.push(Sql::Integer(if f.uncapped { -1 } else { f.limit.unwrap_or(200).min(5000) as i64 }));
            let mut stmt = c.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(args), from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Replace only a run's context (#73: a finished run's note on why it was not retried), leaving
    /// everything else of the row as it is.
    pub async fn set_run_context(&self, run_id: &str, context: hangar_core::model::RunContext) -> Result<()> {
        let run_id = run_id.to_string();
        self.call(move |c| {
            c.execute("UPDATE runs SET context = ?2 WHERE id = ?1", rusqlite::params![run_id, to_json(&context)])?;
            Ok(())
        })
        .await
    }

    /// Mark runs that were queued or running when the app stopped as failed.
    /// Returns them so the engine can attach "investigate" items.
    pub async fn fail_interrupted_runs(&self) -> Result<Vec<Run>> {
        self.fail_unfinished(None).await
    }

    /// Fail only these runs, and only those still queued or running (compare-and-set: one that finished meanwhile stays
    /// as it ended): the runs of a process that is gone, found while Hangar is running.
    pub async fn fail_interrupted_runs_of(&self, ids: Vec<String>) -> Result<Vec<Run>> {
        self.fail_unfinished(Some(ids)).await
    }

    async fn fail_unfinished(&self, only: Option<Vec<String>>) -> Result<Vec<Run>> {
        let now = self.now();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let mut out = Vec::new();
            {
                let mut stmt = tx.prepare(&format!("SELECT {COLUMNS} FROM runs WHERE status IN ('queued', 'running')"))?;
                let runs = stmt.query_map([], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
                for mut run in runs.into_iter().filter(|r| only.as_ref().is_none_or(|ids| ids.contains(&r.id))) {
                    run.status = RunStatus::Failed;
                    run.error = Some("Hangar stopped while this run was in progress.".into());
                    run.finished_at = Some(now);
                    save(&tx, &run)?;
                    out.push(run);
                }
            }
            tx.commit()?;
            Ok(out)
        })
        .await
    }
}
