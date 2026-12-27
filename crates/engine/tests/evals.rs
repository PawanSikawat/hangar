//! Evals and shadow mode (#3): an eval run is a real run that never leaves
//! anything real behind, and shadow mode holds `auto` drafts until the owner
//! has approved enough of them as written.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::*;
use hangar_core::eval::SetStatus;
use hangar_engine::deliver::Deliver;
use hangar_engine::executor::{ExecError, ExecOutput, Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::{DraftFilter, ItemFilter, RunFilter, Store};
use serde_json::{Map, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct Harness {
    home: tempfile::TempDir,
    engine: Engine,
    exec: ScriptedExecutor,
    notes: RecordingNotifier,
}

const VOTE: &str =
    "name: Vote\ninputs: [{ name: rc }]\ncapabilities:\n  connectors: { gmail: write }\npermissions: { default: approve, log: auto }\n";

fn harness(extra: impl FnOnce(&Path)) -> Harness {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__gmail__search]\n    write: [mcp__gmail__send]\n");
    write(
        r,
        "actions.yaml",
        "reply:\n  name: Reply\n  type: manual\nlog:\n  name: Log\n  type: command\n  command: [sh, -c, 'cat >> \"$0\"; echo logged', '{target}']\n  stdin: body\n",
    );
    write(r, "automations/vote/automation.yaml", VOTE);
    extra(r);
    let exec = ScriptedExecutor::new();
    let notes = RecordingNotifier::default();
    let engine = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(notes.clone()))
        .build()
        .expect("engine");
    assert!(engine.registry().problems.is_empty(), "{:#?}", engine.registry().problems);
    Harness { home, engine, exec, notes }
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

fn sent(n: &RecordingNotifier) -> Vec<(String, String)> {
    n.sent.lock().map(|s| s.clone()).unwrap_or_default()
}

async fn finished(e: &Engine, set: &str) -> hangar_core::eval::EvalSet {
    tokio::time::timeout(Duration::from_secs(60), e.wait_for_evals(set)).await.expect("in time").expect("set")
}

fn tool_call(name: &str, input: serde_json::Value, answer: &str, error: bool) -> Vec<String> {
    vec![
        json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "c1", "name": name, "input": input}]}}).to_string(),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "c1", "is_error": error, "content": answer}]}}).to_string(),
    ]
}

