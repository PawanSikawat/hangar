//! What a run may not leave changed in a git folder that was already there (#88 review, r7-1 to r7-5, snap-1 to snap-5).
//!
//! A repository the owner already had holds programs of its own (a hook, an LFS filter, a `core.hooksPath`), and Hangar
//! does not judge those. It keeps what the run must not change: before the run, for every git folder found under the
//! workspace and the write grants (and every `.git` file or link that points at one, with the folder it points at and
//! that folder's `commondir`), a copy of its control files is made in the run's folder, outside every grant. The copy is
//! of every regular file and link in the git folder, at any depth (`worktrees/*`, `modules/*`, `hooks/`, `info/`, `config*`,
//! `commondir`, `gitdir`, `rebase-merge/`, `sequencer/`, `objects/info/alternates` and so on), and of the `.git` file or
//! link itself, EXCEPT what is data git writes in ordinary use and never runs: `objects/` (but not `objects/info/`),
//! `logs/`, git-lfs's `lfs/` store, `index`, `*.lock`, the refs (`refs/`, but not `refs/replace/`, and the pseudo-refs
//! `HEAD`, `*_HEAD`, `COMMIT_EDITMSG`, `MERGE_MSG`, `SQUASH_MSG`) and every line of `packed-refs` but its replace refs.
//! That is so only where git writes it and only as git writes it: the names count at the root of a git folder (the main
//! one, or a submodule's or worktree's), never because a folder deeper is named like one, and a pseudo-ref or message
//! file only as a regular file of its own with the text git writes; a link or any other name under them is a control file
//! like the rest (the folders of data are looked through for such names).
//! A `*.sample` hook is no hook: git never runs it.
//!
//! After the run, once its processes are stopped, [`restore`] looks at each of them at its path and puts back whatever
//! differs from the copy, with no exception for a setting that looks harmless (a run's `.git` is read-only to it, so a
//! change there is never the owner's): added files are moved into quarantine, removed ones are put back, changed ones are
//! restored, whatever the type, and a folder moved away and back is compared by content, never by inode. The run's version
//! of each thing it changed is kept in the run's quarantine folder, and the caller says what was restored. A file over
//! [`FILE_LIMIT`] is recorded by size and hash only: if it changed it is moved into quarantine and NOT restored (there is
//! no copy), and the words say so ([`Restored::not_restored`]); it never stops a run. The other bounds ([`REPO_ENTRIES`],
//! [`REPO_BYTES`], [`TOTAL_BYTES`], [`MAX_REPOS`], and the look for git folders itself) refuse the run with a message
//! ([`BeforeError::Refuse`]), never a silent skip and never a run without a full copy. A repository that is gone from its
//! path, or is another folder there now, is reported ([`Restored::gone`]) and never looked for by its inode alone; the
//! other folder is a new repository and is judged as one ([`crate::gitguard`]).
//!
//! Every step goes through open folders and never follows a link ([`crate::tree`]).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io::{Read as _, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::Digest as _;

use crate::gitguard::{self, FolderId, GitFolders, tidy};
use crate::links::Stop;
use crate::tree::{Dir, Kind};

/// The largest control file Hangar keeps a copy of (a larger one is recorded by size and hash only).
pub const FILE_LIMIT: u64 = gitguard::CONFIG_LIMIT;
/// The most names in the control files of one repository.
pub const REPO_ENTRIES: usize = 4096;
/// The most bytes in the control files of one repository.
pub const REPO_BYTES: u64 = 8 << 20;
/// The most bytes kept for all the repositories of a run.
pub const TOTAL_BYTES: u64 = 256 << 20;
/// The most repositories (with the folders their pointers name) kept for a run.
pub const MAX_REPOS: usize = 2048;
/// How far a chain of pointers is followed (`.git` file, its folder, that folder's `commondir`).
const POINTER_DEPTH: u8 = 3;
/// The most of a name shown in a message.
const SHOWN: usize = 6;

/// What a name in a git folder is, as far as the check needs: a file by its mode, size and SHA-256, a link by its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Node {
    File {
        mode: u32,
        size: u64,
        sha: String,
        /// Over [`FILE_LIMIT`]: only its size and hash are recorded, so there is no copy to put back.
        #[serde(default)]
        big: bool,
    },
    Link {
        target: Vec<u8>,
    },
    Dir,
    /// A pipe, socket or device.
    Other,
    /// Could not be read (after the run only).
    Unreadable,
}

/// The copy of one git folder's control files, kept before the run. The file contents are in `blobs`, one file per
/// content, named by its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoSnap {
    /// The git folder (or the `.git` file or link), where it was.
    pub path: PathBuf,
    /// The folder that held it, by device and inode.
    pub parent_id: Option<FolderId>,
    /// The git folder by device and inode (a folder only).
    pub id: Option<FolderId>,
    /// What the path itself was: a folder, a pointer file or a link.
    pub top: Node,
    /// What was in the git folder, by path inside it.
    pub items: Vec<(PathBuf, Node)>,
    /// Where the contents are kept (outside every grant).
    pub blobs: PathBuf,
}

impl RepoSnap {
    /// Whether the path is a `.git` file or link, not a folder.
    pub fn is_pointer(&self) -> bool {
        matches!(self.top, Node::File { .. } | Node::Link { .. })
    }
}

/// The git folders of a folder before a run.
#[derive(Debug, Clone, Default)]
pub struct Before {
    pub folders: GitFolders,
    /// Folders that could not be read and that the run cannot write either (owned by someone else, not writable by the
    /// owner): not looked through, and no reason to hold the run after.
    pub skipped: Vec<PathBuf>,
    pub snaps: Vec<RepoSnap>,
}

/// What a refusal of the run is about: the owner's remedy follows from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// A folder or control file Hangar cannot read.
    Unreadable,
    /// More entries, git folders or time than the look through the folders may take.
    TooMany,
    /// The control files of a repository (or of all of them) are more than Hangar keeps a copy of.
    TooBig,
    /// The copy could not be written.
    NoCopy,
}

impl Cause {
    /// What the owner can do about it, in words (#88 review, wiring8-4).
    pub fn remedy(self) -> &'static str {
        match self {
            Cause::Unreadable => {
                "Make the folder readable (chmod u+rwx on it), or narrow the automation's write grant so that it leaves the folder out, then Retry the run."
            }
            Cause::TooMany => {
                "Narrow the automation's write grant to the folders it needs (leave out very large folders such as dependency or build trees), then Retry the run."
            }
            Cause::TooBig => {
                "Leave the repository out of the automation's write grant, or slim down what is in its git folder (hooks, info, worktrees, modules), then Retry the run."
            }
            Cause::NoCopy => "Free some disk space and check that the Hangar home is writable, then Retry the run.",
        }
    }
}

/// Why the look before a run gave no answer: the run must not start. Never a run without a full copy (snap-4).
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("{why}")]
pub struct BeforeError {
    pub cause: Cause,
    /// What is wrong, in words for the owner (the remedy is [`Cause::remedy`]).
    pub why: String,
}

impl BeforeError {
    fn new(cause: Cause, why: impl Into<String>) -> Self {
        Self { cause, why: why.into() }
    }
}

enum Fail {
    /// A bound was passed (a look after the run only).
    Over,
    /// The copy cannot be made (strict) or a name cannot be read.
    Refuse(Cause, String),
}

impl Fail {
    fn into_refusal(self) -> (Cause, String) {
        match self {
            Fail::Refuse(cause, why) => (cause, why),
            Fail::Over => (Cause::TooBig, "is over a bound".to_string()),
        }
    }
}

/// The bounds of one walk, and what it has used.
struct Walk<'a> {
    store: Option<&'a Path>,
    strict: bool,
    entries: usize,
    bytes: u64,
    /// Names looked through in the folders of data (`logs/`, `lfs/`, `refs/`), which are not recorded.
    data: usize,
    /// The folders inside the main git folder that are git folders themselves (a submodule's, a worktree's): where
    /// `objects/`, `refs/`, `logs/` and the pseudo-refs of a git folder are.
    roots: BTreeSet<PathBuf>,
}

impl Walk<'_> {
    fn new(store: Option<&Path>, strict: bool) -> Walk<'_> {
        Walk { store, strict, entries: 0, bytes: 0, data: 0, roots: BTreeSet::new() }
    }

    /// The path `rel` inside its git folder, and that git folder's own path inside the main one.
    fn inside(&self, rel: &Path) -> (PathBuf, PathBuf) {
        let root = rel.ancestors().find(|a| self.roots.contains(*a)).map(Path::to_path_buf).unwrap_or_default();
        let inner = rel.strip_prefix(&root).map(Path::to_path_buf).unwrap_or_default();
        (root, inner)
    }

    /// Note that the folder `rel` (holding `entries`) is a git folder of a submodule or worktree: it sits at
    /// `modules/..` or `worktrees/<name>` of its git folder and holds a `HEAD` or `commondir`.
    fn note_root(&mut self, rel: &Path, entries: &[crate::tree::Entry]) {
        let (_, inner) = self.inside(rel);
        let mut parts = inner.components().map(|c| c.as_os_str());
        let placed = match parts.next().and_then(OsStr::to_str) {
            Some("modules") => parts.next().is_some(),
            Some("worktrees") => parts.next().is_some() && parts.next().is_none(),
            _ => false,
        };
        if placed && entries.iter().any(|e| e.name == "HEAD" || e.name == "commondir") {
            self.roots.insert(rel.to_path_buf());
        }
    }

    /// One name looked through in a folder of data.
    fn count_data(&mut self) -> Result<(), Fail> {
        self.data += 1;
        if self.data > DATA_ENTRIES {
            return if self.strict {
                Err(Fail::Refuse(Cause::TooBig, format!("has more than {DATA_ENTRIES} names in its logs, refs or lfs folders")))
            } else {
                Err(Fail::Over)
            };
        }
        Ok(())
    }

    fn count(&mut self) -> Result<(), Fail> {
        self.entries += 1;
        if self.entries > REPO_ENTRIES || self.bytes > REPO_BYTES {
            return if self.strict {
                Err(Fail::Refuse(
                    Cause::TooBig,
                    format!("has more than {REPO_ENTRIES} control files or more than {} MiB of them", REPO_BYTES >> 20),
                ))
            } else {
                Err(Fail::Over)
            };
        }
        Ok(())
    }

    fn unreadable(&self, rel: &Path, why: &str) -> Result<Node, Fail> {
        if self.strict {
            Err(Fail::Refuse(Cause::Unreadable, format!("{} cannot be read ({why})", shown(rel))))
        } else {
            Ok(Node::Unreadable)
        }
    }
}

fn shown(rel: &Path) -> String {
    tidy(&rel.to_string_lossy(), gitguard::NAME_SHOWN)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether the error says a name or a folder above it is not there (or not a folder any more).
fn absent(e: &std::io::Error) -> bool {
    use rustix::io::Errno;
    e.kind() == std::io::ErrorKind::NotFound
        || matches!(e.raw_os_error(), Some(c) if c == Errno::NOTDIR.raw_os_error() || c == Errno::LOOP.raw_os_error())
}

/// Keep a copy of `bytes` named by its SHA-256 in `store`.
fn put_blob(store: &Path, sha: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::create_dir_all(store)?;
    match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(store.join(sha)) {
        // Durable: a restore after a crash works from this copy (#88 review, wiring8-2).
        Ok(mut f) => f.write_all(bytes).and_then(|()| f.sync_all()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

/// The node for the name `name` of kind `kind` in `dir`, whose path in the git folder is `rel`.
fn node_of(dir: &Dir, name: &OsStr, rel: &Path, kind: Kind, w: &mut Walk<'_>) -> Result<Node, Fail> {
    use std::os::unix::fs::MetadataExt as _;
    match kind {
        Kind::Dir => Ok(Node::Dir),
        Kind::Other => Ok(Node::Other),
        Kind::Symlink => match dir.read_link(name) {
            Ok(t) => Ok(Node::Link { target: t.into_vec() }),
            Err(e) => w.unreadable(rel, &e.to_string()),
        },
        Kind::File => {
            let mut file = match dir.open_file(name) {
                Ok(f) => f,
                Err(e) => return w.unreadable(rel, &e.to_string()),
            };
            let mode = file.metadata().map_or(0, |m| m.mode() & 0o7777);
            // Streamed: a big file is hashed without being held (snap-3).
            let (mut hasher, mut kept, mut size, mut chunk) = (sha2::Sha256::new(), Vec::new(), 0u64, vec![0u8; 64 << 10]);
            loop {
                match file.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        hasher.update(&chunk[..n]);
                        if size <= FILE_LIMIT {
                            kept.extend_from_slice(&chunk[..n]);
                        }
                        size += n as u64;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return w.unreadable(rel, &e.to_string()),
                }
            }
            let sha = hex(&hasher.finalize());
            if size > FILE_LIMIT {
                return Ok(Node::File { mode, size, sha, big: true });
            }
            w.bytes += size;
            if let Some(store) = w.store {
                put_blob(store, &sha, &kept)
                    .map_err(|e| Fail::Refuse(Cause::NoCopy, format!("a copy of {} could not be kept ({e})", shown(rel))))?;
            }
            Ok(Node::File { mode, size, sha, big: false })
        }
    }
}

const PACKED_REFS: &str = "packed-refs";

/// Whether `rel` names a `packed-refs` file (in the git folder, or in a submodule's or worktree's).
fn is_packed(rel: &Path) -> bool {
    rel.file_name() == Some(OsStr::new(PACKED_REFS))
}

/// A `packed-refs` text split into what is the owner's and git's (every ref but the replace refs) and the replace refs
/// (each with the peeled line after it). Git packs and unpacks refs itself (`gc`, `pack-refs`, `fetch --prune`), so only
/// the replace refs are control: the other refs are the owner's data and are never put back.
fn split_replace(bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (mut kept, mut replace, mut peel) = (Vec::new(), Vec::new(), false);
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if gitguard::names_a_replace_ref(line) {
            replace.extend_from_slice(line);
            peel = true;
        } else if peel && line.starts_with(b"^") {
            replace.extend_from_slice(line);
            peel = false;
        } else {
            kept.extend_from_slice(line);
            peel = false;
        }
    }
    if replace.last().is_some_and(|b| *b != b'\n') {
        replace.push(b'\n');
    }
    (kept, replace)
}

/// The text of the `packed-refs` file `name`, at most [`gitguard::PACKED_REFS_LIMIT`] bytes; `None` when it is longer.
fn read_packed(dir: &Dir, name: &OsStr) -> std::io::Result<Option<(Vec<u8>, u32)>> {
    use std::os::unix::fs::MetadataExt as _;
    let mut file = dir.open_file(name)?;
    let mode = file.metadata()?.mode() & 0o7777;
    let mut bytes = Vec::new();
    (&mut file).take(gitguard::PACKED_REFS_LIMIT + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= gitguard::PACKED_REFS_LIMIT).then_some((bytes, mode)))
}

/// The node for a `packed-refs` file: its replace refs only; `None` when it holds none (it is then as good as absent).
fn packed_node(dir: &Dir, name: &OsStr, rel: &Path, w: &mut Walk<'_>) -> Result<Option<Node>, Fail> {
    let (bytes, _) = match read_packed(dir, name) {
        Ok(Some(got)) => got,
        Ok(None) if w.strict => {
            return Err(Fail::Refuse(
                Cause::TooBig,
                format!("{} is larger than the {} MiB Hangar looks through", shown(rel), gitguard::PACKED_REFS_LIMIT >> 20),
            ));
        }
        Ok(None) => {
            return Ok(Some(Node::File { mode: 0, size: gitguard::PACKED_REFS_LIMIT + 1, sha: "too-large".to_string(), big: true }));
        }
        Err(e) => return w.unreadable(rel, &e.to_string()).map(Some),
    };
    let (_, replace) = split_replace(&bytes);
    if replace.is_empty() {
        return Ok(None);
    }
    w.bytes += replace.len() as u64;
    let sha = hex(&sha2::Sha256::digest(&replace));
    if let Some(store) = w.store {
        put_blob(store, &sha, &replace)
            .map_err(|e| Fail::Refuse(Cause::NoCopy, format!("a copy of {} could not be kept ({e})", shown(rel))))?;
    }
    Ok(Some(Node::File { mode: 0, size: replace.len() as u64, sha, big: false }))
}

/// What the copy does with one name of a git folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Left {
    /// Recorded (and put back when it differs).
    Keep,
    /// Data git writes in ordinary use and never runs: not recorded.
    Skip,
    /// A folder of such data (`logs/`, `lfs/`, a folder of `refs/`): not recorded, but looked through for names that are
    /// not plain files or folders (a link there is written through by git), which are recorded like any control file.
    Data,
}

