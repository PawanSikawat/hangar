//! The knowledge index (#15): `state/knowledge.db`, apart from `hangar.db`
//! because it can always be rebuilt from its sources (a schema change drops
//! it). Packs have a **generation**, bumped when a refresh changed anything;
//! each node records the generation it was added, changed or removed in, and
//! keeps its last versions. Search is FTS5 over titles and text.
//!
//! A run never opens this file: it gets a snapshot of only the packs its
//! automation links (`snapshot`), opened read-only.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::Serialize;

use crate::{Result, StoreError};

/// 2: remote sources (#15 slice 3a): the approved signature and each source's last fetch.
const VERSION: i64 = 3;
/// A node's key, document, title and text.
pub type NodeText = (String, String, String, String);

/// The version every later one migrates from in place (an older one is rebuilt).
const MIGRATES_FROM: i64 = 2;
/// Hits kept per document in one search.
pub const HITS_PER_DOC: usize = 3;

const SCHEMA: &str = r#"
CREATE TABLE kn_packs (
    pack       TEXT PRIMARY KEY,
    generation INTEGER NOT NULL DEFAULT 0,
    label      TEXT,
    sources    TEXT NOT NULL DEFAULT '',
    indexed_at TEXT,
    docs       INTEGER NOT NULL DEFAULT 0,
    nodes      INTEGER NOT NULL DEFAULT 0,
    skipped    TEXT NOT NULL DEFAULT '[]',
    skipped_n  INTEGER NOT NULL DEFAULT 0,
    error      TEXT,
    refused    TEXT,
    approved   TEXT,
    fetches    TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE kn_docs (
    pack     TEXT NOT NULL,
    key      TEXT NOT NULL,
    size     INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    inode    INTEGER NOT NULL,
    hash     TEXT NOT NULL,
    deleted  INTEGER NOT NULL DEFAULT 0,
    split    INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (pack, key)
);
CREATE TABLE kn_nodes (
    id          INTEGER PRIMARY KEY,
    pack        TEXT NOT NULL,
    key         TEXT NOT NULL,
    doc         TEXT NOT NULL,
    kind        TEXT NOT NULL,
    title       TEXT NOT NULL,
    text        TEXT NOT NULL,
    hash        TEXT NOT NULL,
    added_gen   INTEGER NOT NULL,
    changed_gen INTEGER NOT NULL,
    changed_at  TEXT NOT NULL,
    deleted_gen INTEGER,
    ord         INTEGER NOT NULL DEFAULT 0,
    UNIQUE (pack, key)
);
CREATE INDEX kn_nodes_doc ON kn_nodes (pack, doc);
CREATE INDEX kn_nodes_gen ON kn_nodes (pack, changed_gen);
CREATE TABLE kn_history (
    node   INTEGER NOT NULL,
    generation    INTEGER NOT NULL,
    hash   TEXT NOT NULL,
    change TEXT NOT NULL,
    at     TEXT NOT NULL
);
CREATE INDEX kn_history_node ON kn_history (node, generation);
CREATE VIRTUAL TABLE kn_fts USING fts5(title, text, content='kn_nodes', content_rowid='id');
"#;

/// Keeps the full-text index in step (not in a snapshot: it is rebuilt there).
const TRIGGERS: &str = r#"
CREATE TRIGGER kn_ai AFTER INSERT ON kn_nodes BEGIN
  INSERT INTO kn_fts(rowid, title, text) VALUES (new.id, new.title, new.text);
END;
CREATE TRIGGER kn_ad AFTER DELETE ON kn_nodes BEGIN
  INSERT INTO kn_fts(kn_fts, rowid, title, text) VALUES ('delete', old.id, old.title, old.text);
END;
CREATE TRIGGER kn_au AFTER UPDATE OF title, text ON kn_nodes BEGIN
  INSERT INTO kn_fts(kn_fts, rowid, title, text) VALUES ('delete', old.id, old.title, old.text);
  INSERT INTO kn_fts(rowid, title, text) VALUES (new.id, new.title, new.text);
END;
"#;

/// A pack as last indexed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PackIndex {
    pub pack: String,
    pub generation: i64,
    /// The source's own version (a git commit, a folder hash) at that generation.
    pub label: Option<String>,
    /// The sources it was indexed from; another list means a fresh index.
    pub sources: String,
    pub indexed_at: Option<DateTime<Utc>>,
    pub docs: i64,
    pub nodes: i64,
    /// Up to 200 skipped files, `(key, why)`, and how many there were.
    pub skipped: Vec<(String, String)>,
    pub skipped_n: i64,
    pub error: Option<String>,
    /// Why Hangar does not index it at all.
    pub refused: Option<String>,
    /// The remote sources' signature the owner last started with Reindex.
    pub approved: Option<String>,
    /// Each remote source's last fetch.
    pub fetches: Vec<Fetch>,
}

/// One remote source's last fetch, for the Knowledge page.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Fetch {
    /// Its index in the pack's `sources`.
    pub source: usize,
    /// `unchanged`, `changed`, `failed`, `waiting` or `skipped`.
    pub status: String,
    pub at: Option<DateTime<Utc>>,
    /// In words: what changed, or why it failed or waits (no secrets: command errors only).
    pub detail: String,
    /// The source's own version (a GitHub folder's tree SHA), when it has one.
    pub version: Option<String>,
    /// What the source calls itself (a Google Doc's or Drive folder's title,
    /// outside text: one line, shown escaped).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// A file as last seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocStat {
    pub size: i64,
    pub mtime_ns: i64,
    pub inode: i64,
    pub hash: String,
    pub deleted: bool,
    /// The splitter version its nodes come from (`hangar_core::ksplit::SPLIT_VERSION`).
    pub split: i64,
}

