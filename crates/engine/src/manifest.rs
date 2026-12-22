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
//!   [`reach_of`] from the same [`Grants`] the confinement is built from, so a new grant enters the
//!   manifest by being a grant. Each file is its path, hash and mode, with the same exclusions as the
//!   staged files (junk, Hangar's temporaries) and the automation's `evals/` and own file (the latter
//!   is in the definitions, without the blocks an autopilot writes). A folder the run may write is
//!   no input (the run itself changes it), so only its grant is in the manifest, in the definitions.
//!   Links are followed as the run follows them, every file is hashed whole, a repository is listed by
//!   its `HEAD`, `packed-refs`, `config`, `refs/` and `hooks/` (not its objects), and generated caches
//!   (`__pycache__`, `*.pyc` and the like) are left out. **It fails closed:** whatever cannot be
//!   fingerprinted in full (too many files or bytes, a link that cannot be resolved or that loops)
//!   leaves the manifest `unsettled`, with the reason, and there is then no print;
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
    /// What it may read in place, see [`reach_of`].
    pub reach: Vec<FileEntry>,
    /// Why the reach could not be listed (too large to list), so no print can be made of it.
    pub unsettled: Option<String>,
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

/// Interpreter and tool caches that a run (or its program) writes into the folder it reads from, so
/// that listing them would change the print after every run. They are generated, never inputs: a
/// directory with one of these names, a `.cache` directory of `node_modules`, and files ending in
/// `.pyc` or `.pyo` are left out of the reach. Nothing else is.
const CACHE_DIRS: &[&str] = &["__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache"];
const CACHE_SUFFIXES: &[&str] = &[".pyc", ".pyo"];

fn is_cache(name: &str, parent: Option<&str>) -> bool {
    CACHE_DIRS.contains(&name) || CACHE_SUFFIXES.iter().any(|s| name.ends_with(s)) || (name == ".cache" && parent == Some("node_modules"))
}

/// What a run may read in place (see the module doc), derived from the run's own grants: the
/// automation's folder (without `evals/` and its own file), every folder the grants give it read-only
/// and each file a command executor names outside that folder. It fails closed: `Err` carries why
/// something could not be fingerprinted in full (too many files or bytes, a link that cannot be
/// resolved or that loops), and then there is no print.
///
/// A command executor runs from the automation's folder. Each of its arguments is a candidate, with
/// the value after `--option=` taken when it has one; a candidate that resolves, against that folder,
/// to an existing file outside it is in the reach (`python run.py`, `sh /opt/x/run.sh`,
/// `--config=../shared/x.yaml`). A program found on `PATH` is not: its name is no file here.
pub fn reach_of(r: &Resolved<'_>, grants: &Grants) -> std::result::Result<Vec<FileEntry>, String> {
    reach_with(r, grants, REACH_FILES, REACH_BYTES)
}

fn reach_with(r: &Resolved<'_>, grants: &Grants, files: usize, bytes: u64) -> std::result::Result<Vec<FileEntry>, String> {
    let dir = hangar_core::paths::real(&r.automation.dir);
    let mut roots: Vec<(String, PathBuf)> = vec![("automation".into(), dir.clone())];
    roots.extend(grants.read_only().map(|p| (p.display().to_string(), hangar_core::paths::real(p))));
    if let hangar_core::spec::automation::ExecutorSpec::Command { command } = &r.executor {
        for arg in command {
            let value = match arg.strip_prefix("--").and_then(|a| a.split_once('=')) {
                Some((_, v)) => v,
                None => arg,
            };
            let file = hangar_core::paths::real(&hangar_core::paths::resolve(value, &dir));
            if !value.is_empty() && file.is_file() && !hangar_core::paths::within(&file, &dir) {
                roots.push((file.display().to_string(), file));
            }
        }
    }
    let mut w = Walker {
        out: Vec::new(),
        files,
        bytes_left: bytes,
        skip: vec![dir.join(hangar_core::eval::EVALS_DIR), dir.join(hangar_core::layout::AUTOMATION_FILE)],
    };
    for (label, root) in &roots {
        w.walk(label, root, root, &mut Vec::new())?;
    }
    Ok(w.out)
}

/// The walk of a reach: every entry, in name order, with what it holds.
struct Walker {
    out: Vec<FileEntry>,
    files: usize,
    bytes_left: u64,
    /// Paths left out: the automation's `evals/` and its own file.
    skip: Vec<PathBuf>,
}

