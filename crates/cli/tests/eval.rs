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
