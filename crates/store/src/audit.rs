//! The audit log: append-only.

use hangar_core::model::AuditEntry;
use rusqlite::types::Value as Sql;
use rusqlite::{OptionalExtension, Row, params, params_from_iter};

use crate::codec::{json, to_json};
use crate::{Result, Store};

#[derive(Debug, Clone, Default)]
pub struct AuditFilter {
    /// `<kind>:<id>`, or a `<kind>:` prefix.
    pub subject: Option<String>,
    pub actor: Option<String>,
    /// Actions starting with this (`definition.`), served by the action index.
    pub action_prefix: Option<String>,
    pub limit: Option<usize>,
    /// Only entries older than the entry with this id (`at DESC, id DESC` order): the cursor a page back in time
    /// continues from. An id that is not in the log matches nothing.
    pub before: Option<String>,
}

fn from_row(r: &Row<'_>) -> rusqlite::Result<AuditEntry> {
    Ok(AuditEntry {
        id: r.get("id")?,
        at: r.get("at")?,
        actor: r.get("actor")?,
        action: r.get("action")?,
        subject: r.get("subject")?,
        detail: json(r, "detail")?,
    })
}

/// The hash of one entry over the one before it, from the stored text
/// (what verifying reads back), so it is checked exactly as written.
fn link(prev: &str, id: &str, at: &str, actor: &str, action: &str, subject: &str, detail: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for part in [prev, id, at, actor, action, subject, detail] {
        h.update((part.len() as u64).to_be_bytes());
        h.update(part.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The last entry's hash (`""` for an empty log).
fn last_hash(c: &rusqlite::Connection) -> rusqlite::Result<String> {
    let found = c.query_row("SELECT hash FROM audit WHERE hash IS NOT NULL ORDER BY rowid DESC LIMIT 1", [], |r| r.get(0)).optional()?;
    Ok(found.unwrap_or_default())
}

/// What checking the audit chain found.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ChainCheck {
    pub ok: bool,
    pub rows: usize,
    /// The first entry whose hash does not follow from the ones before it.
    pub first_bad: Option<String>,
}

/// Chain entries written before the chain existed, in the order they were
/// written (run once when the store opens; a no-op afterwards).
pub(crate) fn chain_unhashed(c: &mut rusqlite::Connection) -> rusqlite::Result<usize> {
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let row = |r: &rusqlite::Row| Ok((r.get(0)?, [r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?]));
    let rows: Vec<(i64, [String; 6])> = {
        let mut st = tx.prepare("SELECT rowid, id, at, actor, action, subject, detail FROM audit WHERE hash IS NULL ORDER BY rowid")?;
        let found = st.query_map([], row)?;
        found.collect::<rusqlite::Result<_>>()?
    };
    if rows.is_empty() {
        return Ok(0);
    }
    let before = "SELECT hash FROM audit WHERE hash IS NOT NULL AND rowid < ?1 ORDER BY rowid DESC LIMIT 1";
    let mut prev: String = tx.query_row(before, [rows[0].0], |r| r.get(0)).optional()?.unwrap_or_default();
    for (rowid, [id, at, actor, action, subject, detail]) in &rows {
        let hash = link(&prev, id, at, actor, action, subject, detail);
        tx.execute("UPDATE audit SET prev_hash = ?2, hash = ?3 WHERE rowid = ?1", params![rowid, prev, hash])?;
        prev = hash;
    }
    tx.commit()?;
    Ok(rows.len())
}

/// Append one entry, chained to the last, inside the caller's transaction: a state change and its audit row can then
/// commit together or not at all (#85).
pub(crate) fn append(tx: &rusqlite::Transaction<'_>, e: &AuditEntry) -> rusqlite::Result<()> {
    let prev = last_hash(tx)?;
    let at: String = tx.query_row("SELECT ?1", params![e.at], |r| r.get(0))?;
    let detail = to_json(&e.detail);
    let hash = link(&prev, &e.id, &at, &e.actor, &e.action, &e.subject, &detail);
    tx.execute(
        "INSERT INTO audit (id, at, actor, action, subject, detail, prev_hash, hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![e.id, at, e.actor, e.action, e.subject, detail, prev, hash],
    )?;
    Ok(())
}

impl Store {
    /// Append an entry, chained to the last one in the same step.
    pub async fn audit(&self, e: AuditEntry) -> Result<()> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            append(&tx, &e)?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Recompute the chain from the stored text: any edited, removed or
    /// inserted entry breaks it from there on.
    pub async fn verify_audit(&self) -> Result<ChainCheck> {
        self.call(|c| {
            let mut st = c.prepare("SELECT id, at, actor, action, subject, detail, prev_hash, hash FROM audit ORDER BY rowid")?;
            let mut rows = st.query([])?;
            let (mut prev, mut n) = (String::new(), 0usize);
            while let Some(r) = rows.next()? {
                n += 1;
                let id: String = r.get(0)?;
                let want = link(
                    &prev,
                    &id,
                    &r.get::<_, String>(1)?,
                    &r.get::<_, String>(2)?,
                    &r.get::<_, String>(3)?,
                    &r.get::<_, String>(4)?,
                    &r.get::<_, String>(5)?,
                );
                let (p, h): (Option<String>, Option<String>) = (r.get(6)?, r.get(7)?);
                if p.as_deref() != Some(prev.as_str()) || h.as_deref() != Some(want.as_str()) {
                    return Ok(ChainCheck { ok: false, rows: n, first_bad: Some(id) });
                }
                prev = want;
            }
            Ok(ChainCheck { ok: true, rows: n, first_bad: None })
        })
        .await
    }

    pub async fn list_audit(&self, f: AuditFilter) -> Result<Vec<AuditEntry>> {
        // A prefix query with no limit (History) reads every matching row:
        // `definition.*` rows are few next to runs and drafts.
        let cap = match (f.limit, &f.action_prefix) {
            (None, Some(_)) => i64::MAX,
            (l, _) => l.unwrap_or(300).min(5000) as i64,
        };
        self.call(move |c| {
            let mut sql = "SELECT id, at, actor, action, subject, detail FROM audit WHERE 1 = 1".to_string();
            let mut args: Vec<Sql> = Vec::new();
            if let Some(s) = f.subject {
                if s.ends_with(':') {
                    sql.push_str(" AND substr(subject, 1, ?) = ?");
                    args.push(Sql::Integer(s.len() as i64));
                } else {
                    sql.push_str(" AND subject = ?");
                }
                args.push(Sql::Text(s));
            }
            if let Some(a) = f.actor {
                sql.push_str(" AND actor = ?");
                args.push(Sql::Text(a));
            }
            if let Some(p) = f.action_prefix.filter(|p| !p.is_empty()) {
                // A range, not LIKE, so the action index serves it: the
                // upper bound is the prefix with its last character raised.
                let mut upper = p.clone();
                let last = upper.pop().map_or('\u{0}', |c| char::from_u32(u32::from(c) + 1).unwrap_or(char::MAX));
                upper.push(last);
                sql.push_str(" AND action >= ? AND action < ?");
                args.push(Sql::Text(p));
                args.push(Sql::Text(upper));
            }
            if let Some(b) = f.before {
                sql.push_str(" AND (at, id) < (SELECT at, id FROM audit WHERE id = ?)");
                args.push(Sql::Text(b));
            }
            sql.push_str(" ORDER BY at DESC, id DESC LIMIT ?");
            args.push(Sql::Integer(cap));
            let mut stmt = c.prepare(&sql)?;
            Ok(stmt.query_map(params_from_iter(args), from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn entry(n: u32) -> AuditEntry {
        AuditEntry {
            id: format!("e{n}"),
            at: Utc::now(),
            actor: "me".into(),
            action: "draft.approved".into(),
            subject: format!("draft:{n}"),
            detail: serde_json::json!({ "n": n }),
        }
    }

    #[tokio::test]
    async fn entries_are_filtered_by_action_prefix() {
        let s = Store::in_memory().expect("store");
        for (n, action) in ["definition.tuned", "draft.approved", "definition.evolved", "definitions.other"].iter().enumerate() {
            let mut e = entry(n as u32);
            e.action = (*action).into();
            s.audit(e).await.expect("audit");
        }
        let got = s.list_audit(AuditFilter { action_prefix: Some("definition.".into()), ..Default::default() }).await.expect("list");
        let mut actions: Vec<String> = got.into_iter().map(|e| e.action).collect();
        actions.sort();
        assert_eq!(actions, ["definition.evolved", "definition.tuned"]);
    }

    #[tokio::test]
    async fn the_log_pages_back_from_the_last_entry_seen() {
        let s = Store::in_memory().expect("store");
        for n in 0..5 {
            let mut e = entry(n);
            e.at = chrono::DateTime::from_timestamp(1_700_000_000 + i64::from(n), 0).expect("time");
            s.audit(e).await.expect("audit");
        }
        let ids = |v: Vec<AuditEntry>| v.into_iter().map(|e| e.id).collect::<Vec<_>>();
        let first = s.list_audit(AuditFilter { limit: Some(2), ..Default::default() }).await.expect("first");
        assert_eq!(ids(first), ["e4", "e3"]);
        let second = s.list_audit(AuditFilter { limit: Some(2), before: Some("e3".into()), ..Default::default() }).await.expect("second");
        assert_eq!(ids(second), ["e2", "e1"]);
        let last = s.list_audit(AuditFilter { limit: Some(2), before: Some("e1".into()), ..Default::default() }).await.expect("last");
        assert_eq!(ids(last), ["e0"]);
        let unknown = s.list_audit(AuditFilter { before: Some("nope".into()), ..Default::default() }).await.expect("unknown");
        assert!(unknown.is_empty(), "an id that is not in the log is no cursor");
    }

    #[tokio::test]
    async fn the_chain_finds_an_edited_or_removed_entry() {
        let s = Store::in_memory().expect("store");
        assert_eq!(s.verify_audit().await.expect("empty"), ChainCheck { ok: true, rows: 0, first_bad: None });
        for n in 0..4 {
            s.audit(entry(n)).await.expect("audit");
        }
        assert_eq!(s.verify_audit().await.expect("ok"), ChainCheck { ok: true, rows: 4, first_bad: None });
        // Someone edits an entry in the middle: the chain breaks there.
        s.call(|c| Ok(c.execute("UPDATE audit SET detail = '{\"n\":9}' WHERE id = 'e2'", [])?)).await.expect("tamper");
        assert_eq!(s.verify_audit().await.expect("broken").first_bad.as_deref(), Some("e2"));
        s.call(|c| Ok(c.execute("UPDATE audit SET detail = '{\"n\":2}' WHERE id = 'e2'", [])?)).await.expect("restore");
        // … or removes one: the next entry no longer follows.
        s.call(|c| Ok(c.execute("DELETE FROM audit WHERE id = 'e1'", [])?)).await.expect("remove");
        assert_eq!(s.verify_audit().await.expect("broken").first_bad.as_deref(), Some("e2"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_handles_on_one_file_write_one_linear_chain() {
        // #40 DATA-F05: two processes are two handles; a deferred transaction
        // could fail at once (SQLITE_BUSY_SNAPSHOT) instead of waiting.
        let t = tempfile::tempdir().expect("tempdir");
        let path = t.path().join("hangar.db");
        let (a, b) = (Store::open(&path).expect("a"), Store::open(&path).expect("b"));
        let mut tasks = Vec::new();
        for (who, store) in [("a", a.clone()), ("b", b.clone())] {
            for n in 0..40u32 {
                let store = store.clone();
                tasks.push(tokio::spawn(async move {
                    let mut e = entry(n);
                    e.id = format!("{who}{n}");
                    store.audit(e).await
                }));
            }
        }
        for t in tasks {
            t.await.expect("joined").expect("every entry is written");
        }
        assert_eq!(a.verify_audit().await.expect("chain"), ChainCheck { ok: true, rows: 80, first_bad: None });
        assert_eq!(b.verify_audit().await.expect("chain"), ChainCheck { ok: true, rows: 80, first_bad: None });
    }

    #[tokio::test]
    async fn entries_from_before_the_chain_are_chained_once_in_order() {
        let s = Store::in_memory().expect("store");
        s.audit(entry(0)).await.expect("audit");
        // Two entries written by an older version (no hash), then one more chained one.
        s.call(|c| {
            for n in [1, 2] {
                c.execute(
                    "INSERT INTO audit (id, at, actor, action, subject, detail) VALUES (?1, '2026-12-01T00:00:00Z', 'me', 'x', 's', '{}')",
                    [format!("old{n}")],
                )?;
            }
            Ok(())
        })
        .await
        .expect("legacy");
        assert!(!s.verify_audit().await.expect("not yet").ok);
        let n = s.call(|c| Ok(chain_unhashed(c)?)).await.expect("chain");
        assert_eq!(n, 2);
        assert_eq!(s.call(|c| Ok(chain_unhashed(c)?)).await.expect("again"), 0, "once");
        s.audit(entry(3)).await.expect("audit");
        assert_eq!(s.verify_audit().await.expect("ok"), ChainCheck { ok: true, rows: 4, first_bad: None });
    }
}
