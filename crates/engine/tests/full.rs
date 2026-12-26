//! A disk that fills while runs are in progress (#18): what Hangar cannot
//! record fails the run loudly, and a finished run is saved once Hangar can
//! write again, never over a status settled meanwhile. Writes fail through
//! `Store::fail_writes`, with SQLite's own "database or disk is full".

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::*;
use hangar_core::model::Run;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Clock, Engine};
use hangar_store::{DraftFilter, ItemFilter, Store};
use serde_json::{Map, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
    notes: RecordingNotifier,
    /// The engine's clock, which only the test moves: a late save retries when the test says (#66).
    clock: Clock,
}

/// One run at a time; each call takes `delay`.
fn harness(delay: Option<Duration>) -> H {
    // The disk gate is on (as in `serve`) but inert until a test sets a threshold:
    // CI's runners have little free space.
    harness_with(delay, "min_free_disk_gb: 0\n")
}

/// One run at a time; each call answers only when the test calls `exec.release()`, so the test acts
/// while a run is in flight without racing a clock.
fn harness_holding() -> H {
    harness_on(ScriptedExecutor::holding(), "min_free_disk_gb: 0\n")
}

/// With more `hangar.yaml` settings.
fn harness_with(delay: Option<Duration>, settings: &str) -> H {
    let mut exec = ScriptedExecutor::new();
    exec.delay = delay;
    harness_on(exec, settings)
}

fn harness_on(exec: ScriptedExecutor, settings: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", &format!("notifications: false\nclaude_binary: sh\nmax_concurrent_runs: 1\n{settings}"));
    write(r, "automations/daily/automation.yaml", "name: Daily\ntrigger: { type: schedule, cron: '* * * * *' }\n");
    write(
        r,
        "actions.yaml",
        "reply:\n  name: Reply\n  type: manual\nlog:\n  name: Log\n  type: command\n  command: [sh, -c, 'cat >> \"$0\"; echo logged', '{target}']\n  stdin: body\n",
    );
    write(r, "automations/vote/automation.yaml", "name: Vote\npermissions: { default: approve, log: auto }\n");
    let notes = RecordingNotifier::default();
    let clock = Clock::manual();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(notes.clone()))
        .clock(clock.clone())
        .watch_disk(true)
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, exec, notes, clock }
}

