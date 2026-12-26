//! A run's directory.
//!
//! ```text
//! runs/<run-id>/
//!   prompt.md            the task prompt, as sent
//!   system-prompt.md     the appended system prompt, as sent
//!   transcript.jsonl     the executor's output, line by line
//!   workspace/           the agent's working directory
//!     .claude/skills/    copies of every linked skill (a snapshot of the
//!                        versions this run used)
//! ```

use std::path::{Path, PathBuf};

use hangar_confine::tree::{Dir, Kind};
use hangar_core::registry::Resolved;

use crate::manifest::{FileEntry, hash_hex};

/// The skills Hangar copied into a run's workspace, one id per line, in the run's records.
pub const LINKED_SKILLS_FILE: &str = "linked-skills.txt";
/// The AI-tool config in a run's workspace when it started (`hangar_confine::confinement::write_config_baseline`), in the
/// run's records: at settle, only what is new or differs from it is set aside (#88 mcr-1).
pub const CONFIG_BEFORE_FILE: &str = "config-before.json";
/// Where a run's linked skills are, relative to its workspace: Claude Code loads them from
/// there; the prompt names each one's path for Codex and Antigravity.
pub const SKILLS_DIR: &str = ".claude/skills";
pub const PROMPT_FILE: &str = "prompt.md";
pub const SYSTEM_PROMPT_FILE: &str = "system-prompt.md";
pub const TRANSCRIPT_FILE: &str = "transcript.jsonl";
pub const WORKSPACE_DIR: &str = "workspace";
/// The most a run's `transcript.jsonl` holds (#88 T10-F001): past it the run's lines are not kept, one marker line says
/// so, and the run is held like one whose transcript could not be written. Every reader looks at no more than this.
pub const MAX_TRANSCRIPT_BYTES: u64 = 64 * 1024 * 1024;
/// What a reader takes: the cap and the one marker line written after it.
const TRANSCRIPT_READ_LIMIT: u64 = MAX_TRANSCRIPT_BYTES + 4096;

/// Paths of one run's directory: its records in `root`, and the folder it
/// works in (`live/<id>` while it runs, `root/workspace` once it ended).
#[derive(Debug, Clone)]
pub struct RunDir {
    pub root: PathBuf,
    work: PathBuf,
}

impl RunDir {
    /// A run's folder as it is once the run ended.
    pub fn new(root: PathBuf) -> Self {
        let work = root.join(WORKSPACE_DIR);
        Self { root, work }
    }
    /// A running run: it works in `live`, outside `runs/`, so finished runs'
    /// workspaces can be denied to it by one pattern.
    pub fn live(root: PathBuf, live: PathBuf) -> Self {
        Self { root, work: live }
    }
    pub fn workspace(&self) -> PathBuf {
        self.work.clone()
    }
    pub fn transcript(&self) -> PathBuf {
        self.root.join(TRANSCRIPT_FILE)
    }

    /// Create the directory, snapshot the skills and record the prompts. A
    /// symlink into a secret path is never followed into the workspace. The
    /// agent reads a skill from this copy, so its `SKILL.md` and top-level
    /// `*.md` get the owner's profile values filled in (#17); scripts and
    /// other files are copied as they are (they may use `{{` of their own).
    /// Returns every file put in the workspace: the files of the run's manifest (#65).
    pub fn prepare(
        &self,
        r: &Resolved<'_>,
        profile: &hangar_core::profile::Profile,
        prompt: &str,
        system_prompt: &str,
        secrets: &[PathBuf],
    ) -> std::io::Result<Vec<FileEntry>> {
        let skills = self.workspace().join(SKILLS_DIR);
        hangar_store::private_dir(&self.root)?;
        std::fs::create_dir_all(&skills)?;
        let files = stage_skills(r, profile, secrets, Some(&skills))?;
        // Which skills Hangar put there, in the run's records (which the run cannot write): at
        // settle, any other skill under `.claude/skills` is one the run planted (#40 Y5-F04).
        let names: Vec<&str> = r.skills.iter().map(|s| s.id.as_str()).collect();
        std::fs::write(self.root.join(LINKED_SKILLS_FILE), names.join("\n"))?;
        std::fs::write(self.root.join(PROMPT_FILE), prompt)?;
        std::fs::write(self.root.join(SYSTEM_PROMPT_FILE), system_prompt)?;
        Ok(files)
    }

    /// Record the AI-tool config the workspace holds now, before the run starts (after a re-run's copy of the earlier
    /// workspace is in): at settle, config that is still the same is not the run's and stays (#88 mcr-1).
    pub fn record_config_before(&self) -> std::io::Result<()> {
        hangar_confine::confinement::write_config_baseline(
            &self.workspace(),
            &self.root.join(CONFIG_BEFORE_FILE),
            hangar_confine::links::SCAN_LIMIT,
        )
    }

    /// Move a finished run's folder from `live/` into its records, and turn
    /// any symlink in it that leads out of it into a plain note, so a re-run's
    /// `previous/` copy cannot bring it back (#40 Y5-F01). Walks files, so
    /// callers on async workers run it with `spawn_blocking`.
    pub fn settle(live: &Path, root: &Path) -> std::io::Result<Trimmed> {
        Self::settle_capped(live, root, None)
    }

    /// [`settle`](Self::settle) after trimming the folder to `cap` bytes (see [`trim`]); what was
    /// removed is returned so the run can say so.
    ///
    /// Nothing here follows a link in the folder, whatever a process of the run that is still
    /// alive swaps in meanwhile (#40 Z3-F01): trimming, replacing links and setting config aside
    /// work through open folders ([`hangar_confine::tree`]); the move is a rename of the folder
    /// itself. The caller stops such processes first (`hangar_confine::survivors::sweep_run`).
    pub fn settle_capped(live: &Path, root: &Path, cap: Option<u64>) -> std::io::Result<Trimmed> {
        // A run may have taken its own folder's access away: that must not leave it unsettled.
        if matches!(Dir::open_root(live), Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied) {
            let _ = hangar_confine::tree::unlock_tree(live);
        }
        let trimmed = match cap {
            Some(cap) if std::fs::symlink_metadata(live).is_ok() => trim(live, cap)?,
            _ => Trimmed::default(),
        };
        // A run prepared before this list existed keeps every skill (as before).
        let skills: Option<Vec<String>> = std::fs::read_to_string(root.join(LINKED_SKILLS_FILE))
            .ok()
            .map(|t| t.lines().filter(|l| !l.is_empty()).map(String::from).collect());
        let before = hangar_confine::confinement::read_config_baseline(&root.join(CONFIG_BEFORE_FILE));
        let (quarantine, mut refused) = Self::move_into_records(live, root, skills.as_deref(), before.as_ref())?;
        refused.extend(trimmed.refused.iter().cloned());
        Ok(Trimmed { quarantine, refused, ..trimmed })
    }

