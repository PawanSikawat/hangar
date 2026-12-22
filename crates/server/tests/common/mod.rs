//! Stand-in AI tools for the server's tests (#66): a copy of the stand-in binary where the tool
//! should be, and what it says in `<path>.says` (see `crates/engine/src/bin/hangar-stand-in.rs`).

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use serde_json::Value;

/// The stand-in binary, built with this package's tests.
pub const STAND_IN: &str = env!("CARGO_BIN_EXE_hangar-stand-in-server");

/// Put a stand-in tool at `path` that says `says`, and return the path.
pub fn stand_in(path: &Path, says: &Value) -> PathBuf {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    let _ = std::fs::remove_file(path);
    // Copied and touched by child processes, never opened for writing here. Linux refuses to start
    // a program while any process holds it open for writing (ETXTBSY), and a write handle opened
    // in this process leaks for a moment into a child another test thread forks at that instant.
    // A shell script never met this (the kernel starts the shell, not the script); a binary does.
    // `touch`: the tool's version is cached by path and modified time, so a new stand-in must look
    // new even where a copy keeps the source's time.
    for (cmd, args) in [("cp", vec![Path::new(STAND_IN), path]), ("touch", vec![path])] {
        let ok = std::process::Command::new(cmd).args(args).status().is_ok_and(|s| s.success());
        assert!(ok, "{cmd} the stand-in to {}", path.display());
    }
    let mut sidecar = path.as_os_str().to_owned();
    sidecar.push(".says");
    std::fs::write(sidecar, says.to_string()).expect("write what it says");
    path.to_path_buf()
}
