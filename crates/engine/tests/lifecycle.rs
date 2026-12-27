//! A run's lifecycle across processes and holds (audit #88 T06-F002, R01-F001): a run queued before its automation was
//! held does not start once it is, and a run whose process is gone is settled by the scheduler's tick, not only at start.

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::{Closure, RunStatus, TriggerKind};
use hangar_core::model::{Run, RunKind};
use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_store::{ItemFilter, Store};

fn write(root: &std::path::Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn engine(home: &std::path::Path, exec: &ScriptedExecutor) -> Engine {
    write(home, "hangar.yaml", "notifications: false\nclaude_binary: sh\nmax_concurrent_runs: 1\n");
    write(home, "automations/watch/automation.yaml", "name: Watch\n");
    Engine::builder(home)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine")
}

async fn until(e: &Engine, id: &str, done: impl Fn(&Run) -> bool) -> Run {
    for _ in 0..600 {
        let run = e.store().get_run(id).await.expect("run");
        if done(&run) && !e.is_active(id) {
            return run;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("run {id} did not get there");
}

/// R01-F001: a run queued behind another is refused when its turn comes if the automation was held meanwhile.
#[tokio::test]
async fn a_run_queued_before_the_hold_does_not_start_once_the_automation_is_held() {
    let home = tempfile::tempdir().expect("home");
    let exec = ScriptedExecutor::holding();
    let e = engine(home.path(), &exec);
    let a = e.start_run("watch", StartRun::manual(Default::default())).await.expect("a");
    while exec.requests().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let b = e.start_run("watch", StartRun::manual(Default::default())).await.expect("b queues");
    // The first run's after-run look held the automation while the second waited for the only slot.
    e.store().trip("watch", &a.id).await.expect("held");
    exec.release();
    until(&e, &a.id, |r| r.status.is_terminal()).await;
    let b = until(&e, &b.id, |r| r.status.is_terminal()).await;
    assert_eq!(b.status, RunStatus::Blocked, "{:?}", b.error);
    assert!(b.error.as_deref().is_some_and(|m| m.contains("held after possible prompt injection")), "{:?}", b.error);
    assert_eq!(exec.requests().len(), 1, "the tool was started once: not for the run that waited");
    let items = e.store().list_items(ItemFilter { run_id: Some(b.id.clone()), ..Default::default() }).await.expect("items");
    assert!(!items.is_empty(), "the owner is told");
    // The hold is the owner's to lift: a retry of the blocked run is not started automatically.
    assert!(e.start_run("watch", StartRun::manual(Default::default())).await.is_err(), "a new start is refused too");
}

/// R01-F001 sibling: a run that waited for the verification hold or a slot, started as an eval run or a retry, takes the same path.
#[tokio::test]
async fn a_retry_queued_before_the_hold_does_not_start_either() {
    let home = tempfile::tempdir().expect("home");
    let exec = ScriptedExecutor::holding();
    let e = engine(home.path(), &exec);
    let a = e.start_run("watch", StartRun::manual(Default::default())).await.expect("a");
    while exec.requests().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let req = StartRun { trigger: TriggerKind::Manual, retry_of: Some(a.id.clone()), ..StartRun::manual(Default::default()) };
    let b = e.start_run("watch", req).await.expect("queues");
    e.store().trip("watch", &a.id).await.expect("held");
    exec.release();
    let b = until(&e, &b.id, |r| r.status.is_terminal()).await;
    assert_eq!(b.status, RunStatus::Blocked);
    assert_eq!(exec.requests().len(), 1);
}

/// What the helper process runs: it sleeps for a minute when told to.
#[test]
#[ignore = "only runs as the helper of the lifecycle test"]
fn sleeper() {
    if std::env::var_os("HANGAR_LIFECYCLE_SLEEPER").is_some() {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// A program of ours marked as a process of the run (`ps` shows the environment of our own programs only).
fn left_running(run_id: &str) -> std::process::Child {
    Command::new(std::env::current_exe().expect("exe"))
        .args(["sleeper", "--exact", "--ignored"])
        .env("HANGAR_LIFECYCLE_SLEEPER", "1")
        .env("HANGAR_RUN_ID", run_id)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("helper")
}

/// A run row left `running` by a process that is gone: no task of this process owns it.
async fn orphan(e: &Engine, eval: Option<&str>) -> Run {
    let run = Run {
        id: hangar_core::model::new_id(),
        automation_id: "watch".into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: "Watch".into(),
        status: RunStatus::Running,
        closure: Closure::Open,
        summary: None,
        error: None,
        inputs: serde_json::json!({}),
        event: None,
        findings: vec![],
        cost_usd: None,
        agent: None,
        model: None,
        tokens: None,
        steps: vec![],
        deadline: None,
        context: Default::default(),
        kind: if eval.is_some() { RunKind::Eval } else { RunKind::Real },
        eval: eval.map(String::from),
        stop: None,
        created_at: chrono::Utc::now(),
        started_at: Some(chrono::Utc::now()),
        finished_at: None,
    };
    e.store().save_run(run.clone()).await.expect("saved");
    run
}

/// T06-F002: a tick settles a run whose foreground process died, and stops what it left running.
#[tokio::test]
async fn a_tick_fails_a_run_whose_process_is_gone_and_stops_what_it_left() {
    let home = tempfile::tempdir().expect("home");
    let exec = ScriptedExecutor::holding();
    let e = engine(home.path(), &exec);
    let run = orphan(&e, None).await;
    let live = e.layout().live_dir_in(0, &run.id);
    write(&live, "note.txt", "made by the run");
    let mut child = left_running(&run.id);
    tokio::time::sleep(Duration::from_millis(200)).await;
    e.tick().await;
    let after = e.store().get_run(&run.id).await.expect("run");
    assert_eq!(after.status, RunStatus::Failed, "{:?}", after.error);
    assert!(after.error.as_deref().is_some_and(|m| m.contains("stopped while this run was in progress")), "{:?}", after.error);
    assert!(!live.exists(), "its workspace left live/");
    assert!(e.layout().run_dir(&run.id).join("workspace/note.txt").exists(), "and is kept in the run's records");
    let mut gone = false;
    for _ in 0..100 {
        if child.try_wait().expect("wait").is_some() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !gone {
        let _ = child.kill();
    }
    assert!(gone, "what the run left running was stopped");
    let items = e.store().list_items(ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("items");
    assert!(
        items.iter().any(|i| i.title.to_lowercase().contains("interrupted") || i.title.to_lowercase().contains("investigate")),
        "{items:#?}"
    );
}

/// T06-F002: a foreground run that is alive (its lock is held) is never swept, and neither is a run of this process.
#[tokio::test]
async fn a_tick_leaves_a_run_a_foreground_process_is_working_on() {
    let home = tempfile::tempdir().expect("home");
    let exec = ScriptedExecutor::holding();
    let e = engine(home.path(), &exec);
    let run = orphan(&e, None).await;
    let working = hangar_engine::authority::hold_foreground(home.path()).await.expect("registers");
    assert_eq!(e.sweep_orphaned_runs().await, 0);
    assert_eq!(e.store().get_run(&run.id).await.expect("run").status, RunStatus::Running, "its process lives");
    drop(working);
    // Free once no process holds a copy of the lock: another test's child holds one for a moment between its fork and its
    // exec, and the sweep then waits for its next tick, as `serve`'s would. A positive wait, with a hang guard.
    let mut swept = 0;
    for _ in 0..60_000 {
        swept = e.sweep_orphaned_runs().await;
        if swept != 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(swept, 1, "gone once the lock is free");
    assert_eq!(e.sweep_orphaned_runs().await, 0, "and only once");
}

/// T06-F002: a run this process works on is not an orphan, however long it takes.
#[tokio::test]
async fn a_tick_leaves_a_run_of_its_own_process() {
    let home = tempfile::tempdir().expect("home");
    let exec = ScriptedExecutor::holding();
    let e = engine(home.path(), &exec);
    let run = e.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    while exec.requests().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(e.sweep_orphaned_runs().await, 0);
    exec.release();
    assert_eq!(until(&e, &run.id, |r| r.status.is_terminal()).await.status, RunStatus::Succeeded);
}

/// T06-F002 sibling: the eval set of a `hangar eval` that died is over, with its runs.
#[tokio::test]
async fn a_tick_ends_the_eval_set_of_a_dead_eval() {
    let home = tempfile::tempdir().expect("home");
    let exec = ScriptedExecutor::holding();
    let e = engine(home.path(), &exec);
    let set = hangar_core::eval::EvalSet {
        id: "set1".into(),
        automation_id: "watch".into(),
        status: hangar_core::eval::SetStatus::Running,
        actor: "me".into(),
        fingerprint: "f".into(),
        results: vec![],
        cost_usd: None,
        error: None,
        started_at: chrono::Utc::now(),
        finished_at: None,
        accepted_at: None,
        proposal: None,
        rule: None,
        candidate_model: None,
    };
    assert!(e.store().start_eval_set(set).await.expect("set"));
    let run = orphan(&e, Some("set1")).await;
    assert_eq!(e.sweep_orphaned_runs().await, 1);
    assert_eq!(e.store().get_eval_set("set1").await.expect("set").status, hangar_core::eval::SetStatus::Interrupted);
    assert_eq!(e.store().get_run(&run.id).await.expect("run").status, RunStatus::Failed);
}
