//! Knowledge gaps (#14 slice 9): searches runs made that found nothing (the
//! searched words only, kept 90 days, at most 500 per automation), and the
//! owner's marks on them (dismissed, checked again).

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use hangar_core::kgap::{KEEP_DAYS, MAX_ROWS};
use rusqlite::{Row, params};

use crate::codec::{json, json_opt, to_json};
use crate::{Result, Store};

/// One search a run made that found nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapRow {
    pub run_id: String,
    pub key: String,
    pub automation_id: String,
    pub case_id: Option<String>,
    /// `None`: the query held a link or an address, and no words were kept.
    pub terms: Option<Vec<String>>,
    pub packs: Vec<String>,
    pub at: DateTime<Utc>,
}

/// The owner's marks on one gap.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GapMark {
    pub key: String,
    /// The number of cases the owner saw when they dismissed it.
    pub dismissed_cases: Option<usize>,
    pub dismissed_at: Option<DateTime<Utc>>,
    /// What Check again found: `answered`, `untrusted`, `unanswered` or `unchecked`.
    pub checked: Option<String>,
    pub checked_at: Option<DateTime<Utc>>,
}

fn gap_from_row(r: &Row<'_>) -> rusqlite::Result<GapRow> {
    Ok(GapRow {
        run_id: r.get("run_id")?,
        key: r.get("key")?,
        automation_id: r.get("automation_id")?,
        case_id: r.get("case_id")?,
        terms: json_opt(r, "terms")?,
        packs: json(r, "packs")?,
        at: r.get("at")?,
    })
}

impl Store {
    /// Keep a finished run's misses (again: nothing changes), drop those older
    /// than 90 days, and keep at most 500 per automation: over that, the
    /// groups seen in the fewest cases go first, then the oldest.
    pub async fn record_gaps(&self, automation_id: &str, rows: Vec<GapRow>, now: DateTime<Utc>) -> Result<()> {
        let automation_id = automation_id.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for g in &rows {
                tx.execute(
                    "INSERT OR IGNORE INTO knowledge_gaps (run_id, key, automation_id, case_id, terms, packs, at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![g.run_id, g.key, automation_id, g.case_id, g.terms.as_ref().map(to_json), to_json(&g.packs), g.at],
                )?;
            }
            tx.execute("DELETE FROM knowledge_gaps WHERE at < ?1", params![now - Duration::days(KEEP_DAYS)])?;
            let n: i64 = tx.query_row("SELECT COUNT(*) FROM knowledge_gaps WHERE automation_id = ?1", [&automation_id], |r| r.get(0))?;
            let over = n - MAX_ROWS as i64;
            if over > 0 {
                tx.execute(
                    "DELETE FROM knowledge_gaps WHERE rowid IN (
                       SELECT g.rowid FROM knowledge_gaps g
                       JOIN (SELECT key, COUNT(DISTINCT COALESCE(case_id, run_id)) AS cases, MAX(at) AS last
                             FROM knowledge_gaps WHERE automation_id = ?1 GROUP BY key) s ON s.key = g.key
                       WHERE g.automation_id = ?1
                       ORDER BY s.cases ASC, s.last ASC, g.at ASC
                       LIMIT ?2)",
                    params![automation_id, over],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// An automation's misses since `since`, newest first.
    pub async fn knowledge_gaps(&self, automation_id: &str, since: DateTime<Utc>) -> Result<Vec<GapRow>> {
        let automation_id = automation_id.to_string();
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT run_id, key, automation_id, case_id, terms, packs, at FROM knowledge_gaps
                 WHERE automation_id = ?1 AND at >= ?2 ORDER BY at DESC",
            )?;
            let rows = q.query_map(params![automation_id, since], gap_from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        })
        .await
    }

