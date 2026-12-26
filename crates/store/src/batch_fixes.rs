//! Fixes made by Fix all safe (#74): one row per fix, grouped by the batch that made them. The row is the journal: it is
//! written `pending` before the file is, with the changed lines and the hash of the file before and after, and flipped to
//! `applied` (a compare-and-set) once the file is written and judged; a stop in between is settled at startup from the
//! file. Undo rebuilds the text before from the changed lines, only when the file still hashes to what the fix left.
//! Nothing else of a file is kept: the journal is as large as the changes, never the files. The audit log holds counts
//! and ids, never these lines.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use hangar_core::fixall::Patch;
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use crate::{Result, Store};

/// One fix a batch made, or refused.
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
    /// A `level` fix: the suggestions it applied (one file, one write).
    pub suggestions: Vec<String>,
    /// The changed lines, and the hash of the file before and after: all Undo keeps of a file.
    #[serde(skip)]
    pub patch: Option<Patch>,
    #[serde(skip)]
    pub before_hash: Option<String>,
    #[serde(skip)]
    pub after_hash: Option<String>,
    /// `pending` (journalled, file maybe written), `applied`, `reverted` or `refused`.
    pub state: String,
    /// Why a `refused` fix was refused.
    pub why: Option<String>,
    pub applied_at: DateTime<Utc>,
    pub reverted_at: Option<DateTime<Utc>>,
}

fn json_err(e: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
}

fn from_row(r: &Row<'_>) -> rusqlite::Result<BatchFix> {
    let suggestions: String = r.get("suggestions")?;
    let patch: Option<String> = r.get("patch")?;
    Ok(BatchFix {
        id: r.get("id")?,
        batch: r.get("batch")?,
        seq: r.get::<_, i64>("seq").map(|v| u32::try_from(v).unwrap_or(0))?,
        kind: r.get("kind")?,
        subject: r.get("subject")?,
        file: r.get("file")?,
        words: r.get("words")?,
        // A row whose lines cannot be read is an error, never "no lines": Undo must not act on a guess.
        suggestions: serde_json::from_str(&suggestions).map_err(json_err)?,
        patch: patch.map(|p| serde_json::from_str(&p).map_err(json_err)).transpose()?,
        before_hash: r.get("before_hash")?,
        after_hash: r.get("after_hash")?,
        state: r.get("state")?,
        why: r.get("why")?,
        applied_at: r.get("applied_at")?,
        reverted_at: r.get("reverted_at")?,
    })
}

