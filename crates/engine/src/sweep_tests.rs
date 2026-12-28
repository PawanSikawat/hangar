//! What the sweep for runs whose process is gone leaves alone (#88 review, lifecycle-2..5): what this process works on
//! itself, which only the engine's own bookkeeping can show.

use std::sync::Arc;

use hangar_core::enums::{Closure, DraftStatus, Policy, RunStatus, TriggerKind};
use hangar_core::eval::{EvalSet, SetStatus};
use hangar_core::model::{Draft, Run, RunKind};
use hangar_store::Store;

use crate::Engine;
use crate::engine::{Delivering, OwnSet, Starting};
use crate::executor::{Executors, ScriptedExecutor};
use crate::notify::RecordingNotifier;

const ACTIONS: &str = "\
now:
  name: Now
  type: agent
  connector: gmail
  send: mcp__g__reply
  undo_secs: 0
  destination: [thread_id]
  instructions: Reply.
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

fn engine(home: &std::path::Path) -> Engine {
    parts(home).0
}

/// The engine, and the AI tool's stand-in it runs on: each call waits to be released, so a delivery can be parked.
fn parts(home: &std::path::Path) -> (Engine, ScriptedExecutor) {
    std::fs::write(home.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("config");
    std::fs::write(home.join("actions.yaml"), ACTIONS).expect("actions");
    std::fs::write(home.join("connectors.yaml"), CONNECTORS).expect("connectors");
    std::fs::create_dir_all(home.join("automations/watch")).expect("dir");
    std::fs::write(home.join("automations/watch/automation.yaml"), "name: Watch\npermissions: { default: approve }\n").expect("automation");
    let exec = ScriptedExecutor::holding();
    let e = Engine::builder(home)
        .store(Store::in_memory().expect("store"))
        .clock(crate::Clock::manual())
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    (e, exec)
}

async fn orphan(e: &Engine) -> Run {
    let now = e.now();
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
        kind: RunKind::Real,
        eval: None,
        stop: None,
        created_at: now,
        started_at: Some(now),
        finished_at: None,
    };
    e.store().save_run(run.clone()).await.expect("saved");
    run
}

fn set(e: &Engine, id: &str) -> EvalSet {
    EvalSet {
        id: id.into(),
        automation_id: "watch".into(),
        status: SetStatus::Running,
        actor: "me".into(),
        fingerprint: "f".into(),
        results: vec![],
        cost_usd: None,
        error: None,
        started_at: e.now(),
        finished_at: None,
        accepted_at: None,
        proposal: None,
        rule: None,
        candidate_model: None,
    }
}

fn approved(e: &Engine, run_id: &str) -> Draft {
    Draft {
        id: hangar_core::model::new_id(),
        run_id: run_id.into(),
        automation_id: "watch".into(),
        action: "reply".into(),
        target: None,
        subject: None,
        body: "hello".into(),
        rationale: None,
        policy: Policy::Approve,
        status: DraftStatus::Approved,
        outcome: None,
        created_at: e.now(),
        decided_at: Some(e.now()),
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: false,
        page: None,
    }
}

/// lifecycle-2: a draft this process is delivering is not failed because its run's process is gone; once nothing
/// delivers it, it is (a dead process left it approved).
#[tokio::test]
async fn a_draft_this_process_is_delivering_is_left_to_its_delivery() {
    let home = tempfile::tempdir().expect("home");
    let e = engine(home.path());
    let run = orphan(&e).await;
    let draft = approved(&e, &run.id);
    e.store().save_draft(draft.clone()).await.expect("draft");
    let delivery = Delivering::new(&e.inner, &draft.id);
    let second = Delivering::new(&e.inner, &draft.id);
    assert_eq!(e.sweep_orphaned_runs().await, 1, "the dead run is settled");
    assert_eq!(e.store().get_draft(&draft.id).await.expect("draft").status, DraftStatus::Approved, "its delivery is going");
    drop(delivery);
    assert_eq!(e.fail_interrupted_deliveries_of(&run.id).await, 0, "a second holder still counts");
    drop(second);
    assert_eq!(e.fail_interrupted_deliveries_of(&run.id).await, 1, "nobody delivers it any more");
    assert_eq!(e.store().get_draft(&draft.id).await.expect("draft").status, DraftStatus::Failed);
}

