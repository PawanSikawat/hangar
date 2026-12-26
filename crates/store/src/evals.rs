//! Eval sets (#3) and shadow mode's count of confirmed runs.
//!
//! A unique index allows one `running` set per automation, so the CLI and the
//! server can never run one automation's evals at once. A set changes only
//! while it is still `running` (compare-and-set), and only a finished set can
//! become the baseline.

use chrono::{DateTime, Utc};
use hangar_core::eval::{EvalResult, EvalSet, SetStatus};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{json, vocab};
use crate::{Result, Store, StoreError};

const COLUMNS: &str = "id, automation_id, status, actor, fingerprint, results, cost_usd, error, started_at, finished_at, accepted_at, proposal, rule, candidate_model";

fn from_row(r: &Row<'_>) -> rusqlite::Result<EvalSet> {
    Ok(EvalSet {
        id: r.get("id")?,
        automation_id: r.get("automation_id")?,
        status: vocab(r, "status")?,
        actor: r.get("actor")?,
        fingerprint: r.get("fingerprint")?,
        results: json(r, "results")?,
        cost_usd: r.get("cost_usd")?,
        error: r.get("error")?,
        started_at: r.get("started_at")?,
        finished_at: r.get("finished_at")?,
        accepted_at: r.get("accepted_at")?,
        proposal: r.get("proposal")?,
        rule: r.get("rule")?,
        candidate_model: r.get("candidate_model")?,
    })
}

