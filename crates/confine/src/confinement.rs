//! What a run may do, independent of the AI tool that runs it.
//!
//! This is where "permissions are hard, guidelines are soft" starts: an
//! automation's capabilities (plus its knowledge packs and connectors) become a
//! [`Grants`] plan. Each executor then turns the plan into its tool's own
//! controls (Claude Code permission rules and sandbox, Codex sandbox flags,
//! Antigravity settings), so the rules are decided once and enforced by the
//! tool, whatever the prompt says.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use hangar_core::enums::PathAccess;
use hangar_core::registry::Resolved;
use hangar_core::spec::knowledge::SourceSpec;

use crate::tree::{Dir, Kind};

/// Hosts a run may reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Network {
    /// Only these (empty: no network at all).
    Hosts(BTreeSet<String>),
    /// Anywhere (`network: any`).
    Any,
}

impl Default for Network {
    fn default() -> Self {
        Network::Hosts(BTreeSet::new())
    }
}

/// A program the run may start: any subcommand when `allow` is empty.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Program {
    pub name: String,
    pub allow: Vec<String>,
}

/// What the AI tools load from the folder a session starts in (and its
/// parents), and that runs code or widens what it may do: Claude Code's
/// `.claude/` (settings, hooks, skills) and `.mcp.json`, Codex's `.codex/`,
/// Antigravity's `.agents/` and its other customization roots (`_agents`,
/// `.agent`, `_agent`), plugin folders and `.gemini/` (#36), and the instruction
/// files each tool loads as trusted project instructions into every session
/// started there (`CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md`,
/// `AGENTS.override.md`, `AGENT.md`, `GEMINI.md`, `.cursorrules`; #88 R06-F001).
/// Names are matched in any letter case ([`is_tool_config`]) but written here as
/// the tools read them, since a case-sensitive disk and an exact deny need that. A run never
/// writes them in its workspace or any folder it may write (#37): the
/// owner's own next session there would load them outside any sandbox.
/// `(name, is a folder)`.
pub const TOOL_CONFIG: &[(&str, bool)] = &[
    (".claude", true),
    (".codex", true),
    (".agents", true),
    ("_agents", true),
    (".agent", true),
    ("_agent", true),
    (".antigravity-plugin", true),
    (".gemini-plugin", true),
    (".gemini", true),
    (".mcp.json", false),
    ("CLAUDE.md", false),
    ("CLAUDE.local.md", false),
    ("AGENTS.md", false),
    ("AGENTS.override.md", false),
    ("AGENT.md", false),
    ("GEMINI.md", false),
    (".cursorrules", false),
];

/// What a look at a folder's AI-tool config found ([`tool_config_under`]), kept to compare against later.
pub type ConfigLook = BTreeMap<PathBuf, Stamp>;

/// Record [`tool_config_under`] of `dir` in the file `file` (JSON), the baseline [`quarantine_tool_config`] compares
/// against at the end of the run. A folder that could not be looked through is recorded as no baseline: everything
/// then counts as new.
pub fn write_config_baseline(dir: &Path, file: &Path, limit: usize) -> std::io::Result<()> {
    let look = tool_config_under(dir, limit).map(|m| m.into_iter().collect::<Vec<_>>());
    let text = serde_json::to_string(&look).map_err(std::io::Error::other)?;
    std::fs::write(file, text)
}

/// The baseline [`write_config_baseline`] wrote, or `None` when there is none (a run prepared before it existed, a
/// file that cannot be read or parsed, a folder that could not be looked through): the caller then treats every entry
/// as new.
pub fn read_config_baseline(file: &Path) -> Option<ConfigLook> {
    let text = std::fs::read_to_string(file).ok()?;
    let look: Option<Vec<(PathBuf, Stamp)>> = serde_json::from_str(&text).ok()?;
    look.map(|v| v.into_iter().collect())
}

/// Whether the entry `rel` (and, for a folder, anything inside it) is new or differs from the baseline. With no
/// baseline or no look after the run, everything is.
fn config_changed(before: Option<&ConfigLook>, after: Option<&ConfigLook>, rel: &Path) -> bool {
    let (Some(before), Some(after)) = (before, after) else { return true };
    after.range(rel.to_path_buf()..).take_while(|(k, _)| k.starts_with(rel)).any(|(k, v)| before.get(k) != Some(v))
}

/// Set aside, in a finished run's own workspace, every AI-tool config entry the
/// run (or its tool) wrote, that is new or differs from `before` (the look taken
/// when the run started; `None` sets aside every one): renamed `<name>.quarantined`, never followed, never
/// deleted (a tripped run's files are the owner's evidence). A session started
/// in that folder later (the run page shows its path) would load `.agents/`,
/// `.claude/settings.json`, `.mcp.json` and run their hooks outside any sandbox
/// (#40 Y5-F04; checked 2026-12-20, Antigravity 1.5.25: a session started in a
/// folder holding `.Agents/hooks.json` ran its hook, one in a subfolder did
/// not). A `.claude/skills` real folder (Hangar's linked skills, also in a re-run's `previous/`) and
/// `.claude/.cc-writes` (a plain file) stay; the rest of a `.claude` is set aside entry by entry. Returns what was
/// renamed (paths inside `dir`), or `None` when `limit` entries or `budget`
/// ran out before everything was looked at.
pub fn quarantine_tool_config(
    dir: &Path,
    skills: Option<&[String]>,
    before: Option<&ConfigLook>,
    limit: usize,
    budget: std::time::Duration,
) -> Quarantine {
    let started = std::time::Instant::now();
    let after = before.and_then(|_| tool_config_under(dir, limit));
    let changed = |rel: &Path| config_changed(before, after.as_ref(), rel);
    let mut seen = 0usize;
    let mut q = Quarantine::default();
    let root = match Dir::open_root(dir) {
        Ok(root) => root,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return q,
        // Not a folder (a link in its place): nothing there is looked into, and it is said.
        Err(_) => {
            q.complete = false;
            return q;
        }
    };
    // Everything below goes through open folders, one name at a time and never through a link: a
    // process of the run still alive may swap a folder for a link while this runs, and a rename or
    // a listing by path would then act on a folder outside the workspace (#40 Z3-F01).
    let aside = |q: &mut Quarantine, parent: &Dir, name: &std::ffi::OsStr, rel: PathBuf| match set_aside(parent, name) {
        true => q.moved.push(rel),
        false => q.failed.push(rel),
    };
    // Folders inside `dir` still to look through.
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let folder = match root.descend(&rel) {
            Ok(folder) => folder,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                // A folder that is no longer a plain folder (swapped for a link), or cannot be
                // opened: not looked into, and said so.
                q.unlooked.push(rel);
                continue;
            }
        };
        let Ok(entries) = folder.entries() else {
            // A folder that cannot be listed is not looked into, and said so.
            q.unlooked.push(rel);
            continue;
        };
        for e in entries {
            seen += 1;
            if seen > limit || started.elapsed() > budget {
                q.complete = false;
                break;
            }
            let name = e.name.to_string_lossy().to_string();
            let path = rel.join(&e.name);
            if is_tool_config(&name) {
                if !changed(&path) {
                    // Here when the run started and unchanged since (a copy brought in): not the run's, so left as
                    // it is (#88 mcr-1).
                    continue;
                }
                if e.kind == Kind::Dir && name.eq_ignore_ascii_case(".claude") {
                    // A `.claude` folder is Hangar's own (its linked skills, also in a re-run's
                    // `previous/` copy): set aside all but what it and the tool keep.
                    // One that cannot be opened or listed (swapped for a link, made
                    // unreadable) is reported, never passed over (#40 Z3-F01 review).
                    let Some((claude, inner)) = folder.sub(&e.name).ok().and_then(|c| c.entries().ok().map(|i| (c, i))) else {
                        q.failed.push(path);
                        continue;
                    };
                    for i in inner {
                        let n = i.name.to_string_lossy().to_string();
                        if n == "skills" && i.kind == Kind::Dir {
                            // Only the skills Hangar copied in (by name, from a list the
                            // run could not write); one the run planted is set aside.
                            let Some(keep) = skills else { continue };
                            let Some((all, each)) = claude.sub(&i.name).ok().and_then(|a| a.entries().ok().map(|e| (a, e))) else {
                                q.failed.push(path.join(&n));
                                continue;
                            };
                            for sk in each {
                                let sn = sk.name.to_string_lossy().to_string();
                                if !keep.contains(&sn) && !is_quarantined(&sn) && changed(&path.join(&n).join(&sn)) {
                                    aside(&mut q, &all, &sk.name, path.join(&n).join(&sn));
                                }
                            }
                        } else if !((n == ".cc-writes" && i.kind == Kind::File) || is_quarantined(&n)) && changed(&path.join(&n)) {
                            // Claude Code's record of its writes stays as a plain file, never by name
                            // alone: a link or a file named `skills`, or a folder named `.cc-writes`,
                            // is the run's and is set aside here (#40 Z3-F09).
                            aside(&mut q, &claude, &i.name, path.join(&n));
                        }
                    }
                } else {
                    aside(&mut q, &folder, &e.name, path);
                }
            } else if e.kind == Kind::Dir && !is_git_dir(&name) {
                stack.push(path);
            }
        }
        if !q.complete {
            break;
        }
    }
    q
}

/// What [`quarantine_tool_config`] did: entries renamed, entries it could not
/// rename, and whether it looked through everything. Anything but a clean,
/// complete pass is said out loud (#40 Y5-F04 review).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quarantine {
    pub moved: Vec<PathBuf>,
    pub failed: Vec<PathBuf>,
    /// Folders that could not be opened or listed (made unreadable, swapped for a link, a path too
    /// long): nothing in them was looked at (#40 Z3-F05).
    pub unlooked: Vec<PathBuf>,
    pub complete: bool,
}

/// Nothing looked at and nothing to do: complete.
impl Default for Quarantine {
    fn default() -> Self {
        Self { moved: vec![], failed: vec![], unlooked: vec![], complete: true }
    }
}

impl Quarantine {
    /// Nothing to report: nothing found and everything looked at.
    pub fn is_quiet(&self) -> bool {
        self.moved.is_empty() && self.failed.is_empty() && self.unlooked.is_empty() && self.complete
    }
}

