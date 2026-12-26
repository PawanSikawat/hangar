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

/// A tool that answers `--version` with `version` and anything else with `other`.
pub fn tool_saying(path: &Path, version: &str, other: &str) -> PathBuf {
    stand_in(path, &json!({ "rules": [{ "args": "--version", "say": format!("{version}\n") }], "default": format!("{other}\n") }))
}

/// A tool that prints `line` for every start, whatever it is asked.
pub fn tool_printing(path: &Path, line: &str) -> PathBuf {
    stand_in(path, &json!({ "default": format!("{line}\n") }))
}

/// Record, for the fake Claude Code `desktop_yaml` installs, a Verify safety result on its current version: every line
/// passed, and the session bus line as `bus` (none: never run, as for a version verified before it existed).
pub async fn verified_claude(e: &hangar_engine::Engine, bus: Option<hangar_core::enums::CheckStatus>) {
    let check = |id: &str, status| hangar_core::model::CheckResult {
        id: id.into(),
        category: "x".into(),
        label: id.into(),
        status,
        detail: String::new(),
        remedy: None,
    };
    let mut checks = vec![check("ran", hangar_core::enums::CheckStatus::Pass)];
    checks.extend(bus.map(|s| check(hangar_confine::probe::SESSION_BUS_CHECK, s)));
    checks.push(hangar_engine::agents::standin_hard_link_check("refused"));
    let v = hangar_engine::agents::Verification {
        agent: hangar_core::enums::Agent::Claude,
        version: "9.8.7".into(),
        probe: hangar_engine::agents::PROBE,
        env: String::new(),
        at: chrono::Utc::now(),
        passed: !checks.iter().any(|c| c.status == hangar_core::enums::CheckStatus::Fail),
        checks,
        tokens: None,
        cost_usd: None,
        started_by: Default::default(),
    };
    e.save_agent_verification(&v).await.expect("saved");
}

/// `hangar.yaml` for a home whose only AI tool is the fake Claude Code at `<home>/fake-claude` (written here), with the
/// notifications as given.
pub fn desktop_yaml(r: &Path, notifications: bool) -> String {
    let bin = r.join("fake-claude");
    tool_saying(&bin, "9.8.7 (Claude Code)", r#"{"loggedIn":true}"#);
    format!(
        "notifications: {notifications}\nclaude_binary: {}\nmin_free_disk_gb: 0\nagents:\n  codex: {{ binary: no-codex-here }}\n  antigravity: {{ binary: no-agy-here }}\n",
        bin.display()
    )
}