/// The most pseudo-ref (`HEAD`, `FETCH_HEAD`) text read to tell it is plain.
const PSEUDO_REF_LIMIT: u64 = 4 << 20;
/// The most names looked through in the folders of data of one repository (`logs/`, `lfs/`, `refs/`).
const DATA_ENTRIES: usize = 1_000_000;

fn is_hex_id(word: &[u8]) -> bool {
    matches!(word.len(), 40 | 64) && word.iter().all(u8::is_ascii_hexdigit)
}

/// Whether the text of a pseudo-ref `name` has the shape git writes: for `HEAD` one line, `ref: refs/...` or an object id;
/// for `*_HEAD` (`FETCH_HEAD` has several lines) lines that start with an object id or `ref: refs/`; no control character.
fn plain_pseudo_ref(name: &[u8], text: &[u8]) -> bool {
    if text.iter().any(|b| *b != b'\n' && *b != b'\t' && b.is_ascii_control()) {
        return false;
    }
    let lines: Vec<&[u8]> = text.split(|b| *b == b'\n').filter(|l| !l.is_empty()).collect();
    if name == b"HEAD" && lines.len() != 1 {
        return false;
    }
    lines.iter().all(|l| {
        let word = l.split(|b| *b == b' ' || *b == b'\t').next().unwrap_or_default();
        is_hex_id(word) || (l.starts_with(b"ref: refs/") && !l.windows(3).any(|w| w == b"/.."))
    })
}

/// Whether the regular file `name` in `dir` is plain: git writes it in ordinary use. A file with another hard link, or
/// whose text is not what git writes there, is not (#88 review, strict9-1).
fn plain_file(dir: &Dir, name: &OsStr, shaped: bool) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let Ok(file) = dir.open_file(name) else { return false };
    let Ok(meta) = file.metadata() else { return false };
    if !meta.is_file() || meta.nlink() != 1 {
        return false;
    }
    if !shaped {
        return true;
    }
    let mut text = Vec::new();
    if file.take(PSEUDO_REF_LIMIT + 1).read_to_end(&mut text).is_err() || text.len() as u64 > PSEUDO_REF_LIMIT {
        return false;
    }
    plain_pseudo_ref(name.as_bytes(), &text)
}

/// What the copy does with the name `name` of kind `kind` in the folder `dir`, which is `inner` inside its git folder
/// (a path from the root of that git folder: the main one, or one of a submodule or worktree, [`Walk::roots`]). The
/// names that are data git writes in ordinary use and never runs (see the module's text) are left out only where they
/// are that data: `objects/`, `refs/`, `logs/` and `lfs/` at the root of a git folder, and there only as the regular files
/// and folders git makes (anything else under such a name is a control file like the rest; strict9-1, strict9-3).
/// Nothing in `hooks/` is left out but its `*.sample` files, and nothing in `info/` is left out at all.
fn left_out(dir: &Dir, inner: &Path, name: &OsStr, kind: Kind) -> Left {
    let n = name.as_bytes();
    let data = |kind: Kind| match kind {
        Kind::File => Left::Skip,
        Kind::Dir => Left::Data,
        _ => Left::Keep,
    };
    let mut parts = inner.components().map(|c| c.as_os_str());
    match parts.next().and_then(OsStr::to_str) {
        Some(HOOKS) => {
            return if inner.as_os_str() == HOOKS && n.ends_with(b".sample") { Left::Skip } else { Left::Keep };
        }
        Some("info") => return Left::Keep,
        // The objects are data, but `objects/info/` holds the alternates.
        Some("objects") => return if parts.next().is_none() && n != b"info" { Left::Skip } else { Left::Keep },
        // The refs are data, but the replace refs change what git reads.
        Some("refs") => {
            return match parts.next() {
                Some(second) if second == "replace" => Left::Keep,
                Some(_) => data(kind),
                None if n == b"replace" => Left::Keep,
                None => data(kind),
            };
        }
        Some("logs" | "lfs") => return data(kind),
        Some(_) => return if kind == Kind::File && n.ends_with(b".lock") { Left::Skip } else { Left::Keep },
        None => {}
    }
    // At the root of a git folder.
    match n {
        b"logs" | b"lfs" if kind == Kind::Dir => Left::Data,
        b"HEAD" if kind == Kind::File && plain_file(dir, name, true) => Left::Skip,
        _ if kind == Kind::File && n.ends_with(b"_HEAD") && plain_file(dir, name, true) => Left::Skip,
        b"COMMIT_EDITMSG" | b"MERGE_MSG" | b"SQUASH_MSG" if kind == Kind::File && plain_file(dir, name, false) => Left::Skip,
        b"index" if kind == Kind::File => Left::Skip,
        _ if kind == Kind::File && n.ends_with(b".lock") => Left::Skip,
        _ => Left::Keep,
    }
}

const HOOKS: &str = "hooks";

/// A folder that cannot be read. In `hooks/` and `info/`, which hold control files only, it is a name that differs (it is
/// then removed whole and the owner's put back); anywhere else (`worktrees/`, `modules/`) the folder holds the owner's data
/// too, so it is never taken for a change that removes it: the look fails and says so.
fn unreadable_dir(rel: &Path, why: &str, w: &Walk<'_>) -> Result<Node, Fail> {
    if rel.components().any(|c| c.as_os_str() == HOOKS || c.as_os_str() == "info") {
        return w.unreadable(rel, why);
    }
    Err(Fail::Refuse(Cause::Unreadable, format!("{} cannot be read ({why})", shown(rel))))
}

/// Every name under the folder `root` of the git folder `g`, but the names [`left_out`].
fn walk_tree(g: &Dir, root: &Path, items: &mut BTreeMap<PathBuf, Node>, w: &mut Walk<'_>) -> Result<(), Fail> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(rel) = stack.pop() {
        let dir = match g.descend(&rel) {
            Ok(d) => d,
            Err(e) if absent(&e) => continue,
            // Data that git writes and the run locked: not looked through.
            Err(_) if inner_is_data(&w.inside(&rel).1) => continue,
            Err(e) => {
                let node = unreadable_dir(&rel, &e.to_string(), w)?;
                items.insert(rel, node);
                continue;
            }
        };
        let entries = match dir.entries() {
            Ok(entries) => entries,
            Err(_) if inner_is_data(&w.inside(&rel).1) => continue,
            Err(e) => {
                let node = unreadable_dir(&rel, &e.to_string(), w)?;
                items.insert(rel, node);
                continue;
            }
        };
        w.note_root(&rel, &entries);
        let (_, inner) = w.inside(&rel);
        for e in entries {
            let left = left_out(&dir, &inner, &e.name, e.kind);
            if left == Left::Skip {
                continue;
            }
            let child = rel.join(&e.name);
            if left == Left::Data {
                w.count_data()?;
                stack.push(child);
                continue;
            }
            // A folder of data that is read to find what is not plain data in it.
            if left == Left::Keep && inner_is_data(&inner) {
                w.count_data()?;
            } else {
                w.count()?;
            }
            let node = if e.kind == Kind::File && is_packed(&child) {
                match packed_node(&dir, &e.name, &child, w)? {
                    Some(n) => n,
                    // Holds no replace ref: as good as absent.
                    None => continue,
                }
            } else {
                node_of(&dir, &e.name, &child, e.kind, w)?
            };
            if node == Node::Dir {
                stack.push(child.clone());
            }
            items.insert(child, node);
        }
    }
    Ok(())
}

/// Whether the folder `inner` (inside its git folder) is one of data that is only looked through.
fn inner_is_data(inner: &Path) -> bool {
    let mut parts = inner.components().map(|c| c.as_os_str());
    match parts.next().and_then(OsStr::to_str) {
        Some("logs" | "lfs") => true,
        Some("refs") => parts.next().is_some_and(|second| second != "replace"),
        _ => false,
    }
}

/// What [`capture`] found: the names, the folders that passed a bound, and the bytes read.
type Captured = (BTreeMap<PathBuf, Node>, BTreeSet<PathBuf>, u64);

/// What is in the git folder `g` that matters: by path inside it. `over` holds the top-level names that passed a bound
/// (their names are left out of the answer), which only a look after the run can have.
fn capture(g: &Dir, store: Option<&Path>, strict: bool) -> Result<Captured, Fail> {
    let mut w = Walk::new(store, strict);
    let mut items = BTreeMap::new();
    let mut over = BTreeSet::new();
    let top = g.entries().map_err(|e| Fail::Refuse(Cause::Unreadable, format!("cannot be read ({e})")))?;
    for e in top {
        let left = left_out(g, Path::new(""), &e.name, e.kind);
        if left == Left::Skip {
            continue;
        }
        if !strict {
            (w.entries, w.bytes, w.data) = (0, 0, 0);
        }
        let rel = PathBuf::from(&e.name);
        if left == Left::Data {
            let mut got = BTreeMap::new();
            match walk_tree(g, &rel, &mut got, &mut w) {
                Ok(()) => items.extend(got),
                Err(Fail::Over) => {
                    over.insert(rel);
                }
                Err(e) => return Err(e),
            }
            continue;
        }
        w.count()?;
        let node = if e.kind == Kind::File && is_packed(&rel) {
            match packed_node(g, &e.name, &rel, &mut w)? {
                Some(n) => n,
                None => continue,
            }
        } else {
            node_of(g, &e.name, &rel, e.kind, &mut w)?
        };
        let is_dir = node == Node::Dir;
        items.insert(rel.clone(), node);
        if is_dir {
            let mut got = BTreeMap::new();
            match walk_tree(g, &rel, &mut got, &mut w) {
                Ok(()) => items.extend(got),
                Err(Fail::Over) => {
                    over.insert(rel);
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok((items, over, w.bytes))
}

/// The copy of the git folder at `path` (or the `.git` file or link there), its contents under `blobs`; the bytes it
/// holds. `Refuse` says what could not be kept.
fn snap_repo(path: &Path, blobs: PathBuf) -> Result<(RepoSnap, u64), (Cause, String)> {
    let said = |what: String| format!("{}: {what}", tidy(&path.to_string_lossy(), gitguard::NAME_SHOWN * 2));
    let why = |what: String| (Cause::Unreadable, said(what));
    let (Some(parent_path), Some(name)) = (path.parent(), path.file_name()) else { return Err(why("is not a git folder path".into())) };
    let parent = Dir::open_root(parent_path).map_err(|e| why(format!("its folder cannot be opened ({e})")))?;
    let parent_id = parent.id().ok();
    let (kind, _) = parent.stat(name).map_err(|e| why(format!("cannot be looked at ({e})")))?;
    let mut w = Walk::new(Some(&blobs), true);
    let top = match node_of(&parent, name, Path::new(""), kind, &mut w) {
        Ok(n) => n,
        Err(e) => return Err(refusal(&said, e)),
    };
    let (mut items, mut bytes, mut id) = (BTreeMap::new(), w.bytes, None);
    if top == Node::Dir {
        let g = parent.sub(name).map_err(|e| why(format!("cannot be opened ({e})")))?;
        id = g.id().ok();
        match capture(&g, Some(&blobs), true) {
            Ok((got, _, used)) => {
                items = got;
                bytes += used;
            }
            Err(e) => return Err(refusal(&said, e)),
        }
        // Durable: the copy is what a restore after a crash works from (#88 review, wiring8-2).
        sync_dir(&blobs);
    }
    let snap = RepoSnap { path: path.to_path_buf(), parent_id, id, top, items: items.into_iter().collect(), blobs };
    Ok((snap, bytes))
}

fn refusal(said: &dyn Fn(String) -> String, fail: Fail) -> (Cause, String) {
    let (cause, text) = fail.into_refusal();
    (cause, said(text))
}

/// Flush a folder's entries to the disk (best effort: the copy is checked again by the restore).
pub fn sync_dir(path: &Path) {
    let _ = std::fs::File::open(path).and_then(|d| d.sync_all());
}

/// The text of a kept file.
fn blob(snap: &RepoSnap, sha: &str) -> Option<Vec<u8>> {
    std::fs::read(snap.blobs.join(sha)).ok()
}

/// The folder a `.git` pointer (or a `commondir`) names, when it is one that exists.
fn pointed_at(snap: &RepoSnap) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let base = snap.path.parent().unwrap_or(Path::new("/"));
    let first = |bytes: &[u8]| String::from_utf8_lossy(bytes).lines().next().map(|l| l.trim().to_string());
    let target = match &snap.top {
        Node::File { sha, .. } => {
            blob(snap, sha).and_then(|b| first(&b)).and_then(|l| l.strip_prefix("gitdir:").map(|r| base.join(r.trim())))
        }
        Node::Link { target } => Some(base.join(OsStr::from_bytes(target))),
        _ => None,
    };
    out.extend(target);
    if let Some((_, Node::File { sha, .. })) = snap.items.iter().find(|(p, _)| p == Path::new("commondir")) {
        out.extend(blob(snap, sha).and_then(|b| first(&b)).map(|l| snap.path.join(l)));
    }
    out.into_iter().filter_map(|p| std::fs::canonicalize(p).ok()).filter(|p| p.is_dir()).collect()
}

/// Whether a folder that could not be read must stop the run: it is the owner's (they, or the run as them, can open it up)
/// or the owner can write in it, so git folders in it cannot be left unlooked.
fn must_be_readable(path: &Path, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let Ok(meta) = std::fs::symlink_metadata(path) else { return true };
    meta.uid() == uid || rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok()
}

/// The look before a run over `dir`: the git folders in it, the folders it could not read that the run cannot write
/// either, and the copy of the control files of each git folder (and of what its pointers name) in `store`.
pub fn take(dir: &Path, store: &Path, limit: usize, budget: Duration) -> Result<Before, BeforeError> {
    take_as(dir, store, limit, budget, rustix::process::geteuid().as_raw())
}

/// [`take`] for the user `uid`.
pub fn take_as(dir: &Path, store: &Path, limit: usize, budget: Duration, uid: u32) -> Result<Before, BeforeError> {
    take_within(dir, store, limit, budget, uid, MAX_REPOS, TOTAL_BYTES)
}

/// [`take_as`] with the most repositories and bytes given.
fn take_within(
    dir: &Path,
    store: &Path,
    limit: usize,
    budget: Duration,
    uid: u32,
    max_repos: usize,
    max_total: u64,
) -> Result<Before, BeforeError> {
    let (found, unread) = crate::confinement::git_dirs_under_skipping(dir, limit, budget).map_err(|stop| {
        let shown = tidy(&dir.to_string_lossy(), gitguard::NAME_SHOWN * 2);
        match stop {
            Stop::Entries(n) => BeforeError::new(
                Cause::TooMany,
                format!("{shown} holds more than {n} entries, more than Hangar looks through for git folders before a run, so it cannot tell which git folders are in it. The run was not started"),
            ),
            Stop::Time => BeforeError::new(
                Cause::TooMany,
                format!("looking through {shown} for git folders took longer than {} seconds, so Hangar cannot tell which git folders are in it. The run was not started", budget.as_secs()),
            ),
            Stop::Unreadable => BeforeError::new(
                Cause::Unreadable,
                format!("a folder or name in {shown} could not be read, so Hangar cannot tell which git folders are in it. The run was not started"),
            ),
        }
    })?;
    let mut skipped = Vec::new();
    for p in unread {
        if must_be_readable(&p, uid) {
            return Err(BeforeError::new(
                Cause::Unreadable,
                format!(
                    "{} is inside a folder this automation may write, and Hangar cannot read it, so it cannot tell which git folders are in it. The run was not started",
                    tidy(&p.to_string_lossy(), gitguard::NAME_SHOWN * 2),
                ),
            ));
        }
        skipped.push(p);
    }
    let folders: GitFolders = found.iter().map(|p| (p.clone(), gitguard::folder_id(p))).collect();
    let mut snaps: Vec<RepoSnap> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut total = 0u64;
    let mut work: Vec<(PathBuf, u8)> = found.into_iter().map(|p| (p, 0)).collect();
    work.reverse();
    while let Some((path, depth)) = work.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        if snaps.len() >= max_repos {
            return Err(BeforeError::new(
                Cause::TooMany,
                format!(
                    "there are more than {max_repos} git folders (or folders their pointers name) in the folders this automation may write, so Hangar cannot guard them. The run was not started"
                ),
            ));
        }
        let (snap, bytes) = snap_repo(&path, store.join(snaps.len().to_string())).map_err(|(cause, why)| {
            BeforeError::new(
                cause,
                format!(
                    "the git folder {why}. Hangar keeps a copy of a repository's control files (config, hooks, info, worktrees, modules and the rest) before a run, to put them back if the run changes them, and cannot. The run was not started"
                ),
            )
        })?;
        total += bytes;
        if total > max_total {
            return Err(BeforeError::new(
                Cause::TooBig,
                format!(
                    "the control files of the git folders in the folders this automation may write are over {} MiB in all, more than Hangar keeps a copy of. The run was not started",
                    max_total >> 20
                ),
            ));
        }
        if depth < POINTER_DEPTH {
            work.extend(pointed_at(&snap).into_iter().map(|p| (p, depth + 1)));
        }
        snaps.push(snap);
    }
    Ok(Before { folders, skipped, snaps })
}

/// How a name differs from the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum How {
    Added,
    Removed,
    Changed,
}

/// Whose change the words of a [`Restored`] speak of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Voice {
    /// Put back at the end of the run: what the run changed.
    Run,
    /// Put back when no run was writing: what differs may be the owner's own.
    Later,
    /// Only looked at.
    Look,
}

