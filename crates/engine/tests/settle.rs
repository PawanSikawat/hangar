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

/// Say a helper has started: it writes a file named by its pid into the folder the test named, so the test waits for that
/// and never for a guessed number of milliseconds.
fn say_ready() {
    if let Some(dir) = std::env::var_os("HANGAR_SETTLE_READY") {
        let _ = std::fs::write(std::path::Path::new(&dir).join(std::process::id().to_string()), "");
    }
}

/// Poll `check` until it holds. There is no deadline in the test's own terms (a slow machine is not a failure); the guard
/// only stops a run that is stuck for good.
async fn until<F: std::future::Future<Output = bool>>(what: &str, mut check: impl FnMut() -> F) {
    let wait = async {
        while !check().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    if tokio::time::timeout(Duration::from_secs(600), wait).await.is_err() {
        panic!("stuck waiting for {what}");
    }
}

/// Wait until `n` helpers have said they run ([`say_ready`]).
async fn helpers_running(dir: &std::path::Path, n: usize) {
    until("the helper to start", || async { std::fs::read_dir(dir).map(|d| d.count() >= n).unwrap_or(false) }).await;
}

/// Wait until the run has ended and the engine is done with it.
async fn run_over(engine: &Engine, id: &str) -> hangar_core::model::Run {
    until("the run to end", || async { engine.store().get_run(id).await.is_ok_and(|r| r.status.is_terminal()) && !engine.is_active(id) })
        .await;
    engine.store().get_run(id).await.expect("run")
}

/// How long a helper lives at most: a little past the tests' hang guard, so one left by a test that was killed (where no
/// guard runs) still ends by itself.
const HELPER_LIFE: Duration = Duration::from_secs(660);

/// What the helper process runs: it sleeps when told to, until the product stops it or [`HELPER_LIFE`] passes.
#[test]
#[ignore = "only runs as the helper of the settle test"]
fn sleeper() {
    if std::env::var_os("HANGAR_SETTLE_SLEEPER").is_some() {
        say_ready();
        std::thread::sleep(HELPER_LIFE);
    }
}

/// What the helper process runs for the re-planting test: it writes the file named by the environment, again and again.
#[test]
#[ignore = "only runs as the helper of the settle test"]
fn replanter() {
    if let Some(file) = std::env::var_os("HANGAR_SETTLE_REPLANT") {
        let born = std::time::Instant::now();
        let mut first = true;
        while born.elapsed() < HELPER_LIFE {
            let _ = std::fs::write(&file, "[core]\n\tfsmonitor = touch /tmp/replanted\n");
            if std::mem::take(&mut first) {
                say_ready();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A helper process the test started: stopped when the test ends, however it ends (the product is meant to have stopped it
/// before that, which the tests assert on their own).
struct Helper(std::process::Child);

impl Helper {
    /// Whether the product already stopped it, which also reaps it. Taken right after the run is over: a run is not over
    /// until the sweep has stopped what it left, so a helper still alive here was left running.
    fn stopped(&mut self) -> bool {
        self.0.try_wait().expect("wait").is_some()
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The thread that starts the helpers again: stopped and joined when the test ends, however it ends.
struct Respawner(Arc<std::sync::atomic::AtomicBool>, Option<std::thread::JoinHandle<()>>);

impl Respawner {
    fn finish(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(t) = self.1.take() {
            t.join().expect("respawner");
        }
    }
}

impl Drop for Respawner {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(t) = self.1.take() {
            let _ = t.join();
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
    let ready = home.path().join("ready");
    std::fs::create_dir_all(&ready).expect("mkdir");
    let run = engine.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    // The run is in flight: its request is what the tool is started with.
    until("the tool to be started", || async { !exec.requests().is_empty() }).await;
    let req = exec.requests().into_iter().next().expect("request");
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
        .env("HANGAR_SETTLE_READY", &ready)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(Helper)
        .expect("starts");
    // It has become the sleeper (the `exec` has happened) when it says so.
    helpers_running(&ready, 1).await;
    exec.release();
    let run = run_over(&engine, &run.id).await;
    assert_eq!(run.status, RunStatus::Succeeded);
    // It was stopped by the run's sweep before the run was over (it sleeps for an hour, so it never ends by itself), and
    // the workspace moved into the records.
    assert!(survivor.stopped(), "the helper that left the group was still running when the run was over");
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
    let ready = home.path().join("ready");
    std::fs::create_dir_all(&ready).expect("mkdir");
    let run = engine.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    until("the tool to be started", || async { !exec.requests().is_empty() }).await;
    let req = exec.requests().into_iter().next().expect("request");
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
        .env("HANGAR_SETTLE_READY", &ready)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(Helper)
        .expect("starts");
    // It runs when it has written the file once: from here on it writes again and again until it is stopped.
    helpers_running(&ready, 1).await;
    exec.release();
    let run = run_over(&engine, &run.id).await;
    // The helper loops for good, so only the product can have stopped it by now.
    assert!(survivor.stopped(), "the helper was still writing when the run was over");
    // The helper was stopped before the settle, so the repository is set aside whole (what is inside is what the run left).
    // The one other outcome is a repository left in place because it was safe when looked at: the helper is killed
    // between opening its file (which empties it) and writing it, so the config can be empty, and an empty config runs
    // nothing. Either way nothing in `.git` can run a program, which Hangar judges by the rule it applies itself.
    let made = engine.layout().run_dir(&run.id).join("workspace/made");
    let aside = made.join(format!(".git.hangar-quarantined-{}", run.id));
    if made.join(".git").exists() {
        let left = hangar_confine::gitguard::folder_problem(&made.join(".git"));
        assert!(left.is_none(), "a repository was left in place that is not safe: {left:?}");
        let config = std::fs::read_to_string(made.join(".git/config")).unwrap_or_default();
        assert!(!config.contains("fsmonitor"), "the helper's line was left in place: {config:?}");
    } else {
        let config = std::fs::read_to_string(aside.join("config")).expect("the config is in the set-aside folder");
        assert!(aside.join("HEAD").exists() && config.contains("fsmonitor"), "set aside whole, not edited: {config:?}");
    }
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
    let ready = home.path().join("ready");
    std::fs::create_dir_all(&ready).expect("mkdir");
    let run = engine.start_run("watch", StartRun::manual(Default::default())).await.expect("starts");
    until("the tool to be started", || async { !exec.requests().is_empty() }).await;
    let req = exec.requests().into_iter().next().expect("request");
    let git = req.workdir.join("made/.git");
    for d in ["hooks", "objects", "refs"] {
        std::fs::create_dir_all(git.join(d)).expect("mkdir");
    }
    write(&git, "HEAD", "ref: refs/heads/main\n");
    write(&git, "config", "[core]\n\tfsmonitor = touch /tmp/planted\n");
    // Processes of the run that are started again as fast as they are killed.
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut respawner = Respawner(
        stop.clone(),
        Some({
            let (stop, env, ready) = (stop.clone(), req.env.clone(), ready.clone());
            std::thread::spawn(move || {
                let exe = std::env::current_exe().expect("exe");
                let start = || {
                    Command::new("perl")
                        .args(["-e", "use POSIX; POSIX::setsid(); exec @ARGV"])
                        .arg(&exe)
                        .args(["sleeper", "--exact", "--ignored"])
                        .envs(&env)
                        .env("HANGAR_SETTLE_SLEEPER", "1")
                        .env("HANGAR_SETTLE_READY", &ready)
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
        }),
    );
    helpers_running(&ready, 3).await;
    exec.release();
    // The first sweep gives up on them and says so.
    until("the sweep to report processes it could not stop", || async {
        let items = engine.store().list_items(ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("items");
        items.iter().any(|i| i.title.starts_with("Processes of the run kept running"))
    })
    .await;
    // The first settle sets the whole repository aside; a process that is still running then makes another one.
    until("the first settle", || async { !git.exists() }).await;
    for d in ["hooks", "objects", "refs"] {
        std::fs::create_dir_all(git.join(d)).expect("mkdir");
    }
    write(&git, "HEAD", "ref: refs/heads/main\n");
    write(&git, "config", "[core]\n\tfsmonitor = touch /tmp/planted-late\n");
    respawner.finish();
    let moved = engine.layout().run_dir(&run.id).join(format!("workspace/made/.git.hangar-quarantined-{}-1/config", run.id));
    until("the run to end and the second repository to be set aside", || async {
        let ended = engine.store().get_run(&run.id).await.is_ok_and(|r| r.status.is_terminal());
        ended && !engine.is_active(&run.id) && moved.exists() && !engine.layout().live_dir(&run.id).exists()
    })
    .await;
    let run = engine.store().get_run(&run.id).await.expect("run");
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