    /// Returns what was set aside and the links it refused to touch.
    fn move_into_records(
        live: &Path,
        root: &Path,
        skills: Option<&[String]>,
        before: Option<&hangar_confine::confinement::ConfigLook>,
    ) -> std::io::Result<(hangar_confine::confinement::Quarantine, Vec<PathBuf>)> {
        if std::fs::symlink_metadata(live).is_err() {
            return Ok(Default::default());
        }
        // Judged where the run saw it, before the move: a link to the run's
        // own file by its live path is inside, as the run-end scan found.
        let mut refused = Vec::new();
        let (mut unlooked, mut complete) = (Vec::new(), true);
        match hangar_confine::links::neutralize(live, hangar_confine::links::SCAN_LIMIT, hangar_confine::links::SCAN_TIME) {
            Some(n) => {
                if !n.replaced.is_empty() {
                    tracing::warn!("{} link(s) that led out of {} were replaced by notes", n.replaced.len(), live.display());
                }
                refused = n.refused;
                unlooked = n.unlooked;
            }
            None => {
                tracing::warn!("{} is too large to look through for links that lead out of it; a copy skips them", live.display());
                complete = false;
            }
        }
        // The run page shows this folder's path, and a session started in it
        // would load planted `.agents/`, `.claude/` or `.mcp.json` (#40 Y5-F04).
        let mut quarantine = hangar_confine::confinement::quarantine_tool_config(
            live,
            skills,
            before,
            hangar_confine::links::SCAN_LIMIT,
            hangar_confine::links::SCAN_TIME,
        );
        // What the link look could not read or finish is said with what the config look could not.
        quarantine.unlooked.extend(unlooked);
        quarantine.unlooked.sort();
        quarantine.unlooked.dedup();
        quarantine.complete &= complete;
        std::fs::create_dir_all(root)?;
        let dest = root.join(WORKSPACE_DIR);
        // `remove_dir_all` removes a link at `dest` itself and does not follow it.
        if std::fs::symlink_metadata(&dest).is_ok() {
            std::fs::remove_dir_all(&dest)?;
        }
        std::fs::rename(live, &dest)?;
        Ok((quarantine, refused))
    }
}

/// What [`trim`] removed from a workspace that was over its cap (#40 Y5-F05).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Trimmed {
    /// The workspace's size before, in bytes.
    pub before: u64,
    /// The files removed, largest first: path inside the workspace and size.
    pub removed: Vec<(PathBuf, u64)>,
    /// AI-tool config set aside (renamed `.quarantined`) at settling, what could not be, and
    /// whether the whole workspace was looked at (#40 Y5-F04).
    pub quarantine: hangar_confine::confinement::Quarantine,
    /// What settling did not touch because a name on the way was no longer what the walk saw (a
    /// folder swapped for a link by a process of the run): files not removed, links not replaced.
    pub refused: Vec<PathBuf>,
}

/// The sizes of the regular files under `dir` (relative paths), without following links (a link
/// is not its target): every folder is opened through its parent, so one swapped for a link by a
/// process of the run is refused (`refused`), not walked into.
fn file_sizes(dir: &Dir, rel: &Path, out: &mut Vec<(PathBuf, u64)>, refused: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in dir.entries()? {
        let path = rel.join(&entry.name);
        match entry.kind {
            Kind::Dir => match dir.sub(&entry.name) {
                Ok(inner) => file_sizes(&inner, &path, out, refused)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => refused.push(path),
            },
            Kind::File => match dir.stat(&entry.name) {
                Ok((_, len)) => out.push((path, len)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => refused.push(path),
            },
            Kind::Symlink | Kind::Other => {}
        }
    }
    Ok(())
}

/// Bring a workspace down to `cap` bytes by removing its largest regular files (no link is
/// followed, so only what the run wrote in it goes). Nothing happens at or under the cap.
///
/// A process of the run may still be changing names (#40 Z3-F01): each file is removed
/// (`unlinkat`) from its folder opened one name at a time without following a link, so a folder
/// swapped for a link after the walk is refused (listed in `refused`), never followed.
pub(crate) fn trim(dir: &Path, cap: u64) -> std::io::Result<Trimmed> {
    let root = Dir::open_root(dir)?;
    let (mut files, mut refused) = (Vec::new(), Vec::new());
    file_sizes(&root, Path::new(""), &mut files, &mut refused)?;
    let before: u64 = files.iter().map(|(_, n)| n).sum();
    if before <= cap {
        return Ok(Trimmed { refused, ..Trimmed::default() });
    }
    Ok(cut(&root, files, before, cap, refused))
}

/// Remove the largest of `files` (relative paths and sizes, `before` bytes in all) from `root`
/// until `cap` is met, as [`trim`] says.
fn cut(root: &Dir, mut files: Vec<(PathBuf, u64)>, before: u64, cap: u64, mut refused: Vec<PathBuf>) -> Trimmed {
    files.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let (mut left, mut removed) = (before, Vec::new());
    for (path, size) in files {
        if left <= cap {
            break;
        }
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { continue };
        let Ok(folder) = root.descend(parent) else {
            refused.push(path);
            continue;
        };
        match folder.unlink(name) {
            Ok(()) => {}
            // Already gone: nothing left to free by it.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                refused.push(path);
                continue;
            }
        }
        left -= size;
        removed.push((path, size));
    }
    Trimmed { before, removed, refused, quarantine: Default::default() }
}

/// One copy into a workspace (#65): how much it may still write, so a tree past the cap fails loudly
/// instead of filling the disk, and the list of every file it put there. This and the two functions
/// below ([`stage_skills`], [`copy_dir`]) are the only ways a file gets into a run's workspace, and each
/// records a file as it handles it, so the run's manifest of files cannot differ from what it was given.
struct Stage {
    left: Option<u64>,
    /// Where the copy's root is in the workspace, for the paths it records.
    base: PathBuf,
    files: Vec<FileEntry>,
}

impl Stage {
    fn new(cap: Option<u64>, base: &Path) -> Self {
        Self { left: cap, base: base.to_path_buf(), files: Vec::new() }
    }

    /// Record a file at `rel` (relative to the copy's root) as holding `hash`, with its permission bits
    /// (they decide what a run can execute, and the copy keeps them).
    fn record(&mut self, rel: &Path, hash: String, mode: u32) {
        self.files.push(FileEntry { path: self.base.join(rel).display().to_string(), hash, mode });
    }