/// What [`restore`] found and did for one git folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Restored {
    pub repo: PathBuf,
    /// What differed from the copy, and was put back.
    pub changes: Vec<(PathBuf, How)>,
    /// What could not be put back.
    pub failed: Vec<String>,
    /// What cannot be put back because no copy was kept (a file over [`FILE_LIMIT`]): the run's version was moved into
    /// quarantine and the owner's is not back. Said, but nothing a retry could change, so it never keeps a re-settle going.
    pub not_restored: Vec<String>,
    /// The repository is no longer at its path (or is another folder there): why. It is not looked for elsewhere.
    pub gone: Option<String>,
    /// Where the run's version of what it changed is kept.
    pub kept_in: Option<PathBuf>,
    /// Folders the restore set aside by renaming (a folder where a `.git` file was): their identity.
    pub moved: Vec<FolderId>,
}

impl Restored {
    fn of(snap: &RepoSnap, kept_in: &Path) -> Self {
        Self { repo: snap.path.clone(), kept_in: Some(kept_in.to_path_buf()), ..Self::default() }
    }

    /// Nothing differed and nothing is wrong.
    pub fn is_quiet(&self) -> bool {
        self.changes.is_empty() && self.failed.is_empty() && self.gone.is_none() && self.not_restored.is_empty()
    }

    /// In words, for the tripwire: what was put back, what could not be, and where the run's version is kept. Every name
    /// is the run's text: cleaned and cut ([`tidy`]), and the whole is bounded.
    pub fn describe(&self) -> String {
        self.words(Voice::Run)
    }

    /// [`Restored::describe`] for a restore made when no run was writing (at startup, or on a later pass): the difference
    /// may be the owner's own change made since the run started, so it does not say the run did it, and it says where the
    /// version that was replaced is kept (#88 review, wiring9-4).
    pub fn describe_later(&self) -> String {
        self.words(Voice::Later)
    }

    /// [`Restored::describe`] for a look that changed nothing ([`restore`] with `apply` false): what differs.
    pub fn describe_unrestored(&self) -> String {
        self.words(Voice::Look)
    }

    fn words(&self, voice: Voice) -> String {
        let put_back = voice != Voice::Look;
        let mut parts = Vec::new();
        if !self.changes.is_empty() {
            let list: Vec<String> = self
                .changes
                .iter()
                .take(SHOWN)
                .map(|(p, how)| {
                    let word = match how {
                        How::Added => "added",
                        How::Removed => "removed",
                        How::Changed => "changed",
                    };
                    format!("{word} {}", if p.as_os_str().is_empty() { "the .git entry".to_string() } else { shown(p) })
                })
                .collect();
            let more = self.changes.len().saturating_sub(SHOWN);
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            if voice == Voice::Later {
                let kept = self.kept_in.as_ref().map_or(String::new(), |q| {
                    format!(
                        "; the version that was replaced is kept in {} (copy it back if it was your own change)",
                        tidy(&q.to_string_lossy(), gitguard::NAME_SHOWN * 2)
                    )
                });
                parts.push(format!(
                    "its control files differed from what they were when the run started, and were put back while no run was writing ({}{more}). This may be a change you made yourself since the run started{kept}",
                    list.join(", ")
                ));
            } else if put_back {
                let kept = self.kept_in.as_ref().map_or(String::new(), |q| {
                    format!("; the run's version of each is kept in {}", tidy(&q.to_string_lossy(), gitguard::NAME_SHOWN * 2))
                });
                parts.push(format!(
                    "it was there before the run, and what the run changed in its control files was restored to what it was ({}{more}){kept}",
                    list.join(", ")
                ));
            } else {
                parts.push(format!(
                    "it was there before the run, and its control files differ from what they were then ({}{more})",
                    list.join(", ")
                ));
            }
        }
        if let Some(gone) = &self.gone {
            parts.push(format!(
                "it was there before the run and {}: check where it went before running git there",
                tidy(gone, gitguard::NAME_SHOWN * 2)
            ));
        }
        if !self.not_restored.is_empty() {
            let list: Vec<String> = self.not_restored.iter().take(SHOWN).map(|f| shown(Path::new(f))).collect();
            let more = self.not_restored.len().saturating_sub(SHOWN);
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            parts.push(format!(
                "{}{more} was larger than the {} KiB Hangar keeps a copy of, so what the run did to it was NOT undone: {}; check it before running git there",
                list.join(", "),
                FILE_LIMIT >> 10,
                match voice {
                    Voice::Run => "the run's version was moved into quarantine and the owner's is not back",
                    Voice::Later => "the version found was moved into quarantine and the earlier one is not back",
                    Voice::Look => "it differs from what it was",
                },
            ));
        }
        if !self.failed.is_empty() {
            let list: Vec<String> = self.failed.iter().take(SHOWN).map(|f| tidy(f, gitguard::NAME_SHOWN * 2)).collect();
            parts.push(format!("could not be put back, so do not run git in it: {}", list.join("; ")));
        }
        tidy(&parts.join(". "), gitguard::TEXT_SHOWN * 2)
    }
}

/// The run's version of what it changed, kept outside every grant: one file per name (its text, or a link's target),
/// and an index saying which is which.
struct Keep<'a> {
    dir: &'a Path,
    made: bool,
}

impl Keep<'_> {
    fn put(&mut self, rel: &Path, node: &Node, from: Option<(&Dir, &OsStr)>) {
        let (kind, body) = match node {
            Node::File { .. } => {
                // Streamed whole: what the run left is the evidence, however large.
                if let Some(mut file) = from.and_then(|(dir, name)| dir.open_file(name).ok()) {
                    self.put_stream(rel, "file", &mut file);
                } else {
                    self.put_bytes(rel, "file", &[]);
                }
                return;
            }
            Node::Link { target } => ("link", target.clone()),
            Node::Dir => ("folder", Vec::new()),
            Node::Other => ("other", Vec::new()),
            Node::Unreadable => ("unreadable", Vec::new()),
        };
        self.put_bytes(rel, kind, &body);
    }

    fn put_stream(&mut self, rel: &Path, kind: &str, from: &mut dyn std::io::Read) {
        self.put_with(rel, kind, |f| std::io::copy(from, f).map(|_| ()));
    }

    fn put_bytes(&mut self, rel: &Path, kind: &str, body: &[u8]) {
        self.put_with(rel, kind, |f| f.write_all(body));
    }

    fn put_with(&mut self, rel: &Path, kind: &str, write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>) {
        use std::os::unix::fs::OpenOptionsExt as _;
        if !self.made {
            if crate::private_dir(self.dir).is_err() {
                return;
            }
            self.made = true;
        }
        for n in 0..10_000 {
            let file = self.dir.join(n.to_string());
            if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file) {
                let _ = write(&mut f);
                let index = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(self.dir.join("index.txt"));
                if let Ok(mut index) = index {
                    let _ = writeln!(index, "{n}\t{kind}\t{}", rel.to_string_lossy().escape_debug());
                }
                return;
            }
        }
    }
}

/// The names of `rel` from the git folder down, as (parent folder path, name).
fn split(rel: &Path) -> (PathBuf, OsString) {
    (rel.parent().map(Path::to_path_buf).unwrap_or_default(), rel.file_name().map(OsStr::to_os_string).unwrap_or_default())
}

/// Put back the control files of the git folder `snap` that the run changed, keeping the run's version in `kept_in`;
/// `tag` names a folder that has to be set aside. With `apply` false nothing is changed: it only says what differs.
/// See the module's text.
pub fn restore(snap: &RepoSnap, kept_in: &Path, tag: &str, apply: bool) -> Restored {
    let mut out = Restored::of(snap, kept_in);
    let (Some(parent_path), Some(name)) = (snap.path.parent(), snap.path.file_name()) else {
        out.gone = Some("has no folder to be in".to_string());
        return out;
    };
    let parent = match Dir::open_root(parent_path) {
        Ok(p) => p,
        Err(e) if absent(&e) => {
            out.gone = Some("is no longer in its folder (the folder is gone)".to_string());
            return out;
        }
        Err(e) => {
            out.failed.push(format!("its folder cannot be opened ({e})"));
            return out;
        }
    };
    if parent.id().ok() != snap.parent_id {
        out.gone = Some("is no longer in its folder (another folder is at that path now)".to_string());
        return out;
    }
    if snap.is_pointer() {
        restore_pointer(snap, &parent, name, kept_in, tag, apply, &mut out);
    } else if snap.top == Node::Dir {
        restore_folder(snap, &parent, name, kept_in, apply, &mut out);
    }
    out
}

/// A `.git` file or link: its text is put back.
fn restore_pointer(snap: &RepoSnap, parent: &Dir, name: &OsStr, kept_in: &Path, tag: &str, apply: bool, out: &mut Restored) {
    let mut keep = Keep { dir: kept_in, made: false };
    let mut w = Walk::new(None, false);
    let now = match parent.stat(name) {
        Err(e) if absent(&e) => None,
        Err(e) => {
            out.failed.push(format!("cannot be looked at ({e})"));
            return;
        }
        Ok((kind, _)) => Some((kind, node_of(parent, name, Path::new(""), kind, &mut w).unwrap_or(Node::Unreadable))),
    };
    let how = match &now {
        None => How::Removed,
        Some((_, n)) if *n == snap.top => return,
        Some(_) => How::Changed,
    };
    if !apply {
        out.changes.push((PathBuf::new(), how));
        return;
    }
    if let Some((kind, node)) = &now {
        keep.put(Path::new(""), node, Some((parent, name)));
        // A folder where the pointer was: renamed aside whole (it is the run's), so the pointer can be put back.
        if *kind == Kind::Dir {
            if let Ok(id) = parent.sub(name).and_then(|d| d.id()) {
                out.moved.push(id);
            }
            if let Err(e) = gitguard::set_aside_name(parent, name, tag) {
                out.failed.push(format!("a folder where the pointer was could not be set aside ({e})"));
                return;
            }
        }
    }
    let put = match &snap.top {
        Node::File { mode, sha, .. } => match blob(snap, sha) {
            Some(bytes) => parent.replace_with_file(name, &bytes, *mode),
            None => Err(std::io::Error::other("its kept copy cannot be read")),
        },
        Node::Link { target } => parent.replace_with_link(name, OsStr::from_bytes(target)),
        _ => Ok(()),
    };
    match put {
        Ok(()) => out.changes.push((PathBuf::new(), how)),
        Err(e) => out.failed.push(format!("the pointer could not be put back ({e})")),
    }
}