impl Walker {
    fn entry(&mut self, shown: &str, hash: String, mode: u32) -> std::result::Result<(), String> {
        self.out.push(FileEntry { path: shown.to_string(), hash, mode });
        if self.out.len() > self.files {
            return Err(format!("what this automation can read is too large to fingerprint (more than {} files)", self.files));
        }
        Ok(())
    }

    /// One entry at `here` (shown as `shown`, `canon` being its real path and `stack` the real folders
    /// being walked above it). A link is followed, as the run follows it: the entry records the link
    /// and what it leads to is walked under the same name.
    fn walk(&mut self, shown: &str, here: &Path, canon: &Path, stack: &mut Vec<PathBuf>) -> std::result::Result<(), String> {
        let Ok(meta) = std::fs::symlink_metadata(here) else { return self.entry(shown, "missing".into(), 0) };
        if !meta.file_type().is_symlink() {
            return self.walk_real(shown, here, canon, &meta, stack);
        }
        let text = std::fs::read_link(here).map(|t| format!("{t:?}")).unwrap_or_default();
        let Ok(target) = std::fs::canonicalize(here) else { return Err(format!("{shown} is a link that cannot be resolved")) };
        if stack.contains(&target) {
            return Err(format!("{shown} is a link that loops"));
        }
        self.entry(shown, hash_hex(format!("link {text}").as_bytes()), 0)?;
        let Ok(meta) = std::fs::metadata(&target) else { return Err(format!("{shown} is a link that cannot be resolved")) };
        self.walk_real(shown, &target, &target, &meta, stack)
    }

    fn walk_real(
        &mut self,
        shown: &str,
        here: &Path,
        canon: &Path,
        meta: &std::fs::Metadata,
        stack: &mut Vec<PathBuf>,
    ) -> std::result::Result<(), String> {
        if meta.is_dir() {
            stack.push(canon.to_path_buf());
            let mut names: Vec<_> = std::fs::read_dir(here).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
            names.sort();
            let parent = here.file_name().map(|n| n.to_string_lossy().into_owned());
            for name in names {
                let text = name.to_string_lossy();
                let (child, child_canon) = (here.join(&name), canon.join(&name));
                if self.skip.contains(&child) {
                    continue;
                }
                let child_shown = format!("{shown}/{text}");
                if name == ".git" {
                    self.git(&child_shown, &child, &child_canon, stack)?;
                } else if !hangar_core::registry::is_junk(&name) && !is_cache(&text, parent.as_deref()) {
                    self.walk(&child_shown, &child, &child_canon, stack)?;
                }
            }
            stack.pop();
        } else if meta.is_file() {
            self.hash_file(shown, here, meta)?;
        }
        Ok(())
    }

    /// A repository's state a run can read with `git log`, `git diff` against another ref and the like:
    /// `HEAD`, `packed-refs`, `config`, every file under `refs/` and `hooks/`. Not the object store or the
    /// index: a ref that moves or appears changes a listed file. (`is_junk` leaves `.git` out of every
    /// other fingerprint, where only the files in the tree are inputs.) A `.git` that is a file points at
    /// the real one and is listed as that file.
    fn git(&mut self, shown: &str, here: &Path, canon: &Path, stack: &mut Vec<PathBuf>) -> std::result::Result<(), String> {
        let Ok(meta) = std::fs::symlink_metadata(here) else { return Ok(()) };
        if !meta.is_dir() {
            return self.walk(shown, here, canon, stack);
        }
        for f in ["HEAD", "packed-refs", "config", "refs", "hooks"] {
            let (path, canon) = (here.join(f), canon.join(f));
            if std::fs::symlink_metadata(&path).is_ok() {
                self.walk(&format!("{shown}/{f}"), &path, &canon, stack)?;
            }
        }
        Ok(())
    }

