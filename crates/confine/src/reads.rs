//! What a run may read under `reads: granted` (#69), independent of the AI tool.
//!
//! Under `open` (every existing home) a run reads anything the denials do not name. Under `granted`
//! it reads its workspace, its grants (`Grants::dirs`), what the engine adds in [`ReadPlan::extra`]
//! (its automation folder, the knowledge packs it links, the folders its programs are found in), and
//! the system paths a program needs to start ([`system_reads`]). Nothing else, so the autopilot print
//! (#65), a hash of what a run is given, covers everything it can see.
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
/// the shell's own files, Homebrew's programs and the developer tools' shims. Not `/Library` as a whole
/// (its keychains and preferences are the owner's) and not `/private/tmp`, `/private/var/folders` or
/// `/Users`. Checked 2026-12-24 on macOS 26 (Claude Code 2.1.332, Codex 0.179.0, Antigravity 1.5.25).
pub const MACOS: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/etc",
    "/private/etc",
    "/var",
    "/private/var/select",
    "/private/var/db",
    "/dev",
    "/opt/homebrew",
    "/Library/Developer",
    "/Library/Apple",
];

/// The same on Linux. Not checked on a real Linux machine yet (2026-12-24): Verify safety's `reads-granted`
/// line judges it where it runs, and a home on `granted` cannot run a tool that has not passed it.
pub const LINUX: &[&str] =
    &["/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/dev", "/proc", "/sys", "/nix", "/run/systemd/resolve"];

/// Which system paths a run may read here, those that exist.
pub fn system_reads() -> Vec<PathBuf> {
    system_reads_of(if cfg!(target_os = "macos") { MACOS } else { LINUX }, Path::exists)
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

/// The folders on `path_var` a run's programs are found in: absolute, existing, real, and never `/`, the home
/// folder or one that holds it (a `PATH` with `.` or `~` in it must not open everything).
pub fn tool_dirs(path_var: &str, home: &Path) -> Vec<PathBuf> {
    use hangar_core::paths::real;
    let home = real(home);
    let mut out: Vec<PathBuf> = std::env::split_paths(path_var)
        .filter(|p| p.is_absolute() && p.is_dir())
        .map(|p| real(&p))
        .filter(|p| p.parent().is_some() && !home.starts_with(p))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The entries of `/`, and inside any entry that holds an allowed path, which are not allowed: what a tool that
/// cannot deny `/` and allow back is told to deny whole, so a file anywhere else is unreadable and so is one made
/// there later. `keep` is the allow-list; `skip` are entries the tool already refuses itself and that must not
/// be denied (a deny beats an allow in Antigravity, so one over the owner's home would refuse its own grants).
/// Links are left alone: what they lead to is an entry of its own. `list` reads one folder (empty when it cannot).
pub fn regions(keep: &[PathBuf], skip: &[PathBuf], list: &dyn Fn(&Path) -> Vec<PathBuf>) -> Vec<PathBuf> {
    fn walk(dir: &Path, keep: &[PathBuf], skip: &[PathBuf], list: &dyn Fn(&Path) -> Vec<PathBuf>, out: &mut Vec<PathBuf>, depth: usize) {
        for e in list(dir) {
            if keep.iter().any(|k| e.starts_with(k)) || skip.iter().any(|s| *s == e) {
                continue;
            }
            // An entry above something allowed is looked into (to a sane depth); any other is denied whole.
            let holds = keep.iter().chain(skip).any(|k| k.starts_with(&e));
            if holds && depth < 12 {
                walk(&e, keep, skip, list, out, depth + 1);
            } else {
                out.push(e);
            }
        }
    }
    let mut out = Vec::new();
    walk(Path::new("/"), keep, skip, list, &mut out, 0);
    out.sort();
    out.dedup();
    out
}

/// [`regions`] over the real file system.
pub fn regions_here(keep: &[PathBuf], skip: &[PathBuf]) -> Vec<PathBuf> {
    regions(keep, skip, &|dir| {
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        entries.flatten().filter(|e| !e.file_type().is_ok_and(|t| t.is_symlink())).map(|e| e.path()).collect()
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
    fn fs(tree: &[(&str, &[&str])]) -> impl Fn(&Path) -> Vec<PathBuf> {
        let map: BTreeMap<PathBuf, Vec<PathBuf>> =
            tree.iter().map(|(d, es)| (p(d), es.iter().map(|e| Path::new(d).join(e)).collect())).collect();
        move |d: &Path| map.get(d).cloned().unwrap_or_default()
    }

    fn mac() -> impl Fn(&Path) -> Vec<PathBuf> {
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
        let got = regions(&keep, &[], &mac());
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
        assert_eq!(regions(&keep, &[], &list), ["/Users/Shared", "/Users/a/Documents"].map(p).to_vec());
        // The tool refuses the home itself: it is neither denied nor looked into.
        assert_eq!(regions(&keep, &[p("/Users/a")], &list), [p("/Users/Shared")]);
    }

    #[test]
    fn a_folder_that_cannot_be_listed_and_a_very_deep_grant_end_the_walk_instead_of_looping() {
        let keep = vec![p("/a/b/c/d/e/f/g/h/i/j/k/l/m/n")];
        let list = |d: &Path| -> Vec<PathBuf> {
            if d == Path::new("/") { vec![p("/a")] } else { vec![d.join(d.file_name().map_or("x".into(), |n| n.to_os_string()))] }
        };
        // `/a`'s only child is `/a/a`, which holds nothing allowed: denied, not walked for ever.
        assert_eq!(regions(&keep, &[], &list), [p("/a/a")]);
        assert!(regions(&[p("/x")], &[], &|_| Vec::new()).is_empty(), "an unreadable root names nothing");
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
        let got = tool_dirs(path.to_str().expect("utf8"), &home);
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
        let got = regions_here(&[root.join("a")], &[]);
        assert!(got.contains(&root.join("b")), "a sibling of the allowed folder is denied: {got:?}");
        assert!(!got.contains(&root.join("l")), "a link is never denied itself");
        assert!(!got.contains(&root.join("a")) && !got.contains(&root), "neither the folder nor what holds it is denied");
        assert!(got.iter().all(|r| r.is_absolute() && !r.starts_with(root.join("a"))));
    }
}
