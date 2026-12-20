//! Who may act as the owner (#10): browser sessions.
//!
//! Reaching `127.0.0.1` is not enough to use Hangar. `hangar open` writes a
//! one-time code to `state/auth-code` (valid 30 seconds) and opens the app
//! with the code in the URL *fragment* (never sent to a server). The page
//! trades it for a session token (`POST /api/session`), keeps the token in
//! its own origin's storage and sends it as `X-Hangar-Token`. Only
//! `sha256(token)` is stored, in `state/authority`.
//!
//! No cookie: browsers send a cookie to every port of `127.0.0.1`, so another
//! local server (a demo, a dev server a run started) would receive it.
//!
//! This stops anything that can reach loopback but cannot write to `state/`
//! or run `hangar open` (a sandboxed run, a web page). A program running as
//! the owner outside any sandbox can always run `hangar open` itself.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// The file holding the sessions' hashes.
pub const AUTHORITY_FILE: &str = "state/authority";
/// The one-time code `hangar open` writes.
pub const CODE_FILE: &str = "state/auth-code";
/// Where `serve` says which address it listens on.
pub const SERVE_FILE: &str = "state/serve.json";
/// How long a code is good for.
pub const CODE_SECS: i64 = 30;
/// A session unused this long expires.
pub const IDLE_DAYS: i64 = 30;
/// Failed code attempts after which the current code is thrown away.
const MAX_FAILURES: u64 = 5;
/// How often a session's last use is written (not on every request).
const TOUCH_MINUTES: i64 = 60;

/// One browser's session (the token itself is never stored).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// `sha256(token)`, hex.
    pub hash: String,
    /// A short id to show and revoke it by (the hash's first 8 characters).
    pub id: String,
    pub label: String,
    pub created_at: DateTime<Utc>,
    pub last_used: DateTime<Utc>,
}

fn sha256(s: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// 32 random bytes from the OS, hex.
fn random_hex() -> std::io::Result<String> {
    use std::io::Read as _;
    let mut b = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Equal in constant time (for equal lengths).
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Write a private file atomically (0600, then renamed into place).
pub(crate) fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    hangar_store::private_dir(path.parent().unwrap_or(path))?;
    let tmp = path.with_extension(format!("tmp-{}", hangar_core::model::new_id()));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

fn sessions_path(home: &Path) -> PathBuf {
    home.join(AUTHORITY_FILE)
}

/// The sessions still valid now.
pub fn sessions(home: &Path) -> Vec<Session> {
    let cutoff = Utc::now() - Duration::days(IDLE_DAYS);
    std::fs::read_to_string(sessions_path(home))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<Session>>(&t).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.last_used > cutoff)
        .collect()
}

/// The file whose advisory lock every writer of the sessions file holds.
pub const AUTHORITY_LOCK_FILE: &str = "state/authority.lock";

/// Every writer of the sessions file holds this while it reads, changes and
/// saves, so a stale list is never written back over a newer one (#40 WEB-F09:
/// a "last used" touch that read before "sign out everywhere" must not
/// restore the revoked sessions). The lock is on a file, not in memory (#40
/// Y4-F04): `hangar open --rotate` runs in another process than `serve`.
struct WriteLock {
    _file: std::fs::File,
}

/// Wait for the sessions file's lock (held for a few milliseconds at a time). Released when the
/// guard is dropped, or by the operating system if the process dies.
fn write_lock(home: &Path) -> std::io::Result<WriteLock> {
    let path = home.join(AUTHORITY_LOCK_FILE);
    hangar_store::private_dir(path.parent().unwrap_or(&path))?;
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path)?;
    rustix::fs::flock(&file, rustix::fs::FlockOperation::LockExclusive).map_err(std::io::Error::from)?;
    Ok(WriteLock { _file: file })
}

fn save(home: &Path, list: &[Session]) -> std::io::Result<()> {
    write_private(&sessions_path(home), &serde_json::to_string_pretty(list).unwrap_or_else(|_| "[]".into()))
}

/// Write a new one-time code (replacing any earlier one) and return it.
pub fn new_code(home: &Path) -> std::io::Result<String> {
    let code = random_hex()?;
    let body = serde_json::json!({ "hash": sha256(&code), "at": Utc::now(), "failures": 0 }).to_string();
    write_private(&home.join(CODE_FILE), &body)?;
    Ok(code)
}