impl Store {
    /// Record a fix (journalled `pending`, or `refused`, or `applied` for a reindex).
    pub async fn add_batch_fix(&self, f: BatchFix) -> Result<()> {
        let suggestions = serde_json::to_string(&f.suggestions).unwrap_or_else(|_| "[]".into());
        let patch = f.patch.as_ref().and_then(|p| serde_json::to_string(p).ok());
        self.call(move |c| {
            c.execute(
                "INSERT INTO batch_fixes (id, batch, seq, kind, subject, file, words, suggestions, patch, before_hash, after_hash, state, why, applied_at, reverted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    f.id,
                    f.batch,
                    f.seq,
                    f.kind,
                    f.subject,
                    f.file,
                    f.words,
                    suggestions,
                    patch,
                    f.before_hash,
                    f.after_hash,
                    f.state,
                    f.why,
                    f.applied_at,
                    f.reverted_at
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// One fix, if it exists.
    pub async fn batch_fix(&self, id: &str) -> Result<Option<BatchFix>> {
        let id = id.to_string();
        self.call(move |c| Ok(c.query_row("SELECT * FROM batch_fixes WHERE id = ?1", params![id], from_row).optional()?)).await
    }

    /// One batch's fixes, in the order they were applied.
    pub async fn batch_fixes(&self, batch: &str) -> Result<Vec<BatchFix>> {
        let b = batch.to_string();
        self.call(move |c| {
            let mut q = c.prepare("SELECT * FROM batch_fixes WHERE batch = ?1 AND state != 'pending' ORDER BY seq, id")?;
            Ok(q.query_map(params![b], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Batches that still have a file fix to undo (a reindex has nothing to undo), newest first.
    pub async fn open_batches(&self, limit: usize) -> Result<Vec<String>> {
        let n = i64::try_from(limit).unwrap_or(i64::MAX);
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT batch FROM batch_fixes WHERE state = 'applied' AND kind != 'reindex' GROUP BY batch ORDER BY max(applied_at) DESC, batch DESC LIMIT ?1",
            )?;
            Ok(q.query_map(params![n], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Fixes whose journal row says `pending`: a stop caught them between the journal and the end.
    pub async fn pending_batch_fixes(&self) -> Result<Vec<BatchFix>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT * FROM batch_fixes WHERE state = 'pending' ORDER BY applied_at, id")?;
            Ok(q.query_map([], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Move a fix from one state to another, once: true when this call did it (a compare-and-set).
    pub async fn move_batch_fix(&self, id: &str, from: &str, to: &str) -> Result<bool> {
        let (id, from, to) = (id.to_string(), from.to_string(), to.to_string());
        self.call(move |c| Ok(c.execute("UPDATE batch_fixes SET state = ?3 WHERE id = ?1 AND state = ?2", params![id, from, to])? == 1))
            .await
    }

    /// A fix whose file was never written: its journal row goes. True when this call removed a `pending` row.
    pub async fn drop_pending_batch_fix(&self, id: &str) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| {
            let did = c.execute("DELETE FROM batch_fixes WHERE id = ?1 AND state = 'pending'", params![id])? == 1;
            if did {
                crate::empty_log(c);
            }
            Ok(did)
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

    /// The batch and state of each of these fixes (History asks which of its rows can still be undone).
    pub async fn batch_fix_states(&self, ids: &[String]) -> Result<BTreeMap<String, (String, String)>> {
        let ids = ids.to_vec();
        self.call(move |c| {
            let mut out = BTreeMap::new();
            let mut q = c.prepare("SELECT batch, state FROM batch_fixes WHERE id = ?1")?;
            for id in ids {
                if let Some(row) = q.query_row(params![id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).optional()? {
                    out.insert(id, row);
                }
            }
            Ok(out)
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
            file: Some("knowledge/vote/knowledge.yaml".into()),
            words: "Quote the value".into(),
            suggestions: vec![],
            patch: Some(Patch { start: 1, removed: vec!["a: b: c".into()], added: vec!["a: \"b: c\"".into()] }),
            before_hash: Some("b".into()),
            after_hash: Some("a".into()),
            state: "applied".into(),
            why: None,
            applied_at: at,
            reverted_at: None,
        }
    }

    #[tokio::test]
    async fn a_batch_keeps_its_fixes_in_order_and_each_is_undone_once() {
        let store = Store::in_memory().expect("store");
        let now = Utc::now();
        assert!(store.open_batches(5).await.expect("reads").is_empty());
        store.add_batch_fix(fix("b", "x", 1, now)).await.expect("adds");
        store.add_batch_fix(fix("a", "x", 0, now)).await.expect("adds");
        store.add_batch_fix(fix("c", "old", 0, now - chrono::Duration::hours(1))).await.expect("adds");
        let got = store.batch_fixes("x").await.expect("reads");
        assert_eq!(got.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(got[0].patch.as_ref().map(|p| p.start), Some(1));
        assert_eq!(store.open_batches(5).await.expect("reads"), ["x", "old"], "every batch with something to undo, newest first");
        assert_eq!(store.open_batches(1).await.expect("reads"), ["x"]);
        assert!(store.revert_batch_fix("a", now).await.expect("reverts"));
        assert!(!store.revert_batch_fix("a", now).await.expect("again"), "once");
        assert!(!store.revert_batch_fix("zzz", now).await.expect("none"));
        assert!(store.revert_batch_fix("b", now).await.expect("reverts"));
        assert_eq!(store.open_batches(5).await.expect("reads"), ["old"], "a fully undone batch is no longer open");
        assert_eq!(
            store.batch_fixes("x").await.expect("reads").iter().map(|f| f.state.as_str()).collect::<Vec<_>>(),
            ["reverted", "reverted"]
        );
    }

    #[tokio::test]
    async fn a_batch_with_only_a_reindex_or_refusals_is_not_open_and_a_journal_row_is_settled_once() {
        let store = Store::in_memory().expect("store");
        let now = Utc::now();
        let mut reindex = fix("r", "p", 0, now);
        (reindex.kind, reindex.patch, reindex.file) = ("reindex".into(), None, None);
        store.add_batch_fix(reindex).await.expect("adds");
        let mut refused = fix("n", "p", 1, now);
        (refused.state, refused.why) = ("refused".into(), Some("the file changed since the preview".into()));
        store.add_batch_fix(refused).await.expect("adds");
        assert!(store.open_batches(5).await.expect("reads").is_empty(), "nothing in it can be undone");
        assert_eq!(store.batch_fixes("p").await.expect("reads").len(), 2, "its refusal is kept beside it");
        // The journal: written pending, invisible to the batch until settled, flipped once or dropped once.
        store.add_batch_fix(BatchFix { state: "pending".into(), ..fix("j", "q", 0, now) }).await.expect("adds");
        assert!(store.batch_fixes("q").await.expect("reads").is_empty());
        assert_eq!(store.pending_batch_fixes().await.expect("lists").len(), 1);
        assert!(!store.move_batch_fix("j", "applied", "reverted").await.expect("wrong state"));
        assert!(store.move_batch_fix("j", "pending", "applied").await.expect("flips"));
        assert!(!store.move_batch_fix("j", "pending", "applied").await.expect("again"), "once");
        assert!(!store.drop_pending_batch_fix("j").await.expect("applied rows stay"));
        store.add_batch_fix(BatchFix { state: "pending".into(), ..fix("k", "q", 1, now) }).await.expect("adds");
        assert!(store.drop_pending_batch_fix("k").await.expect("drops"));
        assert!(store.batch_fix("k").await.expect("reads").is_none());
        let states = store.batch_fix_states(&["j".into(), "k".into(), "p".into()]).await.expect("reads");
        assert_eq!(states.get("j"), Some(&("q".to_string(), "applied".to_string())));
        assert_eq!(states.len(), 1, "an id that is not a fix has no state");
    }

    #[tokio::test]
    async fn only_the_four_states_exist_and_lines_that_cannot_be_read_are_an_error() {
        let store = Store::in_memory().expect("store");
        assert!(store.add_batch_fix(BatchFix { state: "bogus".into(), ..fix("z", "x", 0, Utc::now()) }).await.is_err());
        store.add_batch_fix(fix("bad", "x", 0, Utc::now())).await.expect("adds");
        store.call(|c| Ok(c.execute("UPDATE batch_fixes SET patch = 'not json' WHERE id = 'bad'", [])?)).await.expect("corrupts");
        assert!(store.batch_fix("bad").await.is_err());
        assert!(store.batch_fixes("x").await.is_err());
    }
}