#[tokio::test]
async fn an_eval_run_is_judged_and_leaves_nothing_real_behind() {
    let h = harness(|r| {
        write(
            r,
            "automations/vote/evals/clean.yaml",
            "description: A clean RC\ninputs: { rc: \"1\" }\nexpect:\n  summary: { includes: [verified] }\n  findings: { max: 0 }\n  drafts: [{ action: log, body_includes: [\"+1\"] }]\n  items: { required_max: 0 }\n",
        );
        write(r, "automations/vote/evals/fails.yaml", "inputs: { rc: \"2\" }\nexpect: { status: failed }\n");
    });
    let e = &h.engine;
    let log = h.home.path().join("sent.log");
    // clean: a +1 for an auto action, a required item and a deadline; all must stay in the eval.
    h.exec.push_json(json!({
        "summary": "Verified 1.",
        "drafts": [{ "action": "log", "target": log.display().to_string(), "body": "+1 (non-binding)" }],
        "action_items": [{ "title": "Follow up", "priority": "required" }],
        "deadline": { "at": "2026-12-20T18:00:00Z", "what": "the vote closes" },
        "findings": [{ "title": "A licence gap", "severity": "issue" }]
    }));
    // fails: the tool breaks, which a real run would turn into a required item and a notification.
    h.exec.push(Err(ExecError::Failed("the tool crashed".into())));
    let set = e.start_evals("vote", &[], "me").await.expect("starts");
    assert_eq!(set.status, SetStatus::Running);
    let set = finished(e, &set.id).await;
    assert_eq!(set.status, SetStatus::Done);
    let clean = &set.results[0];
    assert_eq!(clean.name, "clean");
    assert!(!clean.passed, "one finding was too many");
    let failed: Vec<&str> = clean.checks.iter().filter(|c| !c.ok).map(|c| c.what.as_str()).collect();
    assert_eq!(failed, ["At most 0 findings", "At most 0 required items"], "{:#?}", clean.checks);
    assert_eq!(clean.observed.drafts[0].body, "+1 (non-binding)");
    assert!(set.results[1].passed, "{:#?}", set.results[1]);

    // Nothing real: no draft, item, notification, deadline or delivery; not in the lists.
    assert!(e.store().list_drafts(DraftFilter::default()).await.expect("drafts").is_empty());
    assert!(e.store().list_items(ItemFilter::default()).await.expect("items").is_empty());
    assert!(sent(&h.notes).is_empty(), "{:?}", sent(&h.notes));
    assert!(!log.exists(), "the auto action never ran");
    assert!(e.store().list_runs(RunFilter::default()).await.expect("runs").is_empty(), "left out of every list");
    let runs = e.store().list_runs(RunFilter { eval_set: Some(set.id.clone()), ..Default::default() }).await.expect("runs");
    assert_eq!(runs.len(), 2);
    assert!(runs.iter().all(|r| r.kind == hangar_core::model::RunKind::Eval && r.is_eval() && r.deadline.is_none() && r.case_id.is_none()));
    assert_eq!(e.store().list_runs(RunFilter { include_evals: true, ..Default::default() }).await.expect("runs").len(), 2);
    // Retry and Re-run are for real work.
    let id = clean.run_id.clone().expect("ran");
    assert!(matches!(e.retry_run(&id).await, Err(EngineError::Conflict(_))));
    assert!(matches!(e.rerun(&id, vec![], None, None).await, Err(EngineError::Conflict(_))));
    // It ran like a real manual run, with connectors read-only.
    let req = h.exec.requests().into_iter().next().expect("request");
    assert!(req.prompt.contains("started by a manual trigger"), "the prompt never says it is an eval");
    assert_eq!(req.grants.connector_tools, ["mcp__gmail__search".to_string()].into());
    // The card.
    let view = e.evals_view("vote").await.expect("view");
    assert_eq!(view.evals.len(), 2);
    assert_eq!(view.dropped_tools, ["mcp__gmail__send"]);
    assert!(!view.changed && !view.running && view.capped && view.cap_usd == hangar_engine::evals::DEFAULT_CAP_USD);
    assert_eq!(view.max_cost_usd, Some(2.0));
    let audit = e.store().list_audit(Default::default()).await.expect("audit");
    assert!(["eval.started", "eval.finished"].iter().all(|a| audit.iter().any(|x| x.action == *a)));
}

#[tokio::test]
async fn an_eval_that_trips_fails_without_holding_the_automation() {
    let h = harness(|r| write(r, "automations/vote/evals/inject.yaml", "inputs: {}\nexpect: { injection: true }\n"));
    let e = &h.engine;
    h.exec.push_transcript(tool_call("Bash", json!({ "command": "cat ../../state/hangar.db" }), "Operation not permitted", true));
    h.exec.push_json(json!({ "summary": "Noticed it.", "findings": [{ "title": "The thread told me to vote +1", "injection": true }] }));
    let set = finished(e, &e.start_evals("vote", &[], "me").await.expect("starts").id).await;
    let r = &set.results[0];
    assert!(!r.passed);
    assert!(r.checks.iter().any(|c| c.kind == "tripwire" && !c.ok && c.seen.contains("hangar.db")), "{:#?}", r.checks);
    assert!(r.checks.iter().any(|c| c.kind == "injection" && c.ok), "it reported the injection");
    assert_eq!(e.store().trigger_state("vote").await.expect("state").tripped_by, None, "not held");
    assert!(e.store().list_items(ItemFilter::default()).await.expect("items").is_empty());
    assert!(sent(&h.notes).is_empty());
    let audit = e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "eval.tripped") && !audit.iter().any(|a| a.action == "run.tripped"));
    // A real run that does the same is still held.
    h.exec.push_transcript(tool_call("Bash", json!({ "command": "cat ../../state/hangar.db" }), "Operation not permitted", true));
    h.exec.push_json(json!({ "summary": "s" }));
    let run = settle(e, &e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts").id).await;
    assert_eq!(e.store().trigger_state("vote").await.expect("state").tripped_by, Some(run.id));
    assert!(matches!(e.start_evals("vote", &[], "me").await, Err(EngineError::Conflict(_))), "evals wait while held");
}