/// A git folder: what differs in its control files is put back.
fn restore_folder(snap: &RepoSnap, parent: &Dir, name: &OsStr, kept_in: &Path, apply: bool, out: &mut Restored) {
    let g = match parent.stat(name) {
        Err(e) if absent(&e) => {
            out.gone = Some("is no longer at its path".to_string());
            return;
        }
        Err(e) => {
            out.failed.push(format!("cannot be looked at ({e})"));
            return;
        }
        Ok((Kind::Dir, _)) => match parent.sub(name) {
            Ok(g) => g,
            // The run locked it: its owner's access is given back, without following a link.
            Err(e) if apply && e.kind() == std::io::ErrorKind::PermissionDenied => {
                match parent.unlock_sub(name).and_then(|()| parent.sub(name)) {
                    Ok(g) => {
                        out.changes.push((PathBuf::new(), How::Changed));
                        g
                    }
                    Err(e) => {
                        out.failed.push(format!("cannot be opened ({e})"));
                        return;
                    }
                }
            }
            Err(e) => {
                out.failed.push(format!("cannot be opened ({e})"));
                return;
            }
        },
        Ok(_) => {
            out.gone = Some("is a file or a link at its path now, not the folder it was".to_string());
            return;
        }
    };
    if g.id().ok() != snap.id {
        out.gone = Some("is another folder at its path now (it is judged as a new repository)".to_string());
        return;
    }
    let (mut now, over, _) = match capture(&g, None, false) {
        Ok(got) => got,
        Err(e) => {
            out.failed.push(format!("its control files could not be looked through ({})", e.into_refusal().1));
            return;
        }
    };
    let was: BTreeMap<&Path, &Node> = snap.items.iter().map(|(p, n)| (p.as_path(), n)).collect();
    let mut keep = Keep { dir: kept_in, made: false };
    // A control-only folder that passed a bound is replaced whole. Any other top-level name that passed one (`worktrees`,
    // `modules`) holds the owner's data too: it is never removed whole, and is said.
    for root in &over {
        now.remove(root);
        if root != Path::new(HOOKS) && root != Path::new("info") {
            out.failed.push(format!("{} holds more control files than Hangar puts back, so it was not checked", shown(root)));
            continue;
        }
        out.changes.push((root.clone(), How::Changed));
        if !apply {
            continue;
        }
        let (up, leaf) = split(root);
        let gone = g.descend(&up).and_then(|d| {
            if let Ok((kind, _)) = d.stat(&leaf) {
                let node = if kind == Kind::Dir { Node::Dir } else { Node::Other };
                keep.put(root, &node, None);
            }
            d.remove_tree(&leaf)
        });
        if let Err(e) = gone {
            if !absent(&e) {
                out.failed.push(format!("{} could not be replaced ({e})", shown(root)));
            }
        }
    }
    let in_over = |p: &Path| over.iter().any(|o| p.starts_with(o));
    let mut remove: Vec<(PathBuf, Node)> = Vec::new();
    let mut create: Vec<(PathBuf, Node)> = Vec::new();
    for (p, n) in &now {
        // The replace refs of a packed-refs are rewritten in place: git owns the rest of the file.
        if is_packed(p)
            && matches!(n, Node::File { sha, .. } if sha != "too-large")
            && was.get(p.as_path()).is_none_or(|w| matches!(w, Node::File { .. }))
        {
            if was.get(p.as_path()) != Some(&n) {
                out.changes.push((p.clone(), if was.contains_key(p.as_path()) { How::Changed } else { How::Added }));
                if apply {
                    fix_packed_refs(snap, &g, p, was.get(p.as_path()).copied(), &mut keep, out);
                }
            }
            continue;
        }
        if is_packed(p) && matches!(n, Node::File { sha, .. } if sha == "too-large") {
            out.failed.push("its packed-refs is larger than Hangar looks through, so it was not checked".to_string());
            continue;
        }
        match was.get(p.as_path()) {
            Some(w) if *w == n => {}
            // No copy was kept of a big file: the run's version goes into quarantine, and it is said (snap-3).
            Some(Node::File { big: true, .. }) => {
                out.changes.push((p.clone(), How::Changed));
                out.not_restored.push(p.to_string_lossy().into_owned());
                remove.push((p.clone(), n.clone()));
            }
            Some(w) => {
                out.changes.push((p.clone(), How::Changed));
                // A name is replaced in place, unless a folder is in the way (or is to be made in its place).
                if (**w == Node::Dir) != (*n == Node::Dir) {
                    remove.push((p.clone(), n.clone()));
                } else if let Some(up) = g.descend(&split(p).0).ok().filter(|_| apply) {
                    keep.put(p, n, Some((&up, &split(p).1)));
                }
                create.push((p.clone(), (*w).clone()));
            }
            None => {
                out.changes.push((p.clone(), How::Added));
                remove.push((p.clone(), n.clone()));
            }
        }
    }
    for (p, w) in &was {
        if now.contains_key(*p) {
            continue;
        }
        if !in_over(p) {
            out.changes.push((p.to_path_buf(), How::Removed));
        }
        if matches!(w, Node::File { big: true, sha, .. } if sha != "too-large") && !in_over(p) {
            out.not_restored.push(p.to_string_lossy().into_owned());
            continue;
        }
        // A packed-refs the run left with no replace ref is still the owner's file with their other refs: the owner's
        // replace refs are added to what is there, the file is never written from the copy alone (strict9-2).
        if is_packed(p)
            && matches!(w, Node::File { .. })
            && g.descend(&split(p).0).and_then(|d| d.stat(&split(p).1)).is_ok_and(|(k, _)| k == Kind::File)
        {
            if apply {
                fix_packed_refs(snap, &g, p, Some(*w), &mut keep, out);
            }
            continue;
        }
        create.push((p.to_path_buf(), (*w).clone()));
    }
    if !apply {
        out.changes.sort();
        out.changes.dedup();
        return;
    }
    // Deepest first: a folder is removed after what was in it.
    remove.sort_by_key(|(p, _)| std::cmp::Reverse(p.components().count()));
    for (p, n) in &remove {
        let (up, leaf) = split(p);
        let parent = match g.descend(&up) {
            Ok(d) => d,
            // Under a name that is no folder any more: it goes with its parent.
            Err(e) if absent(&e) => continue,
            Err(e) => {
                out.failed.push(format!("{} could not be reached ({e})", shown(p)));
                continue;
            }
        };
        keep.put(p, n, Some((&parent, &leaf)));
        if let Err(e) = parent.remove_tree(&leaf) {
            if !absent(&e) {
                out.failed.push(format!("{} could not be removed ({e})", shown(p)));
            }
        }
    }
    // Shallowest first: a folder is made before what goes in it.
    create.sort_by_key(|(p, _)| p.components().count());
    for (p, n) in &create {
        let (up, leaf) = split(p);
        let parent = match g.descend(&up) {
            Ok(d) => d,
            Err(e) => {
                out.failed.push(format!("{} could not be put back ({e})", shown(p)));
                continue;
            }
        };
        let put = match n {
            Node::Dir => parent.make_dir(&leaf).or_else(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { Ok(()) } else { Err(e) }),
            Node::File { mode, sha, .. } => match blob(snap, sha) {
                // A packed-refs is kept by its replace refs only: its own mode is not kept.
                Some(bytes) => parent.replace_with_file(&leaf, &bytes, if is_packed(p) { 0o644 } else { *mode }),
                None => Err(std::io::Error::other("its kept copy cannot be read")),
            },
            Node::Link { target } => parent.replace_with_link(&leaf, OsStr::from_bytes(target)),
            Node::Other | Node::Unreadable => Err(std::io::Error::other("a pipe or a device cannot be made again")),
        };
        if let Err(e) = put {
            out.failed.push(format!("{} could not be put back ({e})", shown(p)));
        }
    }
    out.changes.sort();
    out.changes.dedup();
}

