//! `hangar export` (#89): an automation as one new local file.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn hangar(home: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(BIN).arg("--home").arg(home).args(args).output().expect("runs");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn home() -> (tempfile::TempDir, std::path::PathBuf) {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    (t, home)
}

#[test]
fn hangar_export_writes_a_bundle_that_reads_back_and_never_replaces_a_file() {
    let (t, home) = home();
    let (ok, out) = hangar(&home, &["export", "example-script"]);
    assert!(ok && out.contains("Exported example-script") && out.contains("exports/example-script-"), "{out}");
    let path = out.trim().rsplit(" to ").next().expect("path").to_string();
    let text = std::fs::read_to_string(&path).expect("file");
    assert!(text.contains("hangar_bundle: 1") && text.contains("automation: example-script"), "{text}");
    // --out names the file; an existing file is never replaced; an unknown automation is named.
    let mine = t.path().join("mine.hangar.yaml");
    let (ok, out) = hangar(&home, &["export", "example-script", "--out", mine.to_str().expect("utf8")]);
    assert!(ok && out.contains("mine.hangar.yaml"), "{out}");
    let (ok, out) = hangar(&home, &["export", "example-script", "--out", mine.to_str().expect("utf8")]);
    assert!(!ok && out.contains("mine.hangar.yaml"), "{out}");
    let (ok, out) = hangar(&home, &["export", "ghost"]);
    assert!(!ok && out.contains("ghost"), "{out}");
}

#[test]
fn hangar_export_stops_on_a_secret_and_on_an_unconfirmed_random_string() {
    let (_t, home) = home();
    let skill = home.join("automations/example-script/guidelines");
    std::fs::create_dir_all(&skill).expect("mkdir");
    std::fs::write(skill.join("keys.md"), "# Keys\n\nuse ghp_abcdefghijklmnopqrstuvwxyz0123456789\n").expect("write");
    let (ok, out) = hangar(&home, &["export", "example-script"]);
    assert!(!ok && out.contains("looks like a secret") && !out.contains("ghp_abcdefgh"), "{out}");
    std::fs::write(skill.join("keys.md"), "# Keys\n\nbaseline 9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d2e1f0a\n").expect("write");
    let (ok, out) = hangar(&home, &["export", "example-script"]);
    assert!(!ok && out.contains("--not-secret") && out.contains("(key "), "{out}");
    let key = out.split("(key ").nth(1).and_then(|s| s.split(')').next()).expect("key").to_string();
    assert!(!out.contains("9f8a7b6c5d4e"));
    let (ok, out) = hangar(&home, &["export", "example-script", "--not-secret", &key]);
    assert!(ok, "{out}");
}
