//! A start that cannot bind its port starts nothing (#88 A08-F005), and `hangar eval` watches the disk like `serve` and
//! `run` do (#88 T10-F011). Always on a scratch home.

use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn home_with(settings: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), settings).expect("settings");
    (t, home)
}

/// A refused address changes nothing: no scheduler tick has looked at a schedule, and no run left running by the last
/// shutdown was recovered, when the bind fails.
#[test]
fn serve_binds_before_it_starts_the_scheduler() {
    let (_t, home) = home_with("notifications: false\ndescribe: off\n");
    std::fs::write(
        home.join("automations/example-script/automation.yaml"),
        std::fs::read_to_string(home.join("automations/example-script/automation.yaml"))
            .expect("read")
            .replace("trigger: { type: manual }", "trigger: { type: schedule, cron: \"* * * * *\" }"),
    )
    .expect("schedule");
    // Due at once: the first tick would start a run.
    let rt = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
    let store = hangar_store::Store::open(&home.join("state/hangar.db")).expect("store");
    rt.block_on(store.set_last_fired("example-script", chrono::Utc::now() - chrono::Duration::hours(1))).expect("seed");
    // A run the last shutdown left running: recovery would mark it failed.
    let left: hangar_core::model::Run = serde_json::from_value(serde_json::json!({
        "id": "left-running", "automation_id": "example-script", "case_id": null, "trigger": "manual", "title": "t",
        "status": "running", "closure": "open", "summary": null, "error": null, "inputs": {}, "event": null, "findings": [],
        "cost_usd": null, "agent": null, "model": null, "tokens": null, "steps": [], "deadline": null, "context": {},
        "kind": "real", "eval": null, "stop": null, "created_at": chrono::Utc::now(), "started_at": chrono::Utc::now(),
        "finished_at": null
    }))
    .expect("run");
    rt.block_on(store.save_run(left)).expect("seed run");
    drop(store);
    let taken = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = taken.local_addr().expect("addr");
    let out = Command::new(BIN)
        .arg("--home")
        .arg(&home)
        .args(["serve", "--listen", &addr.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .expect("serve");
    assert!(!out.status.success(), "a port in use stops serve");
    let store = hangar_store::Store::open(&home.join("state/hangar.db")).expect("store");
    let fired = rt.block_on(store.trigger_state("example-script")).expect("state").last_fired_at.expect("seeded");
    assert!(fired < chrono::Utc::now() - chrono::Duration::minutes(30), "the scheduler's first tick ran before the bind failed");
    let left = rt.block_on(store.get_run("left-running")).expect("run");
    assert_eq!(left.status, hangar_core::enums::RunStatus::Running, "recovery ran before the bind failed");
}

fn too_full_home() -> (tempfile::TempDir, std::path::PathBuf) {
    // No disk has this much free: every run waits.
    let (t, home) = home_with("notifications: false\nmin_free_disk_gb: 100000000\n");
    let evals = home.join("automations/example-script/evals");
    std::fs::create_dir_all(&evals).expect("evals");
    std::fs::write(evals.join("one.yaml"), "inputs: { topic: hangar }\nexpect: { summary: { includes: [in order] } }\n").expect("eval");
    (t, home)
}

#[test]
fn hangar_eval_waits_on_a_nearly_full_disk() {
    let (_t, home) = too_full_home();
    let out = Command::new(BIN).arg("--home").arg(&home).args(["eval", "example-script"]).output().expect("eval");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success() && text.contains("free on the disk"), "{text}");
}
