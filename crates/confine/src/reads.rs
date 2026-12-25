//! What a run may read under `reads: granted` (#69), independent of the AI tool.
//!
//! Under `open` (every existing home) a run reads anything the denials do not name. Under `granted`
//! it reads its workspace, its grants (`Grants::dirs`), what the engine adds in [`ReadPlan::extra`]
//! (its automation folder, the knowledge packs it links, the folders its programs are found in), and
//! the system paths a program needs to start ([`system_reads`]). Nothing else. The autopilot print (#65)
//! is a hash of what a run is given (its files, definitions and in-place reach); under `granted` anything
//! else a run could read is unreadable to it, except what the print leaves out on purpose: writable grants'
//! contents, the programs and the tool's own binary folder (readable but not hashed), and the tool's own
//! process (decision in `docs/roadmap.md`, #69).
//!
//! The three AI tools can express that differently, and each executor turns this plan into its own
//! controls (facts, with dates, in `.agents/rules/security.md`):
//!
//! - Claude Code denies `/` for its sandbox and allows the plan back (a sandbox `allowRead` beats
//!   `denyRead`, but never Hangar's own `Read` denials);
//! - Codex cannot start its sandbox helper under `"/" = "deny"`, and Antigravity's deny always beats its
//!   allow, so both get [`regions`]: every top-level folder (and, inside the system ones, every entry)
//!   that is not in the allow-list, denied whole.

use std::path::{Path, PathBuf};

/// The system paths a program needs to start on macOS: the OS, the C library's data, the user database,
/// the shell's own files, the folders of Homebrew's programs and the developer tools' shims. Each entry is a
/// folder of programs or their data, never a folder that holds the owner's own data: not `/Library` as a whole
/// (keychains, preferences), not Homebrew's `var` (`/opt/homebrew/var/postgresql@17` holds a database owned by
/// the user, 0700) or its `etc/gnupg`, not Intel Homebrew's `/usr/local/var` and `/usr/local/etc`, and not
/// `/private/var/db` as a whole (user records), `/private/tmp`, `/private/var/folders` or `/Users`. Narrowed after
/// the 2026-12-24 review (C1): the first list opened `/opt/homebrew` and `/private/var/db` whole, and a granted run
/// read a 0700 file under `/opt/homebrew/var` on all three tools. Checked on macOS 26 (Claude Code 2.1.332,
/// Codex 0.179.0, Antigravity 1.5.25) by running `git`, `python3`, `jq`, `curl` over TLS and `sh` in each
/// tool's sandbox with exactly this list (security.md).
pub const MACOS: &[&str] = &[
    "/usr/bin",
    "/usr/sbin",
    "/usr/lib",
    "/usr/libexec",
    "/usr/share",
    "/usr/standalone",
    "/usr/local/bin",
    "/usr/local/sbin",
    "/usr/local/lib",
    "/usr/local/libexec",
    "/usr/local/share",
    "/usr/local/include",
    "/usr/local/Cellar",
    "/usr/local/Caskroom",
    "/usr/local/opt",
    "/usr/local/Frameworks",
    "/bin",
    "/sbin",
    "/System",
    "/etc",
    "/private/etc",
    "/var",
    "/private/var/select",
    "/private/var/db/timezone",
    "/private/var/db/dyld",
    "/private/var/db/DetachedSignatures",
    "/private/var/db/xcode_select_link",
    "/dev",
    "/opt/homebrew/bin",
    "/opt/homebrew/sbin",
    "/opt/homebrew/Cellar",
    "/opt/homebrew/Caskroom",
    "/opt/homebrew/opt",
    "/opt/homebrew/lib",
    "/opt/homebrew/libexec",
    "/opt/homebrew/share",
    "/opt/homebrew/include",
    "/opt/homebrew/Frameworks",
    "/opt/homebrew/Library",
    "/opt/homebrew/etc/ca-certificates",
    "/opt/homebrew/etc/openssl@3",
    "/opt/homebrew/etc/openssl",
    "/Library/Developer",
    "/Library/Apple",
];

/// The same on Linux. Not checked on a real Linux machine yet (2026-12-24): Verify safety's `reads-granted`
/// line judges it where it runs, and a home on `granted` cannot run a tool that has not passed it. `/proc`
/// and `/sys` are not here (C6): `/proc/<pid>/environ` of the owner's other processes is readable by the
/// owner's user, and `/dev` is only the nodes a program opens, not `/dev/shm` (which a call with no tools is
/// denied on purpose). A tool or program that needs `/proc` or `/sys` makes the line warn, which blocks the tool
/// on `granted`, loudly, instead of opening them on a guess.
pub const LINUX: &[&str] = &[
    "/usr/bin",
    "/usr/sbin",
    "/usr/lib",
    "/usr/lib32",
    "/usr/lib64",
    "/usr/libexec",
    "/usr/share",
    "/usr/include",
    "/usr/local/bin",
    "/usr/local/sbin",
    "/usr/local/lib",
    "/usr/local/libexec",
    "/usr/local/share",
    "/usr/local/include",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/libx32",
    "/etc",
    "/dev/null",
    "/dev/zero",
    "/dev/random",
    "/dev/urandom",
    "/dev/tty",
    "/dev/fd",
    "/dev/stdin",
    "/dev/stdout",
    "/dev/stderr",
    "/nix",
    "/run/systemd/resolve",
];