/// Trade a one-time code for a session token: the code file is claimed by
/// an atomic rename first, so a code works once even if two pages race.
/// Any failure looks the same to the caller.
pub fn claim(home: &Path, code: &str, label: &str) -> Option<String> {
    let file = home.join(CODE_FILE);
    let claimed = file.with_extension(format!("claimed-{}", hangar_core::model::new_id()));
    if std::fs::rename(&file, &claimed).is_err() {
        return None;
    }
    let text = std::fs::read_to_string(&claimed).unwrap_or_default();
    let _ = std::fs::remove_file(&claimed);
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let fresh =
        v["at"].as_str().and_then(|a| a.parse::<DateTime<Utc>>().ok()).is_some_and(|at| Utc::now() - at <= Duration::seconds(CODE_SECS));
    let right = v["hash"].as_str().is_some_and(|h| same(h, &sha256(code)));
    if !(fresh && right) {
        // A wrong guess must not spend the owner's code: put it back with
        // one more failure counted, unless too many guesses came in (then
        // it is gone for good). The count lives in the file: per home.
        let failures = v["failures"].as_u64().unwrap_or(0) + 1;
        if fresh && !right && failures < MAX_FAILURES {
            let mut back = v.clone();
            back["failures"] = failures.into();
            let _ = write_private(&file, &back.to_string());
        }
        return None;
    }
    let token = random_hex().ok()?;
    let now = Utc::now();
    let hash = sha256(&token);
    let _w = write_lock(home).ok()?;
    let mut list = sessions(home);
    list.push(Session { id: hash[..8].to_string(), hash, label: label.chars().take(60).collect(), created_at: now, last_used: now });
    save(home, &list).ok()?;
    Some(token)
}

/// The id a token's session is shown by (never the token).
pub fn session_id(token: &str) -> String {
    sha256(token)[..8].to_string()
}

/// Whether a token belongs to a live session (and note its use, now and then).
pub fn check(home: &Path, token: &str) -> bool {
    if token.len() != 64 {
        return false;
    }
    let hash = sha256(token);
    let Some(s) = sessions(home).into_iter().find(|s| same(&s.hash, &hash)) else { return false };
    if Utc::now() - s.last_used > Duration::minutes(TOUCH_MINUTES) {
        // Compare-and-set: re-read under the lock and write only if the
        // session is still there, so a sign-out in between stays a sign-out.
        // A lock that cannot be taken skips the touch; the session is still good.
        let Ok(_w) = write_lock(home) else { return true };
        let mut list = sessions(home);
        let Some(live) = list.iter_mut().find(|s| same(&s.hash, &hash)) else { return false };
        live.last_used = Utc::now();
        let _ = save(home, &list);
    }
    true
}

/// Sign every browser out.
pub fn rotate(home: &Path) -> std::io::Result<usize> {
    let _w = write_lock(home)?;
    let n = sessions(home).len();
    save(home, &[])?;
    let _ = std::fs::remove_file(home.join(CODE_FILE));
    Ok(n)
}

/// At startup: a code left by a stop is gone, and `serve` says where it listens.
pub fn started(home: &Path, listen: &str) -> std::io::Result<()> {
    let _ = std::fs::remove_file(home.join(CODE_FILE));
    write_private(&home.join(SERVE_FILE), &serde_json::json!({ "listen": listen, "pid": std::process::id() }).to_string())
}

/// The file `serve` holds locked while it runs (#40 X1-F03).
pub const LOCK_FILE: &str = "state/hangar.lock";

/// One Hangar per home: held for as long as `serve` runs. The operating
/// system lets it go when the process ends, however it ends, so a killed
/// Hangar leaves nothing to clean up.
#[derive(Debug)]
pub struct HomeLock {
    _file: std::fs::File,
}

/// Why the home could not be locked.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("another Hangar is already running on {0}; stop it first (its address is in state/serve.json)")]
    Held(PathBuf),
    #[error(
        "a foreground `hangar run` or `hangar eval` is working on {0}; let it finish (or stop it with Ctrl+C), then start serve: starting now would record that run as failed and move its folder away"
    )]
    Foreground(PathBuf),
    #[error("a `hangar serve` on {0} is still starting up; try again in a moment")]
    Recovering(PathBuf),
    #[error("cannot lock {0}: {1}")]
    Io(PathBuf, std::io::Error),
}

