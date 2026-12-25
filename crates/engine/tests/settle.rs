//! Settling a finished run's workspace (#40 Z3-F01): whatever the run left running is stopped
//! first, and the run's id is on every process it starts so it can be found.

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::RunStatus;
use hangar_engine::Engine;
use hangar_engine::clock::Clock;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_store::{ItemFilter, Store};

/// Both tests start helpers that the sweep looks for by the same marks and a shared process table: one at a time.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What the helper process runs: it sleeps for a minute when told to.
#[test]
#[ignore = "only runs as the helper of the settle test"]
fn sleeper() {
    if std::env::var_os("HANGAR_SETTLE_SLEEPER").is_some() {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// What the helper process runs for the re-planting test: it writes the file named by the environment, again and again.
#[test]
#[ignore = "only runs as the helper of the settle test"]
fn replanter() {
    if let Some(file) = std::env::var_os("HANGAR_SETTLE_REPLANT") {
        for _ in 0..3000 {
            let _ = std::fs::write(&file, "[core]\n\tfsmonitor = touch /tmp/replanted\n");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn write(root: &std::path::Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

#[tokio::test]
async fn a_helper_that_left_the_run_is_stopped_before_the_workspace_is_settled() {
    let _one = ONE_AT_A_TIME.lock().await;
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

/// Audit #88 review gitguard-4: a helper that left the process group and keeps writing a repository's config is stopped
/// before the end-of-run settle, so the settled config is not written over again.
#[tokio::test]
async fn a_helper_that_keeps_planting_a_config_is_stopped_before_the_repository_is_settled() {
    let _one = ONE_AT_A_TIME.lock().await;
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
    let req = loop {
        if let Some(r) = exec.requests().into_iter().next() {
            break r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    // A repository the run made, shaped like one, with a config line that runs a program.
    let git = req.workdir.join("made/.git");
    for d in ["hooks", "objects", "refs"] {
        std::fs::create_dir_all(git.join(d)).expect("mkdir");
    }
    write(&git, "HEAD", "ref: refs/heads/main\n");
    write(&git, "config", "[core]\n\tfsmonitor = touch /tmp/planted\n");
    let exe = std::env::current_exe().expect("exe");
    let mut survivor = Command::new("perl")
        .args(["-e", "use POSIX; POSIX::setsid(); exec @ARGV"])
        .arg(exe)
        .args(["replanter", "--exact", "--ignored"])
        .envs(&req.env)
        .env("HANGAR_SETTLE_REPLANT", git.join("config"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("starts");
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
    let _ = survivor.kill();
    let _ = survivor.wait();
    // The whole repository was set aside by one rename: the helper's later writes have no `.git` to reach, and what is
    // inside the set-aside folder is exactly what the run left.
    let made = engine.layout().run_dir(&run.id).join("workspace/made");
    assert!(!made.join(".git").exists(), "the helper wrote after the settle: {run:?}");
    let aside = made.join(format!(".git.hangar-quarantined-{}", run.id));
    assert!(aside.join("HEAD").exists() && aside.join("config").exists(), "set aside whole, not edited: {run:?}");
}

/// Audit #88 review gitguard3-2: when a process of the run cannot be stopped (here one that is started again as fast as it
/// is killed), the repositories the run made are settled anyway but not trusted as final: the tripwire says so and holds
/// the automation, and once the process is gone they are settled again, so what it wrote after the first settle does not
/// stay.
#[tokio::test]
async fn git_folders_settled_while_a_process_could_not_be_stopped_are_settled_again_when_it_is_gone() {
    settled_again_when_the_process_is_gone(Clock::system()).await;
}

/// r7-6: the moment the processes were stopped is compared with the disk's own times (a folder's birth time), so an engine
/// on a manual clock, which is nowhere near the disk's, settles the same folders.
#[tokio::test]
async fn the_re_settle_does_not_depend_on_the_engines_clock() {
    settled_again_when_the_process_is_gone(Clock::manual_at(chrono::DateTime::UNIX_EPOCH + chrono::Duration::days(365 * 31))).await;
}

async fn settled_again_when_the_process_is_gone(clock: Clock) {
    let _one = ONE_AT_A_TIME.lock().await;
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(home.path(), "automations/watch/automation.yaml", "name: Watch\n");
    let exec = ScriptedExecutor::holding();
    let engine = Engine::builder(home.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .clock(clock)
        .build()
        .expect("engine");
    let run = engine.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    let req = loop {
        if let Some(r) = exec.requests().into_iter().next() {
            break r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let git = req.workdir.join("made/.git");
    for d in ["hooks", "objects", "refs"] {
        std::fs::create_dir_all(git.join(d)).expect("mkdir");
    }
    write(&git, "HEAD", "ref: refs/heads/main\n");
    write(&git, "config", "[core]\n\tfsmonitor = touch /tmp/planted\n");
    // Processes of the run that are started again as fast as they are killed.
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let respawner = {
        let (stop, env) = (stop.clone(), req.env.clone());
        std::thread::spawn(move || {
            let exe = std::env::current_exe().expect("exe");
            let start = || {
                Command::new("perl")
                    .args(["-e", "use POSIX; POSIX::setsid(); exec @ARGV"])
                    .arg(&exe)
                    .args(["sleeper", "--exact", "--ignored"])
                    .envs(&env)
                    .env("HANGAR_SETTLE_SLEEPER", "1")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .expect("starts")
            };
            let mut kids: Vec<_> = (0..3).map(|_| start()).collect();
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                for k in &mut kids {
                    if k.try_wait().expect("wait").is_some() {
                        *k = start();
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            for k in &mut kids {
                let _ = k.kill();
                let _ = k.wait();
            }
        })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    exec.release();
    // The first sweep gives up on them and says so.
    let mut said = false;
    for _ in 0..1500 {
        let items = engine.store().list_items(ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("items");
        if items.iter().any(|i| i.title.starts_with("Processes of the run kept running")) {
            said = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(said, "the sweep did not report processes it could not stop");
    // The first settle sets the whole repository aside; a process that is still running then makes another one.
    for _ in 0..1500 {
        if !git.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!git.exists(), "settled the first time");
    for d in ["hooks", "objects", "refs"] {
        std::fs::create_dir_all(git.join(d)).expect("mkdir");
    }
    write(&git, "HEAD", "ref: refs/heads/main\n");
    write(&git, "config", "[core]\n\tfsmonitor = touch /tmp/planted-late\n");
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    respawner.join().expect("respawner");
    let mut run = engine.store().get_run(&run.id).await.expect("run");
    for _ in 0..1500 {
        run = engine.store().get_run(&run.id).await.expect("run");
        let moved = engine.layout().run_dir(&run.id).join("workspace/made/.git/config");
        if run.status.is_terminal() && !engine.is_active(&run.id) && moved.exists() && !engine.layout().live_dir(&run.id).exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let made = engine.layout().run_dir(&run.id).join("workspace/made");
    assert!(!made.join(".git").exists(), "settled again: {run:?}");
    let late = std::fs::read_to_string(made.join(format!(".git.hangar-quarantined-{}-1/config", run.id)))
        .expect("the second one is set aside too");
    assert!(late.contains("planted-late"), "set aside whole, not edited: {late}");
    assert!(made.join(format!(".git.hangar-quarantined-{}", run.id)).exists(), "the first one is still there, not set aside twice");
    assert!(!engine.layout().run_dir(&run.id).join("git-resettle.json").exists(), "the record is gone once it was done");
    let held = engine.store().trigger_state(&run.automation_id).await.expect("state").tripped_by;
    assert_eq!(held.as_deref(), Some(run.id.as_str()), "the automation is held");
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
    assert!(said.contains("not final"), "the tripwire says the settle was not final: {said}");
}

/// Audit #88 review settle4-3, settle4-4, whole6-3 and whole6-4: at startup a run whose first settle was not final (and
/// whose row is gone) is settled again. In its own workspace every new repository is the run's (a survivor may have made
/// one after the record was written); in a folder the owner shares, only what the record names, and a repository made
/// after the record is left alone and named in the audit row and in a tripwire. The record is built the way Hangar writes
/// it (a folder's identity is `(device, inode)`), so the test reads the re-settle, not an unreadable record.
#[tokio::test]
async fn at_startup_only_what_the_record_names_is_settled_and_a_run_that_is_gone_is_still_told() {
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    let engine = Engine::builder(home.path()).store(Store::in_memory().expect("store")).build().expect("engine");
    let live = engine.layout().live_dir("gone1");
    let grant = tempfile::tempdir().expect("grant");
    let repo = |at: &std::path::Path, config: &str| {
        for d in ["hooks", "objects", "refs"] {
            std::fs::create_dir_all(at.join(".git").join(d)).expect("mkdir");
        }
        write(&at.join(".git"), "HEAD", "ref: refs/heads/main\n");
        write(&at.join(".git"), "config", config);
    };
    repo(&live.join("made"), "[core]\n\tfsmonitor = touch /tmp/planted\n");
    repo(&live.join("survivor"), "[core]\n\tfsmonitor = touch /tmp/later\n");
    let grant_dir = hangar_core::paths::real(grant.path());
    repo(&grant_dir.join("owner"), "[core]\n\thooksPath = /my/hooks\n");
    let real = hangar_core::paths::real(&live);
    let id = |p: &std::path::Path| hangar_confine::gitguard::folder_identity(p).expect("identity");
    let record = serde_json::json!({
        "recorded_at_ms": 1,
        "look": [
            { "dir": real, "own": true, "was": [] },
            { "dir": grant_dir, "own": false, "was": [] },
        ],
        "known": [[real.join("made/.git"), id(&live.join("made/.git"))]],
        "moved": [],
    });
    write(&engine.layout().run_dir("gone1"), "git-resettle.json", &record.to_string());
    engine.recover().await.expect("recovers");
    let workspace = engine.layout().run_dir("gone1").join("workspace");
    assert!(!workspace.join("made/.git").exists(), "the run's repository is set aside");
    assert!(workspace.join("made/.git.hangar-quarantined-gone1/config").exists());
    assert!(!workspace.join("survivor/.git").exists(), "so is one a survivor made after the record: the workspace is the run's");
    assert!(
        std::fs::read_to_string(grant_dir.join("owner/.git/config")).expect("owner").contains("/my/hooks"),
        "a repository made after the record in a folder the owner shares is theirs"
    );
    assert!(!engine.layout().run_dir("gone1").join("git-resettle.json").exists(), "done: the record goes");
    let audit = engine
        .store()
        .list_audit(hangar_store::AuditFilter { subject: Some("run:gone1".into()), ..Default::default() })
        .await
        .expect("audit");
    let said: String = audit.iter().map(|a| format!("{} {}", a.action, a.detail)).collect::<Vec<_>>().join("\n");
    assert!(said.contains("run.git_resettled_unattributed") && said.contains("rename it back"), "{said}");
    assert!(said.contains("left_alone_made_later") && said.contains("owner"), "{said}");
    assert!(said.contains("check it before running git there"), "the owner is told, not only the audit row: {said}");
}
