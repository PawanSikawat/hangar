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
    std::fs::copy(STAND_IN, path).expect("copy the stand-in");
    // The tool's version is cached by path and modified time: a new stand-in must look new.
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