/// What a refresh learned about one file.
#[derive(Debug, Clone)]
pub enum DocChange {
    /// Only its size or time changed; its text is the same.
    Touched { key: String, stat: DocStat },
    /// New or changed text, as nodes (the document first), in file order.
    Text { key: String, stat: DocStat, nodes: Vec<hangar_core::kindex::Section> },
    /// The same text split again by a newer splitter (#15 slice 5): written
    /// silently, with no history and no changed generation, so nothing reads
    /// as changed.
    Resplit { key: String, stat: DocStat, nodes: Vec<hangar_core::kindex::Section> },
    /// It is gone.
    Removed { key: String },
}

/// One search hit.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hit {
    pub pack: String,
    pub key: String,
    pub title: String,
    pub snippet: String,
    pub generation: i64,
}

/// One node, with its history.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Node {
    pub pack: String,
    pub key: String,
    pub doc: String,
    pub kind: String,
    pub title: String,
    pub text: String,
    pub hash: String,
    pub added_gen: i64,
    pub changed_gen: i64,
    pub changed_at: DateTime<Utc>,
    pub deleted_gen: Option<i64>,
    /// `(generation, change, at)`, newest first.
    pub history: Vec<(i64, String, DateTime<Utc>)>,
}

/// A node that changed after a generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Changed {
    pub key: String,
    pub title: String,
    /// `added`, `changed` or `removed`.
    pub change: String,
    pub generation: i64,
}

/// One entry of an outline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub key: String,
    pub title: String,
    pub kind: String,
}

/// The index's own database. Cheap to clone.
#[derive(Clone, Debug)]
pub struct KnowledgeIndex {
    conn: Arc<Mutex<Connection>>,
}

impl KnowledgeIndex {
    /// Open (creating, or rebuilding when its schema is older) the index.
    pub fn open(path: &Path) -> Result<KnowledgeIndex> {
        if let Some(dir) = path.parent() {
            crate::private_dir(dir)?;
        }
        let ix = Self::init(Connection::open(path)?, true)?;
        for suffix in ["", "-wal", "-shm"] {
            crate::private_file(Path::new(&format!("{}{suffix}", path.display())));
        }
        Ok(ix)
    }

    pub fn in_memory() -> Result<KnowledgeIndex> {
        Self::init(Connection::open_in_memory()?, true)
    }

