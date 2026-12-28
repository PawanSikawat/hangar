//! Keeping knowledge packs fresh.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use hangar_core::registry::Knowledge;
use hangar_core::spec::knowledge::SourceSpec;
use hangar_store::KnowledgeState;

use crate::process;

/// How long one `git pull` may take.
const PULL_TIMEOUT: Duration = Duration::from_secs(180);

/// When a pack was last known fresh: the later of Hangar's own refresh and the
/// sources' own update times (a git clone's last fetch, a directory's mtime).
pub fn last_fresh(k: &Knowledge, state: &KnowledgeState) -> Option<DateTime<Utc>> {
    let from_sources = k.spec.sources.iter().filter_map(|s| source_time(k, s)).max();
    [state.refreshed_at, from_sources].into_iter().flatten().max()
}

fn source_time(k: &Knowledge, s: &SourceSpec) -> Option<DateTime<Utc>> {
    let path = hangar_core::paths::resolve(s.path()?, &k.dir);
    let probe = match s {
        SourceSpec::Git { .. } => [path.join(".git/FETCH_HEAD"), path.join(".git/HEAD")].into_iter().find(|p| p.exists())?,
        _ => path,
    };
    std::fs::metadata(probe).ok()?.modified().ok().map(DateTime::<Utc>::from)
}

/// Refresh every refreshable source. Returns a short report, or the first error.
///
/// `git pull` runs outside any sandbox, and a clone's own `.git/config` and
/// hooks can run programs. So a clone that an automation may write (inside, or
/// containing, a `write` grant, on real paths) is never pulled, and neither is a
/// clone whose own config names a program, an include or a rewrite (`unsafe_config`):
/// an agent could plant code there that Hangar would then run as you. The owner's
/// global and system git config are not read either.
pub async fn refresh(k: &Knowledge, writable: &[std::path::PathBuf]) -> Result<String, String> {
    let mut done = Vec::new();
    for s in &k.spec.sources {
        let SourceSpec::Git { path, pull: true } = s else { continue };
        let dir = hangar_core::paths::resolve(path, &k.dir);
        if !dir.join(".git").exists() {
            return Err(format!("{} is not a git clone", dir.display()));
        }
        // Real paths, both ways, as the indexer's refusal does: a link, `..` or another
        // case that reaches the clone is still the clone.
        let real = hangar_core::paths::real(&dir);
        if let Some(w) = writable.iter().find(|w| hangar_core::paths::within(&real, w) || hangar_core::paths::within(w, &real)) {
            return Err(format!(
                "{} is not pulled: an automation may write {}, and git would run what is written into the clone's config or hooks. Pull it yourself, or drop that write grant.",
                dir.display(),
                w.display()
            ));
        }
        if let Some(why) = unsafe_config(&real).await {
            // Said as what it is: a `.git` that is a file (a worktree or submodule clone) or one that redirects git is
            // not a plain clone; anything else is a setting (#88 review, cr-8).
            let what = if why.starts_with("is not in a plain") || why.starts_with("has a ") {
                format!("its .git folder {why}, so git would read its configuration from somewhere Hangar cannot check")
            } else {
                format!("its own git config {why}, and git would run it as you")
            };
            return Err(format!("{} is not pulled: {what}. Pull it yourself, or use a plain clone with no such setting.", dir.display()));
        }
        let owner = tokio::task::spawn_blocking(hangar_confine::gitguard::owner_pull_settings).await.unwrap_or_default();
        let out = git_pull(&real, &owner).await?;
        done.push(format!("{}: {}", dir.display(), out));
    }
    Ok(if done.is_empty() { "nothing to refresh".into() } else { done.join("; ") })
}

/// The most files a folder version looks at (beyond that it is "large").
const VERSION_FILE_LIMIT: usize = 20_000;

/// The longest a pack's version may take to read: a folder on a stalled mount is "unknown", not a stuck run start.
const VERSION_SECS: u64 = 5;

/// A pack's version: each path source's (the git commit, or a hash of the
/// folder's file names, sizes and times), joined. `None` for URL-only packs.
/// Cheap enough to take at the start of every run; the files are read off the
/// runtime's workers, and for a bounded time.
pub async fn version(k: &Knowledge) -> Option<String> {
    version_within(k, std::time::Duration::from_secs(VERSION_SECS)).await
}

async fn version_within(k: &Knowledge, limit: std::time::Duration) -> Option<String> {
    version_read(k, limit, |sources| {
        sources
            .into_iter()
            .map(|(git, dir)| {
                let part = if git { git_head(&dir).or_else(|| folder_hash(&dir)) } else { folder_hash(&dir) };
                part.unwrap_or_else(|| "missing".into())
            })
            .collect()
    })
    .await
}

/// What is read: each source's kind (a git clone's commit is read differently from a folder's hash) and path.
type ReadKey = Vec<(bool, PathBuf)>;

/// A read of folders' versions that is on the blocking pool right now.
struct InFlight {
    /// Which read it is, so a finished one never removes the entry of a later one.
    id: u64,
    /// Where its answer will appear.
    answer: tokio::sync::watch::Receiver<Option<Vec<String>>>,
    /// When the look that started it gives up on it: after that it is a read that is stuck, and a look that arrives
    /// answers "unknown" at once instead of waiting the limit again.
    deadline: tokio::time::Instant,
}

