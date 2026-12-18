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
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\nmax_concurrent_runs: 1\n");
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
    let items = h.e.store().list_items(ItemFilter { run_id: Some(second.id.clone()), ..Default::default() }).await.expect("items");
    assert!(items.iter().any(|i| i.title == "Investigate failed run: Vote"), "its required item, once Hangar could write: {items:?}");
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
    let (live, records) = (h.home.path().join("live").join(&run.id), h.home.path().join("runs").join(&run.id));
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
