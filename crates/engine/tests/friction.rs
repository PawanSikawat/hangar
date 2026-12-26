//! The friction log (#41): the engine records the moments it knows, never in
//! the way of a decision, never with text, and the owner can switch it off,
//! export it to a local file and delete it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use hangar_core::enums::*;
use hangar_core::friction::{Bucket, Event, How, Incoming, Kind};
use hangar_engine::Engine;
use hangar_engine::drafts::DraftEdit;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::friction::Format;
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_store::Store;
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
}

fn harness(settings: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", &format!("notifications: true\nclaude_binary: sh\nmin_free_disk_gb: 0\n{settings}"));
    write(
        r,
        "actions.yaml",
        "reply:\n  name: Reply\n  type: manual\nlog:\n  name: Log\n  type: command\n  command: [sh, -c, 'cat >> \"$0\"; echo logged', '{target}']\n  stdin: body\n",
    );
    write(r, "automations/vote/automation.yaml", "name: Vote\npermissions: { default: approve, log: auto }\n");
    let exec = ScriptedExecutor::new();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, exec }
}

async fn run_with_drafts(h: &H, drafts: serde_json::Value) -> hangar_core::model::Run {
    h.exec.push_json(json!({ "summary": "s", "drafts": drafts }));
    let run = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        let r = h.e.store().get_run(&run.id).await.expect("run");
        if r.status.is_terminal() && !h.e.is_active(&run.id) {
            h.e.friction_flush().await;
            return r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the run did not end");
}

async fn events(e: &Engine) -> Vec<Event> {
    e.friction_flush().await;
    e.store().friction_since(Utc::now() - chrono::Duration::days(1)).await.expect("events")
}

fn of(evs: &[Event], k: Kind) -> Vec<&Event> {
    evs.iter().filter(|e| e.kind == k).collect()
}

#[tokio::test]
async fn drafts_decisions_and_the_first_run_are_recorded_without_any_text() {
    let h = harness("");
    let log = h.home.path().join("sent.log");
    let run = run_with_drafts(
        &h,
        json!([
            { "action": "reply", "subject": "One", "body": "Hello there, this is the first draft of the reply." },
            { "action": "reply", "subject": "Two", "body": "A second draft that will be rejected." },
            { "action": "log", "target": log.display().to_string(), "body": "auto" },
        ]),
    )
    .await;
    let drafts = h.e.store().list_drafts(Default::default()).await.expect("drafts");
    let pending: Vec<_> = drafts.iter().filter(|d| d.status == DraftStatus::Pending).collect();
    assert_eq!(pending.len(), 2);
    let (first, second) = (
        pending.iter().find(|d| d.subject.as_deref() == Some("One")).expect("one"),
        pending.iter().find(|d| d.subject.as_deref() == Some("Two")).expect("two"),
    );

    // Approved with an edit: how, a size bucket, how long it waited.
    h.e.approve_draft(
        &first.id,
        DraftEdit { body: Some("Hello there, this is the first draft of the reply!".into()), ..Default::default() },
    )
    .await
    .expect("approve");
    h.e.reject_draft(&second.id, Some("a private reason that must never be recorded".into())).await.expect("reject");
    let evs = events(&h.e).await;

    assert_eq!(of(&evs, Kind::DraftReady).len(), 3, "every draft that became ready");
    let decided = of(&evs, Kind::DraftDecided);
    assert_eq!(decided.len(), 2);
    let edit = decided.iter().find(|e| e.how == Some(How::Edit)).expect("edited");
    assert_eq!(edit.bucket, Some(Bucket::Under10));
    assert_eq!(edit.entity.as_ref().map(|t| t.as_str()), Some(first.id.as_str()));
    assert_eq!(edit.automation.as_ref().map(|t| t.as_str()), Some("vote"));
    assert!(edit.duration_ms.is_some());
    assert_eq!(decided.iter().filter(|e| e.how == Some(How::Reject)).count(), 1);
    assert_eq!(of(&evs, Kind::DraftAutoSent).len(), 1, "the automatic send");
    assert!(!of(&evs, Kind::NotificationSent).is_empty(), "the approval notification");
    let first_run = of(&evs, Kind::SetupFirstGoodRun);
    assert_eq!(first_run.len(), 1, "the first good run of this home, once");
    assert!(first_run[0].duration_ms.is_some());

    // No text anywhere: nothing in what was kept holds any of the words the owner or the agent wrote.
    let all = serde_json::to_string(&evs).expect("json") + &hangar_core::friction::to_csv(&evs);
    for word in ["Hello", "private reason", "first draft", "rejected", "One", "Two"] {
        assert!(!all.contains(word), "{word} must not be in the log");
    }
    // A second good run is not "the first".
    let _ = run;
    run_with_drafts(&h, json!([])).await;
    assert_eq!(of(&events(&h.e).await, Kind::SetupFirstGoodRun).len(), 1);
}

#[tokio::test]
async fn an_approval_as_drafted_and_a_refused_contract_are_recorded() {
    let h = harness("");
    write(
        h.home.path(),
        "actions.yaml",
        "reply:\n  name: Reply\n  type: manual\n  contract: { max_chars: 10 }\nlog:\n  name: Log\n  type: manual\n",
    );
    h.e.reload();
    run_with_drafts(&h, json!([{ "action": "reply", "subject": "One", "body": "short" }])).await;
    let d = h.e.store().list_drafts(Default::default()).await.expect("drafts").remove(0);
    let refused = h.e.approve_draft(&d.id, DraftEdit { body: Some("far too long for the contract".into()), ..Default::default() }).await;
    assert!(refused.is_err(), "the contract refuses it");
    h.e.approve_draft(&d.id, DraftEdit::default()).await.expect("approves as drafted");
    let evs = events(&h.e).await;
    assert_eq!(of(&evs, Kind::ActionRefused).len(), 1);
    assert_eq!(of(&evs, Kind::ActionRefused)[0].element.as_ref().map(|t| t.as_str()), Some("contract"));
    let decided = of(&evs, Kind::DraftDecided);
    assert_eq!((decided[0].how, decided[0].bucket), (Some(How::Approve), None));
}

#[tokio::test]
async fn a_failed_write_drops_events_and_never_stops_a_decision() {
    let h = harness("");
    run_with_drafts(&h, json!([{ "action": "reply", "subject": "One", "body": "text" }])).await;
    h.e.store().fail_writes(&["friction"], true).await.expect("full disk");
    let d = h.e.store().list_drafts(Default::default()).await.expect("drafts").remove(0);
    h.e.approve_draft(&d.id, DraftEdit::default()).await.expect("the decision is made while the log cannot be written");
    assert_eq!(
        h.e.record_page_friction("tab1", vec![serde_json::from_str(r#"{"kind":"click","element":"inbox.approve"}"#).expect("incoming")])
            .await,
        0
    );
    h.e.friction_flush().await;
    h.e.store().fail_writes(&["friction"], false).await.expect("room again");
    let evs = events(&h.e).await;
    assert!(of(&evs, Kind::DraftDecided).is_empty(), "dropped, not queued for later");
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Sent);
}

#[tokio::test]
async fn off_records_nothing_and_the_switch_is_a_line_of_hangar_yaml() {
    let h = harness("friction_log: false\n");
    assert!(!h.e.friction_on());
    run_with_drafts(&h, json!([{ "action": "reply", "subject": "One", "body": "text" }])).await;
    let d = h.e.store().list_drafts(Default::default()).await.expect("drafts").remove(0);
    h.e.approve_draft(&d.id, DraftEdit::default()).await.expect("approve");
    assert_eq!(h.e.record_page_friction("tab1", vec![serde_json::from_str(r#"{"kind":"click"}"#).expect("incoming")]).await, 0);
    assert!(events(&h.e).await.is_empty(), "off means nothing is recorded");

    h.e.set_friction_log(true).await.expect("on");
    assert!(std::fs::read_to_string(h.home.path().join("hangar.yaml")).expect("file").contains("friction_log: true"));
    assert!(h.e.friction_on());
    assert_eq!(h.e.record_page_friction("tab1", vec![serde_json::from_str(r#"{"kind":"click"}"#).expect("incoming")]).await, 1);
    h.e.set_friction_log(false).await.expect("off");
    assert!(!h.e.friction_on());
    let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "settings.friction_log"));
}

#[tokio::test]
async fn the_pages_batches_are_capped_and_limited_to_its_own_kinds() {
    let h = harness("");
    let click: Incoming = serde_json::from_str(r#"{"kind":"click","element":"inbox.approve","mono_ms":7}"#).expect("incoming");
    let engine_only: Incoming = serde_json::from_str(r#"{"kind":"draft.decided"}"#).expect("incoming");
    let mut batch = vec![engine_only; 3];
    batch.extend(vec![click; 150]);
    assert_eq!(
        h.e.record_page_friction("tab-1", batch.clone()).await,
        hangar_core::friction::MAX_BATCH - 3,
        "the cap counts what was sent"
    );
    assert_eq!(h.e.record_page_friction("not a session id", batch.clone()).await, 0);
    assert_eq!(h.e.record_page_friction("tab-1", vec![]).await, 0);
    let evs = events(&h.e).await;
    assert!(evs.iter().all(|e| e.session.as_str() == "tab-1" && e.kind == Kind::Click));
}

#[tokio::test]
async fn an_export_is_one_new_private_local_file_and_delete_all_empties_the_log() {
    let h = harness("");
    h.e.record_page_friction("tab1", vec![serde_json::from_str(r#"{"kind":"click","element":"inbox.approve"}"#).expect("incoming")]).await;
    let csv = h.e.friction_export(Format::Csv, None).await.expect("exports");
    assert_eq!(csv.events, 1);
    assert!(csv.path.starts_with(h.home.path().join("exports")), "{:?}", csv.path);
    let text = std::fs::read_to_string(&csv.path).expect("file");
    assert_eq!(text.lines().next(), Some(Event::FIELDS.join(",").as_str()), "exactly the documented fields");
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(std::fs::metadata(&csv.path).expect("meta").permissions().mode() & 0o777, 0o600);

    let out = h.home.path().join("mine.json");
    let json = h.e.friction_export(Format::Json, Some(&out)).await.expect("json");
    let parsed: Vec<Event> = serde_json::from_str(&std::fs::read_to_string(&json.path).expect("file")).expect("events");
    assert_eq!(parsed.len(), 1);
    assert!(h.e.friction_export(Format::Json, Some(&out)).await.is_err(), "an existing file is never replaced");
    assert!("xml".parse::<Format>().is_err());
    assert_eq!("csv".parse::<Format>().expect("csv"), Format::Csv);

    assert_eq!(h.e.delete_friction().await.expect("deletes"), 1);
    assert!(events(&h.e).await.is_empty());
    let view = h.e.friction_view().await.expect("view");
    assert_eq!((view.events, view.enabled, view.retention_days), (0, true, 180));
}

#[tokio::test]
async fn the_view_summarises_what_was_recorded() {
    let h = harness("");
    run_with_drafts(&h, json!([{ "action": "reply", "subject": "One", "body": "text" }])).await;
    let d = h.e.store().list_drafts(Default::default()).await.expect("drafts").remove(0);
    h.e.approve_draft(&d.id, DraftEdit::default()).await.expect("approve");
    let view = h.e.friction_view().await.expect("view");
    assert!(view.events >= 2);
    assert_eq!(view.summary.automations.len(), 1);
    assert_eq!(view.summary.automations[0].approved, 1);
}

#[tokio::test]
async fn the_inbox_is_sampled_and_old_events_pruned_with_the_scheduler() {
    let h = harness("");
    run_with_drafts(&h, json!([{ "action": "reply", "subject": "One", "body": "text" }])).await;
    h.e.store()
        .add_friction(vec![{
            let mut e = Event::new(&hangar_core::friction::Tag::fresh("old"), Kind::Click, Utc::now() - chrono::Duration::days(200));
            e.element = hangar_core::friction::Tag::new("x").ok();
            e
        }])
        .await
        .expect("old event");
    h.e.tick().await;
    let evs = events(&h.e).await;
    let sample = of(&evs, Kind::InboxSample);
    assert_eq!(sample.len(), 1);
    assert_eq!(sample[0].count, Some(1), "one draft waits");
    assert!(sample[0].duration_ms.is_some());
    assert_eq!(h.e.store().friction_extent().await.expect("extent").0, evs.len(), "the 200-day-old event was pruned");
}

#[tokio::test]
async fn the_first_run_of_a_new_automation_and_a_run_that_cannot_start_are_recorded() {
    let h = harness("");
    // New… saved it: its first run is a step of the funnel, once.
    h.e.store()
        .add_friction(vec![{
            let mut e = Event::new(&hangar_core::friction::Tag::fresh("engine"), Kind::NewSaved, Utc::now());
            e.entity = hangar_core::friction::Tag::new("vote").ok();
            e
        }])
        .await
        .expect("saved");
    run_with_drafts(&h, json!([])).await;
    run_with_drafts(&h, json!([])).await;
    let evs = events(&h.e).await;
    assert_eq!(of(&evs, Kind::NewFirstRun).len(), 1);
    assert_eq!(of(&evs, Kind::NewFirstRun)[0].entity.as_ref().map(|t| t.as_str()), Some("vote"));

    // A tool that is not there blocks the run before it starts: waiting on the owner.
    write(h.home.path(), "hangar.yaml", "notifications: true\nclaude_binary: /nonexistent/tool\nmin_free_disk_gb: 0\n");
    h.e.reload();
    let run = h.e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        if h.e.store().get_run(&run.id).await.expect("run").status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let evs = events(&h.e).await;
    let waiting = of(&evs, Kind::RunWaiting);
    assert!(waiting.iter().any(|e| e.element.as_ref().is_some_and(|t| matches!(t.as_str(), "preflight" | "start"))), "{waiting:?}");
}

/// FPRIV-F01 / VSURF-F03: a once-ever step is not spent while the log is off.
#[tokio::test]
async fn a_once_ever_step_is_not_spent_while_the_log_is_off() {
    let h = harness("friction_log: false\n");
    h.e.store()
        .add_friction(vec![{
            let mut e = Event::new(&hangar_core::friction::Tag::fresh("engine"), Kind::NewSaved, Utc::now());
            e.entity = hangar_core::friction::Tag::new("vote").ok();
            e
        }])
        .await
        .expect("saved");
    h.e.set_paused("vote", true).await.expect("paused");
    h.e.set_paused("vote", false).await.expect("resumed with the log off");
    assert!(of(&events(&h.e).await, Kind::NewEnabled).is_empty(), "nothing is recorded while it is off");
    write(h.home.path(), "hangar.yaml", "notifications: true\nclaude_binary: sh\nmin_free_disk_gb: 0\nfriction_log: true\n");
    h.e.reload();
    h.e.set_paused("vote", true).await.expect("paused");
    h.e.set_paused("vote", false).await.expect("resumed with the log on");
    h.e.set_paused("vote", true).await.expect("paused");
    h.e.set_paused("vote", false).await.expect("again");
    assert_eq!(of(&events(&h.e).await, Kind::NewEnabled).len(), 1, "recorded once, once the log is on");
}

/// FPRIV-F05: an export holds only what the retention keeps, and two exports in a moment both work.
#[tokio::test]
async fn an_export_holds_no_row_past_the_retention_and_two_at_once_both_succeed() {
    let h = harness("");
    h.e.store()
        .add_friction(vec![Event::new(&hangar_core::friction::Tag::fresh("old"), Kind::Click, Utc::now() - chrono::Duration::days(200))])
        .await
        .expect("old event");
    let (a, b) = (
        h.e.friction_export(Format::Json, None).await.expect("first"),
        h.e.friction_export(Format::Json, None).await.expect("second, the same moment"),
    );
    assert_eq!((a.events, b.events), (0, 0), "the 200-day-old row was pruned first");
    assert_ne!(a.path, b.path);
    assert!(a.path.exists() && b.path.exists());
}

/// A step already in the log (an earlier process) is not recorded again.
#[tokio::test]
async fn a_once_ever_step_already_in_the_log_is_not_recorded_again() {
    let h = harness("");
    let add = |kind| {
        let mut e = Event::new(&hangar_core::friction::Tag::fresh("engine"), kind, Utc::now());
        e.entity = hangar_core::friction::Tag::new("vote").ok();
        e
    };
    h.e.store().add_friction(vec![add(Kind::NewSaved), add(Kind::NewEnabled)]).await.expect("earlier");
    h.e.set_paused("vote", false).await.expect("resumed");
    assert_eq!(of(&events(&h.e).await, Kind::NewEnabled).len(), 1, "the earlier one only");
}

/// Two engines on one home (the same database file, as `hangar run` beside `hangar serve` would be) switching
/// the same New... automation on at the same moment: the step is recorded once, because the database says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_engines_on_one_home_racing_a_once_ever_step_record_it_once() {
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nclaude_binary: sh\nmin_free_disk_gb: 0\n");
    write(home.path(), "automations/vote/automation.yaml", "name: Vote\npermissions: { default: approve }\n");
    let build = || Engine::builder(home.path()).notifier(Arc::new(RecordingNotifier::default())).build().expect("engine");
    let (a, b) = (build(), build());
    let mut saved = Event::new(&hangar_core::friction::Tag::fresh("engine"), Kind::NewSaved, Utc::now());
    saved.entity = hangar_core::friction::Tag::new("vote").ok();
    a.store().add_friction(vec![saved]).await.expect("saved");
    let gate = Arc::new(tokio::sync::Barrier::new(8));
    let tasks: Vec<_> = (0..8)
        .map(|i| {
            let (e, gate) = (if i % 2 == 0 { a.clone() } else { b.clone() }, gate.clone());
            tokio::spawn(async move {
                gate.wait().await;
                e.set_paused("vote", false).await.expect("resumed");
            })
        })
        .collect();
    for t in tasks {
        t.await.expect("task");
    }
    assert_eq!(of(&events(&a).await, Kind::NewEnabled).len(), 1, "one row, however many engines and toggles met");
    // A later toggle, from either engine, adds nothing.
    b.set_paused("vote", false).await.expect("again");
    assert_eq!(of(&events(&b).await, Kind::NewEnabled).len(), 1);
}
