//! `hangar eval` (#3): run an automation's evals, print each check, exit 1 on
//! a failure, and accept a set as the baseline.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn hangar(home: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(BIN).arg("--home").arg(home).args(args).output().expect("runs");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn hangar_eval_runs_judges_and_accepts() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), "notifications: false\n").expect("settings");
    let (ok, out) = hangar(&home, &["eval", "example-script", "--list"]);
    assert!(ok && out.contains("has no evals"), "{out}");
    let evals = home.join("automations/example-script/evals");
    std::fs::create_dir_all(&evals).expect("evals");
    std::fs::write(
        evals.join("in-order.yaml"),
        "description: It says all is well\ninputs: { topic: hangar }\nexpect: { summary: { includes: [in order] } }\n",
    )
    .expect("eval");
    std::fs::write(evals.join("strict.yaml"), "inputs: { topic: hangar }\nexpect: { summary: { includes: [\"/^nothing$/\"] } }\n")
        .expect("eval");
    std::fs::write(evals.join("broken.yaml"), "expect: { nope: 1 }\n").expect("eval");

    let (ok, out) = hangar(&home, &["eval", "example-script", "--list"]);
    assert!(ok && out.contains("in-order  It says all is well") && out.contains("problem: expect: unknown field `nope`"), "{out}");

    let (ok, out) = hangar(&home, &["eval", "example-script"]);
    assert!(!ok, "a failing eval exits 1: {out}");
    assert!(out.contains("Running 2 eval(s) of example-script: no cost cap"), "{out}");
    assert!(out.contains("✓ in-order  (2 of 2)") && out.contains("✗ strict  (1 of 2)"), "{out}");
    assert!(out.contains("✗ Summary has “/^nothing$/”: Looked at hangar."), "{out}");
    assert!(out.contains("✗ broken") && out.contains("the file does not load"), "{out}");
    assert!(out.contains("1 of 3 passed · done"), "{out}");

    let (ok, out) = hangar(&home, &["eval", "example-script", "--name", "in-order", "--accept"]);
    assert!(ok && out.contains("1 of 1 passed") && out.contains("now the baseline"), "{out}");
    let (ok, out) = hangar(&home, &["eval", "example-script", "--name", "nope"]);
    assert!(!ok && out.contains("`nope` is not an eval"), "{out}");
}

/// Ctrl+C on `hangar eval` stops the evals' runs and their tools, which are in their own process
/// groups and would otherwise live on (#40 Y4-F03).
#[test]
fn a_signal_stops_hangar_eval_and_its_tool() {
    use std::process::Stdio;
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), "notifications: false\nmin_free_disk_gb: 0\n").expect("settings");
    std::fs::write(home.join("automations/example-script/run.sh"), "#!/bin/sh\necho $$ > \"$HANGAR_RUN_DIR/tool.pid\"\nsleep 300\n")
        .expect("script");
    let evals = home.join("automations/example-script/evals");
    std::fs::create_dir_all(&evals).expect("evals");
    std::fs::write(evals.join("slow.yaml"), "inputs: { topic: hangar }\nexpect: { summary: { includes: [in order] } }\n").expect("eval");
    let eval = Command::new(BIN)
        .arg("--home")
        .arg(&home)
        .args(["eval", "example-script"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("eval");
    let pid = (0..300)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::fs::read_dir(home.join("runs")).ok()?.flatten().find_map(|r| std::fs::read_to_string(r.path().join("tool.pid")).ok())
        })
        .expect("the tool starts")
        .trim()
        .to_string();
    let alive = |pid: &str| Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    assert!(alive(&pid));
    // T10-F012: the tool is recorded, so a restart stops it if this process is killed instead of signalled.
    assert!(home.join("state/children").join(&pid).exists(), "the eval records the tool it started");
    let _ = Command::new("kill").args(["-INT", &eval.id().to_string()]).status();
    let out = eval.wait_with_output().expect("exits");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Stopping the evals"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(!alive(&pid), "the tool is stopped");
}
