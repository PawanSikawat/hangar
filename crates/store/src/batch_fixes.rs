//! Fixes applied by Fix all safe (#74): one row per applied fix, grouped by the batch that made them. A definition fix
//! keeps the exact text before and after, so Undo puts back exactly that (and only while the file is still as the fix
//! left it); a connector level keeps the suggestion it applied and the hash of the file after; a reindex keeps neither.
//! The audit log holds counts and ids, never these texts.

use chrono::{DateTime, Utc};
use rusqlite::{Row, params};
use serde::Serialize;

use crate::{Result, Store};

/// One fix a batch applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BatchFix {
    pub id: String,
    pub batch: String,
    /// The order it was applied in.
    pub seq: u32,
    /// `definition`, `level` or `reindex`.
    pub kind: String,
    /// The automation or pack it is about.
    pub subject: String,
    /// The home-relative file it changed (none for a reindex).
    pub file: Option<String>,
    /// The fix in words.
    pub words: String,
    /// A `level` fix: the suggestion it applied.
    pub suggestion_id: Option<String>,
    /// A `definition` fix: the exact text before and after.
    #[serde(skip)]
    pub before: Option<String>,
    #[serde(skip)]
    pub after: Option<String>,
    /// The file's hash right after the fix (a `level` fix).
    #[serde(skip)]
    pub after_hash: Option<String>,
    /// `applied` or `reverted`.
    pub state: String,
    pub applied_at: DateTime<Utc>,
    pub reverted_at: Option<DateTime<Utc>>,
}

fn from_row(r: &Row<'_>) -> rusqlite::Result<BatchFix> {
    Ok(BatchFix {
        id: r.get("id")?,
        batch: r.get("batch")?,
        seq: r.get::<_, i64>("seq").map(|v| u32::try_from(v).unwrap_or(0))?,
        kind: r.get("kind")?,
        subject: r.get("subject")?,
        file: r.get("file")?,
        words: r.get("words")?,
        suggestion_id: r.get("suggestion_id")?,
        before: r.get("before_text")?,
        after: r.get("after_text")?,
        after_hash: r.get("after_hash")?,
        state: r.get("state")?,
        applied_at: r.get("applied_at")?,
        reverted_at: r.get("reverted_at")?,
    })
}

impl Store {
    /// Record an applied fix.
    pub async fn add_batch_fix(&self, f: BatchFix) -> Result<()> {
        self.call(move |c| {
            c.execute(
                "INSERT INTO batch_fixes (id, batch, seq, kind, subject, file, words, suggestion_id, before_text, after_text, after_hash, state, applied_at, reverted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    f.id,
                    f.batch,
                    f.seq,
                    f.kind,
                    f.subject,
                    f.file,
                    f.words,
                    f.suggestion_id,
                    f.before,
                    f.after,
                    f.after_hash,
                    f.state,
                    f.applied_at,
                    f.reverted_at
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// One batch's fixes, in the order they were applied.
    pub async fn batch_fixes(&self, batch: &str) -> Result<Vec<BatchFix>> {
        let b = batch.to_string();
        self.call(move |c| {
            let mut q = c.prepare("SELECT * FROM batch_fixes WHERE batch = ?1 ORDER BY seq, id")?;
            Ok(q.query_map(params![b], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The newest batch that still has an applied, undoable fix.
    pub async fn last_open_batch(&self) -> Result<Option<String>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT batch FROM batch_fixes WHERE state = 'applied' ORDER BY applied_at DESC, id DESC LIMIT 1")?;
            let mut rows = q.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.next().transpose()?)
        })
        .await
    }

    /// Mark one fix undone, once: true when this call did it (a compare-and-set on its state).
    pub async fn revert_batch_fix(&self, id: &str, at: DateTime<Utc>) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE batch_fixes SET state = 'reverted', reverted_at = ?2 WHERE id = ?1 AND state = 'applied'",
                params![id, at],
            )? == 1)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(id: &str, batch: &str, seq: u32, at: DateTime<Utc>) -> BatchFix {
        BatchFix {
            id: id.into(),
            batch: batch.into(),
            seq,
            kind: "definition".into(),
            subject: "vote".into(),
            file: Some("automations/vote/automation.yaml".into()),
            words: "quote the value".into(),
            suggestion_id: None,
            before: Some("a".into()),
            after: Some("b".into()),
            after_hash: None,
            state: "applied".into(),
            applied_at: at,
            reverted_at: None,
        }
    }

    #[tokio::test]
    async fn a_batch_keeps_its_fixes_in_order_and_each_is_undone_once() {
        let store = Store::in_memory().expect("store");
        let now = Utc::now();
        assert!(store.last_open_batch().await.expect("reads").is_none());
        store.add_batch_fix(fix("b", "x", 1, now)).await.expect("adds");
        store.add_batch_fix(fix("a", "x", 0, now)).await.expect("adds");
        store.add_batch_fix(fix("c", "old", 0, now - chrono::Duration::hours(1))).await.expect("adds");
        let got = store.batch_fixes("x").await.expect("reads");
        assert_eq!(got.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!((got[0].before.as_deref(), got[0].after.as_deref()), (Some("a"), Some("b")));
        assert_eq!(store.last_open_batch().await.expect("reads").as_deref(), Some("x"));
        assert!(store.revert_batch_fix("a", now).await.expect("reverts"));
        assert!(!store.revert_batch_fix("a", now).await.expect("again"), "once");
        assert!(!store.revert_batch_fix("zzz", now).await.expect("none"));
        assert!(store.revert_batch_fix("b", now).await.expect("reverts"));
        assert_eq!(store.last_open_batch().await.expect("reads").as_deref(), Some("old"), "a fully undone batch is no longer open");
        assert_eq!(
            store.batch_fixes("x").await.expect("reads").iter().map(|f| f.state.as_str()).collect::<Vec<_>>(),
            ["reverted", "reverted"]
        );
    }

    #[tokio::test]
    async fn only_the_two_states_exist() {
        let store = Store::in_memory().expect("store");
        assert!(store.add_batch_fix(BatchFix { state: "bogus".into(), ..fix("z", "x", 0, Utc::now()) }).await.is_err());
    }
}
