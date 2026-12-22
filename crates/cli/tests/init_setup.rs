//! `hangar init` and first-run setup (#47), through the built binary. The AI tools here are the
//! demo's fakes, which have no sandbox: Verify safety fails them, honestly, so setup must pass them
//! over and write nothing.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn fake(home: &Path, tool: &str, sub: &str) -> String {
    let p = home.join("bin").join(tool);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("bin");
    std::fs::write(&p, format!("#!/bin/sh\necho started >> \"{}\"\nexec {BIN} {sub} \"$@\"\n", home.join("started").display()))
        .expect("script");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    p.display().to_string()
}

fn home_with_fakes() -> tempfile::TempDir {
    let t = tempfile::tempdir().expect("tempdir");
    let r = t.path();
    let (claude, codex) = (fake(r, "claude", "fake-claude"), fake(r, "codex", "fake-codex"));
    std::fs::write(
        r.join("hangar.yaml"),
        format!("notifications: false\nmin_free_disk_gb: 0\ngh_binary: /no/gh\nagents:\n  claude: {{ binary: '{claude}' }}\n  codex: {{ binary: '{codex}' }}\n  antigravity: {{ binary: /no/agy }}\n"),
    )
    .expect("settings");
    t
}

#[test]
fn init_without_a_terminal_writes_files_and_starts_no_tool() {
    let t = home_with_fakes();
    let out = Command::new(BIN).args(["init", "--home"]).arg(t.path()).stdin(Stdio::null()).output().expect("init");
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("hangar init --yes"), "{text}");
    assert!(t.path().join("actions.yaml").is_file());
    assert!(!t.path().join("started").exists(), "no AI tool was started without someone to answer");
    let skipped = Command::new(BIN).args(["init", "--no-setup", "--yes", "--home"]).arg(t.path()).output().expect("init");
    assert!(skipped.status.success() && !t.path().join("started").exists(), "--no-setup only writes files");
}

#[test]
fn init_yes_passes_over_tools_that_fail_their_check_and_writes_no_starter() {
    let t = home_with_fakes();
    let out = Command::new(BIN).args(["init", "--yes", "--home"]).arg(t.path()).stdin(Stdio::null()).output().expect("init");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("Found on this machine") && text.contains("was passed over: it failed its safety check"), "{text}");
    assert!(text.contains("No AI tool is signed in here") || text.contains("No tool passed"), "{text}");
    let made: Vec<_> = std::fs::read_dir(t.path().join("automations"))
        .expect("dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(made.iter().all(|n| !n.starts_with("first-")), "no starter was written for a tool that failed: {made:?}");
    assert!(std::fs::read_to_string(t.path().join("hangar.yaml")).expect("settings").contains("gh_binary: /no/gh"), "settings untouched");
}