impl Store {
    /// Start a set: `false` when another set of that automation is running.
    pub async fn start_eval_set(&self, set: EvalSet) -> Result<bool> {
        self.call(move |c| {
            let n = c.execute(
                // Never beside a trial's twin of the same automation (#14 slice 15).
                &format!(
                    "INSERT OR IGNORE INTO eval_sets ({COLUMNS}) SELECT ?1, ?2, 'running', ?3, ?4, '[]', NULL, NULL, ?5, NULL, NULL, ?6, ?7, ?8
                     WHERE NOT EXISTS (SELECT 1 FROM trial_pairs p JOIN model_trials t ON t.id = p.trial_id
                                       WHERE t.automation_id = ?2 AND p.state IN ('claimed', 'running'))"
                ),
                params![set.id, set.automation_id, set.actor, set.fingerprint, set.started_at, set.proposal, set.rule, set.candidate_model],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Record a running set's progress, or finish it (any other status). Only
    /// a set still `running` changes; returns whether it did.
    pub async fn update_eval_set(
        &self,
        id: &str,
        status: SetStatus,
        results: Vec<EvalResult>,
        cost_usd: Option<f64>,
        error: Option<String>,
    ) -> Result<bool> {
        let now = self.now();
        let id = id.to_string();
        self.call(move |c| {
            let finished: Option<DateTime<Utc>> = (status != SetStatus::Running).then_some(now);
            let n = c.execute(
                "UPDATE eval_sets SET status = ?2, results = ?3, cost_usd = ?4, error = ?5, finished_at = ?6 WHERE id = ?1 AND status = 'running'",
                params![id, status.as_str(), serde_json::to_string(&results).unwrap_or_else(|_| "[]".into()), cost_usd, error, finished],
            )?;
            Ok(n == 1)
        })
        .await
    }

    pub async fn get_eval_set(&self, id: &str) -> Result<EvalSet> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row(&format!("SELECT {COLUMNS} FROM eval_sets WHERE id = ?"), [&id], from_row)
                .optional()?
                .ok_or_else(|| StoreError::NotFound(format!("eval set {id}")))
        })
        .await
    }

    /// An automation's own sets, newest first (never a check of a proposed rule or a model).
    pub async fn list_eval_sets(&self, automation_id: &str, limit: usize) -> Result<Vec<EvalSet>> {
        let id = automation_id.to_string();
        self.call(move |c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLUMNS} FROM eval_sets WHERE automation_id = ? AND proposal IS NULL AND candidate_model IS NULL ORDER BY started_at DESC, id DESC LIMIT ?"
            ))?;
            let rows = st.query_map(params![id, limit as i64], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Whether any set of the automation runs now, a check of a proposed rule
    /// included (they share the one-at-a-time lock).
    pub async fn eval_set_running(&self, automation_id: &str) -> Result<bool> {
        let id = automation_id.to_string();
        self.call(move |c| {
            let n: i64 =
                c.query_row("SELECT COUNT(*) FROM eval_sets WHERE automation_id = ? AND status = 'running'", [&id], |r| r.get(0))?;
            Ok(n > 0)
        })
        .await
    }

    /// An automation's checks of a cheaper model (#14 slice 7), newest first.
    pub async fn model_eval_sets(&self, automation_id: &str) -> Result<Vec<EvalSet>> {
        let id = automation_id.to_string();
        self.call(move |c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLUMNS} FROM eval_sets WHERE automation_id = ? AND candidate_model IS NOT NULL ORDER BY started_at DESC, id DESC"
            ))?;
            let rows = st.query_map([&id], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// The checks of one proposed rule (#14), newest first.
    pub async fn proposal_eval_sets(&self, proposal: &str) -> Result<Vec<EvalSet>> {
        let id = proposal.to_string();
        self.call(move |c| {
            let mut st = c.prepare(&format!("SELECT {COLUMNS} FROM eval_sets WHERE proposal = ? ORDER BY started_at DESC, id DESC"))?;
            let rows = st.query_map([&id], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// The baseline: the set the owner accepted last.
    pub async fn baseline_eval_set(&self, automation_id: &str) -> Result<Option<EvalSet>> {
        let id = automation_id.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                &format!("SELECT {COLUMNS} FROM eval_sets WHERE automation_id = ? AND accepted_at IS NOT NULL AND proposal IS NULL AND candidate_model IS NULL ORDER BY accepted_at DESC, id DESC LIMIT 1"),
                [&id],
                from_row,
            )
            .optional()?)
        })
        .await
    }

    /// Make a finished set the baseline; `false` if it is still running or
    /// was interrupted.
    pub async fn accept_eval_set(&self, id: &str) -> Result<bool> {
        let now = self.now();
        let id = id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE eval_sets SET accepted_at = ?2 WHERE id = ?1 AND status IN ('done', 'stopped') AND proposal IS NULL AND candidate_model IS NULL",
                params![id, now],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// At startup: sets left running by a stop are interrupted.
    pub async fn interrupt_eval_sets(&self) -> Result<usize> {
        let now = self.now();
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE eval_sets SET status = 'interrupted', finished_at = ?1, error = 'Hangar stopped while it ran.' WHERE status = 'running'",
                [now],
            )?)
        })
        .await
    }

    /// The ids of the sets that are running.
    pub async fn running_eval_sets(&self) -> Result<Vec<String>> {
        self.call(|c| {
            let mut q = c.prepare("SELECT id FROM eval_sets WHERE status = 'running'")?;
            let ids = q.query_map([], |r| r.get::<_, String>(0))?.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(ids)
        })
        .await
    }

    /// The named sets, when still running, are interrupted: the `hangar eval` that ran them is gone.
    pub async fn interrupt_eval_sets_named(&self, ids: Vec<String>) -> Result<usize> {
        let now = self.now();
        self.call(move |c| {
            let mut n = 0;
            for id in ids {
                n += c.execute(
                    "UPDATE eval_sets SET status = 'interrupted', finished_at = ?1, error = 'Hangar stopped while it ran.' WHERE id = ?2 AND status = 'running'",
                    params![now, id],
                )?;
            }
            Ok(n)
        })
        .await
    }

    /// Shadow mode: how many of an automation's runs had shadow drafts that
    /// the owner all approved as written (signals only, so drafts from flagged
    /// cases and tripped runs never count).
    pub async fn shadow_confirmed(&self, automation_id: &str) -> Result<usize> {
        let id = automation_id.to_string();
        self.call(move |c| {
            let n: i64 = c.query_row(
                "SELECT COUNT(*) FROM (
                   SELECT d.run_id FROM drafts d
                   LEFT JOIN signals s ON s.draft_id = d.id AND s.kind = 'draft_as_written'
                   WHERE d.automation_id = ?1 AND d.shadow = 1
                   GROUP BY d.run_id
                   HAVING COUNT(DISTINCT s.draft_id) = COUNT(DISTINCT d.id))",
                [&id],
                |r| r.get(0),
            )?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hangar_core::eval::Observed;

    fn set(id: &str, automation: &str) -> EvalSet {
        EvalSet {
            id: id.into(),
            automation_id: automation.into(),
            status: SetStatus::Running,
            actor: "me".into(),
            fingerprint: "f1".into(),
            results: vec![],
            cost_usd: None,
            error: None,
            started_at: Utc::now(),
            finished_at: None,
            accepted_at: None,
            proposal: None,
            rule: None,
            candidate_model: None,
        }
    }

    #[tokio::test]
    async fn one_running_set_per_automation_and_only_finished_ones_become_the_baseline() {
        let t = tempfile::tempdir().expect("tempdir");
        let s = Store::open(&t.path().join("h.db")).expect("store");
        assert!(s.start_eval_set(set("a", "vote")).await.expect("start"));
        assert!(!s.start_eval_set(set("b", "vote")).await.expect("start"), "one at a time");
        assert!(s.start_eval_set(set("c", "digest")).await.expect("start"), "per automation");
        assert!(!s.accept_eval_set("a").await.expect("accept"), "not while running");
        let r = EvalResult {
            name: "clean".into(),
            file_hash: "h".into(),
            run_id: Some("r1".into()),
            passed: true,
            checks: vec![],
            observed: Observed::default(),
            problem: None,
            control: None,
            verdict: None,
            repeat: None,
        };
        assert!(s.update_eval_set("a", SetStatus::Running, vec![r.clone()], None, None).await.expect("progress"));
        assert_eq!(s.get_eval_set("a").await.expect("get").results.len(), 1);
        assert!(s.update_eval_set("a", SetStatus::Done, vec![r], Some(0.4), None).await.expect("finish"));
        assert!(!s.update_eval_set("a", SetStatus::Stopped, vec![], None, None).await.expect("again"), "finished once");
        let a = s.get_eval_set("a").await.expect("get");
        assert_eq!((a.status, a.passed(), a.cost_usd), (SetStatus::Done, 1, Some(0.4)));
        assert!(a.finished_at.is_some());
        assert!(s.baseline_eval_set("vote").await.expect("baseline").is_none());
        assert!(s.accept_eval_set("a").await.expect("accept"));
        assert_eq!(s.baseline_eval_set("vote").await.expect("baseline").map(|b| b.id), Some("a".into()));
        assert!(s.start_eval_set(set("d", "vote")).await.expect("start"), "the next set");
        assert_eq!(s.interrupt_eval_sets_named(vec!["zz".into()]).await.expect("none named"), 0);
        let mut running = s.running_eval_sets().await.expect("running");
        running.sort();
        assert_eq!(running, ["c", "d"].map(String::from), "the two that are not finished");
        assert_eq!(s.interrupt_eval_sets().await.expect("interrupt"), 2);
        assert!(!s.accept_eval_set("d").await.expect("accept"), "an interrupted set is never the baseline");
        assert_eq!(s.list_eval_sets("vote", 10).await.expect("list").iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["d", "a"]);
        assert!(s.get_eval_set("zz").await.is_err());
        // A check of a proposed rule: never listed as the automation's own, never the baseline.
        let check = EvalSet { proposal: Some("p1".into()), rule: Some("Say what you ran.".into()), ..set("e", "vote") };
        assert!(s.start_eval_set(check).await.expect("start"));
        assert!(s.update_eval_set("e", SetStatus::Done, vec![], None, None).await.expect("finish"));
        assert!(!s.accept_eval_set("e").await.expect("accept"));
        assert!(s.list_eval_sets("vote", 10).await.expect("list").iter().all(|x| x.id != "e"));
        assert!(s.baseline_eval_set("vote").await.expect("baseline").is_some_and(|b| b.id == "a"));
        let checks = s.proposal_eval_sets("p1").await.expect("checks");
        assert_eq!((checks.len(), checks[0].rule.as_deref()), (1, Some("Say what you ran.")));
    }
}