/// lifecycle-3: a set whose `hangar eval` died between two cases has no unfinished run and is over all the same; a set
/// this process runs is not, whatever its runs are doing.
#[tokio::test]
async fn an_eval_set_no_task_runs_is_interrupted_even_with_no_unfinished_run() {
    let home = tempfile::tempdir().expect("home");
    let e = engine(home.path());
    assert!(e.store().start_eval_set(set(&e, "dead")).await.expect("saved"));
    assert_eq!(e.sweep_orphaned_runs().await, 0, "no run was failed");
    assert_eq!(e.store().get_eval_set("dead").await.expect("set").status, SetStatus::Interrupted);
    // Another automation's set, run by this process: between two cases it has no run either.
    std::fs::create_dir_all(home.path().join("automations/other")).expect("dir");
    let mine = EvalSet { automation_id: "other".into(), ..set(&e, "mine") };
    let own = OwnSet::new(&e.inner, "mine");
    assert!(e.store().start_eval_set(mine).await.expect("saved"));
    assert_eq!(e.sweep_orphaned_runs().await, 0);
    assert_eq!(e.store().get_eval_set("mine").await.expect("set").status, SetStatus::Running);
    drop(own);
    assert_eq!(e.sweep_orphaned_runs().await, 0);
    assert_eq!(e.store().get_eval_set("mine").await.expect("set").status, SetStatus::Interrupted, "once its task is over");
}

/// lifecycle-4: a run being queued is saved before it is in `active`; the sweep does not look while any is.
#[tokio::test]
async fn nothing_is_swept_while_a_run_is_being_queued() {
    let home = tempfile::tempdir().expect("home");
    let e = engine(home.path());
    let run = orphan(&e).await;
    assert!(e.store().start_eval_set(set(&e, "s")).await.expect("saved"));
    let starting = Starting::new(&e.inner);
    assert_eq!(e.sweep_orphaned_runs().await, 0, "its row is not an orphan yet");
    assert_eq!(e.store().get_run(&run.id).await.expect("run").status, RunStatus::Running);
    assert_eq!(e.store().get_eval_set("s").await.expect("set").status, SetStatus::Running);
    drop(starting);
    assert_eq!(e.sweep_orphaned_runs().await, 1);
}

/// lifecycle-5, lifecycle2-1, lifecycle2-2: the foreground gate is let go before the workspaces are settled, and the
/// git folders of the dead runs are put back under the gate of the look. A probe tries the foreground gate while the
/// settle is parked on the gate of the look (held by another process): it is free, and the settle has put nothing back.
#[tokio::test]
async fn the_foreground_gate_is_free_while_the_sweep_settles() {
    let home = tempfile::tempdir().expect("home");
    let e = engine(home.path());
    let run = orphan(&e).await;
    let live = e.layout().live_dir_in(0, &run.id);
    std::fs::create_dir_all(&live).expect("live");
    std::fs::write(live.join("note.txt"), "x").expect("file");
    // The run left a record of git folders to put back: the settle has to take the gate of the look for it.
    let ws = hangar_core::paths::real(home.path()).join("elsewhere/ws");
    std::fs::create_dir_all(&ws).expect("ws");
    let unchecked: crate::hold::GitLook = vec![(ws, true, None)];
    assert!(e.record_git_resettle(&run.id, unchecked).await.is_none());
    // Another process is looking at the git folders.
    let other = engine(home.path());
    let held = other.git_gate().await.expect("another process looks");
    let sweeping = {
        let e = e.clone();
        tokio::spawn(async move { e.sweep_orphaned_runs().await })
    };
    tokio::select! {
        () = e.clock().until_timers(1) => {}
        () = async {
            for _ in 0..200_000 {
                tokio::task::yield_now().await;
            }
            panic!("the settle never waited for the gate of the look");
        } => {}
    }
    assert!(!sweeping.is_finished(), "the settle is in progress");
    assert!(live.exists(), "and has not moved the workspace");
    assert!(crate::authority::recovery_gate(home.path()).is_ok(), "the foreground gate is free while it settles");
    drop(held);
    for _ in 0..10_000 {
        if sweeping.is_finished() {
            break;
        }
        e.clock().advance(std::time::Duration::from_secs(1));
        tokio::task::yield_now().await;
    }
    assert_eq!(sweeping.await.expect("task"), 1);
    assert!(!live.exists(), "settled once the gate was free");
    // And a foreground run that registered after the orphans were decided is not touched by the rest of the settle:
    // its own run is not among the orphans, whatever the sweep does next.
    let _working = crate::authority::hold_foreground(home.path()).await.expect("registers");
    let other = orphan(&e).await;
    assert_eq!(e.sweep_orphaned_runs().await, 0);
    assert_eq!(e.store().get_run(&other.id).await.expect("run").status, RunStatus::Running);
}

fn pending(e: &Engine, run_id: &str, action: &str) -> Draft {
    Draft {
        action: action.into(),
        target: Some("example/lumen#7".into()),
        status: DraftStatus::Pending,
        decided_at: None,
        ..approved(e, run_id)
    }
}

