//! Values derived from knowledge packs (#15 slice 2): `state/derived.db`,
//! apart from the index, because they cost money to make. An index rebuild
//! or reindex never touches them. Each value is keyed by pack, derivation
//! and document, with the hash of the inputs it was made from.

use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::{Result, StoreError};

const VERSION: i64 = 1;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS kn_derived (
    pack        TEXT NOT NULL,
    name        TEXT NOT NULL,
    key         TEXT NOT NULL,
    inputs_hash TEXT NOT NULL,
    text        TEXT NOT NULL,
    generation  INTEGER NOT NULL,
    made_at     TEXT NOT NULL,
    cost_usd    REAL,
    error       TEXT,
    error_at    TEXT,
    PRIMARY KEY (pack, name, key)
);
CREATE TABLE IF NOT EXISTS kn_derive_calls (
    pack     TEXT NOT NULL,
    period   TEXT NOT NULL,
    cost_usd REAL NOT NULL,
    at       TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS kn_derive_calls_period ON kn_derive_calls (pack, period);
CREATE TABLE IF NOT EXISTS kn_derive_approved (
    pack      TEXT NOT NULL,
    name      TEXT NOT NULL,
    spec_hash TEXT NOT NULL,
    at        TEXT NOT NULL,
    PRIMARY KEY (pack, name)
);
"#;

/// One derived value (or a failed attempt, `text` empty and `error` set).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Derived {
    pub pack: String,
    pub name: String,
    pub key: String,
    pub inputs_hash: String,
    pub text: String,
    pub generation: i64,
    pub made_at: DateTime<Utc>,
    pub cost_usd: Option<f64>,
    pub error: Option<String>,
    pub error_at: Option<DateTime<Utc>>,
}

fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Derived> {
    Ok(Derived {
        pack: r.get(0)?,
        name: r.get(1)?,
        key: r.get(2)?,
        inputs_hash: r.get(3)?,
        text: r.get(4)?,
        generation: r.get(5)?,
        made_at: r.get(6)?,
        cost_usd: r.get(7)?,
        error: r.get(8)?,
        error_at: r.get(9)?,
    })
}

const COLUMNS: &str = "pack, name, key, inputs_hash, text, generation, made_at, cost_usd, error, error_at";

/// The derived values' own database. Cheap to clone.
#[derive(Clone, Debug)]
pub struct DerivedStore {
    conn: Arc<Mutex<Connection>>,
}

impl DerivedStore {
    pub fn open(path: &Path) -> Result<DerivedStore> {
        if let Some(dir) = path.parent() {
            crate::private_dir(dir)?;
        }
        let s = Self::init(Connection::open(path)?)?;
        for suffix in ["", "-wal", "-shm"] {
            crate::private_file(Path::new(&format!("{}{suffix}", path.display())));
        }
        Ok(s)
    }

