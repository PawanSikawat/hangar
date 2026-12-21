//! `hangar friction export` (#41): the log as a CSV or JSON file on this machine, and nothing else.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn hangar(home: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(BIN).arg("--home").arg(home).args(args).output().expect("runs");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn hangar_friction_export_writes_a_new_local_file_in_the_chosen_format() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));

    // A format is required, and only one.
    let (ok, out) = hangar(&home, &["friction", "export"]);
    assert!(!ok && out.contains("--csv"), "{out}");
    let (ok, _) = hangar(&home, &["friction", "export", "--csv", "--json"]);
    assert!(!ok);

    // Default: a new file under exports/ in the home.
    let (ok, out) = hangar(&home, &["friction", "export", "--csv"]);
    assert!(ok && out.contains("Exported 0 events to ") && out.contains("exports/friction-"), "{out}");
    let path = out.trim().rsplit(" to ").next().expect("path").to_string();
    let csv = std::fs::read_to_string(&path).expect("file");
    assert_eq!(csv.trim(), "session,kind,element,entity,automation,action,how,bucket,count,duration_ms,flag,mono_ms,at");

    // --out names the file; an existing file is never replaced.
    let out_file = t.path().join("mine.json");
    let (ok, out) = hangar(&home, &["friction", "export", "--json", "--out", out_file.to_str().expect("utf8")]);
    assert!(ok && out.contains("mine.json"), "{out}");
    assert_eq!(std::fs::read_to_string(&out_file).expect("file").trim(), "[]");
    let (ok, out) = hangar(&home, &["friction", "export", "--json", "--out", out_file.to_str().expect("utf8")]);
    assert!(!ok && out.contains("mine.json"), "{out}");
}