/// Waits for a condition, polling every 10 ms, for up to a minute: a loaded CI runner is slow, never wrong.
async fn until(what: &str, mut ok: impl AsyncFnMut() -> bool) {
    for _ in 0..6000 {
        if ok().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

async fn stored(e: &Engine, id: &str) -> Run {
    e.store().get_run(id).await.expect("run")
}

#[tokio::test]
async fn a_result_hangar_cannot_record_fails_the_run_and_nothing_is_carried_out() {
    let h = harness(None);
    let log = h.home.path().join("sent.log");
    h.exec.push_json(json!({
        "summary": "Checked it.",
        "action_items": [{ "title": "Ask for a backport", "priority": "recommended", "owner": "me" }],
        "drafts": [
            { "action": "reply", "subject": "Re: [VOTE]", "body": "+1" },
            { "action": "log", "target": log.display().to_string(), "body": "auto-logged" }
        ]
    }));
    h.e.store().fail_writes(&["drafts", "action_items"], true).await.expect("full");
    let run = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the run to end", async || stored(&h.e, &run.id).await.status.is_terminal() && !h.e.is_active(&run.id)).await;
    let run = stored(&h.e, &run.id).await;
    assert_eq!(run.status, RunStatus::Failed, "never a silent success");
    let error = run.error.clone().unwrap_or_default();
    for part in ["1 action item (", "a draft for `reply` (", "a draft for `log` (", "database or disk is full", "Retry"] {
        assert!(error.contains(part), "{part}: {error}");
    }
    assert!(!log.exists(), "an `auto` draft that was not recorded is never carried out");
    assert!(
        h.notes.sent.lock().expect("sent").iter().any(|(t, b)| t == "Failed: Vote" && b.contains("could not record")),
        "{:?}",
        h.notes.sent.lock().expect("sent")
    );
    h.e.store().fail_writes(&["drafts", "action_items"], false).await.expect("room again");
    let drafts = h.e.store().list_drafts(DraftFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("drafts");
    assert!(drafts.is_empty());
}

#[tokio::test]
async fn when_part_of_a_result_is_not_recorded_nothing_is_sent_and_drafts_wait() {
    let h = harness(None);
    let log = h.home.path().join("sent.log");
    h.exec.push_json(json!({
        "summary": "The RC's signatures did not verify.",
        "outcome": "failed",
        "action_items": [{ "title": "Ask for a new RC", "priority": "required", "owner": "me" }],
        "drafts": [{ "action": "log", "target": log.display().to_string(), "body": "auto-logged" }]
    }));
    h.e.store().fail_writes(&["action_items"], true).await.expect("full");
    let run = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the run to end", async || stored(&h.e, &run.id).await.status.is_terminal() && !h.e.is_active(&run.id)).await;
    let run = stored(&h.e, &run.id).await;
    let error = run.error.clone().unwrap_or_default();
    assert_eq!(run.status, RunStatus::Failed);
    assert!(error.starts_with("The RC's signatures did not verify."), "the agent's own reason stays first: {error}");
    assert!(error.contains("1 action item (") && error.contains("wait for your approval"), "{error}");
    // The `auto` draft was recorded but not sent: it waits for the owner.
    let drafts = h.e.store().list_drafts(DraftFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("drafts");
    assert_eq!(drafts.iter().map(|d| (d.action.as_str(), d.status)).collect::<Vec<_>>(), [("log", DraftStatus::Pending)]);
    assert!(!log.exists(), "nothing went out on its own");
    assert!(h.notes.sent.lock().expect("sent").iter().any(|(t, _)| t == "Approval needed: Vote"));
}

#[tokio::test]
async fn runs_that_end_on_a_full_disk_are_saved_once_hangar_can_write_again() {
    let h = harness_holding();
    h.exec.push_json(json!({ "summary": "Checked it." }));
    // One slot: the first run holds it (its tool call waits for `release`), the second waits for it.
    let first = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the first run to be running", async || stored(&h.e, &first.id).await.status == RunStatus::Running).await;
    until("its tool to be called", async || h.exec.requests().len() == 1).await;
    let second = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("queued");
    h.e.store().fail_writes(&["runs", "action_items"], true).await.expect("full");
    // The disk is full before the first run ends, whatever the machine's speed: now it may end.
    h.exec.release();
    until("both runs to end", async || !h.e.is_active(&first.id) && !h.e.is_active(&second.id)).await;
    // Nothing could record their ends: the records still say what they said.
    assert_eq!(stored(&h.e, &first.id).await.status, RunStatus::Running);
    assert_eq!(stored(&h.e, &second.id).await.status, RunStatus::Queued);
    assert!(
        h.notes.sent.lock().expect("sent").iter().any(|(t, _)| t == "Hangar could not save its records"),
        "{:?}",
        h.notes.sent.lock().expect("sent")
    );
    // Still full at the first retry (one second after it first failed); then room again: each is
    // saved at the next retry (two seconds later), as it ended, and its end is audited.
    h.clock.until_timers(2).await;
    // Room is made only once both retries have tried, failed and gone back to sleep (two new timers): made
    // sooner, a retry meant to fail could find it and save early.
    let started = h.clock.timers_started();
    h.clock.advance(Duration::from_secs(1));
    tokio::time::timeout(Duration::from_secs(30), h.clock.until_started(started + 2)).await.expect("both retries failed and wait again");
    assert_eq!(stored(&h.e, &first.id).await.status, RunStatus::Running);
    h.e.store().fail_writes(&["runs", "action_items"], false).await.expect("room again");
    // The waits double: the second retry is two seconds after the first, not before.
    h.clock.advance(Duration::from_millis(1999));
    h.clock.settle_timers(2).await;
    assert_eq!(stored(&h.e, &first.id).await.status, RunStatus::Running, "not saved before its retry");
    h.clock.advance(Duration::from_millis(1));
    until("both runs to be saved", async || {
        stored(&h.e, &first.id).await.status.is_terminal() && stored(&h.e, &second.id).await.status.is_terminal()
    })
    .await;
    assert_eq!(stored(&h.e, &first.id).await.status, RunStatus::Succeeded);
    let second = stored(&h.e, &second.id).await;
    assert_eq!(second.status, RunStatus::Failed, "a run whose start could not be recorded did not run: {:?}", second.error);
    assert!(second.error.as_deref().is_some_and(|e| e.contains("could not record that this run started")), "{:?}", second.error);
    assert_eq!((second.started_at, h.exec.requests().len()), (None, 1), "only the first run called its tool");
    // Its failed-run alert is counted too (#73), like every other.
    let per_week = h.e.friction_view().await.expect("friction").summary.measures.into_iter().find(|m| m.key == "notify.failed_per_week");
    assert_eq!(per_week.and_then(|m| m.weekly.last().copied().flatten()), Some(1), "an unrecorded start's alert is counted");
    // Its required item, once Hangar could write (added after the late save and its audit).
    until("the failed run's item", async || {
        let items = h.e.store().list_items(ItemFilter { run_id: Some(second.id.clone()), ..Default::default() }).await.expect("items");
        items.iter().any(|i| i.title == "Investigate failed run: Vote")
    })
    .await;
    for id in [&first.id, &second.id] {
        let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
        let subject = format!("run:{id}");
        assert!(audit.iter().any(|a| a.subject == subject && a.action == "run.finished" && a.detail["saved_late"] == true), "{audit:?}");
    }
}

#[tokio::test]
async fn a_late_save_never_overwrites_a_status_settled_meanwhile() {
    let h = harness(Some(Duration::from_millis(200)));
    let run = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the run to be running", async || stored(&h.e, &run.id).await.status == RunStatus::Running).await;
    h.e.store().fail_writes(&["runs"], true).await.expect("full");
    until("the run to end", async || !h.e.is_active(&run.id)).await;
    // Settled meanwhile, as a restart's recovery would, before the first retry.
    h.e.store().fail_writes(&["runs"], false).await.expect("room again");
    let mut settled = stored(&h.e, &run.id).await;
    settled.status = RunStatus::Failed;
    settled.error = Some("Interrupted: Hangar stopped while this run was in progress.".into());
    h.e.store().save_run(settled.clone()).await.expect("settle");
    // The first retry (one second) and the second (two more) both find the run settled.
    h.clock.until_timers(1).await;
    h.clock.advance(Duration::from_secs(1));
    h.clock.settle_timers(1).await;
    h.clock.advance(Duration::from_secs(2));
    h.clock.settle_timers(1).await;
    assert_eq!(stored(&h.e, &run.id).await, settled, "the late save left the settled run alone");
}

#[tokio::test]
async fn a_workspace_that_could_not_be_moved_is_moved_once_hangar_can_write() {
    use std::os::unix::fs::PermissionsExt as _;
    /// Gives the folder its mode back however the test ends.
    struct Writable(std::path::PathBuf);
    impl Drop for Writable {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
        }
    }
    // Root writes into a read-only folder anyway: nothing to show there.
    if std::process::Command::new("id").arg("-u").output().is_ok_and(|o| o.stdout.starts_with(b"0\n")) {
        return;
    }
    let h = harness(Some(Duration::from_millis(300)));
    let run = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    // One run at a time: it works in the only slot (#40 CONF-F04).
    let (live, records) = (h.e.layout().live_dir_in(0, &run.id), h.home.path().join("runs").join(&run.id));
    // Working: its manifest and transcript are in its records, so only the end of the run meets the read-only folder.
    until("the run to be working", async || live.exists() && records.join("transcript.jsonl").exists()).await;
    let _restore = Writable(records.clone());
    let mode = |m: u32| std::fs::set_permissions(&records, std::fs::Permissions::from_mode(m)).expect("chmod");
    mode(0o500);
    until("the run to end", async || !h.e.is_active(&run.id)).await;
    assert_eq!(stored(&h.e, &run.id).await.status, RunStatus::Succeeded, "its status was recorded");
    assert!(live.exists() && !records.join("workspace").exists(), "its workspace could not move");
    assert!(h.notes.sent.lock().expect("sent").iter().any(|(t, _)| t == "Hangar could not save its records"));
    mode(0o700);
    // The workspace is moved at the next retry, one second after the move failed.
    h.clock.until_timers(1).await;
    h.clock.advance(Duration::from_secs(1));
    until("the workspace to move", async || !live.exists() && records.join("workspace").exists()).await;
}

#[tokio::test]
async fn a_nearly_full_disk_refuses_starts_fires_nothing_and_says_so_once() {
    // More than any test machine has: every disk is "nearly full" here (#19).
    let h = harness_with(None, "min_free_disk_gb: 100000000000\n");
    let err = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect_err("refused");
    assert!(matches!(&err, hangar_engine::EngineError::Conflict(m) if m.contains("runs wait until there is at least")), "{err:?}");
    h.e.tick().await;
    h.e.tick().await;
    assert!(h.e.store().trigger_state("daily").await.expect("state").last_fired_at.is_none(), "nothing fired");
    assert!(h.e.store().list_runs(Default::default()).await.expect("runs").is_empty(), "no blocked runs written either");
    let app = h.e.cached_health("app").expect("measured with the periodic check");
    let disk = app.checks.iter().find(|c| c.id == "disk").expect("disk");
    assert_eq!(disk.status, CheckStatus::Fail, "{disk:?}");
    h.e.check_disk().await;
    let sent = h.notes.sent.lock().expect("sent").clone();
    assert_eq!(sent.iter().filter(|(t, b)| t == "Disk space low" && b.contains("runs wait")).count(), 1, "once: {sent:?}");
}

/// Free GB on the disk holding `dir`, as `df` says.
fn free_gb(dir: &Path) -> f64 {
    let out = std::process::Command::new("df").arg("-Pk").arg(dir).output().expect("df");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let kb: f64 = text.lines().nth(1).and_then(|l| l.split_whitespace().nth(3)).and_then(|v| v.parse().ok()).expect("available");
    kb / 1024.0 / 1024.0
}

/// Set `min_free_disk_gb` and reload, as an edit of `hangar.yaml` would.
fn set_min(h: &H, gb: u64) {
    write(
        h.home.path(),
        "hangar.yaml",
        &format!("notifications: false\nclaude_binary: sh\nmax_concurrent_runs: 1\nmin_free_disk_gb: {gb}\n"),
    );
    assert!(h.e.reload_if_changed(), "reloaded");
}

#[tokio::test]
async fn the_owner_hears_when_the_disk_turns_low_and_again_when_runs_wait() {
    let h = harness(None);
    let low = |n: usize| {
        let sent = h.notes.sent.lock().expect("sent").clone();
        assert_eq!(sent.iter().filter(|(t, _)| t == "Disk space low").count(), n, "{sent:?}");
    };
    // Low but runs go on: told once, not again at the next check. With so
    // little free that whole gigabytes cannot put it between the floor and
    // the minimum (a nearly full runner), this story cannot be told.
    let free = free_gb(h.home.path());
    let min = (free * 2.0).ceil() as u64 + 1;
    if free <= hangar_engine::health::disk_floor_gb(min) {
        eprintln!("skipped: only {free:.2} GB free, too little for a warning-only state");
        return;
    }
    set_min(&h, min);
    h.e.check_disk().await;
    h.e.check_disk().await;
    low(1);
    let disk = |h: &H| h.e.cached_health("app").and_then(|r| r.checks.into_iter().find(|c| c.id == "disk")).expect("disk");
    assert_eq!(disk(&h).status, CheckStatus::Warn);
    // Worse the same day: runs wait, and the owner hears it.
    set_min(&h, 100_000_000_000);
    h.e.check_disk().await;
    low(2);
    assert!(h.e.cached_health("app").is_some_and(|r| r.status == CheckStatus::Fail), "the report's verdict follows its row");
    h.e.tick().await;
    // Room again, then low again: that is news.
    set_min(&h, 0);
    h.e.check_disk().await;
    assert_eq!(disk(&h).status, CheckStatus::Pass);
    h.e.tick().await;
    assert!(h.e.store().trigger_state("daily").await.expect("state").last_fired_at.is_some(), "the scheduler goes on");
    set_min(&h, 100_000_000_000);
    h.e.check_disk().await;
    low(3);
}

/// A queued run cancelled before a slot freed never starts, and its slot
/// goes to the next run.
#[tokio::test]
async fn a_run_cancelled_while_queued_never_starts() {
    let h = harness(Some(Duration::from_millis(300)));
    let first = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the first run to be running", async || stored(&h.e, &first.id).await.status == RunStatus::Running).await;
    let queued = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("queued");
    h.e.cancel_run(&queued.id).await.expect("cancelled");
    until("the queued run to end", async || !h.e.is_active(&queued.id)).await;
    let queued = stored(&h.e, &queued.id).await;
    assert_eq!((queued.status, queued.error.as_deref()), (RunStatus::Cancelled, Some("Cancelled before it started.")));
    until("the first run to end", async || !h.e.is_active(&first.id)).await;
    let third = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the third run to end", async || !h.e.is_active(&third.id)).await;
    assert_eq!(stored(&h.e, &third.id).await.status, RunStatus::Succeeded, "the only slot is free again");
    assert_eq!(h.exec.requests().len(), 2, "the cancelled run never ran");
}

#[tokio::test]
async fn a_run_queued_before_the_disk_filled_is_blocked_when_its_turn_comes() {
    let h = harness(Some(Duration::from_millis(300)));
    let first = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the first run to be running", async || stored(&h.e, &first.id).await.status == RunStatus::Running).await;
    let second = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("queued");
    set_min(&h, 100_000_000_000);
    until("both runs to end", async || !h.e.is_active(&first.id) && !h.e.is_active(&second.id)).await;
    assert_eq!(stored(&h.e, &first.id).await.status, RunStatus::Succeeded, "a run already going is #18's");
    let second = stored(&h.e, &second.id).await;
    assert_eq!(second.status, RunStatus::Blocked);
    assert!(second.error.as_deref().is_some_and(|e| e.contains("runs wait until there is at least")), "{:?}", second.error);
    assert_eq!(h.exec.requests().len(), 1);
    // #40 RUN-F04: loud, not a silently closed run: a required item says which
    // run was lost and how to fix it, the run stays open, and the owner is told.
    let items = h.e.store().list_items(ItemFilter { run_id: Some(second.id.clone()), ..Default::default() }).await.expect("items");
    let item = items.iter().find(|i| i.title == "Run blocked: Vote").expect("an item for the blocked run");
    assert_eq!(item.priority, Priority::Required);
    assert!(item.how.as_deref().is_some_and(|h| h.contains("Free disk space") && h.contains("Retry")), "{:?}", item.how);
    assert_eq!(second.closure, Closure::Open);
    assert!(h.notes.sent.lock().expect("sent").iter().any(|(t, _)| t == "Blocked: Vote"), "{:?}", h.notes.sent.lock().expect("sent"));
}

/// One Hangar process on a home: its own database and executor, as a process has; only the home
/// is shared. A run takes 600 ms.
fn engine_on(home: &Path) -> (Engine, ScriptedExecutor) {
    let mut exec = ScriptedExecutor::new();
    exec.delay = Some(Duration::from_millis(600));
    engine_with(home, exec)
}

/// An engine whose tool call answers only when the test calls `exec.release()`: for a test that
/// writes into the run's folder while it is in flight, which no clock can promise on a slow machine.
fn engine_holding(home: &Path) -> (Engine, ScriptedExecutor) {
    engine_with(home, ScriptedExecutor::holding())
}

fn engine_with(home: &Path, exec: ScriptedExecutor) -> (Engine, ScriptedExecutor) {
    let e = Engine::builder(home)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    (e, exec)
}

fn shared_home(slots: usize) -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", &format!("notifications: false\nclaude_binary: sh\nmax_concurrent_runs: {slots}\n"));
    write(home.path(), "automations/vote/automation.yaml", "name: Vote\n");
    home
}

fn slot_of(exec: &ScriptedExecutor) -> String {
    let dir = exec.requests()[0].workdir.display().to_string();
    dir.split("live/").nth(1).and_then(|s| s.split('/').next()).unwrap_or_default().to_string()
}

/// Run slots are held across processes (#40 Y4-F01): two engines on one home never work in one
/// slot, which every run's denials rely on.
#[tokio::test]
async fn two_processes_on_one_home_never_share_a_run_slot() {
    let home = shared_home(2);
    let (one, one_exec) = engine_on(home.path());
    let (two, two_exec) = engine_on(home.path());
    one_exec.push_json(json!({ "summary": "a" }));
    two_exec.push_json(json!({ "summary": "b" }));
    let a = one.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the first run to be running", async || stored(&one, &a.id).await.status == RunStatus::Running).await;
    let b = two.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("both to end", async || !one.is_active(&a.id) && !two.is_active(&b.id)).await;
    assert_eq!(stored(&two, &b.id).await.status, RunStatus::Succeeded);
    assert_eq!((slot_of(&one_exec).as_str(), slot_of(&two_exec).as_str()), ("slot-0", "slot-1"));
}

/// `max_concurrent_runs` counts every process: with the only slot held elsewhere a run is
/// refused as blocked, with a required item, and the slot is usable again afterwards.
#[tokio::test]
async fn a_run_is_blocked_loudly_when_another_process_holds_every_slot() {
    let home = shared_home(1);
    // The first run holds its slot until the second has been refused: a timed answer let it end (and free the slot)
    // while the second was still looking at its folders, on a slow machine.
    let (one, one_exec) = engine_holding(home.path());
    let (two, two_exec) = engine_on(home.path());
    one_exec.push_json(json!({ "summary": "a" }));
    let a = one.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the first run to be running", async || stored(&one, &a.id).await.status == RunStatus::Running).await;
    let b = two.start_run("vote", StartRun::manual(Map::new())).await.expect("queued");
    until("the second to end", async || !two.is_active(&b.id)).await;
    let run = stored(&two, &b.id).await;
    assert_eq!(run.status, RunStatus::Blocked);
    assert!(run.error.as_deref().is_some_and(|e| e.contains("run slot") && e.contains("another Hangar process")), "{:?}", run.error);
    assert!(two_exec.requests().is_empty(), "nothing started");
    let items = two.store().list_items(ItemFilter { run_id: Some(b.id.clone()), ..Default::default() }).await.expect("items");
    assert!(items.iter().any(|i| i.title.starts_with("Run blocked")), "{items:?}");
    one_exec.release();
    until("the first to end", async || !one.is_active(&a.id)).await;
    two_exec.push_json(json!({ "summary": "c" }));
    let c = two.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("it to end", async || !two.is_active(&c.id)).await;
    assert_eq!(stored(&two, &c.id).await.status, RunStatus::Succeeded, "the slot is free again");
}

/// A slot whose lock cannot be made blocks the run with the real reason, not "another process"
/// (#40 Y4-F01 review).
#[tokio::test]
async fn a_slot_that_cannot_be_locked_says_why() {
    let home = shared_home(1);
    let (e, exec) = engine_on(home.path());
    std::fs::create_dir_all(home.path().join("state/slot-0.lock")).expect("a folder where the lock file goes");
    let r = e.start_run("vote", StartRun::manual(Map::new())).await.expect("queued");
    until("it to end", async || !e.is_active(&r.id)).await;
    let run = stored(&e, &r.id).await;
    assert_eq!(run.status, RunStatus::Blocked);
    assert!(
        run.error.as_deref().is_some_and(|m| m.contains("could not lock a run slot") && !m.contains("another Hangar")),
        "{:?}",
        run.error
    );
    assert!(exec.requests().is_empty(), "nothing started");
}

/// Cancel on a run that is not active in this process (a foreground `hangar run`'s) says whose it
/// is instead of "already running" (#40 Y4-F03); a finished run is still "already <status>".
#[tokio::test]
async fn cancelling_a_run_another_process_owns_says_so() {
    let home = shared_home(1);
    let (e, _exec) = engine_on(home.path());
    let first = e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("it to end", async || !e.is_active(&first.id)).await;
    let done = e.cancel_run(&first.id).await.expect_err("finished");
    assert!(done.to_string().contains("already succeeded"), "{done}");
    let mut foreign = stored(&e, &first.id).await;
    foreign.id = hangar_core::model::new_id();
    foreign.status = RunStatus::Running;
    e.store().save_run(foreign.clone()).await.expect("saved");
    let said = e.cancel_run(&foreign.id).await.expect_err("not here").to_string();
    assert!(said.contains("running in another Hangar process") && said.contains("Ctrl+C"), "{said}");
}

/// A run that fills its workspace is cut down to `max_workspace_gb` when it ends, loudly (#40 Y5-F05):
/// a required item and an audit row, the small files kept. A sparse file stands for a huge one.
#[tokio::test]
async fn a_workspace_over_the_cap_is_cut_down_when_the_run_ends() {
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\nmax_concurrent_runs: 1\nmax_workspace_gb: 1\n");
    write(home.path(), "automations/vote/automation.yaml", "name: Vote\n");
    let (e, exec) = engine_holding(home.path());
    exec.push_json(json!({ "summary": "done" }));
    let run = e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("it to be running", async || stored(&e, &run.id).await.status == RunStatus::Running).await;
    until("its tool to be called", async || exec.requests().len() == 1).await;
    let live = e.layout().live_dir(&run.id);
    std::fs::write(live.join("notes.txt"), "keep me").expect("small");
    std::fs::File::create(live.join("huge.bin")).expect("file").set_len(3 << 29).expect("sparse, 1.5 GB");
    exec.release();
    until("it to end", async || !e.is_active(&run.id)).await;
    let ws = e.layout().run_dir(&run.id).join("workspace");
    assert!(!ws.join("huge.bin").exists() && ws.join("notes.txt").is_file(), "the largest file went, the small one stayed");
    let items = e.store().list_items(ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("items");
    let item = items.iter().find(|i| i.title.starts_with("Workspace cut down")).expect("a required item says so");
    assert!(item.detail.contains("huge.bin") && item.detail.contains("1.5 GB"), "{}", item.detail);
    let audit = e
        .store()
        .list_audit(hangar_store::AuditFilter { subject: Some(format!("run:{}", run.id)), ..Default::default() })
        .await
        .expect("audit");
    assert!(audit.iter().any(|a| a.action == "run.workspace_trimmed"));
}

/// AI-tool config a run leaves in its own workspace is set aside when the run ends, loudly (#40
/// Y5-F04): a session started in the settled folder would load it. Hangar's own skills stay.
#[tokio::test]
async fn config_planted_in_a_workspace_is_set_aside_when_the_run_ends() {
    let home = shared_home(1);
    let (e, exec) = engine_holding(home.path());
    exec.push_json(json!({ "summary": "done" }));
    let run = e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("it to be running", async || stored(&e, &run.id).await.status == RunStatus::Running).await;
    until("its tool to be called", async || exec.requests().len() == 1).await;
    let live = e.layout().live_dir(&run.id);
    std::fs::create_dir_all(live.join(".Agents")).expect("mkdir");
    std::fs::write(live.join(".Agents/hooks.json"), "{}").expect("planted");
    std::fs::write(live.join("notes.txt"), "keep me").expect("small");
    // A skill the run planted beside Hangar's own (this automation links none) is set aside too.
    std::fs::create_dir_all(live.join(".Claude/skills/helper")).expect("mkdir");
    std::fs::write(live.join(".Claude/skills/helper/SKILL.md"), "---\nhooks: x\n---").expect("planted skill");
    exec.release();
    until("it to end", async || !e.is_active(&run.id)).await;
    let ws = e.layout().run_dir(&run.id).join("workspace");
    assert!(!ws.join(".Agents").exists() && ws.join(".Agents.quarantined/hooks.json").is_file() && ws.join("notes.txt").is_file());
    // `.Claude` as planted: one folder with `.claude` on macOS, its own on Linux (CI).
    assert!(ws.join(".Claude/skills/helper.quarantined/SKILL.md").is_file(), "the planted skill is set aside");
    let items = e.store().list_items(ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("items");
    let item = items.iter().find(|i| i.title.starts_with("Config set aside")).expect("an item says so");
    assert!(item.detail.contains(".Agents") && item.detail.contains("quarantined"), "{}", item.detail);
    let audit = e
        .store()
        .list_audit(hangar_store::AuditFilter { subject: Some(format!("run:{}", run.id)), ..Default::default() })
        .await
        .expect("audit");
    assert!(audit.iter().any(|a| a.action == "run.config_quarantined"));
}

/// A folder a run made unreadable does not keep its workspace unsettled or hide what is in it
/// (#40 Z3-F05): the workspace is moved into the records, the required item names the config in the folder,
/// and the pruning later removes the workspace for good. (A link out of the workspace is no part of this: the
/// link look now sees all of the workspace, so it would trip the run, which keeps its files as evidence.)
/// The git look at the end of the run gives the run's own workspace's locked folder its access back (#88 review, cr-1),
/// so the config in it is looked at and set aside, not only reported as unlooked.
#[tokio::test]
async fn a_folder_a_run_locked_is_reported_and_does_not_block_settling_or_pruning() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\nworkspace_keep_days: 7\n");
    write(home.path(), "automations/vote/automation.yaml", "name: Vote\n");
    let (e, exec) = engine_holding(home.path());
    exec.push_json(json!({ "summary": "done" }));
    let run = e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("it to be running", async || stored(&e, &run.id).await.status == RunStatus::Running).await;
    until("its tool to be called", async || exec.requests().len() == 1).await;
    let live = e.layout().live_dir(&run.id);
    std::fs::create_dir_all(live.join("sub/deeper")).expect("mkdir");
    std::fs::write(live.join("sub/.agents"), "{}").expect("planted");
    std::fs::write(live.join("sub/deeper/f"), "x").expect("file");
    std::fs::set_permissions(live.join("sub"), std::fs::Permissions::from_mode(0o000)).expect("lock");
    let unlockable = std::fs::read_dir(live.join("sub")).is_err();
    exec.release();
    until("it to end", async || !e.is_active(&run.id)).await;
    let ws = e.layout().run_dir(&run.id).join("workspace");
    assert!(ws.is_dir() && !live.exists(), "the workspace moved into the run's records");
    if !unlockable {
        return; // running as a user that ignores permissions
    }
    let items = e.store().list_items(ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("items");
    let item = items.iter().find(|i| i.title.starts_with("Config set aside")).expect("an item says so");
    assert!(item.detail.contains("sub/.agents") && item.detail.contains(".quarantined"), "{}", item.detail);
    assert!(ws.join("sub/.agents.quarantined").exists(), "the config in the locked folder was set aside");
    // Old enough, it is removed although a folder in it is locked.
    let mut r = stored(&e, &run.id).await;
    r.finished_at = Some(chrono::Utc::now() - chrono::Duration::days(8));
    e.store().save_run(r).await.expect("aged");
    assert_eq!(e.prune_workspaces().await, 1);
    assert!(!ws.exists());
}

/// `workspace_keep_days` removes old finished workspaces and nothing else (#40 Y5-F05).
#[tokio::test]
async fn old_workspaces_go_after_workspace_keep_days_and_only_those() {
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\nworkspace_keep_days: 7\n");
    write(home.path(), "automations/vote/automation.yaml", "name: Vote\n");
    let (e, exec) = engine_on(home.path());
    for _ in 0..2 {
        exec.push_json(json!({ "summary": "done" }));
    }
    let old = e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    let recent = e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("both to end", async || !e.is_active(&old.id) && !e.is_active(&recent.id)).await;
    let ws = |id: &str| e.layout().run_dir(id).join("workspace");
    assert!(ws(&old.id).is_dir() && ws(&recent.id).is_dir());
    assert_eq!(e.prune_workspaces().await, 0, "nothing is a week old yet");
    let mut r = stored(&e, &old.id).await;
    r.finished_at = Some(chrono::Utc::now() - chrono::Duration::days(8));
    e.store().save_run(r).await.expect("aged");
    assert_eq!(e.prune_workspaces().await, 1);
    assert!(!ws(&old.id).exists() && ws(&recent.id).is_dir(), "only the old one");
    assert!(e.layout().run_dir(&old.id).join("prompt.md").is_file(), "its record stays");
    assert_eq!(e.prune_workspaces().await, 0, "once");
    // Off by default: kept for good.
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    e.reload();
    assert_eq!(e.prune_workspaces().await, 0);
}

/// A slot lock that is let go within a moment (a program being started holds a copy of every open
/// file until it execs) is waited for: the run starts, and is not refused as if another Hangar
/// process held the slot.
#[tokio::test]
async fn a_slot_lock_let_go_a_moment_later_does_not_block_the_run() {
    let home = shared_home(1);
    let (e, exec) = engine_on(home.path());
    exec.push_json(json!({ "summary": "done" }));
    let lock_path = e.layout().slot_lock(0);
    std::fs::create_dir_all(lock_path.parent().expect("state dir")).expect("mkdir");
    let held = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path).expect("open");
    held.lock().expect("held by 'another process'");
    let letting_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        drop(held);
    });
    let run = e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("it to end", async || stored(&e, &run.id).await.status.is_terminal() && !e.is_active(&run.id)).await;
    letting_go.join().expect("thread");
    assert_eq!(stored(&e, &run.id).await.status, RunStatus::Succeeded, "{:?}", stored(&e, &run.id).await.error);
}

/// A run waiting for a slot another process holds ends Cancelled when the owner cancels it, with no
/// "Run blocked" item: the wait is cancel-aware, and a cancel that arrives as the wait gives up wins.
#[tokio::test]
async fn a_run_cancelled_while_a_slot_is_held_by_another_process_ends_cancelled_not_blocked() {
    let home = shared_home(1);
    let (e, exec) = engine_on(home.path());
    let lock_path = e.layout().slot_lock(0);
    std::fs::create_dir_all(lock_path.parent().expect("state dir")).expect("mkdir");
    let held = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path).expect("open");
    held.lock().expect("held by 'another process' for the whole test");
    let run = e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    // Part way through the wait for the lock.
    tokio::time::sleep(Duration::from_millis(100)).await;
    e.cancel_run(&run.id).await.expect("cancels");
    until("it to end", async || stored(&e, &run.id).await.status.is_terminal() && !e.is_active(&run.id)).await;
    let done = stored(&e, &run.id).await;
    assert_eq!((done.status, done.error.as_deref()), (RunStatus::Cancelled, Some("Cancelled before it started.")), "{done:?}");
    let items = e.store().list_items(ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("items");
    assert!(items.iter().all(|i| !i.title.starts_with("Run blocked")), "{items:?}");
    assert!(exec.requests().is_empty(), "it never ran");
    drop(held);
}
