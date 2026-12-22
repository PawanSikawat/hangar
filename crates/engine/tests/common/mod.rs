//! Stand-in AI tools for the engine's tests (#66): a copy of `hangar-stand-in` where the tool
//! should be, and what it says in `<path>.says`. No test writes a shell script for a tool: the
//! shell differs between macOS and Linux (a `--version` answer and `printf` escapes failed CI
//! once each), the stand-in does not.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// The stand-in binary, built with this package's tests.
pub const STAND_IN: &str = env!("CARGO_BIN_EXE_hangar-stand-in");

/// Put a stand-in tool at `path` that says `says` (see `bin/hangar-stand-in.rs`), and return the path.
pub fn stand_in(path: &Path, says: &Value) -> PathBuf {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    // Remove first: a copy over a running or cached file keeps its modified time on some systems.
    let _ = std::fs::remove_file(path);
    std::fs::copy(STAND_IN, path).expect("copy the stand-in");
    // A copy may carry the source's modified time on some systems; the tool's version is cached by
    // path and modified time, so a new stand-in must look new.
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(std::time::SystemTime::now()))
        .expect("touch the stand-in");
    let mut sidecar = path.as_os_str().to_owned();
    sidecar.push(".says");
    std::fs::write(sidecar, says.to_string()).expect("write what it says");
    path.to_path_buf()
}

/// A tool that answers `--version` with `version` and anything else with `other`.
pub fn tool_saying(path: &Path, version: &str, other: &str) -> PathBuf {
    stand_in(path, &json!({ "rules": [{ "args": "--version", "say": format!("{version}\n") }], "default": format!("{other}\n") }))
}

/// A tool that prints `line` for every start, whatever it is asked.
pub fn tool_printing(path: &Path, line: &str) -> PathBuf {
    stand_in(path, &json!({ "default": format!("{line}\n") }))
}
