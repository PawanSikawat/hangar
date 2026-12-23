//! `hangar check --fix` (#14 slice 16): each problem Hangar can fix by itself
//! shows its fix; `--fix` applies the plain ones and only shows those that
//! touch more than wording, unless `--yes`.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn hangar(home: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(BIN).arg("--home").arg(home).args(args).output().expect("runs");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn check_shows_fixes_and_check_fix_applies_the_plain_ones() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    let file = home.join("automations/example-script/automation.yaml");
    let text = std::fs::read_to_string(&file).expect("read");
    let broken: String = text
        .lines()
        .map(|l| if l.starts_with("description:") { "description: Note: a script\n".to_string() } else { format!("{l}\n") })
        .collect();
    std::fs::write(&file, &broken).expect("write");
    let access = home.join("automations/example-review/automation.yaml");
    let review = std::fs::read_to_string(&access).expect("read");
    std::fs::write(&access, review.replace("permissions:", "permisions:")).expect("write");

    let (ok, out) = hangar(&home, &["check"]);
    assert!(!ok, "problems fail the check: {out}");
    assert!(out.contains("fix: quote the value on line"), "{out}");
    assert!(out.contains("fix: rename `permisions` to `permissions`"), "{out}");

    let (_, out) = hangar(&home, &["check", "--fix"]);
    assert!(out.contains("✓ automations/example-script/automation.yaml: quote the value"), "{out}");
    assert!(out.contains("+ description: \"Note: a script\""), "{out}");
    assert!(out.contains("! automations/example-review/automation.yaml: not applied"), "{out}");
    assert!(std::fs::read_to_string(&access).expect("read").contains("permisions:"), "not applied without --yes");

    let (_, out) = hangar(&home, &["check", "--fix", "--yes"]);
    assert!(out.contains("✓ automations/example-review/automation.yaml: rename"), "{out}");
    let (_, out) = hangar(&home, &["check"]);
    assert!(!out.contains("Problems:"), "{out}");

    // A fix that leaves a problem says what is still wrong.
    std::fs::write(&file, broken.replace("description: Note: a script", "description: Note: a script\ntimeout_secs: soon")).expect("write");
    let (_, out) = hangar(&home, &["check", "--fix"]);
    assert!(out.contains("✓ automations/example-script/automation.yaml") && out.contains("still: timeout_secs"), "{out}");
}

/// A skill that does not load, linked by an automation that runs without it, brings its dormant front matter keys live
/// with the fix (#74): `check --fix` shows them and applies only with `--yes`, as for a change outside wording.
#[test]
fn check_fix_does_not_bring_a_skills_dormant_keys_live_without_the_owner_saying_so() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    let auto = home.join("automations/example-script/automation.yaml");
    let text = std::fs::read_to_string(&auto).expect("read");
    std::fs::write(&auto, format!("{text}skills: [triage]\n")).expect("link");
    let skill = home.join("skills/triage/SKILL.md");
    std::fs::create_dir_all(skill.parent().expect("dir")).expect("mkdir");
    let broken = "---\nname: Triage\ndescription: Sort: PRs\nallowed-tools: Bash\n---\nBody\n";
    std::fs::write(&skill, broken).expect("write");

    let (_, out) = hangar(&home, &["check", "--fix"]);
    assert!(
        out.contains("! skills/triage/SKILL.md: not applied, This file will load with allowed-tools: Bash in example-script's runs"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&skill).expect("read"), broken, "not applied without --yes");
    let (_, out) = hangar(&home, &["check", "--fix", "--yes"]);
    assert!(out.contains("✓ skills/triage/SKILL.md: quote the value"), "{out}");
}
