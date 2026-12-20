//! Settling a finished run's workspace (#40 Z3-F01): whatever the run left running is stopped
//! first, and the run's id is on every process it starts so it can be found.

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::RunStatus;
use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_store::{ItemFilter, Store};

/// What the helper process runs: it sleeps for a minute when told to.
#[test]
#[ignore = "only runs as the helper of the settle test"]
fn sleeper() {
    if std::env::var_os("HANGAR_SETTLE_SLEEPER").is_some() {
        std::thread::sleep(Duration::from_secs(60));
    }
}

fn write(root: &std::path::Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

#[tokio::test]
async fn a_helper_that_left_the_run_is_stopped_before_the_workspace_is_settled() {
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(home.path(), "automations/watch/automation.yaml", "name: Watch\n");
    let exec = ScriptedExecutor::holding();
    let engine = Engine::builder(home.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    let run = engine.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    // The run is in flight: its request is what the tool is started with.
    let req = loop {
        if let Some(r) = exec.requests().into_iter().next() {
            break r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(req.env.get("HANGAR_RUN_ID"), Some(&run.id), "every process of the run carries its id");
    std::fs::write(req.workdir.join("note.txt"), "made by the run").expect("write");
    // A process of the run that left its process group and keeps running after the tool ends.
    let exe = std::env::current_exe().expect("exe");
    let mut survivor = Command::new("perl")
        .args(["-e", "use POSIX; POSIX::setsid(); exec @ARGV"])
        .arg(exe)
        .args(["sleeper", "--exact", "--ignored"])
        .envs(&req.env)
        .env("HANGAR_SETTLE_SLEEPER", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("starts");
    // Let it become the sleeper (the `exec` has happened).
    tokio::time::sleep(Duration::from_millis(500)).await;
    exec.release();
    let mut run = engine.store().get_run(&run.id).await.expect("run");
    for _ in 0..600 {
        run = engine.store().get_run(&run.id).await.expect("run");
        if run.status.is_terminal() && !engine.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(run.status, RunStatus::Succeeded);
    // It was stopped (not left to the test's own cleanup), and the workspace moved into the records.
    let mut stopped = false;
    for _ in 0..100 {
        if survivor.try_wait().expect("wait").is_some() {
            stopped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !stopped {
        survivor.kill().expect("cleanup");
    }
    assert!(stopped, "the helper that left the group was still running after the run settled");
    assert!(!req.workdir.exists(), "the workspace left live/");
    let moved = engine.layout().run_dir(&run.id).join("workspace/note.txt");
    assert_eq!(std::fs::read_to_string(moved).expect("moved into the run's records"), "made by the run");
    let items = engine.store().list_items(ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("items");
    assert!(items.iter().any(|i| i.title.starts_with("Processes of the run kept running")), "it says so: {items:#?}");
}
