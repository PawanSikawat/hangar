//! `hangar check --json` (#54): the same result as the text output, as one JSON
//! object for editors, scripts and CI, with the same exit code.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn hangar(home: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(BIN).arg("--home").arg(home).args(args).output().expect("runs");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// A home with the starter definitions, and the tempdir that holds it.
fn home() -> (tempfile::TempDir, std::path::PathBuf) {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    (t, home)
}

#[test]
fn check_json_prints_the_counts_problems_and_health_of_a_home() {
    let (_t, home) = home();
    let (_, out) = hangar(&home, &["check", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).expect("one JSON object");
    for key in ["automations", "skills", "guidelines", "knowledge_packs", "connectors", "actions"] {
        assert!(v["counts"][key].is_u64(), "counts.{key} is a number: {v}");
    }
    assert!(v["problems"].as_array().expect("problems").is_empty(), "{v}");
    assert!(!v["health"].as_array().expect("health").is_empty(), "{v}");
    for report in v["health"].as_array().expect("health") {
        assert!(report["status"].is_string(), "each report has its status: {report}");
        for check in report["checks"].as_array().expect("checks") {
            assert!(check["label"].is_string() && check["status"].is_string(), "each check has its label and status: {check}");
        }
    }

    // Without --json the text output is unchanged.
    let (_, text) = hangar(&home, &["check"]);
    assert!(text.contains("Hangar home: ") && text.contains("automation(s)"), "{text}");
}

#[test]
fn check_json_shows_a_broken_definition_as_a_problem() {
    let (_t, home) = home();
    let file = home.join("automations").join("example-script").join("automation.yaml");
    std::fs::write(&file, "name: [unclosed\n").expect("write");
    let (ok, out) = hangar(&home, &["check", "--json"]);
    assert!(!ok, "a problem exits 1: {out}");
    let v: serde_json::Value = serde_json::from_str(&out).expect("one JSON object");
    let problems = v["problems"].as_array().expect("problems");
    let broken = problems
        .iter()
        .find(|p| p["file"].as_str().is_some_and(|f| f.contains("example-script")))
        .unwrap_or_else(|| panic!("the broken file is listed: {v}"));
    assert!(broken["message"].as_str().is_some_and(|m| !m.is_empty()), "{broken}");
}

#[test]
fn check_json_and_fix_are_refused_together() {
    let (_t, home) = home();
    let (ok, out) = hangar(&home, &["check", "--fix", "--json"]);
    assert!(!ok && out.contains("cannot be used with"), "{out}");
}