    /// The owner's marks on an automation's gaps.
    pub async fn gap_marks(&self, automation_id: &str) -> Result<Vec<GapMark>> {
        let automation_id = automation_id.to_string();
        self.call(move |c| {
            let mut q =
                c.prepare("SELECT key, dismissed_cases, dismissed_at, checked, checked_at FROM gap_marks WHERE automation_id = ?1")?;
            let rows = q.query_map([&automation_id], |r| {
                Ok(GapMark {
                    key: r.get(0)?,
                    dismissed_cases: r.get::<_, Option<i64>>(1)?.map(|n| usize::try_from(n).unwrap_or(0)),
                    dismissed_at: r.get(2)?,
                    checked: r.get(3)?,
                    checked_at: r.get(4)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        })
        .await
    }

    /// The owner dismissed a gap after seeing it in `cases` cases: written
    /// only while it still missed in exactly that many (counted since `since`,
    /// leaving out `skip_runs` and `skip_cases`), in one transaction.
    /// `Err(n)`: it is in `n` cases now, and nothing was written.
    #[allow(clippy::too_many_arguments)]
    pub async fn dismiss_gap_if(
        &self,
        automation_id: &str,
        key: &str,
        cases: usize,
        since: DateTime<Utc>,
        skip_runs: HashSet<String>,
        skip_cases: HashSet<String>,
        at: DateTime<Utc>,
    ) -> Result<std::result::Result<(), usize>> {
        let (automation_id, key) = (automation_id.to_string(), key.to_string());
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let mut q = tx.prepare("SELECT run_id, case_id FROM knowledge_gaps WHERE automation_id = ?1 AND key = ?2 AND at >= ?3")?;
            let now: HashSet<String> = q
                .query_map(params![automation_id, key, since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?
                .filter_map(std::result::Result::ok)
                .filter(|(run, case)| !skip_runs.contains(run) && !case.as_ref().is_some_and(|c| skip_cases.contains(c)))
                .map(|(run, case)| case.unwrap_or(run))
                .collect();
            drop(q);
            if now.len() != cases {
                return Ok(Err(now.len()));
            }
            tx.execute(
                "INSERT INTO gap_marks (automation_id, key, dismissed_cases, dismissed_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(automation_id, key) DO UPDATE SET dismissed_cases = excluded.dismissed_cases, dismissed_at = excluded.dismissed_at",
                params![automation_id, key, cases as i64, at],
            )?;
            tx.commit()?;
            Ok(Ok(()))
        })
        .await
    }

    /// What Check again found for a gap.
    pub async fn set_gap_check(&self, automation_id: &str, key: &str, checked: &str, at: DateTime<Utc>) -> Result<()> {
        let (automation_id, key, checked) = (automation_id.to_string(), key.to_string(), checked.to_string());
        self.call(move |c| {
            c.execute(
                "INSERT INTO gap_marks (automation_id, key, checked, checked_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(automation_id, key) DO UPDATE SET checked = excluded.checked, checked_at = excluded.checked_at",
                params![automation_id, key, checked, at],
            )?;
            Ok(())
        })
        .await
    }

    /// Which of these runs a tripwire tripped or flagged, whenever it was.
    pub async fn suspect_among(&self, run_ids: &[String]) -> Result<HashSet<String>> {
        let subjects: Vec<String> = run_ids.iter().map(|r| format!("run:{r}")).collect();
        self.call(move |c| {
            let mut out = HashSet::new();
            // Chunks keep the statement under SQLite's variable limit.
            for chunk in subjects.chunks(500) {
                let sql = format!(
                    "SELECT subject FROM audit WHERE action IN ('run.tripped', 'run.flagged') AND subject IN ({})",
                    crate::codec::placeholders(chunk.len())
                );
                let mut q = c.prepare(&sql)?;
                let rows = q.query_map(rusqlite::params_from_iter(chunk.iter()), |r| r.get::<_, String>(0))?;
                out.extend(rows.filter_map(|s| s.ok().and_then(|s| s.strip_prefix("run:").map(str::to_string))));
            }
            Ok(out)
        })
        .await
    }

    /// Runs a tripwire tripped or flagged since `since`.
    pub async fn suspect_runs(&self, since: DateTime<Utc>) -> Result<HashSet<String>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT subject FROM audit WHERE action IN ('run.tripped', 'run.flagged') AND at >= ?1")?;
            let rows = q.query_map(params![since], |r| r.get::<_, String>(0))?;
            Ok(rows.filter_map(|s| s.ok().and_then(|s| s.strip_prefix("run:").map(str::to_string))).collect())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(run: &str, key: &str, case: Option<&str>, at: DateTime<Utc>) -> GapRow {
        GapRow {
            run_id: run.into(),
            key: key.into(),
            automation_id: "a".into(),
            case_id: case.map(str::to_string),
            terms: Some(vec!["constraints".into()]),
            packs: vec!["repo".into()],
            at,
        }
    }

    #[tokio::test]
    async fn misses_are_kept_once_for_90_days_and_the_weakest_groups_go_first_over_the_cap() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        let old = now - Duration::days(KEEP_DAYS + 1);
        s.record_gaps("a", vec![row("r0", "k", Some("c0"), old), row("r1", "k", Some("c1"), now)], now).await.expect("rec");
        s.record_gaps("a", vec![row("r1", "k", Some("c1"), now)], now).await.expect("again: nothing changes");
        let rows = s.knowledge_gaps("a", now - Duration::days(KEEP_DAYS + 5)).await.expect("rows");
        assert_eq!(rows, vec![row("r1", "k", Some("c1"), now)], "the old one is pruned, the repeat ignored");
        // Over the cap: the one-case groups go, oldest first; the group seen in two cases stays.
        let mut many: Vec<GapRow> =
            (0..MAX_ROWS).map(|i| row(&format!("x{i}"), &format!("once{i}"), None, now - Duration::minutes(i as i64))).collect();
        many.push(row("r2", "k", Some("c2"), now - Duration::days(3)));
        s.record_gaps("a", many, now).await.expect("rec");
        let rows = s.knowledge_gaps("a", now - Duration::days(30)).await.expect("rows");
        assert_eq!(rows.len(), MAX_ROWS);
        assert_eq!(rows.iter().filter(|r| r.key == "k").count(), 2, "the strongest group is kept whole");
        assert!(!rows.iter().any(|r| r.key == format!("once{}", MAX_ROWS - 1)), "the oldest weak one went");
        assert!(s.knowledge_gaps("b", old).await.expect("b").is_empty());
    }

    #[tokio::test]
    async fn marks_keep_a_dismissal_and_a_check_apart() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        s.record_gaps("a", vec![row("r1", "k", Some("c1"), now), row("r2", "k", None, now), row("r3", "k", Some("c3"), now)], now)
            .await
            .expect("rec");
        let since = now - Duration::days(1);
        let none = HashSet::new;
        assert_eq!(s.dismiss_gap_if("a", "k", 2, since, none(), none(), now).await.expect("dismiss"), Err(3), "three cases now");
        let skip: HashSet<String> = ["r2".to_string()].into();
        assert_eq!(s.dismiss_gap_if("a", "k", 3, since, skip, none(), now).await.expect("dismiss"), Err(2), "a suspect run is left out");
        assert!(s.gap_marks("a").await.expect("marks").is_empty(), "refused: nothing written");
        s.dismiss_gap_if("a", "k", 3, since, none(), none(), now).await.expect("dismiss").expect("written");
        s.set_gap_check("a", "k", "answered", now).await.expect("check");
        let m = s.gap_marks("a").await.expect("marks");
        assert_eq!((m[0].dismissed_cases, m[0].checked.as_deref()), (Some(3), Some("answered")));
        s.audit(hangar_core::model::AuditEntry::new("hangar", "run.flagged", "run:r1", serde_json::json!({}))).await.expect("audit");
        assert!(s.suspect_runs(now - Duration::hours(1)).await.expect("suspect").contains("r1"));
    }
}