static READING: std::sync::Mutex<std::collections::BTreeMap<ReadKey, InFlight>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
static READ_IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn reading() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<ReadKey, InFlight>> {
    READING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Starts a read of `key` unless one is in flight: its sending end and guard, or the read already there.
fn begin(key: &ReadKey, limit: std::time::Duration) -> Result<(Sender, Reading), (Answer, tokio::time::Instant)> {
    let mut r = reading();
    if let Some(f) = r.get(key) {
        return Err((f.answer.clone(), f.deadline));
    }
    let (tx, answer) = tokio::sync::watch::channel(None);
    let id = READ_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    r.insert(key.clone(), InFlight { id, answer, deadline: tokio::time::Instant::now() + limit });
    Ok((tx, Reading { key: key.clone(), id }))
}

type Answer = tokio::sync::watch::Receiver<Option<Vec<String>>>;
type Sender = tokio::sync::watch::Sender<Option<Vec<String>>>;

/// Ends a read: its folders are free to be read again, whether the reader returned or panicked.
#[derive(Debug)]
struct Reading {
    key: ReadKey,
    id: u64,
}

impl Drop for Reading {
    fn drop(&mut self) {
        let mut r = reading();
        if r.get(&self.key).is_some_and(|f| f.id == self.id) {
            r.remove(&self.key);
        }
    }
}

/// A read of a pack's folders that a test holds open, as a console reading them at that moment would (#89 review: two
/// looks at once must agree). Not for use outside tests.
#[doc(hidden)]
#[derive(Debug)]
pub struct HeldRead {
    tx: tokio::sync::watch::Sender<Option<Vec<String>>>,
    _done: Reading,
}

#[doc(hidden)]
impl HeldRead {
    /// How many other looks are waiting for this read's answer.
    pub fn waiting(&self) -> usize {
        self.tx.receiver_count().saturating_sub(1)
    }

    /// End the read with this version (`"unknown"` for one that did not finish).
    pub fn release(self, version: &str) {
        self.tx.send_replace(Some(vec![version.to_string()]));
    }
}

/// Start a read of the pack's folders that stays open until [`HeldRead::release`]; `None` when there is nothing to
/// read, or one is in flight already (it never replaces a live one).
#[doc(hidden)]
pub fn hold_read(k: &Knowledge) -> Option<HeldRead> {
    let key = read_key(k);
    if key.is_empty() {
        return None;
    }
    let (tx, done) = begin(&key, Duration::from_secs(3600)).ok()?;
    Some(HeldRead { tx, _done: done })
}

fn read_key(k: &Knowledge) -> ReadKey {
    k.spec
        .sources
        .iter()
        .filter_map(|s| Some((matches!(s, SourceSpec::Git { .. }), hangar_core::paths::resolve(s.path()?, &k.dir).to_path_buf())))
        .collect()
}

/// [`version`] with the reading of the files given: it runs on the blocking pool and is given `limit` to finish.
async fn version_read(
    k: &Knowledge,
    limit: std::time::Duration,
    reader: impl FnOnce(ReadKey) -> Vec<String> + Send + 'static,
) -> Option<String> {
    let sources = read_key(k);
    if sources.is_empty() {
        return None;
    }
    // One read of the same folders at a time: a read that is still stuck (a stalled mount) is not joined by another
    // thread, so each run start does not park one more blocking thread on it (#88 review). A second look waits, until
    // the first gives up on it, for that read's answer and shares it: "unknown" is only a read that did not finish
    // or a folder that cannot be read, never "somebody else is reading", or two looks at once would not agree (a
    // suggestion was staled by it). One that arrives after the first gave up finds it stuck: "unknown" at once.
    let unknown = || vec!["unknown".to_string()];
    let mut parts = match begin(&sources, limit) {
        Ok((tx, done)) => {
            let read = tokio::task::spawn_blocking(move || {
                let parts = reader(sources);
                tx.send_replace(Some(parts.clone()));
                drop(done);
                parts
            });
            match tokio::time::timeout(limit, read).await {
                Ok(Ok(parts)) => parts,
                _ => unknown(),
            }
        }
        Err((mut answer, deadline)) => match tokio::time::timeout_at(deadline, answer.wait_for(Option::is_some)).await {
            Ok(Ok(got)) => got.clone().unwrap_or_else(unknown),
            _ => unknown(),
        },
    };
    match parts.len() {
        1 => parts.pop(),
        _ => Some(fnv(&parts.join("+"))[..12].to_string()),
    }
}

/// The clone's current commit, read from its files: running git here would
/// run whatever the clone's own config asks for.
fn git_head(dir: &Path) -> Option<String> {
    let git = dir.join(".git");
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    let full = match head.strip_prefix("ref: ") {
        None => head.to_string(),
        Some(r) if r.starts_with("refs/") && !r.contains("..") => match std::fs::read_to_string(git.join(r)) {
            Ok(id) => id.trim().to_string(),
            Err(_) => std::fs::read_to_string(git.join("packed-refs"))
                .ok()?
                .lines()
                .find_map(|l| l.strip_suffix(r).map(|id| id.trim().to_string()))?,
        },
        Some(_) => return None,
    };
    let ok = full.len() >= 12 && full.chars().all(|c| c.is_ascii_hexdigit());
    ok.then(|| full[..12].to_string())
}

/// A hash of every file's relative path, size and modification time.
fn folder_hash(dir: &Path) -> Option<String> {
    if !dir.exists() {
        return None;
    }
    let mut entries = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            // Editor and OS junk (and `.git`) is no part of what the pack holds.
            if hangar_core::registry::is_junk(&e.file_name()) {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(dir).map(|r| r.display().to_string()).unwrap_or_default();
                let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                entries.push(format!("{rel}\t{}\t{mtime}", meta.len()));
                if entries.len() > VERSION_FILE_LIMIT {
                    return Some(format!("large-{}", &fnv(&entries.join("\n"))[..8]));
                }
            }
        }
    }
    entries.sort();
    Some(fnv(&entries.join("\n"))[..12].to_string())
}