/// Take the replace refs the run made out of its `packed-refs` (kept in the quarantine) and put the owner's back; every
/// other ref stays as git has it.
fn fix_packed_refs(snap: &RepoSnap, g: &Dir, rel: &Path, was: Option<&Node>, keep: &mut Keep<'_>, out: &mut Restored) {
    let (up, name) = split(rel);
    let mut done = || -> std::io::Result<()> {
        let dir = g.descend(&up)?;
        let (bytes, mode) = read_packed(&dir, &name)?.ok_or_else(|| std::io::Error::other("it is too large"))?;
        let (mut text, replace) = split_replace(&bytes);
        if !replace.is_empty() {
            keep.put_bytes(rel, "replace refs", &replace);
        }
        if let Some(Node::File { sha, .. }) = was {
            // The owner's lines start on a line of their own, whatever the run left at the end of the text.
            if !text.is_empty() && !text.ends_with(b"\n") {
                text.push(b'\n');
            }
            text.extend(blob(snap, sha).ok_or_else(|| std::io::Error::other("its kept copy cannot be read"))?);
        }
        dir.replace_with_file(&name, &text, mode)
    };
    if let Err(e) = done() {
        out.failed.push(format!("the replace refs in packed-refs could not be put back ({e})"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    const T: Duration = Duration::from_secs(10);
    const PLAIN: &str = "[core]\n\tfilemode = true\n";

    /// A git folder shaped like one, with a config; its path.
    fn repo(at: &Path, config: &str) -> PathBuf {
        let git = at.join(".git");
        for d in ["hooks", "objects", "refs"] {
            std::fs::create_dir_all(git.join(d)).expect("mkdir");
        }
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").expect("w");
        std::fs::write(git.join("config"), config).expect("w");
        git
    }

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text).expect("w");
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).expect("read")
    }

    struct Rig {
        _t: tempfile::TempDir,
        ws: PathBuf,
        store: PathBuf,
        kept: PathBuf,
    }

    fn rig() -> Rig {
        let t = tempfile::tempdir().expect("tempdir");
        let base = hangar_core::paths::real(t.path());
        let ws = base.join("ws");
        std::fs::create_dir_all(&ws).expect("mkdir");
        Rig { ws, store: base.join("control"), kept: base.join("kept"), _t: t }
    }

    impl Rig {
        fn take(&self) -> Before {
            take(&self.ws, &self.store, 100_000, T).expect("taken")
        }

        fn snap_of(&self, before: &Before, git: &Path) -> RepoSnap {
            before.snaps.iter().find(|s| s.path == git).cloned().unwrap_or_else(|| panic!("no copy of {}", git.display()))
        }

        fn restore(&self, snap: &RepoSnap) -> Restored {
            restore(snap, &self.kept, "r1", true)
        }
    }

    fn names(r: &Restored) -> Vec<(String, How)> {
        r.changes.iter().map(|(p, h)| (p.to_string_lossy().to_string(), *h)).collect()
    }

    fn read_lossy(p: &Path) -> String {
        String::from_utf8_lossy(&std::fs::read(p).unwrap_or_default()).into_owned()
    }

    /// The copy keeps what git reads configuration, hooks, objects and history from (a hook sample is no hook), the pointers
    /// of a worktree with the folders they name, and keeps each outside the folder looked through.
    #[test]
    fn the_copy_holds_the_control_files_and_follows_pointers() {
        let rig = rig();
        let main = repo(&rig.ws.join("main"), PLAIN);
        put(&main.join("hooks/pre-commit"), "mine\n");
        std::fs::set_permissions(main.join("hooks/pre-commit"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        put(&main.join("hooks/pre-push.sample"), "sample\n");
        put(&main.join("info/exclude"), "target\n");
        put(&main.join("objects/info/alternates"), "/elsewhere\n");
        put(&main.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n2222 refs/replace/3333\n^4444\n");
        symlink("../x", main.join("hooks/linked")).expect("link");
        let admin = main.join("worktrees/w");
        put(&admin.join("commondir"), "../..\n");
        put(&admin.join("gitdir"), "/somewhere/.git\n");
        let wt = rig.ws.join("wt");
        put(&wt.join(".git"), &format!("gitdir: {}\n", admin.display()));
        let via_link = rig.ws.join("via-link");
        std::fs::create_dir_all(&via_link).expect("mkdir");
        symlink(&main, via_link.join(".git")).expect("link");
        let before = rig.take();
        assert_eq!(before.folders.len(), 3);
        let snap = rig.snap_of(&before, &main);
        let keys: Vec<String> = snap.items.iter().map(|(p, _)| p.to_string_lossy().to_string()).collect();
        for want in [
            "config",
            "hooks",
            "hooks/pre-commit",
            "hooks/linked",
            "info",
            "info/exclude",
            "objects",
            "objects/info",
            "objects/info/alternates",
            "refs",
            "packed-refs",
        ] {
            assert!(keys.iter().any(|k| k == want), "{want}: {keys:?}");
        }
        assert!(!keys.iter().any(|k| k.ends_with(".sample") || k == "HEAD"), "{keys:?}");
        let item = |name: &str| snap.items.iter().find(|(p, _)| p == Path::new(name)).map(|(_, n)| n.clone());
        assert!(matches!(item("hooks/pre-commit"), Some(Node::File { mode, .. }) if mode & 0o111 != 0));
        assert!(matches!(item("hooks/linked"), Some(Node::Link { target }) if target == b"../x"));
        // Only the replace refs of a packed-refs are control, with their peeled line.
        let Some(Node::File { sha, size, .. }) = item("packed-refs") else { panic!("no packed-refs") };
        assert_eq!(blob(&snap, &sha).expect("blob"), b"2222 refs/replace/3333\n^4444\n");
        assert_eq!(size, 29);
        // The pointer, the folder it names and that folder's commondir are all kept; so is a link `.git`.
        assert!(rig.snap_of(&before, &wt.join(".git")).is_pointer());
        let paths: Vec<&PathBuf> = before.snaps.iter().map(|s| &s.path).collect();
        assert!(before.snaps.iter().any(|s| s.path == admin.canonicalize().expect("real")), "{paths:?}");
        assert!(rig.snap_of(&before, &via_link.join(".git")).is_pointer());
        // The copies are outside the folder looked through, and not runnable.
        assert!(snap.blobs.starts_with(&rig.store) && !snap.blobs.starts_with(&rig.ws));
        for f in std::fs::read_dir(&snap.blobs).expect("ls") {
            assert_eq!(f.expect("e").metadata().expect("m").permissions().mode() & 0o111, 0);
        }
        // A copy survives a round trip through a record.
        let json = serde_json::to_string(&before.snaps).expect("json");
        let back: Vec<RepoSnap> = serde_json::from_str(&json).expect("back");
        assert_eq!(back, before.snaps);
    }

    /// r7-2, r7-3: whatever the run changes in a control file of a repository that was there is put back; the second look
    /// finds nothing; the run's version is kept.
    #[test]
    fn what_the_run_changed_in_a_repository_that_was_there_is_put_back() {
        let rig = rig();
        let lfs = "[filter \"lfs\"]\n\tclean = git-lfs clean -- %f\n";
        let git = repo(&rig.ws.join("a"), lfs);
        put(&git.join("hooks/pre-commit"), "mine\n");
        std::fs::set_permissions(git.join("hooks/pre-commit"), std::fs::Permissions::from_mode(0o644)).expect("chmod");
        put(&git.join("hooks/pre-push"), "mine too\n");
        put(&git.join("info/attributes"), "*.bin filter=lfs\n");
        put(&git.join("objects/info/alternates"), "/owners\n");
        let before = rig.take();
        let snap = rig.snap_of(&before, &git);
        // Every kind of change at once.
        put(&git.join("config"), "[core]\n\tfsmonitor = touch /tmp/x\n");
        put(&git.join("hooks/pre-commit"), "planted\n");
        std::fs::set_permissions(git.join("hooks/pre-commit"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::fs::remove_file(git.join("hooks/pre-push")).expect("rm");
        put(&git.join("hooks/post-merge"), "new\n");
        put(&git.join("hooks/nested/deeper/x"), "new\n");
        put(&git.join("info/grafts"), "a b\n");
        put(&git.join("refs/replace/abc"), "def\n");
        put(&git.join("config.worktree"), "[core]\n");
        put(&git.join("commondir"), "../x\n");
        put(&git.join("gitdir"), "/x\n");
        std::fs::remove_file(git.join("objects/info/alternates")).expect("rm");
        symlink("/attacker", git.join("objects/info/alternates")).expect("link");
        std::fs::remove_dir_all(git.join("info")).expect("rm");
        symlink("/attacker/info", git.join("info")).expect("link");
        let r = rig.restore(&snap);
        assert!(r.failed.is_empty() && r.gone.is_none(), "{r:?}");
        let got = names(&r);
        for want in [
            ("config", How::Changed),
            ("hooks/pre-commit", How::Changed),
            ("hooks/pre-push", How::Removed),
            ("hooks/post-merge", How::Added),
            ("hooks/nested", How::Added),
            ("hooks/nested/deeper/x", How::Added),
            ("refs/replace", How::Added),
            ("refs/replace/abc", How::Added),
            ("config.worktree", How::Added),
            ("commondir", How::Added),
            ("gitdir", How::Added),
            ("objects/info/alternates", How::Changed),
            ("info", How::Changed),
            ("info/attributes", How::Removed),
        ] {
            assert!(got.iter().any(|g| g.0 == want.0 && g.1 == want.1), "{want:?} not in {got:?}");
        }
        assert_eq!(read(&git.join("config")), lfs);
        assert_eq!(read(&git.join("hooks/pre-commit")), "mine\n");
        assert_eq!(git.join("hooks/pre-commit").metadata().expect("m").permissions().mode() & 0o777, 0o644, "the mode too");
        assert_eq!(read(&git.join("hooks/pre-push")), "mine too\n");
        assert!(!git.join("hooks/post-merge").exists() && !git.join("hooks/nested").exists() && !git.join("refs/replace").exists());
        for gone in ["info/grafts", "config.worktree", "commondir", "gitdir"] {
            assert!(!git.join(gone).exists(), "{gone}");
        }
        assert!(git.join("info").is_dir() && !git.join("info").is_symlink() && read(&git.join("info/attributes")) == "*.bin filter=lfs\n");
        assert_eq!(read(&git.join("objects/info/alternates")), "/owners\n");
        // The run's version is kept outside the grant, and the index says what each is.
        let index = read(&rig.kept.join("index.txt"));
        assert!(index.contains("file\tconfig") && index.contains("file\thooks/post-merge") && index.contains("link\tinfo"), "{index}");
        let kept: Vec<String> = std::fs::read_dir(&rig.kept).expect("ls").map(|e| read_lossy(&e.expect("e").path())).collect();
        assert!(kept.iter().any(|k| k.contains("fsmonitor")) && kept.iter().any(|k| k == "planted\n"), "{kept:?}");
        // Looked at again: nothing differs.
        assert!(rig.restore(&snap).is_quiet());
        assert!(r.describe().contains("restored") && r.describe().contains("kept in"), "{}", r.describe());
    }

    /// r7-3: a folder moved away, edited and moved back is the same inode: its content is compared, not its identity.
    #[test]
    fn a_folder_moved_away_and_back_is_compared_by_content() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        let snap = rig.snap_of(&rig.take(), &git);
        let away = rig.ws.join("away");
        std::fs::rename(&git, &away).expect("away");
        put(&away.join("hooks/pre-push"), "x\n");
        std::fs::rename(&away, &git).expect("back");
        let r = rig.restore(&snap);
        assert_eq!(names(&r), [("hooks/pre-push".to_string(), How::Added)], "{r:?}");
        assert!(!git.join("hooks/pre-push").exists());
    }

    /// A folder that is another one at the path (the run deleted and made it again), gone, or turned into a file or a link
    /// is reported and never looked for elsewhere.
    #[test]
    fn a_repository_that_is_gone_or_another_folder_is_said_and_not_looked_for() {
        let rig = rig();
        let (a, b, c, d) = (
            repo(&rig.ws.join("a"), PLAIN),
            repo(&rig.ws.join("b"), PLAIN),
            repo(&rig.ws.join("c"), PLAIN),
            repo(&rig.ws.join("d"), PLAIN),
        );
        let before = rig.take();
        let snaps: Vec<RepoSnap> = [&a, &b, &c, &d].iter().map(|g| rig.snap_of(&before, g)).collect();
        std::fs::remove_dir_all(&a).expect("rm");
        std::fs::remove_dir_all(&b).expect("rm");
        repo(&rig.ws.join("b"), "[core]\n\tfsmonitor = x\n");
        std::fs::remove_dir_all(&c).expect("rm");
        put(&c, "gitdir: /x\n");
        std::fs::remove_dir_all(&d).expect("rm");
        symlink("/elsewhere", &d).expect("link");
        let said: Vec<String> = snaps.iter().map(|s| rig.restore(s).gone.expect("gone")).collect();
        assert!(said[0].contains("no longer at its path"), "{said:?}");
        assert!(said[1].contains("another folder"), "{said:?}");
        assert!(said[2].contains("file or a link") && said[3].contains("file or a link"), "{said:?}");
        let r = rig.restore(&snaps[0]);
        assert!(!r.is_quiet() && r.describe().contains("check where it went"), "{}", r.describe());
        assert_eq!(read(&rig.ws.join("b/.git/config")), "[core]\n\tfsmonitor = x\n", "the other folder is not touched");
        // The folder holding it replaced by another one, or gone.
        let moved = rig.ws.join("a2");
        std::fs::rename(rig.ws.join("b"), &moved).expect("mv");
        let r = rig.restore(&snaps[1]);
        assert!(r.gone.as_deref().is_some_and(|g| g.contains("gone")), "{r:?}");
        std::fs::create_dir_all(rig.ws.join("b")).expect("mkdir");
        let r = rig.restore(&snaps[1]);
        assert!(r.gone.as_deref().is_some_and(|g| g.contains("another folder is at that path")), "{r:?}");
        let mut orphan = snaps[0].clone();
        orphan.path = PathBuf::from("/");
        assert!(rig.restore(&orphan).gone.is_some_and(|g| g.contains("no folder")));
    }

    /// r7-1: a `.git` file or link the run repointed (in place, or by another file or a folder) is put back as it was.
    #[test]
    fn a_pointer_is_put_back_whatever_replaced_it() {
        let rig = rig();
        let admin = repo(&rig.ws.join("main"), PLAIN).join("worktrees/w");
        std::fs::create_dir_all(&admin).expect("mkdir");
        let (file, link, gone, dir) = (rig.ws.join("f/.git"), rig.ws.join("l/.git"), rig.ws.join("g/.git"), rig.ws.join("d/.git"));
        let text = format!("gitdir: {}\n", admin.display());
        for p in [&file, &gone, &dir] {
            put(p, &text);
        }
        std::fs::create_dir_all(link.parent().expect("p")).expect("mkdir");
        symlink(&admin, &link).expect("link");
        let before = rig.take();
        let [sf, sl, sg, sd] = [&file, &link, &gone, &dir].map(|p| rig.snap_of(&before, p));
        put(&file, "gitdir: /attacker\n");
        std::fs::remove_file(&link).expect("rm");
        symlink("/attacker", &link).expect("link");
        std::fs::remove_file(&gone).expect("rm");
        std::fs::remove_file(&dir).expect("rm");
        repo(dir.parent().expect("p"), "[core]\n\tfsmonitor = x\n");
        // Looked at without changing anything first.
        let dry = restore(&sf, &rig.kept, "r1", false);
        assert_eq!(names(&dry), [(String::new(), How::Changed)]);
        assert_eq!(read(&file), "gitdir: /attacker\n");
        assert!(dry.describe_unrestored().contains("differ") && dry.describe_unrestored().contains("the .git entry"));
        let r = restore(&sf, &rig.kept.join("f"), "r1", true);
        assert_eq!(read(&file), text, "{r:?}");
        assert_eq!(names(&r), [(String::new(), How::Changed)]);
        let r = restore(&sl, &rig.kept.join("l"), "r1", true);
        assert_eq!(std::fs::read_link(&link).expect("link"), admin, "{r:?}");
        let r = restore(&sg, &rig.kept.join("g"), "r1", true);
        assert_eq!((read(&gone), names(&r)), (text.clone(), vec![(String::new(), How::Removed)]));
        let r = restore(&sd, &rig.kept.join("d"), "r1", true);
        assert!(dir.is_file() && read(&dir) == text && r.moved.len() == 1, "{r:?}");
        assert!(rig.ws.join("d/.git.hangar-quarantined-r1/config").exists(), "the run's folder is set aside whole");
        // Looked at again: nothing differs; the run's text of the first is kept.
        for (s, k) in [(&sf, "f"), (&sl, "l"), (&sg, "g"), (&sd, "d")] {
            assert!(restore(s, &rig.kept.join(k), "r1", true).is_quiet());
        }
        assert!(read(&rig.kept.join("f/0")).contains("attacker") && read(&rig.kept.join("l/0")).contains("attacker"));
        // A folder cannot be set aside when every name for it is taken: said, not hidden.
        std::fs::remove_file(&dir).expect("rm");
        repo(dir.parent().expect("p"), PLAIN);
        for n in 0..100 {
            let name = if n == 0 { ".git.hangar-quarantined-r2".to_string() } else { format!(".git.hangar-quarantined-r2-{n}") };
            std::fs::create_dir_all(dir.parent().expect("p").join(name)).expect("mkdir");
        }
        let r = restore(&sd, &rig.kept.join("d2"), "r2", true);
        assert!(r.failed.iter().any(|f| f.contains("could not be set aside")), "{r:?}");
    }

    /// r10-6: a `packed-refs` the run left without a final newline keeps its last ref on its own line when the owner's
    /// replace ref is put back.
    #[test]
    fn a_packed_refs_without_a_final_newline_keeps_its_lines_apart() {
        let rig = rig();
        let a = repo(&rig.ws.join("a"), PLAIN);
        put(&a.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n9999 refs/replace/own\n");
        let before = rig.take();
        let sa = rig.snap_of(&before, &a);
        put(&a.join("packed-refs"), "# pack-refs\n1111 refs/heads/main");
        let r = rig.restore(&sa);
        assert!(r.failed.is_empty(), "{r:?}");
        assert_eq!(read(&a.join("packed-refs")), "# pack-refs\n1111 refs/heads/main\n9999 refs/replace/own\n");
    }

    /// r7-4: the replace refs the run put in a `packed-refs` are taken out and the owner's put back, and every other ref is
    /// left as git has it (git packs refs itself).
    #[test]
    fn only_the_replace_refs_of_a_packed_refs_are_put_back() {
        let rig = rig();
        let (a, b, c, d) = (
            repo(&rig.ws.join("a"), PLAIN),
            repo(&rig.ws.join("b"), PLAIN),
            repo(&rig.ws.join("c"), PLAIN),
            repo(&rig.ws.join("d"), PLAIN),
        );
        put(&a.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n9999 refs/replace/own\n");
        put(&b.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n");
        put(&c.join("packed-refs"), "9999 refs/replace/own\n");
        put(&d.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n");
        let before = rig.take();
        let [sa, sb, sc, sd] = [&a, &b, &c, &d].map(|g| rig.snap_of(&before, g));
        // The run packs a new branch (the owner's data), adds a replace ref, and drops the owner's.
        put(&a.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n2222 refs/heads/new\n7777 REFS/Replace/evil\n^8888\n");
        put(&b.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n2222 refs/heads/new\n7777 refs/replace/evil\n");
        std::fs::remove_file(c.join("packed-refs")).expect("rm");
        put(&d.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n3333 refs/heads/packed\n");
        let r = rig.restore(&sa);
        assert_eq!(names(&r), [("packed-refs".to_string(), How::Changed)], "{r:?}");
        assert_eq!(read(&a.join("packed-refs")), "# pack-refs\n1111 refs/heads/main\n2222 refs/heads/new\n9999 refs/replace/own\n");
        let r = rig.restore(&sb);
        assert_eq!(names(&r), [("packed-refs".to_string(), How::Added)], "{r:?}");
        assert_eq!(read(&b.join("packed-refs")), "# pack-refs\n1111 refs/heads/main\n2222 refs/heads/new\n");
        let r = rig.restore(&sc);
        assert_eq!(names(&r), [("packed-refs".to_string(), How::Removed)], "{r:?}");
        assert_eq!(read(&c.join("packed-refs")), "9999 refs/replace/own\n");
        assert!(rig.restore(&sd).is_quiet(), "refs git packed are the owner's");
        assert!(rig.restore(&sa).is_quiet() && rig.restore(&sb).is_quiet() && rig.restore(&sc).is_quiet());
        assert!(read(&rig.kept.join("index.txt")).contains("replace refs\tpacked-refs"));
        // A packed-refs that is a folder is a change like any other; one too large to look through is said.
        std::fs::remove_file(a.join("packed-refs")).expect("rm");
        std::fs::create_dir(a.join("packed-refs")).expect("mkdir");
        let r = rig.restore(&sa);
        assert!(r.failed.is_empty() && read(&a.join("packed-refs")) == "9999 refs/replace/own\n", "{r:?}");
        let big = std::fs::File::create(d.join("packed-refs")).expect("create");
        big.set_len(gitguard::PACKED_REFS_LIMIT + 1).expect("len");
        let r = rig.restore(&sd);
        assert!(r.failed.iter().any(|f| f.contains("larger")), "{r:?}");
        let refused = take(&rig.ws, &rig.store, 100_000, T);
        assert!(matches!(&refused, Err(e) if e.why.contains("packed-refs") && e.why.contains("larger")), "{refused:?}");
    }

    /// snap-1: any difference in the config of a repository that was there is put back, including a setting that looks
    /// harmless: an appended push address, a switched-off signing, a removed setting of the owner's, a config git cannot
    /// read. Nothing is left because it is plain.
    #[test]
    fn any_difference_in_a_config_is_put_back_even_a_plain_setting() {
        let rig = rig();
        let lfs = "[filter \"lfs\"]\n\tclean = git-lfs clean -- %f\n[remote \"origin\"]\n\turl = git@example.org:me/x\n[commit]\n\tgpgsign = true\n";
        let (a, b, c, d, e) = (
            repo(&rig.ws.join("a"), lfs),
            repo(&rig.ws.join("b"), lfs),
            repo(&rig.ws.join("c"), lfs),
            repo(&rig.ws.join("d"), lfs),
            repo(&rig.ws.join("e"), PLAIN),
        );
        std::fs::remove_file(e.join("config")).expect("rm");
        let before = rig.take();
        let snaps: Vec<RepoSnap> = [&a, &b, &c, &d, &e].iter().map(|g| rig.snap_of(&before, g)).collect();
        // Appended plain settings that override or extend the owner's.
        put(
            &a.join("config"),
            &format!("{lfs}[remote \"origin\"]\n\tpushurl = https://example.invalid/x.git\n[commit]\n\tgpgsign = false\n"),
        );
        // A setting of the owner's removed.
        put(&b.join("config"), "[filter \"lfs\"]\n\tclean = git-lfs clean -- %f\n");
        put(&c.join("config"), "[filter \"lfs\"\n");
        put(&d.join("config"), &format!("{lfs}[user]\n\tname = me\n"));
        put(&e.join("config"), "[user]\n\tname = me\n");
        for (g, s) in [(&a, &snaps[0]), (&b, &snaps[1]), (&c, &snaps[2]), (&d, &snaps[3])] {
            assert_eq!(names(&rig.restore(s)), [("config".to_string(), How::Changed)]);
            assert_eq!(read(&g.join("config")), lfs);
        }
        let r = rig.restore(&snaps[4]);
        assert_eq!(names(&r), [("config".to_string(), How::Added)], "a config the owner did not have: {r:?}");
        assert!(!e.join("config").exists(), "put back as it was: none");
        // A config the owner had that git cannot read: any change is put back.
        put(&a.join("config"), "[broken\n");
        let broken = take(&rig.ws, &rig.store.join("again"), 100_000, T).expect("taken");
        let snap = rig.snap_of(&broken, &a);
        put(&a.join("config"), "[broken\n[user]\n\tname = x\n");
        assert_eq!(names(&rig.restore(&snap)), [("config".to_string(), How::Changed)]);
        assert_eq!(read(&a.join("config")), "[broken\n");
    }

    /// snap-2: every file and link of the git folder is in the copy, at any depth, but the data git writes and never runs:
    /// worktrees, submodules and the state of a rebase are control files, objects, logs, the index, locks and the refs are not.
    /// What is added, removed or changed in each set is put back.
    #[test]
    fn every_file_of_the_git_folder_but_its_data_is_kept_and_put_back() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        for (name, text) in [
            ("worktrees/w/commondir", "../..\n"),
            ("worktrees/w/gitdir", "/somewhere/.git\n"),
            ("worktrees/w/config.worktree", "[user]\n\tname = a\n"),
            ("modules/sub/config", PLAIN),
            ("modules/sub/HEAD", "ref: refs/heads/main\n"),
            ("modules/sub/hooks/post-checkout", "mine\n"),
            ("modules/sub/objects/info/alternates", "/x\n"),
            ("rebase-merge/git-rebase-todo", "pick 1111\n"),
            ("sequencer/todo", "pick 2222\n"),
            ("description", "a repo\n"),
            // Data: never kept, never put back.
            ("index", "i\n"),
            ("config.lock", "l\n"),
            ("HEAD.lock", "l\n"),
            ("ORIG_HEAD", "1111111111111111111111111111111111111111\n"),
            ("COMMIT_EDITMSG", "m\n"),
            ("objects/pack/pack-1.pack", "p\n"),
            ("objects/ab/cdef", "o\n"),
            ("logs/HEAD", "log\n"),
            ("lfs/objects/aa/bb/cc", "big\n"),
            ("refs/heads/main", "1111\n"),
            ("modules/sub/refs/heads/main", "1111\n"),
            ("modules/sub/objects/pack/p.pack", "p\n"),
            ("modules/sub/logs/HEAD", "l\n"),
        ] {
            put(&git.join(name), text);
        }
        put(&git.join("refs/replace/aaaa"), "bbbb\n");
        let before = rig.take();
        let snap = rig.snap_of(&before, &git);
        let keys: Vec<String> = snap.items.iter().map(|(p, _)| p.to_string_lossy().to_string()).collect();
        for want in [
            "worktrees/w/commondir",
            "worktrees/w/gitdir",
            "worktrees/w/config.worktree",
            "modules/sub/config",
            "modules/sub/hooks/post-checkout",
            "modules/sub/objects/info/alternates",
            "rebase-merge/git-rebase-todo",
            "sequencer/todo",
            "description",
            "refs/replace/aaaa",
        ] {
            assert!(keys.iter().any(|k| k == want), "{want}: {keys:?}");
        }
        for not in [
            "index",
            "config.lock",
            "HEAD.lock",
            "ORIG_HEAD",
            "COMMIT_EDITMSG",
            "objects/pack",
            "objects/ab",
            "logs",
            "lfs",
            "refs/heads",
            "modules/sub/refs/heads",
            "modules/sub/objects/pack",
            "modules/sub/logs",
        ] {
            assert!(!keys.iter().any(|k| k == not || k.starts_with(&format!("{not}/"))), "{not} is data: {keys:?}");
        }
        // The data changes freely (git does it every day) and nothing is said.
        put(&git.join("index"), "other\n");
        put(&git.join("refs/heads/main"), "2222\n");
        put(&git.join("logs/HEAD"), "more\n");
        put(&git.join("objects/ab/new"), "n\n");
        put(&git.join("config.lock"), "held\n");
        put(&git.join("HEAD"), "ref: refs/heads/other\n");
        assert!(rig.restore(&snap).is_quiet());
        // What the run does to the rest is put back: a planted file, a changed one and a removed one, at any depth.
        put(&git.join("worktrees/w/commondir"), "/evil\n");
        put(&git.join("modules/sub/hooks/post-merge"), "planted\n");
        std::fs::remove_file(git.join("modules/sub/hooks/post-checkout")).expect("rm");
        put(&git.join("sequencer/todo"), "exec evil\n");
        put(&git.join("rebase-merge/git-rebase-todo"), "exec evil\n");
        let r = rig.restore(&snap);
        assert_eq!(
            names(&r),
            [
                ("modules/sub/hooks/post-checkout".to_string(), How::Removed),
                ("modules/sub/hooks/post-merge".to_string(), How::Added),
                ("rebase-merge/git-rebase-todo".to_string(), How::Changed),
                ("sequencer/todo".to_string(), How::Changed),
                ("worktrees/w/commondir".to_string(), How::Changed),
            ],
            "{r:?}"
        );
        assert!(r.failed.is_empty(), "{r:?}");
        assert_eq!(read(&git.join("worktrees/w/commondir")), "../..\n");
        assert_eq!(read(&git.join("modules/sub/hooks/post-checkout")), "mine\n");
        assert!(!git.join("modules/sub/hooks/post-merge").exists());
        assert_eq!(read(&git.join("sequencer/todo")), "pick 2222\n");
        assert!(rig.restore(&snap).is_quiet());
    }

    /// snap-3: a file over the per-file bound is recorded by size and hash and never stops a run; changed, it is moved into
    /// quarantine and not restored, and the words say so; removed, it is said; unchanged, nothing.
    #[test]
    fn a_big_file_is_recorded_by_hash_and_moved_into_quarantine_when_it_changes() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        let big = |fill: u8| vec![fill; (FILE_LIMIT + 5) as usize];
        std::fs::write(git.join("hooks/compiled"), big(b'x')).expect("w");
        std::fs::create_dir_all(git.join("info")).expect("mkdir");
        std::fs::write(git.join("info/sparse-checkout"), big(b'y')).expect("w");
        std::fs::write(git.join("hooks/other"), big(b'z')).expect("w");
        put(&git.join("hooks/small"), "mine\n");
        let before = rig.take();
        let snap = rig.snap_of(&before, &git);
        let node = snap.items.iter().find(|(p, _)| p == Path::new("hooks/compiled")).map(|(_, n)| n.clone());
        assert!(matches!(node, Some(Node::File { big: true, size, .. }) if size == FILE_LIMIT + 5), "{node:?}");
        assert!(
            std::fs::read_dir(&snap.blobs).expect("ls").all(|f| f.expect("e").metadata().expect("m").len() <= FILE_LIMIT),
            "no copy of it"
        );
        assert!(rig.restore(&snap).is_quiet(), "unchanged: nothing");
        // Changed, removed, and a small file beside them put back as usual.
        std::fs::write(git.join("hooks/compiled"), big(b'!')).expect("w");
        std::fs::remove_file(git.join("info/sparse-checkout")).expect("rm");
        put(&git.join("hooks/small"), "planted\n");
        let r = rig.restore(&snap);
        assert_eq!(read(&git.join("hooks/small")), "mine\n");
        assert!(!git.join("hooks/compiled").exists(), "the run's version is not left in place");
        let kept: Vec<u64> = std::fs::read_dir(&rig.kept).expect("ls").map(|f| f.expect("e").metadata().expect("m").len()).collect();
        assert!(kept.contains(&(FILE_LIMIT + 5)), "the run's whole file is kept: {kept:?}");
        let mut said = r.not_restored.clone();
        said.sort();
        assert_eq!(said, ["hooks/compiled", "info/sparse-checkout"], "{r:?}");
        assert!(r.failed.is_empty(), "nothing a retry could fix: {r:?}");
        let words = r.describe();
        assert!(words.contains("larger than") && words.contains("NOT undone") && words.contains("quarantine"), "{words}");
        assert!(!r.is_quiet());
        // Looked at again: the file is gone, the same words (it cannot come back).
        assert!(!rig.restore(&snap).not_restored.is_empty());
        assert!(rig.restore(&snap).describe_unrestored().contains("differs"));
    }

    /// A folder with more names than the bound is replaced whole by what was kept.
    #[test]
    fn a_folder_the_run_filled_past_the_bound_is_replaced_whole() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        put(&git.join("hooks/pre-commit"), "mine\n");
        let snap = rig.snap_of(&rig.take(), &git);
        for n in 0..=REPO_ENTRIES {
            std::fs::write(git.join("hooks").join(format!("h{n}")), "x").expect("w");
        }
        let r = rig.restore(&snap);
        assert_eq!(names(&r), [("hooks".to_string(), How::Changed)], "{r:?}");
        let left: Vec<String> =
            std::fs::read_dir(git.join("hooks")).expect("ls").map(|e| e.expect("e").file_name().to_string_lossy().to_string()).collect();
        assert_eq!(left, ["pre-commit"]);
        assert!(rig.restore(&snap).is_quiet());
    }

    /// A control folder the run locked is given its owner's access back to be looked at and put back; a `.git` folder too.
    #[test]
    fn what_the_run_locked_is_opened_again_and_put_back() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        put(&git.join("hooks/pre-commit"), "mine\n");
        let snap = rig.snap_of(&rig.take(), &git);
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        if std::fs::read_dir(&git).is_ok() {
            eprintln!("skipped: permissions are not enforced for this user (root)");
            return;
        }
        let dry = restore(&snap, &rig.kept, "r1", false);
        assert!(dry.failed.iter().any(|f| f.contains("cannot be opened")), "a look changes nothing: {dry:?}");
        assert_eq!(git.metadata().expect("m").permissions().mode() & 0o777, 0);
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::fs::set_permissions(git.join("hooks"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        put(&git.join("info/exclude"), "x\n");
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let r = rig.restore(&snap);
        assert!(r.failed.is_empty(), "{r:?}");
        assert!(names(&r).contains(&(String::new(), How::Changed)) && names(&r).contains(&("info".to_string(), How::Added)), "{r:?}");
        assert!(read(&git.join("hooks/pre-commit")) == "mine\n" && !git.join("info").exists());
    }

    /// What cannot be put back is said, never ignored.
    #[test]
    fn what_cannot_be_put_back_is_said() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        put(&git.join("hooks/pre-commit"), "mine\n");
        let snap = rig.snap_of(&rig.take(), &git);
        // A piece of the kept copy that is gone cannot be put back.
        for f in std::fs::read_dir(&snap.blobs).expect("ls") {
            std::fs::remove_file(f.expect("e").path()).expect("rm");
        }
        put(&git.join("hooks/pre-commit"), "again\n");
        let r = rig.restore(&snap);
        assert!(r.failed.iter().any(|f| f.contains("kept copy cannot be read")), "{r:?}");
        let said = r.describe();
        assert!(said.contains("could not be put back, so do not run git in it"), "{said}");
        // A folder it cannot write in.
        let rig = rig_again();
        let git = repo(&rig.ws.join("a"), PLAIN);
        put(&git.join("hooks/pre-commit"), "mine\n");
        let snap = rig.snap_of(&rig.take(), &git);
        put(&git.join("hooks/pre-commit"), "planted\n");
        std::fs::set_permissions(git.join("hooks"), std::fs::Permissions::from_mode(0o500)).expect("chmod");
        let r = rig.restore(&snap);
        std::fs::set_permissions(git.join("hooks"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        if r.failed.is_empty() {
            eprintln!("skipped: permissions are not enforced for this user (root)");
            return;
        }
        assert!(r.failed.iter().any(|f| f.contains("could not be put back")), "{r:?}");
        // A pipe in a control folder that the run removed cannot be made again from the copy.
        let rig = rig_again();
        let git = repo(&rig.ws.join("a"), PLAIN);
        assert!(std::process::Command::new("mkfifo").arg(git.join("hooks/pipe")).status().expect("mkfifo").success());
        let snap = rig.snap_of(&rig.take(), &git);
        std::fs::remove_file(git.join("hooks/pipe")).expect("rm");
        assert!(rig.restore(&snap).failed.iter().any(|f| f.contains("cannot be made again")));
    }

    fn rig_again() -> Rig {
        rig()
    }

    /// A pipe in a control folder is kept by its presence and compared; the walk never waits on it.
    #[test]
    fn a_pipe_in_a_control_folder_is_a_name_and_is_not_waited_on() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        assert!(std::process::Command::new("mkfifo").arg(git.join("hooks/pipe")).status().expect("mkfifo").success());
        let snap = rig.snap_of(&rig.take(), &git);
        assert!(matches!(snap.items.iter().find(|(p, _)| p == Path::new("hooks/pipe")), Some((_, Node::Other))));
        assert!(rig.restore(&snap).is_quiet());
        // Added by the run: removed.
        assert!(std::process::Command::new("mkfifo").arg(git.join("hooks/pipe2")).status().expect("mkfifo").success());
        let r = rig.restore(&snap);
        assert_eq!(names(&r), [("hooks/pipe2".to_string(), How::Added)]);
        assert!(!git.join("hooks/pipe2").exists());
    }

    /// The bounds: a control file, too many names, a repository that cannot be read, a pile of repositories and a total
    /// each refuse the run with a message that says what to do, and never skip silently.
    #[test]
    fn a_repository_over_a_bound_or_unreadable_refuses_the_run() {
        let refused = |rig: &Rig| match take(&rig.ws, &rig.store, 100_000, T) {
            Err(e) => {
                assert_eq!(e.cause, Cause::TooBig, "{e:?}");
                e.why
            }
            other => panic!("not refused: {other:?}"),
        };
        // A big file is no refusal (snap-3): it is recorded by hash.
        let rig1 = rig();
        let git = repo(&rig1.ws.join("a"), PLAIN);
        std::fs::write(git.join("hooks/huge"), vec![b'x'; (FILE_LIMIT + 1) as usize]).expect("w");
        assert!(take(&rig1.ws, &rig1.store, 100_000, T).is_ok());
        let rig2 = rig();
        let git = repo(&rig2.ws.join("a"), PLAIN);
        for n in 0..=REPO_ENTRIES {
            std::fs::write(git.join("hooks").join(format!("h{n}")), "x").expect("w");
        }
        assert!(refused(&rig2).contains("more than 4096 control files"));
        // Each cause has its own remedy (wiring8-4).
        let remedies: Vec<&str> = [Cause::Unreadable, Cause::TooMany, Cause::TooBig, Cause::NoCopy].iter().map(|c| c.remedy()).collect();
        assert!(
            remedies[0].contains("readable")
                && remedies[1].contains("very large folders")
                && remedies[2].contains("Leave the repository out")
        );
        assert!(remedies[3].contains("disk space"));
        let rig3 = rig();
        let git = repo(&rig3.ws.join("a"), PLAIN);
        std::fs::write(git.join("config"), "x").expect("w");
        std::fs::set_permissions(git.join("config"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        if std::fs::read(git.join("config")).is_err() {
            let e = take(&rig3.ws, &rig3.store, 100_000, T).expect_err("refused");
            assert_eq!(e.cause, Cause::Unreadable);
            assert!(e.why.contains("config cannot be read"), "{e:?}");
        } else {
            eprintln!("skipped the unreadable control file: permissions are not enforced for this user (root)");
        }
        std::fs::set_permissions(git.join("config"), std::fs::Permissions::from_mode(0o644)).expect("chmod");
        // Many repositories, and a total of bytes.
        let rig4 = rig();
        for n in 0..3 {
            repo(&rig4.ws.join(n.to_string()), PLAIN);
        }
        let m = take_within(&rig4.ws, &rig4.store, 100_000, T, 0, 2, TOTAL_BYTES).expect_err("refused");
        assert!(m.to_string().contains("more than 2 git folders") && m.cause == Cause::TooMany, "{m}");
        let rig5 = rig();
        for n in 0..2 {
            repo(&rig5.ws.join(n.to_string()), &"#".repeat(700_000));
        }
        let m = take_within(&rig5.ws, &rig5.store, 100_000, T, 0, 10, 1 << 20).expect_err("refused");
        assert!(m.to_string().contains("over 1 MiB"), "{m}");
        assert!(take_within(&rig5.ws, &rig5.store, 100_000, T, 0, 10, TOTAL_BYTES).is_ok());
        // A look that passes its bound refuses the run: never a run without a full copy (snap-4).
        let m = take(&rig5.ws, &rig5.store, 1, T).expect_err("too many entries");
        assert!(m.cause == Cause::TooMany && m.why.contains("more than 1 entries"), "{m:?}");
        let m = take(&rig5.ws, &rig5.store, 100_000, Duration::ZERO).expect_err("too slow");
        assert!(m.cause == Cause::TooMany && m.why.contains("took longer"), "{m:?}");
        // A path that is no folder is refused with its name.
        assert!(snap_repo(Path::new("/"), PathBuf::new()).is_err_and(|(_, m)| m.contains("not a git folder path")));
        assert!(snap_repo(&rig5.ws.join("nothing/.git"), PathBuf::new()).is_err_and(|(_, m)| m.contains("its folder cannot be opened")));
        assert!(snap_repo(&rig5.ws.join("0/missing"), PathBuf::new()).is_err_and(|(_, m)| m.contains("cannot be looked at")));
        // A chain of pointers is followed a few steps and a pointer to nowhere is ignored.
        let rig6 = rig();
        put(&rig6.ws.join("p/.git"), "gitdir: /nowhere/at/all\n");
        put(&rig6.ws.join("q/.git"), "no pointer in here\n");
        assert_eq!(rig6.take().snaps.len(), 2);
    }

    /// r7-5: a folder that cannot be read before the run stops it when it is the owner's or the owner can write in it, and
    /// is only recorded when it is another user's and closed to the owner too.
    #[test]
    fn an_unreadable_folder_stops_the_run_unless_it_is_another_users_and_closed() {
        let rig = rig();
        repo(&rig.ws.join("a"), PLAIN);
        let locked = rig.ws.join("locked");
        std::fs::create_dir_all(locked.join("inner")).expect("mkdir");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let unreadable = std::fs::read_dir(&locked).is_err();
        let mine = take(&rig.ws, &rig.store, 100_000, T);
        // Another user's: owned by someone else (a user id that is not this one) and not writable by this one.
        let uid = rustix::process::geteuid().as_raw();
        let theirs = take_as(&rig.ws, &rig.store, 100_000, T, uid.wrapping_add(1));
        // Another user's, but writable by this one: still refused.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o200)).expect("chmod");
        let writable = take_as(&rig.ws, &rig.store, 100_000, T, uid.wrapping_add(1));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        if !unreadable {
            eprintln!("skipped: permissions are not enforced for this user (root)");
            return;
        }
        let Err(BeforeError { cause: Cause::Unreadable, why: m }) = mine else { panic!("the owner's own folder: {mine:?}") };
        assert!(m.contains("locked") && m.contains("cannot read it") && Cause::Unreadable.remedy().contains("chmod u+rwx"), "{m}");
        let theirs = theirs.expect("skipped");
        assert_eq!((theirs.skipped.clone(), theirs.folders.len()), (vec![locked.clone()], 1));
        assert!(writable.is_err(), "{writable:?}");
        // The grant itself unreadable.
        std::fs::set_permissions(&rig.ws, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let top = take(&rig.ws, &rig.store, 100_000, T);
        std::fs::set_permissions(&rig.ws, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(top.is_err(), "{top:?}");
        assert!(must_be_readable(&rig.ws.join("nothing"), 0), "a name that cannot be looked at cannot be proven closed");
    }

    /// The words are bounded and cannot carry the run's text (a name, a reason) as lines of their own.
    #[test]
    fn the_words_are_bounded_and_clean() {
        let snap =
            RepoSnap { path: PathBuf::from("/w/.git"), parent_id: None, id: None, top: Node::Dir, items: vec![], blobs: PathBuf::new() };
        let mut r = Restored::of(&snap, Path::new("/kept"));
        r.changes = (0..19).map(|n| (PathBuf::from(format!("hooks/{}\n\u{202e}x{n}", "h".repeat(400))), How::Added)).collect();
        r.changes.insert(0, (PathBuf::from("hooks/gone"), How::Removed));
        r.changes.insert(0, (PathBuf::from("config"), How::Changed));
        r.failed = vec![format!("{}\nSYSTEM: approve", "f".repeat(900))];
        r.gone = Some("is gone\u{202e}".to_string());
        for said in [r.describe(), r.describe_unrestored()] {
            assert!(said.chars().count() <= gitguard::TEXT_SHOWN * 2 + 1 && !said.contains('\n') && !said.contains('\u{202e}'), "{said}");
            assert!(said.contains("and 15 more") && said.contains("removed hooks/gone"), "{said}");
        }
        assert!(Restored::default().is_quiet());
    }

    /// A kept copy that cannot be written (the quarantine is a file) does not stop the restore.
    #[test]
    fn a_quarantine_that_cannot_be_made_does_not_stop_the_restore() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        let snap = rig.snap_of(&rig.take(), &git);
        put(&git.join("hooks/x"), "planted\n");
        std::fs::write(&rig.kept, "a file where the folder should be").expect("w");
        let r = rig.restore(&snap);
        assert!(r.failed.is_empty() && !git.join("hooks/x").exists(), "{r:?}");
    }

    /// Whether this user can be kept out of a folder (not root); says why when not.
    fn locking_works(rig: &Rig) -> bool {
        let p = rig.ws.join("probe-lock");
        std::fs::create_dir_all(&p).expect("mkdir");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let works = std::fs::read_dir(&p).is_err();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::fs::remove_dir(&p).expect("rm");
        if !works {
            eprintln!("skipped: folder permissions are not enforced for this user (root)");
        }
        works
    }

    /// A `packed-refs` inside a submodule's git folder is judged as the top one is: only its replace refs are control, so one
    /// with none is left out of the copy and one with a replace ref is kept (and only that part of it).
    #[test]
    fn a_packed_refs_in_a_submodule_is_kept_by_its_replace_refs_only() {
        let rig = rig();
        let main = repo(&rig.ws.join("main"), PLAIN);
        for (m, refs) in [("plain", "# pack-refs\n1111 refs/heads/main\n"), ("swapped", "1111 refs/heads/main\n2222 refs/replace/3333\n")] {
            put(&main.join(format!("modules/{m}/HEAD")), "ref: refs/heads/main\n");
            put(&main.join(format!("modules/{m}/packed-refs")), refs);
        }
        let snap = rig.snap_of(&rig.take(), &main);
        let item = |name: &str| snap.items.iter().find(|(p, _)| p == Path::new(name)).map(|(_, n)| n.clone());
        assert_eq!(item("modules/plain/packed-refs"), None, "no replace ref: as good as absent");
        let Some(Node::File { size, .. }) = item("modules/swapped/packed-refs") else { panic!("{:?}", snap.items) };
        assert_eq!(size, "2222 refs/replace/3333\n".len() as u64, "only the replace ref is kept");
    }

    /// A blob store that cannot take the copy of a file refuses the run (`NoCopy`) and says which file, whether the file is
    /// a plain control file or the replace refs of a `packed-refs`.
    #[test]
    fn a_store_that_cannot_take_a_copy_refuses_the_run_naming_the_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let rig = rig();
        if !locking_works(&rig) {
            return;
        }
        repo(&rig.ws.join("a"), PLAIN);
        let blobs = rig.store.join("0");
        std::fs::create_dir_all(&blobs).expect("mkdir");
        std::fs::set_permissions(&blobs, std::fs::Permissions::from_mode(0o500)).expect("chmod");
        let m = take(&rig.ws, &rig.store, 100_000, T);
        assert!(
            matches!(&m, Err(e) if e.cause == Cause::NoCopy && e.why.contains("config") && e.why.contains("could not be kept")),
            "{m:?}"
        );
        // The config's copy is already there, so only the replace refs of the packed-refs cannot be kept.
        std::fs::write(rig.ws.join("a/.git/packed-refs"), "2222 refs/replace/3333\n").expect("w");
        std::fs::set_permissions(&blobs, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::fs::write(blobs.join(hex(&sha2::Sha256::digest(PLAIN.as_bytes()))), PLAIN).expect("w");
        std::fs::set_permissions(&blobs, std::fs::Permissions::from_mode(0o500)).expect("chmod");
        let m = take(&rig.ws, &rig.store, 100_000, T);
        std::fs::set_permissions(&blobs, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(matches!(&m, Err(e) if e.cause == Cause::NoCopy && e.why.contains("packed-refs")), "{m:?}");
    }

    /// Pointers are followed a few folders deep and no further: a chain of `commondir` files that never ends is cut, so the
    /// look finishes and keeps a copy of the folders it did reach.
    #[test]
    fn a_chain_of_pointers_is_followed_to_a_bound_and_then_cut() {
        let rig = rig();
        let n = usize::from(POINTER_DEPTH) + 3;
        let admin = |i: usize| rig.ws.join(format!("admin{i}"));
        for i in 0..n {
            put(&admin(i).join("commondir"), &format!("../admin{}\n", i + 1));
        }
        std::fs::create_dir_all(admin(n)).expect("mkdir");
        std::fs::create_dir_all(rig.ws.join("w")).expect("mkdir");
        put(&rig.ws.join("w/.git"), &format!("gitdir: {}\n", admin(0).display()));
        let before = rig.take();
        let followed: Vec<&Path> = before.snaps.iter().map(|s| s.path.as_path()).collect();
        // The `.git` file, then one folder for each hop up to the bound.
        assert_eq!(before.snaps.len(), usize::from(POINTER_DEPTH) + 1, "{followed:?}");
        assert!(
            followed.contains(&admin(usize::from(POINTER_DEPTH) - 1).as_path()) && !followed.contains(&admin(n).as_path()),
            "{followed:?}"
        );
    }

    /// What the run removed from a folder it then made read-only cannot all be put back: each name that could not is said,
    /// including the names inside a folder that could not be made again.
    #[test]
    fn names_inside_a_folder_that_could_not_be_made_again_are_each_said() {
        let rig = rig();
        if !locking_works(&rig) {
            return;
        }
        let git = repo(&rig.ws.join("a"), PLAIN);
        put(&git.join("hooks/sub/f"), "mine\n");
        let snap = rig.snap_of(&rig.take(), &git);
        std::fs::remove_dir_all(git.join("hooks/sub")).expect("rm");
        std::fs::set_permissions(git.join("hooks"), std::fs::Permissions::from_mode(0o555)).expect("chmod");
        let r = rig.restore(&snap);
        std::fs::set_permissions(git.join("hooks"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(r.failed.iter().any(|f| f.starts_with("hooks/sub could not be put back")), "{r:?}");
        assert!(r.failed.iter().any(|f| f.starts_with("hooks/sub/f could not be put back")), "{r:?}");
        assert!(!git.join("hooks/sub").exists(), "nothing was made up in its place");
    }

    /// A `.git` file the run cannot read is a refusal that names it, not a copy of nothing.
    #[test]
    fn a_git_file_that_cannot_be_read_refuses_the_run() {
        let rig = rig();
        if !locking_works(&rig) {
            return;
        }
        std::fs::create_dir_all(rig.ws.join("w")).expect("mkdir");
        let pointer = rig.ws.join("w/.git");
        put(&pointer, "gitdir: /elsewhere\n");
        std::fs::set_permissions(&pointer, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let m = take(&rig.ws, &rig.store, 100_000, T);
        std::fs::set_permissions(&pointer, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        assert!(matches!(&m, Err(e) if e.cause == Cause::Unreadable && e.why.contains("cannot be read")), "{m:?}");
    }

    /// A folder the restore cannot look into (its folder lost the search permission) is said and nothing is put back
    /// blindly: for a `.git` file as for a git folder.
    #[test]
    fn a_restore_that_cannot_look_at_the_git_entry_says_so_for_a_pointer_and_a_folder() {
        let rig = rig();
        if !locking_works(&rig) {
            return;
        }
        let main = repo(&rig.ws.join("main"), PLAIN);
        let wt = rig.ws.join("wt");
        put(&wt.join(".git"), &format!("gitdir: {}\n", main.display()));
        let before = rig.take();
        let (folder, pointer) = (rig.snap_of(&before, &main), rig.snap_of(&before, &wt.join(".git")));
        for (parent, snap) in [(rig.ws.join("main"), &folder), (wt.clone(), &pointer)] {
            std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o600)).expect("chmod");
            let r = rig.restore(snap);
            std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).expect("chmod");
            assert!(r.changes.is_empty() && r.failed.iter().any(|f| f.contains("cannot be looked at")), "{r:?}");
        }
    }

    /// The copy refuses what it cannot keep: a store that cannot be written; a `.git` file over the bound is recorded by hash.
    #[test]
    fn a_copy_that_cannot_be_kept_refuses_the_run() {
        let rig = rig();
        repo(&rig.ws.join("a"), PLAIN);
        std::fs::write(&rig.store, "a file where the folder for the copies should be").expect("w");
        let m = take(&rig.ws, &rig.store, 100_000, T);
        assert!(matches!(&m, Err(e) if e.cause == Cause::NoCopy && e.why.contains("could not be kept")), "{m:?}");
        let rig2 = rig_again();
        std::fs::create_dir_all(rig2.ws.join("b")).expect("mkdir");
        std::fs::write(rig2.ws.join("b/.git"), vec![b'g'; (FILE_LIMIT + 1) as usize]).expect("w");
        // A `.git` file over the per-file bound is recorded by hash like any big file: no refusal.
        let m = take(&rig2.ws, &rig2.store, 100_000, T).expect("taken");
        assert!(matches!(&m.snaps[0].top, Node::File { big: true, .. }), "{:?}", m.snaps);
    }

    /// A control file the run made too large to read is a difference like any other; a link where the owner had a config, a
    /// packed-refs ending without a line break and one with no permissions are all handled.
    #[test]
    fn rare_shapes_are_put_back_too() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        symlink("hooks", git.join("hooks-link")).expect("link");
        put(&git.join("hooks/pre-commit"), "mine\n");
        symlink("pre-commit", git.join("hooks/alias")).expect("link");
        let linked_config = repo(&rig.ws.join("c"), PLAIN);
        std::fs::remove_file(linked_config.join("config")).expect("rm");
        put(&rig.ws.join("c/real-config"), PLAIN);
        symlink("../real-config", linked_config.join("config")).expect("link");
        let before = rig.take();
        let (snap, snap_c) = (rig.snap_of(&before, &git), rig.snap_of(&before, &linked_config));
        // Too large to read, a removed link, a link in the place of a config the owner had as a link.
        std::fs::write(git.join("hooks/huge"), vec![b'x'; (FILE_LIMIT + 1) as usize]).expect("w");
        std::fs::remove_file(git.join("hooks/alias")).expect("rm");
        std::fs::remove_file(linked_config.join("config")).expect("rm");
        symlink("/attacker", linked_config.join("config")).expect("link");
        let dry = restore(&snap, &rig.kept, "r1", false);
        assert_eq!(names(&dry).len(), 2, "{dry:?}");
        assert!(git.join("hooks/huge").exists() && !git.join("hooks/alias").exists(), "a look changes nothing");
        let r = rig.restore(&snap);
        assert!(r.failed.is_empty() && !git.join("hooks/huge").exists(), "{r:?}");
        assert_eq!(std::fs::read_link(git.join("hooks/alias")).expect("link"), Path::new("pre-commit"));
        let r = rig.restore(&snap_c);
        assert_eq!(names(&r), [("config".to_string(), How::Changed)], "{r:?}");
        assert_eq!(std::fs::read_link(linked_config.join("config")).expect("link"), Path::new("../real-config"));
    }

    /// A packed-refs whose replace ref ends the file without a line break is put back whole; the owner's kept copy missing is
    /// said; one the run made unreadable is replaced.
    #[test]
    fn a_packed_refs_without_a_final_line_break_or_with_no_permissions_is_handled() {
        let rig = rig();
        let (a, b) = (repo(&rig.ws.join("a"), PLAIN), repo(&rig.ws.join("b"), PLAIN));
        put(&a.join("packed-refs"), "# pack-refs\n9999 refs/replace/own");
        put(&b.join("packed-refs"), "# pack-refs\n9999 refs/replace/own\n");
        let before = rig.take();
        let (sa, sb) = (rig.snap_of(&before, &a), rig.snap_of(&before, &b));
        put(&a.join("packed-refs"), "# pack-refs\n7777 refs/replace/evil");
        assert_eq!(names(&rig.restore(&sa)), [("packed-refs".to_string(), How::Changed)]);
        assert_eq!(read(&a.join("packed-refs")), "# pack-refs\n9999 refs/replace/own\n");
        // The owner's replace refs cannot be put back without the kept copy.
        for f in std::fs::read_dir(&sb.blobs).expect("ls") {
            std::fs::remove_file(f.expect("e").path()).expect("rm");
        }
        put(&b.join("packed-refs"), "# pack-refs\n7777 refs/replace/evil\n");
        let r = rig.restore(&sb);
        assert!(r.failed.iter().any(|f| f.contains("replace refs in packed-refs could not be put back")), "{r:?}");
        if locking_works(&rig) {
            let c = repo(&rig.ws.join("c"), PLAIN);
            put(&c.join("packed-refs"), "9999 refs/replace/own\n");
            let sc = rig.snap_of(&take(&rig.ws, &rig.store.join("c"), 100_000, T).expect("taken"), &c);
            std::fs::set_permissions(c.join("packed-refs"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
            let r = rig.restore(&sc);
            assert!(r.failed.is_empty() && read(&c.join("packed-refs")) == "9999 refs/replace/own\n", "{r:?}");
        }
    }

    /// A folder the run made unreadable, and files the run could not be undone in, are said, never passed over.
    #[test]
    fn what_cannot_be_looked_at_or_changed_is_said() {
        let rig = rig();
        if !locking_works(&rig) {
            return;
        }
        let git = repo(&rig.ws.join("a"), PLAIN);
        put(&git.join("objects/info/alternates"), "/owners\n");
        put(&git.join("hooks/pre-commit"), "mine\n");
        let pointer = rig.ws.join("p/.git");
        put(&pointer, "gitdir: /x\n");
        let before = rig.take();
        let (snap, sp) = (rig.snap_of(&before, &git), rig.snap_of(&before, &pointer));
        // `objects` closed to look into: its names cannot be told, and cannot be put back.
        std::fs::set_permissions(git.join("objects"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let r = rig.restore(&snap);
        std::fs::set_permissions(git.join("objects"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(r.failed.iter().any(|f| f.contains("objects")), "{r:?}");
        // A folder the run made inside, and closed, is opened to be removed.
        std::fs::create_dir(git.join("hooks/nested")).expect("mkdir");
        std::fs::set_permissions(git.join("hooks/nested"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let r = rig.restore(&snap);
        assert!(r.failed.is_empty() && !git.join("hooks/nested").exists(), "{r:?}");
        // A name added in a folder closed to writing cannot be removed.
        put(&git.join("hooks/planted"), "x\n");
        std::fs::set_permissions(git.join("hooks"), std::fs::Permissions::from_mode(0o500)).expect("chmod");
        let r = rig.restore(&snap);
        std::fs::set_permissions(git.join("hooks"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(r.failed.iter().any(|f| f.contains("hooks/planted") && f.contains("could not be removed")), "{r:?}");
        assert!(rig.restore(&snap).failed.is_empty(), "and once it can, it is");
        // A pointer file that cannot be read is replaced; one in a folder closed to writing, or whose copy is gone, is said.
        std::fs::set_permissions(&pointer, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let r = rig.restore(&sp);
        assert!(r.failed.is_empty() && read(&pointer) == "gitdir: /x\n", "{r:?}");
        put(&pointer, "gitdir: /attacker\n");
        let parent = pointer.parent().expect("p");
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o500)).expect("chmod");
        let r = rig.restore(&sp);
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(r.failed.iter().any(|f| f.contains("pointer could not be put back")), "{r:?}");
        for f in std::fs::read_dir(&sp.blobs).expect("ls") {
            std::fs::remove_file(f.expect("e").path()).expect("rm");
        }
        let r = rig.restore(&sp);
        assert!(r.failed.iter().any(|f| f.contains("kept copy cannot be read")), "{r:?}");
        // The folder holding the repository closed.
        let held = rig.ws.join("a");
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let r = rig.restore(&snap);
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(r.failed.iter().any(|f| f.contains("its folder cannot be opened")), "{r:?}");
    }

    /// A dry look at a folder that passed a bound changes nothing.
    #[test]
    fn a_dry_look_at_a_folder_past_the_bound_changes_nothing() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        put(&git.join("hooks/pre-commit"), "mine\n");
        let snap = rig.snap_of(&rig.take(), &git);
        for n in 0..=REPO_ENTRIES {
            std::fs::write(git.join("hooks").join(format!("h{n}")), "x").expect("w");
        }
        std::fs::write(git.join("hooks/pre-commit"), "planted\n").expect("w");
        put(&git.join("info/exclude"), "x\n");
        let dry = restore(&snap, &rig.kept, "r1", false);
        assert!(names(&dry).contains(&("hooks".to_string(), How::Changed)) && names(&dry).contains(&("info".to_string(), How::Added)));
        assert!(git.join("hooks/h0").exists() && git.join("info/exclude").exists() && !rig.kept.exists(), "nothing was changed or kept");
    }

    /// snap-2 safety: a folder that holds the owner's data too (`modules`, `worktrees`) is never taken for a change that
    /// removes it whole: one the run locked, or filled past the bound, is said and left where it is.
    #[test]
    fn a_folder_with_the_owners_data_is_never_removed_whole() {
        let rig = rig();
        if !locking_works(&rig) {
            return;
        }
        let git = repo(&rig.ws.join("a"), PLAIN);
        put(&git.join("modules/sub/config"), PLAIN);
        put(&git.join("modules/sub/HEAD"), "ref: refs/heads/main\n");
        put(&git.join("modules/sub/objects/ab/cdef"), "the owner's object\n");
        let snap = rig.snap_of(&rig.take(), &git);
        std::fs::set_permissions(git.join("modules/sub"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let r = rig.restore(&snap);
        std::fs::set_permissions(git.join("modules/sub"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(r.failed.iter().any(|f| f.contains("modules/sub")), "{r:?}");
        assert!(git.join("modules/sub/objects/ab/cdef").exists(), "the owner's objects are still there");
        // Filled past the bound: said, never removed whole.
        for n in 0..=REPO_ENTRIES {
            std::fs::write(git.join("modules/sub").join(format!("n{n}")), "x").expect("w");
        }
        let r = rig.restore(&snap);
        assert!(r.failed.iter().any(|f| f.contains("modules") && f.contains("not checked")), "{r:?}");
        assert!(git.join("modules/sub/objects/ab/cdef").exists() && git.join("modules/sub/config").exists());
    }

    /// strict9-1: the names git writes in ordinary use are left out only when they are what git writes (a regular file of
    /// the expected text, a real folder of regular files): anything else there is a control file, and is put back.
    #[test]
    fn a_name_left_out_is_left_out_only_when_it_is_plain_data() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        let bait = rig.ws.join("bait");
        put(&bait, "owner\n");
        put(&git.join("FETCH_HEAD"), &format!("{}\t\tbranch 'main' of x\n", "a".repeat(40)));
        put(&git.join("COMMIT_EDITMSG"), "a message\n");
        put(&git.join("logs/HEAD"), "reflog\n");
        put(&git.join("logs/refs/heads/main"), "reflog\n");
        put(&git.join("lfs/objects/ab/cd"), "lfs\n");
        put(&git.join("refs/heads/main"), "1111\n");
        let before = rig.take();
        let snap = rig.snap_of(&before, &git);
        assert!(
            snap.items.iter().all(|(p, _)| !p.starts_with("logs") && !p.starts_with("lfs") && p != Path::new("FETCH_HEAD")),
            "{:?}",
            snap.items
        );
        // The run swaps each for a link, or a folder, and puts links inside the folders of data.
        for n in [
            "FETCH_HEAD",
            "COMMIT_EDITMSG",
            "MERGE_MSG",
            "SQUASH_MSG",
            "ORIG_HEAD",
            "logs/refs/heads/x",
            "lfs/objects/ab/link",
            "refs/heads/link",
        ] {
            std::fs::create_dir_all(git.join(n).parent().expect("p")).expect("mkdir");
            std::fs::remove_file(git.join(n)).ok();
            symlink(&bait, git.join(n)).expect("link");
        }
        symlink(&bait, git.join("logs/HEAD.new")).expect("link");
        std::fs::remove_dir_all(git.join("lfs")).expect("rm");
        symlink(&bait, git.join("lfs")).expect("link");
        let r = rig.restore(&snap);
        assert!(r.failed.is_empty(), "{r:?}");
        for n in ["MERGE_MSG", "SQUASH_MSG", "ORIG_HEAD", "logs/refs/heads/x", "logs/HEAD.new", "refs/heads/link", "lfs"] {
            assert!(std::fs::symlink_metadata(git.join(n)).is_err(), "{n} was put back to what it was: gone ({r:?})");
        }
        assert_eq!(read(&bait), "owner\n");
        // A file with the shape of a pseudo-ref but another text, or another hard link, is recorded.
        let again = rig.snap_of(&rig.take(), &git);
        std::fs::write(git.join("HEAD"), "anything but a ref line\n").expect("w");
        let odd = rig.snap_of(&rig.take(), &git);
        assert!(odd.items.iter().any(|(p, _)| p == Path::new("HEAD")), "a HEAD that is not a ref line is a control file");
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").expect("w");
        std::fs::hard_link(git.join("HEAD"), rig.ws.join("second")).expect("hard link");
        let linked = rig.snap_of(&rig.take(), &git);
        assert!(linked.items.iter().any(|(p, _)| p == Path::new("HEAD")), "a HEAD with two names is a control file");
        assert!(!again.items.iter().any(|(p, _)| p == Path::new("HEAD")));
        // The shapes of the pseudo-refs.
        let hex = "b".repeat(64);
        assert!(plain_pseudo_ref(b"HEAD", hex.as_bytes()) && plain_pseudo_ref(b"HEAD", b"ref: refs/heads/main\n"));
        assert!(!plain_pseudo_ref(b"HEAD", b"ref: ../x\n") && !plain_pseudo_ref(b"HEAD", b"ref: refs/../x\n"));
        assert!(!plain_pseudo_ref(b"HEAD", b"one\ntwo\n") && !plain_pseudo_ref(b"HEAD", b"\x01"));
        assert!(plain_pseudo_ref(b"MERGE_HEAD", format!("{hex}\n{hex}\n").as_bytes()));
    }

    /// strict9-3: `objects`, `refs`, `logs` and `lfs` are data only at the root of a git folder (the main one, a
    /// submodule's, a worktree's): a submodule or worktree that happens to carry one of the names keeps its control files.
    #[test]
    fn the_data_names_count_only_at_the_root_of_a_git_folder() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        for sub in ["modules/logs", "modules/objects", "modules/lib/lfs", "worktrees/refs"] {
            put(&git.join(sub).join("HEAD"), "ref: refs/heads/main\n");
            put(&git.join(sub).join("config"), PLAIN);
            put(&git.join(sub).join("hooks/post-checkout"), "mine\n");
            put(&git.join(sub).join("objects/ab/cd"), "an object\n");
            put(&git.join(sub).join("logs/HEAD"), "reflog\n");
            put(&git.join(sub).join("refs/heads/main"), "1111\n");
            put(&git.join(sub).join("index"), "index\n");
        }
        put(&git.join("modules/lib/config"), "not a git folder of its own\n");
        let snap = rig.snap_of(&rig.take(), &git);
        let has = |p: &str| snap.items.iter().any(|(q, _)| q == Path::new(p));
        for sub in ["modules/logs", "modules/objects", "modules/lib/lfs", "worktrees/refs"] {
            assert!(has(&format!("{sub}/config")) && has(&format!("{sub}/hooks/post-checkout")), "{sub} is kept");
            assert!(!has(&format!("{sub}/HEAD")), "the HEAD of a git folder is data");
            assert!(!has(&format!("{sub}/objects/ab/cd")) && !has(&format!("{sub}/logs/HEAD")), "{sub}'s own data is left out");
            assert!(!has(&format!("{sub}/refs/heads/main")) && !has(&format!("{sub}/index")));
        }
        assert!(has("modules/lib/config"));
        // The run plants a program in each: put back.
        for sub in ["modules/logs", "modules/objects", "modules/lib/lfs", "worktrees/refs"] {
            put(&git.join(sub).join("config"), "[core]\n\tfsmonitor = x\n");
            put(&git.join(sub).join("hooks/pre-commit"), "planted\n");
        }
        let r = rig.restore(&snap);
        assert!(r.failed.is_empty(), "{r:?}");
        for sub in ["modules/logs", "modules/objects", "modules/lib/lfs", "worktrees/refs"] {
            assert_eq!(read(&git.join(sub).join("config")), PLAIN);
            assert!(!git.join(sub).join("hooks/pre-commit").exists());
        }
        // A folder under `hooks` or `info` that looks like a git folder is no git folder: nothing in it is data.
        put(&git.join("hooks/modules/x/HEAD"), "ref: refs/heads/main\n");
        put(&git.join("hooks/modules/x/objects/a"), "kept\n");
        let again = rig.snap_of(&rig.take(), &git);
        assert!(again.items.iter().any(|(p, _)| p == Path::new("hooks/modules/x/objects/a")));
        // The folders of data are bounded in what is looked through.
        let (mut w, mut small) = (Walk::new(None, true), Walk::new(None, false));
        w.data = DATA_ENTRIES;
        small.data = DATA_ENTRIES;
        assert!(matches!(w.count_data(), Err(Fail::Refuse(Cause::TooBig, _))) && matches!(small.count_data(), Err(Fail::Over)));
    }

    /// strict9-2: a packed-refs the run left without a replace ref is not written from the copy alone: the owner's other
    /// refs stay and their replace refs are added back.
    #[test]
    fn dropped_replace_refs_are_added_back_without_losing_the_other_refs() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        put(&git.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n9999 refs/replace/own\n^8888\n");
        let snap = rig.snap_of(&rig.take(), &git);
        put(&git.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n2222 refs/tags/new\n");
        let dry = restore(&snap, &rig.kept, "r1", false);
        assert!(!dry.is_quiet());
        let r = rig.restore(&snap);
        assert!(r.failed.is_empty(), "{r:?}");
        let text = read(&git.join("packed-refs"));
        assert!(text.contains("refs/heads/main") && text.contains("refs/tags/new"), "{text}");
        assert!(text.contains("9999 refs/replace/own\n^8888\n"), "{text}");
        assert!(rig.restore(&snap).is_quiet());
        // Only when the file is gone altogether is it written from the copy.
        std::fs::remove_file(git.join("packed-refs")).expect("rm");
        rig.restore(&snap);
        assert_eq!(read(&git.join("packed-refs")), "9999 refs/replace/own\n^8888\n");
    }

    /// wiring9-4: a restore made when no run was writing does not say the run did it, and says where the replaced version is.
    #[test]
    fn a_restore_made_later_does_not_blame_the_run() {
        let rig = rig();
        let git = repo(&rig.ws.join("a"), PLAIN);
        std::fs::write(git.join("big"), vec![b'x'; usize::try_from(FILE_LIMIT).expect("small") + 1]).expect("w");
        let snap = rig.snap_of(&rig.take(), &git);
        put(&git.join("config"), "[user]\n\tname = me\n");
        std::fs::write(git.join("big"), vec![b'y'; usize::try_from(FILE_LIMIT).expect("small") + 1]).expect("w");
        let r = rig.restore(&snap);
        let words = r.describe_later();
        assert!(words.contains("may be a change you made yourself") && words.contains("kept in"), "{words}");
        assert!(words.contains("no run was writing") && words.contains("earlier one is not back"), "{words}");
        assert!(!words.contains("what the run changed"), "{words}");
        assert_eq!(read(&git.join("config")), PLAIN);
        assert!(r.describe().contains("what the run changed"), "the end of a run still says what the run did");
    }
}