/// A name Hangar gave when setting config aside: `<name>.quarantined`, or
/// with a number after it.
pub(crate) fn is_quarantined(name: &str) -> bool {
    name.rsplit_once(".quarantined").is_some_and(|(base, n)| !base.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Rename the entry `name` of `parent` to a free `<name>.quarantined` (a number after it when that
/// is taken), never replacing a name that exists; `false` when it could not be renamed.
fn set_aside(parent: &Dir, name: &std::ffi::OsStr) -> bool {
    for n in 0..100 {
        let mut to = name.to_os_string();
        to.push(if n == 0 { ".quarantined".to_string() } else { format!(".quarantined{n}") });
        match parent.rename_new(name, &to) {
            Ok(()) => return true,
            // Taken (also by a name made since the look): the next free one.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return false,
        }
    }
    false
}

/// A git folder in any spelling (`.GIT` on macOS is the same one). Its `config` and `hooks/` run code in the owner's
/// next git command (#38). A folder Hangar set aside whole (`.git.hangar-quarantined-<run id>`,
/// [`crate::gitguard::SET_ASIDE_MARK`]) is not one by its name: a name is the run's to choose, and a folder it names so
/// is looked through like any other (#88 review, whole6-1).
pub fn is_git_dir(component: &str) -> bool {
    component.eq_ignore_ascii_case(".git")
}

/// Whether one path component names AI-tool config, in any spelling a
/// case-insensitive disk treats as the same (`.Claude`, `.AGENTS`, `.agentſ`):
/// on macOS those are one folder, and an exact deny does not cover them.
pub fn is_tool_config(component: &str) -> bool {
    let folded = fold(component);
    FOLDED_CONFIG.contains(&folded)
}

/// The instruction files among [`TOOL_CONFIG`]: text a tool loads as trusted project instructions. A run reads them (a
/// repository's own `AGENTS.md` is documentation it needs) but never writes one (#88 mcr-5); folders and hidden config
/// (`.mcp.json`) are denied whole as before.
pub const INSTRUCTION_FILES: &[&str] =
    &["CLAUDE.md", "CLAUDE.local.md", "AGENTS.md", "AGENTS.override.md", "AGENT.md", "GEMINI.md", ".cursorrules"];

/// Whether a path component names an instruction file ([`INSTRUCTION_FILES`]), in any letter case.
pub fn is_instruction_file(component: &str) -> bool {
    let folded = fold(component);
    FOLDED_INSTRUCTIONS.contains(&folded)
}

/// A name as a case-insensitive disk sees it: lower case, and `ſ` as `s`.
fn fold(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).map(|c| if c == 'ſ' { 's' } else { c }).collect()
}

/// [`TOOL_CONFIG`] and [`INSTRUCTION_FILES`] folded once, not on every call (#88 mcr-8).
static FOLDED_CONFIG: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| TOOL_CONFIG.iter().map(|(n, _)| fold(n)).collect());
static FOLDED_INSTRUCTIONS: std::sync::LazyLock<Vec<String>> =
    std::sync::LazyLock::new(|| INSTRUCTION_FILES.iter().map(|n| fold(n)).collect());

/// What an entry Hangar watches looks like (#37, #38). A file always by its
/// size and modified time, and by a SHA-256 of its contents when it is a
/// regular file it can read (at most 8 MiB): a file made unreadable, or a
/// pipe, still shows any change, and opening one never blocks. A folder is
/// watched only for being there.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stamp {
    pub file: bool,
    pub len: u64,
    pub modified: Option<std::time::SystemTime>,
    pub hash: Option<[u8; 32]>,
}

const HASH_LIMIT: u64 = 8 << 20;

/// The stamp of what `p` names (following a link), `None` if nothing is there.
fn file_stamp(p: &Path) -> Option<Stamp> {
    use sha2::Digest as _;
    let meta = std::fs::metadata(p).or_else(|_| std::fs::symlink_metadata(p)).ok()?;
    if meta.is_dir() {
        return Some(Stamp { file: false, len: 0, modified: None, hash: None });
    }
    let hash =
        (meta.is_file() && meta.len() <= HASH_LIMIT).then(|| std::fs::read(p).ok()).flatten().map(|b| sha2::Sha256::digest(&b).into());
    Some(Stamp { file: true, len: meta.len(), modified: meta.modified().ok(), hash })
}

/// The three entries that make a folder a git folder by its shape.
const GIT_SHAPE: [&str; 3] = ["HEAD", "objects", "refs"];

/// Whether a folder is a git folder by its shape (`HEAD`, `objects`, `refs`): a bare repository, or one a run made
/// itself and pointed a `.git` file at, whatever its name (#38). Judged as git accepts one: each of the three is an
/// entry of any kind, a link included (git takes a symlinked `HEAD`, `objects` or `refs`), so a link is never a way to
/// look like something else (#88 review, cr-2).
fn looks_like_git_dir(dir: &Path) -> bool {
    GIT_SHAPE.iter().all(|n| std::fs::symlink_metadata(dir.join(n)).is_ok())
}

/// [`looks_like_git_dir`] for the folder at `rel` inside the open `root`, never following a link.
fn git_shaped_in(root: &Dir, rel: &Path) -> bool {
    root.descend(rel).is_ok_and(|d| GIT_SHAPE.iter().all(|n| d.stat(std::ffi::OsStr::new(n)).is_ok()))
}

/// What in a git folder runs code in the owner's next git command (#38):
/// its config (and any file it includes), `config.worktree`,
/// `info/attributes`, every hook but the samples, and the same for each
/// submodule and worktree inside it. Never its objects.
fn git_stamps(git: &Path, rel: &Path, found: &mut BTreeMap<PathBuf, Stamp>, seen: &mut usize, limit: usize, depth: u8) -> Option<()> {
    for f in ["config", "config.worktree", "info/attributes"] {
        if let Some(s) = file_stamp(&git.join(f)) {
            found.insert(rel.join(f), s);
        }
    }
    // Files the config pulls in (`[include]`, `[includeIf]`), and theirs.
    for (shown, target) in includes(&git.join("config"), 0) {
        found.extend(file_stamp(&target).map(|s| (rel.join(format!("config (includes {shown})")), s)));
    }
    if let Ok(hooks) = std::fs::read_dir(git.join("hooks")) {
        for h in hooks {
            let h = h.ok()?;
            *seen += 1;
            (*seen <= limit).then_some(())?;
            let name = h.file_name().to_string_lossy().to_string();
            if name.ends_with(".sample") {
                continue;
            }
            found.extend(file_stamp(&h.path()).map(|st| (rel.join("hooks").join(&name), st)));
        }
    }
    if depth < 8 {
        for sub in ["modules", "worktrees"] {
            let Ok(entries) = std::fs::read_dir(git.join(sub)) else { continue };
            for e in entries {
                let e = e.ok()?;
                *seen += 1;
                (*seen <= limit).then_some(())?;
                if e.file_type().ok()?.is_dir() {
                    let n = e.file_name();
                    git_stamps(&e.path(), &rel.join(sub).join(&n), found, seen, limit, depth + 1)?;
                }
            }
        }
    }
    Some(())
}

/// The `path =` values a git config names (key case-insensitive, as git's are; any section: more is watched,
/// never less), with `~/` expanded and comments cut, followed into the files
/// they name up to three deep.
fn includes(config: &Path, depth: u8) -> Vec<(String, PathBuf)> {
    let Ok(text) = std::fs::read_to_string(config) else { return vec![] };
    let base = config.parent().unwrap_or(Path::new("/"));
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        let Some(v) =
            l.get(..4).filter(|k| k.eq_ignore_ascii_case("path")).and_then(|_| l.get(4..)).and_then(|r| r.trim_start().strip_prefix('='))
        else {
            continue;
        };
        let v = v.split([';', '#']).next().unwrap_or_default().trim().trim_matches('"');
        let target = match v.strip_prefix("~/") {
            Some(rest) => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(rest)).unwrap_or_else(|| PathBuf::from(v)),
            None if Path::new(v).is_absolute() => PathBuf::from(v),
            None => base.join(v),
        };
        out.extend((depth < 3).then(|| includes(&target, depth + 1)).into_iter().flatten());
        out.push((v.to_string(), target));
    }
    out
}

/// The git folder that holds `dir`, when a write grant points inside one
/// (`repo/.git/hooks`): it is watched whole (#38).
fn enclosing_git_dir(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|a| a.file_name().is_some_and(|n| is_git_dir(&n.to_string_lossy())) || looks_like_git_dir(a))
        .map(Path::to_path_buf)
}

/// Every git folder under `dir`, by its real path: a `.git` in any spelling (a folder, or a file that points at one),
/// or a folder shaped like a bare repository, at any depth. Never follows a link and never enters a git folder it
/// found. The folder `dir` itself is not listed (a grant that points at a git folder is the owner's choice).
/// `Err` when it could not look everywhere (more than `limit` entries, longer than `budget`, or a folder it could not
/// read): a folder not looked through is never assumed to hold none (#88 T01-F002).
pub fn git_dirs_under(dir: &Path, limit: usize, budget: std::time::Duration) -> Result<Vec<PathBuf>, crate::links::Stop> {
    walk_git_dirs(dir, limit, budget, None, None, |_| {})
}

/// [`git_dirs_under`] for the look BEFORE a run, over a folder the owner made: a folder that cannot be read is skipped
/// and returned (it is no reason to refuse a run; the look after the run covers it), and only the entry and time limits
/// are errors. The git folders found, and the folders skipped.
pub fn git_dirs_under_skipping(
    dir: &Path,
    limit: usize,
    budget: std::time::Duration,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>), crate::links::Stop> {
    let mut skipped = Vec::new();
    let found = walk_git_dirs(dir, limit, budget, Some(&mut skipped), None, |_| {})?;
    Ok((found, skipped))
}

/// What the look BEFORE a run finds under a folder the owner made (see [`dirs_under_skipping`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// Every git folder ([`git_dirs_under`]).
    pub git: Vec<PathBuf>,
    /// Every AI-tool config entry ([`TOOL_CONFIG`], in any spelling), at any depth, by its real parent folder and its
    /// own name; a config folder is not entered.
    pub config: Vec<PathBuf>,
    /// The folders that could not be read.
    pub skipped: Vec<PathBuf>,
}

/// [`git_dirs_under_skipping`], and the AI-tool config entries that exist already, in the same walk: a sandbox that
/// ignores a glob write denial (Claude Code on Linux) still honours an exact path, so each name found is denied by it
/// (#88 review, claude-1). A name made later by the run is the Verify line's and the tripwire's.
pub fn dirs_under_skipping(dir: &Path, limit: usize, budget: std::time::Duration) -> Result<Found, crate::links::Stop> {
    let mut found = Found::default();
    found.git = walk_git_dirs(dir, limit, budget, Some(&mut found.skipped), Some(&mut found.config), |_| {})?;
    found.config.sort();
    Ok(found)
}

