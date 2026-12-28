//! What a run was given (#65): the manifest, and the print that is its hash.
//!
//! An earned autopilot (#44) is only as good as its answer to "is this the same thing that earned the
//! trust?". That answer is the **print**, and it is the hash of one list, the run's manifest:
//!
//! - **the files** copied into the run's workspace: each one's path (relative to the workspace) and the
//!   hash of its content. [`crate::workspace::stage_skills`] and [`crate::workspace::copy_dir`] are the
//!   only ways a file gets into a workspace, and each records the file as it writes it, so a file cannot be
//!   added without entering the manifest, and one that is not copied cannot be in it;
//! - **the reach**: what the run is given to read in place, not copied: its automation's folder (the
//!   program a command executor runs, the checklist a runbook names, and `HANGAR_AUTOMATION_DIR` is
//!   handed to every run), each folder the run is granted to read (a `paths:` grant, a knowledge pack
//!   with folder access) and any program file a command executor names. It is listed by
//!   [`reach_plan`] from the same [`Grants`] the confinement is built from, so a new grant enters the
//!   manifest by being a grant. Each file is its path, hash and mode. Left out are the automation's
//!   `evals/` and own file (the latter is in the definitions, without the blocks an autopilot writes),
//!   Hangar's own atomic-write temporaries in the automation's folder (renamed within a moment) and
//!   Finder's `.DS_Store` (rewritten by looking at a folder, opaque metadata no run acts on). An
//!   editor's backup or swap file is not left out: a run may read it. A folder the run may write is
//!   no input (the run itself changes it), so only its grant is in the manifest, in the definitions.
//!   Links are followed as the run follows them, every file is hashed whole, a repository is listed by
//!   its `HEAD`, `packed-refs`, `config`, `refs/`, `hooks/` and `info/` (not its objects), also through a
//!   worktree's or submodule's `gitdir:` pointer and `commondir`. Bytecode Python runs is an input, so every run is told `PYTHONDONTWRITEBYTECODE=1` and writes none.
//!   **It fails closed:** whatever cannot be fingerprinted in full (too many files or bytes, an unreadable
//!   or vanished entry, a name that is not text, a special file, a link that cannot be resolved or that
//!   loops) leaves the manifest `unsettled`, with the reason, and there is then no print; only a root that
//!   is not there is recorded as missing. What may be so only for a moment (a file that changed while it
//!   was read, an entry that vanished between listing and reading) is `transient`: the walk is tried
//!   again a few times, and if it stays, the draft waits for the owner and the autopilot is left on;
//!   everything else stops it. The walk runs off the async runtime and remembers the hash of a file by
//!   its device, inode, size, modification and change time, except for a file changed in the last two
//!   seconds, which is read afresh (as git does for its index);
//! - **the definitions** the run executes from, read from the same registry snapshot as the run (the
//!   automation's own file without the blocks an autopilot writes itself, its runbook, its guidelines, the
//!   actions, connectors and settings, the knowledge it links, the profile values it uses, the AI tool and
//!   model), so they are exactly the ones it executed with;
//! - **the tool's installed version**, which is only known once the tool has been asked.
//!
//! The same function that prepares a run's workspace answers "what would a run be given now?" with no
//! destination (`Engine::autopilot_print`), so the print a record is judged by and the print a run kept
//! are the same computation, never two lists kept in step. Files Hangar never copies in (editor junk,
//! hidden temporary files, another automation's files) are not in it, and so change nothing.

use std::collections::BTreeMap;

use std::path::{Path, PathBuf};

use hangar_confine::confinement::Grants;
use hangar_core::enums::Agent;
use hangar_core::registry::{Registry, Resolved};
use serde::Serialize;
use serde_json::Value;
use sha2::Digest as _;

use crate::{Engine, Result};

/// The run's manifest, in the run's own records.
pub const MANIFEST_FILE: &str = "manifest.json";

/// One file given to a run: where it is in the workspace and what it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileEntry {
    pub path: String,
    pub hash: String,
    /// The permission bits: they decide what a run can execute.
    pub mode: u32,
}

/// Everything a run was given. [`Manifest::print`] is its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Manifest {
    pub hangar: String,
    /// The AI tool the automation declares, whose installed version completes the print.
    pub tool: Option<Agent>,
    pub files: Vec<FileEntry>,
    /// What it may read in place, see [`reach_plan`].
    pub reach: Vec<FileEntry>,
    /// Why the reach could not be listed (too large to list), so no print can be made of it.
    pub unsettled: Option<Unsettled>,
    /// The definitions the run executes from, by name, each as a hash.
    pub definitions: BTreeMap<String, String>,
}

