//! One Hangar per home (#40 X1-F03): a second `hangar serve` on a home that is
//! being served stops before it recovers anything, so the first one's live
//! runs are left alone.

use std::process::{Command, Stdio};

use chrono::Utc;
use hangar_core::enums::{Closure, RunStatus, TriggerKind};
use hangar_core::model::{Run, new_id};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn serve(home: &std::path::Path, listen: &str) -> Command {
    let mut c = Command::new(BIN);
    c.arg("--home").arg(home).args(["serve", "--listen", listen]).stdout(Stdio::null()).stderr(Stdio::piped());
    c
}

fn live_run() -> Run {
    Run {
        id: new_id(),
        automation_id: "starter".into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: "live".into(),
        status: RunStatus::Running,
        closure: Closure::Open,
        summary: None,
        error: None,
        inputs: json!({}),
        event: None,
        findings: vec![],
        cost_usd: None,
        agent: None,
        model: None,
        tokens: None,
        steps: vec![],
        deadline: None,
        context: Default::default(),
        created_at: Utc::now(),
        started_at: Some(Utc::now()),
        finished_at: None,
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
    }
}

#[tokio::test]
async fn a_second_serve_on_the_same_home_does_not_touch_the_first_ones_runs() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    std::fs::write(home.join("hangar.yaml"), "notifications: false\ndescribe: off\n").expect("settings");

    let mut first = serve(&home, "127.0.0.1:0").spawn().expect("first serve");
    let up = (0..200).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        hangar_engine::authority::serving(&home).is_some()
    });
    assert!(up, "the first serve is up");

    // A run the first one is executing, as its database records it.
    let store = hangar_store::Store::open(&hangar_core::layout::Layout::new(&home).db()).expect("store");
    let run = live_run();
    store.save_run(run.clone()).await.expect("saved");
    std::fs::create_dir_all(home.join("live").join(&run.id)).expect("live folder");

    // Another port, so only the lock can stop it.
    // Bounded: a second serve that wrongly starts must fail the test, not hang it.
    let mut second = serve(&home, "127.0.0.1:0").spawn().expect("second serve");
    let ended = (0..200).find_map(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        second.try_wait().expect("wait")
    });
    if ended.is_none() {
        second.kill().expect("kill");
    }
    let second = second.wait_with_output().expect("output");
    let said = String::from_utf8_lossy(&second.stderr);
    assert!(ended.is_some_and(|s| !s.success()) && said.contains("already running"), "{said}");
    assert_eq!(store.get_run(&run.id).await.expect("run").status, RunStatus::Running, "the first one's run was not failed");
    assert!(home.join("live").join(&run.id).exists(), "its working folder was not moved away");
    assert!(first.try_wait().expect("wait").is_none(), "the first serve goes on");

    // Once the first one stops, the lock is free again.
    first.kill().expect("kill");
    first.wait().expect("wait");
    let mut again = serve(&home, "127.0.0.1:0").spawn().expect("serve again");
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(again.try_wait().expect("wait").is_none(), "a Hangar that was killed leaves no lock behind");
    again.kill().expect("kill");
    again.wait().expect("wait");
}

/// #40 Y4-F09: a start that is refused (a non-loopback address) is a no-op: it recovers nothing.
#[tokio::test]
async fn a_refused_address_changes_nothing_before_it_is_refused() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let init = Command::new(BIN).args(["init", "--home"]).arg(&home).output().expect("init");
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    let store = hangar_store::Store::open(&hangar_core::layout::Layout::new(&home).db()).expect("store");
    let run = live_run();
    store.save_run(run.clone()).await.expect("saved");
    std::fs::create_dir_all(home.join("live").join(&run.id)).expect("live folder");

    let out = serve(&home, "0.0.0.0:0").output().expect("runs");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && said.contains("loopback"), "{said}");
    assert_eq!(store.get_run(&run.id).await.expect("run").status, RunStatus::Running, "no run was recovered");
    assert!(home.join("live").join(&run.id).exists(), "no folder was moved");
}