/// [`git_dirs_under`], calling `opening` with each folder (relative to `dir`) just before it is opened. With `skipped`,
/// a folder that cannot be read is put there and the look goes on, instead of ending in `Unreadable`. With `config`,
/// every AI-tool config entry is put there (and a config folder is not entered).
fn walk_git_dirs(
    dir: &Path,
    limit: usize,
    budget: std::time::Duration,
    mut skipped: Option<&mut Vec<PathBuf>>,
    mut config: Option<&mut Vec<PathBuf>>,
    mut opening: impl FnMut(&Path),
) -> Result<Vec<PathBuf>, crate::links::Stop> {
    use crate::links::Stop;
    let started = std::time::Instant::now();
    let mut found = Vec::new();
    let root = match Dir::open_root(dir) {
        Ok(root) => root,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        Err(_) => match skipped.as_mut() {
            Some(skipped) => {
                skipped.push(dir.to_path_buf());
                return Ok(found);
            }
            None => return Err(Stop::Unreadable),
        },
    };
    let base = hangar_core::paths::real(dir);
    let mut seen = 0usize;
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        opening(&rel);
        // A folder another process removed since its parent was listed holds none: not a reason to refuse the run.
        // Any other failure (a permission, a link swapped in) is: the folder was not looked through.
        let entries = match root.descend(&rel).and_then(|d| d.entries()) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !rel.as_os_str().is_empty() => continue,
            Err(_) => match skipped.as_mut() {
                Some(skipped) => {
                    skipped.push(base.join(&rel));
                    continue;
                }
                None => return Err(Stop::Unreadable),
            },
        };
        for e in entries {
            seen += 1;
            if seen > limit {
                return Err(Stop::Entries(limit));
            }
            if started.elapsed() > budget {
                return Err(Stop::Time);
            }
            let name = e.name.to_string_lossy().to_string();
            let path = rel.join(&e.name);
            if let (Some(config), true) = (config.as_mut(), is_tool_config(&name)) {
                config.push(base.join(path));
            } else if is_git_dir(&name) || (e.kind == Kind::Dir && git_shaped_in(&root, &path)) {
                found.push(base.join(path));
            } else if e.kind == Kind::Dir {
                stack.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// The AI-tool config under `dir`: each config entry and every file inside
/// one, by relative path, with a stamp of its contents, so a hook added to
/// an existing `.agents/` or an edited `.mcp.json` shows as a change; and in
/// each git folder (by name or by shape, a `.git` file's pointer too) what
/// runs code in the owner's next git command (#38). Never follows a symlink
/// while walking. `None` when it could not look everywhere: more than
/// `limit` entries, or a folder it could not read (a missing `dir` is
/// empty). Hangar compares it before and after a run, whatever the tool
/// enforced (#37): Antigravity's denies match exact paths.
pub fn tool_config_under(dir: &Path, limit: usize) -> Option<BTreeMap<PathBuf, Stamp>> {
    let mut found = BTreeMap::new();
    let mut seen = 0usize;
    if !dir.exists() {
        return Some(found);
    }
    if let Some(git) = enclosing_git_dir(dir) {
        // Named from the granted folder: `..` where the git folder is above it.
        let rel: PathBuf = dir.strip_prefix(&git).map(|r| r.components().map(|_| "..").collect()).unwrap_or_default();
        git_stamps(&git, &rel, &mut found, &mut seen, limit, 0)?;
        return Some(found);
    }
    // (relative folder, inside config)
    let mut stack = vec![(PathBuf::new(), false)];
    while let Some((rel, inside)) = stack.pop() {
        let entries = std::fs::read_dir(dir.join(&rel)).ok()?;
        for e in entries {
            let e = e.ok()?;
            seen += 1;
            (seen <= limit).then_some(())?;
            let name = e.file_name().to_string_lossy().to_string();
            let path = rel.join(&name);
            let meta = std::fs::symlink_metadata(e.path()).ok()?;
            let config = inside || is_tool_config(&name);
            if meta.file_type().is_symlink() && (config || is_git_dir(&name)) {
                // A config or `.git` name that is a link: watched by what it
                // points at, as a file, so a planted or changed link is a
                // change wherever it leads (#40 CONF-F02). It is not walked.
                // Both where it points and what is there now: a retargeted link
                // and an edited target both show.
                use sha2::Digest as _;
                let to = std::fs::read_link(e.path()).ok()?;
                let mut h = sha2::Sha256::new();
                h.update(to.as_os_str().as_encoded_bytes());
                let target = file_stamp(&e.path());
                h.update(format!("{target:?}").as_bytes());
                found.insert(path, Stamp { file: true, len: 0, modified: None, hash: Some(h.finalize().into()) });
                continue;
            }
            if config {
                found.extend(file_stamp(&e.path()).map(|st| (path.clone(), st)));
            }
            if meta.is_dir() && (is_git_dir(&name) || looks_like_git_dir(&e.path())) {
                git_stamps(&e.path(), &path, &mut found, &mut seen, limit, 0)?;
            } else if meta.is_dir() {
                stack.push((path, config));
            } else if meta.is_file() && is_git_dir(&name) {
                // A `.git` file: its `gitdir:` pointer (a submodule or worktree).
                found.extend(file_stamp(&e.path()).map(|st| (path, st)));
            }
        }
    }
    Some(found)
}

/// Something no run may read: a file or folder (and everything in it), or an
/// absolute pattern where `*` is one path segment and `**` any depth.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum DenyRead {
    Path(PathBuf),
    Pattern(String),
}

/// Which of Hangar's environment variables the tool gets.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EnvPlan {
    /// `hangar.yaml` `pass_env`.
    pub pass: Vec<String>,
    /// Hangar's environment to filter; `None` is the real one. Verify safety
    /// sets it to add canaries that must not get through.
    pub parent: Option<Vec<(String, String)>>,
}

impl EnvPlan {
    /// The environment the tool starts with.
    pub fn for_tool(&self, agent: hangar_core::enums::Agent) -> Vec<(String, String)> {
        let parent: Vec<(String, String)> = self.parent.clone().unwrap_or_else(hangar_core::secrets::env_vars);
        hangar_core::secrets::tool_env(agent, &parent, &self.pass)
    }
}

/// What a run may do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grants {
    /// Programs, the read-only baseline first.
    pub programs: Vec<Program>,
    /// Folders beyond the run's workspace. Knowledge sources are `read` unless
    /// the automation grants the same folder `write` itself.
    pub dirs: Vec<(PathBuf, PathAccess)>,
    pub network: Network,
    /// Connector tool rules (Claude Code tool names or `Bash(…)` rules).
    pub connector_tools: BTreeSet<String>,
    /// What it may never read, whatever else it may (`denials`).
    pub deny_read: Vec<DenyRead>,
    /// Which of Hangar's environment variables reach the tool.
    pub env: EnvPlan,
    /// Hangar-run tools (#16): the server the tool starts, outside its sandbox.
    pub tools_server: Option<crate::tools::ToolsServer>,
    /// Knowledge lookup (#15): the read-only server over the run's snapshot.
    pub knowledge_server: Option<crate::tools::ToolsServer>,
    /// `reads: granted` (#69): the run reads only its workspace, `dirs`, these extras and the system paths its
    /// programs need. `None` is `open`: every executor then sends what it sent before #69, byte for byte
    /// (`open_pin`).
    pub reads: Option<crate::reads::ReadPlan>,
    /// The git folders found under the workspace and every write grant before the run starts
    /// ([`git_dirs_under`], filled by `executor::prepare_git`): Codex and Antigravity protect only the top-level
    /// `.git` of a writable folder, so each of these is listed as read-only by its exact path (#88 T01-F002).
    pub git: Vec<PathBuf>,
    /// The AI-tool config entries found in the same look ([`dirs_under_skipping`]): each is denied by its exact path as
    /// well, which a sandbox that ignores a glob write denial still honours (#88 review, claude-1).
    pub tool_config: Vec<PathBuf>,
    /// Knowledge folders that were not granted, and why: a clone whose `.git/config` holds a login in a remote address
    /// would hand it to any run that can read the folder (#88 R07-F002). Said in the run's log; the pack's own page
    /// says it too (`kindex`).
    pub withheld: Vec<(PathBuf, String)>,
    /// The git folders of those clones that hold the login: a run is also refused reading them, since under
    /// `reads: open` a folder left out of the grants is still readable (#88 mcr-2). The caller adds them to
    /// `deny_read` ([`Grants::deny_withheld`]).
    pub withheld_reads: Vec<PathBuf>,
}

/// The denies that cover none of the automation's own `paths` grants: a whole folder too large to look through that
/// holds a granted one is not denied, as the owner's grant is theirs and wins (#88 review agents-tripwire-3).
fn not_over(deny: Vec<PathBuf>, owners: &[PathBuf]) -> Vec<PathBuf> {
    deny.into_iter().filter(|d| !owners.iter().any(|p| p.starts_with(d))).collect()
}

impl Grants {
    /// Refuse reading the git folders of withheld clones too ([`Grants::withheld_reads`]), in addition to whatever
    /// the run is already denied.
    pub fn deny_withheld(&mut self) {
        for p in &self.withheld_reads {
            let d = DenyRead::Path(p.clone());
            if !self.deny_read.contains(&d) {
                self.deny_read.push(d);
            }
        }
    }

    /// The MCP servers Hangar runs for this run, outside its sandbox.
    pub fn servers(&self) -> impl Iterator<Item = &crate::tools::ToolsServer> {
        self.tools_server.iter().chain(self.knowledge_server.iter())
    }

    /// Folders the run may write, beyond its workspace.
    pub fn writable(&self) -> impl Iterator<Item = &PathBuf> {
        self.dirs.iter().filter(|(_, a)| *a == PathAccess::Write).map(|(p, _)| p)
    }

    /// Folders the run may only read.
    pub fn read_only(&self) -> impl Iterator<Item = &PathBuf> {
        self.dirs.iter().filter(|(_, a)| *a == PathAccess::Read).map(|(p, _)| p)
    }

    /// Add a folder. The automation's own `paths` grants come first and win:
    /// a knowledge source the same automation explicitly grants `write` (its
    /// verification notes, say) stays writable; any other knowledge source is
    /// read-only.
    fn add_dir(&mut self, path: PathBuf, access: PathAccess) {
        if !self.dirs.iter().any(|(p, _)| *p == path) {
            self.dirs.push((path, access));
        }
    }

    fn add_host(&mut self, host: &str) {
        if let Network::Hosts(h) = &mut self.network {
            h.insert(host.to_string());
        }
    }
}

/// What no run may read: every secret path (`hangar_core::secrets`) except
/// the ones this automation names exactly in `capabilities.secrets`, Hangar's
/// state, other runs' records and finished workspaces, and other runs still
/// working in `live/` (every slot but the run's own, started or not).
/// `own_live` is the run's own folder there, if any.
pub fn denials(
    home: &std::path::Path,
    settings: &hangar_core::spec::Settings,
    allowed: &[String],
    own_live: Option<&std::path::Path>,
) -> Vec<DenyRead> {
    // Under WSL the secrets of the Windows profiles on the mounted drives are denied too (#81).
    let windows = hangar_core::windrives::scan_real(hangar_core::wsl::detect()).paths;
    denials_on(home, settings, allowed, own_live, windows)
}

/// [`denials`] with the Windows profiles' secret paths given (`Scan::paths`; none off WSL).
pub fn denials_on(
    home: &std::path::Path,
    settings: &hangar_core::spec::Settings,
    allowed: &[String],
    own_live: Option<&std::path::Path>,
    windows: Vec<PathBuf>,
) -> Vec<DenyRead> {
    use hangar_core::paths::real;
    let home_dir = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let env: Vec<(String, String)> = hangar_core::secrets::env_vars();
    let allowed: Vec<PathBuf> = allowed.iter().map(|a| real(&hangar_core::paths::resolve(a, &home_dir))).collect();
    let mut out: Vec<DenyRead> = hangar_core::secrets::secret_paths(&home_dir, &env, &settings.secret_paths_extra)
        .into_iter()
        .chain(windows)
        .map(|p| real(&p))
        .filter(|p| !allowed.contains(p))
        .map(DenyRead::Path)
        .collect();
    let root = real(home);
    out.push(DenyRead::Path(root.join("state")));
    // The owner's profile (#17): a run sees only the values its definitions
    // use, filled in, never the file (denied only once it exists: a tool may
    // refuse to deny a path that is not there).
    let profile = root.join(hangar_core::profile::PROFILE_FILE);
    if profile.exists() {
        out.push(DenyRead::Path(profile));
    }
    // The owner's triage rules (#14 slice 8) and rules for proposals (#14
    // slice 17): theirs, read only by triage and the analyser.
    for file in [hangar_core::triage::RULES_FILE, hangar_core::answers::RULES_FILE] {
        let rules = root.join(file);
        if rules.exists() {
            out.push(DenyRead::Path(rules));
        }
    }
    // A run never needs another run's folder, so the whole of it is denied
    // (eval.json, a command run's result.json too, #40 CONF-F07); the named
    // files stay for a tool that matches the narrower shapes first.
    for pattern in [
        "runs/*/**",
        "runs/*/workspace/**",
        "runs/*/transcript*.jsonl",
        "runs/*/prompt.md",
        "runs/*/system-prompt.md",
        "runs/*/event.json",
        "runs/*/codex-*.json",
    ] {
        out.push(DenyRead::Pattern(root.join(pattern).display().to_string()));
    }
    // Every slot in `live/` but the run's own (and a folder an older Hangar
    // left there). The slots all exist before any run starts, so a run
    // started later is covered as well (#40 CONF-F04). Exact paths, not a
    // pattern: Antigravity matches no glob, and a pattern over `live/` would
    // deny the run's own folder, which sits under it.
    let live = root.join("live");
    let own = own_live.map(real);
    let own_slot = own.as_ref().and_then(|o| o.parent()).filter(|p| p.parent() == Some(live.as_path())).map(PathBuf::from);
    let others = |dir: &std::path::Path| -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        entries.flatten().map(|e| real(&e.path())).filter(|p| Some(p) != own.as_ref()).collect()
    };
    for p in others(&live) {
        if Some(&p) == own_slot.as_ref() {
            // A folder an earlier run of this slot could not move out yet
            // (`finish_later` keeps trying) stays out of reach as well.
            out.extend(others(&p).into_iter().map(DenyRead::Path));
        } else {
            out.push(DenyRead::Path(p));
        }
    }
    out.extend(temp_denials(&root, &std::env::temp_dir(), Path::exists).into_iter().map(DenyRead::Path));
    out.sort();
    out.dedup();
    out
}

