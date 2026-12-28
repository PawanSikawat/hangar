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
/// How often a session's last use is written (not on every request).
const TOUCH_MINUTES: i64 = 60;

/// What a session may do (#91). A browser session is the owner's console; the app session is the menu bar
/// app's, which may read the counts, capture and pause (`hangar_server::guard`) and nothing else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// A browser page opened with `hangar open`; files written before scopes existed are all this.
    #[default]
    Browser,
    /// The menu bar app, minted by `hangar app connect`.
    App,
    /// A scope a newer Hangar wrote: it matches no token (and does not make the file unreadable).
    #[serde(other)]
    Unknown,
}

/// The label of the app's session in the Sessions card.
pub const APP_LABEL: &str = "Menu bar app";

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
    /// The newest moment of news this browser has actually looked at on the Today page (#49). Per
    /// session, so one browser never hides another's news; it goes when the session does.
    #[serde(default)]
    pub last_seen: Option<DateTime<Utc>>,
    /// Who holds it. Left out of the file for a browser, so a file written by an older Hangar and one written now
    /// read the same.
    #[serde(default, skip_serializing_if = "is_browser")]
    pub scope: Scope,
}

fn is_browser(s: &Scope) -> bool {
    *s == Scope::Browser
}

/// What a session stores for `token`: the plain hash for a browser, a domain-separated one for the app. An older Hangar
/// reads an app row as a browser's and, on its next save, drops the `scope` field: with a hash no browser token can have,
/// that row then matches nothing instead of becoming a full browser session.
fn stored_hash(token: &str, scope: Scope) -> String {
    match scope {
        Scope::Browser => sha256(token),
        Scope::App | Scope::Unknown => sha256(&format!("hangar-app\0{token}")),
    }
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
    let done = f.write_all(text.as_bytes()).and_then(|()| f.sync_all()).and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        // A failed save leaves no copy of the text beside the file.
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// How old a `*.tmp-*` file in `state/` must be before the sweep removes it:
/// another process may be writing one this moment.
const TEMP_GRACE: Duration = Duration::seconds(60);

/// Remove the temporary files a killed [`write_private`] left in `dir`.
pub(crate) fn sweep_private_temps(dir: &Path, now: DateTime<Utc>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let made = e.metadata().ok().filter(std::fs::Metadata::is_file).and_then(|m| m.modified().ok()).map(DateTime::<Utc>::from);
        if e.file_name().to_string_lossy().contains(".tmp-") && made.is_some_and(|t| now - t >= TEMP_GRACE) {
            let _ = std::fs::remove_file(e.path());
        }
    }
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
    let body = serde_json::json!({ "hash": sha256(&code), "at": Utc::now() }).to_string();
    // Under the same lock as a claim, so a claim in flight never spends a newer code (#40 Z2-F05).
    let _w = write_lock(home)?;
    write_private(&home.join(CODE_FILE), &body)?;
    // Pages made for an earlier code name one that no longer works.
    clear_pages(home);
    Ok(code)
}

/// Trade a one-time code for a session token. A wrong guess changes nothing: the code has 256
/// bits, so a count of failures protected nothing, and letting any local caller spend the
/// owner's code locked `hangar open` out (#40 Z2-F05). A guess is compared without any lock,
/// so a flood of wrong ones never holds up the session writers; a right one is read, compared
/// and removed again under the sessions lock, so a code works once even if two pages race.
/// Any failure looks the same to the caller.
pub fn claim(home: &Path, code: &str, label: &str) -> Option<String> {
    let file = home.join(CODE_FILE);
    let valid = || {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).ok()?).ok()?;
        let fresh = v["at"]
            .as_str()
            .and_then(|a| a.parse::<DateTime<Utc>>().ok())
            .is_some_and(|at| Utc::now() - at <= Duration::seconds(CODE_SECS));
        (fresh && v["hash"].as_str().is_some_and(|h| same(h, &sha256(code)))).then_some(())
    };
    valid()?;
    let _w = write_lock(home).ok()?;
    valid()?;
    // Spent first: a session that cannot be saved still used the code. Its page goes with it.
    std::fs::remove_file(&file).ok()?;
    clear_pages(home);
    let token = random_hex().ok()?;
    let now = Utc::now();
    let hash = sha256(&token);
    let mut list = sessions(home);
    list.push(Session {
        id: hash[..8].to_string(),
        hash,
        label: label.chars().take(60).collect(),
        created_at: now,
        last_used: now,
        last_seen: None,
        scope: Scope::Browser,
    });
    save(home, &list).ok()?;
    Some(token)
}

