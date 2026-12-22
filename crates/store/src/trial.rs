//! Trials of a cheaper model beside the next real runs (#14 slice 15): the
//! trial and its pairs. One running trial per automation (a unique index);
//! a pair is claimed by compare-and-set, one in flight at a time, so a burst
//! of real runs never starts more twins than the trial may run.

use chrono::{DateTime, Utc};
use hangar_core::trial::{PairState, TRIAL_MAX_TWINS, Trial, TrialOutcome, TrialPairRecord, TrialStatus};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{json_opt, to_json, vocab};
use crate::{Result, Store};

const COLUMNS: &str = "id, automation_id, model, print, status, reason, outcome, actor, started_at, ends_at, finished_at";

fn trial(r: &Row<'_>) -> rusqlite::Result<Trial> {
    Ok(Trial {
        id: r.get("id")?,
        automation_id: r.get("automation_id")?,
        model: r.get("model")?,
        print: r.get("print")?,
        status: vocab(r, "status")?,
        reason: r.get("reason")?,
        outcome: json_opt(r, "outcome")?,
        actor: r.get("actor")?,
        started_at: r.get("started_at")?,
        ends_at: r.get("ends_at")?,
        finished_at: r.get("finished_at")?,
    })
}

fn pair(r: &Row<'_>) -> rusqlite::Result<TrialPairRecord> {
    Ok(TrialPairRecord {
        trial_id: r.get("trial_id")?,
        real_run: r.get("real_run")?,
        twin_run: r.get("twin_run")?,
        state: vocab(r, "state")?,
        at: r.get("at")?,
    })
}

impl Store {
    /// Start a trial; `false` when the automation already has one running.
    pub async fn start_trial(&self, t: Trial) -> Result<bool> {
        self.call(move |c| {
            let n = c.execute(
                &format!("INSERT OR IGNORE INTO model_trials ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, 'running', NULL, NULL, ?5, ?6, ?7, NULL)"),
                params![t.id, t.automation_id, t.model, t.print, t.actor, t.started_at, t.ends_at],
            )?;
            Ok(n == 1)
        })
        .await
    }

    pub async fn get_trial(&self, id: &str) -> Result<Trial> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row(&format!("SELECT {COLUMNS} FROM model_trials WHERE id = ?"), [&id], trial)
                .optional()?
                .ok_or_else(|| crate::StoreError::NotFound(format!("trial {id}")))
        })
        .await
    }

    /// An automation's latest trial, running or not.
    pub async fn latest_trial(&self, automation_id: &str) -> Result<Option<Trial>> {
        let a = automation_id.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                &format!("SELECT {COLUMNS} FROM model_trials WHERE automation_id = ? ORDER BY started_at DESC, rowid DESC LIMIT 1"),
                [&a],
                trial,
            )
            .optional()?)
        })
        .await
    }

    /// End a running trial (`done` with an outcome, or `stopped` with why);
    /// `false` when it was no longer running.
    pub async fn end_trial(&self, id: &str, status: TrialStatus, reason: Option<String>, outcome: Option<TrialOutcome>) -> Result<bool> {
        let now = self.now();
        let id = id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE model_trials SET status = ?2, reason = ?3, outcome = ?4, finished_at = ?5 WHERE id = ?1 AND status = 'running'",
                params![id, status.as_str(), reason, outcome.as_ref().map(to_json), now],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Claim a pair for a real run: only while the trial runs, no other pair
    /// is in flight, and fewer than [`TRIAL_MAX_TWINS`] pairs count.
    pub async fn claim_pair(&self, trial_id: &str, real_run: &str, at: DateTime<Utc>) -> Result<bool> {
        let (t, r) = (trial_id.to_string(), real_run.to_string());
        self.call(move |c| {
            let n = c.execute(
                "INSERT OR IGNORE INTO trial_pairs (trial_id, real_run, twin_run, state, at)
                 SELECT ?1, ?2, NULL, 'claimed', ?3
                 WHERE EXISTS (SELECT 1 FROM model_trials WHERE id = ?1 AND status = 'running')
                   AND NOT EXISTS (SELECT 1 FROM trial_pairs WHERE trial_id = ?1 AND state IN ('claimed', 'running'))
                   AND (SELECT count(*) FROM trial_pairs WHERE trial_id = ?1 AND state != 'discarded') < ?4",
                params![t, r, at, TRIAL_MAX_TWINS as i64],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Move a pair from one state to another (compare-and-set), with its twin when known.
    pub async fn move_pair(&self, trial_id: &str, real_run: &str, from: PairState, to: PairState, twin_run: Option<&str>) -> Result<bool> {
        let (t, r, twin) = (trial_id.to_string(), real_run.to_string(), twin_run.map(str::to_string));
        self.call(move |c| {
            let n = c.execute(
                "UPDATE trial_pairs SET state = ?4, twin_run = coalesce(?5, twin_run) WHERE trial_id = ?1 AND real_run = ?2 AND state = ?3",
                params![t, r, from.as_str(), to.as_str(), twin],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// A trial's pairs, oldest first.
    pub async fn trial_pairs(&self, trial_id: &str) -> Result<Vec<TrialPairRecord>> {
        let t = trial_id.to_string();
        self.call(move |c| {
            let mut st =
                c.prepare("SELECT trial_id, real_run, twin_run, state, at FROM trial_pairs WHERE trial_id = ? ORDER BY at, rowid")?;
            let rows = st.query_map([&t], pair)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// At startup: pairs whose twin a stop caught are not counted.
    pub async fn discard_unfinished_pairs(&self) -> Result<usize> {
        self.call(|c| Ok(c.execute("UPDATE trial_pairs SET state = 'discarded' WHERE state IN ('claimed', 'running')", [])?)).await
    }
}