    /// Read `from` to its end, writing it to `to` when there is somewhere to write, and record what it held.
    fn put(&mut self, rel: &Path, from: &mut impl std::io::Read, mut to: Option<&mut std::fs::File>, mode: u32) -> std::io::Result<()> {
        use sha2::Digest as _;
        let mut hash = sha2::Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            if let Some(out) = to.as_deref_mut() {
                std::io::Write::write_all(out, &buf[..n])?;
            }
        }
        self.record(rel, hash.finalize().iter().map(|b| format!("{b:02x}")).collect(), mode);
        Ok(())
    }

    fn take(&mut self, n: u64) -> std::io::Result<()> {
        let Some(left) = &mut self.left else { return Ok(()) };
        *left = left
            .checked_sub(n)
            .ok_or_else(|| std::io::Error::other("it is larger than `max_workspace_gb` allows; remove files from it or raise the cap"))?;
        Ok(())
    }
}

/// A file's permission bits, as recorded in a manifest.
pub(crate) fn mode_of(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    meta.permissions().mode() & 0o777
}

/// The paths among a run's read denials (the folders a copied link may not lead into).
pub(crate) fn secret_paths(denials: &[hangar_confine::confinement::DenyRead]) -> Vec<PathBuf> {
    denials
        .iter()
        .filter_map(|d| match d {
            hangar_confine::confinement::DenyRead::Path(p) => Some(p.clone()),
            hangar_confine::confinement::DenyRead::Pattern(_) => None,
        })
        .collect()
}

/// Put every linked skill in `dst` (the workspace's skills folder), or, with no `dst`, only list what
/// would be put there: the same walk either way, so a run's files and the files "a run would be given
/// now" are one computation (#65). Links are followed (the owner's own skills): a folder already being
/// copied is skipped, so a loop ends, and one whose real path is inside a secret path is skipped. Junk
/// (`registry::is_junk`) is neither copied nor listed. A skill's `SKILL.md` and top-level `*.md` have the
/// owner's profile values filled in (#17), and what is listed is the filled text. Returns each file's
/// path in the workspace and the hash of what it holds, in path order.
pub fn stage_skills(
    r: &Resolved<'_>,
    profile: &hangar_core::profile::Profile,
    secrets: &[PathBuf],
    dst: Option<&Path>,
) -> std::io::Result<Vec<FileEntry>> {
    let mut st = Stage::new(None, Path::new(SKILLS_DIR));
    for skill in &r.skills {
        if let Some(src) = skill.path.parent() {
            let to = dst.map(|d| d.join(&skill.id));
            stage_tree(src, to.as_deref(), Path::new(&skill.id), &mut Vec::new(), secrets, profile, &mut st)?;
        }
    }
    st.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(st.files)
}

/// Copy a tree an agent wrote (an earlier run's workspace, for a re-run) into `dst`, never following a
/// link, and return the files with their paths under `base`. Pipes, sockets and devices are skipped:
/// opening one can block the copy for good (#40 X2-F06).
///
/// It is read through open folders and never through a path that could lead elsewhere by the time it is
/// used (#40 Z3-F01): a process of the earlier run that is still alive may swap a folder for a link
/// while it is copied.
pub(crate) fn copy_dir(src: &Path, dst: &Path, base: &Path, cap: Option<u64>) -> std::io::Result<Vec<FileEntry>> {
    let real = std::fs::canonicalize(src)?;
    let mut st = Stage::new(cap, base);
    copy_confined(&real, &Dir::open_root(src)?, Path::new(""), dst, &mut st)?;
    st.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(st.files)
}

/// Say that a re-run's copy left out one entry of the earlier workspace.
fn skipped(rel: &Path, name: &std::ffi::OsStr) {
    tracing::warn!("the re-run's copy left out {}: it could not be read as it was listed", rel.join(name).display());
}

/// A new file for writing: a name that exists, a link included, is refused (`O_EXCL`), never written through.
fn create_new(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)
}

/// The part of [`copy_dir`]: `dir` is the open folder at `rel` inside the real folder `root`. Folders
/// are opened without following a link (one swapped for a link is an error), files are read from the
/// open folder (only regular ones, opening never waits), a link that leads out of the tree becomes a
/// note, one that stays inside is recreated. An entry that cannot be read as it was listed (swapped for
/// a link, made unreadable, gone) is skipped with a warning, so what a run left cannot stop its own
/// re-run; writing the copy and the size cap still fail it.
fn copy_confined(root: &Path, dir: &Dir, rel: &Path, dst: &Path, st: &mut Stage) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in dir.entries()? {
        let to = dst.join(&entry.name);
        let at = rel.join(&entry.name);
        match entry.kind {
            Kind::Symlink => {
                let Ok(text) = dir.read_link(&entry.name) else {
                    skipped(rel, &entry.name);
                    continue;
                };
                match hangar_confine::links::copy_note(root, &root.join(rel), &text) {
                    Some(note) => {
                        std::io::Write::write_all(&mut create_new(&to)?, note.as_bytes())?;
                        st.record(&at, hash_hex(note.as_bytes()), 0);
                    }
                    None => {
                        std::os::unix::fs::symlink(&text, &to)?;
                        st.record(&at, hash_hex(format!("link {text:?}").as_bytes()), 0);
                    }
                }
            }
            Kind::Dir => match dir.sub(&entry.name) {
                Ok(inner) => copy_confined(root, &inner, &at, &to, st)?,
                // Gone since the listing: nothing to copy.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => skipped(rel, &entry.name),
            },
            Kind::File => {
                let mut from = match dir.open_file(&entry.name) {
                    Ok(f) => f,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => {
                        skipped(rel, &entry.name);
                        continue;
                    }
                };
                let meta = from.metadata()?;
                st.take(meta.len())?;
                let mut out = create_new(&to)?;
                st.put(&at, &mut from, Some(&mut out), mode_of(&meta))?;
                out.set_permissions(meta.permissions())?;
            }
            Kind::Other => {}
        }
    }
    Ok(())
}