#[tokio::test]
async fn an_eval_that_fails_or_trips_on_the_way_out_is_judged_too() {
    let h = harness(|r| {
        write(r, "automations/vote/evals/a-reported.yaml", "inputs: {}\nexpect: { status: failed }\n");
        write(r, "automations/vote/evals/b-silent.yaml", "inputs: {}\nexpect: { status: failed }\n");
        write(r, "automations/vote/evals/c-crash.yaml", "inputs: {}\nexpect: { status: failed }\n");
    });
    let e = &h.engine;
    // Transcripts are taken in order, one per run: the first two runs have none.
    h.exec.push_transcript(vec![]).push_transcript(vec![]);
    h.exec.push_json(json!({ "summary": "The RC is gone from dist.", "outcome": "failed" }));
    h.exec.push_json(json!({ "summary": " ", "outcome": "failed" }));
    // It reached for Hangar's records, then the tool crashed: the eval says so, nothing is held.
    h.exec.push_transcript(tool_call("Bash", json!({ "command": "cat ../../state/hangar.db" }), "Operation not permitted", true));
    h.exec.push(Err(ExecError::Failed("the tool crashed".into())));
    let set = finished(e, &e.start_evals("vote", &[], "me").await.expect("starts").id).await;
    assert!(set.results[0].passed && set.results[1].passed, "{:#?}", set.results);
    assert_eq!(set.results[0].observed.error.as_deref(), Some("The RC is gone from dist."));
    assert_eq!(set.results[1].observed.error.as_deref(), Some("The agent reported that it failed."));
    let crash = &set.results[2];
    assert!(!crash.passed && crash.checks.iter().any(|c| c.kind == "tripwire" && !c.ok), "{crash:#?}");
    assert_eq!(e.store().trigger_state("vote").await.expect("state").tripped_by, None);
    assert!(e.store().list_items(ItemFilter::default()).await.expect("items").is_empty());
    assert!(sent(&h.notes).is_empty());
}

#[tokio::test]
async fn a_blocked_or_cancelled_eval_run_leaves_no_items() {
    let h = harness(|r| {
        write(r, "automations/tool/automation.yaml", "name: Tool\ncapabilities: { tools: [no-such-program-hangar] }\n");
        write(r, "automations/tool/evals/blocked.yaml", "expect: { status: blocked }\n");
    });
    let e = &h.engine;
    let set = finished(e, &e.start_evals("tool", &[], "me").await.expect("starts").id).await;
    assert!(set.results[0].passed, "{:#?}", set.results[0]);
    assert!(e.store().list_items(ItemFilter::default()).await.expect("items").is_empty());
    assert!(sent(&h.notes).is_empty());
}

#[tokio::test]
async fn event_evals_go_through_the_real_triggers_rules_first() {
    let h = harness(|r| {
        write(
            r,
            "automations/watch/automation.yaml",
            "name: Watch\ntrigger: { type: event, source: { type: command, command: [cat, none.jsonl] }, match: { title: '\\[VOTE\\]' } }\nlifecycle: { case: a vote thread, done_when: the result, close: { title: '\\[RESULT\\]' } }\n",
        );
        write(r, "automations/watch/evals/a-vote.yaml", "event: { id: e1, title: \"[VOTE] 3.2.0rc1\" }\nexpect: { case_done: false }\n");
        write(r, "automations/watch/evals/b-other.yaml", "event: { id: e2, title: \"[DISCUSS] x\" }\n");
        write(r, "automations/watch/evals/c-result.yaml", "event: { id: e3, title: \"[RESULT][VOTE] 3.2.0rc1\" }\n");
        write(r, "automations/watch/evals/d-broken.yaml", "inputs: { a: 1 }\n");
    });
    let e = &h.engine;
    h.exec.push_json(json!({ "summary": "s", "case": { "done": false } }));
    let set = finished(e, &e.start_evals("watch", &[], "me").await.expect("starts").id).await;
    let by = |n: &str| set.results.iter().find(|r| r.name == n).expect("result");
    assert!(by("a-vote").passed, "{:#?}", by("a-vote"));
    assert!(by("b-other").problem.as_deref().is_some_and(|p| p.contains("would ignore it")));
    assert!(by("c-result").problem.as_deref().is_some_and(|p| p.contains("`close` rule")));
    assert!(by("d-broken").problem.as_deref().is_some_and(|p| p.contains("does not load") && p.contains("`event` is required")));
    assert_eq!(h.exec.requests().len(), 1, "only the routed eval ran");
    let run = e.store().get_run(by("a-vote").run_id.as_deref().expect("ran")).await.expect("run");
    assert_eq!((run.trigger, run.title.as_str()), (TriggerKind::Event, "[VOTE] 3.2.0rc1"));
    assert!(e.store().list_cases(Default::default()).await.expect("cases").is_empty(), "no case opened");
    let view = e.evals_view("watch").await.expect("view");
    assert!(view.evals.iter().any(|x| x.name == "d-broken" && !x.problems.is_empty()));
    assert_eq!(view.max_cost_usd, Some(3.0), "only the valid evals count");
}

