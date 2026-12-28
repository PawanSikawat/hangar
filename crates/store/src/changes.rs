//! Applied changes (#83): one row per change made through Change…, with the exact text of every file it
//! touched before and after. Undo reads it: the files go back only if they are still as the change left them.
//! The audit log holds counts and the row's id, never these texts.

use chrono::{DateTime, Utc};
use hangar_core::model::AuditEntry;
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::{Result, Store};

/// One file a change touched, relative to the automation's folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeFile {
    pub file: String,
    /// `None`: the change made the file.
    pub before: Option<String>,
    pub after: String,
}

/// An applied change.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChangeRecord {
    pub id: String,
    pub automation_id: String,
    pub applied_at: DateTime<Utc>,
    pub reverted_at: Option<DateTime<Utc>>,
    /// `applying` (written to the journal before the first file is), `applied`, `reverted`, or `rolled_back` (never took effect).
    pub state: String,
    /// The owner's sentence, cut.
    pub sentence: String,
    pub files: Vec<ChangeFile>,
    pub included: u32,
    pub total: u32,
    pub widening_offered: u32,
    pub widening_ticked: u32,
    /// `evals`, `shadow` or `untried`.
    pub checked: String,
    pub cost_usd: Option<f64>,
}

fn from_row(r: &Row<'_>) -> rusqlite::Result<ChangeRecord> {
    let files: String = r.get("files")?;
    // A row whose files cannot be read is an error, never "no files": Undo and recovery must not act on a guess.
    let files =
        serde_json::from_str(&files).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))?;
    let n = |k: &str| r.get::<_, i64>(k).map(|v| u32::try_from(v).unwrap_or(0));
    Ok(ChangeRecord {
        id: r.get("id")?,
        automation_id: r.get("automation_id")?,
        applied_at: r.get("applied_at")?,
        reverted_at: r.get("reverted_at")?,
        state: r.get("state")?,
        sentence: r.get("sentence")?,
        files,
        included: n("included")?,
        total: n("total")?,
        widening_offered: n("widening_offered")?,
        widening_ticked: n("widening_ticked")?,
        checked: r.get("checked")?,
        cost_usd: r.get("cost_usd")?,
    })
}

impl Store {
    /// Record an applied change.
    pub async fn add_change(&self, c: ChangeRecord) -> Result<()> {
        let files = serde_json::to_string(&c.files).unwrap_or_else(|_| "[]".into());
        self.call(move |conn| {
            conn.execute(
                "INSERT INTO changes (id, automation_id, applied_at, reverted_at, state, sentence, files, included, total, widening_offered, widening_ticked, checked, cost_usd)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    c.id,
                    c.automation_id,
                    c.applied_at,
                    c.reverted_at,
                    c.state,
                    c.sentence,
                    files,
                    c.included,
                    c.total,
                    c.widening_offered,
                    c.widening_ticked,
                    c.checked,
                    c.cost_usd
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// One change, if it exists.
    pub async fn change(&self, id: &str) -> Result<Option<ChangeRecord>> {
        let id = id.to_string();
        self.call(move |c| Ok(c.query_row("SELECT * FROM changes WHERE id = ?1", params![id], from_row).optional()?)).await
    }

    /// An automation's changes, newest first.
    pub async fn changes_of(&self, automation_id: &str, limit: usize) -> Result<Vec<ChangeRecord>> {
        let (a, n) = (automation_id.to_string(), i64::try_from(limit).unwrap_or(i64::MAX));
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT * FROM changes WHERE automation_id = ?1 AND state IN ('applied', 'reverted') ORDER BY applied_at DESC, id DESC LIMIT ?2",
            )?;
            Ok(q.query_map(params![a, n], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Changes whose journal row says `applying`: a stop caught them between the first write and the end.
    pub async fn applying_changes(&self) -> Result<Vec<ChangeRecord>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT * FROM changes WHERE state = 'applying' ORDER BY applied_at, id")?;
            Ok(q.query_map([], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Move a change from one state to another, once: true when this call did it (a compare-and-set). The audit entry,
    /// if any, is written in the same transaction, only when this call did it: a stop between the two cannot leave a
    /// change whose state moved and whose audit row is missing (#85).
    pub async fn move_change(&self, id: &str, from: &str, to: &str, audit: Option<AuditEntry>) -> Result<bool> {
        let (id, from, to) = (id.to_string(), from.to_string(), to.to_string());
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let did = tx.execute("UPDATE changes SET state = ?3 WHERE id = ?1 AND state = ?2", params![id, from, to])? == 1;
            if let (true, Some(e)) = (did, &audit) {
                crate::audit::append(&tx, e)?;
            }
            tx.commit()?;
            if did {
                crate::empty_log(c);
            }
            Ok(did)
        })
        .await
    }

    /// A change that never took effect: its row is `rolled_back` and its file texts, which only recovery needed, are
    /// cleared. True when this call did it, from `applying`; the audit entry, if any, commits with it.
    pub async fn roll_back_change(&self, id: &str, audit: Option<AuditEntry>) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let did = tx
                .execute("UPDATE changes SET state = 'rolled_back', files = '[]' WHERE id = ?1 AND state = 'applying'", params![id])?
                == 1;
            if let (true, Some(e)) = (did, &audit) {
                crate::audit::append(&tx, e)?;
            }
            tx.commit()?;
            if did {
                crate::empty_log(c);
            }
            Ok(did)
        })
        .await
    }

    /// Mark a change undone, once: true when this call did it (a compare-and-set on its state); the audit entry
    /// commits with it.
    pub async fn revert_change(&self, id: &str, at: DateTime<Utc>, audit: Option<AuditEntry>) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let did = tx
                .execute("UPDATE changes SET state = 'reverted', reverted_at = ?2 WHERE id = ?1 AND state = 'applied'", params![id, at])?
                == 1;
            if let (true, Some(e)) = (did, &audit) {
                crate::audit::append(&tx, e)?;
            }
            tx.commit()?;
            if did {
                crate::empty_log(c);
            }
            Ok(did)
        })
        .await
    }

