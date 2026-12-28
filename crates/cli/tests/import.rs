//! `hangar import` (#89): a dry run by default outside a terminal, and only the keys given are written.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn hangar(home: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(BIN).arg("--home").arg(home).args(args).stdin(std::process::Stdio::null()).output().expect("runs");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn home(t: &std::path::Path, name: &str) -> std::path::PathBuf {
    let home = t.join(name);
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    home
}

fn keys(out: &str) -> Vec<String> {
    out.lines().filter_map(|l| l.split("(key ").nth(1)).filter_map(|s| s.split(')').next()).map(String::from).collect()
}

#[test]
fn outside_a_terminal_import_is_a_dry_run_and_writes_only_the_keys_given() {
    let t = tempfile::tempdir().expect("tempdir");
    let a = home(t.path(), "a");
    let file = t.path().join("example.hangar.yaml");
    let (ok, out) = hangar(&a, &["export", "example-script", "--out", file.to_str().expect("utf8")]);
    assert!(ok, "{out}");
    let b = home(t.path(), "b");
    std::fs::remove_dir_all(b.join("automations/example-script")).expect("rm");
    let (ok, out) = hangar(&b, &["import", file.to_str().expect("utf8")]);
    assert!(ok && out.contains("Nothing was written") && out.contains("RUNS AS YOU"), "{out}");
    let all = keys(&out);
    assert!(!all.is_empty());
    assert!(!b.join("automations/example-script").exists(), "a dry run writes nothing");
    // A key that is not on the list is refused; the required program must be accepted for it to import.
    let (ok, out) = hangar(&b, &["import", file.to_str().expect("utf8"), "--accept", "host:0000000000000000"]);
    assert!(!ok && out.contains("not imported"), "{out}");
    // Only the required key: what else it asks for is left out of the file.
    let required: Vec<&str> = all.iter().filter(|k| k.starts_with("runs:")).map(String::as_str).collect();
    let mut args = vec!["import", file.to_str().expect("utf8"), "--as", "partial"];
    args.extend(required.iter().flat_map(|k| ["--accept", *k]));
    let (ok, out) = hangar(&b, &args);
    assert!(ok, "{out}");
    let written = std::fs::read_to_string(b.join("automations/partial/automation.yaml")).expect("file");
    assert!(written.len() > 10);
    assert!(!b.join("automations/partial").join("scripts").exists());
    let accept: Vec<&str> = all.iter().flat_map(|k| ["--accept", k.as_str()]).collect();
    let mut args = vec!["import", file.to_str().expect("utf8"), "--as", "copy"];
    args.extend(accept);
    let (ok, out) = hangar(&b, &args);
    assert!(ok && out.contains("Imported `copy` paused"), "{out}");
    assert!(b.join("automations/copy/automation.yaml").exists());
    // Importing it again under the same id is refused, and nothing is replaced.
    let (ok, out) = hangar(&b, &["import", file.to_str().expect("utf8"), "--as", "copy", "--accept", all[0].as_str()]);
    assert!(!ok && out.contains("already used"), "{out}");
    // Not a bundle, and a bad --pick.
    std::fs::write(t.path().join("x.yaml"), "name: x\n").expect("write");
    let (ok, out) = hangar(&b, &["import", t.path().join("x.yaml").to_str().expect("utf8")]);
    assert!(!ok && out.contains("not a Hangar bundle"), "{out}");
    let (ok, out) = hangar(&b, &["import", file.to_str().expect("utf8"), "--pick", "skill:x"]);
    assert!(!ok && out.contains("--pick"), "{out}");
}