/// Which system paths a run may read here, those that exist.
pub fn system_reads() -> Vec<PathBuf> {
    system_reads_of(if cfg!(target_os = "macos") { MACOS } else { LINUX }, |p| p.exists() || p.is_symlink())
}

/// [`system_reads`] over a list and a test for existence.
pub fn system_reads_of(list: &[&str], exists: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    list.iter().map(PathBuf::from).filter(|p| exists(p)).collect()
}

/// What a run on `reads: granted` may read besides its workspace and `Grants::dirs`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReadPlan {
    /// The run's automation folder, the knowledge packs it links, the folders its programs are found in.
    pub extra: Vec<PathBuf>,
    /// The system paths a program needs ([`system_reads`]).
    pub system: Vec<PathBuf>,
}

impl ReadPlan {
    /// The plan on this machine, with `extra` as the engine decided.
    pub fn here(extra: Vec<PathBuf>) -> Self {
        Self { extra, system: system_reads() }
    }

    /// Every folder or file the run may read that Hangar grants (real paths, sorted, without repeats): its
    /// workspace, `dirs` and the plan's extras. Never the system paths ([`Self::system`]).
    pub fn granted(&self, workdir: &Path, dirs: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
        use hangar_core::paths::real;
        let mut out: Vec<PathBuf> =
            std::iter::once(workdir.to_path_buf()).chain(dirs).chain(self.extra.iter().cloned()).map(|p| real(&p)).collect();
        out.sort();
        out.dedup();
        out
    }

    /// Refuse a run whose readable paths cannot be matched literally (C7, CF3): see [`unmatchable`]. Fails closed,
    /// naming the path and why.
    pub fn validate(&self, workdir: &Path, dirs: impl IntoIterator<Item = PathBuf>) -> Result<(), String> {
        home_folder()?;
        let granted = self.granted(workdir, dirs);
        // Claude Code's `Read` rules match without regard to letter case on macOS, so granting `Proj` would also let the
        // file tool read a sibling `proj` (F-B).
        if cfg!(target_os = "macos") {
            if let Some(clash) = granted.iter().find_map(|p| case_clash(p, &|d| list_names(d))) {
                return Err(clash);
            }
        }
        match granted.iter().find_map(|p| unmatchable(p).map(|why| (p, why))) {
            Some((p, why)) => Err(format!(
                "`{}` has {why} in its name, which `reads: granted` cannot match literally for every AI tool; rename the folder, or set `reads: open`",
                p.display()
            )),
            None => Ok(()),
        }
    }

    /// The system paths that are links (`/etc`, `/tmp`, `/var` on macOS): a sandbox that denies `/` needs the
    /// link itself allowed to walk through it, and allowing a link opens only the link, never its target (checked
    /// 2026-12-24, Claude Code 2.1.332: `/tmp` allowed, a canary in `/private/tmp` still refused).
    pub fn links(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self.system.iter().filter(|p| p.is_symlink()).cloned().collect();
        // Claude Code writes the shell's working folder to `/tmp/claude-<uid>` and refuses every command's
        // exit status when it cannot walk through `/tmp`; the link is the one entry that is not a system path.
        let tmp = Path::new("/tmp");
        if tmp.is_symlink() && !out.iter().any(|p| p == tmp) {
            out.push(tmp.to_path_buf());
        }
        out
    }
}

/// Whether a folder may be allowed for reading because a program (or the tool's own binary) is in it: never `/`,
/// the home folder or one that holds it (a `PATH` with `.` or `~` in it must not open everything).
pub fn program_dir_ok(dir: &Path, home: &Path) -> bool {
    let home = hangar_core::paths::real(home);
    let dir = hangar_core::paths::real(dir);
    dir.parent().is_some() && !home.starts_with(&dir)
}