/// The hash of some text, in hex.
pub fn hash_hex(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The AI tool an automation declares (the one `Engine::detect_agent` is asked about for the print).
pub fn declared_agent(reg: &Registry, r: &Resolved<'_>) -> Option<Agent> {
    reg.settings.complete(&r.executor).agent()
}

impl Manifest {
    /// The print: the manifest and the tool's installed version, hashed.
    pub fn print(&self, version: &Option<String>) -> Option<String> {
        if self.unsettled.is_some() {
            return None;
        }
        let mut h = sha2::Sha256::new();
        h.update(format!("hangar {}\ntool {:?} version {version:?}\n", self.hangar, self.tool));
        for f in &self.files {
            h.update(format!("file {} {} {:o}\n", f.path, f.hash, f.mode));
        }
        for f in &self.reach {
            h.update(format!("reach {} {} {:o}\n", f.path, f.hash, f.mode));
        }
        for (k, v) in &self.definitions {
            h.update(format!("definition {k} {v}\n"));
        }
        Some(h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect())
    }
}

/// The most files a reach may list before it is called too large to fingerprint.
const REACH_FILES: usize = 50_000;
/// The most bytes of content a reach may hash (every file is hashed whole, never by size alone).
const REACH_BYTES: u64 = 512 * 1024 * 1024;
/// A file modified or changed within this many seconds is hashed afresh, never cached.
const RACY_SECS: i64 = 2;
/// The most files whose hash is remembered between walks.
const CACHE_ENTRIES: usize = 200_000;

/// Why a reach could not be fingerprinted in full. `transient` is for what a moment later may not
/// be so (a file that changed while it was read, an entry that vanished between listing and reading):
/// it is retried, and when it stays it holds a draft without stopping an autopilot. Anything else is
/// stable (too large, a special file, a link or gitdir that cannot be resolved, a name that is not
/// text, something unreadable).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unsettled {
    pub why: String,
    pub transient: bool,
}

impl From<String> for Unsettled {
    fn from(why: String) -> Self {
        Unsettled { why, transient: false }
    }
}

type R = std::result::Result<(), Unsettled>;

/// What a reach is made of, owned so that the walk can run off the async runtime: the roots (a label
/// and a real path each), the paths left out and the limits.
#[derive(Debug, Clone)]
pub struct ReachPlan {
    roots: Vec<(String, PathBuf)>,
    skip: Vec<PathBuf>,
    /// The automation's folder: Hangar's own atomic-write temporaries are only ever there.
    tmp_in: PathBuf,
    files: usize,
    bytes: u64,
}

/// What a run may read in place (see the module doc), derived from the run's own grants: the
/// automation's folder (without `evals/` and its own file), every folder the grants give it read-only
/// and each file or folder a command executor names outside that folder.
///
/// A command executor runs from the automation's folder. Each of its arguments is a candidate, with the
/// value after `--option=` (or `-o=`) taken when it has one; a candidate that resolves, against that
/// folder, to an existing file or folder outside it is a root (`python run.py`, `sh /opt/x/run.sh`,
/// `--config=../shared/x.yaml`, `pytest ../tests`). A program found on `PATH` is not: its name is no
/// file here.
pub fn reach_plan(r: &Resolved<'_>, grants: &Grants) -> ReachPlan {
    let dir = hangar_core::paths::real(&r.automation.dir);
    let mut roots: Vec<(String, PathBuf)> = vec![("automation".into(), dir.clone())];
    roots.extend(grants.read_only().map(|p| (p.display().to_string(), hangar_core::paths::real(p))));
    if let hangar_core::spec::automation::ExecutorSpec::Command { command } = &r.executor {
        for arg in command {
            let value = match arg.strip_prefix('-').and_then(|a| a.split_once('=')) {
                Some((_, v)) => v,
                None => arg,
            };
            let path = hangar_core::paths::real(&hangar_core::paths::resolve(value, &dir));
            if !value.is_empty() && path.exists() && !hangar_core::paths::within(&path, &dir) && !roots.iter().any(|(_, p)| *p == path) {
                roots.push((path.display().to_string(), path));
            }
        }
    }
    ReachPlan {
        roots,
        skip: vec![dir.join(hangar_core::eval::EVALS_DIR), dir.join(hangar_core::layout::AUTOMATION_FILE)],
        tmp_in: dir,
        files: REACH_FILES,
        bytes: REACH_BYTES,
    }
}

/// The reach of a plan, off the async runtime (a walk may read a great many files). It fails closed:
/// `Err` carries why something could not be fingerprinted in full.
pub async fn run_reach(plan: ReachPlan) -> std::result::Result<Vec<FileEntry>, Unsettled> {
    let mut attempt = 0;
    loop {
        let p = plan.clone();
        match tokio::task::spawn_blocking(move || walk_plan(&p)).await {
            Ok(Err(u)) if u.transient && attempt < RETRIES => {
                attempt += 1;
                tokio::time::sleep(RETRY_AFTER).await;
            }
            Ok(done) => return done,
            Err(_) => return Err("what this automation can read could not be listed".to_string().into()),
        }
    }
}

/// How often, and how soon after, a walk that met something changing is tried again.
const RETRIES: u32 = 3;
const RETRY_AFTER: std::time::Duration = std::time::Duration::from_millis(100);

/// A hook called as a file of a reach is about to be read, for tests that change a file at that moment.
pub type WalkHook = std::sync::Arc<dyn Fn(&Path) + Send + Sync>;

fn walk_hook() -> &'static std::sync::Mutex<Option<WalkHook>> {
    static HOOK: std::sync::OnceLock<std::sync::Mutex<Option<WalkHook>>> = std::sync::OnceLock::new();
    HOOK.get_or_init(Default::default)
}

/// Install (or remove) the hook of [`WalkHook`]. For tests only.
#[doc(hidden)]
pub fn set_walk_hook(hook: Option<WalkHook>) {
    if let Ok(mut h) = walk_hook().lock() {
        *h = hook;
    }
}

