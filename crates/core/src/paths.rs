//! Path helpers shared by definitions.

use std::path::{Path, PathBuf};

/// Expand a leading `~` to the user's home directory. Paths without one are
/// returned unchanged; relative paths are resolved against `base`.
pub fn resolve(raw: &str, base: &Path) -> PathBuf {
    let expanded = expand_home(raw);
    if expanded.is_absolute() { expanded } else { base.join(expanded) }
}

/// Expand a leading `~` (alone or followed by `/`) to `$HOME`.
pub fn expand_home(raw: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match (raw.strip_prefix('~'), home) {
        (Some(""), Some(h)) => h,
        (Some(rest), Some(h)) if rest.starts_with('/') => h.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(raw),
    }
}

/// The path the filesystem will actually use: `.` and `..` resolved, and the
/// deepest part that exists followed through symlinks (`/tmp` is
/// `/private/tmp` on macOS). What does not exist yet is kept as written.
pub fn real(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut lexical = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                lexical.pop();
            }
            Component::CurDir => {}
            other => lexical.push(other.as_os_str()),
        }
    }
    let mut missing = Vec::new();
    let mut base = lexical.as_path();
    loop {
        if let Ok(found) = std::fs::canonicalize(base) {
            return missing.iter().rev().fold(found, |acc: PathBuf, part| acc.join(part));
        }
        match (base.parent(), base.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_os_string());
                base = parent;
            }
            _ => return lexical,
        }
    }
}

/// Whether `path` is inside a system temp folder (`$TMPDIR`, `/tmp`, `/var/folders`, `/var/tmp`,
/// `/dev/shm`), compared on real paths. Runs with tools are denied those folders as a whole, so a
/// grant or knowledge source there could not work, and opening the way to it would open the
/// folder around it (#40 Z3-F06).
pub fn in_system_temp(path: &Path) -> bool {
    let temp = std::env::temp_dir();
    let roots = [
        temp.as_path(),
        Path::new("/tmp"),
        Path::new("/private/tmp"),
        Path::new("/var/folders"),
        Path::new("/private/var/folders"),
        Path::new("/var/tmp"),
        Path::new("/dev/shm"),
    ];
    roots.iter().any(|r| r.exists() && within(path, r))
}

/// Whether `inner` is `outer` or inside it, on real paths. macOS folders are
/// case-insensitive, so there `~/hangar` is inside `~/Hangar`.
pub fn within(inner: &Path, outer: &Path) -> bool {
    within_real(&real(inner), &real(outer))
}

/// [`within`] for paths that are already real (no filesystem calls): for a
/// walk that started at a real root and never follows a symlink.
pub fn within_real(inner: &Path, outer: &Path) -> bool {
    let fold = |p: &Path| {
        let text = p.to_string_lossy();
        PathBuf::from(if cfg!(target_os = "macos") { text.to_lowercase() } else { text.into_owned() })
    };
    fold(inner).starts_with(fold(outer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_home_and_resolves_relative_paths() {
        let home = PathBuf::from(std::env::var("HOME").expect("HOME is set in tests"));
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("~/x/y"), home.join("x/y"));
        assert_eq!(expand_home("~other/x"), PathBuf::from("~other/x"));
        assert_eq!(resolve("scripts/a.sh", Path::new("/base")), PathBuf::from("/base/scripts/a.sh"));
        assert_eq!(resolve("/abs", Path::new("/base")), PathBuf::from("/abs"));
    }

    #[test]
    fn real_paths_see_through_dots_and_symlinks() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path().join("Hangar");
        std::fs::create_dir_all(home.join("automations")).expect("mkdir");
        std::fs::create_dir_all(t.path().join("work")).expect("mkdir");
        assert!(within(&t.path().join("work/../Hangar/automations"), &home), "`..` back into the home");
        std::os::unix::fs::symlink(&home, t.path().join("notes")).expect("symlink");
        assert!(within(&t.path().join("notes/automations/new"), &home), "a symlink into the home, to a folder not made yet");
        assert!(!within(&t.path().join("work"), &home));
        assert!(within(&home, &t.path().join("work/..")), "a grant of the parent contains the home");
        if cfg!(target_os = "macos") {
            assert!(within(&t.path().join("hangar/automations"), &home), "case-insensitive on macOS");
        }
    }

    #[test]
    fn within_real_compares_without_the_filesystem() {
        // Nothing here exists, and a symlink is not seen through: the caller resolved both.
        assert!(within_real(Path::new("/nowhere/home/state/x"), Path::new("/nowhere/home/state")));
        assert!(within_real(Path::new("/nowhere/home"), Path::new("/nowhere/home")));
        assert!(!within_real(Path::new("/nowhere/homestead"), Path::new("/nowhere/home")), "whole components only");
        assert_eq!(
            within_real(Path::new("/Nowhere/Home/a"), Path::new("/nowhere/home")),
            cfg!(target_os = "macos"),
            "case-insensitive on macOS only"
        );
    }
}