/// The token of the menu bar app's session (#91). It replaces every earlier app session, so there is at most one, and
/// is written under the sessions lock like any other. Only whoever can write `state/` gets one: the same authority as
/// running `hangar open`. `label` says which app version holds it. The token is returned, never stored.
pub fn connect_app(home: &Path, label: &str) -> std::io::Result<String> {
    let token = random_hex()?;
    let now = Utc::now();
    let hash = stored_hash(&token, Scope::App);
    let _w = write_lock(home)?;
    let mut list = sessions(home);
    list.retain(|s| !is_app_row(s));
    list.push(Session {
        id: hash[..8].to_string(),
        hash,
        label: format!(
            "{APP_LABEL} {}",
            label.chars().filter(|c| c.is_ascii_alphanumeric() || ".-+".contains(*c)).take(20).collect::<String>()
        )
        .trim()
        .to_string(),
        created_at: now,
        last_used: now,
        last_seen: None,
        scope: Scope::App,
    });
    save(home, &list)?;
    Ok(token)
}

/// An app session, or what one became when an older Hangar read it as a browser's and saved the file again (its hash
/// matches nothing; only its label tells): both go when the app connects or is removed. A row of a scope a newer Hangar
/// wrote is never ours to delete.
fn is_app_row(s: &Session) -> bool {
    s.scope == Scope::App || (s.scope == Scope::Browser && s.label.starts_with(APP_LABEL))
}

/// Remove the app's session (`hangar app remove`). Says whether there was one.
pub fn disconnect_app(home: &Path) -> std::io::Result<bool> {
    let _w = write_lock(home)?;
    let mut list = sessions(home);
    let before = list.len();
    list.retain(|s| !is_app_row(s));
    if list.len() == before {
        return Ok(false);
    }
    save(home, &list)?;
    Ok(true)
}

/// The app session now held, if any: its label and when it was last used.
pub fn app_session(home: &Path) -> Option<Session> {
    sessions(home).into_iter().find(|s| s.scope == Scope::App)
}

/// Where the pages that carry a sign-in link to the browser are made.
pub const OPEN_DIR: &str = "state/open";

/// A private page that forwards the browser to `url` (the sign-in link), so the link never
/// travels in the argument list of the program that opens a browser, which any local process
/// can read with `ps` (#40 Z2-F02). The page is a new 0600 file with an unpredictable name in a
/// 0700 folder under `state/`; the caller opens it, and it goes when its code is spent or replaced.
pub fn redirect_page(home: &Path, url: &str) -> std::io::Result<PathBuf> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let dir = home.join(OPEN_DIR);
    hangar_store::private_dir(&dir)?;
    let path = dir.join(format!("{}.html", &random_hex()?[..32]));
    let attr = url.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
    let script = serde_json::to_string(url).unwrap_or_default().replace('<', "\\u003c");
    let page = format!(
        "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0;url={attr}\"><title>Opening Hangar</title>\
         <script>location.replace({script})</script><p>Opening Hangar. <a href=\"{attr}\">Continue</a></p>\n"
    );
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
    f.write_all(page.as_bytes())?;
    f.sync_all()?;
    Ok(path)
}

/// Remove every sign-in page: called when a code is spent or replaced, and at startup. The pages
/// are the owner's (0600 under `state/`, which runs cannot read) and name a code at most 30
/// seconds old, so nothing waits on the browser to remove them.
fn clear_pages(home: &Path) {
    for page in std::fs::read_dir(home.join(OPEN_DIR)).into_iter().flatten().flatten() {
        let _ = std::fs::remove_file(page.path());
    }
}