/// Yield until `ready` holds (bounded: a delivery that never comes fails the test instead of hanging it).
async fn until(mut ready: impl FnMut() -> bool) {
    for _ in 0..200_000 {
        if ready() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the delivery never reached the AI tool");
}

/// The delivery of `id` is parked in the AI tool: a sweep of its dead run leaves it approved, and once the tool answers
/// the delivery settles it itself, not as "may or may not have gone out".
async fn parked_delivery_is_left_alone(e: &Engine, exec: &ScriptedExecutor, run: &Run, id: &str) {
    until(|| !exec.requests().is_empty()).await;
    assert_eq!(e.store().get_draft(id).await.expect("draft").status, DraftStatus::Approved, "being delivered");
    assert_eq!(e.sweep_orphaned_runs().await, 1, "the dead run is settled");
    assert_eq!(e.store().get_draft(id).await.expect("draft").status, DraftStatus::Approved, "its delivery is going: not failed");
    exec.release();
    for _ in 0..200_000 {
        if e.store().get_draft(id).await.expect("draft").status != DraftStatus::Approved {
            break;
        }
        tokio::task::yield_now().await;
    }
    let done = e.store().get_draft(id).await.expect("draft");
    assert_ne!(done.status, DraftStatus::Approved, "the delivery settled it");
    assert!(!done.outcome.unwrap_or_default().contains("may or may not"), "by the delivery, not by the sweep");
    assert_eq!(e.fail_interrupted_deliveries_of(&run.id).await, 0, "nothing is left approved");
}

/// lifecycle2-3: the decision of a draft with no undo window marks it as delivered by this process before it is
/// approved, so a sweep meanwhile does not fail it.
#[tokio::test]
async fn a_draft_decided_with_no_window_is_marked_while_it_is_delivered() {
    let home = tempfile::tempdir().expect("home");
    let (e, exec) = parts(home.path());
    let run = orphan(&e).await;
    let draft = pending(&e, &run.id, "now");
    e.store().save_draft(draft.clone()).await.expect("draft");
    let deciding = {
        let (e, id) = (e.clone(), draft.id.clone());
        tokio::spawn(async move { e.approve_draft(&id, Default::default()).await })
    };
    parked_delivery_is_left_alone(&e, &exec, &run, &draft.id).await;
    deciding.await.expect("task").expect("decided");
}

/// lifecycle2-3: the timer at the end of the undo window marks the draft as delivered before it claims it.
#[tokio::test]
async fn a_draft_sent_when_its_window_ends_is_marked_while_it_is_delivered() {
    let home = tempfile::tempdir().expect("home");
    let (e, exec) = parts(home.path());
    let run = orphan(&e).await;
    let draft = pending(&e, &run.id, "later");
    e.store().save_draft(draft.clone()).await.expect("draft");
    assert_eq!(e.approve_draft(&draft.id, Default::default()).await.expect("sending").status, DraftStatus::Sending);
    e.clock().until_timers(1).await;
    e.clock().advance(std::time::Duration::from_secs(30));
    parked_delivery_is_left_alone(&e, &exec, &run, &draft.id).await;
}

/// lifecycle2-3: Send now marks the draft as delivered before it claims it.
#[tokio::test]
async fn a_draft_sent_now_is_marked_while_it_is_delivered() {
    let home = tempfile::tempdir().expect("home");
    let (e, exec) = parts(home.path());
    let run = orphan(&e).await;
    let draft = pending(&e, &run.id, "later");
    e.store().save_draft(draft.clone()).await.expect("draft");
    assert_eq!(e.approve_draft(&draft.id, Default::default()).await.expect("sending").status, DraftStatus::Sending);
    let sending = {
        let (e, id) = (e.clone(), draft.id.clone());
        tokio::spawn(async move { e.send_now(&id).await })
    };
    parked_delivery_is_left_alone(&e, &exec, &run, &draft.id).await;
    sending.await.expect("task").expect("sent");
}

/// #88 T06-F006: an autopilot's window opens only with its audit row written; otherwise the owner decides.
#[tokio::test]
async fn an_autopilot_window_whose_row_cannot_be_written_never_opens() {
    let home = tempfile::tempdir().expect("home");
    let e = engine(home.path());
    let run = orphan(&e).await;
    let mut d = pending(&e, &run.id, "later");
    d.policy = Policy::Auto;
    d.status = DraftStatus::Sending;
    d.send_at = Some(e.now() + chrono::Duration::seconds(30));
    e.store().save_draft(d.clone()).await.expect("draft");
    e.store().fail_writes(&["audit"], true).await.expect("breaks");
    e.begin_auto_window(d.clone(), 30).await;
    e.store().fail_writes(&["audit"], false).await.expect("heals");
    let back = e.store().get_draft(&d.id).await.expect("draft");
    assert_eq!((back.status, back.send_at), (DraftStatus::Pending, None));
    assert!(back.outcome.as_deref().is_some_and(|o| o.contains("audit log")), "{:?}", back.outcome);
}
