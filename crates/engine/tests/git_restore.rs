//! A repository that was already in a folder a run may write (#88 review, r7): a copy of its control files is kept before
//! the run and what the run changed in them is put back after it; a folder Hangar cannot read refuses the run.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::RunStatus;
use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_store::{ItemFilter, Store};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn engine(grant: &Path, exec: &ScriptedExecutor) -> (tempfile::TempDir, Engine) {
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(
        home.path(),
        "automations/watch/automation.yaml",
        &format!("name: Watch\ncapabilities:\n  paths: {{ '{}': write }}\n", grant.display()),
    );
    let e = Engine::builder(home.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .clock(hangar_engine::Clock::manual())
        .build()
        .expect("engine");
    (home, e)
}

fn repo(at: &Path, config: &str) -> std::path::PathBuf {
    let git = at.join(".git");
    for d in ["hooks", "objects", "refs"] {
        std::fs::create_dir_all(git.join(d)).expect("mkdir");
    }
    write(&git, "HEAD", "ref: refs/heads/main\n");
    write(&git, "config", config);
    git
}

/// r7-1, r7-2: the owner's repository with a hook and a filter of its own is not renamed and not judged: the run's change to
/// its config, a hook it added and a pointer it rewrote are put back, and the automation is held with a tripwire that says so.
#[tokio::test]
async fn what_a_run_changes_in_an_owners_repository_is_put_back_and_the_automation_is_held() {
    let grant = tempfile::tempdir().expect("grant");
    let grant_dir = hangar_core::paths::real(grant.path());
    let lfs = "[filter \"lfs\"]\n\tclean = git-lfs clean -- %f\n";
    let git = repo(&grant_dir.join("mine"), lfs);
    write(&git, "hooks/pre-push", "the owner's\n");
    let admin = git.join("worktrees/w");
    std::fs::create_dir_all(&admin).expect("mkdir");
    let pointer = grant_dir.join("wt/.git");
    let original = format!("gitdir: {}\n", admin.display());
    write(&grant_dir, "wt/.git", &original);
    let exec = ScriptedExecutor::holding();
    let (_home, engine) = engine(&grant_dir, &exec);
    let run = engine.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    tool_started(&exec, 1).await;
    // wiring8-2: before the tool started, the copy and the record of what to put back were already on the disk.
    let pending = engine.layout().run_dir(&run.id).join("git-resettle.json");
    assert!(pending.exists(), "the record is written before the tool starts");
    // What the run does to them while it runs.
    std::fs::write(git.join("config"), format!("{lfs}[core]\n\tfsmonitor = touch /tmp/x\n")).expect("w");
    write(&git, "hooks/post-checkout", "planted\n");
    std::fs::write(&pointer, "gitdir: /attacker\n").expect("w");
    exec.release();
    let run = finished(&engine, &run.id).await;
    assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), lfs);
    assert!(!pending.exists(), "the record is cleared once the restore succeeded");
    assert!(!git.join("hooks/post-checkout").exists() && git.is_dir(), "put back, not renamed");
    assert_eq!(std::fs::read_to_string(git.join("hooks/pre-push")).expect("c"), "the owner's\n");
    assert_eq!(std::fs::read_to_string(&pointer).expect("p"), original);
    let held = engine.store().trigger_state("watch").await.expect("state").tripped_by;
    assert_eq!(held.as_deref(), Some(run.id.as_str()), "the automation is held");
    let kept = engine.layout().run_dir(&run.id).join("git-quarantine");
    assert!(kept.exists(), "the run's version is kept in the run's folder, outside the grant");
    assert!(engine.layout().run_dir(&run.id).join("git-control").exists());
    let audit = engine
        .store()
        .list_audit(hangar_store::AuditFilter {
            subject: Some(format!("run:{}", run.id)),
            action_prefix: Some("run.".into()),
            ..Default::default()
        })
        .await
        .expect("audit");
    let said: String = audit.iter().map(|a| a.detail.to_string()).collect::<Vec<_>>().join("\n");
    assert!(said.contains("restored to what it was"), "{said}");
}