fn walk_plan(plan: &ReachPlan) -> std::result::Result<Vec<FileEntry>, Unsettled> {
    let mut w = Walker {
        out: Vec::new(),
        files: plan.files,
        bytes_left: plan.bytes,
        skip: plan.skip.clone(),
        tmp_in: Some(plan.tmp_in.clone()),
        hashed: 0,
    };
    for (label, root) in &plan.roots {
        w.root(label, root)?;
    }
    Ok(w.out)
}

/// What is known of a file when its hash was taken: (device, inode, size, modified, changed). The
/// change time catches an edit that keeps the modification time.
type FileKey = (u64, u64, u64, i64, i64, i64, i64);

fn file_key(m: &std::fs::Metadata) -> FileKey {
    use std::os::unix::fs::MetadataExt as _;
    (m.dev(), m.ino(), m.size(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec())
}

/// The hashes of files already read, by path and key, kept in memory and bounded: a second walk of an
/// unchanged tree reads nothing.
fn hash_cache() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, (FileKey, String)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, (FileKey, String)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Put a hash in the cache, which holds at most `cap`: when it is full, half of it (in the map's
/// arbitrary order) goes, not all of it.
fn remember(c: &mut std::collections::HashMap<PathBuf, (FileKey, String)>, cap: usize, path: &Path, key: FileKey, hash: &str) {
    if c.len() >= cap {
        let drop: Vec<PathBuf> = c.keys().take(cap / 2).cloned().collect();
        for k in drop {
            c.remove(&k);
        }
    }
    c.insert(path.to_path_buf(), (key, hash.to_string()));
}

fn unread(shown: &str, e: &std::io::Error) -> Unsettled {
    Unsettled { why: format!("{shown} could not be read ({e})"), transient: e.kind() == std::io::ErrorKind::NotFound }
}

fn text_ends_with(name: &std::ffi::OsStr, suffix: &str) -> bool {
    name.to_str().is_some_and(|n| n.ends_with(suffix))
}

/// The walk of a reach: every entry, in name order, with what it holds. Each thing is fingerprinted in
/// full or the walk returns why it could not be; nothing is skipped or recorded as a placeholder, but a
/// root that is not there (`missing`).
struct Walker {
    out: Vec<FileEntry>,
    files: usize,
    bytes_left: u64,
    /// Paths left out: the automation's `evals/` and its own file.
    skip: Vec<PathBuf>,
    /// Where Hangar's own atomic-write temporaries (`*.hangar-tmp`) may be: they are written and renamed
    /// within a moment, so they are no input. Anywhere else such a name is a file like any other.
    tmp_in: Option<PathBuf>,
    /// Files actually read (not found in the cache).
    #[cfg_attr(not(test), allow(dead_code))]
    hashed: usize,
}

impl Walker {
    fn entry(&mut self, shown: &str, hash: String, mode: u32) -> R {
        self.out.push(FileEntry { path: shown.to_string(), hash, mode });
        if self.out.len() > self.files {
            return Err(format!("what this automation can read is too large to fingerprint (more than {} files)", self.files).into());
        }
        Ok(())
    }

    /// A root: one that is not there is recorded as missing (a grant to a folder that does not exist
    /// yet), anything else is walked.
    fn root(&mut self, shown: &str, path: &Path) -> R {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.entry(shown, "missing".into(), 0),
            Err(e) => Err(unread(shown, &e)),
            Ok(_) => self.walk(shown, path, path, &mut Vec::new()),
        }
    }

    /// One entry at `here` (shown as `shown`, `canon` being its real path and `stack` the real folders
    /// being walked above it). A link is followed, as the run follows it: the entry records the link
    /// and what it leads to is walked under the same name.
    fn walk(&mut self, shown: &str, here: &Path, canon: &Path, stack: &mut Vec<PathBuf>) -> R {
        let meta = std::fs::symlink_metadata(here).map_err(|e| unread(shown, &e))?;
        if !meta.file_type().is_symlink() {
            return self.walk_real(shown, here, canon, &meta, stack);
        }
        let text = std::fs::read_link(here).map_err(|e| unread(shown, &e))?;
        let Ok(target) = std::fs::canonicalize(here) else { return Err(format!("{shown} is a link that cannot be resolved").into()) };
        if stack.contains(&target) {
            return Err(format!("{shown} is a link that loops").into());
        }
        self.entry(shown, hash_hex(format!("link {text:?}").as_bytes()), 0)?;
        let meta = std::fs::metadata(&target).map_err(|e| unread(shown, &e))?;
        self.walk_real(shown, &target, &target, &meta, stack)
    }

    fn walk_real(&mut self, shown: &str, here: &Path, canon: &Path, meta: &std::fs::Metadata, stack: &mut Vec<PathBuf>) -> R {
        if meta.is_file() {
            return self.hash_file(shown, here, meta);
        }
        if !meta.is_dir() {
            return Err(format!("{shown} is neither a file nor a folder").into());
        }
        stack.push(canon.to_path_buf());
        let mut names = Vec::new();
        for e in std::fs::read_dir(here).map_err(|e| unread(shown, &e))? {
            names.push(e.map_err(|e| unread(shown, &e))?.file_name());
        }
        names.sort();
        for name in names {
            let child = here.join(&name);
            if self.skip.contains(&child) {
                continue;
            }
            let git = name == ".git";
            // Only `.DS_Store` (Finder rewrites it by looking at a folder; it is opaque metadata no run
            // acts on) and Hangar's own temporaries are left out. Every other name, an editor's backup
            // or swap file included, is something a run may read, so it is in the reach.
            let atomic_tmp = text_ends_with(&name, hangar_core::registry::ATOMIC_TMP_SUFFIX)
                && self.tmp_in.as_ref().is_some_and(|d| child.starts_with(d));
            if name == ".DS_Store" || atomic_tmp {
                continue;
            }
            let Some(text) = name.to_str() else { return Err(format!("{shown} holds a name that is not valid text ({name:?})").into()) };
            let (child_shown, child_canon) = (format!("{shown}/{text}"), canon.join(&name));
            if git {
                self.git(&child_shown, &child, &child_canon, stack)?;
            } else {
                self.walk(&child_shown, &child, &child_canon, stack)?;
            }
        }
        stack.pop();
        Ok(())
    }

    /// A repository's state a run can read with `git log`, `git diff` against another ref and the like,
    /// listed selectively (`is_junk` leaves `.git` out of every other fingerprint, where only the files
    /// of the tree are inputs). A `.git` that is a folder, or a link to one, is listed by [`Self::gitdir`].
    /// A `.git` that is a file (a worktree or a submodule) is listed as that file, and the folder it
    /// names (`gitdir: …`) is listed as well; one that cannot be read or resolved is an error.
    fn git(&mut self, shown: &str, here: &Path, canon: &Path, stack: &mut Vec<PathBuf>) -> R {
        let meta = std::fs::symlink_metadata(here).map_err(|e| unread(shown, &e))?;
        let target = if meta.file_type().is_symlink() {
            let Ok(target) = std::fs::canonicalize(here) else { return Err(format!("{shown} is a link that cannot be resolved").into()) };
            self.entry(shown, hash_hex(format!("link {target:?}").as_bytes()), 0)?;
            target
        } else {
            here.to_path_buf()
        };
        let meta = std::fs::metadata(&target).map_err(|e| unread(shown, &e))?;
        if meta.is_dir() {
            let canon = if target == here { canon.to_path_buf() } else { target.clone() };
            return self.gitdir(shown, &target, &canon, 0, stack);
        }
        if !meta.is_file() {
            return Err(format!("{shown} is neither a file nor a folder").into());
        }
        let text = std::fs::read_to_string(&target).map_err(|e| unread(shown, &e))?;
        self.entry(shown, hash_hex(text.as_bytes()), crate::workspace::mode_of(&meta))?;
        let pointed = text.trim().strip_prefix("gitdir:").map(str::trim).filter(|t| !t.is_empty());
        let Some(pointed) = pointed else { return Err(format!("{shown} is not a gitdir pointer that can be read").into()) };
        let base = target.parent().unwrap_or(Path::new("/"));
        let gitdir = std::fs::canonicalize(hangar_core::paths::resolve(pointed, base))
            .map_err(|_| format!("{shown} points at a folder that cannot be resolved"))?;
        self.gitdir(&format!("{shown}/gitdir"), &gitdir, &gitdir, 0, stack)
    }

    /// The parts of a git folder a run can read history and settings from: `HEAD`, `packed-refs`,
    /// `config`, `shallow`, everything under `refs/`, `hooks/` and `info/`, and `objects/info/alternates`
    /// (not the object store or the index: a ref that moves or appears changes a listed file). A worktree's
    /// folder names the common one (`commondir`), which holds the branches, and that is listed too.
    fn gitdir(&mut self, shown: &str, dir: &Path, canon: &Path, depth: u8, stack: &mut Vec<PathBuf>) -> R {
        for f in ["HEAD", "packed-refs", "config", "commondir", "shallow", "refs", "hooks", "info", "objects/info/alternates"] {
            let path = dir.join(f);
            match std::fs::symlink_metadata(&path) {
                Ok(_) => self.walk(&format!("{shown}/{f}"), &path, &canon.join(f), stack)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(unread(&format!("{shown}/{f}"), &e)),
            }
        }
        if depth == 0 {
            match std::fs::read_to_string(dir.join("commondir")) {
                Ok(text) => {
                    let common = std::fs::canonicalize(hangar_core::paths::resolve(text.trim(), dir))
                        .map_err(|_| format!("{shown}/commondir points at a folder that cannot be resolved"))?;
                    self.gitdir(&format!("{shown}/commondir"), &common, &common, 1, stack)?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(unread(&format!("{shown}/commondir"), &e)),
            }
        }
        Ok(())
    }

    /// A file is hashed whole, streamed, so a same-size edit is seen; the bytes of a reach are budgeted.
    /// A hash already taken of a file that has not changed (same device, inode, size, modification and
    /// change time) is not taken again. A file that changes while it is read is an error.
    fn hash_file(&mut self, shown: &str, here: &Path, meta: &std::fs::Metadata) -> R {
        use sha2::Digest as _;
        use std::io::Read as _;
        self.bytes_left = self.bytes_left.checked_sub(meta.len()).ok_or_else(|| {
            "what this automation can read is too large to fingerprint (more bytes of files than a print covers)".to_string()
        })?;
        let key = file_key(meta);
        // As git does for its index: a file changed within the last seconds may change again within the
        // same tick of the clock, so it is neither served from the cache nor put in it.
        let recent = {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            key.3.max(key.5) + RACY_SECS > now
        };
        let cached = (!recent)
            .then(|| hash_cache().lock().ok().and_then(|c| c.get(here).filter(|(k, _)| *k == key).map(|(_, h)| h.clone())))
            .flatten();
        if let Some(hash) = cached {
            return self.entry(shown, hash, crate::workspace::mode_of(meta));
        }
        let mut file = std::fs::File::open(here).map_err(|e| unread(shown, &e))?;
        let before = file.metadata().map_err(|e| unread(shown, &e))?;
        if let Some(hook) = walk_hook().lock().ok().and_then(|h| h.clone()) {
            hook(here);
        }
        let mut hash = sha2::Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            match file.read(&mut buf).map_err(|e| unread(shown, &e))? {
                0 => break,
                n => hash.update(&buf[..n]),
            }
        }
        let after = file.metadata().map_err(|e| unread(shown, &e))?;
        if file_key(&before) != key || file_key(&after) != key {
            return Err(Unsettled { why: format!("{shown} changed while it was read"), transient: true });
        }
        self.hashed += 1;
        let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if !recent && let Ok(mut c) = hash_cache().lock() {
            remember(&mut c, CACHE_ENTRIES, here, key, &hash);
        }
        self.entry(shown, hash, crate::workspace::mode_of(meta))
    }
}

/// A definition as a hash of its JSON, without the keys that decide nothing about what a run does.
fn json_hash(v: &impl Serialize, drop: &[&str]) -> String {
    let mut value = serde_json::to_value(v).unwrap_or(Value::Null);
    if let Value::Object(m) = &mut value {
        m.retain(|k, _| !drop.contains(&k.as_str()));
    }
    hash_hex(value.to_string().as_bytes())
}

impl<S: crate::Scope> Engine<S> {
    /// The manifest of a run about to start from `reg`, given the files its workspace was prepared with.
    pub(crate) async fn manifest_of(&self, reg: &Registry, r: &Resolved<'_>, files: Vec<FileEntry>) -> Manifest {
        let id = r.automation.id.as_str();
        let mut defs = BTreeMap::new();
        // What an autopilot writes into the file itself (and what only steers Hangar's suggestions or
        // warnings) decides nothing about what a run does.
        defs.insert(
            "automation".to_string(),
            json_hash(&r.automation.spec, &["permissions", "autopilot", "send_after", "shadow", "analyse", "limits"]),
        );
        defs.insert("runbook".into(), hash_hex(r.automation.runbook.as_deref().unwrap_or_default().as_bytes()));
        for g in &r.guidelines {
            defs.insert(format!("guideline {}", g.id), json_hash(g, &["path"]));
        }
        let actions: BTreeMap<_, _> = reg.actions.iter().map(|(k, a)| (k, json_hash(a, &["analyse"]))).collect();
        defs.insert("actions".into(), json_hash(&actions, &[]));
        defs.insert("connectors".into(), json_hash(&reg.connectors, &[]));
        // The menu bar app's shortcut decides nothing a run does.
        defs.insert("settings".into(), json_hash(&reg.settings, &["capture_hotkey"]));
        for k in &r.knowledge {
            defs.insert(format!("knowledge {}", k.id), format!("{} {:?}", json_hash(&k.spec, &[]), crate::knowledge::version(k).await));
        }
        for key in reg.profile_keys_for(id) {
            let value = reg.profile.values.get(key).map_or("", |v| v.value.as_str());
            defs.insert(format!("profile {key}"), hash_hex(value.as_bytes()));
        }
        let spec = reg.settings.complete(&r.executor);
        defs.insert("executor".into(), format!("{:?} {:?} {:?}", spec.agent(), spec.model(), spec.effort()));
        let plan = reach_plan(r, &crate::confinement::grants(r, &reg.settings.baseline_tools));
        let (reach, unsettled) = match run_reach(plan).await {
            Ok(reach) => (reach, None),
            Err(u) => (Vec::new(), Some(u)),
        };
        Manifest { hangar: env!("CARGO_PKG_VERSION").to_string(), tool: spec.agent(), files, reach, unsettled, definitions: defs }
    }

    /// The manifest a run of `automation_id` would be given from this scope's registry now: the same
    /// staging that prepares a workspace, with nowhere to write.
    pub async fn current_manifest(&self, automation_id: &str) -> Result<Manifest> {
        let reg = self.registry();
        let r = reg.resolve(automation_id).ok_or_else(|| crate::EngineError::NotFound(format!("automation {automation_id}")))?;
        let denials = crate::confinement::denials(self.layout().root(), &reg.settings, &r.automation.spec.capabilities.secrets, None);
        let secrets = crate::workspace::secret_paths(&denials);
        let files = crate::workspace::stage_skills(&r, &reg.profile, &secrets, None)?;
        Ok(self.manifest_of(&reg, &r, files).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walker(files: usize, bytes: u64) -> Walker {
        Walker { out: Vec::new(), files, bytes_left: bytes, skip: Vec::new(), tmp_in: None, hashed: 0 }
    }

    /// Walk `root` and return the entries as (path, hash).
    fn list(root: &Path, w: &mut Walker) -> std::result::Result<Vec<(String, String)>, String> {
        let root = hangar_core::paths::real(root);
        w.walk("r", &root, &root, &mut Vec::new()).map_err(|u| u.why)?;
        Ok(w.out.iter().map(|f| (f.path.clone(), f.hash.clone())).collect())
    }

    fn ok(root: &Path) -> Vec<(String, String)> {
        list(root, &mut walker(1000, 1 << 30)).expect("walks")
    }

    fn paths(l: &[(String, String)]) -> Vec<&str> {
        l.iter().map(|(p, _)| p.as_str()).collect()
    }

    #[test]
    fn a_tree_is_listed_whole_but_for_ds_store_and_a_missing_root_is_named() {
        let t = tempfile::tempdir().expect("tempdir");
        let root = t.path();
        for d in ["sub", "__pycache__", "node_modules/.cache"] {
            std::fs::create_dir_all(root.join(d)).expect("mkdir");
        }
        for f in [
            "a.txt",
            "sub/b.txt",
            ".DS_Store",
            "sub/.DS_Store",
            "__pycache__/x.pyc",
            "node_modules/.cache/c",
            "rules~",
            ".a.swp",
            "._a.txt",
            "Thumbs.db",
        ] {
            std::fs::write(root.join(f), f).expect("write");
        }
        let l = ok(root);
        // Bytecode Python runs, tool caches and an editor's backup files are inputs: only Finder's
        // `.DS_Store` (opaque metadata no run acts on) is left out.
        assert_eq!(
            paths(&l),
            [
                "r/._a.txt",
                "r/.a.swp",
                "r/Thumbs.db",
                "r/__pycache__/x.pyc",
                "r/a.txt",
                "r/node_modules/.cache/c",
                "r/rules~",
                "r/sub/b.txt"
            ]
        );
        assert_eq!(l[4].1, hash_hex(b"a.txt"));
        let mut w = walker(10, 1 << 20);
        w.root("gone", &root.join("nothing")).expect("a root that is not there");
        assert_eq!((w.out[0].path.as_str(), w.out[0].hash.as_str()), ("gone", "missing"));
    }

    #[test]
    fn a_planted_bytecode_file_changes_the_listing() {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(t.path().join("__pycache__")).expect("mkdir");
        std::fs::write(t.path().join("run.py"), "print(1)").expect("write");
        let before = ok(t.path());
        std::fs::write(t.path().join("__pycache__/run.cpython-312.pyc"), "planted").expect("write");
        assert_ne!(before, ok(t.path()));
    }

    #[test]
    fn what_cannot_be_read_in_full_is_unsettled_never_a_placeholder() {
        use std::os::unix::ffi::OsStrExt as _;
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let root = t.path();
        let chmod = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).expect("chmod");
        // An unreadable folder and an unreadable file (skipped only where the process can read anything).
        std::fs::create_dir_all(root.join("locked")).expect("mkdir");
        std::fs::write(root.join("locked/f"), "x").expect("write");
        chmod(&root.join("locked"), 0o000);
        let folder = list(root, &mut walker(100, 1 << 20));
        let readable = std::fs::read_dir(root.join("locked")).is_ok();
        chmod(&root.join("locked"), 0o755);
        if !readable {
            assert!(folder.expect_err("unreadable folder").contains("could not be read"));
        }
        std::fs::remove_dir_all(root.join("locked")).expect("rm");
        std::fs::write(root.join("secret"), "x").expect("write");
        chmod(&root.join("secret"), 0o000);
        let file = list(root, &mut walker(100, 1 << 20));
        let readable = std::fs::read(root.join("secret")).is_ok();
        chmod(&root.join("secret"), 0o644);
        if !readable {
            assert!(file.expect_err("unreadable file").contains("could not be read"));
        }
        std::fs::remove_file(root.join("secret")).expect("rm");
        // A name that is not valid text, and a special file.
        // (Some file systems, macOS's among them, refuse such a name; the check runs where it can be made.)
        let bad = root.join(std::ffi::OsStr::from_bytes(b"bad\xff"));
        if std::fs::write(&bad, "x").is_ok() {
            let why = list(root, &mut walker(100, 1 << 20)).expect_err("not text");
            assert!(why.contains("not valid text"), "{why}");
            std::fs::remove_file(&bad).expect("rm");
        }
        let _listener = std::os::unix::net::UnixListener::bind(root.join("sock")).expect("socket");
        let why = list(root, &mut walker(100, 1 << 20)).expect_err("special");
        assert!(why.contains("neither a file nor a folder"), "{why}");
    }

    #[test]
    fn an_entry_that_vanishes_is_unsettled_and_only_an_absent_root_is_missing() {
        let t = tempfile::tempdir().expect("tempdir");
        let mut w = walker(10, 1 << 20);
        let gone = t.path().join("gone");
        let u = w.walk("r/gone", &gone, &gone, &mut Vec::new()).expect_err("vanished");
        assert!(u.why.contains("could not be read") && u.transient, "{u:?}");
    }

    #[test]
    fn a_file_root_is_hashed_not_called_missing() {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::write(t.path().join("run.sh"), "one").expect("write");
        let mut w = walker(10, 1 << 20);
        w.root("r", &t.path().join("run.sh")).expect("walks");
        assert_eq!((w.out[0].path.as_str(), w.out[0].hash.clone()), ("r", hash_hex(b"one")));
    }

    #[test]
    fn a_link_is_followed_to_what_it_leads_to_and_one_that_cannot_be_is_unsettled() {
        let t = tempfile::tempdir().expect("tempdir");
        let (root, elsewhere) = (t.path().join("root"), t.path().join("elsewhere"));
        std::fs::create_dir_all(root.join("sub")).expect("mkdir");
        std::fs::create_dir_all(elsewhere.join("deep")).expect("mkdir");
        std::fs::write(elsewhere.join("f.txt"), "one").expect("write");
        std::fs::write(elsewhere.join("deep/g.txt"), "g").expect("write");
        std::os::unix::fs::symlink(elsewhere.join("f.txt"), root.join("file-link")).expect("link");
        std::os::unix::fs::symlink(&elsewhere, root.join("dir-link")).expect("link");
        let first = ok(&root);
        assert_eq!(paths(&first), ["r/dir-link", "r/dir-link/deep/g.txt", "r/dir-link/f.txt", "r/file-link", "r/file-link"]);
        // What a link leads to changes the entries, though the link itself did not.
        std::fs::write(elsewhere.join("f.txt"), "two").expect("write");
        std::fs::write(elsewhere.join("deep/g.txt"), "h").expect("write");
        let second = ok(&root);
        assert_ne!(first, second);
        // A root that is itself a link is walked as what it leads to.
        std::os::unix::fs::symlink(&root, t.path().join("root-link")).expect("link");
        assert_eq!(ok(&t.path().join("root-link")), second);
        // A loop and a dangling link are not fingerprinted.
        std::os::unix::fs::symlink(&root, root.join("sub/up")).expect("link");
        let why = list(&root, &mut walker(100, 1 << 20)).expect_err("loops");
        assert!(why.contains("loops"), "{why}");
        std::fs::remove_file(root.join("sub/up")).expect("rm");
        std::os::unix::fs::symlink(t.path().join("nowhere"), root.join("dangling")).expect("link");
        let why = list(&root, &mut walker(100, 1 << 20)).expect_err("dangles");
        assert!(why.contains("cannot be resolved"), "{why}");
    }

    fn fake_git(dir: &Path, branch: &str) {
        for d in ["refs/heads", "hooks", "objects/ab", "info"] {
            std::fs::create_dir_all(dir.join(d)).expect("mkdir");
        }
        for (f, c) in [
            ("HEAD", "ref: refs/heads/main"),
            ("config", "c"),
            ("packed-refs", "p"),
            ("refs/heads/main", "1"),
            ("refs/heads/other", branch),
            ("hooks/pre-push", "h"),
            ("info/exclude", "e"),
            ("objects/ab/cd", "o"),
            ("index", "i"),
        ] {
            std::fs::write(dir.join(f), c).expect("write");
        }
    }

    #[test]
    fn a_repository_is_listed_by_its_refs_and_not_its_objects() {
        let t = tempfile::tempdir().expect("tempdir");
        fake_git(&t.path().join(".git"), "2");
        std::fs::write(t.path().join("file.txt"), "x").expect("write");
        let first = ok(t.path());
        let seen = paths(&first);
        for p in [
            "r/.git/HEAD",
            "r/.git/config",
            "r/.git/packed-refs",
            "r/.git/refs/heads/other",
            "r/.git/hooks/pre-push",
            "r/.git/info/exclude",
            "r/file.txt",
        ] {
            assert!(seen.contains(&p), "{p} in {seen:?}");
        }
        assert!(seen.iter().all(|p| !p.contains("objects") && !p.ends_with("index")), "{seen:?}");
        // A branch that is not checked out moves.
        std::fs::write(t.path().join(".git/refs/heads/other"), "3").expect("write");
        assert_ne!(first, ok(t.path()));
    }

    #[test]
    fn a_worktree_and_a_linked_git_folder_are_listed_through_their_pointers() {
        let t = tempfile::tempdir().expect("tempdir");
        let main = t.path().join("main");
        fake_git(&main.join(".git"), "2");
        // A worktree: `.git` is a file naming a folder under the main one, which names the common folder.
        let wt_git = main.join(".git/worktrees/wt");
        std::fs::create_dir_all(&wt_git).expect("mkdir");
        std::fs::write(wt_git.join("HEAD"), "ref: refs/heads/wt").expect("write");
        std::fs::write(wt_git.join("commondir"), "../..").expect("write");
        let wt = t.path().join("wt");
        std::fs::create_dir_all(&wt).expect("mkdir");
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).expect("write");
        std::fs::write(wt.join("file.txt"), "x").expect("write");
        let first = ok(&wt);
        let seen = paths(&first);
        for p in ["r/.git", "r/.git/gitdir/HEAD", "r/.git/gitdir/commondir/refs/heads/other", "r/.git/gitdir/commondir/config"] {
            assert!(seen.contains(&p), "{p} in {seen:?}");
        }
        std::fs::write(main.join(".git/refs/heads/other"), "9").expect("write");
        assert_ne!(first, ok(&wt), "a branch of the repository it belongs to moved");
        // A pointer that cannot be read or resolved is unsettled.
        std::fs::write(wt.join(".git"), "garbage").expect("write");
        assert!(list(&wt, &mut walker(100, 1 << 20)).expect_err("not a pointer").contains("gitdir pointer"));
        std::fs::write(wt.join(".git"), "gitdir: /nowhere/at/all").expect("write");
        assert!(list(&wt, &mut walker(100, 1 << 20)).expect_err("dangling").contains("cannot be resolved"));
    }

    #[test]
    fn a_git_link_is_listed_like_a_git_folder_and_does_not_blow_the_budget() {
        let t = tempfile::tempdir().expect("tempdir");
        let real = t.path().join("real-git");
        fake_git(&real, "2");
        // The objects are many; a full walk would pass a budget of a few files.
        for n in 0..20 {
            std::fs::write(real.join(format!("objects/ab/{n}")), "o").expect("write");
        }
        let tree = t.path().join("tree");
        std::fs::create_dir_all(&tree).expect("mkdir");
        std::os::unix::fs::symlink(&real, tree.join(".git")).expect("link");
        let l = list(&tree, &mut walker(15, 1 << 20)).expect("selective, within the budget");
        assert!(paths(&l).contains(&"r/.git/refs/heads/other"));
    }

    #[test]
    fn a_large_file_is_hashed_whole_and_a_reach_past_its_budget_is_unsettled() {
        let t = tempfile::tempdir().expect("tempdir");
        let mut big = vec![7u8; 5 * 1024 * 1024];
        std::fs::write(t.path().join("big.bin"), &big).expect("write");
        let first = ok(t.path());
        *big.last_mut().expect("last") = 8;
        std::fs::write(t.path().join("big.bin"), &big).expect("write");
        assert_ne!(first, ok(t.path()), "a same-size edit is seen");
        let why = list(t.path(), &mut walker(10, 1024)).expect_err("over the bytes");
        assert!(why.contains("too large to fingerprint"), "{why}");
        for n in 0..3 {
            std::fs::write(t.path().join(format!("f{n}")), "x").expect("write");
        }
        let why = list(t.path(), &mut walker(2, 1 << 30)).expect_err("over the files");
        assert!(why.contains("(more than 2 files)"), "{why}");
    }

    #[test]
    fn an_unchanged_tree_is_not_read_again_and_an_edit_that_keeps_the_time_is_still_seen() {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::write(t.path().join("a.txt"), "aaaa").expect("write");
        std::fs::write(t.path().join("b.txt"), "bbbb").expect("write");
        // A file changed within the last seconds is hashed afresh and never cached (as git does for its index).
        let mut racy = walker(100, 1 << 20);
        list(t.path(), &mut racy).expect("walks");
        let mut racy_again = walker(100, 1 << 20);
        list(t.path(), &mut racy_again).expect("walks");
        assert_eq!(racy_again.hashed, 2, "too new to be served from the cache");
        std::thread::sleep(std::time::Duration::from_millis(3100));
        let mut first = walker(100, 1 << 20);
        let before = list(t.path(), &mut first).expect("walks");
        assert_eq!(first.hashed, 2);
        let mut second = walker(100, 1 << 20);
        assert_eq!(list(t.path(), &mut second).expect("walks"), before);
        assert_eq!(second.hashed, 0, "nothing was read the second time");
        // Same size, same modification time: only the change time differs.
        let modified = std::fs::metadata(t.path().join("a.txt")).expect("meta").modified().expect("mtime");
        std::fs::write(t.path().join("a.txt"), "cccc").expect("write");
        std::fs::File::options().write(true).open(t.path().join("a.txt")).expect("open").set_modified(modified).expect("set");
        let mut third = walker(100, 1 << 20);
        let after = list(t.path(), &mut third).expect("walks");
        assert_ne!(after, before, "the edit is seen");
        assert_eq!(third.hashed, 1, "only the edited file was read");
    }

    #[test]
    fn hangars_own_temporaries_are_left_out_only_in_the_automations_folder() {
        let t = tempfile::tempdir().expect("tempdir");
        let (own, other) = (t.path().join("own"), t.path().join("other"));
        for d in [&own, &other] {
            std::fs::create_dir_all(d).expect("mkdir");
            std::fs::write(d.join(".x.01abc.hangar-tmp"), "t").expect("write");
            std::fs::write(d.join("keep.txt"), "k").expect("write");
        }
        let mut w = walker(100, 1 << 20);
        w.tmp_in = Some(hangar_core::paths::real(&own));
        let (a, b) = (hangar_core::paths::real(&own), hangar_core::paths::real(&other));
        w.walk("own", &a, &a, &mut Vec::new()).expect("walks");
        w.walk("other", &b, &b, &mut Vec::new()).expect("walks");
        let seen: Vec<&str> = w.out.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(seen, ["own/keep.txt", "other/.x.01abc.hangar-tmp", "other/keep.txt"]);
    }

    #[test]
    fn the_hash_cache_stays_bounded_and_keeps_half_when_full() {
        let mut c = std::collections::HashMap::new();
        let key: FileKey = (0, 0, 0, 0, 0, 0, 0);
        for n in 0..10 {
            remember(&mut c, 4, Path::new(&format!("/f{n}")), key, "h");
            assert!(c.len() <= 4, "{}", c.len());
        }
        assert!(c.len() >= 2, "it is not emptied");
    }

    #[test]
    fn an_unsettled_manifest_has_no_print() {
        let m = Manifest {
            hangar: "x".into(),
            tool: None,
            files: vec![],
            reach: vec![],
            unsettled: Some(Unsettled { why: "too large".into(), transient: false }),
            definitions: BTreeMap::new(),
        };
        assert_eq!(m.print(&None), None);
        assert!(Manifest { unsettled: None, ..m }.print(&None).is_some());
    }
}