    pub fn in_memory() -> Result<DerivedStore> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<DerivedStore> {
        conn.pragma_update(None, "busy_timeout", 5000)?;
        // A deleted row's bytes are overwritten, not left in the free page (#40 Z4-F04).
        conn.pragma_update(None, "secure_delete", true)?;
        let _: std::result::Result<String, _> = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0));
        let found: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if found > VERSION {
            return Err(StoreError::Newer { what: "the derived-values store", found, known: VERSION });
        }
        conn.execute_batch(SCHEMA)?;
        conn.pragma_update(None, "user_version", VERSION)?;
        Ok(DerivedStore { conn: Arc::new(Mutex::new(conn)) })
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut c = self.conn.lock().map_err(|_| StoreError::Task("derived store lock poisoned".into()))?;
        f(&mut c)
    }

    /// Every value of a pack's derivation, by document key.
    pub fn values(&self, pack: &str, name: &str) -> Result<Vec<Derived>> {
        self.with(|c| {
            let mut q = c.prepare(&format!("SELECT {COLUMNS} FROM kn_derived WHERE pack = ?1 AND name = ?2 ORDER BY key"))?;
            Ok(q.query_map(params![pack, name], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// The values of one document, every derivation.
    pub fn of_document(&self, pack: &str, key: &str) -> Result<Vec<Derived>> {
        self.with(|c| {
            let mut q = c.prepare(&format!("SELECT {COLUMNS} FROM kn_derived WHERE pack = ?1 AND key = ?2 ORDER BY name"))?;
            Ok(q.query_map(params![pack, key], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    pub fn get(&self, pack: &str, name: &str, key: &str) -> Result<Option<Derived>> {
        self.with(|c| {
            Ok(c.query_row(
                &format!("SELECT {COLUMNS} FROM kn_derived WHERE pack = ?1 AND name = ?2 AND key = ?3"),
                params![pack, name, key],
                from_row,
            )
            .optional()?)
        })
    }

    /// Write a value (or a failure, keeping the last good text).
    pub fn put(&self, d: &Derived) -> Result<()> {
        self.with(|c| {
            c.execute(
                &format!(
                    "INSERT INTO kn_derived ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(pack, name, key) DO UPDATE SET inputs_hash = excluded.inputs_hash, text = excluded.text,
                       generation = excluded.generation, made_at = excluded.made_at, cost_usd = excluded.cost_usd,
                       error = excluded.error, error_at = excluded.error_at"
                ),
                params![d.pack, d.name, d.key, d.inputs_hash, d.text, d.generation, d.made_at, d.cost_usd, d.error, d.error_at],
            )?;
            Ok(())
        })
    }

    /// Note a failed attempt on a value at `now`, keeping its last good text. The time comes from
    /// the caller's clock, the one its retry wait is measured on.
    pub fn fail(&self, pack: &str, name: &str, key: &str, error: &str, now: DateTime<Utc>) -> Result<()> {
        self.with(|c| {
            let n = c.execute(
                "UPDATE kn_derived SET error = ?4, error_at = ?5 WHERE pack = ?1 AND name = ?2 AND key = ?3",
                params![pack, name, key, error, now],
            )?;
            if n == 0 {
                c.execute(
                    &format!("INSERT INTO kn_derived ({COLUMNS}) VALUES (?1, ?2, ?3, '', '', 0, ?5, NULL, ?4, ?5)"),
                    params![pack, name, key, error, now],
                )?;
            }
            Ok(())
        })
    }

    /// Remove the values of documents that are gone.
    pub fn remove(&self, pack: &str, name: &str, keys: &[String]) -> Result<usize> {
        self.with(|c| {
            let mut n = 0;
            for k in keys {
                n += c.execute("DELETE FROM kn_derived WHERE pack = ?1 AND name = ?2 AND key = ?3", params![pack, name, k])?;
            }
            crate::empty_log(c);
            Ok(n)
        })
    }

    /// Forget the values the index no longer serves: of `keys` (documents
    /// that are gone), or every value of the pack (`None`: the pack was
    /// refused or its sources changed). The owner's approvals stay.
    pub fn forget(&self, pack: &str, keys: Option<&[String]>) -> Result<usize> {
        self.with(|c| {
            let n = match keys {
                None => c.execute("DELETE FROM kn_derived WHERE pack = ?1", params![pack])?,
                Some(keys) => {
                    // One transaction: a large removal is one commit, and all or nothing.
                    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                    let mut n = 0;
                    for k in keys {
                        n += tx.execute("DELETE FROM kn_derived WHERE pack = ?1 AND key = ?2", params![pack, k])?;
                    }
                    tx.commit()?;
                    n
                }
            };
            crate::empty_log(c);
            Ok(n)
        })
    }

    /// Forget a derivation (its name is gone from the pack) or a whole pack.
    pub fn drop(&self, pack: &str, name: Option<&str>) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM kn_derived WHERE pack = ?1 AND (?2 IS NULL OR name = ?2)", params![pack, name])?;
            c.execute("DELETE FROM kn_derive_approved WHERE pack = ?1 AND (?2 IS NULL OR name = ?2)", params![pack, name])?;
            crate::empty_log(c);
            Ok(())
        })
    }

    /// Record what one derive call cost, in the month `period` (`YYYY-MM`), at `at`.
    pub fn spent(&self, pack: &str, period: &str, cost_usd: f64, at: DateTime<Utc>) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO kn_derive_calls (pack, period, cost_usd, at) VALUES (?1, ?2, ?3, ?4)",
                params![pack, period, cost_usd, at],
            )?;
            Ok(())
        })
    }

    /// What a pack's derivations spent in a month.
    pub fn month(&self, pack: &str, period: &str) -> Result<f64> {
        self.with(|c| {
            Ok(c.query_row(
                "SELECT COALESCE(SUM(cost_usd), 0) FROM kn_derive_calls WHERE pack = ?1 AND period = ?2",
                params![pack, period],
                |r| r.get(0),
            )?)
        })
    }

    /// The spec a derivation was last started with by the owner's click.
    pub fn approved(&self, pack: &str, name: &str) -> Result<Option<String>> {
        self.with(|c| {
            Ok(c.query_row("SELECT spec_hash FROM kn_derive_approved WHERE pack = ?1 AND name = ?2", params![pack, name], |r| r.get(0))
                .optional()?)
        })
    }

    /// Note the owner started a derivation with `spec_hash`, at `at`.
    pub fn approve(&self, pack: &str, name: &str, spec_hash: &str, at: DateTime<Utc>) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO kn_derive_approved (pack, name, spec_hash, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(pack, name) DO UPDATE SET spec_hash = excluded.spec_hash, at = excluded.at",
                params![pack, name, spec_hash, at],
            )?;
            Ok(())
        })
    }

    /// Copy the current values of `packs` into a run's snapshot at `dest`.
    pub fn copy_into(&self, dest: &Path, packs: &[String]) -> Result<()> {
        let out = Connection::open(dest)?;
        out.execute_batch(SCHEMA)?;
        drop(out);
        self.with(|c| {
            c.execute("ATTACH DATABASE ?1 AS snap", [dest.display().to_string()])?;
            let copy = |c: &Connection| -> rusqlite::Result<()> {
                for p in packs {
                    c.execute(
                        &format!("INSERT INTO snap.kn_derived SELECT {COLUMNS} FROM kn_derived WHERE pack = ?1 AND text <> ''"),
                        [p],
                    )?;
                }
                Ok(())
            };
            let res = copy(c);
            c.execute("DETACH DATABASE snap", [])?;
            Ok(res?)
        })
    }

    /// A run's snapshot of values, opened read-only.
    pub fn open_read_only(path: &Path) -> Result<DerivedStore> {
        let conn =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        conn.pragma_update(None, "query_only", true)?;
        Ok(DerivedStore { conn: Arc::new(Mutex::new(conn)) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(key: &str, text: &str) -> Derived {
        Derived {
            pack: "p".into(),
            name: "summary".into(),
            key: key.into(),
            inputs_hash: "h".into(),
            text: text.into(),
            generation: 1,
            made_at: Utc::now(),
            cost_usd: Some(0.01),
            error: None,
            error_at: None,
        }
    }

    /// #40 Z4-F04: a value forgotten or removed is in neither the file nor its log.
    #[test]
    fn forgotten_values_leave_no_text_in_the_database_files() {
        let t = tempfile::tempdir().expect("tempdir");
        let path = t.path().join("state/derived.db");
        let s = DerivedStore::open(&path).expect("open");
        let holds = |marker: &str| {
            ["", "-wal"].iter().any(|suffix| {
                let bytes = std::fs::read(format!("{}{suffix}", path.display())).unwrap_or_default();
                bytes.windows(marker.len()).any(|w| w == marker.as_bytes())
            })
        };
        for (key, marker, forget) in
            [("0/a.md", "zq-derived-one-5521", 0), ("0/b.md", "zq-derived-two-5522", 1), ("0/c.md", "zq-derived-three-5523", 2)]
        {
            s.put(&value(key, &format!("Says {marker}."))).expect("put");
            assert!(holds(marker), "sanity: stored");
            match forget {
                0 => assert_eq!(s.remove("p", "summary", &[key.into()]).expect("removed"), 1),
                1 => assert_eq!(s.forget("p", Some(&[key.into()])).expect("forgot"), 1),
                _ => assert_eq!(s.forget("p", None).expect("forgot all"), 1),
            }
            assert!(!holds(marker), "{marker} is gone from the file and the log");
        }
        s.put(&value("0/d.md", "Says zq-derived-four-5524.")).expect("put");
        s.drop("p", None).expect("dropped");
        assert!(!holds("zq-derived-four-5524"));
    }

    #[test]
    fn values_failures_spend_approval_and_a_snapshot() {
        let t = tempfile::tempdir().expect("tempdir");
        let s = DerivedStore::open(&t.path().join("state/derived.db")).expect("open");
        s.put(&value("0/a.md", "A says x.")).expect("put");
        s.fail("p", "summary", "0/a.md", "the tool failed", Utc::now()).expect("fail");
        let a = s.get("p", "summary", "0/a.md").expect("get").expect("there");
        assert_eq!((a.text.as_str(), a.error.as_deref()), ("A says x.", Some("the tool failed")), "the last good text stays");
        s.fail("p", "summary", "0/b.md", "no answer", Utc::now()).expect("fail new");
        assert_eq!(s.values("p", "summary").expect("values").len(), 2);
        assert_eq!(s.of_document("p", "0/a.md").expect("doc").len(), 1);
        assert_eq!(s.remove("p", "summary", &["0/b.md".into()]).expect("removed"), 1);
        s.spent("p", "2026-12", 0.25, Utc::now()).expect("spent");
        s.spent("p", "2026-12", 0.5, Utc::now()).expect("spent");
        s.spent("p", "2026-11", 9.0, Utc::now()).expect("spent");
        assert!((s.month("p", "2026-12").expect("month") - 0.75).abs() < 1e-9);
        assert_eq!(s.approved("p", "summary").expect("approved"), None);
        s.approve("p", "summary", "spec1", Utc::now()).expect("approve");
        s.approve("p", "summary", "spec2", Utc::now()).expect("approve");
        assert_eq!(s.approved("p", "summary").expect("approved").as_deref(), Some("spec2"));
        s.put(&Derived { pack: "q".into(), ..value("0/q.md", "Q.") }).expect("other pack");
        let dest = t.path().join("snap.db");
        s.copy_into(&dest, &["p".into()]).expect("copied");
        let ro = DerivedStore::open_read_only(&dest).expect("ro");
        assert_eq!(ro.values("p", "summary").expect("values").len(), 1);
        assert!(ro.values("q", "summary").expect("values").is_empty(), "only the run's packs");
        assert!(ro.put(&value("0/c.md", "c")).is_err(), "read-only");
        s.drop("p", None).expect("drop");
        assert!(s.values("p", "summary").expect("values").is_empty() && s.approved("p", "summary").expect("a").is_none());
        assert!(DerivedStore::in_memory().is_ok());
    }

    #[test]
    fn a_store_from_a_newer_hangar_is_refused_and_its_version_kept() {
        let t = tempfile::tempdir().expect("tempdir");
        let path = t.path().join("derived.db");
        drop(DerivedStore::open(&path).expect("store"));
        Connection::open(&path).expect("open").pragma_update(None, "user_version", VERSION + 1).expect("version");
        let err = DerivedStore::open(&path).expect_err("refused").to_string();
        assert!(err.contains("newer Hangar"), "{err}");
        let v: i64 = Connection::open(&path).expect("open").query_row("PRAGMA user_version", [], |r| r.get(0)).expect("version");
        assert_eq!(v, VERSION + 1);
    }
}