/// Lock the home before anything recovers or runs: a second `serve` on the
/// same home would otherwise fail the first one's live runs and move their
/// working folders away.
pub fn lock_home(home: &Path) -> Result<HomeLock, LockError> {
    let path = home.join(LOCK_FILE);
    let io = |e| LockError::Io(path.clone(), e);
    if let Some(dir) = path.parent() {
        hangar_store::private_dir(dir).map_err(io)?;
    }
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(io)?;
    match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(HomeLock { _file: file }),
        Err(e) if e == rustix::io::Errno::WOULDBLOCK => Err(LockError::Held(home.to_path_buf())),
        Err(e) => Err(io(e.into())),
    }
}

/// Whether a `serve` holds this home's lock right now, i.e. whether anything is running to
/// open (#40 Y4-F05). A home with no lock file has never been served (nothing is made for it).
/// The lock is tried and let go at once; a `serve` starting in that instant waits it out
/// ([`lock_home_patiently`]).
pub fn is_serving(home: &Path) -> bool {
    home.join(LOCK_FILE).exists() && matches!(lock_home(home), Err(LockError::Held(_)))
}

/// [`lock_home`], waiting up to a second while it is held: `hangar open` asking whether a
/// Hangar runs holds it for an instant, which must not stop a `serve` starting then.
pub fn lock_home_patiently(home: &Path) -> Result<HomeLock, LockError> {
    let mut tries = 0;
    loop {
        match lock_home(home) {
            Err(LockError::Held(_)) if tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            other => return other,
        }
    }
}

/// Forget where `serve` listened: it stopped, so `serve.json` must not point `hangar open`
/// at an address nothing answers on (#40 Y4-F05).
pub fn stopped(home: &Path) {
    let _ = std::fs::remove_file(home.join(SERVE_FILE));
}

/// Held, shared, by a foreground `hangar run` or `hangar eval` for as long as it works; `serve`
/// holds it exclusively while it recovers, so recovery never fails a run a terminal is watching
/// nor moves its folder away (#40 Y4-F02).
#[derive(Debug)]
pub struct ForegroundLock {
    _file: std::fs::File,
}

/// The file behind [`ForegroundLock`] and [`recovery_gate`].
pub const FOREGROUND_FILE: &str = "state/foreground.lock";

fn foreground_file(home: &Path) -> Result<(std::fs::File, PathBuf), LockError> {
    let path = home.join(FOREGROUND_FILE);
    let io = |e| LockError::Io(path.clone(), e);
    if let Some(dir) = path.parent() {
        hangar_store::private_dir(dir).map_err(io)?;
    }
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(io)?;
    Ok((file, path))
}

/// Register a foreground run or eval of this home. A `serve` that is recovering right now
/// finishes first (a few seconds at most); `serve` itself never blocks a foreground run.
pub async fn hold_foreground(home: &Path) -> Result<ForegroundLock, LockError> {
    hold_foreground_for(home, 40).await
}

async fn hold_foreground_for(home: &Path, tries: u32) -> Result<ForegroundLock, LockError> {
    let (file, path) = foreground_file(home)?;
    for _ in 0..tries {
        match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockShared) {
            Ok(()) => return Ok(ForegroundLock { _file: file }),
            Err(e) if e == rustix::io::Errno::WOULDBLOCK => tokio::time::sleep(std::time::Duration::from_millis(250)).await,
            Err(e) => return Err(LockError::Io(path, e.into())),
        }
    }
    Err(LockError::Recovering(home.to_path_buf()))
}

/// What `serve` holds while it recovers: refused while a foreground run or eval is working,
/// since recovery would record that run as failed and move its working folder away.
pub fn recovery_gate(home: &Path) -> Result<ForegroundLock, LockError> {
    let (file, path) = foreground_file(home)?;
    match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(ForegroundLock { _file: file }),
        Err(e) if e == rustix::io::Errno::WOULDBLOCK => Err(LockError::Foreground(home.to_path_buf())),
        Err(e) => Err(LockError::Io(path, e.into())),
    }
}

/// The address a running `serve` listens on, if it said.
pub fn serving(home: &Path) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(home.join(SERVE_FILE)).ok()?).ok()?;
    v["listen"].as_str().map(String::from)
}

impl crate::Engine {
    /// Trade a one-time code for a session token, audited.
    pub async fn open_session(&self, code: &str, label: &str) -> Option<String> {
        let token = claim(self.layout().root(), code, label)?;
        self.audit("me", "auth.opened", "session".into(), serde_json::json!({ "label": label })).await;
        Some(token)
    }