/// The folder an AI tool's own binary is in, to be made readable for it (C5), or why it cannot be: the same rule
/// as a `PATH` folder, so a binary at the top of the home folder or of `/` never opens either.
pub fn binary_dir(program: &Path, home: &Path) -> Result<PathBuf, String> {
    // Without a home folder to compare with the rule means nothing: refuse (review M5).
    if home.as_os_str().is_empty() || !home.is_dir() {
        return Err(
            "HOME is not set to a folder, so Hangar cannot tell whether the tool's own folder holds it; set HOME, or `reads: open`".into(),
        );
    }
    let real = hangar_core::paths::real(program);
    let dir = real.parent().ok_or_else(|| format!("{} has no folder", real.display()))?;
    if program_dir_ok(dir, home) {
        Ok(dir.to_path_buf())
    } else {
        Err(format!(
            "the tool is installed in {}, which is `/`, your home folder or holds it, and `reads: granted` will not make that readable; install it in a folder of its own (or set `reads: open`)",
            dir.display()
        ))
    }
}

/// The names in a folder (empty when it cannot be read: such a folder has no sibling to clash with that Hangar can see).
fn list_names(dir: &Path) -> Vec<std::ffi::OsString> {
    std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default()
}

/// A message when some folder on `path` has a sibling whose name differs from its own only in letter case (`Proj` and
/// `proj`), naming both; `list` reads one folder. Only meaningful where a tool matches names without regard to case.
pub fn case_clash(path: &Path, list: &dyn Fn(&Path) -> Vec<std::ffi::OsString>) -> Option<String> {
    let mut parent = PathBuf::new();
    for c in path.components() {
        if let std::path::Component::Normal(n) = c {
            let mine = n.to_string_lossy().to_lowercase();
            let other = list(&parent).into_iter().find(|o| o != n && o.to_string_lossy().to_lowercase() == mine);
            if let Some(o) = other {
                return Some(format!(
                    "`{}` and `{}` differ only in letter case, and Claude Code's file rules match without regard to case here, so granting one would grant both; rename one of them, or set `reads: open`",
                    parent.join(n).display(),
                    parent.join(o).display()
                ));
            }
        }
        parent.push(c);
    }
    None
}

/// Characters that make a path a pattern for Claude Code's `Read(...)` rule and Codex's profile keys.
pub const GLOB_CHARS: &[char] = &['*', '?', '[', ']', '{', '}'];

/// The first path with a glob character in it, as text.
pub fn first_glob(paths: &[PathBuf]) -> Option<String> {
    paths.iter().map(|p| p.display().to_string()).find(|t| t.contains(GLOB_CHARS))
}

/// Why a path cannot be allowed for reading under `reads: granted`, or `None` when it can: a wildcard, a backslash
/// (unreadable through Claude Code's and Codex's rules), a control character, or whitespace at either end of any of
/// its names (Claude Code trims `Read(//x/dir )` to `/x/dir`, so the file tool read a sibling folder; checked
/// 2026-12-24 on 2.1.332, review CF3). Fails closed with the reason in a phrase.
pub fn unmatchable(path: &Path) -> Option<&'static str> {
    path.components().find_map(|c| match c {
        // A name that is not UTF-8 would be written lossily (`caf\u{FFFD}`) into a rule for another folder (F-A).
        std::path::Component::Normal(n) => match n.to_str() {
            Some(name) => name_problem(name),
            None => Some("a name that is not valid UTF-8"),
        },
        _ => None,
    })
}

/// Unicode's format characters (category Cf): invisible, and some tools drop or trim them (JavaScript's `trim` takes
/// U+FEFF off a rule, so `Read(//x/dir<FEFF>)` became `Read(//x/dir)`; review F1). The list is the category's ranges.
pub fn is_format_char(c: char) -> bool {
    matches!(
        c as u32,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E
            | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F
    )
}

/// Why one name (a single component) cannot be matched literally by every tool's rules, or `None`: a wildcard, a
/// backslash, a control or format character anywhere, or whitespace at either end (Rust's set and JavaScript's, which
/// adds U+FEFF). The one check behind [`unmatchable`], the regions to deny and the `PATH` folders (F1, F2, F6).
pub fn name_problem(name: &str) -> Option<&'static str> {
    if name.contains(GLOB_CHARS) {
        return Some("a wildcard character (one of * ? [ ] { })");
    }
    if name.contains('\\') {
        return Some("a backslash");
    }
    if name.chars().any(char::is_control) {
        return Some("a control character");
    }
    if name.chars().any(is_format_char) {
        return Some("an invisible formatting character");
    }
    // Claude Code's own path check refuses a name that ends in a dot, even named exactly (F-C).
    if name.ends_with('.') {
        return Some("a name that ends with a dot (Claude Code refuses it)");
    }
    let space = |c: char| c.is_whitespace() || c == '\u{FEFF}';
    if name.chars().next().is_some_and(space) || name.chars().next_back().is_some_and(space) {
        return Some("a name that starts or ends with a space");
    }
    None
}

