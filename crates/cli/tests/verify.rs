//! `hangar verify`: the AI tools, what each enforces, and why one cannot run.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

#[test]
fn verify_lists_each_tool_with_its_problem_and_what_it_enforces() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(
        home.join("hangar.yaml"),
        "notifications: false\ndescribe: off\nagents:\n  claude: { binary: hangar-no-such-claude }\n  codex: { binary: hangar-no-such-codex }\n  antigravity: { binary: hangar-no-such-agy }\n",
    )
    .expect("settings");
    let out = Command::new(BIN).arg("--home").arg(&home).arg("verify").output().expect("verify");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}{}", String::from_utf8_lossy(&out.stderr));
    for name in ["Claude Code", "Codex", "Antigravity"] {
        assert!(said.contains(&format!("\n{name}")), "{name}: {said}");
    }
    assert!(said.contains("hangar-no-such-claude"), "the problem names the missing program: {said}");
    assert!(
        said.lines().any(|l| l.starts_with("  ✓ ") || l.starts_with("  – ") || l.starts_with("  ✗ ") || l.starts_with("  ! ")),
        "{said}"
    );
    assert!(said.contains("Run `hangar verify <tool>`"), "{said}");

    // A tool that is not installed is not probed.
    let one = Command::new(BIN).arg("--home").arg(&home).args(["verify", "claude"]).output().expect("verify claude");
    let err = String::from_utf8_lossy(&one.stderr);
    assert!(!one.status.success() && err.contains("not installed"), "{err}");
}