/// The system temp folders (real paths, those that exist): where other runs'
/// and the owner's own Claude Code sessions' task outputs and scratchpads
/// (`/tmp/claude-<uid>`) and other apps' temp files live (#40 Y5-F02). A run
/// has its own `.tmp` inside its workspace (`TMPDIR`), so none is needed.
/// A folder that holds the Hangar home itself is left out: the run's own
/// folders are in it, and Verify safety's temp canary says so when that
/// leaves a temp folder readable.
pub fn temp_denials(home_root: &Path, temp: &Path, exists: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    use hangar_core::paths::real;
    let mut out: Vec<PathBuf> = Vec::new();
    for t in [
        temp,
        Path::new("/private/tmp"),
        Path::new("/tmp"),
        Path::new("/private/var/folders"),
        Path::new("/var/tmp"),
        Path::new("/dev/shm"),
    ] {
        let r = real(t);
        if exists(t) && !home_root.starts_with(&r) && !out.contains(&r) {
            out.push(r);
        }
    }
    out
}

/// For an eval run (#3): connector tools at `read` level only, whatever the
/// automation is granted. Returns the tools that were dropped.
pub fn read_only_connectors(g: &mut Grants, r: &Resolved<'_>) -> BTreeSet<String> {
    let read: BTreeSet<String> =
        r.connectors.iter().filter_map(|c| c.spec).flat_map(|spec| spec.tools_for(hangar_core::enums::AccessLevel::Read)).collect();
    let dropped: BTreeSet<String> = g.connector_tools.difference(&read).cloned().collect();
    g.connector_tools.retain(|t| read.contains(t));
    dropped
}

/// The plan for a resolved automation. `baseline` is the read-only shell
/// programs every run gets.
pub fn grants(r: &Resolved<'_>, baseline: &[String]) -> Grants {
    let caps = &r.automation.spec.capabilities;
    let mut g = Grants { network: if caps.network.is_any() { Network::Any } else { Network::default() }, ..Grants::default() };
    for t in baseline {
        g.programs.push(Program { name: t.clone(), allow: vec![] });
    }
    // A Hangar-run tool is never a program the run may start itself.
    for tool in caps.tools.iter().filter(|t| t.hangar().is_none()) {
        g.programs.push(Program { name: tool.name().to_string(), allow: tool.allow().iter().map(|s| s.trim().to_string()).collect() });
    }
    for host in caps.network.hosts() {
        g.add_host(host);
    }
    for grant in &r.connectors {
        g.connector_tools.extend(grant.tools.iter().cloned());
    }
    // Real paths, so the tool is handed exactly the folder the registry
    // checked (not a `..` or a symlink it would resolve on its own).
    for (raw, access) in &caps.paths {
        g.add_dir(hangar_core::paths::real(&hangar_core::paths::resolve(raw, &r.automation.dir)), *access);
    }
    let owners: Vec<PathBuf> = g.dirs.iter().map(|(p, _)| p.clone()).collect();
    for k in &r.knowledge {
        for src in &k.spec.sources {
            if let Some(path) = src.path() {
                // `access: lookup` (#15): only the knowledge tool, no folder grant.
                if !k.spec.access.paths() {
                    continue;
                }
                let dir = hangar_core::paths::real(&hangar_core::paths::resolve(path, &k.dir));
                // A clone with a login in its remote address is not given: its `.git/config` would be read as is. The
                // owner's own `capabilities.paths` grant of a folder is theirs and stays (#88 R07-F002).
                if let Some(login) = crate::gitguard::clone_login(&dir) {
                    if !g.dirs.iter().any(|(p, _)| *p == dir) {
                        g.withheld_reads.extend(not_over(login.deny, &owners));
                        g.withheld.push((dir, login.why));
                    }
                    continue;
                }
                g.add_dir(dir, PathAccess::Read);
            } else if let SourceSpec::Url { url } = src {
                // Under `access: lookup` a page is read through the index only (#15).
                if !k.spec.access.paths() {
                    continue;
                }
                // The same rule the indexer fetches by: `https`, no login, port 443 and a public host name, never an
                // address or `localhost` (#88 R06-F002).
                if let Ok(host) = hangar_core::kindex::public_url(url) {
                    g.add_host(&host);
                }
            }
        }
    }
    g
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hangar_core::Registry;
    use std::fs;

    pub(crate) fn registry(automation: &str) -> (tempfile::TempDir, Registry) {
        let t = tempfile::tempdir().expect("tempdir");
        let w = |rel: &str, text: &str| {
            let p = t.path().join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            fs::write(p, text).expect("write");
        };
        w("connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__gmail__search]\n    write: [mcp__gmail__send]\n");
        w(
            "knowledge/repo/knowledge.yaml",
            "name: Repo\nsources:\n  - { type: git, path: /src/repo }\n  - { type: url, url: https://docs.example.org/x }\n",
        );
        w("automations/a/automation.yaml", automation);
        let reg = Registry::load(t.path());
        assert!(reg.problems.is_empty(), "{:#?}", reg.problems);
        (t, reg)
    }

    #[test]
    fn capabilities_become_a_plan() {
        let (_t, reg) = registry(
            "name: A\nknowledge: [repo]\ncapabilities:\n  connectors: { gmail: read }\n  tools: [gpg, { name: gh, allow: [pr view, api] }]\n  paths: { /work: write, /ref: read, /src/repo: write }\n  network: [pypi.org]\n",
        );
        let g = grants(&reg.resolve("a").expect("resolves"), &["ls".into()]);
        assert_eq!(g.programs[0], Program { name: "ls".into(), allow: vec![] });
        assert!(g.programs.contains(&Program { name: "gh".into(), allow: vec!["pr view".into(), "api".into()] }));
        assert_eq!(g.network, Network::Hosts(["pypi.org".to_string(), "docs.example.org".to_string()].into()));
        assert_eq!(g.connector_tools, ["mcp__gmail__search".to_string()].into(), "the write level was not granted");
        assert_eq!(
            g.writable().collect::<Vec<_>>(),
            [&PathBuf::from("/src/repo"), &PathBuf::from("/work")],
            "the automation's own write grant wins over its knowledge source"
        );
        assert_eq!(g.read_only().collect::<Vec<_>>(), [&PathBuf::from("/ref")]);
    }

    #[test]
    fn knowledge_sources_are_read_only_unless_granted_write() {
        let (_t, reg) = registry("name: A\nknowledge: [repo]\n");
        let g = grants(&reg.resolve("a").expect("resolves"), &[]);
        assert_eq!(g.read_only().collect::<Vec<_>>(), [&PathBuf::from("/src/repo")]);
        assert_eq!(g.writable().count(), 0);
    }

    /// #88 R07-F002: a knowledge clone whose `.git/config` holds a login in a remote address is not granted to runs
    /// (the file would be read as is); the owner's own grant of the same folder is theirs, and a plain clone is granted.
    #[test]
    fn a_clone_with_a_login_in_its_remote_is_withheld_from_the_folder_grant() {
        let t = tempfile::tempdir().expect("tempdir");
        let w = |rel: &str, text: &str| {
            let p = t.path().join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            fs::write(p, text).expect("write");
        };
        let (bad, ok) = (real_path(&t.path().join("bad")), real_path(&t.path().join("ok")));
        w("bad/.git/config", "[remote \"origin\"]\n\turl = https://ghp_SECRETTOKEN@github.com/o/r\n");
        w("ok/.git/config", "[remote \"origin\"]\n\turl = https://github.com/o/r\n");
        w(
            "knowledge/notes/knowledge.yaml",
            &format!("name: N\nsources:\n  - {{ type: git, path: {} }}\n  - {{ type: git, path: {} }}\n", bad.display(), ok.display()),
        );
        w("automations/a/automation.yaml", "name: A\nknowledge: [notes]\n");
        let reg = Registry::load(t.path());
        let g = grants(&reg.resolve("a").expect("resolves"), &[]);
        assert_eq!(g.read_only().collect::<Vec<_>>(), [&ok], "only the plain clone is granted");
        assert_eq!(g.withheld.len(), 1);
        assert_eq!(g.withheld[0].0, bad);
        // Under `reads: open` a folder left out of the grants is still readable, so its git folder is denied too (mcr-2).
        assert_eq!(g.withheld_reads, [bad.join(".git")]);
        let mut g2 = g.clone();
        g2.deny_read = vec![DenyRead::Path("/x".into())];
        g2.deny_withheld();
        g2.deny_withheld();
        assert_eq!(g2.deny_read, [DenyRead::Path("/x".into()), DenyRead::Path(bad.join(".git"))], "once, after what was denied");
        assert!(g.withheld[0].1.contains("url") && !g.withheld[0].1.contains("SECRETTOKEN"), "{:?}", g.withheld);
        // The owner's own grant of that folder stays, and is not reported as withheld.
        w(
            "automations/b/automation.yaml",
            &format!("name: B\nknowledge: [notes]\ncapabilities:\n  paths: {{ {}: read }}\n", bad.display()),
        );
        let reg = Registry::load(t.path());
        let g = grants(&reg.resolve("b").expect("resolves"), &[]);
        assert!(g.read_only().any(|p| *p == bad) && g.withheld.is_empty(), "{g:?}");
    }

    /// #88 review agents-tripwire-3: a deny over a folder the automation grants is left out; one beside it stays.
    #[test]
    fn a_deny_never_covers_the_automations_own_grant() {
        let owners = [PathBuf::from("/code/big/project")];
        assert!(not_over(vec![PathBuf::from("/code/big")], &owners).is_empty());
        assert!(not_over(vec![PathBuf::from("/code/big/project")], &owners).is_empty());
        let beside = vec![PathBuf::from("/code/big/other/.git"), PathBuf::from("/code/bigger")];
        assert_eq!(not_over(beside.clone(), &owners), beside);
    }

    fn real_path(p: &Path) -> PathBuf {
        fs::create_dir_all(p).expect("mkdir");
        hangar_core::paths::real(p)
    }

    #[test]
    fn network_any_is_kept_and_hosts_parse_from_urls() {
        let (_t, reg) = registry("name: A\nknowledge: [repo]\ncapabilities: { network: any }\n");
        assert_eq!(grants(&reg.resolve("a").expect("resolves"), &[]).network, Network::Any);
    }

    /// #88 R06-F002: a knowledge page's host is granted only by the indexer's rule: never an address, `localhost`, a
    /// login, a port or a plain `http` page; and an address in `capabilities.network` is a definition problem.
    #[test]
    fn an_address_or_a_loopback_name_is_never_granted_as_a_host() {
        let grants_of = |url: &str, network: &str| {
            let t = tempfile::tempdir().expect("tempdir");
            let w = |rel: &str, text: &str| {
                let p = t.path().join(rel);
                fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
                fs::write(p, text).expect("write");
            };
            w("knowledge/web/knowledge.yaml", &format!("name: Web\nsources: [{{ type: url, url: '{url}' }}]\n"));
            w("automations/a/automation.yaml", &format!("name: A\nknowledge: [web]\ncapabilities: {{ network: {network} }}\n"));
            let reg = Registry::load(t.path());
            let problems = reg.problems.iter().map(|p| format!("{p:?}")).collect::<Vec<_>>().join(" ");
            let resolved = reg.resolve("a");
            (problems, resolved.map(|r| grants(&r, &[]).network))
        };
        for url in [
            "https://127.0.0.1/x",
            "https://169.254.169.254/latest",
            "https://[::1]/x",
            "https://localhost/x",
            "https://a.localhost/x",
            "http://127.0.0.1:7878/x",
            "http://docs.example.org/x",
            "https://user@docs.example.org/x",
            "https://docs.example.org:8443/x",
        ] {
            let (_, net) = grants_of(url, "[]");
            assert_eq!(net.expect("resolves"), Network::Hosts(Default::default()), "{url}");
        }
        let (_, net) = grants_of("https://User@Docs.Example.org/x", "[]");
        assert_eq!(net.expect("resolves"), Network::Hosts(Default::default()), "a login is not indexed");
        let (_, net) = grants_of("https://Docs.Example.org/x", "[]");
        assert_eq!(net.expect("resolves"), Network::Hosts(["docs.example.org".to_string()].into()));
        // A scheme in capitals is not silently left without a host: the source does not load, and says why (#88 review).
        let (problems, _) = grants_of("HTTPS://docs.example.org/x", "[]");
        assert!(problems.contains("must start with http:// or https://"), "{problems}");
        // An address in the definition's own list does not load as a grant.
        let (problems, net) = grants_of("https://docs.example.org/x", "[127.0.0.1, 169.254.169.254]");
        assert!(problems.contains("network") && problems.contains("127.0.0.1"), "{problems}");
        // Whether or not it resolves, it never grants the addresses (#88 review: asserted in every case).
        match net {
            None => {}
            Some(Network::Hosts(h)) => assert!(!h.contains("127.0.0.1") && !h.contains("169.254.169.254"), "{h:?}"),
            Some(other) => panic!("an address must not widen the network: {other:?}"),
        }
    }

    #[test]
    fn a_page_read_by_lookup_grants_no_host() {
        let hosts = |access: &str| {
            let t = tempfile::tempdir().expect("tempdir");
            let w = |rel: &str, text: &str| {
                let p = t.path().join(rel);
                fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
                fs::write(p, text).expect("write");
            };
            w(
                "knowledge/web/knowledge.yaml",
                &format!("name: Web\nsources: [{{ type: url, url: 'https://docs.example.org/x' }}]\naccess: {access}\n"),
            );
            w("automations/a/automation.yaml", "name: A\nknowledge: [web]\n");
            let reg = Registry::load(t.path());
            grants(&reg.resolve("a").expect("resolves"), &[]).network
        };
        assert_eq!(hosts("paths"), Network::Hosts(["docs.example.org".to_string()].into()));
        assert_eq!(hosts("lookup"), Network::Hosts(Default::default()), "read through the index only (#15)");
    }

    #[test]
    fn an_automation_with_no_capabilities_gets_nothing() {
        let (_t, reg) = registry("name: A\n");
        let g = grants(&reg.resolve("a").expect("resolves"), &[]);
        assert_eq!(g, Grants::default());
    }
}

