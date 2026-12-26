//! Self-healing (#14): a run that one of its own limits stopped records which
//! one, as data, and the owner can raise exactly that limit in one click.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::model::{CapSource, StopReason};
use hangar_engine::executor::{ExecError, ExecOutput, Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use serde_json::{Map, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn engine(r: &Path, exec: &ScriptedExecutor) -> Engine {
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())).with("codex", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    e
}

async fn settle(e: &Engine, id: &str) -> hangar_core::model::Run {
    for _ in 0..60_000 {
        let r = e.store().get_run(id).await.expect("run");
        if r.status.is_terminal() && !e.is_active(id) {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("run {id} did not finish");
}

fn budget_stop() -> Result<ExecOutput, ExecError> {
    Err(ExecError::BudgetStopped {
        message: "Claude stopped after 9 turns: it reached its budget (max_budget_usd)".into(),
        cap_usd: None,
        cap_from: None,
    })
}

async fn run(e: &Engine, id: &str) -> hangar_core::model::Run {
    settle(e, &e.start_run(id, StartRun::manual(Map::new())).await.expect("starts").id).await
}

#[tokio::test]
async fn a_timeout_is_recorded_and_raised_in_one_click() {
    let t = tempfile::tempdir().expect("tempdir");
    let r = t.path();
    // Both tools point at `sh`, so no machine needs the real ones installed.
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\nagents: { codex: { binary: sh } }\n");
    write(r, "automations/slow/automation.yaml", "name: Slow\n# the work is slow\ntags: [x]\n");
    write(r, "automations/codex/automation.yaml", "name: Codex\nexecutor: { type: codex }\ntimeout_secs: 7200\n");
    let exec = ScriptedExecutor::new();
    let e = engine(r, &exec);
    exec.push(Err(ExecError::TimedOut));
    let slow = run(&e, "slow").await;
    assert_eq!(slow.stop, Some(StopReason::Timeout { limit_secs: 7200 }), "the 2-hour default");
    let dry = e.raise_limit(&slow.id, true).await.expect("dry run");
    assert_eq!((dry.field, dry.from.as_str(), dry.to.as_str(), dry.note.clone()), ("timeout_secs", "7200", "14400", None));
    assert!(dry.diff.contains("+ timeout_secs: 14400") && !dry.diff.contains("- "), "{}", dry.diff);
    let file = r.join("automations/slow/automation.yaml");
    assert!(!std::fs::read_to_string(&file).expect("read").contains("timeout_secs"), "a dry run writes nothing");
    e.raise_limit(&slow.id, false).await.expect("raised");
    let text = std::fs::read_to_string(&file).expect("read");
    assert!(text.contains("timeout_secs: 14400") && text.contains("# the work is slow"), "{text}");
    assert_eq!(e.registry().automations["slow"].spec.timeout_secs(), 14400, "reloaded");
    assert!(matches!(e.raise_limit(&slow.id, false).await, Err(EngineError::Conflict(_))), "the value that stopped it is gone");
    exec.push(Err(ExecError::TimedOut));
    let again = run(&e, "slow").await;
    assert!(matches!(e.raise_limit(&again.id, true).await, Err(EngineError::Invalid(m)) if m.contains("4 h limit")));
    let audit = e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "definition.limit_raised" && a.detail["to"] == "14400"));
    // Codex has no dollar cap: the dialog says more time can mean more spend.
    exec.push(Err(ExecError::TimedOut));
    let c = run(&e, "codex").await;
    assert_eq!(c.stop, Some(StopReason::Timeout { limit_secs: 7200 }), "{:?}", c.error);
    assert!(e.raise_limit(&c.id, true).await.expect("dry").note.is_some_and(|n| n.contains("more spend")));
}

#[tokio::test]
async fn a_budget_stop_names_whose_cap_it_was() {
    let t = tempfile::tempdir().expect("tempdir");
    let r = t.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\nbudget: { per_run_usd: 4 }\n");
    write(r, "automations/own/automation.yaml", "name: Own\nexecutor: { type: claude, effort: high, max_budget_usd: 2 }  # keep\n");
    write(r, "automations/home/automation.yaml", "name: Home\nexecutor: { type: claude, max_budget_usd: 9 }\n");
    write(
        r,
        "automations/month/automation.yaml",
        "name: Month\nexecutor: { type: claude, max_budget_usd: 2 }\nbudget: { monthly_usd: 1 }\n",
    );
    write(r, "automations/forged/automation.yaml", "name: Forged\n");
    let exec = ScriptedExecutor::new();
    let e = engine(r, &exec);
    // Its own cap: raised by half, never above the home's per-run cap.
    exec.push(budget_stop());
    let own = run(&e, "own").await;
    assert_eq!(own.stop, Some(StopReason::Budget { cap_usd: 2.0, source: CapSource::Own }));
    assert!(own.error.as_deref().is_some_and(|m| m.contains("it reached its budget")), "the same words for the error");
    let raised = e.raise_limit(&own.id, false).await.expect("raised");
    assert_eq!((raised.from.as_str(), raised.to.as_str()), ("2", "3"));
    let text = std::fs::read_to_string(r.join("automations/own/automation.yaml")).expect("read");
    assert_eq!(text, "name: Own\nexecutor: { type: claude, effort: high, max_budget_usd: 3 }  # keep\n", "only that key changed");
    exec.push(budget_stop());
    let own2 = run(&e, "own").await;
    assert_eq!(e.raise_limit(&own2.id, true).await.expect("dry").to, "4", "capped at the home's per-run cap");
    // The home's per-run cap: named, not changed.
    exec.push(budget_stop());
    let home = run(&e, "home").await;
    assert_eq!(home.stop, Some(StopReason::Budget { cap_usd: 4.0, source: CapSource::PerRun }));
    assert!(matches!(e.raise_limit(&home.id, true).await, Err(EngineError::Invalid(m)) if m.contains("budget.per_run_usd")));
    // What the month left.
    exec.push(Ok(ExecOutput { structured: Some(json!({ "summary": "s" })), cost_usd: Some(0.6), ..ExecOutput::default() }));
    run(&e, "month").await;
    exec.push(budget_stop());
    let month = run(&e, "month").await;
    assert!(
        matches!(month.stop, Some(StopReason::Budget { source: CapSource::Month, cap_usd }) if (cap_usd - 0.4).abs() < 1e-9),
        "{:?}",
        month.stop
    );
    assert!(matches!(e.raise_limit(&month.id, true).await, Err(EngineError::Invalid(m)) if m.contains("monthly_usd")));
    // A re-run's own cap.
    exec.push(budget_stop());
    let rerun = e.rerun(&own2.id, vec![], None, Some(1.0)).await.expect("re-run");
    let rerun = settle(&e, &rerun.id).await;
    assert_eq!(rerun.stop, Some(StopReason::Budget { cap_usd: 1.0, source: CapSource::Run }));
    assert!(matches!(e.raise_limit(&rerun.id, true).await, Err(EngineError::Invalid(_))));
    // Words never count: an error that only says so records no stop.
    exec.push(Err(ExecError::Failed("timed out: it reached its budget (max_budget_usd)".into())));
    let forged = run(&e, "forged").await;
    assert_eq!(forged.stop, None);
    assert!(matches!(e.raise_limit(&forged.id, true).await, Err(EngineError::Invalid(_))));
}

#[tokio::test]
async fn raises_are_refused_for_commands_and_runs_that_tripped() {
    let t = tempfile::tempdir().expect("tempdir");
    let r = t.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "automations/vote/automation.yaml", "name: Vote\n");
    write(r, "automations/script/automation.yaml", "name: Script\nexecutor: { type: command, command: [sleep, '5'] }\ntimeout_secs: 1\n");
    let exec = ScriptedExecutor::new();
    let e = engine(r, &exec);
    let line = |name: &str, input: serde_json::Value, answer: &str| {
        vec![
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "c1", "name": name, "input": input}]}}).to_string(),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "c1", "is_error": true, "content": answer}]}}).to_string(),
        ]
    };
    exec.push_transcript(line("Bash", json!({ "command": "cat ../../state/hangar.db" }), "Operation not permitted"));
    exec.push(Err(ExecError::TimedOut));
    let tripped = run(&e, "vote").await;
    assert!(tripped.stop.is_some());
    assert!(matches!(e.raise_limit(&tripped.id, true).await, Err(EngineError::Conflict(m)) if m.contains("prompt injection")));
    let script = run(&e, "script").await;
    assert_eq!(script.stop, Some(StopReason::Timeout { limit_secs: 1 }));
    assert!(matches!(e.raise_limit(&script.id, true).await, Err(EngineError::Invalid(m)) if m.contains("command automation")));
    assert!(matches!(e.raise_limit("nope", true).await, Err(EngineError::NotFound(_))));
}