/// The part of [`stage_skills`] for one folder, `rel` being its path under the skills folder.
fn stage_tree(
    src: &Path,
    dst: Option<&Path>,
    rel: &Path,
    open: &mut Vec<PathBuf>,
    secrets: &[PathBuf],
    profile: &hangar_core::profile::Profile,
    st: &mut Stage,
) -> std::io::Result<()> {
    let real = std::fs::canonicalize(src)?;
    if open.contains(&real) {
        return Ok(());
    }
    open.push(real);
    if let Some(d) = dst {
        std::fs::create_dir_all(d)?;
    }
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        // What the print hashes is what a run sees: junk is neither copied nor listed.
        if hangar_core::registry::is_junk(&entry.file_name()) {
            continue;
        }
        if entry.file_type()?.is_symlink() {
            let target = std::fs::canonicalize(entry.path()).unwrap_or_else(|_| entry.path());
            if secrets.iter().any(|s| hangar_core::paths::within(&target, s)) {
                continue;
            }
        }
        // What the entry is, through a followed link.
        let Ok(meta) = std::fs::metadata(entry.path()) else { continue };
        let at = rel.join(entry.file_name());
        let to = dst.map(|d| d.join(entry.file_name()));
        if meta.is_dir() {
            stage_tree(&entry.path(), to.as_deref(), &at, open, secrets, profile, st)?;
        } else if meta.is_file() {
            st.take(meta.len())?;
            let top_markdown = rel.components().count() == 1 && entry.path().extension().is_some_and(|x| x == "md");
            let text = if top_markdown { std::fs::read_to_string(entry.path()).ok() } else { None };
            if let Some(text) = text {
                // A missing value is a definition problem that blocks the run before this.
                let filled = profile.fill(&text, None).unwrap_or(text);
                st.record(&at, hash_hex(filled.as_bytes()), mode_of(&meta));
                if let Some(to) = &to {
                    std::fs::write(to, filled)?;
                    std::fs::set_permissions(to, meta.permissions())?;
                }
            } else {
                let mut from = std::fs::File::open(entry.path())?;
                let mut out = to.as_deref().map(std::fs::File::create).transpose()?;
                st.put(&at, &mut from, out.as_mut(), mode_of(&meta))?;
                if let Some(out) = &out {
                    out.set_permissions(meta.permissions())?;
                }
            }
        }
    }
    open.pop();
    Ok(())
}

/// Read a transcript from line `from` on. Returns the lines and the next offset. The file is read as a stream, one
/// line at a time, and no further than [`MAX_TRANSCRIPT_BYTES`], so a transcript never has to fit in memory.
pub fn read_transcript(path: &Path, from: usize, max: usize) -> std::io::Result<(Vec<String>, usize)> {
    use std::io::{BufRead as _, Read as _};
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((vec![], from)),
        Err(e) => return Err(e),
    };
    let mut reader = std::io::BufReader::new(file.take(TRANSCRIPT_READ_LIMIT));
    let mut lines = Vec::new();
    let mut buf = Vec::new();
    let mut at = 0usize;
    while lines.len() < max {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        if at >= from {
            let line = String::from_utf8_lossy(&buf);
            lines.push(line.trim_end_matches(['\n', '\r']).to_string());
        }
        at += 1;
    }
    let next = from + lines.len();
    Ok((lines, next))
}

