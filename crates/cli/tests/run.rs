//! `hangar run` in the foreground: the result is printed, outside text made
//! safe for the terminal (#8).

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

#[test]
fn a_foreground_run_prints_its_status_and_summary() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    // A foreground run waits on a nearly full disk (#19): not this test's subject.
    std::fs::write(home.join("hangar.yaml"), "notifications: false\nmin_free_disk_gb: 0\n").expect("settings");
    let out = Command::new(BIN).arg("--home").arg(&home).args(["run", "example-script", "-i", "topic=hangar"]).output().expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("Status: succeeded") && stdout.contains("\nLooked at hangar. Everything is in order."), "{stdout}");
}
