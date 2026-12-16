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

/// Whether `inner` is `outer` or inside it, on real paths. macOS folders are
/// case-insensitive, so there `~/hangar` is inside `~/Hangar`.
pub fn within(inner: &Path, outer: &Path) -> bool {
    let (i, o) = (real(inner), real(outer));
    if cfg!(target_os = "macos") {
        let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        lower(&i).starts_with(lower(&o))
    } else {
        i.starts_with(o)
    }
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
}