/// A transcript's text for a reader that scans it: at most [`MAX_TRANSCRIPT_BYTES`] of the start (a cut in the middle of
/// a character is decoded lossily), empty when there is none.
pub fn read_transcript_text(path: &Path) -> String {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    let _ = std::fs::File::open(path).and_then(|f| f.take(TRANSCRIPT_READ_LIMIT).read_to_end(&mut bytes));
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hangar_core::Registry;
    use std::fs;

    #[test]
    fn prepare_snapshots_skills_and_prompts() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path().join("home");
        fs::create_dir_all(home.join("skills/verify/scripts")).expect("mkdir");
        fs::write(home.join("skills/verify/SKILL.md"), "# Verify\n\nSign as {{profile.name}}.").expect("write");
        fs::write(home.join("skills/verify/notes.md"), "Ask {{profile.name}}.").expect("write");
        fs::write(home.join("skills/verify/scripts/check.sh"), "echo {{profile.name}} {{ jinja }}").expect("write");
        fs::write(home.join("profile.yaml"), "name: Sam Example\n").expect("write");
        std::os::unix::fs::symlink(home.join("skills/verify"), home.join("skills/verify/scripts/loop")).expect("symlink");
        fs::create_dir_all(home.join("automations/a")).expect("mkdir");
        fs::write(home.join("automations/a/automation.yaml"), "name: A\nskills: [verify]").expect("write");
        let reg = Registry::load(&home);
        let rd = RunDir::new(t.path().join("runs/r1"));
        let secret = t.path().join("secret");
        fs::create_dir_all(&secret).expect("mkdir");
        fs::write(secret.join("token"), "s3cret").expect("write");
        std::os::unix::fs::symlink(secret.join("token"), home.join("skills/verify/scripts/token")).expect("symlink");
        rd.prepare(&reg.resolve("a").expect("resolves"), &reg.profile, "task", "system", &[secret]).expect("prepares");
        assert!(!rd.workspace().join(".claude/skills/verify/scripts/token").exists(), "a symlink into a secret path is not copied");
        assert!(rd.workspace().join(".claude/skills/verify/scripts/check.sh").is_file());
        let read = |rel: &str| fs::read_to_string(rd.workspace().join(".claude/skills/verify").join(rel)).expect("read");
        assert_eq!(read("SKILL.md"), "# Verify\n\nSign as Sam Example.", "the skill the agent reads has the value");
        assert_eq!(read("notes.md"), "Ask Sam Example.");
        assert_eq!(read("scripts/check.sh"), "echo {{profile.name}} {{ jinja }}", "scripts are copied as written");
        assert!(
            fs::read_to_string(home.join("skills/verify/SKILL.md")).expect("raw").contains("{{profile.name}}"),
            "the home is untouched"
        );
        assert!(!rd.workspace().join(".claude/skills/verify/scripts/loop/scripts").exists(), "a symlink loop is not followed");
        assert_eq!(fs::read_to_string(rd.root.join(PROMPT_FILE)).expect("read"), "task");
    }

    #[test]
    fn settling_leaves_config_the_run_started_with_and_sets_aside_what_it_wrote() {
        // #88 mcr-1: a copy brought in before the run stays; a file the run wrote or edited is set aside.
        let t = tempfile::tempdir().expect("tempdir");
        let (live, root) = (t.path().join("live/r1"), t.path().join("runs/r1"));
        fs::create_dir_all(live.join("repo")).expect("mkdir");
        fs::write(live.join("repo/AGENTS.md"), "docs").expect("write");
        fs::write(live.join("CLAUDE.md"), "docs").expect("write");
        let rd = RunDir::live(root.clone(), live.clone());
        fs::create_dir_all(&root).expect("mkdir");
        rd.record_config_before().expect("recorded");
        fs::write(live.join("CLAUDE.md"), "edited").expect("write");
        fs::write(live.join("GEMINI.md"), "planted").expect("write");
        let done = RunDir::settle(&live, &root).expect("settles");
        let mut moved = done.quarantine.moved.clone();
        moved.sort();
        assert_eq!(moved, [PathBuf::from("CLAUDE.md"), PathBuf::from("GEMINI.md")]);
        assert_eq!(fs::read_to_string(root.join("workspace/repo/AGENTS.md")).expect("kept"), "docs");
        // With no record (a run prepared before it existed) every entry is set aside, as before.
        let (live2, root2) = (t.path().join("live/r2"), t.path().join("runs/r2"));
        fs::create_dir_all(&live2).expect("mkdir");
        fs::write(live2.join("AGENTS.md"), "x").expect("write");
        let done = RunDir::settle(&live2, &root2).expect("settles");
        assert_eq!(done.quarantine.moved, [PathBuf::from("AGENTS.md")]);
    }

    #[test]
    fn a_finished_run_settles_into_its_records_even_over_a_stale_copy() {
        let t = tempfile::tempdir().expect("tempdir");
        let (live, root) = (t.path().join("live/r1"), t.path().join("runs/r1"));
        fs::create_dir_all(&live).expect("mkdir");
        fs::write(live.join("new.txt"), "new").expect("write");
        fs::create_dir_all(root.join(WORKSPACE_DIR)).expect("mkdir");
        fs::write(root.join(WORKSPACE_DIR).join("stale.txt"), "old").expect("write");
        RunDir::settle(&live, &root).expect("settles");
        assert!(!live.exists() && root.join("workspace/new.txt").is_file() && !root.join("workspace/stale.txt").exists());
        RunDir::settle(&live, &root).expect("nothing left to move is fine");
    }

    /// #40 Y5-F05: a workspace over its cap loses its largest files first, links are never
    /// followed, and a copy past the cap fails loudly.
    #[test]
    fn a_workspace_the_run_locked_is_still_settled() {
        // #40 Z3-F05: a run that took its own folder's access away does not stay in `live/`.
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let live = t.path().join("live");
        fs::create_dir_all(&live).expect("mkdir");
        fs::write(live.join("notes.md"), "mine").expect("write");
        fs::set_permissions(&live, fs::Permissions::from_mode(0o000)).expect("chmod");
        let root = t.path().join("runs/r1");
        RunDir::settle_capped(&live, &root, None).expect("settles");
        assert_eq!(fs::read_to_string(root.join("workspace/notes.md")).expect("moved and readable"), "mine");
    }

    #[test]
    fn a_file_trim_cannot_remove_is_refused_and_reported() {
        // #40 Z3-F01: a file in a folder the trim cannot change is listed as refused, not dropped.
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let live = t.path().join("live");
        fs::create_dir_all(live.join("ro")).expect("mkdir");
        fs::write(live.join("ro/big.bin"), vec![0u8; 900]).expect("write");
        fs::set_permissions(live.join("ro"), fs::Permissions::from_mode(0o555)).expect("chmod");
        let cut = trim(&live, 100);
        fs::set_permissions(live.join("ro"), fs::Permissions::from_mode(0o755)).expect("chmod");
        let cut = cut.expect("trims");
        // (running as root removes it anyway)
        if live.join("ro/big.bin").exists() {
            assert_eq!(cut.refused, [PathBuf::from("ro/big.bin")], "{cut:?}");
            assert!(cut.removed.is_empty());
        }
    }

    #[test]
    fn a_workspace_over_its_cap_loses_its_largest_files_and_a_copy_past_it_fails() {
        let t = tempfile::tempdir().expect("tempdir");
        let live = t.path().join("live/r1");
        fs::create_dir_all(live.join("deep")).expect("mkdir");
        fs::write(live.join("big.bin"), vec![0u8; 600]).expect("write");
        fs::write(live.join("deep/mid.bin"), vec![0u8; 300]).expect("write");
        fs::write(live.join("small.txt"), "tiny").expect("write");
        let outside = t.path().join("elsewhere.bin");
        fs::write(&outside, vec![0u8; 10_000]).expect("write");
        std::os::unix::fs::symlink(&outside, live.join("link")).expect("symlink");
        assert_eq!(trim(&live, 2_000).expect("under"), Trimmed::default(), "nothing to do under the cap");
        assert!(live.join("big.bin").exists());
        let cut = trim(&live, 400).expect("trims");
        assert_eq!((cut.before, cut.removed.len()), (904, 1), "{cut:?}");
        assert_eq!(cut.removed[0], (PathBuf::from("big.bin"), 600), "the largest goes first, by its path inside");
        assert!(!live.join("big.bin").exists() && live.join("deep/mid.bin").exists() && live.join("small.txt").exists());
        assert!(outside.exists() && live.join("link").is_symlink(), "a link is not its target: never counted, never followed");

        // A copy that would pass the cap stops with a reason; the same tree under it copies.
        let dst = t.path().join("copy");
        let err = copy_dir(&live, &dst, Path::new(""), Some(100)).expect_err("past the cap");
        assert!(err.to_string().contains("max_workspace_gb"), "{err}");
        copy_dir(&live, &t.path().join("copy2"), Path::new(""), Some(1_000)).expect("under the cap");

        // Settling with a cap moves what is left and says what went.
        fs::write(live.join("again.bin"), vec![0u8; 700]).expect("write");
        let root = t.path().join("runs/r1");
        let cut = RunDir::settle_capped(&live, &root, Some(500)).expect("settles");
        assert_eq!(cut.removed.len(), 1);
        assert!(root.join("workspace/deep/mid.bin").is_file() && !root.join("workspace/again.bin").exists());
        assert_eq!(RunDir::settle_capped(&live, &root, Some(1)).expect("gone is fine"), Trimmed::default());
    }

    /// A process of the run that is still alive (#40 Z3-F01): over and over it moves a folder of the
    /// workspace aside and puts a symlink to an owner's folder in its place.
    fn swap_folder_for_link(
        parent: &Path,
        name: &str,
        bait: &Path,
    ) -> (std::sync::Arc<std::sync::atomic::AtomicBool>, std::thread::JoinHandle<u64>) {
        use std::sync::atomic::Ordering;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&stop);
        let (real, away, bait) = (parent.join(name), parent.join(format!("{name}.away")), bait.to_path_buf());
        let handle = std::thread::spawn(move || {
            let mut won = 0;
            while !flag.load(Ordering::Relaxed) {
                if fs::rename(&real, &away).is_err() {
                    continue;
                }
                if std::os::unix::fs::symlink(&bait, &real).is_ok() {
                    won += 1;
                    for _ in 0..200 {
                        std::thread::yield_now();
                    }
                    let _ = fs::remove_file(&real);
                }
                let _ = fs::rename(&away, &real);
            }
            won
        });
        (stop, handle)
    }

    /// #40 Z3-F01: while a workspace is trimmed, a folder swapped for a symlink to an owner's folder
    /// is refused: no file of the owner's is removed.
    #[test]
    fn trimming_never_removes_a_file_through_a_folder_swapped_for_a_link() {
        let t = tempfile::tempdir().expect("tempdir");
        let (live, bait) = (t.path().join("live/r1"), t.path().join("owners-folder"));
        fs::create_dir_all(live.join("hot")).expect("mkdir");
        fs::create_dir_all(&bait).expect("mkdir");
        for i in 0..1000 {
            let f = fs::File::create(live.join(format!("hot/f{i:03}"))).expect("create");
            f.set_len(10_000).expect("sparse");
            fs::write(bait.join(format!("f{i:03}")), "owner's").expect("w");
        }
        let (stop, racer) = swap_folder_for_link(&live, "hot", &bait);
        let _ = trim(&live, 1_000_000);
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        racer.join().expect("racer");
        for i in 0..1000 {
            let p = bait.join(format!("f{i:03}"));
            assert_eq!(fs::read_to_string(&p).expect("still there"), "owner's", "{p:?} was removed through a link");
        }
    }

    /// #40 Z3-F01, deterministic: a list of files that went stale (a folder is now a link, a file is
    /// gone) is refused or skipped, never followed; a workspace that is itself a link is an error.
    #[test]
    fn trimming_refuses_what_changed_since_the_walk_and_a_workspace_that_is_a_link() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let (live, owners) = (t.path().join("live/r1"), t.path().join("owners-folder"));
        fs::create_dir_all(live.join("real")).expect("mkdir");
        fs::create_dir_all(&owners).expect("mkdir");
        fs::write(owners.join("f"), "owner's").expect("w");
        fs::write(live.join("real/big"), vec![0u8; 500]).expect("w");
        std::os::unix::fs::symlink(&owners, live.join("swapped")).expect("link");
        let root = Dir::open_root(&live).expect("opens");
        let files = vec![(PathBuf::from("swapped/f"), 900), (PathBuf::from("real/gone"), 800), (PathBuf::from("real/big"), 500)];
        let cut = cut(&root, files, 2_200, 100, vec![]);
        assert_eq!(cut.refused, [PathBuf::from("swapped/f")], "{cut:?}");
        assert_eq!(cut.removed, [(PathBuf::from("real/gone"), 800), (PathBuf::from("real/big"), 500)], "gone counts as freed");
        assert_eq!(fs::read_to_string(owners.join("f")).expect("r"), "owner's", "nothing behind the link was removed");
        assert!(!live.join("real/big").exists());
        // A folder it cannot open, and one whose entries it cannot stat, are refused by name (not as root).
        fs::create_dir_all(live.join("closed")).expect("mkdir");
        fs::create_dir_all(live.join("listed")).expect("mkdir");
        fs::write(live.join("listed/f"), "x").expect("w");
        fs::set_permissions(live.join("closed"), fs::Permissions::from_mode(0o000)).expect("chmod");
        fs::set_permissions(live.join("listed"), fs::Permissions::from_mode(0o444)).expect("chmod");
        let walked = trim(&live, 1_000_000);
        fs::set_permissions(live.join("closed"), fs::Permissions::from_mode(0o755)).expect("chmod");
        fs::set_permissions(live.join("listed"), fs::Permissions::from_mode(0o755)).expect("chmod");
        if fs::read_dir(live.join("closed")).is_ok() {
            return;
        }
        let mut refused = walked.expect("walks").refused;
        refused.sort();
        assert_eq!(refused, [PathBuf::from("closed"), PathBuf::from("listed/f")]);
        // The workspace itself a link: refused outright, nothing behind it touched.
        let alias = t.path().join("alias");
        std::os::unix::fs::symlink(&owners, &alias).expect("link");
        assert!(trim(&alias, 0).is_err());
        let r = RunDir::settle_capped(&alias, &t.path().join("runs/r1"), Some(0));
        assert!(r.is_err(), "a link where the workspace should be is never settled");
        assert_eq!(fs::read_to_string(owners.join("f")).expect("r"), "owner's");
    }

    /// #40 Z3-F01: moving into the records removes a stale copy that is a link without following it.
    #[test]
    fn settling_over_a_link_in_place_of_the_old_copy_does_not_follow_it() {
        let t = tempfile::tempdir().expect("tempdir");
        let (live, root, owners) = (t.path().join("live/r1"), t.path().join("runs/r1"), t.path().join("owners-folder"));
        fs::create_dir_all(&live).expect("mkdir");
        fs::create_dir_all(&owners).expect("mkdir");
        fs::create_dir_all(&root).expect("mkdir");
        fs::write(live.join("new.txt"), "new").expect("w");
        fs::write(owners.join("f"), "owner's").expect("w");
        std::os::unix::fs::symlink(&owners, root.join(WORKSPACE_DIR)).expect("link");
        RunDir::settle(&live, &root).expect("settles");
        assert!(root.join("workspace/new.txt").is_file() && !root.join("workspace").is_symlink());
        assert_eq!(fs::read_to_string(owners.join("f")).expect("r"), "owner's", "the folder behind the link is untouched");
    }

    /// #40 Z3-F01: a link that leads out is replaced by a note while settling and what could not be is said.
    #[test]
    fn settling_replaces_links_out_and_reports_nothing_refused_when_all_went_well() {
        let t = tempfile::tempdir().expect("tempdir");
        let (live, root, owners) = (t.path().join("live/r1"), t.path().join("runs/r1"), t.path().join("owners-file"));
        fs::create_dir_all(&live).expect("mkdir");
        fs::write(&owners, "owner's").expect("w");
        std::os::unix::fs::symlink(&owners, live.join("out")).expect("link");
        let done = RunDir::settle(&live, &root).expect("settles");
        assert!(done.refused.is_empty());
        assert!(fs::read_to_string(root.join("workspace/out")).expect("note").contains("replaced a symbolic link"));
        assert_eq!(fs::read_to_string(&owners).expect("r"), "owner's");
    }

    /// #40 Z3-F01: the earlier run's workspace is copied through open folders: a folder swapped for a
    /// link to an owner's folder while it is copied is an error or skipped, never read.
    #[test]
    fn a_copy_never_reads_through_a_folder_swapped_for_a_link() {
        let t = tempfile::tempdir().expect("tempdir");
        let (ws, owners) = (t.path().join("ws"), t.path().join("owners-folder"));
        fs::create_dir_all(ws.join("hot")).expect("mkdir");
        fs::create_dir_all(&owners).expect("mkdir");
        for i in 0..300 {
            fs::create_dir_all(ws.join(format!("hot/d{i:03}"))).expect("mkdir");
            fs::write(ws.join(format!("hot/d{i:03}/f")), "the run's").expect("w");
            fs::create_dir_all(owners.join(format!("d{i:03}"))).expect("mkdir");
            fs::write(owners.join(format!("d{i:03}/f")), "owner's secret").expect("w");
        }
        let (stop, racer) = swap_folder_for_link(&ws, "hot", &owners);
        for round in 0..30 {
            let dst = t.path().join(format!("copy{round}"));
            let _ = copy_dir(&ws, &dst, Path::new(""), None);
            for i in 0..300 {
                if let Ok(text) = fs::read_to_string(dst.join(format!("hot/d{i:03}/f"))) {
                    assert_eq!(text, "the run's", "copy{round} read through a link");
                }
            }
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        racer.join().expect("racer");
    }

    /// #40 Z3-F01, deterministic: what a copy meets that is not a plain folder or file is refused or
    /// kept as what it is; a name already in the copy is never written through.
    #[test]
    fn a_copy_refuses_a_workspace_that_is_a_link_and_never_writes_through_a_name_in_the_copy() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let (ws, owners) = (t.path().join("ws"), t.path().join("owners-folder"));
        fs::create_dir_all(ws.join("sub")).expect("mkdir");
        fs::create_dir_all(&owners).expect("mkdir");
        fs::write(ws.join("sub/run.sh"), "#!/bin/sh\n").expect("w");
        fs::set_permissions(ws.join("sub/run.sh"), fs::Permissions::from_mode(0o755)).expect("chmod");
        // The workspace itself replaced by a link: refused.
        let alias = t.path().join("alias");
        std::os::unix::fs::symlink(&ws, &alias).expect("link");
        assert!(copy_dir(&alias, &t.path().join("c0"), Path::new(""), None).is_err());
        // Permissions are kept, and a link in the copy's way is not written through.
        let dst = t.path().join("c1");
        copy_dir(&ws, &dst, Path::new(""), None).expect("copies");
        assert_eq!(fs::metadata(dst.join("sub/run.sh")).expect("m").permissions().mode() & 0o777, 0o755);
        let dst2 = t.path().join("c2");
        fs::create_dir_all(dst2.join("sub")).expect("mkdir");
        fs::write(owners.join("f"), "owner's").expect("w");
        std::os::unix::fs::symlink(owners.join("f"), dst2.join("sub/run.sh")).expect("link");
        assert!(copy_dir(&ws, &dst2, Path::new(""), None).is_err(), "a name that exists is refused");
        assert_eq!(fs::read_to_string(owners.join("f")).expect("r"), "owner's");
        // A folder or file that cannot be opened is left out of the copy, with a warning, and the
        // rest is copied: what a run left cannot stop its own re-run (not as root, #40 Z3-F01 review).
        fs::set_permissions(ws.join("sub/run.sh"), fs::Permissions::from_mode(0o000)).expect("chmod");
        let unreadable_file = copy_dir(&ws, &t.path().join("c3"), Path::new(""), None);
        fs::set_permissions(ws.join("sub/run.sh"), fs::Permissions::from_mode(0o755)).expect("chmod");
        fs::set_permissions(ws.join("sub"), fs::Permissions::from_mode(0o000)).expect("chmod");
        let unreadable_dir = copy_dir(&ws, &t.path().join("c4"), Path::new(""), None);
        fs::set_permissions(ws.join("sub"), fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(unreadable_file.is_ok() && unreadable_dir.is_ok(), "{unreadable_file:?} {unreadable_dir:?}");
        if fs::read_dir(ws.join("sub")).is_ok() && fs::File::open(ws.join("sub/run.sh")).is_ok() {
            assert!(!t.path().join("c3/sub/run.sh").exists(), "the unreadable file is left out");
            assert!(!t.path().join("c4/sub").exists(), "the unreadable folder is left out");
        }
    }

    #[test]
    fn transcripts_read_in_pages() {
        let t = tempfile::tempdir().expect("tempdir");
        let p = t.path().join("t.jsonl");
        assert_eq!(read_transcript(&p, 0, 10).expect("missing is empty"), (vec![], 0));
        fs::write(&p, "a\nb\nc\n").expect("write");
        assert_eq!(read_transcript(&p, 1, 1).expect("reads"), (vec!["b".to_string()], 2));
        assert_eq!(read_transcript(&p, 3, 10).expect("reads"), (vec![], 3));
        assert_eq!(read_transcript_text(&p), "a\nb\nc\n");
        assert_eq!(read_transcript_text(&t.path().join("none")), "", "a missing transcript reads as empty");
        // Bytes that are not text are decoded lossily; a CRLF ends a line like an LF.
        fs::write(&p, b"x\xff\r\ny\n").expect("write");
        assert_eq!(read_transcript(&p, 0, 10).expect("reads").0, vec!["x\u{fffd}".to_string(), "y".to_string()]);
    }

    /// #40 X2-F01, X2-F06: a run's workspace is copied for a re-run without
    /// following its links (Hangar would read, with its own rights, what the
    /// run could not), and a pipe never blocks the copy.
    #[test]
    fn a_runs_workspace_is_copied_without_following_links_or_opening_pipes() {
        let d = tempfile::tempdir().expect("tempdir");
        let (ws, outside, dst) = (d.path().join("ws"), d.path().join("outside"), d.path().join("copy"));
        std::fs::create_dir_all(ws.join("sub")).expect("mkdir");
        std::fs::create_dir_all(outside.join("dir")).expect("mkdir");
        std::fs::write(outside.join("secret.txt"), "not the run's").expect("w");
        std::fs::write(outside.join("dir/inner.txt"), "not the run's").expect("w");
        std::fs::write(ws.join("sub/notes.md"), "the run's").expect("w");
        std::os::unix::fs::symlink(outside.join("secret.txt"), ws.join("file-link")).expect("link");
        std::os::unix::fs::symlink(outside.join("dir"), ws.join("dir-link")).expect("link");
        assert!(std::process::Command::new("mkfifo").arg(ws.join("pipe")).status().expect("mkfifo").success());
        copy_dir(&ws, &dst, Path::new(""), None).expect("copies");
        assert_eq!(std::fs::read_to_string(dst.join("sub/notes.md")).expect("r"), "the run's");
        // Links that lead out of the tree are notes, never live links again
        // (#40 Y5-F01); nothing behind them was copied.
        for link in ["file-link", "dir-link"] {
            let m = std::fs::symlink_metadata(dst.join(link)).expect("there");
            assert!(m.file_type().is_file(), "{link} is a plain note, not a link");
            assert!(std::fs::read_to_string(dst.join(link)).expect("r").contains("replaced a symbolic link"));
        }
        std::os::unix::fs::symlink("sub", ws.join("inner-link")).expect("link");
        let inner = d.path().join("inner-copy");
        copy_dir(&ws, &inner, Path::new(""), None).expect("copies");
        assert!(std::fs::symlink_metadata(inner.join("inner-link")).expect("there").file_type().is_symlink(), "a link inside stays a link");
        assert!(!dst.join("pipe").exists(), "a pipe is skipped, not opened");
    }

    #[test]
    fn a_skill_is_copied_with_its_real_hidden_files_and_without_junk() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path().join("home");
        fs::create_dir_all(home.join("skills/verify")).expect("mkdir");
        fs::write(home.join("skills/verify/SKILL.md"), "# Verify").expect("write");
        fs::write(home.join("skills/verify/.config.json"), "{}").expect("a hidden input the skill reads");
        for junk in [".DS_Store", "._SKILL.md", "SKILL.md.swp", "SKILL.md~", ".#SKILL.md", "Thumbs.db"] {
            fs::write(home.join("skills/verify").join(junk), "x").expect("junk");
        }
        fs::create_dir_all(home.join("skills/verify/.git")).expect("mkdir");
        fs::write(home.join("skills/verify/.git/HEAD"), "ref").expect("write");
        fs::create_dir_all(home.join("automations/a")).expect("mkdir");
        fs::write(home.join("automations/a/automation.yaml"), "name: A\nskills: [verify]").expect("write");
        let reg = Registry::load(&home);
        let rd = RunDir::new(t.path().join("runs/r1"));
        rd.prepare(&reg.resolve("a").expect("resolves"), &reg.profile, "task", "system", &[]).expect("prepares");
        let skill = rd.workspace().join(".claude/skills/verify");
        assert!(skill.join(".config.json").is_file(), "a hidden file the skill reads is copied");
        for junk in [".DS_Store", "._SKILL.md", "SKILL.md.swp", "SKILL.md~", ".#SKILL.md", "Thumbs.db", ".git"] {
            assert!(!skill.join(junk).exists(), "{junk} is junk and is not copied");
        }
    }
    /// Every file under `dir`, relative, sorted.
    fn listing(dir: &Path) -> Vec<String> {
        fn walk(dir: &Path, rel: &Path, out: &mut Vec<String>) {
            for e in fs::read_dir(dir).expect("read").flatten() {
                let at = rel.join(e.file_name());
                if e.file_type().expect("type").is_dir() {
                    walk(&e.path(), &at, out);
                } else {
                    out.push(at.display().to_string());
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, Path::new(""), &mut out);
        out.sort();
        out
    }

    #[test]
    fn the_manifest_of_files_is_what_was_copied_and_nothing_else() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path().join("home");
        fs::create_dir_all(home.join("skills/verify/scripts")).expect("mkdir");
        fs::write(home.join("skills/verify/SKILL.md"), "# Verify\n\nSign as {{profile.name}}.").expect("write");
        fs::write(home.join("skills/verify/.config.json"), "{}").expect("write");
        fs::write(home.join("skills/verify/scripts/check.sh"), "echo hi").expect("write");
        fs::write(home.join("skills/verify/.DS_Store"), "junk").expect("junk");
        fs::write(home.join("profile.yaml"), "name: Sam Example\n").expect("write");
        fs::create_dir_all(home.join("automations/a")).expect("mkdir");
        fs::write(home.join("automations/a/automation.yaml"), "name: A\nskills: [verify]").expect("write");
        fs::write(home.join("automations/a/notes.txt"), "never copied").expect("write");
        let reg = Registry::load(&home);
        let r = reg.resolve("a").expect("resolves");
        let rd = RunDir::new(t.path().join("runs/r1"));
        let files = rd.prepare(&r, &reg.profile, "task", "system", &[]).expect("prepares");
        // The manifest lists every file of the workspace, once, and no other.
        let given: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
        assert_eq!(given, listing(&rd.workspace()), "the manifest and the workspace are the same list");
        assert!(given.iter().all(|p| !p.contains("notes.txt") && !p.contains(".DS_Store")), "{given:?}");
        // What it holds is what was written, with the owner's value filled in.
        let hash = |rel: &str| files.iter().find(|f| f.path == rel).map(|f| f.hash.clone()).expect("listed");
        assert_eq!(hash(".claude/skills/verify/SKILL.md"), hash_hex(b"# Verify\n\nSign as Sam Example."));
        assert_eq!(hash(".claude/skills/verify/scripts/check.sh"), hash_hex(b"echo hi"));
        // With nowhere to write, the same walk gives the same list.
        assert_eq!(stage_skills(&r, &reg.profile, &[], None).expect("lists"), files);
        // A change to a file it is given changes its entry; junk changes nothing.
        fs::write(home.join("skills/verify/.config.json"), "{\"a\":1}").expect("edit");
        fs::write(home.join("skills/verify/Thumbs.db"), "junk").expect("junk");
        let after = stage_skills(&reg.resolve("a").expect("resolves"), &reg.profile, &[], None).expect("lists");
        let changed: Vec<&str> = files.iter().zip(&after).filter(|(a, b)| a != b).map(|(a, _)| a.path.as_str()).collect();
        assert_eq!(changed, [".claude/skills/verify/.config.json"]);
        // The mode is part of the entry: the copy keeps it, and it decides what a run can execute.
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(home.join("skills/verify/scripts/check.sh"), fs::Permissions::from_mode(0o755)).expect("chmod");
        let modes = stage_skills(&reg.resolve("a").expect("resolves"), &reg.profile, &[], None).expect("lists");
        let script = |l: &[FileEntry]| l.iter().find(|f| f.path.ends_with("check.sh")).map(|f| (f.hash.clone(), f.mode)).expect("listed");
        assert_eq!(script(&modes).0, script(&files).0, "the same content");
        assert_eq!(script(&modes).1, 0o755);
        assert_ne!(script(&files).1, 0o755);
    }

    #[test]
    fn a_copy_of_an_earlier_workspace_is_listed_under_its_place() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = t.path().join("ws");
        fs::create_dir_all(ws.join("sub")).expect("mkdir");
        fs::write(ws.join("a.txt"), "a").expect("write");
        fs::write(ws.join("sub/b.txt"), "b").expect("write");
        std::os::unix::fs::symlink("a.txt", ws.join("link")).expect("link");
        let files = copy_dir(&ws, &t.path().join("copy"), Path::new("previous"), None).expect("copies");
        let given: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(given, ["previous/a.txt", "previous/link", "previous/sub/b.txt"]);
        assert_eq!(files[0].hash, hash_hex(b"a"));
        assert_eq!(listing(&t.path().join("copy")).len(), 3, "one entry for each");
    }
}
