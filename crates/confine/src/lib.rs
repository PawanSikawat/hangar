//! Hangar's confinement (#6): everything a run may do and how it is enforced,
//! apart from orchestration, so it can be reviewed line by line.
//!
//! - [`confinement`]: the tool-neutral plan (`Grants`) from an automation's
//!   capabilities, and what no run may read (`denials`);
//! - [`executor`]: how Claude Code, Codex and Antigravity are started so they
//!   enforce it (and the command and scripted executors);
//! - [`links`]: links that lead out of a folder a run may write (#40 Y5-F01);
//! - [`process`]: every child process, in its own group, killed whole;
//! - [`approver`]: Hangar's answer to a delivery's permission prompts;
//! - [`tools`]: Hangar-run tools and the MCP stdio loop Hangar's servers use;
//! - [`probe`]: Verify safety's script and how its result is judged.
//!
//! It depends on `hangar-core` only, never on the store. Every guarantee made
//! here has a probe line or a test, and a change here gets `/code-review high`
//! (AGENTS.md).

pub mod approver;
pub mod confinement;
pub mod executor;
pub mod gitguard;
pub mod gitsnap;
pub mod links;
#[cfg(test)]
mod open_pin;
pub mod probe;
pub mod process;
mod proctable;
pub mod reads;
pub mod survivors;
pub mod tools;
pub mod tree;

/// Create `dir` (and its parents) and make it private to this user (0700).
/// The same rule as `crate::private_dir`, kept here so this crate
/// never depends on the store.
pub fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_private_folder_is_made_and_kept_0700() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let d = t.path().join("a/b");
        super::private_dir(&d).expect("made");
        assert_eq!(std::fs::metadata(&d).expect("meta").permissions().mode() & 0o777, 0o700);
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).expect("widen");
        super::private_dir(&d).expect("again");
        assert_eq!(std::fs::metadata(&d).expect("meta").permissions().mode() & 0o777, 0o700, "an existing folder is narrowed again");
    }
}