/// The bundle id of the app that opens web links on macOS (the default browser), read from
/// LaunchServices' handler list as JSON (`plutil -convert json`). A sign-in page is a local
/// `.html` file, which the system would hand to whatever opens `.html` (an editor, say), so it is
/// opened in this app by name. `None` when no browser was chosen or the id is not plain.
pub fn browser_of(handlers_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(handlers_json).ok()?;
    let handlers = v["LSHandlers"].as_array()?;
    ["https", "http"].iter().find_map(|scheme| {
        handlers
            .iter()
            .find(|h| h["LSHandlerURLScheme"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(scheme)))
            .and_then(|h| h["LSHandlerRoleAll"].as_str().or_else(|| h["LSHandlerRoleViewer"].as_str()))
            .filter(|id| !id.is_empty() && id.len() <= 200 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))
            .map(str::to_string)
    })
}

/// The id a token's session is shown by (never the token).
pub fn session_id(token: &str) -> String {
    sha256(token)[..8].to_string()
}

/// Whether a token belongs to a live **browser** session (and note its use, now and then). An app token is
/// never one: everything that reads private text, decides or mints a session asks this (#91).
pub fn check(home: &Path, token: &str) -> bool {
    holds(home, token, Scope::Browser)
}

/// Whether a token belongs to the live app session (#91): the few routes the menu bar app may use.
pub fn app_check(home: &Path, token: &str) -> bool {
    holds(home, token, Scope::App)
}

fn holds(home: &Path, token: &str, scope: Scope) -> bool {
    if token.len() != 64 {
        return false;
    }
    let hash = stored_hash(token, scope);
    let Some(s) = sessions(home).into_iter().find(|s| same(&s.hash, &hash) && s.scope == scope) else { return false };
    if Utc::now() - s.last_used > Duration::minutes(TOUCH_MINUTES) {
        // Compare-and-set: re-read under the lock and write only if the
        // session is still there, so a sign-out in between stays a sign-out.
        // A lock that cannot be taken skips the touch; the session is still good.
        let Ok(_w) = write_lock(home) else { return true };
        let mut list = sessions(home);
        let Some(live) = list.iter_mut().find(|s| same(&s.hash, &hash) && s.scope == scope) else { return false };
        live.last_used = Utc::now();
        let _ = save(home, &list);
    }
    true
}

/// When the browser holding `token` last looked at the Today page (#49). `None` for a session that
/// never has, and for a token that is not a live session.
pub fn last_seen(home: &Path, token: &str) -> Option<DateTime<Utc>> {
    let hash = sha256(token);
    sessions(home).into_iter().find(|s| same(&s.hash, &hash) && s.scope == Scope::Browser).and_then(|s| s.last_seen)
}

