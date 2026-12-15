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
}