    /// A run's snapshot, read-only: nothing it can ask changes a byte.
    pub fn open_read_only(path: &Path) -> Result<KnowledgeIndex> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        conn.pragma_update(None, "query_only", true)?;
        conn.pragma_update(None, "trusted_schema", false)?;
        Ok(KnowledgeIndex { conn: Arc::new(Mutex::new(conn)) })
    }

    fn init(mut conn: Connection, triggers: bool) -> Result<KnowledgeIndex> {
        conn.pragma_update(None, "busy_timeout", 5000)?;
        // A deleted row's bytes are overwritten, not left in the free page (#40 Z4-F04).
        conn.pragma_update(None, "secure_delete", true)?;
        let _: std::result::Result<String, _> = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0));
        let version = |c: &Connection| c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0));
        if version(&conn)? != VERSION {
            // Immediate, and the version read again inside: two processes on an old index, one migrates and
            // the other waits and finds it done. A newer index is refused, never dropped (it holds the
            // owner's approvals of remote sources).
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let v = version(&tx)?;
            if v > VERSION {
                return Err(StoreError::Newer { what: "the knowledge index", found: v, known: VERSION });
            }
            if v == MIGRATES_FROM {
                // #15 slice 5: nodes in file order, and which splitter split each
                // document. Migrated in place: a rebuild would drop the owner's
                // approvals of remote sources.
                tx.execute_batch("ALTER TABLE kn_nodes ADD COLUMN ord INTEGER NOT NULL DEFAULT 0;")?;
                tx.execute_batch("ALTER TABLE kn_docs ADD COLUMN split INTEGER NOT NULL DEFAULT 1;")?;
                tx.pragma_update(None, "user_version", VERSION)?;
            } else if v != VERSION {
                // Rebuildable: an older schema is dropped and the packs reindexed.
                for t in ["kn_fts", "kn_history", "kn_nodes", "kn_docs", "kn_packs"] {
                    tx.execute_batch(&format!("DROP TABLE IF EXISTS {t};"))?;
                }
                tx.execute_batch(SCHEMA)?;
                if triggers {
                    tx.execute_batch(TRIGGERS)?;
                }
                tx.pragma_update(None, "user_version", VERSION)?;
            }
            tx.commit()?;
        }
        Ok(KnowledgeIndex { conn: Arc::new(Mutex::new(conn)) })
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut c = self.conn.lock().map_err(|_| StoreError::Task("knowledge index lock poisoned".into()))?;
        f(&mut c)
    }

    pub fn pack(&self, pack: &str) -> Result<Option<PackIndex>> {
        self.with(|c| {
            Ok(c.query_row(
                "SELECT pack, generation, label, sources, indexed_at, docs, nodes, skipped, skipped_n, error, refused, approved, fetches FROM kn_packs WHERE pack = ?1",
                [pack],
                |r| {
                    Ok(PackIndex {
                        pack: r.get(0)?,
                        generation: r.get(1)?,
                        label: r.get(2)?,
                        sources: r.get(3)?,
                        indexed_at: r.get(4)?,
                        docs: r.get(5)?,
                        nodes: r.get(6)?,
                        skipped: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
                        skipped_n: r.get(8)?,
                        error: r.get(9)?,
                        refused: r.get(10)?,
                        approved: r.get(11)?,
                        fetches: serde_json::from_str(&r.get::<_, String>(12)?).unwrap_or_default(),
                    })
                },
            )
            .optional()?)
        })
    }

    /// Write a pack's summary row.
    pub fn set_pack(&self, p: &PackIndex) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO kn_packs (pack, generation, label, sources, indexed_at, docs, nodes, skipped, skipped_n, error, refused, approved, fetches)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(pack) DO UPDATE SET generation = excluded.generation, label = excluded.label, sources = excluded.sources,
                   indexed_at = excluded.indexed_at, docs = excluded.docs, nodes = excluded.nodes, skipped = excluded.skipped,
                   skipped_n = excluded.skipped_n, error = excluded.error, refused = excluded.refused,
                   approved = excluded.approved, fetches = excluded.fetches",
                params![
                    p.pack,
                    p.generation,
                    p.label,
                    p.sources,
                    p.indexed_at,
                    p.docs,
                    p.nodes,
                    serde_json::to_string(&p.skipped).unwrap_or_else(|_| "[]".into()),
                    p.skipped_n,
                    p.error,
                    p.refused,
                    p.approved,
                    serde_json::to_string(&p.fetches).unwrap_or_else(|_| "[]".into())
                ],
            )?;
            Ok(())
        })
    }

    /// Every file of a pack as last seen (removed ones included).
    pub fn docs(&self, pack: &str) -> Result<HashMap<String, DocStat>> {
        self.with(|c| {
            let mut q = c.prepare("SELECT key, size, mtime_ns, inode, hash, deleted, split FROM kn_docs WHERE pack = ?1")?;
            let rows = q.query_map([pack], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    DocStat {
                        size: r.get(1)?,
                        mtime_ns: r.get(2)?,
                        inode: r.get(3)?,
                        hash: r.get(4)?,
                        deleted: r.get(5)?,
                        split: r.get(6)?,
                    },
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
        })
    }

    /// Apply one batch of file changes at generation `generation`, in one
    /// transaction. Returns how many nodes were added, changed or removed.
    pub fn apply(&self, pack: &str, generation: i64, batch: &[DocChange]) -> Result<usize> {
        self.with(|c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let now = Utc::now();
            let mut changed = 0;
            for ch in batch {
                match ch {
                    DocChange::Touched { key, stat } => {
                        upsert_doc(&tx, pack, key, stat)?;
                    }
                    DocChange::Removed { key } => {
                        tx.execute("UPDATE kn_docs SET deleted = 1 WHERE pack = ?1 AND key = ?2", params![pack, key])?;
                        changed += tombstone(&tx, pack, key, None, generation, now)?;
                    }
                    DocChange::Text { key, stat, nodes } => {
                        upsert_doc(&tx, pack, key, stat)?;
                        let keep: Vec<&str> = nodes.iter().map(|n| n.key.as_str()).collect();
                        changed += tombstone(&tx, pack, key, Some(&keep), generation, now)?;
                        for (ord, n) in nodes.iter().enumerate() {
                            let ord = ord as i64;
                            let hash = hangar_core::kindex::hash(&n.text);
                            let old: Option<(i64, String, Option<i64>)> = tx
                                .query_row("SELECT id, hash, deleted_gen FROM kn_nodes WHERE pack = ?1 AND key = ?2", params![pack, n.key], |r| {
                                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                                })
                                .optional()?;
                            let change = match &old {
                                Some((id, h, None)) if *h == hash => {
                                    // Unchanged, perhaps moved: its place in the file only.
                                    tx.execute("UPDATE kn_nodes SET ord = ?2 WHERE id = ?1 AND ord != ?2", params![id, ord])?;
                                    continue;
                                }
                                Some((id, _, deleted)) => {
                                    tx.execute(
                                        "UPDATE kn_nodes SET doc = ?2, kind = ?3, title = ?4, text = ?5, hash = ?6, changed_gen = ?7, changed_at = ?8, deleted_gen = NULL, ord = ?9 WHERE id = ?1",
                                        params![id, key, n.kind, n.title, n.text, hash, generation, now, ord],
                                    )?;
                                    (*id, if deleted.is_some() { "added" } else { "changed" })
                                }
                                None => {
                                    tx.execute(
                                        "INSERT INTO kn_nodes (pack, key, doc, kind, title, text, hash, added_gen, changed_gen, changed_at, ord) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?10)",
                                        params![pack, n.key, key, n.kind, n.title, n.text, hash, generation, now, ord],
                                    )?;
                                    (tx.last_insert_rowid(), "added")
                                }
                            };
                            history(&tx, change.0, generation, &hash, change.1, now)?;
                            changed += 1;
                        }
                    }
                    DocChange::Resplit { key, stat, nodes } => {
                        upsert_doc(&tx, pack, key, stat)?;
                        // New nodes date from when the document itself appeared: to
                        // anyone who saw it, nothing reads as changed.
                        let base: i64 = tx
                            .query_row(
                                "SELECT added_gen FROM kn_nodes WHERE pack = ?1 AND key = ?2 AND deleted_gen IS NULL",
                                params![pack, key],
                                |r| r.get(0),
                            )
                            .optional()?
                            .unwrap_or(generation);
                        let keep: Vec<&str> = nodes.iter().map(|n| n.key.as_str()).collect();
                        let gone: Vec<i64> = {
                            let mut q = tx.prepare("SELECT id, key FROM kn_nodes WHERE pack = ?1 AND doc = ?2 AND deleted_gen IS NULL")?;
                            let rows = q.query_map(params![pack, key], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
                            rows.filter_map(std::result::Result::ok).filter(|(_, k)| !keep.contains(&k.as_str())).map(|(id, _)| id).collect()
                        };
                        for id in gone {
                            tx.execute("DELETE FROM kn_history WHERE node = ?1", [id])?;
                            tx.execute("DELETE FROM kn_nodes WHERE id = ?1", [id])?;
                        }
                        for (ord, n) in nodes.iter().enumerate() {
                            let hash = hangar_core::kindex::hash(&n.text);
                            let n_up = tx.execute(
                                "UPDATE kn_nodes SET doc = ?3, kind = ?4, title = ?5, text = ?6, hash = ?7, ord = ?8 WHERE pack = ?1 AND key = ?2 AND deleted_gen IS NULL",
                                params![pack, n.key, key, n.kind, n.title, n.text, hash, ord as i64],
                            )?;
                            if n_up == 0 {
                                // A tombstone of the same key gives way: it was never this split's node.
                                tx.execute("DELETE FROM kn_nodes WHERE pack = ?1 AND key = ?2 AND deleted_gen IS NOT NULL", params![pack, n.key])?;
                                tx.execute(
                                    "INSERT INTO kn_nodes (pack, key, doc, kind, title, text, hash, added_gen, changed_gen, changed_at, ord) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?10)",
                                    params![pack, n.key, key, n.kind, n.title, n.text, hash, base, now, ord as i64],
                                )?;
                            }
                        }
                    }
                }
            }
            tx.commit()?;
            Ok(changed)
        })
    }

    /// Live documents and nodes of a pack.
    pub fn counts(&self, pack: &str) -> Result<(i64, i64)> {
        self.with(|c| {
            let docs = c.query_row("SELECT count(*) FROM kn_docs WHERE pack = ?1 AND deleted = 0", [pack], |r| r.get(0))?;
            let nodes = c.query_row("SELECT count(*) FROM kn_nodes WHERE pack = ?1 AND deleted_gen IS NULL", [pack], |r| r.get(0))?;
            Ok((docs, nodes))
        })
    }

    /// Forget a pack entirely (it is gone, or its sources changed).
    /// Drop everything indexed for a pack; gives back the generation it was
    /// at, so the next index can carry on from it (a follow-up that saw
    /// generation 5 must never be told nothing changed since).
    pub fn drop_pack(&self, pack: &str) -> Result<i64> {
        self.with(|c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let generation: i64 =
                tx.query_row("SELECT generation FROM kn_packs WHERE pack = ?1", [pack], |r| r.get(0)).optional()?.unwrap_or(0);
            tx.execute("DELETE FROM kn_history WHERE node IN (SELECT id FROM kn_nodes WHERE pack = ?1)", [pack])?;
            tx.execute("DELETE FROM kn_nodes WHERE pack = ?1", [pack])?;
            tx.execute("DELETE FROM kn_docs WHERE pack = ?1", [pack])?;
            tx.execute("DELETE FROM kn_packs WHERE pack = ?1", [pack])?;
            tx.commit()?;
            crate::empty_log(c);
            Ok(generation)
        })
    }

    /// Every pack the index holds.
    pub fn packs(&self) -> Result<Vec<String>> {
        self.with(|c| {
            let mut q = c.prepare("SELECT pack FROM kn_packs UNION SELECT DISTINCT pack FROM kn_nodes")?;
            Ok(q.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?)
        })
    }

    /// Search live nodes of `packs` (all when empty). `query` must come from
    /// `hangar_core::kindex::fts_query`.
    pub fn search(&self, query: &str, packs: &[String], limit: usize) -> Result<Vec<Hit>> {
        self.with(|c| {
            // The packs are filtered, and at most a few hits kept per document
            // (#15 slice 5), before the limit: neither another pack's hits nor
            // one file's functions crowd the rest out. Picked first (a window
            // cannot sit beside `snippet`), then read with their snippets.
            let packs = serde_json::to_string(packs).unwrap_or_else(|_| "[]".into());
            let ids: Vec<i64> = {
                let mut q = c.prepare(
                    "SELECT id FROM (
                       SELECT n.id AS id, rank AS r, ROW_NUMBER() OVER (PARTITION BY n.pack, n.doc ORDER BY rank) AS nth
                       FROM kn_fts JOIN kn_nodes n ON n.id = kn_fts.rowid
                       WHERE kn_fts MATCH ?1 AND n.deleted_gen IS NULL
                         AND (?3 = '[]' OR n.pack IN (SELECT value FROM json_each(?3)))
                     ) WHERE nth <= ?4 ORDER BY r LIMIT ?2",
                )?;
                q.query_map(params![query, limit as i64, packs, HITS_PER_DOC as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
            };
            let mut q = c.prepare(
                "SELECT n.pack, n.key, n.title, snippet(kn_fts, 1, '', '', ' … ', 16), n.changed_gen
                 FROM kn_fts JOIN kn_nodes n ON n.id = kn_fts.rowid
                 WHERE kn_fts MATCH ?1 AND n.id IN (SELECT value FROM json_each(?2))
                 ORDER BY rank",
            )?;
            let rows = q.query_map(params![query, serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into())], |r| {
                Ok(Hit { pack: r.get(0)?, key: r.get(1)?, title: r.get(2)?, snippet: r.get(3)?, generation: r.get(4)? })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Live nodes of `pack` whose text matches `query` (from
    /// `hangar_core::kindex::fts_query`), best first, at most `cap`: the
    /// candidates an entity's mentions are confirmed from (#15 slice 6).
    /// `(key, doc, title, text)`.
    pub fn mention_candidates(&self, pack: &str, query: &str, cap: usize) -> Result<Vec<NodeText>> {
        self.with(|c| {
            let mut q = c.prepare(
                "SELECT n.key, n.doc, n.title, n.text FROM kn_fts JOIN kn_nodes n ON n.id = kn_fts.rowid
                 WHERE kn_fts MATCH ?1 AND n.pack = ?2 AND n.deleted_gen IS NULL ORDER BY rank LIMIT ?3",
            )?;
            let rows = q.query_map(params![query, pack, cap as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Visit live nodes of `pack` whose document `keep` accepts, in key
    /// order, at most `budget`, one at a time (`(key, doc, title, text)`):
    /// nothing is held but the row being read. `true` when more were left.
    pub fn visit_nodes(
        &self,
        pack: &str,
        budget: usize,
        keep: impl Fn(&str) -> bool,
        mut visit: impl FnMut(&str, &str, &str, &str),
    ) -> Result<bool> {
        self.with(|c| {
            let mut q = c.prepare("SELECT key, doc, title, text FROM kn_nodes WHERE pack = ?1 AND deleted_gen IS NULL ORDER BY key")?;
            let mut rows = q.query(params![pack])?;
            let mut seen = 0;
            while let Some(r) = rows.next()? {
                let doc: String = r.get(1)?;
                if !keep(&doc) {
                    continue;
                }
                if seen == budget {
                    return Ok(true);
                }
                seen += 1;
                let (key, title, text): (String, String, String) = (r.get(0)?, r.get(2)?, r.get(3)?);
                visit(&key, &doc, &title, &text);
            }
            Ok(false)
        })
    }

    /// One node (removed ones too), with its history.
    pub fn node(&self, pack: &str, key: &str) -> Result<Option<Node>> {
        self.with(|c| {
            let n = c
                .query_row(
                    "SELECT id, pack, key, doc, kind, title, text, hash, added_gen, changed_gen, changed_at, deleted_gen FROM kn_nodes WHERE pack = ?1 AND key = ?2",
                    params![pack, key],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            Node {
                                pack: r.get(1)?,
                                key: r.get(2)?,
                                doc: r.get(3)?,
                                kind: r.get(4)?,
                                title: r.get(5)?,
                                text: r.get(6)?,
                                hash: r.get(7)?,
                                added_gen: r.get(8)?,
                                changed_gen: r.get(9)?,
                                changed_at: r.get(10)?,
                                deleted_gen: r.get(11)?,
                                history: vec![],
                            },
                        ))
                    },
                )
                .optional()?;
            let Some((id, mut n)) = n else { return Ok(None) };
            let mut q = c.prepare("SELECT generation, change, at FROM kn_history WHERE node = ?1 ORDER BY generation DESC, rowid DESC")?;
            n.history = q.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Some(n))
        })
    }

    /// A document's sections, or (`doc` = `None`) a pack's documents; live ones, at most `limit`.
    pub fn outline(&self, pack: &str, doc: Option<&str>, limit: usize) -> Result<Vec<Entry>> {
        self.with(|c| {
            let rows = match doc {
                Some(d) => {
                    let mut q = c.prepare("SELECT key, title, kind FROM kn_nodes WHERE pack = ?1 AND doc = ?2 AND deleted_gen IS NULL ORDER BY ord, id LIMIT ?3")?;
                    q.query_map(params![pack, d, limit as i64], |r| Ok(Entry { key: r.get(0)?, title: r.get(1)?, kind: r.get(2)? }))?
                        .collect::<rusqlite::Result<Vec<_>>>()?
                }
                None => {
                    let mut q = c.prepare("SELECT key, title, kind FROM kn_nodes WHERE pack = ?1 AND kind = 'document' AND deleted_gen IS NULL ORDER BY key LIMIT ?2")?;
                    q.query_map(params![pack, limit as i64], |r| Ok(Entry { key: r.get(0)?, title: r.get(1)?, kind: r.get(2)? }))?
                        .collect::<rusqlite::Result<Vec<_>>>()?
                }
            };
            Ok(rows)
        })
    }

    /// A document's live nodes (itself first, then its sections), as
    /// `(key, text, changed generation)`.
    pub fn document_nodes(&self, pack: &str, doc: &str) -> Result<Vec<(String, String, i64)>> {
        self.with(|c| {
            let mut q = c.prepare(
                "SELECT key, text, changed_gen FROM kn_nodes WHERE pack = ?1 AND doc = ?2 AND deleted_gen IS NULL ORDER BY ord, id",
            )?;
            Ok(q.query_map(params![pack, doc], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// A document's live nodes in order: `(key, title, text)`.
    pub fn document_sections(&self, pack: &str, doc: &str) -> Result<Vec<(String, String, String)>> {
        self.with(|c| {
            let mut q =
                c.prepare("SELECT key, title, text FROM kn_nodes WHERE pack = ?1 AND doc = ?2 AND deleted_gen IS NULL ORDER BY ord, id")?;
            Ok(q.query_map(params![pack, doc], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Nodes added, changed or removed after generation `after`, newest first, at most `limit`.
    pub fn changed_since(&self, pack: &str, after: i64, limit: usize) -> Result<Vec<Changed>> {
        self.with(|c| {
            let mut q = c.prepare(
                "SELECT key, title, CASE WHEN deleted_gen > ?2 THEN 'removed' WHEN added_gen > ?2 THEN 'added' ELSE 'changed' END,
                        COALESCE(deleted_gen, changed_gen)
                 FROM kn_nodes WHERE pack = ?1 AND (changed_gen > ?2 OR deleted_gen > ?2)
                   AND NOT (COALESCE(deleted_gen, 0) > ?2 AND added_gen > ?2)
                 ORDER BY COALESCE(deleted_gen, changed_gen) DESC, key LIMIT ?3",
            )?;
            let rows = q.query_map(params![pack, after, limit as i64], |r| {
                Ok(Changed { key: r.get(0)?, title: r.get(1)?, change: r.get(2)?, generation: r.get(3)? })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Copy only `packs` into a new database at `dest` (0600), for one run.
    pub fn snapshot(&self, dest: &Path, packs: &[String]) -> Result<()> {
        let _ = std::fs::remove_file(dest);
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(dest)?;
        }
        let out = Connection::open(dest)?;
        out.execute_batch(SCHEMA)?;
        out.pragma_update(None, "user_version", VERSION)?;
        drop(out);
        self.with(|c| {
            c.execute("ATTACH DATABASE ?1 AS snap", [dest.display().to_string()])?;
            let copy = |c: &Connection| -> rusqlite::Result<()> {
                for p in packs {
                    c.execute("INSERT INTO snap.kn_packs SELECT * FROM kn_packs WHERE pack = ?1", [p])?;
                    c.execute("INSERT INTO snap.kn_docs SELECT * FROM kn_docs WHERE pack = ?1", [p])?;
                    c.execute("INSERT INTO snap.kn_nodes SELECT * FROM kn_nodes WHERE pack = ?1", [p])?;
                    c.execute(
                        "INSERT INTO snap.kn_history SELECT h.* FROM kn_history h JOIN kn_nodes n ON n.id = h.node WHERE n.pack = ?1",
                        [p],
                    )?;
                }
                c.execute("INSERT INTO snap.kn_fts(kn_fts) VALUES ('rebuild')", [])?;
                Ok(())
            };
            let res = copy(c);
            c.execute("DETACH DATABASE snap", [])?;
            Ok(res?)
        })
    }
}

fn upsert_doc(tx: &rusqlite::Transaction<'_>, pack: &str, key: &str, s: &DocStat) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO kn_docs (pack, key, size, mtime_ns, inode, hash, deleted, split) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)
         ON CONFLICT(pack, key) DO UPDATE SET size = excluded.size, mtime_ns = excluded.mtime_ns, inode = excluded.inode, hash = excluded.hash, deleted = 0, split = excluded.split",
        params![pack, key, s.size, s.mtime_ns, s.inode, s.hash, s.split],
    )?;
    Ok(())
}

/// Tombstone a document's live nodes, except `keep`. Returns how many.
fn tombstone(
    tx: &rusqlite::Transaction<'_>,
    pack: &str,
    doc: &str,
    keep: Option<&[&str]>,
    generation: i64,
    now: DateTime<Utc>,
) -> rusqlite::Result<usize> {
    let mut q = tx.prepare("SELECT id, key, hash FROM kn_nodes WHERE pack = ?1 AND doc = ?2 AND deleted_gen IS NULL")?;
    let live: Vec<(i64, String, String)> =
        q.query_map(params![pack, doc], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut n = 0;
    for (id, key, hash) in live {
        if keep.is_some_and(|k| k.contains(&key.as_str())) {
            continue;
        }
        tx.execute("UPDATE kn_nodes SET deleted_gen = ?2, changed_at = ?3 WHERE id = ?1", params![id, generation, now])?;
        history(tx, id, generation, &hash, "removed", now)?;
        n += 1;
    }
    Ok(n)
}

/// One history row; only the last `KEEP_HISTORY` are kept per node.
fn history(
    tx: &rusqlite::Transaction<'_>,
    node: i64,
    generation: i64,
    hash: &str,
    change: &str,
    at: DateTime<Utc>,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO kn_history (node, generation, hash, change, at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![node, generation, hash, change, at],
    )?;
    tx.execute(
        "DELETE FROM kn_history WHERE node = ?1 AND rowid NOT IN (SELECT rowid FROM kn_history WHERE node = ?1 ORDER BY generation DESC, rowid DESC LIMIT ?2)",
        params![node, hangar_core::kindex::KEEP_HISTORY as i64],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hangar_core::kindex::sections;

    fn stat(hash: &str) -> DocStat {
        DocStat { size: 1, mtime_ns: 1, inode: 1, hash: hash.into(), deleted: false, split: 1 }
    }

    fn text(key: &str, md: &str) -> DocChange {
        DocChange::Text { key: key.into(), stat: stat(&hangar_core::kindex::hash(md)), nodes: sections(key, md, true) }
    }

    #[test]
    fn a_search_in_one_pack_is_never_crowded_out_by_another() {
        let ix = KnowledgeIndex::in_memory().expect("index");
        let many: Vec<DocChange> = (0..20).map(|i| text(&format!("0/d{i}.md"), "# Scheduler\nscheduler scheduler scheduler\n")).collect();
        ix.apply("busy", 1, &many).expect("busy");
        ix.apply("quiet", 1, &[text("0/q.md", "# Notes\nthe scheduler once\n")]).expect("quiet");
        let hits = ix.search("\"scheduler\"", &["quiet".to_string()], 1).expect("search");
        assert_eq!(hits.iter().map(|h| h.key.as_str()).collect::<Vec<_>>(), ["0/q.md#Notes"]);
        assert_eq!(ix.search("\"scheduler\"", &[], 50).expect("all").len(), 41, "no packs: all of them");
    }

    #[test]
    fn a_changed_section_is_the_only_node_that_changes_and_history_is_kept() {
        let ix = KnowledgeIndex::in_memory().expect("index");
        assert_eq!(ix.apply("p", 1, &[text("0/a.md", "# A\none\n# B\ntwo\n"), text("0/b.md", "# C\nthree\n")]).expect("apply"), 5);
        assert_eq!(ix.counts("p").expect("counts"), (2, 5));
        assert_eq!(ix.apply("p", 2, &[text("0/a.md", "# A\none\n# B\nTWO\n")]).expect("apply"), 1, "only B changed");
        assert_eq!(ix.changed_since("p", 0, 50).expect("all").len(), 5, "everything is new after generation 0");
        let changed = ix.changed_since("p", 1, 50).expect("since");
        assert_eq!(changed.iter().map(|c| (c.key.as_str(), c.change.as_str())).collect::<Vec<_>>(), [("0/a.md#B", "changed")]);
        // A removed section, then a removed file, then the section comes back.
        ix.apply("p", 3, &[text("0/a.md", "# A\none\n")]).expect("apply");
        ix.apply("p", 4, &[DocChange::Removed { key: "0/b.md".into() }]).expect("apply");
        let since: Vec<(String, String)> = ix.changed_since("p", 2, 50).expect("since").into_iter().map(|c| (c.key, c.change)).collect();
        assert!(
            since.contains(&("0/a.md#B".into(), "removed".into())) && since.contains(&("0/b.md#C".into(), "removed".into())),
            "{since:?}"
        );
        ix.apply("p", 5, &[text("0/a.md", "# A\none\n# B\nback\n")]).expect("apply");
        let b = ix.node("p", "0/a.md#B").expect("node").expect("there");
        assert_eq!((b.deleted_gen, b.changed_gen, b.added_gen), (None, 5, 1), "revived with its id and history");
        assert_eq!(b.history.iter().map(|h| h.1.as_str()).collect::<Vec<_>>(), ["added", "removed", "changed", "added"]);
        // Added and removed after the same generation: never shown.
        ix.apply("p", 6, &[text("0/c.md", "# X\nx\n")]).expect("apply");
        ix.apply("p", 7, &[DocChange::Removed { key: "0/c.md".into() }]).expect("apply");
        assert!(ix.changed_since("p", 5, 50).expect("since").is_empty());
        assert_eq!(ix.apply("p", 8, &[DocChange::Touched { key: "0/a.md".into(), stat: stat("h") }]).expect("touch"), 0);
    }

    #[test]
    fn search_finds_live_nodes_of_the_packs_asked_and_history_is_capped() {
        let ix = KnowledgeIndex::in_memory().expect("index");
        ix.apply("p", 1, &[text("0/s.md", "# Scheduler\nmax_tis_per_query sets the batch.\n# Other\nnothing\n")]).expect("apply");
        ix.apply("q", 1, &[text("0/s.md", "# Elsewhere\nmax_tis_per_query too\n")]).expect("apply");
        let q = hangar_core::kindex::fts_query("max_tis_per_query").expect("query");
        let hits = ix.search(&q, &["p".into()], 10).expect("search");
        assert_eq!(hits.iter().map(|h| (h.pack.as_str(), h.key.as_str())).collect::<Vec<_>>(), [("p", "0/s.md#Scheduler")]);
        assert!(hits[0].snippet.contains("max_tis_per_query"));
        assert_eq!(ix.search(&q, &[], 10).expect("all").len(), 2);
        ix.apply("p", 2, &[text("0/s.md", "# Other\nnothing\n")]).expect("apply");
        assert!(ix.search(&q, &["p".into()], 10).expect("search").is_empty(), "a removed section is not found");
        for g in 3..40 {
            ix.apply("p", g, &[text("0/s.md", &format!("# Other\nv{g}\n"))]).expect("apply");
        }
        let n = ix.node("p", "0/s.md#Other").expect("node").expect("there");
        assert_eq!(n.history.len(), hangar_core::kindex::KEEP_HISTORY);
        assert_eq!(ix.outline("p", None, 10).expect("docs").iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["0/s.md"]);
        assert_eq!(ix.outline("p", Some("0/s.md"), 10).expect("sections").len(), 2);
        let nodes = ix.document_nodes("p", "0/s.md").expect("nodes");
        assert_eq!(nodes.iter().map(|n| n.0.as_str()).collect::<Vec<_>>(), ["0/s.md", "0/s.md#Other"]);
        assert_eq!(ix.packs().expect("packs").len(), 2);
        assert_eq!(ix.drop_pack("q").expect("drop"), ix.pack("q").ok().flatten().map_or(0, |p| p.generation));
        assert!(ix.node("q", "0/s.md#Elsewhere").expect("node").is_none());
    }

    /// #40 Z4-F04: a dropped pack's text is in neither the index file nor its log.
    #[test]
    fn a_dropped_pack_leaves_no_text_in_the_database_files() {
        let t = tempfile::tempdir().expect("tempdir");
        let path = t.path().join("state/knowledge.db");
        let ix = KnowledgeIndex::open(&path).expect("index");
        let marker = "zq-indexed-secret-6631";
        ix.apply("p", 1, &[text("0/a.md", &format!("# A\nthe note {marker}\n"))]).expect("apply");
        let holds = || {
            ["", "-wal"].iter().any(|suffix| {
                let bytes = std::fs::read(format!("{}{suffix}", path.display())).unwrap_or_default();
                bytes.windows(marker.len()).any(|w| w == marker.as_bytes())
            })
        };
        assert!(holds(), "sanity: indexed");
        ix.drop_pack("p").expect("drop");
        assert!(!holds(), "gone from the file and the log");
    }

    #[test]
    fn a_snapshot_holds_only_the_packs_asked_and_opens_read_only() {
        let t = tempfile::tempdir().expect("tempdir");
        let ix = KnowledgeIndex::open(&t.path().join("state/knowledge.db")).expect("index");
        ix.apply("p", 1, &[text("0/a.md", "# A\nalpha\n")]).expect("apply");
        ix.apply("secret", 1, &[text("0/s.md", "# S\nalpha hidden\n")]).expect("apply");
        ix.set_pack(&PackIndex { pack: "p".into(), generation: 1, ..Default::default() }).expect("pack");
        let dest = t.path().join("snap.db");
        ix.snapshot(&dest, &["p".into()]).expect("snapshot");
        let ro = KnowledgeIndex::open_read_only(&dest).expect("open");
        let q = hangar_core::kindex::fts_query("alpha").expect("q");
        assert_eq!(ro.search(&q, &[], 10).expect("search").len(), 1, "only the linked pack");
        assert!(ro.node("secret", "0/s.md#S").expect("node").is_none());
        assert_eq!(ro.pack("p").expect("pack").map(|p| p.generation), Some(1));
        assert!(ro.apply("p", 2, &[text("0/a.md", "# A\nchanged\n")]).is_err(), "read-only");
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&dest).expect("meta").permissions().mode() & 0o777, 0o600);
        // A schema from another version is rebuilt.
        drop(ix);
        let c = Connection::open(t.path().join("state/knowledge.db")).expect("open");
        c.pragma_update(None, "user_version", 0).expect("version");
        drop(c);
        let ix = KnowledgeIndex::open(&t.path().join("state/knowledge.db")).expect("rebuilt");
        assert!(ix.packs().expect("packs").is_empty());
    }

    #[test]
    fn an_index_from_a_newer_hangar_is_refused_and_keeps_its_approvals() {
        let t = tempfile::tempdir().expect("tempdir");
        let path = t.path().join("state/knowledge.db");
        let ix = KnowledgeIndex::open(&path).expect("index");
        ix.set_pack(&PackIndex { pack: "p".into(), generation: 1, approved: Some("r".into()), ..Default::default() }).expect("pack");
        drop(ix);
        Connection::open(&path).expect("open").pragma_update(None, "user_version", VERSION + 1).expect("version");
        let err = KnowledgeIndex::open(&path).expect_err("refused").to_string();
        assert!(err.contains("newer Hangar"), "{err}");
        let c = Connection::open(&path).expect("open");
        let n: i64 = c.query_row("SELECT count(*) FROM kn_packs WHERE approved IS NOT NULL", [], |r| r.get(0)).expect("count");
        assert_eq!(n, 1, "nothing was dropped");
    }

    #[test]
    fn two_processes_opening_a_version_2_index_at_once_both_get_it_migrated() {
        let t = tempfile::tempdir().expect("tempdir");
        for round in 0..20 {
            let path = t.path().join(format!("k{round}.db"));
            drop(KnowledgeIndex::open(&path).expect("index"));
            let c = Connection::open(&path).expect("open");
            c.execute_batch("ALTER TABLE kn_nodes DROP COLUMN ord; ALTER TABLE kn_docs DROP COLUMN split;").expect("older schema");
            c.pragma_update(None, "user_version", MIGRATES_FROM).expect("version");
            drop(c);
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let opens: Vec<_> = (0..2)
                .map(|_| {
                    let (path, barrier) = (path.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        barrier.wait();
                        KnowledgeIndex::open(&path).map(|_| ()).map_err(|e| e.to_string())
                    })
                })
                .collect();
            for o in opens {
                assert_eq!(o.join().expect("thread"), Ok(()), "round {round}");
            }
        }
    }
}