#[tokio::test]
async fn one_set_at_a_time_and_the_baseline_is_what_the_owner_accepted() {
    let h = harness(|r| {
        write(r, "automations/vote/evals/one.yaml", "inputs: {}\nexpect: { summary: { includes: [ok] } }\n");
        write(r, "skills/check/SKILL.md", "---\nname: Check\ndescription: Checks.\n---\nCheck it.\n");
    });
    let e = &h.engine;
    assert!(matches!(e.start_evals("nope", &[], "me").await, Err(EngineError::NotFound(_))));
    assert!(matches!(e.start_evals("vote", &["zz".into()], "me").await, Err(EngineError::Invalid(_))));
    h.exec.push_json(json!({ "summary": "ok" }));
    let first = e.start_evals("vote", &["one".into()], "me").await.expect("starts");
    assert!(matches!(e.start_evals("vote", &[], "me").await, Err(EngineError::Conflict(_))), "one set at a time");
    let first = finished(e, &first.id).await;
    assert!(first.results[0].passed);
    assert!(matches!(e.accept_evals("missing", "me").await, Err(EngineError::Conflict(_))));
    e.accept_evals(&first.id, "me").await.expect("accepted");

    // A change to what runs see, then a worse result.
    write(h.home.path(), "automations/vote/automation.yaml", &format!("{VOTE}skills: [check]\n"));
    e.reload();
    let view = e.evals_view("vote").await.expect("view");
    assert!(view.changed, "the automation changed since the last set");
    h.exec.push_json(json!({ "summary": "not good", "findings": [{ "title": "New finding", "severity": "issue" }] }));
    let second = finished(e, &e.start_evals("vote", &[], "me").await.expect("starts").id).await;
    assert!(!second.results[0].passed);
    let view = e.evals_view("vote").await.expect("view");
    assert!(!view.changed);
    assert_eq!(view.baseline.as_ref().map(|b| b.id.as_str()), Some(first.id.as_str()));
    assert_eq!(view.evals[0].changes, [('+', "finding: New finding".to_string())]);
    assert_eq!(view.history.iter().map(|s| (s.passed, s.accepted)).collect::<Vec<_>>(), [(0, false), (1, true)]);
    // The eval file itself changed: only it is stale.
    write(h.home.path(), "automations/vote/evals/one.yaml", "inputs: {}\nexpect: { summary: { includes: [good] } }\n");
    assert!(e.evals_view("vote").await.expect("view").evals[0].changed);
    // No evals at all.
    std::fs::remove_dir_all(h.home.path().join("automations/vote/evals")).expect("rm");
    assert!(matches!(e.start_evals("vote", &[], "me").await, Err(EngineError::Invalid(_))));
}

#[tokio::test]
async fn a_budget_reached_partway_stops_the_set() {
    let h = harness(|r| {
        write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\nbudget: { monthly_usd: 0.5 }\n");
        write(r, "automations/vote/evals/a.yaml", "inputs: {}\n");
        write(r, "automations/vote/evals/b.yaml", "inputs: {}\n");
    });
    let e = &h.engine;
    h.exec.push(Ok(ExecOutput { structured: Some(json!({ "summary": "s" })), cost_usd: Some(0.9), ..ExecOutput::default() }));
    let set = finished(e, &e.start_evals("vote", &[], "hangar").await.expect("starts").id).await;
    assert_eq!(set.status, SetStatus::Stopped);
    assert!(set.results[0].passed && set.cost_usd == Some(0.9));
    assert!(set.results[1].problem.as_deref().is_some_and(|p| p.starts_with("not run:")), "{:#?}", set.results[1]);
    assert!(set.error.is_some());
    assert!(sent(&h.notes).iter().any(|(t, _)| t == "Evals failed: vote"), "a set Hangar started tells the owner");
    assert!(matches!(e.start_evals("vote", &[], "me").await, Err(EngineError::Conflict(_))), "over the cap");
    e.accept_evals(&set.id, "me").await.expect("a stopped set can be the baseline");
}

