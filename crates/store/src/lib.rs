//! Runtime records in SQLite.
//!
//! One file (`state/hangar.db`) holds every run, case, action item, draft, audit
//! entry and piece of trigger state. Definitions never live here; they are files.
//!
//! The API is async: each call runs its SQL on tokio's blocking pool while holding
//! the single connection, so the async runtime never blocks on disk.

mod alerts;
mod analyse;
mod answers;
mod audit;
mod autopilot;
mod autoretry;
mod away;
mod batch_fixes;
mod cases;
mod changes;
mod codec;
mod conversations;
mod delivery;
mod derived;
mod descriptions;
mod drafts;
mod evals;
mod friction;
mod items;
mod kgap;
mod kindex;
mod once;
mod pages;
mod recap;
mod remote;
mod runs;
mod schema;
mod send_after;
mod snooze;
mod spend;
mod state;
mod trial;
mod tune;

use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};

use rusqlite::Connection;

pub use alerts::{AlertRow, ChannelStatus, Delivery, DigestOutcome, DigestState, HeldRow, MAC as MAC_CHANNEL, MAC_LOW, MAC_QUIET};
pub use audit::{AuditFilter, ChainCheck};
pub use autoretry::{AutoRetryRow, DROPPED as RETRY_DROPPED, PENDING as RETRY_PENDING, STARTED as RETRY_STARTED};
pub use away::Return as AwayReturn;
pub use batch_fixes::BatchFix;
pub use cases::CaseFilter;
pub use changes::{ChangeFile, ChangeRecord};
pub use conversations::ConversationRow;
pub use delivery::{CLAIM_LEASE_MINUTES, CLAIMED, Notification, Slot};
pub use derived::{Derived, DerivedStore};
pub use descriptions::DescRecord;
pub use drafts::{ActionCount, DraftFilter, SentReach};
pub use friction::Light as FrictionLight;
pub use items::{ItemFilter, TriageCorrection};
pub use kgap::{GapMark, GapRow};
pub use kindex::{Changed, DocChange, DocStat, Entry, Fetch, HITS_PER_DOC, Hit, KnowledgeIndex, Node, PackIndex};
pub use pages::PageWriteRow;
pub use recap::WeekCounts;
pub use remote::{Offer, TokenUse};
pub use runs::RunFilter;
pub use send_after::Countdown;
pub use snooze::{KEEP_RETURNED_DAYS, Reoffer, SnoozeRow};
pub use spend::{Cap, MIN_SHARE_USD, Reservation, SpendRow, Totals};
pub use state::{KEEP_VERSIONS, KnowledgeState, KnowledgeVersion, TriggerState};
pub use tune::RunYield;

/// A store operation that failed.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("stored value is not valid: {0}")]
    Corrupt(String),
    #[error("{0} not found")]
    NotFound(String),
    #[error("the database task stopped: {0}")]
    Task(String),
    #[error("{what} was written by a newer Hangar (schema {found}, this one knows {known}); install the newer version")]
    Newer { what: &'static str, found: i64, known: i64 },
    #[error("cannot create the state directory: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Create `dir` (and its parents) and make it private to this user (0700).
/// Drafts, transcripts and prompts hold mail and work in progress; a folder
/// readable by other accounts on the machine would leak them.
pub fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// Make an existing file private to this user (0600).
pub(crate) fn private_file(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    if path.exists() {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

/// After deleting the owner's text: fold the write-ahead frames that still hold it into the
/// file (where `secure_delete` has overwritten it) and empty the log (#40 Z4-F04). Best effort:
/// a reader holding the log open only delays it, and in memory there is no log.
pub(crate) fn empty_log(c: &Connection) {
    let _ = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
}

/// The handle every part of the app shares. Cheap to clone.
#[derive(Clone, Debug)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    /// Where the store reads "now" for the times it stamps itself (the engine's clock, #66).
    now: NowFn,
}

/// A source of "now".
#[derive(Clone)]
struct NowFn(Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>);

impl std::fmt::Debug for NowFn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NowFn")
    }
}