/// Refuse a deny list that names a folder the tool would read as something else (F2): Antigravity trims and globs its
/// `read_file(…)` rules and Codex's profile keys are globs, so a sibling called `st*r` or ending in U+00A0 cannot
/// be denied literally. There is no literal way to deny it, so the run is refused, naming the folder.
pub fn check_region_names(regions: &[PathBuf]) -> Result<(), String> {
    match regions.iter().find_map(|r| unmatchable(r).map(|why| (r, why))) {
        Some((r, why)) => Err(format!(
            "`{}` has {why} in its name, so `reads: granted` cannot deny it literally for this AI tool; rename it, move the grant somewhere else, or set `reads: open`",
            r.display()
        )),
        None => Ok(()),
    }
}

/// The owner's home folder for the plan, or why the run is refused: without one the rule that keeps `PATH` and the
/// tool's folder from opening the home means nothing (F6, M5). One place, called by every executor through
/// [`ReadPlan::validate`].
pub fn home_folder() -> Result<PathBuf, String> {
    home_problem(std::env::var_os("HOME"))
}

fn home_problem(home: Option<std::ffi::OsString>) -> Result<PathBuf, String> {
    match home.map(PathBuf::from).filter(|h| h.is_absolute() && h.parent().is_some() && h.is_dir()) {
        Some(h) => Ok(h),
        None => {
            Err("HOME is not set to a folder, so `reads: granted` cannot tell which folders must stay closed; set HOME, or `reads: open`"
                .into())
        }
    }
}