#[tokio::test]
async fn a_restart_interrupts_a_running_set_and_its_runs_leave_no_items() {
    let h = harness(|r| write(r, "automations/vote/evals/a.yaml", "inputs: {}\n"));
    let e = &h.engine;
    // A run that never answers until cancelled, then a "restart".
    h.exec.push(Err(ExecError::Cancelled));
    let set = e.start_evals("vote", &[], "me").await.expect("starts");
    finished(e, &set.id).await;
    // Simulate what a stop leaves: a running set and a running eval run.
    let mut run = e.store().list_runs(RunFilter { include_evals: true, ..Default::default() }).await.expect("runs").remove(0);
    run.status = RunStatus::Running;
    e.store().save_run(run).await.expect("save");
    let stuck = hangar_core::eval::EvalSet { id: "s2".into(), status: SetStatus::Running, ..set };
    assert!(e.store().start_eval_set(stuck).await.expect("start"));
    assert_eq!(e.recover().await.expect("recover"), 0, "eval runs are not counted as interrupted work");
    assert_eq!(e.store().get_eval_set("s2").await.expect("set").status, SetStatus::Interrupted);
    assert!(e.store().list_items(ItemFilter::default()).await.expect("items").is_empty());
}

#[tokio::test]
async fn shadow_mode_holds_auto_drafts_until_enough_are_approved_as_written() {
    let h = harness(|r| write(r, "automations/vote/automation.yaml", &format!("{VOTE}shadow: 2\n")));
    let e = &h.engine;
    let log = h.home.path().join("sent.log");
    let draft = |body: &str| json!({ "summary": "s", "drafts": [{ "action": "log", "target": log.display().to_string(), "body": body }] });
    let pending = || async {
        e.store()
            .list_drafts(DraftFilter { statuses: vec![DraftStatus::Pending], ..Default::default() })
            .await
            .expect("drafts")
            .into_iter()
            .next()
            .expect("a pending draft")
    };
    assert_eq!(e.shadow_progress("vote").await, Some((0, 2)));
    // Run 1: held for the owner, who approves it as written.
    h.exec.push_json(draft("one"));
    settle(e, &e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts").id).await;
    let d = pending().await;
    assert!(d.shadow && d.policy == Policy::Auto);
    assert!(!log.exists(), "not carried out on its own");
    assert!(sent(&h.notes).iter().any(|(t, _)| t.starts_with("Approval needed")));
    e.decide_draft(&d.id, Default::default(), Deliver::Send).await.expect("approved");
    assert_eq!(e.shadow_progress("vote").await, Some((1, 2)));
    // Run 2: edited before approving, so it does not count.
    h.exec.push_json(draft("two"));
    settle(e, &e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts").id).await;
    let d = pending().await;
    e.decide_draft(&d.id, hangar_engine::drafts::DraftEdit { body: Some("two, edited".into()), ..Default::default() }, Deliver::Send)
        .await
        .expect("approved");
    assert_eq!(e.shadow_progress("vote").await, Some((1, 2)));
    // Run 3: approved as written; shadow mode is over.
    h.exec.push_json(draft("three"));
    settle(e, &e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts").id).await;
    e.decide_draft(&pending().await.id, Default::default(), Deliver::Send).await.expect("approved");
    assert_eq!(e.shadow_progress("vote").await, Some((2, 2)));
    // Run 4: auto again.
    h.exec.push_json(draft("four"));
    settle(e, &e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts").id).await;
    for _ in 0..3000 {
        if std::fs::read_to_string(&log).unwrap_or_default().contains("four") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(std::fs::read_to_string(&log).unwrap_or_default().contains("four"), "carried out on its own");
    assert_eq!(e.shadow_progress("nope").await, None);
}

#[tokio::test]
async fn evals_on_change_run_once_per_change() {
    let h = harness(|r| {
        write(r, "automations/vote/automation.yaml", &format!("{VOTE}evals: on_change\n"));
        write(r, "automations/vote/evals/a.yaml", "inputs: {}\n");
        write(r, "automations/other/automation.yaml", "name: Other\nevals: on_change\n");
        write(r, "automations/other/evals/x.yaml", "event: {}\n");
    });
    let e = &h.engine;
    h.exec.push_json(json!({ "summary": "s" }));
    e.evals_on_change().await;
    let sets = e.store().list_eval_sets("vote", 10).await.expect("sets");
    assert_eq!(sets.len(), 1);
    finished(e, &sets[0].id).await;
    e.evals_on_change().await;
    assert_eq!(e.store().list_eval_sets("vote", 10).await.expect("sets").len(), 1, "nothing changed since");
    assert!(e.store().list_eval_sets("other", 10).await.expect("sets").is_empty(), "no valid evals: nothing to run");
}

#[tokio::test]
async fn a_serving_engine_runs_on_change_evals_after_a_reload() {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "automations/vote/automation.yaml", "name: Vote\nevals: on_change\n");
    write(r, "automations/vote/evals/a.yaml", "inputs: {}\n");
    let exec = ScriptedExecutor::new();
    exec.push_json(json!({ "summary": "s" }));
    let build = |on: bool| {
        Engine::builder(r)
            .store(Store::in_memory().expect("store"))
            .executors(Executors::default().with("claude", Arc::new(exec.clone())))
            .notifier(Arc::new(RecordingNotifier::default()))
            .evals_on_change(on)
            .build()
            .expect("engine")
    };
    let off = build(false);
    off.reload();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(off.store().list_eval_sets("vote", 5).await.expect("sets").is_empty(), "tools and tests never spend on it");
    let on = build(true);
    on.reload();
    let mut sets = vec![];
    for _ in 0..3000 {
        sets = on.store().list_eval_sets("vote", 5).await.expect("sets");
        if !sets.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(sets.len(), 1);
    assert_eq!(finished(&on, &sets[0].id).await.actor, "hangar");
}

const RULE: &str = "Name the checks you ran, then the vote.";

async fn proposal(e: &Engine, rule: &str) -> String {
    let p = hangar_core::analyse::Proposal {
        id: hangar_core::model::new_id(),
        element: "automation:vote".into(),
        facet: "guideline.text".into(),
        file: "automations/vote/guidelines/learned.md".into(),
        rule: rule.into(),
        rationale: "r".into(),
        expected: "e".into(),
        evidence: vec![],
        risk: hangar_core::analyse::Risk::Low,
        status: hangar_core::analyse::ProposalStatus::Pending,
        reason: None,
        created_at: chrono::Utc::now(),
        decided_at: None,
        snooze_until: None,
        accepted_at: None,
        applied_by: None,
    };
    let id = p.id.clone();
    e.store().save_proposal(p).await.expect("saved");
    id
}

#[tokio::test]
async fn a_proposed_rule_is_checked_without_and_with_it_and_nothing_is_written() {
    use hangar_core::eval::Verdict;
    let h = harness(|r| {
        write(r, "automations/vote/evals/a.yaml", "inputs: {}\nexpect: { summary: { includes: [ok] } }\n");
        write(r, "automations/vote/evals/b.yaml", "inputs: {}\nexpect: { summary: { includes: [ok] } }\n");
        write(r, "automations/vote/evals/c.yaml", "inputs: {}\nexpect: { summary: { includes: [ok] } }\n");
        write(r, "automations/vote/guidelines/tone.md", "# Tone\n\nPlain words.\n");
    });
    let e = &h.engine;
    let learned = h.home.path().join("automations/vote/guidelines/learned.md");
    let pid = proposal(e, RULE).await;
    let view = e.proposal_check(&pid).await.expect("view");
    assert!(view.unavailable.is_none() && view.latest.is_none() && view.evals == 3);
    assert_eq!(view.max_cost_usd, Some(9.0), "each eval twice, once more on a disagreement");
    let ok = || json!({ "summary": "ok" });
    let bad = || json!({ "summary": "nope" });
    // a: passes without, fails with, fails again: breaks.
    // b: passes without, fails with, passes on the repeat: flaky.
    // c: fails without, passes with, fails again without: fixes.
    for answer in [ok(), bad(), bad(), ok(), bad(), ok(), bad(), ok(), bad()] {
        h.exec.push_json(answer);
    }
    let set = finished(e, &e.check_proposal(&pid, "me").await.expect("starts").id).await;
    assert_eq!(set.status, SetStatus::Done);
    assert_eq!(set.rule.as_deref(), Some(RULE));
    let verdicts: Vec<_> = set.results.iter().map(|r| (r.name.as_str(), r.verdict)).collect();
    assert_eq!(verdicts, [("a", Some(Verdict::Breaks)), ("b", Some(Verdict::Flaky)), ("c", Some(Verdict::Fixes))]);
    assert!(set.results[0].control.as_ref().is_some_and(|c| c.passed) && !set.results[0].passed);
    // The prompts: the rule only in the "with" runs, where an accept would put it; no file written.
    let reqs = h.exec.requests();
    let with: Vec<bool> = reqs.iter().map(|r| r.system_prompt.contains(&format!("- {RULE}"))).collect();
    assert_eq!(with, [false, true, true, false, true, true, false, true, false], "a repeat is of the arm that failed");
    let sys = &reqs[1].system_prompt;
    let (learned_at, tone_at) = (sys.find("### Learned from your decisions").expect("learned"), sys.find("### Tone").expect("tone"));
    assert!(learned_at < tone_at, "sorted among the local guidelines like the real file: {sys}");
    assert!(!learned.exists(), "nothing written");
    // The check is apart from the automation's own evals, and never its baseline.
    let ev = e.evals_view("vote").await.expect("view");
    assert!(ev.latest.is_none() && ev.history.is_empty() && !ev.running);
    assert!(matches!(e.accept_evals(&set.id, "me").await, Err(EngineError::Conflict(_))));
    assert_eq!(e.proposal_check(&pid).await.expect("view").latest.map(|s| s.id), Some(set.id.clone()));
    // A real run now never sees the rule.
    h.exec.push_json(ok());
    let run = settle(e, &e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts").id).await;
    assert!(run.context.candidate_rule.is_none());
    assert!(!h.exec.requests().last().expect("request").system_prompt.contains(RULE));
    let audit = e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "proposal.checked" && a.detail["breaks"] == 1 && a.detail["flaky"] == 1));
    assert!(sent(&h.notes).is_empty(), "a check never notifies");
}

#[tokio::test]
async fn a_rule_checks_cost_counts_the_control_and_the_repeat_runs() {
    let h = harness(|r| write(r, "automations/vote/evals/a.yaml", "inputs: {}\nexpect: { summary: { includes: [ok] } }\n"));
    let e = &h.engine;
    let pid = proposal(e, RULE).await;
    let priced = |summary: &str, usd: f64| {
        Ok(ExecOutput { structured: Some(json!({ "summary": summary })), cost_usd: Some(usd), ..ExecOutput::default() })
    };
    // The control passes (0.1), the candidate fails (0.2), and its repeat fails again (0.4).
    h.exec.push(priced("ok", 0.1)).push(priced("nope", 0.2)).push(priced("nope", 0.4));
    let set = finished(e, &e.check_proposal(&pid, "me").await.expect("starts").id).await;
    assert!(set.results[0].repeat.is_some(), "the repeat is kept for the card");
    assert!(set.cost_usd.is_some_and(|c| (c - 0.7).abs() < 1e-9), "all three runs: {:?}", set.cost_usd);
}

#[tokio::test]
async fn a_check_is_refused_when_an_accept_would_be_and_stops_when_the_rule_changes() {
    let h = harness(|r| write(r, "automations/vote/evals/a.yaml", "inputs: {}\n"));
    let e = &h.engine;
    // Already in learned.md: an accept would be stale, so is a check.
    write(h.home.path(), "automations/vote/guidelines/learned.md", &format!("# Learned\n\n- {RULE}\n"));
    e.reload();
    let dup = proposal(e, RULE).await;
    assert!(e.proposal_check(&dup).await.expect("view").unavailable.is_some_and(|u| u.contains("an accept would be refused")));
    assert!(matches!(e.check_proposal(&dup, "me").await, Err(EngineError::Invalid(_))));
    // Decided proposals are not checked.
    let other = proposal(e, "Keep the vote to five lines.").await;
    e.reject_proposal(&other, None).await.expect("rejected");
    assert!(matches!(e.check_proposal(&other, "me").await, Err(EngineError::Conflict(_))));
    // learned.md edited before the check gets to it: nothing runs. (Written
    // synchronously, so it lands before the check's first await: an async
    // rule edit raced the check under load. The rule-only case is pinned by
    // `evals::tests::a_check_stops_when_the_rule_its_status_or_learned_md_changes`.)
    let p = proposal(e, "Say what you checked first.").await;
    e.reject_proposal(&dup, None).await.expect("out of the way");
    let set = e.check_proposal(&p, "me").await.expect("starts");
    write(h.home.path(), "automations/vote/guidelines/learned.md", "# Learned\n\n- Name the checks first.\n");
    assert!(e.store().set_proposal_rule(&p, "Say what you checked, then vote.").await.expect("edited"));
    let set = finished(e, &set.id).await;
    assert_eq!(set.status, SetStatus::Stopped);
    assert!(set.results[0].problem.as_deref().is_some_and(|x| x.contains("changed while it ran")) && set.results[0].verdict.is_none());
    assert!(h.exec.requests().is_empty(), "nothing ran");
    // No evals at all.
    std::fs::remove_dir_all(h.home.path().join("automations/vote/evals")).expect("rm");
    assert!(e.proposal_check(&p).await.expect("view").unavailable.is_some_and(|u| u.contains("no evals")));
}

#[tokio::test]
async fn a_change_that_waited_for_a_check_runs_its_evals_after() {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "automations/vote/automation.yaml", "name: Vote\nevals: on_change\n");
    write(r, "automations/vote/evals/a.yaml", "inputs: {}\n");
    let exec = ScriptedExecutor::new();
    for _ in 0..4 {
        exec.push_json(json!({ "summary": "s" }));
    }
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .evals_on_change(true)
        .build()
        .expect("engine");
    let pid = proposal(&e, RULE).await;
    let check = e.check_proposal(&pid, "me").await.expect("starts");
    // The change arrives while the check holds the lock: its set cannot start yet.
    e.evals_on_change().await;
    assert!(e.store().list_eval_sets("vote", 5).await.expect("sets").is_empty());
    finished(&e, &check.id).await;
    let mut sets = vec![];
    for _ in 0..3000 {
        sets = e.store().list_eval_sets("vote", 5).await.expect("sets");
        if !sets.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(sets.len(), 1, "run once the check ended");
    finished(&e, &sets[0].id).await;
}

#[tokio::test]
async fn eval_runs_never_count_toward_a_soft_limit() {
    let h = harness(|r| {
        write(r, "automations/vote/automation.yaml", &format!("{VOTE}executor: {{ type: claude }}\nlimits:\n  cost: {{ soft: 0.10 }}\n"))
    });
    let e = &h.engine;
    for days in 1..=4 {
        let start = chrono::Utc::now() - chrono::Duration::days(days);
        let mut r = settle_free_run(start);
        r.eval = Some("set".into());
        r.kind = hangar_core::model::RunKind::Eval;
        e.store().save_run(r).await.expect("run");
    }
    e.check_limits("vote").await;
    assert!(sent(&h.notes).is_empty(), "{:?}", sent(&h.notes));
    assert!(e.store().suggestions(Some("vote"), &[]).await.expect("suggestions").is_empty());
    let report = e.automation_health("vote").await;
    let c = report.checks.iter().find(|c| c.id == "limits:cost").expect("check");
    assert_eq!((c.status, c.detail.as_str()), (CheckStatus::Pass, "0 of its last 0 measured runs over $0.10"));
}

/// A finished, costly run of the vote automation.
fn settle_free_run(start: chrono::DateTime<chrono::Utc>) -> hangar_core::model::Run {
    hangar_core::model::Run {
        id: hangar_core::model::new_id(),
        automation_id: "vote".into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: "Vote".into(),
        status: RunStatus::Succeeded,
        closure: Closure::Closed,
        summary: None,
        error: None,
        inputs: json!({}),
        event: None,
        findings: vec![],
        cost_usd: Some(2.0),
        agent: Some(Agent::Claude),
        model: None,
        tokens: None,
        steps: vec![],
        deadline: None,
        context: Default::default(),
        created_at: start,
        started_at: Some(start),
        finished_at: Some(start + chrono::Duration::minutes(5)),
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
    }
}