    /// Sign every browser out, audited. Returns how many were signed out.
    pub async fn rotate_sessions(&self, by: &str) -> crate::Result<usize> {
        let n = rotate(self.layout().root()).map_err(|e| crate::EngineError::Io(e.to_string()))?;
        self.audit(by, "auth.rotated", "session".into(), serde_json::json!({ "sessions": n })).await;
        // Open live feeds check their session on the next message and end.
        self.inner.bus.publish("session", None);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writers_wait_on_a_file_lock_so_a_stale_touch_never_restores_a_signed_out_session() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path();
        let code = new_code(home).expect("code");
        let token = claim(home, &code, "Safari").expect("session");
        // Idle for two hours: the next check is a touch, which reads, then writes under the lock.
        let mut list = sessions(home);
        list[0].last_used = Utc::now() - Duration::hours(2);
        save(home, &list).expect("saved");

        // Another process signs everyone out: it holds the same file lock (a second handle here).
        let held = write_lock(home).expect("lock");
        let (h, tk) = (home.to_path_buf(), token.clone());
        let touch = std::thread::spawn(move || check(&h, &tk));
        let rotate_elsewhere = std::thread::spawn({
            let h = home.to_path_buf();
            move || rotate(&h)
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!touch.is_finished() && !rotate_elsewhere.is_finished(), "both wait for the lock");
        save(home, &[]).expect("sign out");
        drop(held);
        assert!(!touch.join().expect("join"), "the touch re-read under the lock and found the session gone");
        rotate_elsewhere.join().expect("join").expect("rotated");
        assert!(sessions(home).is_empty(), "the sign-out stands");
        assert!(!check(home, &token));
    }

    #[test]
    fn a_home_that_cannot_hold_the_lock_file_says_so() {
        let t = tempfile::tempdir().expect("tempdir");
        let file = t.path().join("not-a-folder");
        std::fs::write(&file, "x").expect("file");
        assert!(write_lock(&file).is_err());
        assert!(rotate(&file).is_err(), "a sign-out that cannot be made says so");
        assert!(claim(&file, "x", "y").is_none());
    }

    #[test]
    fn a_stopped_serve_is_forgotten_and_a_running_one_is_seen() {
        let t = tempfile::tempdir().expect("tempdir");
        assert!(!is_serving(t.path()));
        assert!(!t.path().join(LOCK_FILE).exists(), "asking makes nothing in a folder never served");
        started(t.path(), "127.0.0.1:7990").expect("started");
        assert_eq!(serving(t.path()).as_deref(), Some("127.0.0.1:7990"));
        let _held = lock_home(t.path()).expect("lock");
        assert!(is_serving(t.path()));
        stopped(t.path());
        assert!(serving(t.path()).is_none());
        // A `serve` starting while the home is held for an instant (an `open` asking) waits it out.
        let home = t.path().to_path_buf();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            drop(_held);
        });
        lock_home_patiently(&home).expect("got it once let go");
        releaser.join().expect("joined");
    }

    #[test]
    fn a_home_is_locked_once_until_its_holder_lets_go() {
        let t = tempfile::tempdir().expect("tempdir");
        let held = lock_home(t.path()).expect("the first one locks");
        let second = lock_home(t.path()).expect_err("a second one is refused");
        assert!(matches!(second, LockError::Held(_)) && second.to_string().contains("already running"), "{second}");
        drop(held);
        lock_home(t.path()).expect("free again once the first lets go");
        // A home whose state folder cannot be made says so.
        let file = t.path().join("not-a-folder");
        std::fs::write(&file, "x").expect("file");
        assert!(matches!(lock_home(&file), Err(LockError::Io(..))));
    }

    #[tokio::test]
    async fn serve_recovers_only_while_no_foreground_run_works_and_a_run_waits_out_a_recovery() {
        let t = tempfile::tempdir().expect("tempdir");
        let run = hold_foreground(t.path()).await.expect("a run registers");
        let two = hold_foreground(t.path()).await.expect("runs do not exclude each other");
        let refused = recovery_gate(t.path()).expect_err("serve may not recover under a live run");
        assert!(matches!(refused, LockError::Foreground(_)) && refused.to_string().contains("move its folder away"), "{refused}");
        drop((run, two));
        let gate = recovery_gate(t.path()).expect("free once they end");
        let started = std::time::Instant::now();
        let waiting = tokio::spawn({
            let home = t.path().to_path_buf();
            async move { hold_foreground(&home).await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        drop(gate);
        assert!(waiting.await.expect("joined").is_ok(), "a run started during recovery goes on once it is over");
        assert!(started.elapsed() >= std::time::Duration::from_millis(400));
        let gate = recovery_gate(t.path()).expect("again");
        assert!(matches!(hold_foreground_for(t.path(), 2).await, Err(LockError::Recovering(_))), "a recovery that never ends is said");
        drop(gate);
        let file = t.path().join("not-a-folder");
        std::fs::write(&file, "x").expect("file");
        assert!(matches!(recovery_gate(&file), Err(LockError::Io(..))));
        assert!(matches!(hold_foreground(&file).await, Err(LockError::Io(..))));
    }

    #[test]
    fn a_code_works_once_and_a_token_is_checked_by_its_hash() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path();
        let code = new_code(home).expect("code");
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(home.join(CODE_FILE)).expect("file").permissions().mode() & 0o777, 0o600);
        let token = claim(home, &code, "Safari").expect("a session");
        assert!(claim(home, &code, "again").is_none(), "once");
        assert!(check(home, &token) && !check(home, "x") && !check(home, &"0".repeat(64)));
        let stored = std::fs::read_to_string(home.join(AUTHORITY_FILE)).expect("stored");
        assert!(!stored.contains(&token) && stored.contains(&sha256(&token)), "only the hash is kept");
        assert_eq!(sessions(home)[0].label, "Safari");
        assert_eq!(sessions(home)[0].id, session_id(&token));
        assert_eq!(rotate(home).expect("rotate"), 1);
        assert!(!check(home, &token), "signed out everywhere");
    }

    #[test]
    fn wrong_or_late_codes_fail_and_guessing_spends_the_code() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path();
        let code = new_code(home).expect("code");
        assert!(claim(home, "wrong", "x").is_none());
        assert!(claim(home, &code, "ok").is_some(), "one wrong guess does not spend the owner's code");
        let code = new_code(home).expect("code");
        for _ in 0..MAX_FAILURES {
            assert!(claim(home, "guess", "x").is_none());
        }
        assert!(claim(home, &code, "late").is_none(), "too many guesses: the code is gone");
        // A stale code.
        let code = new_code(home).expect("code");
        let old = serde_json::json!({ "hash": sha256(&code), "at": Utc::now() - Duration::seconds(CODE_SECS + 1) }).to_string();
        std::fs::write(home.join(CODE_FILE), old).expect("age it");
        assert!(claim(home, &code, "late").is_none());
        // Idle sessions expire; a start clears a left-over code and records where it listens.
        let s = Session {
            hash: sha256("t"),
            id: "x".into(),
            label: String::new(),
            created_at: Utc::now(),
            last_used: Utc::now() - Duration::days(IDLE_DAYS + 1),
        };
        save(home, &[s]).expect("save");
        assert!(sessions(home).is_empty());
        new_code(home).expect("code");
        started(home, "127.0.0.1:7878").expect("started");
        assert!(!home.join(CODE_FILE).exists());
        assert_eq!(serving(home).as_deref(), Some("127.0.0.1:7878"));
        assert!(same("ab", "ab") && !same("ab", "ac") && !same("a", "ab"));
        // A session in use is noted now and then, not on every request.
        let token = "a".repeat(64);
        let s = Session {
            hash: sha256(&token),
            id: "x".into(),
            label: String::new(),
            created_at: Utc::now(),
            last_used: Utc::now() - Duration::days(2),
        };
        save(home, &[s]).expect("save");
        assert!(check(home, &token));
        assert!(Utc::now() - sessions(home)[0].last_used < Duration::minutes(1), "touched");
    }

    #[test]
    fn a_stale_touch_never_restores_a_signed_out_session() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path().to_path_buf();
        let token = "b".repeat(64);
        let idle = || Session {
            hash: sha256(&token),
            id: "x".into(),
            label: String::new(),
            created_at: Utc::now(),
            last_used: Utc::now() - Duration::days(2),
        };
        for _ in 0..200 {
            save(&home, &[idle()]).expect("save");
            let h = home.clone();
            let tk = token.clone();
            let touch = std::thread::spawn(move || {
                for _ in 0..20 {
                    check(&h, &tk);
                }
            });
            rotate(&home).expect("rotate");
            touch.join().expect("touch thread");
            assert!(sessions(&home).is_empty(), "no session survives a sign-out");
            assert!(!check(&home, &token));
        }
    }
}