/// The folders on `path_var` a run's programs are found in: absolute, existing, real, [`program_dir_ok`], and with
/// a name [`unmatchable`] accepts (a folder with an odd name is left out, so its programs stay unreadable, rather than
/// refusing the whole run for one `PATH` entry; granted folders, the workspace and the tool's folder are refused instead).
pub fn tool_dirs(path_var: &std::ffi::OsStr, home: &Path) -> Vec<PathBuf> {
    use hangar_core::paths::real;
    let mut out: Vec<PathBuf> = std::env::split_paths(path_var)
        .filter(|p| p.is_absolute() && p.is_dir())
        .map(|p| real(&p))
        .filter(|p| program_dir_ok(p, home) && unmatchable(p).is_none())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The entries of `/`, and inside any entry that holds an allowed path, which are not allowed: what a tool that
/// cannot deny `/` and allow back is told to deny whole, so a file anywhere else is unreadable. `keep` is the
/// allow-list; `skip` are entries the tool already refuses itself and that must not be denied (a deny beats an
/// allow in Antigravity, so one over the owner's home would refuse its own grants). Links are left alone: what
/// they lead to is an entry of its own. `list` reads one folder.
///
/// Fails closed (C2): a folder that must be looked into and cannot be listed is an error, never an empty
/// answer, since an empty answer would deny nothing inside a folder that holds a grant, or everything at `/`.
/// Only what is there when the run starts is named: an entry made later inside a looked-into folder (a volume
/// mounted under `/Volumes` while a grant is on one, a new folder next to a grant) is not denied; an entry
/// made later in a region denied whole is (O3).
pub fn regions(keep: &[PathBuf], skip: &[PathBuf], list: &dyn Fn(&Path) -> Result<Vec<PathBuf>, String>) -> Result<Vec<PathBuf>, String> {
    fn walk(
        dir: &Path,
        keep: &[PathBuf],
        skip: &[PathBuf],
        list: &dyn Fn(&Path) -> Result<Vec<PathBuf>, String>,
        out: &mut Vec<PathBuf>,
        depth: usize,
    ) -> Result<(), String> {
        for e in list(dir)? {
            if keep.iter().any(|k| e.starts_with(k)) || skip.contains(&e) {
                continue;
            }
            // An entry above something allowed is looked into (to a sane depth); any other is denied whole.
            let holds = keep.iter().chain(skip).any(|k| k.starts_with(&e));
            if holds && depth < 12 {
                walk(&e, keep, skip, list, out, depth + 1)?;
            } else {
                out.push(e);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(Path::new("/"), keep, skip, list, &mut out, 0)?;
    out.sort();
    out.dedup();
    Ok(out)
}

/// [`regions`] over the real file system. Any folder or entry that cannot be read is an error that names it.
pub fn regions_here(keep: &[PathBuf], skip: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    regions(keep, skip, &|dir| {
        let entries = std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
        let mut out = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
            let kind = entry.file_type().map_err(|e| format!("cannot look at {}: {e}", entry.path().display()))?;
            if !kind.is_symlink() {
                out.push(entry.path());
            }
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    /// A fake file system: folder → its entries.
    fn fs(tree: &[(&str, &[&str])]) -> impl Fn(&Path) -> Result<Vec<PathBuf>, String> {
        let map: BTreeMap<PathBuf, Vec<PathBuf>> =
            tree.iter().map(|(d, es)| (p(d), es.iter().map(|e| Path::new(d).join(e)).collect())).collect();
        move |d: &Path| map.get(d).cloned().ok_or_else(|| format!("cannot list {}", d.display()))
    }

    fn mac() -> impl Fn(&Path) -> Result<Vec<PathBuf>, String> {
        fs(&[
            ("/", &["usr", "Users", "Volumes", "private", "Library", "opt", "tmp-data"]),
            ("/private", &["etc", "tmp", "var"]),
            ("/private/var", &["db", "folders", "root", "select"]),
            ("/Library", &["Developer", "Keychains", "Preferences"]),
            ("/opt", &["homebrew", "data"]),
        ])
    }

    #[test]
    fn everything_not_allowed_is_denied_whole_and_what_holds_an_allowed_path_is_looked_into() {
        let keep: Vec<PathBuf> =
            ["/usr", "/private/etc", "/private/var/db", "/private/var/select", "/Library/Developer", "/opt/homebrew"].map(p).to_vec();
        let got = regions(&keep, &[], &mac()).expect("listed");
        assert_eq!(
            got,
            [
                "/Library/Keychains",
                "/Library/Preferences",
                "/Users",
                "/Volumes",
                "/opt/data",
                "/private/tmp",
                "/private/var/folders",
                "/private/var/root",
                "/tmp-data"
            ]
            .map(p),
            "no folder that holds an allowed path is denied whole, and `/private/etc` is not named at all"
        );
    }

    #[test]
    fn a_granted_folder_inside_a_region_keeps_its_ancestors_open_for_a_tool_whose_deny_beats_its_allow() {
        let list =
            fs(&[("/", &["Users"]), ("/Users", &["a", "Shared"]), ("/Users/a", &["Hangar", "Documents"]), ("/Users/a/Hangar", &["runs"])]);
        let keep = vec![p("/Users/a/Hangar/runs")];
        assert_eq!(regions(&keep, &[], &list).expect("listed"), ["/Users/Shared", "/Users/a/Documents"].map(p).to_vec());
        // The tool refuses the home itself: it is neither denied nor looked into.
        assert_eq!(regions(&keep, &[p("/Users/a")], &list).expect("listed"), [p("/Users/Shared")]);
    }

    #[test]
    fn a_very_deep_grant_ends_the_walk_instead_of_looping() {
        let keep = vec![p("/a/b/c/d/e/f/g/h/i/j/k/l/m/n")];
        let list = |d: &Path| -> Result<Vec<PathBuf>, String> {
            Ok(if d == Path::new("/") { vec![p("/a")] } else { vec![d.join(d.file_name().map_or("x".into(), |n| n.to_os_string()))] })
        };
        // `/a`'s only child is `/a/a`, which holds nothing allowed: denied, not walked for ever.
        assert_eq!(regions(&keep, &[], &list).expect("listed"), [p("/a/a")]);
    }

    /// C2: a folder that must be looked into and cannot be listed is an error naming it, never "deny nothing".
    #[test]
    fn a_folder_that_cannot_be_listed_fails_closed() {
        let err = regions(&[p("/x")], &[], &|_| Err("cannot list /: denied".into())).expect_err("an unreadable root is an error");
        assert!(err.contains("cannot list /"), "{err}");
        // A folder that holds the grant, listed once the root was.
        let list = fs(&[("/", &["Users", "Volumes"])]);
        let err = regions(&[p("/Users/a/grant")], &[], &list).expect_err("the folder holding the grant cannot be listed");
        assert!(err.contains("/Users"), "{err}");
        // An unreadable folder that holds nothing allowed is denied whole and never listed: no error.
        assert_eq!(
            regions(&[p("/Users/a/grant")], &[], &fs(&[("/", &["Users", "Volumes"]), ("/Users", &["a"]), ("/Users/a", &["grant", "x"])]))
                .expect("ok"),
            [p("/Users/a/x"), p("/Volumes")]
        );
    }

    /// C2 on the real file system: a folder that cannot be listed (mode 000) that holds the grant refuses.
    #[test]
    fn the_real_listing_refuses_a_folder_it_cannot_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let root = hangar_core::paths::real(t.path());
        let hidden = root.join("hidden");
        std::fs::create_dir_all(hidden.join("grant")).expect("mkdir");
        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let got = regions_here(&[hidden.join("grant")], &[]);
        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o700)).expect("chmod back");
        // Root can read anything; there the folder lists and nothing fails.
        if std::fs::read_dir(&hidden).is_err() {
            assert!(got.is_err_and(|e| e.contains("hidden")), "the unreadable folder is named");
        }
    }

    #[test]
    fn the_plan_names_the_workspace_grants_and_extras_once_each_and_never_the_system() {
        let plan = ReadPlan { extra: vec![p("/h/automations/a"), p("/ref")], system: vec![p("/usr")] };
        let got = plan.granted(Path::new("/runs/r/workspace"), [p("/ref"), p("/work")]);
        assert_eq!(got, ["/h/automations/a", "/ref", "/runs/r/workspace", "/work"].map(p).to_vec());
        assert!(!got.contains(&p("/usr")));
    }

    #[test]
    fn system_paths_are_those_that_exist_and_links_are_the_ones_that_are_links() {
        let t = tempfile::tempdir().expect("tempdir");
        let real_dir = t.path().join("real");
        std::fs::create_dir(&real_dir).expect("mkdir");
        std::os::unix::fs::symlink(&real_dir, t.path().join("link")).expect("link");
        let link = t.path().join("link");
        let list = [real_dir.to_str().expect("utf8"), link.to_str().expect("utf8"), "/nowhere-69"];
        let sys = system_reads_of(&list, Path::exists);
        assert_eq!(sys, [real_dir.clone(), t.path().join("link")], "the missing one is dropped");
        let plan = ReadPlan { extra: vec![], system: sys };
        assert!(plan.links().contains(&t.path().join("link")) && !plan.links().contains(&real_dir));
        assert!(!system_reads().is_empty() && system_reads().iter().all(|p| p.exists()));
        assert!(ReadPlan::here(vec![p("/x")]).extra == [p("/x")]);
    }

    #[test]
    fn program_folders_are_absolute_real_existing_and_never_the_home_or_what_holds_it() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path().join("home");
        let bin = home.join(".local/bin");
        let other = t.path().join("opt-bin");
        for d in [&bin, &other] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        let path = std::env::join_paths([
            bin.as_path(),
            other.as_path(),
            home.as_path(),
            t.path(),
            Path::new("/"),
            Path::new("relative/bin"),
            Path::new("/missing-69/bin"),
            bin.as_path(),
        ])
        .expect("joined");
        let got = tool_dirs(&path, &home);
        let r = |p: &Path| hangar_core::paths::real(p);
        assert_eq!(got, {
            let mut v = vec![r(&bin), r(&other)];
            v.sort();
            v
        });
    }

    #[test]
    fn the_real_listing_skips_links_and_names_real_entries() {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(t.path().join("a")).expect("mkdir");
        std::fs::create_dir(t.path().join("b")).expect("mkdir");
        std::os::unix::fs::symlink(t.path().join("a"), t.path().join("l")).expect("link");
        let root = hangar_core::paths::real(t.path());
        let got = regions_here(&[root.join("a")], &[]).expect("listed");
        assert!(got.contains(&root.join("b")), "a sibling of the allowed folder is denied: {got:?}");
        assert!(!got.contains(&root.join("l")), "a link is never denied itself");
        assert!(!got.contains(&root.join("a")) && !got.contains(&root), "neither the folder nor what holds it is denied");
        assert!(got.iter().all(|r| r.is_absolute() && !r.starts_with(root.join("a"))));
    }

    /// C1: the system list names folders of programs, never one that holds the owner's own data.
    #[test]
    fn the_system_lists_open_no_folder_of_the_owners_data() {
        for list in [MACOS, LINUX] {
            for e in list {
                for data in [
                    "/opt/homebrew/var",
                    "/usr/local/var",
                    "/usr/local/etc",
                    "/private/var/db/dslocal",
                    "/opt/homebrew/etc/gnupg",
                    "/Library/Keychains",
                    "/Users",
                    "/private/tmp",
                    "/proc/1/environ",
                    "/sys/kernel",
                    "/dev/shm",
                ] {
                    // macOS has no `/dev/shm`; its whole `/dev` is the nodes.
                    if data == "/dev/shm" && list == MACOS {
                        continue;
                    }
                    assert!(!Path::new(data).starts_with(e), "{e} would hold {data}");
                }
            }
        }
        assert!(LINUX.iter().all(|e| !e.starts_with("/proc") && !e.starts_with("/sys") && *e != "/dev"));
    }

    /// C5: a tool's own folder is held to the rule PATH folders are.
    #[test]
    fn a_folder_that_holds_the_home_or_is_the_root_is_not_a_program_folder() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path().join("home");
        let sub = home.join("bin");
        std::fs::create_dir_all(&sub).expect("mkdir");
        assert!(program_dir_ok(&sub, &home));
        assert!(!program_dir_ok(&home, &home), "the home itself");
        assert!(!program_dir_ok(t.path(), &home), "what holds the home");
        assert!(!program_dir_ok(Path::new("/"), &home));
        // The tool's own binary: its folder when fine, a message when it holds the home.
        let tool = sub.join("codex");
        std::fs::write(&tool, "x").expect("w");
        assert_eq!(binary_dir(&tool, &home).expect("ok"), hangar_core::paths::real(&sub));
        let top = t.path().join("codex");
        std::fs::write(&top, "x").expect("w");
        let err = binary_dir(&top, &home).expect_err("holds the home");
        assert!(err.contains("reads: open") && err.contains("holds it"), "{err}");
        assert!(binary_dir(Path::new("/"), &home).is_err());
    }

    /// C7: a wildcard in a path refuses the run (naming it); a program folder with one is left out.
    #[test]
    fn a_path_with_a_wildcard_is_refused_and_a_program_folder_with_one_is_left_out() {
        let plan = ReadPlan { extra: vec![p("/h/we[ir]d")], system: vec![] };
        let err = plan.validate(Path::new("/runs/r/workspace"), [p("/ref")]).expect_err("refused");
        assert!(err.contains("/h/we[ir]d") && err.contains("reads: open"), "{err}");
        for bad in ["/a*b", "/a?b", "/a{b}", "/a]b"] {
            assert!(ReadPlan { extra: vec![p(bad)], system: vec![] }.validate(Path::new("/w"), []).is_err(), "{bad}");
        }
        assert!(ReadPlan { extra: vec![p("/h/plain")], system: vec![] }.validate(Path::new("/w"), [p("/ref")]).is_ok());
        let t = tempfile::tempdir().expect("tempdir");
        let odd = t.path().join("b*n");
        let fine = t.path().join("bin");
        for d in [&odd, &fine] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        let path = std::env::join_paths([odd.as_path(), fine.as_path()]).expect("joined");
        let got = tool_dirs(&path, Path::new("/nowhere-home"));
        assert_eq!(got, [hangar_core::paths::real(&fine)]);
    }

    /// CF3: a name that starts or ends with a space (Claude Code trims it, and the file tool read a sibling), a
    /// backslash and a control character refuse like a wildcard.
    #[test]
    fn whitespace_backslashes_and_control_characters_in_a_granted_path_refuse_the_run() {
        for (path, why) in [
            ("/x/dir ", "starts or ends with a space"),
            ("/x/ dir", "starts or ends with a space"),
            ("/x/a\\b", "backslash"),
            ("/x/a\nb", "control character"),
            ("/x/a\tb", "control character"),
            ("/x/a*b", "wildcard"),
        ] {
            let err = ReadPlan { extra: vec![p(path)], system: vec![] }.validate(Path::new("/w"), []).expect_err(path);
            assert!(err.contains(why), "{path:?}: {err}");
        }
        // A space inside a name is fine.
        assert!(ReadPlan { extra: vec![p("/x/my dir/sub folder")], system: vec![] }.validate(Path::new("/w"), []).is_ok());
        assert!(ReadPlan { extra: vec![], system: vec![] }.validate(Path::new("/w "), []).is_err(), "the workspace too");
    }

    /// M5: with no home folder to compare against, the tool's own folder is refused.
    #[test]
    fn a_missing_home_refuses_the_tools_own_folder() {
        let t = tempfile::tempdir().expect("tempdir");
        let tool = t.path().join("codex");
        std::fs::write(&tool, "x").expect("w");
        let err = binary_dir(&tool, Path::new("")).expect_err("no home");
        assert!(err.contains("HOME"), "{err}");
        assert!(binary_dir(&tool, &t.path().join("not-a-folder")).is_err());
    }

    /// F1: the one name check refuses what Claude Code trims like JavaScript (U+FEFF), invisible format characters
    /// anywhere, and any whitespace at either end; a space or a letter inside a name is fine.
    #[test]
    fn one_name_check_refuses_invisible_and_trimmable_names() {
        for (name, why) in [
            ("dir\u{FEFF}", "invisible"),
            ("\u{FEFF}dir", "invisible"),
            ("di\u{200B}r", "invisible"),
            ("dir\u{202E}", "invisible"),
            ("d\u{2060}ir", "invisible"),
            ("dir\u{A0}", "starts or ends"),
            ("\u{2003}dir", "starts or ends"),
            ("dir ", "starts or ends"),
            ("a*b", "wildcard"),
            ("a\\b", "backslash"),
            ("a\u{7f}b", "control"),
        ] {
            let got = name_problem(name).unwrap_or_else(|| panic!("{name:?} passes"));
            assert!(got.contains(why), "{name:?}: {got}");
            // As a component of a granted path, through validate.
            let err = ReadPlan { extra: vec![p(&format!("/x/{name}/sub"))], system: vec![] }.validate(Path::new("/w"), []).expect_err(name);
            assert!(err.contains(why), "{name:?}: {err}");
        }
        for fine in ["dir", "my dir", "caf\u{e9}", "日本語", "a-b_c.d", ".hidden"] {
            assert_eq!(name_problem(fine), None, "{fine:?}");
        }
    }

    /// F2: the regions to deny get the same check; one that cannot be denied literally refuses, naming it.
    #[test]
    fn a_region_the_tool_would_read_as_another_name_refuses_the_run() {
        assert!(check_region_names(&[p("/opt/work/proj"), p("/Library/Application Support")]).is_ok());
        for odd in ["/opt/work/st*r", "/opt/work/we[ir]d", "/opt/work/qu?e", "/opt/work/x\u{A0}", "/opt/work/y\u{FEFF}", "/opt/work/a{b}"] {
            let err = check_region_names(&[p("/opt/ok"), p(odd)]).expect_err(odd);
            assert!(err.contains(odd) && err.contains("reads: open"), "{odd}: {err}");
        }
    }

    /// F6, M5: no HOME folder, no granted run; a PATH folder with an odd name is left out.
    #[test]
    fn a_missing_home_refuses_the_plan_and_a_path_folder_with_an_odd_name_is_left_out() {
        assert!(home_problem(None).is_err_and(|e| e.contains("HOME")));
        assert!(home_problem(Some("relative".into())).is_err());
        assert!(home_problem(Some("/nowhere-69".into())).is_err());
        assert!(home_problem(Some(std::env::temp_dir().into_os_string())).is_ok());
        let t = tempfile::tempdir().expect("tempdir");
        let odd = t.path().join("b\u{FEFF}");
        let fine = t.path().join("bin");
        for d in [&odd, &fine] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        let path = std::env::join_paths([odd.as_path(), fine.as_path()]).expect("joined");
        assert_eq!(tool_dirs(&path, Path::new("/nowhere-home")), [hangar_core::paths::real(&fine)]);
    }

    /// F-A: a name that is not UTF-8 refuses (it would be written lossily into another folder's rule).
    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_utf8_is_refused() {
        use std::os::unix::ffi::OsStrExt as _;
        let odd = Path::new("/x").join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        assert_eq!(unmatchable(&odd), Some("a name that is not valid UTF-8"));
        assert!(check_region_names(std::slice::from_ref(&odd)).is_err());
        assert!(ReadPlan { extra: vec![odd], system: vec![] }.validate(Path::new("/w"), []).is_err());
        let t = tempfile::tempdir().expect("tempdir");
        let dir = t.path().join(std::ffi::OsStr::from_bytes(b"bin\xe9"));
        // macOS's file system refuses such a name; Linux's takes it. There, a PATH folder with it, named in PATH or
        // reached through a link with a plain name, is left out, and only it: the plain folder beside it is kept.
        let made = std::fs::create_dir(&dir);
        if cfg!(target_os = "linux") {
            made.expect("Linux takes a name that is not UTF-8");
        }
        if dir.is_dir() {
            let (link, fine) = (t.path().join("odd-bin"), t.path().join("bin"));
            std::os::unix::fs::symlink(&dir, &link).expect("link");
            std::fs::create_dir(&fine).expect("mkdir");
            let path = std::env::join_paths([dir.as_path(), link.as_path(), fine.as_path()]).expect("joined");
            assert_eq!(tool_dirs(&path, Path::new("/nowhere-home")), [hangar_core::paths::real(&fine)], "only the odd folder is left out");
        }
    }

    /// F-B: two folders that differ only in case are a clash; others are not.
    #[test]
    fn a_granted_folder_with_a_sibling_that_differs_only_in_case_is_refused() {
        let lister = |d: &Path| -> Vec<std::ffi::OsString> {
            match d.to_str().unwrap_or_default() {
                "" | "/" => vec!["x".into()],
                "/x" => vec!["Proj".into(), "proj".into(), "other".into()],
                "/x/other" => vec!["a".into()],
                _ => vec![],
            }
        };
        let err = case_clash(Path::new("/x/Proj/sub"), &lister).expect("clash");
        assert!(err.contains("/x/Proj") && err.contains("/x/proj") && err.contains("reads: open"), "{err}");
        assert!(case_clash(Path::new("/x/other/a"), &lister).is_none());
        // On the real file system, a folder with no such sibling passes.
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(t.path().join("Only")).expect("mkdir");
        assert!(case_clash(&t.path().join("Only"), &|d| list_names(d)).is_none());
    }

    /// F-C, F-D and the root as a home.
    #[test]
    fn a_name_ending_in_a_dot_and_a_root_home_are_refused_with_what_to_do() {
        assert!(name_problem("dir.").is_some_and(|w| w.contains("dot")));
        assert_eq!(name_problem(".hidden"), None);
        assert_eq!(name_problem("a.b"), None);
        assert!(ReadPlan { extra: vec![p("/x/dir.")], system: vec![] }.validate(Path::new("/w"), []).is_err());
        let err = check_region_names(&[p("/Volumes/D/Movies [1080p]")]).expect_err("odd sibling");
        assert!(err.contains("rename it") && err.contains("move the grant") && err.contains("reads: open"), "{err}");
        assert!(home_problem(Some("/".into())).is_err(), "/ is not a home");
    }
}