    /// A file is hashed whole, streamed, so a same-size edit is seen; the bytes of a reach are budgeted.
    fn hash_file(&mut self, shown: &str, here: &Path, meta: &std::fs::Metadata) -> std::result::Result<(), String> {
        use sha2::Digest as _;
        use std::io::Read as _;
        self.bytes_left = self.bytes_left.checked_sub(meta.len()).ok_or_else(|| {
            "what this automation can read is too large to fingerprint (more bytes of files than a print covers)".to_string()
        })?;
        let Ok(mut file) = std::fs::File::open(here) else { return self.entry(shown, "unreadable".into(), 0) };
        let mut hash = sha2::Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => hash.update(&buf[..n]),
                Err(_) => return self.entry(shown, "unreadable".into(), 0),
            }
        }
        self.entry(shown, hash.finalize().iter().map(|b| format!("{b:02x}")).collect(), crate::workspace::mode_of(meta))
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
        defs.insert("automation".to_string(), json_hash(&r.automation.spec, &["permissions", "autopilot", "shadow", "analyse", "limits"]));
        defs.insert("runbook".into(), hash_hex(r.automation.runbook.as_deref().unwrap_or_default().as_bytes()));
        for g in &r.guidelines {
            defs.insert(format!("guideline {}", g.id), json_hash(g, &["path"]));
        }
        let actions: BTreeMap<_, _> = reg.actions.iter().map(|(k, a)| (k, json_hash(a, &["analyse"]))).collect();
        defs.insert("actions".into(), json_hash(&actions, &[]));
        defs.insert("connectors".into(), json_hash(&reg.connectors, &[]));
        defs.insert("settings".into(), json_hash(&reg.settings, &[]));
        for k in &r.knowledge {
            defs.insert(format!("knowledge {}", k.id), format!("{} {:?}", json_hash(&k.spec, &[]), crate::knowledge::version(k).await));
        }
        for key in reg.profile_keys_for(id) {
            let value = reg.profile.values.get(key).map_or("", |v| v.value.as_str());
            defs.insert(format!("profile {key}"), hash_hex(value.as_bytes()));
        }
        let spec = reg.settings.complete(&r.executor);
        defs.insert("executor".into(), format!("{:?} {:?} {:?}", spec.agent(), spec.model(), spec.effort()));
        let (reach, unsettled) = match reach_of(r, &crate::confinement::grants(r, &reg.settings.baseline_tools)) {
            Ok(reach) => (reach, None),
            Err(why) => (Vec::new(), Some(why)),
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
        Walker { out: Vec::new(), files, bytes_left: bytes, skip: Vec::new() }
    }

    /// Walk `root` and return the entries as (path, hash).
    fn list(root: &Path, w: &mut Walker) -> std::result::Result<Vec<(String, String)>, String> {
        let root = hangar_core::paths::real(root);
        w.walk("r", &root, &root, &mut Vec::new())?;
        Ok(w.out.iter().map(|f| (f.path.clone(), f.hash.clone())).collect())
    }

    fn paths(l: &[(String, String)]) -> Vec<&str> {
        l.iter().map(|(p, _)| p.as_str()).collect()
    }

    #[test]
    fn a_tree_is_listed_without_junk_or_caches_and_a_missing_root_is_named() {
        let t = tempfile::tempdir().expect("tempdir");
        let root = t.path();
        for d in ["sub", "__pycache__", "node_modules/.cache", "node_modules/pkg", "other/.cache"] {
            std::fs::create_dir_all(root.join(d)).expect("mkdir");
        }
        for f in [
            "a.txt",
            "sub/b.txt",
            ".DS_Store",
            "__pycache__/x.pyc",
            "sub/y.pyc",
            "node_modules/.cache/c",
            "node_modules/pkg/i.js",
            "other/.cache/k",
        ] {
            std::fs::write(root.join(f), f).expect("write");
        }
        let l = list(root, &mut walker(100, 1 << 20)).expect("walks");
        assert_eq!(paths(&l), ["r/a.txt", "r/node_modules/pkg/i.js", "r/other/.cache/k", "r/sub/b.txt"]);
        assert_eq!(l[0].1, hash_hex(b"a.txt"));
        let gone = list(&root.join("nothing"), &mut walker(100, 1 << 20)).expect("walks");
        assert_eq!(gone, [("r".to_string(), "missing".to_string())]);
    }

    #[test]
    fn a_file_root_is_hashed_not_called_missing() {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::write(t.path().join("run.sh"), "one").expect("write");
        let l = list(&t.path().join("run.sh"), &mut walker(10, 1 << 20)).expect("walks");
        assert_eq!(l, [("r".to_string(), hash_hex(b"one"))]);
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
        let first = list(&root, &mut walker(100, 1 << 20)).expect("walks");
        assert_eq!(paths(&first), ["r/dir-link", "r/dir-link/deep/g.txt", "r/dir-link/f.txt", "r/file-link", "r/file-link"]);
        // What a link leads to changes the entries, though the link itself did not.
        std::fs::write(elsewhere.join("f.txt"), "two").expect("write");
        std::fs::write(elsewhere.join("deep/g.txt"), "h").expect("write");
        let second = list(&root, &mut walker(100, 1 << 20)).expect("walks");
        assert_ne!(first, second);
        // A root that is itself a link is walked as what it leads to.
        std::os::unix::fs::symlink(&root, t.path().join("root-link")).expect("link");
        let through = list(&t.path().join("root-link"), &mut walker(100, 1 << 20)).expect("walks");
        assert_eq!(through, second);
        // A loop and a dangling link are not fingerprinted.
        std::os::unix::fs::symlink(&root, root.join("sub/up")).expect("link");
        let why = list(&root, &mut walker(100, 1 << 20)).expect_err("loops");
        assert!(why.contains("loops"), "{why}");
        std::fs::remove_file(root.join("sub/up")).expect("rm");
        std::os::unix::fs::symlink(t.path().join("nowhere"), root.join("dangling")).expect("link");
        let why = list(&root, &mut walker(100, 1 << 20)).expect_err("dangles");
        assert!(why.contains("cannot be resolved"), "{why}");
    }

    #[test]
    fn a_repository_is_listed_by_its_refs_and_not_its_objects() {
        let t = tempfile::tempdir().expect("tempdir");
        let git = t.path().join(".git");
        for d in ["refs/heads", "hooks", "objects/ab"] {
            std::fs::create_dir_all(git.join(d)).expect("mkdir");
        }
        for (f, c) in [
            ("HEAD", "ref: refs/heads/main"),
            ("config", "c"),
            ("packed-refs", "p"),
            ("refs/heads/main", "1"),
            ("refs/heads/other", "2"),
            ("hooks/pre-push", "h"),
            ("objects/ab/cd", "o"),
            ("index", "i"),
        ] {
            std::fs::write(git.join(f), c).expect("write");
        }
        std::fs::write(t.path().join("file.txt"), "x").expect("write");
        let first = list(t.path(), &mut walker(100, 1 << 20)).expect("walks");
        let seen = paths(&first);
        for p in ["r/.git/HEAD", "r/.git/config", "r/.git/packed-refs", "r/.git/refs/heads/other", "r/.git/hooks/pre-push", "r/file.txt"] {
            assert!(seen.contains(&p), "{p} in {seen:?}");
        }
        assert!(seen.iter().all(|p| !p.contains("objects") && !p.ends_with("index")), "{seen:?}");
        // A branch that is not checked out moves.
        std::fs::write(git.join("refs/heads/other"), "3").expect("write");
        assert_ne!(first, list(t.path(), &mut walker(100, 1 << 20)).expect("walks"));
        // A `.git` that is a file (a worktree) is listed as that file.
        let wt = tempfile::tempdir().expect("tempdir");
        std::fs::write(wt.path().join(".git"), "gitdir: /elsewhere").expect("write");
        assert_eq!(paths(&list(wt.path(), &mut walker(10, 1 << 20)).expect("walks")), ["r/.git"]);
    }

    #[test]
    fn a_large_file_is_hashed_whole_and_a_reach_past_its_budget_is_unsettled() {
        let t = tempfile::tempdir().expect("tempdir");
        let mut big = vec![7u8; 5 * 1024 * 1024];
        std::fs::write(t.path().join("big.bin"), &big).expect("write");
        let first = list(t.path(), &mut walker(10, 1 << 30)).expect("walks");
        *big.last_mut().expect("last") = 8;
        std::fs::write(t.path().join("big.bin"), &big).expect("write");
        assert_ne!(first, list(t.path(), &mut walker(10, 1 << 30)).expect("walks"), "a same-size edit is seen");
        let why = list(t.path(), &mut walker(10, 1024)).expect_err("over the bytes");
        assert!(why.contains("too large to fingerprint"), "{why}");
        for n in 0..3 {
            std::fs::write(t.path().join(format!("f{n}")), "x").expect("write");
        }
        let why = list(t.path(), &mut walker(2, 1 << 30)).expect_err("over the files");
        assert!(why.contains("(more than 2 files)"), "{why}");
    }

    #[test]
    fn an_unsettled_manifest_has_no_print() {
        let m = Manifest {
            hangar: "x".into(),
            tool: None,
            files: vec![],
            reach: vec![],
            unsettled: Some("too large".into()),
            definitions: BTreeMap::new(),
        };
        assert_eq!(m.print(&None), None);
        assert!(Manifest { unsettled: None, ..m }.print(&None).is_some());
    }
}