/// r7-5: a folder the owner could not read, inside a folder the run may write, refuses the run before it starts, and says what
/// to do; the tool is never started.
#[tokio::test]
async fn an_unreadable_folder_in_a_write_grant_refuses_the_run_before_it_starts() {
    let grant = tempfile::tempdir().expect("grant");
    let grant_dir = hangar_core::paths::real(grant.path());
    let locked = grant_dir.join("locked");
    std::fs::create_dir_all(locked.join("inside")).expect("mkdir");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    if std::fs::read_dir(&locked).is_ok() {
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        eprintln!(
            "SKIPPED (not passed): this test needs a folder this user cannot read, and folder permissions are not enforced for root; the refusal path is covered without permissions by `a_repository_another_run_must_put_back_refuses_the_run`"
        );
        return;
    }
    let exec = ScriptedExecutor::new();
    let (_home, engine) = engine(&grant_dir, &exec);
    let run = engine.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    let run = finished(&engine, &run.id).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    assert_eq!(run.status, RunStatus::Blocked, "{run:?}");
    let why = run.error.clone().unwrap_or_default();
    assert!(why.contains("locked") && why.contains("cannot read it") && !why.contains("Retry"), "{why}");
    assert!(exec.requests().is_empty(), "the tool was never started");
    let items = engine.store().list_items(ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("items");
    assert!(
        items.iter().any(|i| i.title.starts_with("Run blocked")
            && i.detail.contains("locked")
            && i.how
                .as_deref()
                .is_some_and(|h| h.contains("Make the folder readable") && h.contains("narrow the automation's write grant"))),
        "{items:#?}"
    );
    // Readable again, the same run starts.
    exec.push_json(serde_json::json!({ "summary": "s", "findings": [] }));
    let again = engine.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    let again = finished(&engine, &again.id).await;
    assert_eq!(again.status, RunStatus::Succeeded, "{again:?}");
}

/// Wait until `cond` holds without waiting on real time: it is looked at again each time the other tasks have had their
/// turn (what it waits for happens on those tasks and on the blocking pool). The turns are bounded by a number a healthy
/// run reaches long before, so a run that never gets there fails the test with `what` instead of hanging it.
async fn until_for<F: std::future::Future<Output = bool>>(what: &str, mut cond: impl FnMut() -> F) {
    for _ in 0..200_000_u32 {
        if cond().await {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("what the test waits for never happened: {what}");
}

async fn until<F: std::future::Future<Output = bool>>(cond: impl FnMut() -> F) {
    until_for("a condition of the test", cond).await;
}

/// Wait until `n` calls have reached the tool.
async fn tool_started(exec: &ScriptedExecutor, n: usize) {
    until(|| async { exec.requests().len() >= n }).await;
}

/// wait until `run` is terminal and no longer active.
async fn finished(engine: &Engine, id: &str) -> hangar_core::model::Run {
    until(|| async { engine.store().get_run(id).await.is_ok_and(|r| r.status.is_terminal()) && !engine.is_active(id) }).await;
    engine.store().get_run(id).await.expect("run")
}

/// Wait until `n` runs have said they wait for a repository.
async fn waiting_for_git(engine: &Engine, n: usize) {
    until(|| async {
        let audit = engine
            .store()
            .list_audit(hangar_store::AuditFilter { action_prefix: Some("run.waiting_git".into()), ..Default::default() })
            .await
            .expect("audit");
        audit.len() >= n
    })
    .await;
}

/// wiring9-5 (was wiring8-1, wiring8-5): a repository another RUNNING run holds a record for is never copied for another run,
/// and the second run waits for it (its tool is not started), instead of being blocked; once the first run is over (restore
/// done, record gone) the same run starts. A wait is bounded by the run's own time limit and ends with a refusal that says
/// so, and a cancel ends it.
#[tokio::test]
async fn a_run_waits_for_a_repository_another_running_run_holds_and_then_starts() {
    let grant = tempfile::tempdir().expect("grant");
    let grant_dir = hangar_core::paths::real(grant.path());
    let git = repo(&grant_dir.join("mine"), "[core]\n\tfilemode = true\n");
    let holding = ScriptedExecutor::holding();
    let (home, engine) = engine(&grant_dir, &holding);
    write(
        home.path(),
        "automations/other/automation.yaml",
        &format!("name: Other\ntimeout_secs: 30\ncapabilities:\n  paths: {{ '{}': write }}\n", grant_dir.display()),
    );
    write(
        home.path(),
        "automations/third/automation.yaml",
        &format!("name: Third\ncapabilities:\n  paths: {{ '{}': write }}\n", grant_dir.display()),
    );
    let _ = engine.reload();
    let first = engine.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    tool_started(&holding, 1).await;
    assert!(!holding.requests().is_empty(), "the first run's tool started: {:?}", engine.store().get_run(&first.id).await.expect("run"));
    // The first run arms the repository while it runs; the second must not copy that as the owner's.
    std::fs::write(git.join("config"), "[core]\n\tfsmonitor = touch /tmp/x\n").expect("w");
    let second = engine.start_run("other", StartRun::manual(Default::default())).await.expect("starts");
    waiting_for_git(&engine, 1).await;
    // It waits, queued like a run that waits for a slot: not blocked, no item, no tool started.
    let run = engine.store().get_run(&second.id).await.expect("run");
    assert_eq!(run.status, RunStatus::Queued, "{run:?}");
    let items = engine.store().list_items(ItemFilter { run_id: Some(second.id.clone()), ..Default::default() }).await.expect("items");
    assert!(items.is_empty(), "waiting is no failure: {items:#?}");
    assert_eq!(holding.requests().len(), 1, "the other tool was never started");
    assert!(engine.layout().run_dir(&first.id).join("git-resettle.json").exists(), "the first run's record is untouched");
    // The second's time limit passes while it waits: it ends with the reason and the remedy.
    // On the engine's manual clock: each step moves it on and waits for the run to end or to look again.
    engine.clock().until_timers(1).await;
    let second = loop {
        let looked = engine.clock().timers_started();
        engine.clock().advance(Duration::from_secs(5));
        until(|| async {
            engine.clock().timers_started() > looked || engine.store().get_run(&second.id).await.is_ok_and(|r| r.status.is_terminal())
        })
        .await;
        let run = engine.store().get_run(&second.id).await.expect("run");
        if run.status.is_terminal() {
            break run;
        }
    };
    assert_eq!(second.status, RunStatus::Blocked, "{second:?}");
    let why = second.error.clone().unwrap_or_default();
    assert!(why.contains("waited 0 minutes") && why.contains(&first.id), "{why}");
    let items = engine.store().list_items(ItemFilter { run_id: Some(second.id.clone()), ..Default::default() }).await.expect("items");
    assert!(items.iter().any(|i| i.how.as_deref().is_some_and(|r| r.contains("once run") && r.contains("has finished"))), "{items:#?}");
    // A run cancelled while it waits ends cancelled, and nothing of it started.
    let third = engine.start_run("third", StartRun::manual(Default::default())).await.expect("starts");
    waiting_for_git(&engine, 2).await;
    engine.cancel_run(&third.id).await.expect("cancel");
    let third = finished(&engine, &third.id).await;
    assert_eq!(third.status, RunStatus::Cancelled, "{third:?}");
    assert_eq!(holding.requests().len(), 1, "the other tools were never started");
    // The first run ends: its restore puts the owner's config back and clears the record, and a new run starts.
    holding.release();
    let first = finished(&engine, &first.id).await;
    assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfilemode = true\n", "{first:?}");
    assert!(!engine.layout().run_dir(&first.id).join("git-resettle.json").exists());
    holding.release();
    let again = engine.start_run("third", StartRun::manual(Default::default())).await.expect("starts");
    let again = finished(&engine, &again.id).await;
    assert_eq!(again.status, RunStatus::Succeeded, "{again:?}");
}

/// r10-2: a run that waits for another run's repository holds no run slot: with two slots, one held by the run that has the
/// repository, an automation that does not touch it still starts while the other waits, and the waiter takes its slot and
/// copies the repositories only once, after the wait.
#[tokio::test]
async fn a_run_waiting_for_a_repository_holds_no_run_slot() {
    let grant = tempfile::tempdir().expect("grant");
    let grant_dir = hangar_core::paths::real(grant.path());
    let elsewhere = tempfile::tempdir().expect("elsewhere");
    let elsewhere_dir = hangar_core::paths::real(elsewhere.path());
    let git = repo(&grant_dir.join("mine"), "[core]\n\tfilemode = true\n");
    let holding = ScriptedExecutor::holding();
    let (home, engine) = engine(&grant_dir, &holding);
    write(
        home.path(),
        "automations/other/automation.yaml",
        &format!("name: Other\ncapabilities:\n  paths: {{ '{}': write }}\n", grant_dir.display()),
    );
    write(
        home.path(),
        "automations/free/automation.yaml",
        &format!("name: Free\ncapabilities:\n  paths: {{ '{}': write }}\n", elsewhere_dir.display()),
    );
    let _ = engine.reload();
    let first = engine.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    tool_started(&holding, 1).await;
    std::fs::write(git.join("config"), "[core]\n\tfsmonitor = touch /tmp/x\n").expect("w");
    let second = engine.start_run("other", StartRun::manual(Default::default())).await.expect("starts");
    waiting_for_git(&engine, 1).await;
    // The waiter has not copied anything: no folder of its own yet, and no record.
    assert!(!engine.layout().run_dir(&second.id).join("git-resettle.json").exists());
    // The second slot is free for a run that does not use the repository.
    let free = engine.start_run("free", StartRun::manual(Default::default())).await.expect("starts");
    tool_started(&holding, 2).await;
    for _ in 0..3 {
        holding.release();
    }
    let free = finished(&engine, &free.id).await;
    assert_ne!(free.status, RunStatus::Blocked, "{free:?}");
    let first = finished(&engine, &first.id).await;
    assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfilemode = true\n", "{first:?}");
    // The holder is over: the next look of the waiter (on the clock) takes the copy once, and the run starts.
    let second = loop {
        engine.clock().advance(Duration::from_secs(5));
        until(|| async { engine.store().get_run(&second.id).await.is_ok_and(|r| r.status.is_terminal()) || holding.requests().len() >= 3 })
            .await;
        let run = finished(&engine, &second.id).await;
        if run.status.is_terminal() {
            break run;
        }
    };
    assert_ne!(second.status, RunStatus::Blocked, "{second:?}");
    assert_eq!(holding.requests().len(), 3, "its tool started once the repository was free");
}

/// wiring8-2: Hangar killed while a run is live: the record written before the tool started is applied by the next start,
/// before any new run, so the repository is not left armed and unreported.
#[tokio::test]
async fn a_repository_a_killed_run_changed_is_put_back_at_the_next_start() {
    let grant = tempfile::tempdir().expect("grant");
    let grant_dir = hangar_core::paths::real(grant.path());
    let git = repo(&grant_dir.join("mine"), "[core]\n\tfilemode = true\n");
    let exec = ScriptedExecutor::holding();
    let (home, engine) = engine(&grant_dir, &exec);
    let run = engine.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    tool_started(&exec, 1).await;
    assert!(!exec.requests().is_empty(), "the tool started");
    std::fs::write(git.join("config"), "[core]\n\tfsmonitor = touch /tmp/x\n").expect("w");
    write(&git, "hooks/post-checkout", "planted\n");
    // The next Hangar on the same home: the first one is gone (its run never ends in it).
    let next = Engine::builder(home.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    next.recover().await.expect("recover");
    assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfilemode = true\n");
    assert!(!git.join("hooks/post-checkout").exists());
    assert!(!next.layout().run_dir(&run.id).join("git-resettle.json").exists(), "done: the record goes");
    assert!(next.layout().run_dir(&run.id).join("git-quarantine").exists(), "the run's version is kept");
}
