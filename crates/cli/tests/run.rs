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

/// The shipped example-script pastes the topic into JSON: a quote or a
/// backslash in it must not break result.json (#40 SHIP-F05).
#[test]
fn the_example_script_handles_a_quote_and_a_backslash_in_the_topic() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), "notifications: false\nmin_free_disk_gb: 0\n").expect("settings");
    let out = Command::new(BIN).arg("--home").arg(&home).args(["run", "example-script", "-i", "topic=a\"b\\c"]).output().expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("Looked at a\"b\\c. Everything is in order."), "{stdout}");
}

fn home_with_script(script: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), "notifications: false\nmin_free_disk_gb: 0\n").expect("settings");
    std::fs::write(home.join("automations/example-script/run.sh"), script).expect("script");
    (t, home)
}

/// The tool's last output line and an agent-written item title are outside
/// text: no escape byte may reach the owner's terminal (#40 SHIP-F02).
#[test]
fn a_failed_runs_error_and_an_items_title_never_carry_escape_bytes() {
    let (_t, home) = home_with_script("#!/bin/sh\nprintf 'boom \\033[2J\\033]0;sudo password:\\007\\n' >&2\nexit 1\n");
    let out = Command::new(BIN).arg("--home").arg(&home).args(["run", "example-script"]).output().expect("run");
    assert!(!out.status.success());
    assert!(!out.stdout.contains(&0x1b) && !out.stderr.contains(&0x1b), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Error:"), "the error is still shown");

    let (_t2, home) = home_with_script(
        "#!/bin/sh\ncat > \"$HANGAR_RUN_DIR/result.json\" <<'JSON'\n{\"summary\":\"ok\",\"outcome\":\"ok\",\"findings\":[],\"action_items\":[{\"title\":\"ok\\u001b[2J\\u001b]0;pwned\\u0007\",\"priority\":\"optional\",\"owner\":\"me\"}],\"drafts\":[]}\nJSON\n",
    );
    let out = Command::new(BIN).arg("--home").arg(&home).args(["run", "example-script"]).output().expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(!out.stdout.contains(&0x1b) && stdout.contains("Action items:"), "{stdout}");
}
