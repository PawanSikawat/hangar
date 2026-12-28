//! Outward sends and their records (#88 T06-F006, A04-F002, T07-F003): no send without its audit row, a decision
//! the caller walks away from still ends recorded, and a draft the owner approved by hand is the owner's in the counts.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use hangar_core::enums::{DraftStatus, Policy};
use hangar_core::model::Draft;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::{Clock, Engine};
use hangar_store::Store;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

const ACTIONS: &str = "\
note:
  name: Note
  type: manual
later:
  name: Later
  type: agent
  connector: gmail
  send: mcp__g__reply
  undo_secs: 30
  destination: [thread_id]
  instructions: Reply.
";
const CONNECTORS: &str = "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search]\n    write: [mcp__g__reply]\n";

struct H {
    _home: tempfile::TempDir,
    e: Engine,
    clock: Clock,
}

fn harness() -> H {
    let home = tempfile::tempdir().expect("home");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "actions.yaml", ACTIONS);
    write(r, "connectors.yaml", CONNECTORS);
    write(r, "automations/watch/automation.yaml", "name: Watch\npermissions: { default: approve }\n");
    let clock = Clock::manual();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .clock(clock.clone())
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    H { _home: home, e, clock }
}

async fn draft(h: &H, action: &str, policy: Policy) -> Draft {
    let now = h.clock.now();
    let run = hangar_core::model::Run {
        id: hangar_core::model::new_id(),
        automation_id: "watch".into(),
        case_id: None,
        trigger: hangar_core::enums::TriggerKind::Manual,
        title: "Watch".into(),
        status: hangar_core::enums::RunStatus::Succeeded,
        closure: hangar_core::enums::Closure::Closed,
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
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
        created_at: now,
        started_at: Some(now),
        finished_at: Some(now),
    };
    h.e.store().save_run(run.clone()).await.expect("run");
    let d = Draft {
        id: hangar_core::model::new_id(),
        run_id: run.id,
        automation_id: "watch".into(),
        action: action.into(),
        target: Some("example/lumen#7".into()),
        subject: Some("Re: hello".into()),
        body: "the exact text".into(),
        rationale: None,
        policy,
        status: DraftStatus::Pending,
        outcome: None,
        created_at: now,
        decided_at: None,
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: false,
        page: None,
    };
    h.e.store().save_draft(d.clone()).await.expect("draft");
    d
}

async fn status(h: &H, id: &str) -> Draft {
    h.e.store().get_draft(id).await.expect("draft")
}

async fn rows(h: &H, action: &str) -> Vec<hangar_core::model::AuditEntry> {
    h.e.store().list_audit(Default::default()).await.expect("audit").into_iter().filter(|a| a.action == action).collect()
}

async fn wait_for<F: std::future::Future<Output = bool>>(what: &str, mut f: impl FnMut() -> F) {
    for _ in 0..1000 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test]
async fn an_approval_whose_audit_row_cannot_be_written_sends_nothing() {
    let h = harness();
    let d = draft(&h, "note", Policy::Approve).await;
    h.e.store().fail_writes(&["audit"], true).await.expect("breaks");
    h.e.approve_draft(&d.id, Default::default()).await.expect_err("refused: no row, no send");
    let now = status(&h, &d.id).await;
    assert_eq!((now.status, now.decided_at), (DraftStatus::Pending, None), "back with the owner, undecided");
    h.e.store().fail_writes(&["audit"], false).await.expect("heals");
    assert!(rows(&h, "draft.sent").await.is_empty());
    let sent = h.e.approve_draft(&d.id, Default::default()).await.expect("approved once the log works");
    assert_eq!(sent.status, DraftStatus::Sent);
    let approved = rows(&h, "draft.approved").await;
    assert_eq!(approved.len(), 1, "the row of the send that happened");
    assert_eq!(approved[0].detail["body"], "the exact text");
}

#[tokio::test]
async fn an_approval_with_an_undo_window_needs_its_audit_row_too() {
    let h = harness();
    let d = draft(&h, "later", Policy::Approve).await;
    h.e.store().fail_writes(&["audit"], true).await.expect("breaks");
    h.e.approve_draft(&d.id, Default::default()).await.expect_err("no row, no window");
    let now = status(&h, &d.id).await;
    assert_eq!((now.status, now.send_at), (DraftStatus::Pending, None));
}