/// Note that the browser holding `token` has looked at everything up to `through`. It only moves
/// forward, never past now, and writes under the sessions lock as a compare-and-set, so a sign-out in
/// between stays a sign-out. Returns the session's last-seen after the call, `None` when the token is
/// not a live session or the file cannot be written.
pub fn mark_seen(home: &Path, token: &str, through: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let hash = sha256(token);
    let _w = write_lock(home).ok()?;
    let mut list = sessions(home);
    let live = list.iter_mut().find(|s| same(&s.hash, &hash) && s.scope == Scope::Browser)?;
    let to = through.min(Utc::now());
    if live.last_seen.is_none_or(|old| to > old) {
        live.last_seen = Some(to);
        let kept = to;
        save(home, &list).ok()?;
        return Some(kept);
    }
    live.last_seen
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
    // Pages a stopped Hangar left behind each name a code that is long dead (#40 Z2-F02).
    clear_pages(home);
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
///
/// The lock is tried on a file opened for reading only (a lock does not need more), so that a caller that may not
/// write here, such as a run reaching `hangar app connect`, still sees whether Hangar runs and is stopped later, at
/// the first write, rather than by a "not running" that proves nothing (#91).
pub fn is_serving(home: &Path) -> bool {
    let Ok(file) = std::fs::File::open(home.join(LOCK_FILE)) else { return false };
    // Shared: it still conflicts with the exclusive lock `serve` holds, works on a read-only handle even over NFS, and two
    // callers asking at once never see each other's lock.
    matches!(rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockShared), Err(e) if e == rustix::io::Errno::WOULDBLOCK)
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

impl<S: crate::Scope> crate::Engine<S> {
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
    fn a_failed_private_write_leaves_no_temporary_file_and_old_leftovers_are_swept() {
        let t = tempfile::tempdir().expect("tempdir");
        let dir = t.path().join("state");
        std::fs::create_dir_all(dir.join("alerts.json")).expect("a directory where the file belongs: the rename fails");
        assert!(write_private(&dir.join("alerts.json"), "secret").is_err());
        let names = |d: &Path| {
            std::fs::read_dir(d).expect("dir").flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        assert_eq!(names(&dir), ["alerts.json"], "no temporary copy of the text stays");
        // What a killed process left: swept once old, kept while it may still be written.
        let fresh = dir.join("alerts.tmp-fresh");
        let stale = dir.join("serve.tmp-stale");
        std::fs::write(&fresh, "x").expect("fresh");
        std::fs::write(&stale, "x").expect("stale");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&stale).expect("open").set_modified(old).expect("age");
        sweep_private_temps(&dir, Utc::now());
        assert!(fresh.exists() && !stale.exists());
        assert!(dir.join("alerts.json").is_dir(), "other entries stay");
    }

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
        // Another test forking a program at this moment holds a copy of the lock's descriptor
        // until that program starts (it is closed on exec), so the lock may stay taken for an
        // instant after the run let go: allow that, up to a second (2026-12-21, under coverage).
        let mut again = recovery_gate(t.path());
        for _ in 0..20 {
            if again.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            again = recovery_gate(t.path());
        }
        let gate = again.expect("again");
        assert!(matches!(hold_foreground_for(t.path(), 2).await, Err(LockError::Recovering(_))), "a recovery that never ends is said");
        drop(gate);
        let file = t.path().join("not-a-folder");
        std::fs::write(&file, "x").expect("file");
        assert!(matches!(recovery_gate(&file), Err(LockError::Io(..))));
        assert!(matches!(hold_foreground(&file).await, Err(LockError::Io(..))));
    }

    #[test]
    fn a_sign_in_page_is_private_forwards_to_the_link_and_goes_when_the_code_is_spent() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path();
        let url = "http://127.0.0.1:7878/#auth=ab\"<&>";
        let page = redirect_page(home, url).expect("page");
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&page).expect("page").permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(page.parent().expect("dir")).expect("dir").permissions().mode() & 0o777, 0o700);
        let text = std::fs::read_to_string(&page).expect("read");
        assert!(
            text.contains("url=http://127.0.0.1:7878/#auth=ab&quot;&lt;&amp;&gt;") && text.contains("location.replace(\"http://"),
            "{text}"
        );
        assert!(!text.contains("<&>") && !page.to_string_lossy().contains("auth"), "escaped, and the name holds no code");
        assert_ne!(page, redirect_page(home, url).expect("another"), "an unpredictable name each time");
        // A page goes when its code is spent, when a newer code replaces it, and at a start.
        let code = new_code(home).expect("code");
        assert!(!page.exists(), "a new code clears pages made for older ones");
        let waiting = redirect_page(home, "http://127.0.0.1:1/#auth=x").expect("page");
        assert!(claim(home, "wrong", "b").is_none());
        assert!(waiting.exists(), "a wrong guess leaves it");
        assert!(claim(home, &code, "b").is_some());
        assert!(!waiting.exists(), "removed once the code was claimed");
        let stale = redirect_page(home, "http://127.0.0.1:1/#auth=y").expect("page");
        started(home, "127.0.0.1:1").expect("started");
        assert!(!stale.exists(), "a start clears pages left by a stop");
        started(&home.join("nowhere"), "127.0.0.1:1").expect("no pages folder is fine");
    }

    #[test]
    fn the_default_browser_is_read_from_the_web_link_handler() {
        let list = |items: &str| format!("{{\"LSHandlers\": [{items}]}}");
        let html = r#"{"LSHandlerContentType": "public.html", "LSHandlerRoleAll": "com.microsoft.vscode"}"#;
        let http = r#"{"LSHandlerURLScheme": "http", "LSHandlerRoleAll": "com.brave.browser"}"#;
        let https = r#"{"LSHandlerURLScheme": "HTTPS", "LSHandlerRoleViewer": "org.mozilla.firefox"}"#;
        assert_eq!(browser_of(&list(&format!("{html}, {http}"))).as_deref(), Some("com.brave.browser"), "never the .html handler");
        assert_eq!(browser_of(&list(&format!("{http}, {https}"))).as_deref(), Some("org.mozilla.firefox"), "https first");
        let odd = r#"{"LSHandlerURLScheme": "https", "LSHandlerRoleAll": "-a /bin/sh"}"#;
        assert_eq!(
            browser_of(&list(&format!("{odd}, {http}"))).as_deref(),
            Some("com.brave.browser"),
            "an id that is not plain is skipped"
        );
        assert_eq!(browser_of(&list(html)), None, "no browser chosen");
        assert_eq!(browser_of("not json"), None);
        assert_eq!(browser_of("{}"), None);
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
    fn wrong_or_late_codes_fail_and_guessing_never_spends_the_code() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path();
        let code = new_code(home).expect("code");
        for _ in 0..50 {
            assert!(claim(home, "guess", "x").is_none());
        }
        assert!(claim(home, &code, "ok").is_some(), "wrong guesses do not spend the owner's code (#40 Z2-F05)");
        // Two claims of the right code at once: exactly one session.
        let code = new_code(home).expect("code");
        let wins = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8).map(|_| s.spawn(|| claim(home, &code, "race").is_some())).collect();
            hs.into_iter().map(|h| h.join().expect("joined")).filter(|w| *w).count()
        });
        assert_eq!(wins, 1, "one code, one token");
        // A claim does not remove a newer code a second `hangar open` wrote.
        let first = new_code(home).expect("code");
        let second = new_code(home).expect("code");
        assert!(claim(home, &first, "old").is_none() && claim(home, &second, "new").is_some());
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
            last_seen: None,
            scope: Scope::Browser,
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
            last_seen: None,
            scope: Scope::Browser,
        };
        save(home, &[s]).expect("save");
        assert!(check(home, &token));
        assert!(Utc::now() - sessions(home)[0].last_used < Duration::minutes(1), "touched");
    }

    #[test]
    fn last_seen_is_per_session_forward_only_never_in_the_future_and_goes_with_the_session() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path();
        let a = claim(home, &new_code(home).expect("code"), "Safari").expect("session");
        let b = claim(home, &new_code(home).expect("code"), "Firefox").expect("session");
        assert_eq!(last_seen(home, &a), None, "never looked");
        let noon = Utc::now() - Duration::hours(3);
        assert_eq!(mark_seen(home, &a, noon), Some(noon));
        assert_eq!((last_seen(home, &a), last_seen(home, &b)), (Some(noon), None), "the other browser is not touched");
        assert_eq!(mark_seen(home, &a, noon - Duration::hours(1)), Some(noon), "never backwards");
        let later = mark_seen(home, &a, Utc::now() + Duration::days(9)).expect("clamped");
        assert!(later <= Utc::now() && later > noon, "never in the future");
        assert_eq!(mark_seen(home, &"0".repeat(64), noon), None, "not a session");
        assert_eq!(last_seen(home, &"0".repeat(64)), None);
        rotate(home).expect("rotate");
        assert_eq!((last_seen(home, &a), mark_seen(home, &a, noon)), (None, None), "gone with the session");
    }

    #[test]
    fn a_session_written_before_last_seen_existed_still_reads() {
        let t = tempfile::tempdir().expect("tempdir");
        let old = r#"[{"hash":"h","id":"i","label":"x","created_at":"2026-12-01T00:00:00Z","last_used":"2999-01-01T00:00:00Z"}]"#;
        write_private(&sessions_path(t.path()), old).expect("write");
        assert_eq!(sessions(t.path()).len(), 1);
        assert_eq!(sessions(t.path())[0].last_seen, None);
    }

    #[test]
    fn the_app_has_one_session_that_no_browser_check_accepts_and_that_a_sign_out_ends() {
        // #91
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path();
        let browser = claim(home, &new_code(home).expect("code"), "Safari").expect("session");
        let first = connect_app(home, "1.2.3").expect("app session");
        assert!(app_check(home, &first) && !check(home, &first), "an app token is not a browser session");
        assert!(check(home, &browser) && !app_check(home, &browser), "and a browser token is not the app's");
        assert_eq!(mark_seen(home, &first, Utc::now()), None);
        assert_eq!(last_seen(home, &first), None, "the Today page's news is a browser's");
        let again = connect_app(home, "1.2.3").expect("a second connect");
        assert!(app_check(home, &again) && !app_check(home, &first), "a new connect replaces the earlier app session");
        assert_eq!(sessions(home).iter().filter(|s| s.scope == Scope::App).count(), 1);
        assert_eq!(sessions(home).len(), 2, "the browser's session stays");
        assert_eq!(app_session(home).expect("app").label, "Menu bar app 1.2.3");
        let stored = std::fs::read_to_string(home.join(AUTHORITY_FILE)).expect("stored");
        assert!(!stored.contains(&again) && stored.contains(&stored_hash(&again, Scope::App)), "only the hash is kept");
        assert!(
            !stored.contains(&sha256(&again)),
            "and not the hash a browser token would have: an older Hangar that drops the scope matches nothing"
        );
        // What an older Hangar leaves after a save: the same rows without their scope.
        let mut list = sessions(home);
        list.iter_mut().for_each(|s| s.scope = Scope::Browser);
        // A scope a future Hangar wrote does not make the file unreadable and matches nothing.
        let future = std::fs::read_to_string(home.join(AUTHORITY_FILE)).expect("file").replace("\"app\"", "\"from-the-future\"");
        write_private(&sessions_path(home), &future).expect("write");
        assert_eq!(sessions(home).len(), 2);
        assert!(!check(home, &again) && !app_check(home, &again));
        // Connecting does not delete a row of a scope a newer Hangar wrote.
        connect_app(home, "9").expect("connect");
        assert!(sessions(home).iter().any(|s| s.scope == Scope::Unknown), "the newer Hangar's row stays");
        save(home, &list).expect("saved");
        assert!(!check(home, &again) && !app_check(home, &again), "a stripped app row is no session for anyone");
        save(home, &list).expect("saved");
        assert_eq!(sessions(home).len(), 2, "a dead app row, re-saved by an older Hangar, is still there");
        connect_app(home, "1.2.3").expect("a new connect");
        assert_eq!(sessions(home).len(), 2, "and goes when the app connects again: the browser's and the new app row");
        assert_eq!(stored.matches("\"scope\"").count(), 1, "a browser's session carries no scope in the file");
        // A label that is not plain is cut down to what is.
        connect_app(home, "<script>\"x\" 9").expect("connect");
        assert_eq!(app_session(home).expect("app").label, "Menu bar app scriptx9");
        // Sign out everywhere ends the app's session too; it connects again.
        assert_eq!(rotate(home).expect("rotate"), 2);
        assert!(app_session(home).is_none() && !app_check(home, &again));
        let back = connect_app(home, "").expect("again");
        assert_eq!(app_session(home).expect("app").label, "Menu bar app");
        assert!(disconnect_app(home).expect("removed") && !app_check(home, &back));
        assert!(!disconnect_app(home).expect("nothing to remove"));
        // A file that cannot be written says so.
        let file = t.path().join("not-a-folder");
        std::fs::write(&file, "x").expect("file");
        assert!(connect_app(&file, "1").is_err() && disconnect_app(&file).is_err());
    }

    #[test]
    fn a_session_file_from_before_scopes_reads_as_browser_sessions_and_is_written_back_the_same() {
        // #91
        let t = tempfile::tempdir().expect("tempdir");
        let old = r#"[{"hash":"h","id":"i","label":"x","created_at":"2026-12-01T00:00:00Z","last_used":"2999-01-01T00:00:00Z"}]"#;
        write_private(&sessions_path(t.path()), old).expect("write");
        assert_eq!(sessions(t.path())[0].scope, Scope::Browser);
        let list = sessions(t.path());
        save(t.path(), &list).expect("save");
        assert!(!std::fs::read_to_string(sessions_path(t.path())).expect("read").contains("scope"));
    }

    #[test]
    fn the_probes_stand_in_reads_the_sessions_file_the_engine_writes() {
        assert_eq!(hangar_confine::probe::SESSIONS_FILE, AUTHORITY_FILE);
    }

    #[test]
    fn serving_is_seen_without_write_access_to_the_home() {
        // #91: a run reaching `hangar app connect` must get as far as the first write, not a "not running".
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let held = lock_home(t.path()).expect("lock");
        let file = t.path().join(LOCK_FILE);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).expect("read-only");
        assert!(is_serving(t.path()), "a lock is seen through a read-only handle");
        drop(held);
        assert!(!is_serving(t.path()), "and gone once let go");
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
            last_seen: None,
            scope: Scope::Browser,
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
