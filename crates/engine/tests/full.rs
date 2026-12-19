//! A disk that fills while runs are in progress (#18): what Hangar cannot
//! record fails the run loudly, and a finished run is saved once Hangar can
//! write again, never over a status settled meanwhile. Writes fail through
//! `Store::fail_writes`, with SQLite's own "database or disk is full".

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::*;
use hangar_core::model::Run;
use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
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
}

/// One run at a time; each call takes `delay`.
fn harness(delay: Option<Duration>) -> H {
    // The disk gate is on (as in `serve`) but inert until a test sets a threshold:
    // CI's runners have little free space.
    harness_with(delay, "min_free_disk_gb: 0\n")
}

/// With more `hangar.yaml` settings.
fn harness_with(delay: Option<Duration>, settings: &str) -> H {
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
    let mut exec = ScriptedExecutor::new();
    exec.delay = delay;
    let notes = RecordingNotifier::default();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(notes.clone()))
        .watch_disk(true)
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, exec, notes }
}

async fn until(what: &str, mut ok: impl AsyncFnMut() -> bool) {
    for _ in 0..500 {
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
    let h = harness(Some(Duration::from_millis(400)));
    h.exec.push_json(json!({ "summary": "Checked it." }));
    // One slot: the first run holds it, the second waits for it.
    let first = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    until("the first run to be running", async || stored(&h.e, &first.id).await.status == RunStatus::Running).await;
    let second = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("queued");
    h.e.store().fail_writes(&["runs", "action_items"], true).await.expect("full");
    until("both runs to end", async || !h.e.is_active(&first.id) && !h.e.is_active(&second.id)).await;
    // Nothing could record their ends: the records still say what they said.
    assert_eq!(stored(&h.e, &first.id).await.status, RunStatus::Running);
    assert_eq!(stored(&h.e, &second.id).await.status, RunStatus::Queued);
    assert!(
        h.notes.sent.lock().expect("sent").iter().any(|(t, _)| t == "Hangar could not save its records"),
        "{:?}",
        h.notes.sent.lock().expect("sent")
    );
    // Still full at the first retry; then room again: each is saved as it
    // ended, and its end is audited.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(stored(&h.e, &first.id).await.status, RunStatus::Running);
    h.e.store().fail_writes(&["runs", "action_items"], false).await.expect("room again");
    until("both runs to be saved", async || {
        stored(&h.e, &first.id).await.status.is_terminal() && stored(&h.e, &second.id).await.status.is_terminal()
    })
    .await;
    assert_eq!(stored(&h.e, &first.id).await.status, RunStatus::Succeeded);
    let second = stored(&h.e, &second.id).await;
    assert_eq!(second.status, RunStatus::Failed, "a run whose start could not be recorded did not run");
    assert!(second.error.as_deref().is_some_and(|e| e.contains("could not record that this run started")), "{:?}", second.error);
    assert_eq!((second.started_at, h.exec.requests().len()), (None, 1), "only the first run called its tool");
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
    tokio::time::sleep(Duration::from_millis(2500)).await;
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
    until("the run to be working", async || live.exists() && records.exists()).await;
    let _restore = Writable(records.clone());
    let mode = |m: u32| std::fs::set_permissions(&records, std::fs::Permissions::from_mode(m)).expect("chmod");
    mode(0o500);
    until("the run to end", async || !h.e.is_active(&run.id)).await;
    assert_eq!(stored(&h.e, &run.id).await.status, RunStatus::Succeeded, "its status was recorded");
    assert!(live.exists() && !records.join("workspace").exists(), "its workspace could not move");
    assert!(h.notes.sent.lock().expect("sent").iter().any(|(t, _)| t == "Hangar could not save its records"));
    mode(0o700);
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