    /// [`Store::move_change`] with one audit entry per automation a shared change touched (#87), all in the one transaction.
    pub async fn move_change_audits(&self, id: &str, from: &str, to: &str, audits: Vec<AuditEntry>) -> Result<bool> {
        let (id, from, to) = (id.to_string(), from.to_string(), to.to_string());
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let did = tx.execute("UPDATE changes SET state = ?3 WHERE id = ?1 AND state = ?2", params![id, from, to])? == 1;
            if did {
                for e in &audits {
                    crate::audit::append(&tx, e)?;
                }
            }
            tx.commit()?;
            if did {
                crate::empty_log(c);
            }
            Ok(did)
        })
        .await
    }

    /// [`Store::revert_change`] with several audit entries (#87).
    pub async fn revert_change_audits(&self, id: &str, at: DateTime<Utc>, audits: Vec<AuditEntry>) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let did = tx
                .execute("UPDATE changes SET state = 'reverted', reverted_at = ?2 WHERE id = ?1 AND state = 'applied'", params![id, at])?
                == 1;
            if did {
                for e in &audits {
                    crate::audit::append(&tx, e)?;
                }
            }
            tx.commit()?;
            if did {
                crate::empty_log(c);
            }
            Ok(did)
        })
        .await
    }

    /// [`Store::roll_back_change`] with several audit entries (#87).
    pub async fn roll_back_change_audits(&self, id: &str, audits: Vec<AuditEntry>) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let did = tx
                .execute("UPDATE changes SET state = 'rolled_back', files = '[]' WHERE id = ?1 AND state = 'applying'", params![id])?
                == 1;
            if did {
                for e in &audits {
                    crate::audit::append(&tx, e)?;
                }
            }
            tx.commit()?;
            if did {
                crate::empty_log(c);
            }
            Ok(did)
        })
        .await
    }

    /// The finished changes of one `automation_id` row whose `checked` is exactly `checked`, newest first: how a shared
    /// change made for a suggestion is found again (#87).
    pub async fn changes_checked(&self, automation_id: &str, checked: &str) -> Result<Vec<ChangeRecord>> {
        let (a, k) = (automation_id.to_string(), checked.to_string());
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT * FROM changes WHERE automation_id = ?1 AND checked = ?2 AND state IN ('applied', 'reverted') ORDER BY applied_at DESC, id DESC",
            )?;
            Ok(q.query_map(params![a, k], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The file names (not their texts) of the changes under `home` that are `applying` or `applied`, as
    /// (change, state, file).
    pub async fn open_change_files(&self, home: &str) -> Result<Vec<(String, String, String)>> {
        let h = home.to_string();
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT c.id, c.state, json_extract(j.value, '$.file') FROM changes c, json_each(c.files) j
                 WHERE c.automation_id = ?1 AND c.state IN ('applying', 'applied') ORDER BY c.id",
            )?;
            Ok(q.query_map(params![h], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The finished changes recorded under `home` (a shared change, whose files are named from the home's root) that touched
    /// a file under `prefix`, newest first (#87). The text match is a first cut; the caller reads the files.
    pub async fn changes_touching(&self, home: &str, prefix: &str, limit: usize) -> Result<Vec<ChangeRecord>> {
        let (h, like, n) = (home.to_string(), format!("%\"file\":\"{prefix}%"), i64::try_from(limit).unwrap_or(i64::MAX));
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT * FROM changes WHERE automation_id = ?1 AND files LIKE ?2 AND state IN ('applied', 'reverted') ORDER BY applied_at DESC, id DESC LIMIT ?3",
            )?;
            Ok(q.query_map(params![h, like, n], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, at: DateTime<Utc>) -> ChangeRecord {
        ChangeRecord {
            id: id.into(),
            automation_id: "pr-digest".into(),
            applied_at: at,
            reverted_at: None,
            state: "applied".into(),
            sentence: "post a summary".into(),
            files: vec![
                ChangeFile { file: "automation.yaml".into(), before: Some("a".into()), after: "b".into() },
                ChangeFile { file: "guidelines/learned.md".into(), before: None, after: "c".into() },
            ],
            included: 2,
            total: 3,
            widening_offered: 1,
            widening_ticked: 0,
            checked: "evals".into(),
            cost_usd: Some(0.4),
        }
    }

    #[tokio::test]
    async fn a_change_is_kept_with_its_files_and_is_undone_once() {
        let store = Store::in_memory().expect("store");
        let now = Utc::now();
        store.add_change(record("a", now - chrono::Duration::hours(1))).await.expect("adds");
        store.add_change(record("b", now)).await.expect("adds");
        let got = store.change("a").await.expect("reads").expect("exists");
        assert_eq!((got.files.len(), got.files[1].before.clone(), got.included, got.widening_offered), (2, None, 2, 1));
        assert!(store.change("zzz").await.expect("reads").is_none());
        let of = store.changes_of("pr-digest", 10).await.expect("lists");
        assert_eq!(of.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["b", "a"], "newest first");
        assert_eq!(store.changes_of("pr-digest", 1).await.expect("lists").len(), 1);
        assert!(store.revert_change("a", now, None).await.expect("reverts"));
        assert!(!store.revert_change("a", now, None).await.expect("again"), "once");
        assert!(!store.revert_change("zzz", now, None).await.expect("none"));
        assert_eq!(store.change("a").await.expect("reads").map(|c| c.state).as_deref(), Some("reverted"));
    }

    #[tokio::test]
    async fn the_journal_states_move_once_and_only_finished_changes_are_listed() {
        let store = Store::in_memory().expect("store");
        let now = Utc::now();
        store.add_change(ChangeRecord { state: "applying".into(), ..record("j", now) }).await.expect("adds");
        assert!(store.changes_of("pr-digest", 5).await.expect("lists").is_empty(), "a change still being written is not listed");
        assert_eq!(store.applying_changes().await.expect("lists").len(), 1);
        assert!(!store.move_change("j", "applied", "reverted", None).await.expect("moves"), "from the wrong state");
        assert!(store.move_change("j", "applying", "applied", None).await.expect("moves"));
        assert!(!store.move_change("j", "applying", "applied", None).await.expect("again"), "once");
        assert_eq!(store.changes_of("pr-digest", 5).await.expect("lists").len(), 1);
        assert!(store.applying_changes().await.expect("lists").is_empty());
        store.add_change(ChangeRecord { state: "applying".into(), ..record("q", now) }).await.expect("adds");
        assert!(store.roll_back_change("q", None).await.expect("rolls back"));
        assert!(!store.roll_back_change("q", None).await.expect("again"), "once");
        assert_eq!(
            store.change("q").await.expect("reads").map(|c| (c.state, c.files.len())),
            Some(("rolled_back".to_string(), 0)),
            "the file texts go"
        );
        assert!(store.add_change(ChangeRecord { state: "bogus".into(), ..record("z", now) }).await.is_err(), "only the four states exist");
        store.add_change(ChangeRecord { state: "rolled_back".into(), ..record("r", now) }).await.expect("adds");
        assert_eq!(store.changes_of("pr-digest", 5).await.expect("lists").len(), 1, "a rolled back change never took effect");
    }

    #[tokio::test]
    async fn files_that_cannot_be_read_are_an_error_not_an_empty_list() {
        let store = Store::in_memory().expect("store");
        store.add_change(record("bad", Utc::now())).await.expect("adds");
        store.call(|c| Ok(c.execute("UPDATE changes SET files = 'not json' WHERE id = 'bad'", [])?)).await.expect("corrupts");
        assert!(store.change("bad").await.is_err());
        assert!(store.changes_of("pr-digest", 5).await.is_err());
    }

    #[tokio::test]
    async fn a_state_change_and_its_audit_row_commit_together_or_not_at_all() {
        let store = Store::in_memory().expect("store");
        let now = Utc::now();
        let entry = |id: &str| AuditEntry {
            id: id.into(),
            at: now,
            actor: "me".into(),
            action: "change.applied".into(),
            subject: "automation:pr-digest".into(),
            detail: serde_json::json!({}),
        };
        let audited = || async { store.list_audit(crate::AuditFilter::default()).await.expect("lists").len() };
        store.add_change(ChangeRecord { state: "applying".into(), ..record("a", now) }).await.expect("adds");
        // Not this call's move (wrong state): no row.
        assert!(!store.move_change("a", "applied", "reverted", Some(entry("x1"))).await.expect("moves"));
        assert_eq!(audited().await, 0);
        // An audit row that cannot be written (its id is taken) takes the move with it: the state stays `applying`.
        store.audit(entry("dup")).await.expect("audits");
        assert!(store.move_change("a", "applying", "applied", Some(entry("dup"))).await.is_err());
        assert_eq!(store.change("a").await.expect("reads").map(|c| c.state).as_deref(), Some("applying"));
        assert_eq!(audited().await, 1);
        // Both land together.
        assert!(store.move_change("a", "applying", "applied", Some(entry("x2"))).await.expect("moves"));
        assert!(store.revert_change("a", now, Some(entry("x3"))).await.expect("reverts"));
        assert_eq!(audited().await, 3);
        store.add_change(ChangeRecord { state: "applying".into(), ..record("b", now) }).await.expect("adds");
        assert!(store.roll_back_change("b", Some(entry("x4"))).await.expect("rolls back"));
        assert!(!store.roll_back_change("b", Some(entry("x5"))).await.expect("again"));
        assert_eq!(audited().await, 4, "a move that did not happen writes no row");
    }

    #[tokio::test]
    async fn a_shared_change_moves_with_all_its_audit_rows_and_is_found_again() {
        let store = Store::in_memory().expect("store");
        let now = Utc::now();
        let entry = |id: &str, a: &str| AuditEntry {
            id: id.into(),
            at: now,
            actor: "me".into(),
            action: "change.shared".into(),
            subject: format!("automation:{a}"),
            detail: serde_json::json!({}),
        };
        let audited = || async { store.list_audit(crate::AuditFilter::default()).await.expect("lists").len() };
        let shared = |id: &str, state: &str, checked: &str| ChangeRecord {
            automation_id: "home:guidelines".into(),
            state: state.into(),
            checked: checked.into(),
            files: vec![ChangeFile { file: "automations/triage/automation.yaml".into(), before: Some("a".into()), after: "b".into() }],
            ..record(id, now)
        };
        store.add_change(shared("s1", "applying", "suggestion:x")).await.expect("adds");
        assert!(!store.move_change_audits("s1", "applied", "reverted", vec![entry("e0", "a")]).await.expect("wrong state"));
        assert_eq!(audited().await, 0, "a move that did not happen writes no row");
        assert!(
            store.move_change_audits("s1", "applying", "applied", vec![entry("e1", "triage"), entry("e2", "docs")]).await.expect("moves")
        );
        assert_eq!(audited().await, 2, "every automation's row lands with the state");
        // A row that cannot be written takes the move with it.
        store.add_change(shared("s2", "applying", "change")).await.expect("adds");
        assert!(store.move_change_audits("s2", "applying", "applied", vec![entry("e1", "triage")]).await.is_err());
        assert_eq!(store.change("s2").await.expect("reads").map(|c| c.state).as_deref(), Some("applying"));
        assert!(store.roll_back_change_audits("s2", vec![entry("e3", "x")]).await.expect("rolls back"));
        assert!(!store.roll_back_change_audits("s2", vec![entry("e4", "x")]).await.expect("again"));
        assert!(store.change("s2").await.expect("reads").is_some_and(|c| c.files.is_empty()), "the texts only recovery needed are cleared");
        assert!(store.revert_change_audits("s1", now, vec![entry("e5", "triage")]).await.expect("reverts"));
        assert!(!store.revert_change_audits("s1", now, vec![entry("e6", "triage")]).await.expect("once"));
        assert_eq!(audited().await, 4);
        // Found again by what it was made for, and by the automation whose file it touched.
        assert_eq!(store.changes_checked("home:guidelines", "suggestion:x").await.expect("lists").len(), 1);
        assert!(store.changes_checked("home:guidelines", "change").await.expect("lists").is_empty(), "a rolled back change is not listed");
        assert_eq!(store.changes_touching("home:guidelines", "automations/triage/", 5).await.expect("lists").len(), 1);
        assert!(store.changes_touching("home:guidelines", "automations/other/", 5).await.expect("lists").is_empty());
        assert!(store.changes_touching("pr-digest", "automations/triage/", 5).await.expect("lists").is_empty());
    }
}
