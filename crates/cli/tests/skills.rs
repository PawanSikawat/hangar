//! `hangar skills install`: the authoring skills land where every AI tool loads them.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

#[test]
fn skills_are_installed_for_every_ai_tool_or_into_one_folder() {
    let t = tempfile::tempdir().expect("tempdir");
    let out = Command::new(BIN).args(["skills", "install"]).env("HOME", t.path()).output().expect("runs");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}{}", String::from_utf8_lossy(&out.stderr));
    for (dir, tools) in [(".agents/skills", "Codex and Antigravity"), (".claude/skills", "Claude Code")] {
        assert!(t.path().join(dir).join("hangar-design/SKILL.md").is_file(), "{dir}");
        assert!(said.contains(&format!("For {tools}, in {}", t.path().join(dir).display())), "{said}");
    }
    // Run again after an edit: the edit is kept.
    std::fs::write(t.path().join(".agents/skills/hangar-design/SKILL.md"), "mine").expect("edit");
    let again = Command::new(BIN).args(["skills", "install"]).env("HOME", t.path()).output().expect("runs");
    assert!(String::from_utf8_lossy(&again.stdout).contains("kept hangar-design"), "{}", String::from_utf8_lossy(&again.stdout));

    let one = t.path().join("project/.agents/skills");
    let out = Command::new(BIN).args(["skills", "install", "--to"]).arg(&one).env("HOME", t.path()).output().expect("runs");
    assert!(out.status.success() && one.join("hangar-skill/SKILL.md").is_file(), "{}", String::from_utf8_lossy(&out.stdout));
    let list = Command::new(BIN).args(["skills", "list"]).output().expect("runs");
    assert!(String::from_utf8_lossy(&list.stdout).contains("hangar-design"));
}