#[tokio::test]
async fn the_end_of_an_undo_window_without_its_audit_row_returns_the_draft_to_the_owner() {
    let h = harness();
    let d = draft(&h, "later", Policy::Approve).await;
    assert_eq!(h.e.approve_draft(&d.id, Default::default()).await.expect("window").status, DraftStatus::Sending);
    h.e.store().fail_writes(&["audit"], true).await.expect("breaks");
    h.clock.until_timers(1).await;
    h.clock.advance(Duration::from_secs(31));
    wait_for("the draft back with the owner", || async { status(&h, &d.id).await.status == DraftStatus::Pending }).await;
    let back = status(&h, &d.id).await;
    assert!(back.outcome.as_deref().is_some_and(|o| o.contains("audit log")), "{:?}", back.outcome);
    assert_eq!(back.send_at, None);
    h.e.store().fail_writes(&["audit"], false).await.expect("heals");
    assert!(rows(&h, "draft.sent").await.is_empty() && rows(&h, "draft.failed").await.is_empty(), "nothing was carried out");
}

#[tokio::test]
async fn send_now_without_its_audit_row_sends_nothing() {
    let h = harness();
    let d = draft(&h, "later", Policy::Approve).await;
    h.e.approve_draft(&d.id, Default::default()).await.expect("window");
    h.e.store().fail_writes(&["audit"], true).await.expect("breaks");
    h.e.send_now(&d.id).await.expect_err("no row, no send");
    assert_eq!(status(&h, &d.id).await.status, DraftStatus::Pending);
}

#[tokio::test]
async fn a_decision_the_caller_walks_away_from_still_ends_recorded() {
    let h = harness();
    let d = draft(&h, "note", Policy::Approve).await;
    // The request is dropped at its first wait, as a closed browser tab drops it.
    let walked = tokio::time::timeout(Duration::ZERO, h.e.approve_draft(&d.id, Default::default())).await;
    assert!(walked.is_err(), "still waiting when it was dropped");
    wait_for("the decision to finish by itself", || async { status(&h, &d.id).await.status == DraftStatus::Sent }).await;
    assert_eq!(rows(&h, "draft.approved").await.len(), 1);
    assert_eq!(rows(&h, "draft.sent").await.len(), 1, "the delivery is recorded");
    // Reject is the same.
    let r = draft(&h, "note", Policy::Approve).await;
    let _ = tokio::time::timeout(Duration::ZERO, h.e.reject_draft(&r.id, None)).await;
    wait_for("the rejection to finish by itself", || async { status(&h, &r.id).await.status == DraftStatus::Rejected }).await;
    // So is Send now: it never stays claimed, and its row is written.
    let w = draft(&h, "later", Policy::Approve).await;
    h.e.approve_draft(&w.id, Default::default()).await.expect("window");
    let _ = tokio::time::timeout(Duration::ZERO, h.e.send_now(&w.id)).await;
    wait_for("send now to finish by itself", || async {
        !matches!(status(&h, &w.id).await.status, DraftStatus::Sending | DraftStatus::Approved)
    })
    .await;
    assert!(rows(&h, "draft.approved").await.iter().any(|a| a.detail["now"] == true));
}

fn week() -> (DateTime<Utc>, DateTime<Utc>) {
    (Utc::now() - chrono::Duration::days(3650), Utc::now() + chrono::Duration::days(3650))
}

#[tokio::test]
async fn a_held_auto_draft_the_owner_approved_counts_as_sent_by_them() {
    let h = harness();
    let held = draft(&h, "note", Policy::Auto).await;
    let own = draft(&h, "note", Policy::Auto).await;
    // `own` is the automation's own send (never held): it is sent as the run does, and stays `auto`.
    h.e.store().transition_draft(&own.id, DraftStatus::Pending, DraftStatus::Sent).await.expect("sent");
    // `held` waited for the owner; their approval is theirs.
    let sent = h.e.approve_draft(&held.id, Default::default()).await.expect("approved");
    assert_eq!((sent.status, sent.policy), (DraftStatus::Sent, Policy::Approve));
    let (from, to) = week();
    let counts = h.e.store().week_counts(from, to).await.expect("counts");
    assert_eq!((counts.sent_by_you, counts.sent_on_own), (1, 1), "{counts:?}");
}