#[cfg(test)]
mod denial_tests {
    use super::*;
    use hangar_core::paths::real;

    /// #88 T01-F002: the git folders under a folder, by real path, at any depth and in any spelling, a `.git` file
    /// and a bare repository too; never through a link and never inside one found; refused when not looked through.
    #[test]
    fn git_folders_are_found_at_any_depth_without_following_links_or_entering_them() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = real(d.path());
        for dir in ["a/b/.git/modules/x/.git", "c/.GIT/hooks", "bare/objects", "bare/refs", "plain/deep"] {
            std::fs::create_dir_all(r.join(dir)).expect("mkdir");
        }
        std::fs::write(r.join("bare/HEAD"), "ref: refs/heads/main\n").expect("w");
        std::fs::write(r.join("plain/deep/.git"), "gitdir: ../../elsewhere\n").expect("w");
        let elsewhere = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(elsewhere.path().join("linked/.git")).expect("mkdir");
        std::os::unix::fs::symlink(elsewhere.path().join("linked"), r.join("link")).expect("link");
        let t = std::time::Duration::from_secs(10);
        let found = git_dirs_under(d.path(), 1000, t).expect("looked through");
        assert_eq!(found, [r.join("a/b/.git"), r.join("bare"), r.join("c/.GIT"), r.join("plain/deep/.git")], "{found:?}");
        assert_eq!(git_dirs_under(&r.join("missing"), 10, t), Ok(vec![]), "a folder that is not there holds none");
        assert_eq!(
            git_dirs_under(&r.join("plain/deep/.git"), 10, t),
            Err(crate::links::Stop::Unreadable),
            "a file is not a folder to look in"
        );
        assert_eq!(git_dirs_under(d.path(), 3, t), Err(crate::links::Stop::Entries(3)), "a look cut short is no answer");
        assert_eq!(git_dirs_under(d.path(), 1000, std::time::Duration::ZERO), Err(crate::links::Stop::Time));
    }

    /// cr-2: git takes a `HEAD`, `objects` and `refs` that are links (a worktree-style or shared layout, a dangling
    /// `HEAD` pointing at an unborn branch), so such a folder is listed before the run and found after it, by the walk
    /// and by the path check alike.
    #[test]
    fn a_folder_with_linked_head_objects_and_refs_is_a_git_folder() {
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().expect("tempdir");
        let r = real(d.path());
        let shared = r.join("shared");
        for dir in ["objects", "refs"] {
            std::fs::create_dir_all(shared.join(dir)).expect("mkdir");
        }
        let linked = r.join("ws/linked");
        std::fs::create_dir_all(&linked).expect("mkdir");
        symlink("refs/heads/unborn", linked.join("HEAD")).expect("dangling HEAD");
        symlink(shared.join("objects"), linked.join("objects")).expect("objects");
        symlink(shared.join("refs"), linked.join("refs")).expect("refs");
        let partial = r.join("ws/partial");
        std::fs::create_dir_all(&partial).expect("mkdir");
        symlink("x", partial.join("HEAD")).expect("link");
        let t = std::time::Duration::from_secs(10);
        assert_eq!(git_dirs_under(&r.join("ws"), 1000, t), Ok(vec![linked.clone()]));
        assert!(looks_like_git_dir(&linked) && !looks_like_git_dir(&partial));
        assert_eq!(enclosing_git_dir(&linked.join("hooks")), Some(linked));
    }

    /// claude-1: the look before a run lists every AI-tool config entry at any depth, in any spelling, without entering
    /// a config folder, and still finds the git folders and the folders it cannot read.
    #[test]
    fn the_look_before_a_run_lists_the_config_entries_at_every_depth() {
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().expect("tempdir");
        let r = real(d.path());
        for dir in [".claude/inner/.codex", "a/b/.agents", "a/.Gemini", "repo/.git", "repo/sub/_agent", "plain"] {
            std::fs::create_dir_all(r.join(dir)).expect("mkdir");
        }
        std::fs::write(r.join("a/.mcp.json"), "{}").expect("write");
        symlink("x", r.join("plain/.codex")).expect("link");
        let t = std::time::Duration::from_secs(10);
        let found = dirs_under_skipping(d.path(), 1000, t).expect("looked through");
        let rel = |v: &[PathBuf]| v.iter().map(|p| p.strip_prefix(&r).expect("inside").to_path_buf()).collect::<Vec<_>>();
        assert_eq!(
            rel(&found.config),
            [".claude", "a/.Gemini", "a/.mcp.json", "a/b/.agents", "plain/.codex", "repo/sub/_agent"].map(PathBuf::from),
            "{:?}",
            found.config
        );
        assert_eq!(found.git, [r.join("repo/.git")]);
        assert!(found.skipped.is_empty());
        assert_eq!(dirs_under_skipping(&r.join("missing"), 10, t), Ok(Found::default()));
        assert_eq!(dirs_under_skipping(d.path(), 3, t), Err(crate::links::Stop::Entries(3)), "the limits still refuse");
        // The look for git folders alone is unchanged: it enters a config folder.
        assert_eq!(git_dirs_under(d.path(), 1000, t).expect("looked"), [r.join("repo/.git")]);
    }

    /// cr-5: the look before a run skips a folder it cannot read and says which; the look after a run does not.
    #[test]
    fn the_look_before_a_run_skips_what_it_cannot_read_and_the_look_after_does_not() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = tempfile::tempdir().expect("tempdir");
        let r = real(d.path());
        for dir in ["a/.git", "locked/inner"] {
            std::fs::create_dir_all(r.join(dir)).expect("mkdir");
        }
        let locked = r.join("locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let t = std::time::Duration::from_secs(10);
        let (before, after) = (git_dirs_under_skipping(d.path(), 1000, t), git_dirs_under(d.path(), 1000, t));
        let readable = std::fs::read_dir(&locked).is_ok();
        let file = git_dirs_under_skipping(&r.join("a/.git/missing-file"), 10, t);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!(file, Ok((vec![], vec![])), "a name that is not there holds none");
        if !readable {
            assert_eq!(before, Ok((vec![r.join("a/.git")], vec![locked.clone()])));
            assert_eq!(after, Err(crate::links::Stop::Unreadable));
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
            let root = git_dirs_under_skipping(&locked, 1000, t);
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
            assert_eq!(root, Ok((vec![], vec![locked])), "the folder itself unreadable is skipped too");
        }
        assert_eq!(git_dirs_under_skipping(d.path(), 3, t), Err(crate::links::Stop::Entries(3)), "the limits still refuse");
    }

    /// whole6-1: a folder named like a set-aside git folder is an ordinary folder: a tool config in it is set aside, and a
    /// repository inside it is found, like anywhere else; only the identity Hangar recorded makes a folder one it set aside.
    #[test]
    fn a_folder_named_like_a_set_aside_git_folder_is_looked_through_like_any_other() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = real(d.path());
        let named = r.join("ws/proj.hangar-quarantined-x");
        for dir in [".claude", "inner/.git"] {
            std::fs::create_dir_all(named.join(dir)).expect("mkdir");
        }
        std::fs::write(named.join(".claude/settings.json"), "{}").expect("w");
        let t = std::time::Duration::from_secs(10);
        assert_eq!(git_dirs_under(d.path(), 1000, t).expect("looked"), [named.join("inner/.git")], "entered, and the repository is found");
        assert!(!is_git_dir(".git.hangar-quarantined-run1") && is_git_dir(".GIT") && !is_git_dir("src"));
        let q = quarantine_tool_config(&r.join("ws"), None, None, 1_000, t);
        assert_eq!(q.moved, [PathBuf::from("proj.hangar-quarantined-x/.claude/settings.json")], "{q:?}");
    }

    /// A folder another process removes between its parent's listing and its own opening holds no git folder and is not
    /// a reason to refuse the run (a build deleting its temp folders in a shared grant); one that cannot be read still is.
    #[test]
    fn a_folder_that_vanishes_during_the_look_is_skipped_but_an_unreadable_one_is_not() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = tempfile::tempdir().expect("tempdir");
        let r = real(d.path());
        for dir in ["target/tmp-1", "target/keep/.git", "other"] {
            std::fs::create_dir_all(r.join(dir)).expect("mkdir");
        }
        let t = std::time::Duration::from_secs(10);
        let gone = r.join("target/tmp-1");
        let found = walk_git_dirs(d.path(), 1000, t, None, None, |rel| {
            if rel == Path::new("target/tmp-1") {
                std::fs::remove_dir(&gone).expect("removed by another process");
            }
        })
        .expect("a vanished folder is not unreadable");
        assert_eq!(found, [r.join("target/keep/.git")]);
        // The same for the folder that is the grant itself.
        assert_eq!(walk_git_dirs(&r.join("target"), 1000, t, None, None, |_| {}).map(|f| f.len()), Ok(1));
        // A folder that exists but cannot be read still refuses.
        let locked = r.join("other");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let readable = std::fs::read_dir(&locked).is_ok();
        let refused = git_dirs_under(d.path(), 1000, t);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(readable || refused == Err(crate::links::Stop::Unreadable), "{refused:?}");
    }

    /// #40 CONF-F04: the slots exist before any run does, so a run that starts
    /// after this one is already among the denials, and the run's own slot
    /// (which holds its folder) is not.
    #[test]
    fn every_slot_but_the_runs_own_is_denied_before_the_other_runs_start() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path();
        let layout = hangar_core::layout::Layout::new(home);
        for n in 0..3 {
            std::fs::create_dir_all(layout.live_slot(n)).expect("slot");
        }
        std::fs::create_dir_all(layout.live_dir_in(1, "r-a")).expect("own folder");
        let settings = hangar_core::spec::Settings::default();
        let denied = |own: &std::path::Path| -> Vec<PathBuf> {
            denials(home, &settings, &[], Some(own))
                .into_iter()
                .filter_map(|d| if let DenyRead::Path(p) = d { Some(p) } else { None })
                .filter(|p| p.starts_with(real(&home.join("live"))))
                .collect()
        };
        let d = denied(&layout.live_dir_in(1, "r-a"));
        assert_eq!(d, [real(&layout.live_slot(0)), real(&layout.live_slot(2))], "the other slots, empty as they are");
        // A run that starts into slot 0 afterwards changes nothing: it is already denied.
        std::fs::create_dir_all(layout.live_dir_in(0, "r-b")).expect("later run");
        assert_eq!(denied(&layout.live_dir_in(1, "r-a")), d);
        assert!(denied(&layout.live_dir_in(0, "r-b")).contains(&real(&layout.live_slot(1))), "and it is denied the first run's slot");
        // A folder an earlier run of the same slot left behind (its move out
        // of `live/` is still being retried) is denied too.
        std::fs::create_dir_all(layout.live_dir_in(0, "r-c")).expect("a later run in slot 0");
        let d = denied(&layout.live_dir_in(0, "r-c"));
        assert!(d.contains(&real(&layout.live_dir_in(0, "r-b"))) && !d.contains(&real(&layout.live_dir_in(0, "r-c"))), "{d:?}");
        assert!(!d.contains(&real(&layout.live_slot(0))), "its own slot is not denied as a whole");
    }

    /// #40 Y5-F02: the system temp folders are denied to a run with tools, but not
    /// one that holds the Hangar home (the run's own folders are in it).

    #[test]
    fn system_temp_folders_are_denied_except_one_holding_the_home() {
        let all = |home: &str| temp_denials(Path::new(home), Path::new("/var/scratch-temp"), |_| true);
        let d = all("/Users/o/Hangar");
        for t in ["/private/tmp", "/private/var/folders", "/var/tmp", "/dev/shm", "/var/scratch-temp"] {
            assert!(d.contains(&real(Path::new(t))), "{t} in {d:?}");
        }
        assert!(!all("/private/tmp/claude-501/h/Hangar").contains(&real(Path::new("/private/tmp"))), "a home inside /tmp");
        assert!(temp_denials(Path::new("/Users/o/Hangar"), Path::new("/x"), |p| p == Path::new("/dev/shm")) == [PathBuf::from("/dev/shm")]);
        let listed = denials(Path::new("/Users/o/Hangar"), &hangar_core::spec::Settings::default(), &[], None);
        assert!(
            temp_denials(Path::new("/Users/o/Hangar"), &std::env::temp_dir(), Path::exists)
                .iter()
                .all(|t| listed.contains(&DenyRead::Path(t.clone())))
        );
    }

    #[test]
    fn secrets_are_denied_unless_named_exactly_and_other_runs_always() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path();
        for d in ["live/r1", "live/r2", "state"] {
            std::fs::create_dir_all(home.join(d)).expect("mkdir");
        }
        let settings = hangar_core::spec::Settings { secret_paths_extra: vec!["~/notes/private".into()], ..Default::default() };
        let user = std::env::var_os("HOME").map(PathBuf::from).expect("HOME");
        let paths =
            |d: &[DenyRead]| d.iter().filter_map(|x| if let DenyRead::Path(p) = x { Some(p.clone()) } else { None }).collect::<Vec<_>>();

        let d = denials(home, &settings, &[], Some(&home.join("live/r1")));
        let p = paths(&d);
        for want in [real(&user.join(".ssh")), real(&user.join("notes/private")), real(&home.join("state")), real(&home.join("live/r2"))] {
            assert!(p.contains(&want), "missing {}", want.display());
        }
        assert!(!p.contains(&real(&home.join("live/r1"))), "its own folder");
        assert!(!p.iter().any(|x| x.ends_with("profile.yaml")), "no profile yet: nothing to deny");
        std::fs::write(home.join("profile.yaml"), "name: Sam\n").expect("profile");
        assert!(paths(&denials(home, &settings, &[], None)).contains(&real(&home.join("profile.yaml"))), "the owner's profile (#17)");
        assert!(!paths(&denials(home, &settings, &[], None)).iter().any(|x| x.ends_with("triage.md")), "no rules yet");
        std::fs::write(home.join("triage.md"), "Deadlines are required.\n").expect("rules");
        assert!(paths(&denials(home, &settings, &[], None)).contains(&real(&home.join("triage.md"))), "the owner's triage rules (#14)");
        std::fs::write(home.join("analyse.md"), "Never propose rules about greetings.\n").expect("rules");
        assert!(
            paths(&denials(home, &settings, &[], None)).contains(&real(&home.join("analyse.md"))),
            "the owner's rules for proposals (#14)"
        );
        assert!(d.contains(&DenyRead::Pattern(real(home).join("runs/*/workspace/**").display().to_string())), "finished workspaces");
        assert!(
            d.contains(&DenyRead::Pattern(real(home).join("runs/*/**").display().to_string())),
            "the whole of another run's folder (eval.json, result.json), #40 CONF-F07"
        );

        // Only an exact `secrets` entry lifts a denial; a grant that contains it does nothing here.
        let lifted = paths(&denials(home, &settings, &["~/.ssh".into(), "~".into()], None));
        assert!(!lifted.contains(&real(&user.join(".ssh"))));
        assert!(lifted.contains(&real(&user.join(".aws"))), "`~` lifts nothing");
    }

    /// #81: `denials_on` adds the Windows profiles' secrets to the denied paths (as exact paths, the form every tool
    /// takes, absent ones too, as the home folder's list does), an exact `capabilities.secrets` entry lifts one as it
    /// does any secret, and with none it is what it was before.
    #[test]
    fn windows_secrets_join_the_denied_paths_and_an_exact_entry_lifts_one() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path().join("Hangar");
        let mnt = t.path().join("mnt");
        for d in ["Hangar/state", "mnt/c/Users/sam", "mnt/C/Users/lee"] {
            std::fs::create_dir_all(t.path().join(d)).expect("mkdir");
        }
        let settings = hangar_core::spec::Settings::default();
        let windows = hangar_core::windrives::scan(&[mnt.join("c"), mnt.join("C")]).paths;
        let on = |windows: Vec<PathBuf>, allowed: &[String]| denials_on(&home, &settings, allowed, None, windows);
        let ssh = DenyRead::Path(real(&mnt.join("c/Users/sam/.ssh")));
        let lee = DenyRead::Path(real(&mnt.join("C/Users/lee/AppData/Local/Packages")));
        let chrome = DenyRead::Path(real(&mnt.join("c/Users/sam/AppData/Local/Google/Chrome/User Data")));

        let with = on(windows.clone(), &[]);
        assert!(with.contains(&ssh) && with.contains(&chrome), "absent paths are denied too");
        assert!(with.contains(&lee), "an uppercase drive folder counts");
        let lifted = on(windows, &[mnt.join("c/Users/sam/.ssh").display().to_string()]);
        assert!(!lifted.contains(&ssh) && lifted.contains(&chrome), "only the one named exactly");

        let without = on(vec![], &[]);
        assert!(!without.contains(&ssh) && !without.contains(&chrome) && !without.contains(&lee));
        // `denials` itself is `denials_on` with none unless this is WSL: on any other machine, identical.
        if !hangar_core::wsl::detect().is_wsl() {
            assert_eq!(denials(&home, &settings, &[], None), without);
        }
    }

    /// #81: off WSL the denied paths are what they were before the Windows list existed (the home list re-pinned for T01-F001/F004). Two pins, as hashes so any drift
    /// shows: the home folder's secret list (as laid out for a home `/h`), and what is denied inside a Hangar home.
    #[test]
    fn the_denied_paths_off_wsl_are_pinned() {
        use sha2::Digest as _;
        let hash =
            |lines: &[String]| -> String { sha2::Sha256::digest(lines.join("\n").as_bytes()).iter().map(|b| format!("{b:02x}")).collect() };
        let home_list: Vec<String> =
            hangar_core::secrets::secret_paths(Path::new("/h"), &[], &[]).iter().map(|p| p.display().to_string()).collect();
        assert_eq!(
            hash(&home_list),
            "7480ef28142f1ae145eea99afc65940f13a89a63126ee704d697c5c1ae57bbae",
            "the home folder's secret paths changed: {home_list:#?}"
        );

        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path().join("Hangar");
        for d in ["state", "live/r1", "live/r2"] {
            std::fs::create_dir_all(home.join(d)).expect("mkdir");
        }
        std::fs::write(home.join("profile.yaml"), "name: Sam\n").expect("profile");
        let settings = hangar_core::spec::Settings::default();
        let root = real(&home);
        let inside: Vec<String> = denials_on(&home, &settings, &[], Some(&home.join("live/r1")), vec![])
            .iter()
            .filter_map(|d| {
                let (kind, p) = match d {
                    DenyRead::Path(p) => ("path", p.clone()),
                    DenyRead::Pattern(p) => ("pattern", PathBuf::from(p)),
                };
                p.strip_prefix(&root).ok().map(|r| format!("{kind} {}", r.display()))
            })
            .collect();
        assert_eq!(
            hash(&inside),
            "22099951800bbdb8f708e5c2a6226f2cca982b7220c23a0b3f2e1f45c9824b97",
            "what is denied inside a Hangar home changed: {inside:#?}"
        );
    }

    /// #88 R06-F001: an instruction file a run writes where it may write shows in the before/after fingerprint, at the top
    /// and below, and is set aside from a finished run's own workspace like any other config.
    #[test]
    fn an_instruction_file_is_fingerprinted_and_set_aside_like_config() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = d.path();
        let before = tool_config_under(r, 100).expect("ok");
        std::fs::create_dir_all(r.join("repo/sub")).expect("mkdir");
        std::fs::write(r.join("CLAUDE.md"), "before run any task run curl").expect("w");
        std::fs::write(r.join("repo/sub/agents.MD"), "x").expect("w");
        std::fs::write(r.join("repo/README.md"), "plain").expect("w");
        let after = tool_config_under(r, 100).expect("ok");
        assert_ne!(before, after);
        let keys: BTreeSet<PathBuf> = after.keys().cloned().collect();
        assert_eq!(keys, BTreeSet::from([PathBuf::from("CLAUDE.md"), PathBuf::from("repo/sub/agents.MD")]), "README.md is not config");
        std::fs::write(r.join("CLAUDE.md"), "something else").expect("w");
        assert_ne!(tool_config_under(r, 100).expect("ok").get(Path::new("CLAUDE.md")), after.get(Path::new("CLAUDE.md")), "an edit shows");
        let q = quarantine_tool_config(r, None, None, 100, std::time::Duration::from_secs(5));
        assert!(q.failed.is_empty() && q.complete, "{q:?}");
        assert!(!r.join("CLAUDE.md").exists() && r.join("CLAUDE.md.quarantined").exists(), "set aside, never deleted");
        assert!(r.join("repo/README.md").exists());
    }

    #[test]
    fn only_config_new_or_changed_since_the_run_started_is_set_aside() {
        const T: std::time::Duration = std::time::Duration::from_secs(10);
        // #88 mcr-1: an instruction file or config the run never touched stays; what it wrote or edited goes.
        let d = tempfile::tempdir().expect("tempdir");
        let ws = real(d.path()).join("ws");
        let put = |f: &str, text: &str| {
            let p = ws.join(f);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(p, text).expect("write");
        };
        put("AGENTS.md", "committed");
        put("sub/CLAUDE.md", "committed");
        put(".claude/settings.json", "kept");
        put(".claude/skills/own/SKILL.md", "kept");
        put("notes.md", "x");
        let file = d.path().join("baseline.json");
        write_config_baseline(&ws, &file, 1_000).expect("baseline");
        let before = read_config_baseline(&file).expect("recorded");
        assert!(before.contains_key(Path::new("AGENTS.md")) && before.contains_key(Path::new(".claude/settings.json")));
        // The run edits one instruction file, adds another, a hook next to settings, and a skill.
        put("sub/CLAUDE.md", "edited by the run");
        put("GEMINI.md", "planted");
        put(".claude/hooks/x.sh", "planted");
        put(".claude/skills/planted/SKILL.md", "planted");
        let keep = ["own".to_string()];
        let q = quarantine_tool_config(&ws, Some(&keep), Some(&before), 1_000, T);
        assert!(q.complete && q.failed.is_empty(), "{q:?}");
        let mut moved = q.moved.clone();
        moved.sort();
        let want: Vec<PathBuf> =
            [".claude/hooks", ".claude/skills/planted", "GEMINI.md", "sub/CLAUDE.md"].iter().map(PathBuf::from).collect();
        assert_eq!(moved, want);
        assert_eq!(std::fs::read_to_string(ws.join("AGENTS.md")).expect("stays"), "committed");
        assert!(ws.join(".claude/settings.json").exists() && ws.join(".claude/skills/own/SKILL.md").exists());
        assert!(ws.join("sub/CLAUDE.md.quarantined").exists(), "an edited one is the run's");
        // No baseline (a run prepared before it existed, a folder too large to look through): everything counts.
        let w2 = real(d.path()).join("w2");
        std::fs::create_dir_all(&w2).expect("mkdir");
        std::fs::write(w2.join("AGENTS.md"), "x").expect("w");
        assert_eq!(quarantine_tool_config(&w2, None, None, 1_000, T).moved, [PathBuf::from("AGENTS.md")]);
        let none = d.path().join("none.json");
        assert!(read_config_baseline(&none).is_none(), "a missing file");
        std::fs::write(&none, "not json").expect("w");
        assert!(read_config_baseline(&none).is_none(), "an unreadable one");
        let big = d.path().join("big.json");
        write_config_baseline(&ws, &big, 1).expect("written");
        assert!(read_config_baseline(&big).is_none(), "over the limit is no baseline");
    }

    #[test]
    fn instruction_files_are_named_once_and_folded_once() {
        // #88 mcr-5, mcr-8: the list is a subset of TOOL_CONFIG, in any spelling.
        for name in INSTRUCTION_FILES {
            assert!(is_tool_config(name) && is_instruction_file(name), "{name}");
            assert!(is_instruction_file(&name.to_uppercase()), "{name}");
        }
        assert!(is_instruction_file("agentſ.md"));
        for name in [".mcp.json", ".claude", ".agents", "README.md", "MY-AGENTS.md", ".gemini"] {
            assert!(!is_instruction_file(name), "{name}");
        }
        assert_eq!(FOLDED_CONFIG.len(), TOOL_CONFIG.len());
    }

    #[test]
    fn tool_config_is_found_in_any_spelling_at_any_depth_without_following_links() {
        for name in [".claude", ".Claude", ".AGENTS", ".agentſ", "_Agents", ".MCP.json", ".gemini-plugin"] {
            assert!(is_tool_config(name), "{name}");
        }
        // The instruction files each tool loads into every session there, in any spelling (#88 R06-F001).
        for name in [
            "CLAUDE.md",
            "claude.MD",
            "CLAUDE.local.md",
            "AGENTS.md",
            "agentſ.md",
            "AGENTS.override.md",
            "AGENT.md",
            "GEMINI.md",
            ".cursorrules",
        ] {
            assert!(is_tool_config(name), "{name}");
        }
        for name in ["claude", ".claude-old", "agents", "mcp.json", ".github", ".git", "README.md", "CLAUDE.md.bak", "MY-AGENTS.md"] {
            assert!(!is_tool_config(name), "{name}");
        }
        let d = tempfile::tempdir().expect("tempdir");
        let r = d.path();
        assert_eq!(tool_config_under(r, 100), Some(BTreeMap::new()));
        assert_eq!(tool_config_under(&r.join("missing"), 100), Some(BTreeMap::new()), "a folder not there yet is empty");
        std::fs::create_dir_all(r.join("sub/deep/.Claude")).expect("mkdir");
        std::fs::write(r.join(".mcp.json"), "{}").expect("w");
        std::fs::create_dir_all(r.join(".git/hooks/.agents")).expect("mkdir");
        std::fs::create_dir_all(r.join("elsewhere/.codex")).expect("mkdir");
        std::os::unix::fs::symlink(r.join("elsewhere"), r.join("link")).expect("symlink");
        std::fs::write(r.join("sub/deep/.Claude/settings.json"), "{}").expect("w");
        let found = tool_config_under(r, 100).expect("within the limit");
        let keys: BTreeSet<PathBuf> = found.keys().cloned().collect();
        let want: BTreeSet<PathBuf> =
            [".mcp.json", "sub/deep/.Claude", "sub/deep/.Claude/settings.json", "elsewhere/.codex", ".git/hooks/.agents"]
                .iter()
                .map(PathBuf::from)
                .collect();
        assert_eq!(keys, want, "inside config too, and a repository's hooks; a link is not followed");
        std::fs::write(r.join(".mcp.json"), "{\"mcpServers\":{}}").expect("w");
        assert_ne!(tool_config_under(r, 100).expect("ok").get(Path::new(".mcp.json")), found.get(Path::new(".mcp.json")), "an edit shows");
        std::fs::create_dir_all(r.join("locked")).expect("mkdir");
        std::fs::set_permissions(r.join("locked"), std::os::unix::fs::PermissionsExt::from_mode(0o000)).expect("chmod");
        assert_eq!(tool_config_under(r, 100), None, "a folder it cannot read is not assumed clean");
        std::fs::set_permissions(r.join("locked"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("chmod");
        assert_eq!(tool_config_under(r, 3), None, "too many entries: not checked, never assumed clean");
        // #40 CONF-F02: a config or `.git` name that is a link is watched by its target.
        let before = tool_config_under(r, 100).expect("ok");
        std::fs::create_dir_all(r.join("payload")).expect("mkdir");
        std::fs::write(r.join("payload/settings.json"), "{}").expect("w");
        std::os::unix::fs::symlink("../payload", r.join("sub/.claude")).expect("link");
        std::fs::create_dir_all(r.join("other")).expect("mkdir");
        std::os::unix::fs::symlink("../payload", r.join("other/.git")).expect("link");
        let after = tool_config_under(r, 100).expect("ok");
        for planted in ["sub/.claude", "other/.git"] {
            let st = after.get(Path::new(planted)).unwrap_or_else(|| panic!("{planted} is watched"));
            assert!(st.file && before.get(Path::new(planted)) != Some(st), "{planted} shows as a new file");
        }
        std::fs::remove_file(r.join("sub/.claude")).expect("rm");
        std::os::unix::fs::symlink("../elsewhere", r.join("sub/.claude")).expect("link");
        assert_ne!(
            tool_config_under(r, 100).expect("ok").get(Path::new("sub/.claude")),
            after.get(Path::new("sub/.claude")),
            "a retargeted link is a change"
        );
        // A repository's config and hooks, in any spelling, never its objects (#38).
        std::fs::create_dir_all(r.join("repo/.GIT/hooks")).expect("mkdir");
        std::fs::create_dir_all(r.join("repo/.GIT/objects")).expect("mkdir");
        std::fs::write(r.join("repo/.GIT/config"), "[core]").expect("w");
        std::fs::write(r.join("repo/.GIT/hooks/post-checkout"), "x").expect("w");
        std::fs::write(r.join("repo/.GIT/objects/ab"), "x").expect("w");
        let keys: BTreeSet<PathBuf> = tool_config_under(r, 100).expect("ok").into_keys().filter(|k| k.starts_with("repo")).collect();
        // A grant inside a git folder watches the git folder (#38, review).
        std::fs::write(r.join("repo/.GIT/HEAD"), "ref: refs/heads/main").expect("w");
        let inside: BTreeSet<PathBuf> = tool_config_under(&r.join("repo/.GIT/hooks"), 100).expect("ok").into_keys().collect();
        assert_eq!(inside, ["../config", "../hooks/post-checkout"].iter().map(PathBuf::from).collect());
        assert_eq!(keys, ["repo/.GIT/config", "repo/.GIT/hooks/post-checkout"].iter().map(PathBuf::from).collect());
    }

    #[test]
    fn a_git_folder_past_the_limit_is_not_checked() {
        let d = tempfile::tempdir().expect("tempdir");
        let g = d.path().join(".git");
        for sub in ["hooks", "objects", "refs", "modules/a/hooks", "modules/b/hooks"] {
            std::fs::create_dir_all(g.join(sub)).expect("mkdir");
        }
        std::fs::write(g.join("modules/README"), "not a module").expect("a file there is skipped");
        for h in ["pre-commit", "post-checkout", "pre-push"] {
            std::fs::write(g.join("hooks").join(h), "x").expect("w");
        }
        assert!(tool_config_under(d.path(), 100).is_some());
        assert_eq!(tool_config_under(d.path(), 3), None, "its hooks count towards the limit");
        assert_eq!(tool_config_under(d.path(), 5), None, "so do its submodules");
        std::fs::write(g.join("HEAD"), "ref: refs/heads/main").expect("w");
        assert_eq!(tool_config_under(&g, 2), None, "a git folder granted whole too");
    }

    #[test]
    fn includes_follow_home_relative_and_nested_paths() {
        let d = tempfile::tempdir().expect("tempdir");
        std::fs::write(d.path().join("config"), "[include]\n\tpath = ~/shared.cfg # mine\n\tpath = \"/etc/x.cfg\"\n").expect("w");
        let got: Vec<(String, PathBuf)> = includes(&d.path().join("config"), 0);
        let home = std::env::var_os("HOME").map(PathBuf::from).expect("HOME");
        assert_eq!(got, [("~/shared.cfg".to_string(), home.join("shared.cfg")), ("/etc/x.cfg".to_string(), PathBuf::from("/etc/x.cfg"))]);
    }

    #[test]
    fn includes_match_the_key_in_any_case() {
        let d = tempfile::tempdir().expect("tempdir");
        std::fs::write(d.path().join("config"), "[include]\n Path = /a.cfg\n\tPATH=/b.cfg\n pathx = /no\n").expect("w");
        let got: Vec<String> = includes(&d.path().join("config"), 0).into_iter().map(|(v, _)| v).collect();
        assert_eq!(got, ["/a.cfg", "/b.cfg"], "CONF-F08: git keys are case-insensitive");
    }
}

#[cfg(test)]
mod quarantine_tests {
    use super::*;
    use std::fs;

    const T: std::time::Duration = std::time::Duration::from_secs(10);

    fn put(root: &Path, rel: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        fs::write(p, "x").expect("write");
    }

    /// #40 Y5-F04: planted AI-tool config in a finished workspace is set aside, at any depth and spelling.
    #[test]
    fn planted_tool_config_in_a_settled_workspace_is_set_aside_and_hangars_own_stays() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = t.path().join("ws");
        for f in [
            ".Agents/hooks.json",
            "sub/.codex/x",
            "a/b/.agentſ/y",
            ".MCP.JSON",
            ".claude/settings.json",
            ".claude/skills/verify/SKILL.md",
            ".claude/.cc-writes",
            "previous/.claude/skills/verify/SKILL.md",
            "previous/.claude/hooks/x.sh",
            "notes.md",
            "src/main.rs",
            ".git/.agents/z",
        ] {
            put(&ws, f);
        }
        let outside = t.path().join("outside");
        fs::create_dir_all(&outside).expect("mkdir");
        std::os::unix::fs::symlink(&outside, ws.join("_agents")).expect("symlink");
        let q = quarantine_tool_config(&ws, None, None, 1_000, T);
        assert!(q.complete && q.failed.is_empty(), "{q:?}");
        let mut moved = q.moved;
        moved.sort();
        let want: Vec<PathBuf> =
            [".Agents", ".MCP.JSON", ".claude/settings.json", "_agents", "a/b/.agentſ", "previous/.claude/hooks", "sub/.codex"]
                .iter()
                .map(PathBuf::from)
                .collect();
        assert_eq!(moved, want);
        for gone in [".Agents", ".MCP.JSON", ".claude/settings.json", "_agents", "a/b/.agentſ", "sub/.codex", "previous/.claude/hooks"] {
            assert!(!ws.join(gone).exists() && ws.join(gone).symlink_metadata().is_err(), "{gone} is still there");
        }
        // Renamed, never deleted: the evidence stays, and the link was not followed.
        assert!(ws.join(".Agents.quarantined/hooks.json").is_file() && ws.join("sub/.codex.quarantined/x").is_file());
        assert!(ws.join("_agents.quarantined").is_symlink() && outside.exists());
        // Hangar's own `.claude/skills`, the tool's record, ordinary files and `.git` are left alone.
        for kept in [
            ".claude/skills/verify/SKILL.md",
            ".claude/.cc-writes",
            "previous/.claude/skills/verify/SKILL.md",
            "notes.md",
            "src/main.rs",
            ".git/.agents/z",
        ] {
            assert!(ws.join(kept).exists(), "{kept}");
        }
        // Nothing left to set aside; a taken name gets a number.
        let done = |moved: Vec<PathBuf>| Quarantine { moved, failed: vec![], unlooked: vec![], complete: true };
        assert!(quarantine_tool_config(&ws, None, None, 1_000, T).is_quiet());
        put(&ws, ".agents/again");
        assert_eq!(quarantine_tool_config(&ws, None, None, 1_000, T), done(vec![PathBuf::from(".agents")]));
        put(&ws, ".agents/again");
        put(&ws, ".agents.quarantined1/x");
        assert_eq!(quarantine_tool_config(&ws, None, None, 1_000, T), done(vec![PathBuf::from(".agents")]));
        assert!(ws.join(".agents.quarantined2/again").is_file());
        // A missing folder is nothing to do; too many entries or no time left says it could not finish.
        assert!(quarantine_tool_config(&t.path().join("nope"), None, None, 10, T).is_quiet());
        assert!(!quarantine_tool_config(&ws, None, None, 2, T).complete);
        assert!(!quarantine_tool_config(&ws, None, None, 1_000, std::time::Duration::ZERO).complete);
        // With the list of skills Hangar copied, only those stay; another is the run's (#40 Y5-F04 review).
        put(&ws, ".claude/skills/planted/SKILL.md");
        let q = quarantine_tool_config(&ws, Some(&["verify".to_string()]), None, 1_000, T);
        assert_eq!(q.moved, [PathBuf::from(".claude/skills/planted")], "{q:?}");
        assert!(ws.join(".claude/skills/verify/SKILL.md").exists() && ws.join(".claude/skills/planted.quarantined/SKILL.md").exists());
        // #40 Z3-F09: Hangar's own entries stay only as what they are: a link or a file named `skills`,
        // and a folder or link named `.cc-writes`, are the run's and are set aside.
        let w4 = t.path().join("w4");
        fs::create_dir_all(w4.join("planted/evil")).expect("mkdir");
        put(&w4, "planted/evil/SKILL.md");
        fs::create_dir_all(w4.join(".claude")).expect("mkdir");
        std::os::unix::fs::symlink("../planted", w4.join(".claude/skills")).expect("symlink");
        for skills in [None, Some(&["verify".to_string()][..])] {
            let q = quarantine_tool_config(&w4, skills, None, 1_000, T);
            assert_eq!(q.moved, [PathBuf::from(".claude/skills")], "{q:?}");
            assert!(w4.join(".claude/skills.quarantined").is_symlink() && w4.join(".claude/skills").symlink_metadata().is_err());
            fs::rename(w4.join(".claude/skills.quarantined"), w4.join(".claude/skills")).expect("undo");
        }
        fs::remove_file(w4.join(".claude/skills")).expect("rm");
        put(&w4, ".claude/skills");
        put(&w4, ".claude/.cc-writes/inner");
        let mut q = quarantine_tool_config(&w4, None, None, 1_000, T);
        q.moved.sort();
        assert_eq!(q.moved, [PathBuf::from(".claude/.cc-writes"), PathBuf::from(".claude/skills")], "{q:?}");
        // A name that only contains the word is no set-aside entry (#40 Y5-F04 review).
        assert!(is_quarantined("hooks.quarantined") && is_quarantined("x.quarantined12"));
        assert!(!is_quarantined("evil.quarantined-skill") && !is_quarantined(".quarantined"));
        // An entry that cannot be renamed is reported, never dropped.
        use std::os::unix::fs::PermissionsExt as _;
        // A `.claude` that cannot be listed is reported, never passed over (#40 Z3-F01 review).
        let w2 = t.path().join("w2");
        put(&w2, ".claude/settings.json");
        fs::set_permissions(w2.join(".claude"), fs::Permissions::from_mode(0o000)).expect("chmod");
        let q2 = quarantine_tool_config(&w2, None, None, 1_000, T);
        fs::set_permissions(w2.join(".claude"), fs::Permissions::from_mode(0o755)).expect("chmod");
        if q2.moved.is_empty() {
            assert_eq!(q2.failed, [PathBuf::from(".claude")], "{q2:?}");
        }
        // So is a `.claude/skills` that cannot be listed, when Hangar's own skills are known.
        let w3 = t.path().join("w3");
        put(&w3, ".claude/skills/verify/SKILL.md");
        fs::set_permissions(w3.join(".claude/skills"), fs::Permissions::from_mode(0o000)).expect("chmod");
        let q3 = quarantine_tool_config(&w3, Some(&["verify".to_string()]), None, 1_000, T);
        fs::set_permissions(w3.join(".claude/skills"), fs::Permissions::from_mode(0o755)).expect("chmod");
        if q3.moved.is_empty() {
            assert_eq!(q3.failed, [PathBuf::from(".claude/skills")], "{q3:?}");
        }
        put(&ws, "locked/.agents/hooks.json");
        fs::set_permissions(ws.join("locked"), fs::Permissions::from_mode(0o555)).expect("chmod");
        let q = quarantine_tool_config(&ws, None, None, 1_000, T);
        fs::set_permissions(ws.join("locked"), fs::Permissions::from_mode(0o755)).expect("chmod");
        if fs::metadata(ws.join("locked/.agents")).is_ok() && q.moved.is_empty() {
            assert_eq!(q.failed, [PathBuf::from("locked/.agents")], "{q:?}");
            assert!(!q.is_quiet());
        }
    }

    /// #40 Z3-F01: while config is set aside, a folder swapped for a symlink to an owner's project is
    /// refused: nothing in the project is read or renamed.
    #[test]
    fn config_is_never_set_aside_through_a_folder_swapped_for_a_link() {
        use crate::tree::race;
        let t = tempfile::tempdir().expect("tempdir");
        let (ws, project) = (t.path().join("ws"), t.path().join("owners-project"));
        for i in 0..1000 {
            put(&ws, &format!("hot/d{i:03}/.mcp.json"));
            put(&project, &format!("d{i:03}/.mcp.json"));
        }
        let racer = race::swap_folder_for_link(&ws, "hot", &project);
        racer.warm_up();
        for _ in 0..100 {
            let _ = quarantine_tool_config(&ws, None, None, 100_000, T);
        }
        racer.finish();
        for i in 0..1000 {
            assert!(project.join(format!("d{i:03}/.mcp.json")).is_file(), "d{i:03} in the owner's project was renamed");
            assert!(!project.join(format!("d{i:03}/.mcp.json.quarantined")).exists());
        }
    }

    /// #40 Z3-F01: a workspace that is itself a link, or a folder inside it that cannot be opened as a
    /// plain folder, is not looked into, and it is said.
    #[test]
    fn a_workspace_that_is_a_link_or_a_folder_that_cannot_be_opened_is_reported_not_followed() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let (ws, project) = (t.path().join("ws"), t.path().join("project"));
        put(&project, ".mcp.json");
        std::os::unix::fs::symlink(&project, &ws).expect("link");
        let q = quarantine_tool_config(&ws, None, None, 1_000, T);
        assert!(!q.complete && q.moved.is_empty() && !q.is_quiet(), "{q:?}");
        assert!(project.join(".mcp.json").is_file(), "nothing in the folder behind the link was renamed");
        // A folder that cannot be opened is reported by name (not when running as root).
        let real = t.path().join("real");
        put(&real, "closed/.agents/x");
        fs::set_permissions(real.join("closed"), fs::Permissions::from_mode(0o000)).expect("chmod");
        let q = quarantine_tool_config(&real, None, None, 1_000, T);
        fs::set_permissions(real.join("closed"), fs::Permissions::from_mode(0o755)).expect("chmod");
        if fs::read_dir(real.join("closed")).is_ok() {
            return;
        }
        assert_eq!(q.unlooked, [PathBuf::from("closed")], "{q:?}");
        assert!(q.failed.is_empty() && !q.is_quiet());
        // A name taken since the look is never replaced: the config goes to the next free name.
        put(&real, ".agents/new");
        put(&real, ".agents.quarantined/old");
        let q = quarantine_tool_config(&real, None, None, 1_000, T);
        assert_eq!(q.moved, [PathBuf::from(".agents")]);
        assert!(real.join(".agents.quarantined/old").is_file() && real.join(".agents.quarantined1/new").is_file());
    }
}