impl Store {
    /// The same database, stamping the times it sets itself from `now` instead of the system
    /// clock: the engine's clock, so a test that moves time moves the stored times too (#66).
    pub fn with_clock(mut self, now: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Store {
        self.now = NowFn(Arc::new(now));
        self
    }

    /// Now, as this store reads it.
    pub(crate) fn now(&self) -> DateTime<Utc> {
        (self.now.0)()
    }

    /// Open (creating if needed) the database at `path` and bring its schema up to date.
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(dir) = path.parent() {
            private_dir(dir)?;
        }
        let store = Self::init(Connection::open(path)?)?;
        for suffix in ["", "-wal", "-shm"] {
            private_file(Path::new(&format!("{}{suffix}", path.display())));
        }
        Ok(store)
    }

    /// A private in-memory database, for tests.
    pub fn in_memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Store> {
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        // A deleted row's bytes are overwritten, not left in the free page (#40 Z4-F04).
        conn.pragma_update(None, "secure_delete", true)?;
        // WAL is not available in memory; ignore the answer.
        let _: std::result::Result<String, _> = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0));
        schema::migrate(&mut conn)?;
        // Entries written before the chain existed are chained once (#10).
        audit::chain_unhashed(&mut conn)?;
        Ok(Store { conn: Arc::new(Mutex::new(conn)), now: NowFn(Arc::new(Utc::now)) })
    }

    /// Tests only: make every insert or update of these tables fail with
    /// SQLite's own "database or disk is full", as on a full disk (`true`),
    /// or stop doing so (`false`).
    #[cfg(feature = "test-support")]
    pub async fn fail_writes(&self, tables: &[&str], fail: bool) -> Result<()> {
        let tables: Vec<String> = tables.iter().map(|t| t.to_string()).collect();
        self.call(move |c| {
            for t in &tables {
                for op in ["INSERT", "UPDATE"] {
                    let name = format!("full_{t}_{}", op.to_lowercase());
                    c.execute_batch(&format!("DROP TRIGGER IF EXISTS temp.{name}"))?;
                    if fail {
                        c.execute_batch(&format!(
                            "CREATE TEMP TRIGGER {name} BEFORE {op} ON main.{t} BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END"
                        ))?;
                    }
                }
            }
            Ok(())
        })
        .await
    }

    /// Tests only: make a write that sets a suggestion's status to `status` fail as on a full disk (`true`), or stop
    /// doing so (`false`); every other write to suggestions goes through.
    #[cfg(feature = "test-support")]
    pub async fn fail_suggestion_status(&self, status: &str, fail: bool) -> Result<()> {
        let status = status.to_string();
        self.call(move |c| {
            c.execute_batch("DROP TRIGGER IF EXISTS temp.full_suggestion_status")?;
            if fail {
                c.execute_batch(&format!(
                    "CREATE TEMP TRIGGER full_suggestion_status BEFORE UPDATE ON main.suggestions WHEN NEW.status = '{status}'
                     BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END"
                ))?;
            }
            Ok(())
        })
        .await
    }

    /// Tests only: make one run's row unreadable (its stored context is not valid), so reading it fails with an
    /// error that is not "not found" while every other run still reads and writes.
    #[cfg(feature = "test-support")]
    pub async fn break_run(&self, run_id: &str) -> Result<()> {
        let run_id = run_id.to_string();
        self.call(move |c| {
            c.execute("UPDATE runs SET context = '{' WHERE id = ?1", rusqlite::params![run_id])?;
            Ok(())
        })
        .await
    }

    /// Tests only: make every read of these tables fail ("no such table"), as an unreadable source
    /// would, by renaming them aside (`hide = true`), or put them back (`false`).
    #[cfg(feature = "test-support")]
    pub async fn hide_tables(&self, tables: &[&str], hide: bool) -> Result<()> {
        let tables: Vec<String> = tables.iter().map(|t| t.to_string()).collect();
        self.call(move |c| {
            for t in &tables {
                let sql =
                    if hide { format!("ALTER TABLE {t} RENAME TO {t}_hidden") } else { format!("ALTER TABLE {t}_hidden RENAME TO {t}") };
                c.execute_batch(&sql)?;
            }
            Ok(())
        })
        .await
    }

    /// Run `f` with the connection on the blocking pool.
    pub(crate) async fn call<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock().map_err(|_| StoreError::Task("connection lock poisoned".into()))?;
            f(&mut guard)
        })
        .await
        .map_err(|e| StoreError::Task(e.to_string()))?
    }
}