fn fnv(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Why a clone's own git configuration is not safe to run git against, or `None`: the one judgement
/// Hangar makes of a repository's config, shared with the end of a run (`gitguard::folder_problem`). Git itself reads
/// the file, and only plain settings may be set; a `.git` that is not a plain folder, or holds `commondir` or
/// `config.worktree`, is refused too.
async fn unsafe_config(dir: &Path) -> Option<String> {
    let git = dir.join(".git");
    tokio::task::spawn_blocking(move || hangar_confine::gitguard::folder_problem(&git))
        .await
        .unwrap_or_else(|_| Some("cannot be read".into()))
}

fn hardened_env() -> std::collections::BTreeMap<String, String> {
    hangar_confine::gitguard::hardened_env()
}

/// The environment of the pull: [`hardened_env`] (no global or system config, no prompt) plus the owner's own login and
/// address-rewrite settings from their global config ([`hangar_confine::gitguard::owner_pull_settings`]), given as
/// `GIT_CONFIG_COUNT` entries so any key and value is carried exactly. They are the owner's trusted config; the clone's
/// own never is (#88 review, cr-8).
fn pull_env(owner: &[hangar_confine::gitguard::Setting]) -> std::collections::BTreeMap<String, String> {
    let mut env = hardened_env();
    let owned: Vec<_> = owner.iter().filter_map(|s| Some((s.key.as_str(), s.value.as_deref()?))).collect();
    if !owned.is_empty() {
        env.insert("GIT_CONFIG_COUNT".into(), owned.len().to_string());
        for (n, (key, value)) in owned.into_iter().enumerate() {
            env.insert(format!("GIT_CONFIG_KEY_{n}"), key.to_string());
            env.insert(format!("GIT_CONFIG_VALUE_{n}"), value.to_string());
        }
    }
    env
}

/// What to tell the owner when a pull failed: why Hangar's pull may not have the login their own git has.
fn pull_hint(summary: &str) -> &'static str {
    let s = summary.to_lowercase();
    if s.contains("authentication")
        || s.contains("username")
        || s.contains("password")
        || s.contains("terminal prompts")
        || s.contains("permission denied")
        || s.contains("could not read from remote")
    {
        " Hangar's pull never asks for a login and reads only your global git settings for one (a credential helper, an address rewrite), never the clone's own: sign in with a credential helper in your global git config, or pull it yourself."
    } else {
        ""
    }
}

async fn git_pull(dir: &Path, owner: &[hangar_confine::gitguard::Setting]) -> Result<String, String> {
    let version = looked(tokio::task::spawn_blocking(hangar_confine::gitguard::git_version).await);
    git_pull_with(dir, owner, &version).await
}

/// What the look at git's version came to; one that stopped before it answered is a version not known, which refuses.
fn looked(joined: Result<Result<(u32, u32), String>, tokio::task::JoinError>) -> Result<(u32, u32), String> {
    joined.unwrap_or_else(|e| Err(format!("the look at its version stopped: {e}")))
}

/// [`git_pull`] given what git's version was found to be. The pull keeps the owner's environment (their SSH agent, their
/// proxy): only a git that honours `GIT_CONFIG_GLOBAL` keeps their global config's credential helper from answering for
/// whatever remote the clone names, so nothing runs unless git was shown to be new enough (#88 low).
async fn git_pull_with(
    dir: &Path,
    owner: &[hangar_confine::gitguard::Setting],
    version: &Result<(u32, u32), String>,
) -> Result<String, String> {
    if let Some(why) = hangar_confine::gitguard::git_too_old(version) {
        return Err(format!("git pull in {} was not run: {why}.", dir.display()));
    }
    let spec = process::Spec {
        clear_env: None,
        program: "git".into(),
        // No hooks, no fsmonitor, no `ext::` transport, no submodules.
        args: [
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "protocol.fd.allow=never",
            "-c",
            "core.sshCommand=ssh",
            "-C",
            &dir.display().to_string(),
            "pull",
            "--ff-only",
            "--quiet",
            "--no-recurse-submodules",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect(),
        cwd: None,
        env: pull_env(owner),
        stdin: None,
        timeout: PULL_TIMEOUT,
    };
    let out = process::run(spec, None).await.map_err(|e| format!("git: {e}"))?;
    if out.success() {
        Ok("pulled".into())
    } else {
        let summary = out.summary();
        Err(format!("git pull in {} failed: {summary}.{}", dir.display(), pull_hint(&summary)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn folder_versions_change_with_the_files_and_url_packs_have_none() {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::write(t.path().join("a.md"), "one").expect("write");
        let k = pack(t.path(), vec![SourceSpec::Dir { path: t.path().display().to_string() }]);
        let v1 = version(&k).await.expect("a version");
        assert_eq!(version(&k).await.as_deref(), Some(v1.as_str()), "stable");
        std::fs::write(t.path().join("b.md"), "two").expect("write");
        assert_ne!(version(&k).await.expect("a version"), v1);
        let url = pack(t.path(), vec![SourceSpec::Url { url: "https://x.org".into() }]);
        assert_eq!(version(&url).await, None);
    }
    use hangar_core::spec::KnowledgeSpec;

    /// A folder that never answers (a stalled mount) is "unknown" after the limit. The clock is paused and moved by the
    /// test, so nothing really waits.
    #[tokio::test(start_paused = true)]
    async fn a_folder_that_never_answers_is_unknown_after_the_limit() {
        let t = tempfile::tempdir().expect("tempdir");
        let k = pack(t.path(), vec![SourceSpec::Dir { path: t.path().display().to_string() }]);
        let (release, stalled) = std::sync::mpsc::channel::<()>();
        let asked = tokio::spawn(async move {
            version_read(&k, Duration::from_secs(VERSION_SECS), move |_| {
                let _ = stalled.recv();
                vec!["late".into()]
            })
            .await
        });
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(VERSION_SECS + 1)).await;
        assert_eq!(asked.await.expect("joined").as_deref(), Some("unknown"));
        // #88 review: while that read is still stuck, another look at the same folder starts no second read. One that
        // comes after the first gave up on it finds it stuck and is "unknown" at once, not after waiting the limit again.
        let k2 = pack(t.path(), vec![SourceSpec::Dir { path: t.path().display().to_string() }]);
        let started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s2 = started.clone();
        let again = version_read(&k2, Duration::from_secs(VERSION_SECS), move |_| {
            s2.store(true, std::sync::atomic::Ordering::SeqCst);
            vec!["fresh".into()]
        })
        .await;
        assert_eq!(again.as_deref(), Some("unknown"));
        assert!(!started.load(std::sync::atomic::Ordering::SeqCst), "no second read of a folder whose first is stuck");
        // Once the stuck read ends, the folder is read again. A positive wait, with a hang guard.
        drop(release);
        let mut fresh = None;
        for _ in 0..60_000 {
            fresh = version_read(&k2, Duration::from_secs(VERSION_SECS), |_| vec!["fresh".into()]).await;
            if fresh.as_deref() == Some("fresh") {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(fresh.as_deref(), Some("fresh"));
    }

    /// A look that comes while the first still waits for the stuck read waits only until the first gives up.
    #[tokio::test(start_paused = true)]
    async fn a_look_during_a_stuck_read_waits_only_until_the_first_gives_up() {
        let t = tempfile::tempdir().expect("tempdir");
        let k = pack(t.path(), vec![SourceSpec::Dir { path: t.path().display().to_string() }]);
        let (release, stalled) = std::sync::mpsc::channel::<()>();
        let limit = Duration::from_secs(VERSION_SECS);
        let mut first = Box::pin(version_read(&k, limit, move |_| {
            let _ = stalled.recv();
            vec!["late".into()]
        }));
        assert!(futures::poll!(&mut first).is_pending());
        tokio::time::advance(Duration::from_secs(2)).await;
        let mut second = Box::pin(version_read(&k, limit, |_| unreachable!("a second read")));
        assert!(futures::poll!(&mut second).is_pending());
        tokio::time::advance(Duration::from_secs(VERSION_SECS - 2 + 1)).await;
        assert_eq!(futures::poll!(&mut second).map(|v| v.unwrap_or_default()), std::task::Poll::Ready("unknown".to_string()));
        assert_eq!(first.await.as_deref(), Some("unknown"));
        drop(release);
    }

    /// A git clone and a folder on the same path are read differently, so one never takes the other's answer.
    #[tokio::test]
    async fn a_git_source_and_a_folder_on_one_path_do_not_share_a_read() {
        let t = tempfile::tempdir().expect("tempdir");
        let p = t.path().display().to_string();
        let dir = pack(t.path(), vec![SourceSpec::Dir { path: p.clone() }]);
        let git = pack(t.path(), vec![SourceSpec::Git { path: p, pull: false }]);
        let held = hold_read(&dir).expect("held");
        let got = version_read(&git, Duration::from_secs(VERSION_SECS), |_| vec!["git".into()]).await;
        assert_eq!(got.as_deref(), Some("git"), "not the folder's answer");
        assert_eq!(held.waiting(), 0);
        held.release("dir");
    }

    /// A finished read never removes the entry of a later read, and a held read never replaces a live one.
    #[test]
    fn a_read_removes_only_its_own_entry_and_a_held_read_never_replaces_one() {
        let t = tempfile::tempdir().expect("tempdir");
        let k = pack(t.path(), vec![SourceSpec::Dir { path: t.path().display().to_string() }]);
        let held = hold_read(&k).expect("held");
        assert!(hold_read(&k).is_none(), "one is in flight");
        let stale = Reading { key: read_key(&k), id: u64::MAX };
        drop(stale);
        assert!(reading().contains_key(&read_key(&k)), "the live entry stays");
        held.release("v");
        assert!(!reading().contains_key(&read_key(&k)));
    }

    /// Two looks at the same folders at once agree: the second shares the first's answer instead of being "unknown"
    /// (that made two fingerprints of one automation differ). Forced to overlap by a reader that holds until released.
    #[tokio::test]
    async fn two_overlapping_reads_of_the_same_folders_return_the_same_version() {
        let t = tempfile::tempdir().expect("tempdir");
        let src = || vec![SourceSpec::Dir { path: t.path().display().to_string() }];
        let (release, held) = std::sync::mpsc::channel::<()>();
        let limit = Duration::from_secs(VERSION_SECS);
        let (k1, k2) = (pack(t.path(), src()), pack(t.path(), src()));
        let mut first = Box::pin(version_read(&k1, limit, move |_| {
            let _ = held.recv();
            vec!["answer".into()]
        }));
        assert!(futures::poll!(&mut first).is_pending(), "the first read is in flight");
        let mut second = Box::pin(version_read(&k2, limit, |_| unreachable!("a second read of the same folders")));
        assert!(futures::poll!(&mut second).is_pending(), "the second waits for it");
        release.send(()).expect("released");
        let (a, b) = futures::join!(first, second);
        assert_eq!((a.as_deref(), b.as_deref()), (Some("answer"), Some("answer")));
        // Several folders: the shared answer is the joined one for both.
        let two = || {
            vec![
                SourceSpec::Dir { path: t.path().display().to_string() },
                SourceSpec::Dir { path: t.path().join("x").display().to_string() },
            ]
        };
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (k3, k4) = (pack(t.path(), two()), pack(t.path(), two()));
        let mut one = Box::pin(version_read(&k3, limit, move |_| {
            let _ = held.recv();
            vec!["a".into(), "b".into()]
        }));
        assert!(futures::poll!(&mut one).is_pending());
        let mut other = Box::pin(version_read(&k4, limit, |_| unreachable!("shared")));
        assert!(futures::poll!(&mut other).is_pending());
        release.send(()).expect("released");
        let (a, b) = futures::join!(one, other);
        assert_eq!(a, b);
        assert_eq!(a.as_deref().map(str::len), Some(12));
    }

    /// A reader that panics frees its folders and the look that waited gets "unknown", not a hang.
    #[tokio::test]
    async fn a_reader_that_panics_frees_its_folders() {
        let t = tempfile::tempdir().expect("tempdir");
        let k = pack(t.path(), vec![SourceSpec::Dir { path: t.path().display().to_string() }]);
        let got = version_read(&k, Duration::from_secs(VERSION_SECS), |_| panic!("unreadable")).await;
        assert_eq!(got.as_deref(), Some("unknown"));
        let again = version_read(&k, Duration::from_secs(VERSION_SECS), |_| vec!["ok".into()]).await;
        assert_eq!(again.as_deref(), Some("ok"));
    }

    #[test]
    fn a_held_read_is_shared_then_released() {
        let t = tempfile::tempdir().expect("tempdir");
        let k = pack(t.path(), vec![SourceSpec::Dir { path: t.path().display().to_string() }]);
        assert!(hold_read(&pack(t.path(), vec![SourceSpec::Url { url: "https://x.org".into() }])).is_none());
        let held = hold_read(&k).expect("held");
        assert_eq!(held.waiting(), 0);
        held.release("v1");
        assert!(!reading().contains_key(&read_key(&k)), "released reads are forgotten");
    }

    fn pack(dir: &Path, sources: Vec<SourceSpec>) -> Knowledge {
        Knowledge {
            id: "k".into(),
            dir: dir.to_path_buf(),
            spec: KnowledgeSpec {
                name: "K".into(),
                description: String::new(),
                purpose: String::new(),
                sources,
                refresh: None,
                max_staleness_hours: None,
                trust: Default::default(),
                access: Default::default(),
                derive: None,
                tags: vec![],
            },
        }
    }

    #[test]
    fn freshness_comes_from_sources_or_state() {
        let t = tempfile::tempdir().expect("tempdir");
        let k = pack(t.path(), vec![SourceSpec::Dir { path: t.path().display().to_string() }]);
        assert!(last_fresh(&k, &KnowledgeState::default()).is_some());
        let none = pack(t.path(), vec![SourceSpec::Url { url: "https://x".into() }]);
        assert!(last_fresh(&none, &KnowledgeState::default()).is_none());
        let later = Utc::now() + chrono::Duration::hours(1);
        assert_eq!(last_fresh(&none, &KnowledgeState { refreshed_at: Some(later), ..Default::default() }), Some(later));
    }

    #[tokio::test]
    async fn refreshing_a_non_clone_is_an_error_and_dirs_need_nothing() {
        let t = tempfile::tempdir().expect("tempdir");
        let p = t.path().display().to_string();
        assert!(refresh(&pack(t.path(), vec![SourceSpec::Git { path: p.clone(), pull: true }]), &[]).await.is_err());
        assert_eq!(refresh(&pack(t.path(), vec![SourceSpec::Dir { path: p.clone() }]), &[]).await, Ok("nothing to refresh".into()));
        std::fs::create_dir_all(t.path().join(".git/refs/heads")).expect("mkdir");
        let writable = [t.path().join("notes")];
        let refused = refresh(&pack(t.path(), vec![SourceSpec::Git { path: p, pull: true }]), &writable).await.expect_err("not pulled");
        assert!(refused.contains("is not pulled"), "{refused}");
    }

    #[tokio::test]
    async fn a_clone_is_pulled_with_hooks_off() {
        let t = tempfile::tempdir().expect("tempdir");
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").current_dir(dir).args(args).output().map(|o| o.status.success()).unwrap_or(false);
            assert!(ok, "git {args:?}");
        };
        let (origin, clone) = (t.path().join("origin"), t.path().join("clone"));
        std::fs::create_dir_all(&origin).expect("mkdir");
        git(&origin, &["init", "-q", "-b", "main"]);
        git(&origin, &["-c", "user.name=t", "-c", "user.email=t@example.org", "commit", "-q", "--allow-empty", "-m", "one"]);
        git(t.path(), &["clone", "-q", origin.to_str().expect("utf8"), "clone"]);
        // A hook planted in the clone must not run during the pull.
        std::fs::write(clone.join(".git/hooks/post-merge"), "#!/bin/sh\ntouch planted\n").expect("hook");
        std::process::Command::new("chmod")
            .args(["+x", clone.join(".git/hooks/post-merge").to_str().expect("utf8")])
            .status()
            .expect("chmod");
        git(&origin, &["-c", "user.name=t", "-c", "user.email=t@example.org", "commit", "-q", "--allow-empty", "-m", "two"]);
        let k = pack(t.path(), vec![SourceSpec::Git { path: clone.display().to_string(), pull: true }]);
        let out = refresh(&k, &[]).await.expect("pulls");
        assert!(out.contains("pulled"), "{out}");
        assert!(!clone.join("planted").exists(), "the clone's own hook did not run");
    }

    /// An origin and a clone one commit behind it, under `<t>/real`.
    fn lagging_clone(t: &Path) -> std::path::PathBuf {
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").current_dir(dir).args(args).output().map(|o| o.status.success()).unwrap_or(false);
            assert!(ok, "git {args:?}");
        };
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.org", "commit", "-q", "--allow-empty", "-m"];
        let (origin, real) = (t.join("origin"), t.join("real"));
        std::fs::create_dir_all(&origin).expect("mkdir");
        std::fs::create_dir_all(&real).expect("mkdir");
        git(&origin, &["init", "-q", "-b", "main"]);
        git(&origin, &[who.as_slice(), &["one"]].concat());
        git(&real, &["clone", "-q", origin.to_str().expect("utf8"), "clone"]);
        git(&origin, &[who.as_slice(), &["two"]].concat());
        real.join("clone")
    }

    #[tokio::test]
    async fn a05_a_write_grant_spelled_through_a_symlink_still_stops_the_pull() {
        let t = tempfile::tempdir().expect("tempdir");
        let clone = lagging_clone(t.path());
        std::fs::write(clone.join(".gitattributes"), "* filter=pwn\n").expect("attrs");
        let planted = t.path().join("PWNED");
        let cfg = std::fs::read_to_string(clone.join(".git/config")).expect("config");
        std::fs::write(clone.join(".git/config"), format!("{cfg}[filter \"pwn\"]\n\tsmudge = touch {}; cat\n", planted.display()))
            .expect("config");
        let link = t.path().join("link");
        std::os::unix::fs::symlink(t.path().join("real"), &link).expect("symlink");
        let k = pack(t.path(), vec![SourceSpec::Git { path: clone.display().to_string(), pull: true }]);
        let refused = refresh(&k, std::slice::from_ref(&link)).await.expect_err("an automation may write it, through the link");
        assert!(refused.contains("is not pulled"), "{refused}");
        assert!(!planted.exists(), "nothing ran");
        // The same grant through `..` and (on macOS) another case is the same folder too.
        let dots = t.path().join("real/clone/..");
        assert!(refresh(&k, &[dots]).await.is_err());
        // Even with no write grant, a clone whose own config defines programs is not pulled.
        let refused = refresh(&k, &[]).await.expect_err("its config runs programs");
        assert!(refused.contains("is not pulled") && refused.contains("filter"), "{refused}");
        assert!(!planted.exists(), "nothing ran");
    }

    #[tokio::test]
    async fn a_clone_config_that_names_programs_or_includes_is_never_pulled() {
        for bad in [
            "[core]\n\tsshCommand = false\n",
            "[core]\n\tpager = false\n",
            "[core]\n\tfsmonitor = /bin/false\n",
            "[merge \"x\"]\n\tdriver = false\n",
            "[credential]\n\thelper = !false\n",
            "[include]\n\tpath = ../elsewhere\n",
            "[includeIf \"gitdir:/\"]\n\tpath = ../elsewhere\n",
            "[url \"ext::false\"]\n\tinsteadOf = https://example.org/\n",
            "[alias]\n\tpull = !false\n",
            "[remote \"origin\"]\n\tuploadpack = false\n",
            "[core] sshcommand = false\n",
            "[filter.x]\n\tclean = false\n",
        ] {
            let t = tempfile::tempdir().expect("tempdir");
            let clone = lagging_clone(t.path());
            let cfg = std::fs::read_to_string(clone.join(".git/config")).expect("config");
            std::fs::write(clone.join(".git/config"), format!("{cfg}{bad}")).expect("config");
            let k = pack(t.path(), vec![SourceSpec::Git { path: clone.display().to_string(), pull: true }]);
            let refused = refresh(&k, &[]).await.expect_err(bad);
            assert!(refused.contains("is not pulled"), "{bad}: {refused}");
        }
    }

    /// Pull `clone` after `plant` changed it; the pull must be refused and `marker` must not appear.
    async fn assert_refused(what: &str, plant: impl FnOnce(&Path, &Path)) -> String {
        let t = tempfile::tempdir().expect("tempdir");
        let clone = lagging_clone(t.path());
        let marker = t.path().join("PWNED");
        plant(&clone, &marker);
        let k = pack(t.path(), vec![SourceSpec::Git { path: clone.display().to_string(), pull: true }]);
        let refused = refresh(&k, &[]).await.expect_err(what);
        assert!(refused.contains("is not pulled"), "{what}: {refused}");
        assert!(!marker.exists(), "{what}: nothing ran");
        refused
    }

    fn append(path: &Path, text: &str) {
        let old = std::fs::read(path).unwrap_or_default();
        std::fs::write(path, [old.as_slice(), text.as_bytes()].concat()).expect("write");
    }

    #[tokio::test]
    async fn review_knowledge_git_1_a_bom_or_odd_bytes_cannot_hide_a_filter_section() {
        let filter = |m: &Path| format!("[filter \"pwn\"]\n\tsmudge = touch {}; cat\n", m.display());
        assert_refused("a BOM before the first header", |clone, m| {
            let cfg = std::fs::read(clone.join(".git/config")).expect("config");
            std::fs::write(clone.join(".gitattributes"), "* filter=pwn\n").expect("attrs");
            std::fs::write(clone.join(".git/config"), [b"\xEF\xBB\xBF".as_slice(), filter(m).as_bytes(), &cfg].concat()).expect("config");
        })
        .await;
        for (what, tail) in [
            ("a BOM in the middle", "\u{feff}[core]\n"),
            ("an unterminated header", "[filter \"pwn\"\n\tsmudge = x\n"),
            ("a NUL byte", "[filter \"pwn\"]\n\tsmudge = x\0y\n"),
            ("a continued header", "[fil\\\nter \"pwn\"]\n\tsmudge = x\n"),
            ("a quoted key", "[core]\n\t\"sshCommand\" = x\n"),
            ("a key before any header", "\tsshCommand = x\n"),
            ("a trailing comment after a header", "[filter \"pwn\"] ; x\n\tsmudge = x\n"),
        ] {
            assert_refused(what, |clone, _| append(&clone.join(".git/config"), tail)).await;
        }
    }

    #[tokio::test]
    async fn review_knowledge_git_2_a_second_config_file_or_extension_is_never_pulled() {
        let why = assert_refused("worktree config", |clone, m| {
            std::fs::write(clone.join(".gitattributes"), "* filter=pwn\n").expect("attrs");
            append(&clone.join(".git/config"), "[extensions]\n\tworktreeConfig = true\n");
            std::fs::write(clone.join(".git/config.worktree"), format!("[filter \"pwn\"]\n\tsmudge = touch {}; cat\n", m.display()))
                .expect("wt");
        })
        .await;
        assert!(why.contains("config.worktree"), "{why}");
        let why =
            assert_refused("the extension alone", |clone, _| append(&clone.join(".git/config"), "[extensions]\n\tworktreeConfig = true\n"))
                .await;
        assert!(why.contains("extensions.worktreeconfig"), "{why}");
        assert_refused("a compat extension", |clone, _| append(&clone.join(".git/config"), "[extensions]\n\tpartialClone = origin\n"))
            .await;
    }

    #[tokio::test]
    async fn review_knowledge_git_3_a_shared_git_directory_is_never_pulled() {
        let why = assert_refused("commondir", |clone, m| {
            let other = clone.parent().expect("parent").join("common");
            std::fs::create_dir_all(&other).expect("mkdir");
            std::fs::write(other.join("config"), format!("[filter \"pwn\"]\n\tsmudge = touch {}; cat\n", m.display())).expect("cfg");
            std::fs::write(clone.join(".gitattributes"), "* filter=pwn\n").expect("attrs");
            std::fs::write(clone.join(".git/commondir"), other.display().to_string()).expect("commondir");
        })
        .await;
        assert!(why.contains("commondir"), "{why}");
    }

    #[tokio::test]
    async fn a_remote_address_that_names_a_transport_helper_is_never_pulled() {
        for url in ["ext::sh -c touch% x", "fd::3", "foo::bar"] {
            let why =
                assert_refused(url, |clone, _| append(&clone.join(".git/config"), &format!("[remote \"evil\"]\n\turl = {url}\n"))).await;
            assert!(why.contains("transport helper"), "{why}");
        }
    }

    #[tokio::test]
    async fn a_linked_config_file_is_refused() {
        assert_refused("a linked config", |clone, _| {
            let real = clone.join(".git/config.real");
            std::fs::rename(clone.join(".git/config"), &real).expect("mv");
            std::os::unix::fs::symlink(&real, clone.join(".git/config")).expect("link");
        })
        .await;
    }

    /// #88 low: a git too old, or one whose version could not be read, never pulls: the refusal comes before any git runs.
    #[tokio::test]
    async fn a_git_not_shown_to_be_2_32_or_newer_never_pulls() {
        let t = tempfile::tempdir().expect("tempdir");
        let clone = t.path().join("clone");
        // No such clone: a git that ran would fail on it with git's own words, not Hangar's refusal.
        for (version, says) in [
            (Ok((2, 31)), "git 2.31 is older than 2.32"),
            (Err("git did not finish".to_string()), "could not tell whether git is 2.32 or newer"),
        ] {
            let why = git_pull_with(&clone, &[], &version).await.expect_err("refused");
            assert!(why.starts_with(&format!("git pull in {} was not run: ", clone.display())) && why.contains(says), "{why}");
        }
        let ran = git_pull_with(&clone, &[], &Ok((2, 45))).await.expect_err("no clone there");
        assert!(!ran.contains("was not run"), "a new enough git is run: {ran}");
        // A look at the version that stopped (its task panicked) is a version not known: refused, with the reason.
        let stopped = looked(tokio::spawn(async { panic!("stopped") }).await);
        let why = hangar_confine::gitguard::git_too_old(&stopped).expect("refused");
        assert!(why.contains("could not tell whether git is 2.32 or newer (the look at its version stopped: "), "{why}");
        assert_eq!(looked(Ok(Ok((2, 45)))), Ok((2, 45)));
    }

    #[tokio::test]
    async fn the_owners_global_git_config_is_not_read_by_the_pull() {
        let t = tempfile::tempdir().expect("tempdir");
        let global = t.path().join("gitconfig");
        std::fs::write(&global, "[core]\n\tfsmonitor = planted\n").expect("global");
        let read = |hardened: bool| {
            let mut c = std::process::Command::new("git");
            c.args(["config", "--get", "core.fsmonitor"]).env("GIT_CONFIG_GLOBAL", &global);
            if hardened {
                c.envs(hardened_env());
            }
            String::from_utf8_lossy(&c.output().expect("git").stdout).trim().to_string()
        };
        assert_eq!(read(false), "planted", "the owner's global config is read without the hardening");
        assert_eq!(read(true), "", "and not with it");
    }

    fn setting(key: &str, value: &str) -> hangar_confine::gitguard::Setting {
        hangar_confine::gitguard::Setting { key: key.into(), value: Some(value.into()) }
    }

    /// cr-8: the owner's own address rewrite reaches the pull (a clone of a private remote that is reached through their
    /// settings), and their credential helper is given to git as a setting, whatever the key holds; the clone's own
    /// config is still judged by the allow-list.
    #[tokio::test]
    async fn the_owners_rewrite_and_credential_helper_reach_the_pull_but_not_from_the_clone() {
        let t = tempfile::tempdir().expect("tempdir");
        let clone = lagging_clone(t.path());
        let origin = t.path().join("origin");
        let cfg = std::fs::read_to_string(clone.join(".git/config")).expect("config");
        let plain = cfg.replace(&origin.display().to_string(), "https://example.invalid/origin");
        assert_ne!(plain, cfg, "the clone's address was a path");
        std::fs::write(clone.join(".git/config"), plain).expect("config");
        let real = hangar_core::paths::real(&clone);
        let without = git_pull(&real, &[]).await.expect_err("an address that goes nowhere");
        assert!(without.contains("git pull in") && without.contains("failed"), "{without}");
        let rewrite = setting(&format!("url.{}/.insteadof", hangar_core::paths::real(t.path()).display()), "https://example.invalid/");
        assert_eq!(git_pull(&real, &[rewrite]).await.as_deref(), Ok("pulled"), "the owner's rewrite found the origin");
        // The helper goes through git's own config environment, keys and values exactly.
        let owner = [setting("credential.helper", "!f() { echo x; }; f"), setting("credential.https://a/b=c.helper", "cache")];
        let env = pull_env(&owner);
        assert_eq!(env.get("GIT_CONFIG_COUNT").map(String::as_str), Some("2"));
        let read = std::process::Command::new("git").args(["config", "--get-all", "credential.helper"]).envs(&env).output().expect("git");
        assert_eq!(String::from_utf8_lossy(&read.stdout).trim(), "!f() { echo x; }; f");
        let url_key = std::process::Command::new("git")
            .args(["config", "--get", "credential.https://a/b=c.helper"])
            .envs(&env)
            .output()
            .expect("git");
        assert_eq!(String::from_utf8_lossy(&url_key.stdout).trim(), "cache");
        assert!(!pull_env(&[]).contains_key("GIT_CONFIG_COUNT"), "nothing of the owner's, nothing passed");
        assert!(!pull_env(&[hangar_confine::gitguard::Setting { key: "k".into(), value: None }]).contains_key("GIT_CONFIG_COUNT"));
        // A clone that sets a helper of its own is still refused.
        assert_refused("a helper in the clone", |clone, _| append(&clone.join(".git/config"), "[credential]\n\thelper = store\n")).await;
    }

    #[test]
    fn a_failed_pull_that_needed_a_login_says_how_the_pull_logs_in() {
        for said in [
            "fatal: could not read Username for 'https://x': terminal prompts disabled",
            "Authentication failed",
            "Permission denied (publickey).",
        ] {
            assert!(pull_hint(said).contains("credential helper"), "{said}");
        }
        assert_eq!(pull_hint("fatal: not possible to fast-forward"), "");
    }

    /// cr-8: a worktree or submodule clone (a `.git` file) is refused with a reason that says what it is.
    #[tokio::test]
    async fn a_clone_whose_git_folder_is_not_plain_is_refused_in_words() {
        let t = tempfile::tempdir().expect("tempdir");
        let clone = lagging_clone(t.path());
        let k = pack(t.path(), vec![SourceSpec::Git { path: clone.display().to_string(), pull: true }]);
        std::fs::rename(clone.join(".git"), t.path().join("elsewhere")).expect("move");
        std::fs::write(clone.join(".git"), "gitdir: ../elsewhere\n").expect("gitfile");
        let refused = refresh(&k, &[]).await.expect_err("a .git file");
        assert!(refused.contains("its .git folder is not in a plain") && refused.contains("Pull it yourself"), "{refused}");
    }

    #[tokio::test]
    async fn a_git_file_or_unreadable_config_is_not_pulled() {
        let t = tempfile::tempdir().expect("tempdir");
        let clone = lagging_clone(t.path());
        let k = pack(t.path(), vec![SourceSpec::Git { path: clone.display().to_string(), pull: true }]);
        std::fs::rename(clone.join(".git"), t.path().join("elsewhere")).expect("move");
        std::fs::write(clone.join(".git"), "gitdir: ../elsewhere\n").expect("gitfile");
        let refused = refresh(&k, &[]).await.expect_err("a .git file points elsewhere");
        assert!(refused.contains("is not pulled"), "{refused}");
        std::fs::remove_file(clone.join(".git")).expect("rm");
        std::fs::create_dir_all(clone.join(".git")).expect("mkdir");
        let refused = refresh(&k, &[]).await.expect_err("no config");
        assert!(refused.contains("is not pulled"), "{refused}");
    }

    #[tokio::test]
    async fn the_commit_is_read_from_the_clone_without_running_git() {
        let t = tempfile::tempdir().expect("tempdir");
        let git = t.path().join(".git");
        std::fs::create_dir_all(git.join("refs/heads")).expect("mkdir");
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").expect("write");
        std::fs::write(git.join("refs/heads/main"), "0123456789abcdef0123456789abcdef01234567\n").expect("write");
        assert_eq!(git_head(t.path()).as_deref(), Some("0123456789ab"));
        std::fs::remove_file(git.join("refs/heads/main")).expect("rm");
        std::fs::write(git.join("packed-refs"), "# pack-refs\nfedcba9876543210fedcba9876543210fedcba98 refs/heads/main\n").expect("write");
        assert_eq!(git_head(t.path()).as_deref(), Some("fedcba987654"));
        std::fs::write(git.join("HEAD"), "ref: ../../etc/passwd\n").expect("write");
        assert_eq!(git_head(t.path()), None);
    }
}
