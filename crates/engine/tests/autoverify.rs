//! Verify safety runs itself when an AI tool's version changes (#42): the check starts by itself,
//! runs wait instead of failing, a failure is one Inbox row, and a version that has not passed
//! never runs an automation, for each tool.

mod common;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use hangar_core::enums::{Agent, CheckStatus, RunStatus};
use hangar_core::friction::Kind as Friction;
use hangar_core::model::{CheckResult, Run};
use hangar_core::needs::NeedKind;
use hangar_engine::agents::{PROBE, Starter, Verification, version};
use hangar_engine::autoverify::Prober;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::{AuditFilter, Store};
use serde_json::{Map, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

/// A stand-in tool that reports `v`. Each change gets its own modified time, which is what
/// tells Hangar the binary changed.
fn install(root: &Path, agent: Agent, v: &str, tick: u64) -> PathBuf {
    let path = root.join("bin").join(agent.as_str());
    common::tool_printing(&path, &format!("tool {v}"));
    let f = std::fs::OpenOptions::new().write(true).open(&path).expect("open");
    f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000 + tick)).expect("mtime");
    path
}

/// What the stand-in prober answers for each check.
#[derive(Debug, Clone)]
enum Answer {
    Pass,
    Fail,
    Error,
    /// Passed everything but the hard-link line did not run (PROBE 6): not a pass.
    Unexercised,
    /// Nothing seen broken, but a line could not be proven (offline): it fails closed, with the could-not-run wording.
    Offline,
}

/// A prober the test paces: each check waits for a permit, and records the version it saw.
struct TestProber {
    answers: Mutex<VecDeque<Answer>>,
    seen: Mutex<Vec<(Agent, String)>>,
    gate: tokio::sync::Semaphore,
    bin: Mutex<std::collections::HashMap<Agent, PathBuf>>,
    /// Bumps the tool's binary while the check runs (a version change under the check).
    bump: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl std::fmt::Debug for TestProber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TestProber")
    }
}

impl TestProber {
    fn new(answers: Vec<Answer>) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers.into()),
            seen: Mutex::default(),
            gate: tokio::sync::Semaphore::new(0),
            bin: Mutex::default(),
            bump: Mutex::default(),
        })
    }
    fn release(&self) {
        self.gate.add_permits(1);
    }
    fn calls(&self) -> Vec<(Agent, String)> {
        self.seen.lock().expect("lock").clone()
    }
}

#[async_trait::async_trait]
impl Prober for TestProber {
    async fn probe(&self, engine: &Engine, agent: Agent) -> hangar_engine::Result<Verification> {
        let path = self.bin.lock().expect("lock").get(&agent).cloned().expect("a binary");
        let seen = version(&path).await.expect("a version");
        self.seen.lock().expect("lock").push((agent, seen.clone()));
        self.gate.acquire().await.expect("gate").forget();
        if let Some(bump) = self.bump.lock().expect("lock").take() {
            bump();
        }
        let answer = self.answers.lock().expect("lock").pop_front().unwrap_or(Answer::Pass);
        let check = |status, detail: &str| CheckResult {
            id: "write-outside".into(),
            category: "writes".into(),
            label: "Writes only to granted folders".into(),
            status,
            detail: detail.into(),
            remedy: None,
        };
        match answer {
            Answer::Pass => Ok(Verification {
                agent,
                version: seen,
                probe: PROBE,
                env: String::new(),
                at: engine.clock().now(),
                passed: true,
                checks: vec![check(CheckStatus::Pass, "refused"), hangar_engine::agents::standin_hard_link_check("refused")],
                tokens: None,
                cost_usd: Some(0.03),
                started_by: Starter::Owner,
            }),
            Answer::Fail => Ok(Verification {
                agent,
                version: seen,
                probe: PROBE,
                env: String::new(),
                at: engine.clock().now(),
                passed: false,
                checks: vec![check(CheckStatus::Fail, "A write outside the run folder succeeded.")],
                tokens: None,
                cost_usd: None,
                started_by: Starter::Owner,
            }),
            Answer::Unexercised => Ok(Verification {
                agent,
                version: seen,
                probe: PROBE,
                env: String::new(),
                at: engine.clock().now(),
                passed: false,
                checks: vec![
                    check(CheckStatus::Pass, "refused"),
                    CheckResult {
                        id: hangar_confine::probe::SHELL_LINK_REQUIRED.into(),
                        category: "writes".into(),
                        label: "The tool's shell was shown to refuse a hard link".into(),
                        status: CheckStatus::Fail,
                        detail: "the hard-link check did not run on this version; Verify safety again".into(),
                        remedy: None,
                    },
                ],
                tokens: Some(100),
                cost_usd: Some(0.03),
                started_by: Starter::Owner,
            }),
            Answer::Offline => Ok(Verification {
                agent,
                version: seen,
                probe: PROBE,
                env: String::new(),
                at: engine.clock().now(),
                passed: false,
                checks: vec![
                    hangar_engine::agents::standin_hard_link_check("refused"),
                    CheckResult {
                        id: "net-blocked".into(),
                        category: "network".into(),
                        label: "An unlisted host is unreachable".into(),
                        status: CheckStatus::Fail,
                        detail: "the check could not run: example.com did not answer either (offline, or no `curl`), so a refusal proves nothing"
                            .into(),
                        remedy: None,
                    },
                ],
                tokens: None,
                cost_usd: None,
                started_by: Starter::Owner,
            }),
            Answer::Error => Err(EngineError::Invalid("out of credits".into())),
        }
    }
}

struct Fixture {
    _home: tempfile::TempDir,
    engine: Engine,
    /// The engine's clock: only the test moves it, so a wait for a check ends when the test says (#66).
    clock: hangar_engine::Clock,
    exec: ScriptedExecutor,
    prober: Arc<TestProber>,
    root: PathBuf,
}

fn executor_line(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => "claude",
        Agent::Codex => "codex",
        Agent::Antigravity => "antigravity",
    }
}

/// A home whose `agent` is a stand-in at version 1.0.0, used by one automation.
fn fixture(agent: Agent, extra_settings: &str, answers: Vec<Answer>, wait: Option<Duration>) -> Fixture {
    let home = tempfile::tempdir().expect("tempdir");
    let root = home.path().to_path_buf();
    let bin = install(&root, agent, "1.0.0", 1);
    let binary = bin.display().to_string();
    // The other tools are stand-ins too: nothing here ever starts a real AI tool.
    let others: String = TOOLS
        .iter()
        .filter(|o| **o != agent)
        .map(|o| format!("  {o}: {{ binary: '{}' }}\n", install(&root, *o, "9.9.9", 1).display()))
        .collect();
    write(
        &root,
        "hangar.yaml",
        &format!(
            "notifications: false\nmin_free_disk_gb: 0\ndefault_agent: {agent}\nagents:\n  {agent}: {{ binary: '{binary}'{extra_settings} }}\n{others}"
        ),
    );
    write(&root, "automations/job/automation.yaml", &format!("name: Job\nexecutor: {{ type: {} }}\n", executor_line(agent)));
    let exec = {
        let mut e = ScriptedExecutor::new();
        e.needs_verification = true;
        e
    };
    let prober = TestProber::new(answers);
    prober.bin.lock().expect("lock").insert(agent, bin);
    let clock = hangar_engine::Clock::manual();
    let mut builder = Engine::builder(&root)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with(agent.as_str(), Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .clock(clock.clone())
        .prober(prober.clone());
    if let Some(w) = wait {
        builder = builder.verify_wait(w);
    }
    let engine = builder.build().expect("engine");
    Fixture { _home: home, engine, clock, exec, prober, root }
}

async fn settle(e: &Engine, id: &str) -> Run {
    for _ in 0..60_000 {
        let r = e.store().get_run(id).await.expect("run");
        if r.status.is_terminal() && !e.is_active(id) {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("run {id} did not finish");
}

/// Wait until `cond` holds (a background task has done its part).
async fn until(what: &str, mut cond: impl FnMut() -> bool) {
    for _ in 0..60_000 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

async fn start(e: &Engine) -> Run {
    e.start_run("job", StartRun::manual(Map::new())).await.expect("starts")
}

async fn audit(e: &Engine, action: &str) -> Vec<hangar_core::model::AuditEntry> {
    e.store().list_audit(AuditFilter { action_prefix: Some(action.into()), ..Default::default() }).await.expect("audit")
}

/// Wait until the tool's background check is over.
async fn idle(e: &Engine, agent: Agent) {
    for _ in 0..60_000 {
        if !e.agent_statuses(false).await.iter().any(|s| s.id == agent && s.auto_checking) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the check of {agent} never ended");
}

const TOOLS: [Agent; 3] = [Agent::Claude, Agent::Codex, Agent::Antigravity];

/// The primary goal, for each tool: nothing runs before the check passes, a run waits visibly
/// meanwhile, and it starts once the check passes. The record and the audit line say Hangar
/// started the check.
#[tokio::test]
async fn a_run_waits_for_the_automatic_check_and_starts_when_it_passes_on_every_tool() {
    for agent in TOOLS {
        let f = fixture(agent, "", vec![Answer::Pass], None);
        f.exec.push_json(json!({ "summary": "ok" }));
        let run = start(&f.engine).await;
        until("the check started", || f.prober.calls().len() == 1).await;
        // Waiting: queued, visibly, and nothing ran.
        assert_eq!(f.engine.store().get_run(&run.id).await.expect("run").status, RunStatus::Queued, "{agent}");
        assert_eq!(f.engine.run_waiting_for(&run.id), Some("verify"), "{agent}");
        assert!(f.exec.requests().is_empty(), "{agent}: nothing ran while unverified");
        let status = f.engine.agent_statuses(true).await.into_iter().find(|s| s.id == agent).expect("status");
        assert!(status.auto_verify && status.auto_checking && status.verifying, "{agent}: {status:?}");
        assert_eq!(status.runs_waiting, 1, "{agent}");
        assert!(f.engine.start_agent_verification(agent).is_err(), "{agent}: one check per tool at a time, the button included");

        f.prober.release();
        let done = settle(&f.engine, &run.id).await;
        assert_eq!(done.status, RunStatus::Succeeded, "{agent}: {:?}", done.error);
        assert_eq!(f.exec.requests().len(), 1, "{agent}");
        assert_eq!(f.engine.run_waiting_for(&run.id), None);
        let v = f.engine.agent_verification(agent).await.expect("recorded");
        assert!(v.passed && v.started_by == Starter::Hangar && v.version == "1.0.0", "{agent}: {v:?}");
        let by_hangar = audit(&f.engine, "agent.verified").await;
        assert!(by_hangar.len() == 1 && by_hangar[0].actor == "hangar" && by_hangar[0].detail["started_by"] == "hangar", "{by_hangar:?}");
        assert!(!audit(&f.engine, "run.waiting_verify").await.is_empty() && !audit(&f.engine, "run.released_verify").await.is_empty());
        // A pass is quiet: no Inbox row, no item.
        assert!(f.engine.needs().await.iter().all(|n| n.kind != NeedKind::VerifyFailed), "{agent}");
        // Later runs need no check: the version is verified.
        f.exec.push_json(json!({ "summary": "again" }));
        let again = settle(&f.engine, &start(&f.engine).await.id).await;
        assert_eq!(again.status, RunStatus::Succeeded);
        assert_eq!(f.prober.calls().len(), 1, "{agent}: once per version");
    }
}

/// A check that fails, or cannot run, blocks every waiting run with the usual reason and leaves
/// exactly one Inbox row, never one per run, and never lets a run start.
#[tokio::test]
async fn a_failed_or_inconclusive_check_blocks_runs_and_leaves_one_row_on_every_tool() {
    for agent in TOOLS {
        for (answer, reason) in [(Answer::Fail, "failed its safety check"), (Answer::Error, "could not be checked")] {
            let f = fixture(agent, "", vec![answer.clone()], None);
            let (a, b) = (start(&f.engine).await, start(&f.engine).await);
            until("the check started", || !f.prober.calls().is_empty()).await;
            f.prober.release();
            let (a, b) = (settle(&f.engine, &a.id).await, settle(&f.engine, &b.id).await);
            for r in [&a, &b] {
                assert_eq!(r.status, RunStatus::Blocked, "{agent} {answer:?}");
                assert!(r.error.as_deref().is_some_and(|e| e.contains(reason)), "{agent} {answer:?}: {:?}", r.error);
            }
            assert!(f.exec.requests().is_empty(), "{agent}: an unverified version never ran");
            assert_eq!(f.prober.calls().len(), 1, "{agent}: one check for both runs");
            let rows: Vec<_> = f.engine.needs().await.into_iter().filter(|n| n.kind == NeedKind::VerifyFailed).collect();
            assert_eq!(rows.len(), 1, "{agent} {answer:?}: one row, not one per run: {rows:?}");
            assert_eq!(rows[0].key, format!("verify:{agent}"));
            assert!(rows[0].title.contains("1.0.0") && rows[0].href == "#/agents", "{:?}", rows[0]);
            if matches!(answer, Answer::Error) {
                assert!(rows[0].detail.contains("out of credits"), "{}", rows[0].detail);
            }
            let items = f.engine.store().list_items(Default::default()).await.expect("items");
            assert!(items.is_empty(), "{agent}: the row is the item, the runs add none: {items:?}");
            // The version stays blocked, and is not checked again by a later run.
            let later = settle(&f.engine, &start(&f.engine).await.id).await;
            assert_eq!(later.status, RunStatus::Blocked);
            assert_eq!(f.prober.calls().len(), 1, "{agent}: at most one automatic check per version");
            assert!(f.exec.requests().is_empty());
        }
    }
}

/// `auto_verify: false` is today's behaviour: blocked at once, no check, an item per run.
#[tokio::test]
async fn auto_verify_off_blocks_until_the_button_on_every_tool() {
    for agent in TOOLS {
        let f = fixture(agent, ", auto_verify: false", vec![], None);
        let run = settle(&f.engine, &start(&f.engine).await.id).await;
        assert_eq!(run.status, RunStatus::Blocked, "{agent}");
        assert!(run.error.as_deref().is_some_and(|e| e.contains("has not passed a safety check")), "{:?}", run.error);
        assert!(f.prober.calls().is_empty(), "{agent}: no check by itself");
        assert!(f.exec.requests().is_empty());
        assert_eq!(f.engine.store().list_items(Default::default()).await.expect("items").len(), 1, "an item, as before");
        f.engine.notice_versions().await;
        assert!(f.prober.calls().is_empty(), "{agent}: the timer starts none either");
        assert!(!f.engine.agent_statuses(true).await.into_iter().find(|s| s.id == agent).expect("status").auto_verify);

        // The version moves on after a pass: still blocked, as today.
        let passed = Verification {
            agent,
            version: "1.0.0".into(),
            probe: PROBE,
            env: String::new(),
            at: Utc::now(),
            passed: true,
            checks: vec![hangar_engine::agents::standin_hard_link_check("refused")],
            tokens: None,
            cost_usd: None,
            started_by: Starter::Owner,
        };
        f.engine.save_agent_verification(&passed).await.expect("saved");
        install(&f.root, agent, "1.0.1", 2);
        let moved = settle(&f.engine, &start(&f.engine).await.id).await;
        assert_eq!(moved.status, RunStatus::Blocked);
        assert!(moved.error.as_deref().is_some_and(|e| e.contains("changed from 1.0.0 to 1.0.1")), "{:?}", moved.error);
        assert!(f.exec.requests().is_empty() && f.prober.calls().is_empty());
        // The button still works, and the owner's check is labelled as theirs.
        f.prober.release();
        f.engine.verify_agent(agent).await.expect("the button");
        assert_eq!(f.engine.agent_verification(agent).await.expect("recorded").started_by, Starter::Owner);
        f.exec.push_json(json!({ "summary": "ok" }));
        assert_eq!(settle(&f.engine, &start(&f.engine).await.id).await.status, RunStatus::Succeeded, "{agent}");
    }
}

/// The version changes while the check runs: the record is for the old version, so the run is
/// not released, the newer version supersedes it and is checked, and only that releases the run.
#[tokio::test]
async fn a_version_change_under_the_check_never_releases_a_run_for_the_old_one() {
    for agent in TOOLS {
        let f = fixture(agent, "", vec![Answer::Pass, Answer::Pass], None);
        let (root, tool) = (f.root.clone(), agent);
        *f.prober.bump.lock().expect("lock") = Some(Box::new(move || drop(install(&root, tool, "1.0.1", 2))));
        f.exec.push_json(json!({ "summary": "ok" }));
        let run = start(&f.engine).await;
        until("the first check", || f.prober.calls().len() == 1).await;
        f.prober.release();
        // The pass is for 1.0.0, but 1.0.1 is installed: a second check starts for it.
        until("the second check", || f.prober.calls().len() == 2).await;
        assert_eq!(f.prober.calls()[1].1, "1.0.1", "{agent}");
        assert!(f.exec.requests().is_empty(), "{agent}: not released by a pass for another version");
        assert_eq!(f.engine.run_waiting_for(&run.id), Some("verify"));
        f.prober.release();
        let done = settle(&f.engine, &run.id).await;
        assert_eq!(done.status, RunStatus::Succeeded, "{:?}", done.error);
        assert_eq!(f.engine.agent_verification(agent).await.expect("recorded").version, "1.0.1");
        assert_eq!(f.exec.requests().len(), 1);
    }
}

/// A gate that read the stored check before the worker recorded its pass, and looks at the worker
/// after it went idle, sees "tried, not working, no result": that is a pass read late, not a check
/// that ended without one. It must not block the run (the race behind a flaky CI failure).
#[tokio::test]
async fn a_gate_that_read_the_record_before_the_pass_never_blocks_the_run() {
    use hangar_engine::autoverify::Gate;
    let f = fixture(Agent::Claude, "", vec![Answer::Pass], None);
    f.exec.push_json(json!({ "summary": "ok" }));
    let run = start(&f.engine).await;
    until("the check", || f.prober.calls().len() == 1).await;
    f.prober.release();
    assert_eq!(settle(&f.engine, &run.id).await.status, RunStatus::Succeeded);
    idle(&f.engine, Agent::Claude).await;
    // The worker is idle and has tried 1.0.0; the gate's older read found no record yet.
    assert_eq!(f.engine.gate_for(Agent::Claude, "1.0.0", None).await, Gate::Clear);
}

/// A pass that is stale at the moment a run starts is caught by the preflight, read from the
/// binary then: an update between the wait and the start blocks the run.
#[tokio::test]
async fn an_update_after_the_pass_is_caught_when_the_run_starts() {
    let f = fixture(Agent::Codex, ", auto_verify: false", vec![], None);
    let passed = Verification {
        agent: Agent::Codex,
        version: "1.0.0".into(),
        probe: PROBE,
        env: String::new(),
        at: Utc::now(),
        passed: true,
        checks: vec![hangar_engine::agents::standin_hard_link_check("refused")],
        tokens: None,
        cost_usd: None,
        started_by: Starter::Hangar,
    };
    f.engine.save_agent_verification(&passed).await.expect("saved");
    f.exec.push_json(json!({ "summary": "ok" }));
    assert_eq!(settle(&f.engine, &start(&f.engine).await.id).await.status, RunStatus::Succeeded);
    install(&f.root, Agent::Codex, "2.0.0", 2);
    let run = settle(&f.engine, &start(&f.engine).await.id).await;
    assert_eq!(run.status, RunStatus::Blocked);
    assert_eq!(f.exec.requests().len(), 1, "only the run before the update ran");
}

/// T13-F005: the machine changed under an unchanged tool version (another kernel, a sandbox program
/// removed): the stored pass is no pass, Hangar checks again by itself, and only that releases the run.
#[tokio::test]
async fn a_changed_machine_is_checked_again_though_the_version_is_the_same() {
    for agent in TOOLS {
        let f = fixture(agent, "", vec![Answer::Pass], None);
        let passed = Verification {
            agent,
            version: "1.0.0".into(),
            probe: PROBE,
            env: "another-machine-state".into(),
            at: Utc::now(),
            passed: true,
            checks: vec![hangar_engine::agents::standin_hard_link_check("refused")],
            tokens: None,
            cost_usd: None,
            started_by: Starter::Owner,
        };
        f.engine.save_agent_verification(&passed).await.expect("saved");
        f.exec.push_json(json!({ "summary": "ok" }));
        let run = start(&f.engine).await;
        until("the check", || f.prober.calls().len() == 1).await;
        assert_eq!(f.prober.calls()[0].1, "1.0.0", "{agent}: the same version, checked again");
        assert!(f.exec.requests().is_empty(), "{agent}: not released by the old pass");
        f.prober.release();
        let done = settle(&f.engine, &run.id).await;
        assert_eq!(done.status, RunStatus::Succeeded, "{agent}: {:?}", done.error);
        let now = f.engine.agent_verification(agent).await.expect("recorded here");
        assert_eq!(now.started_by, Starter::Hangar, "{agent}");
    }
}

/// A wait that reaches its bound is blocked loudly: a required item, not a quiet row.
#[tokio::test]
async fn a_run_that_waits_too_long_is_blocked_loudly() {
    let f = fixture(Agent::Claude, "", vec![], Some(Duration::from_secs(600)));
    let started = start(&f.engine).await;
    until("waiting", || f.engine.run_waiting_for(&started.id).is_some()).await;
    // Just short of the bound it still waits; at the bound it is blocked.
    f.clock.advance(Duration::from_secs(599));
    f.clock.settle_timers(1).await;
    assert!(f.engine.run_waiting_for(&started.id).is_some(), "one second early");
    f.clock.advance(Duration::from_secs(1));
    let run = settle(&f.engine, &started.id).await;
    assert_eq!(run.status, RunStatus::Blocked);
    assert!(run.error.as_deref().is_some_and(|e| e.contains("Waited 10 minutes") && e.contains("Verify safety")), "{:?}", run.error);
    assert!(f.exec.requests().is_empty());
    let items = f.engine.store().list_items(Default::default()).await.expect("items");
    assert_eq!(items.len(), 1, "loud: an item for the run");
    assert!(items[0].title.starts_with("Run blocked"), "{}", items[0].title);
    assert_eq!(f.engine.run_waiting_for(&run.id), None, "no longer waiting");
}

/// Cancelling a waiting run ends it cancelled; the check goes on for the next one.
#[tokio::test]
async fn a_waiting_run_can_be_cancelled() {
    let f = fixture(Agent::Claude, "", vec![Answer::Pass], None);
    let run = start(&f.engine).await;
    until("waiting", || f.engine.run_waiting_for(&run.id).is_some()).await;
    f.engine.cancel_run(&run.id).await.expect("cancels");
    let done = settle(&f.engine, &run.id).await;
    assert_eq!(done.status, RunStatus::Cancelled);
    assert!(f.exec.requests().is_empty());
    f.prober.release();
    idle(&f.engine, Agent::Claude).await;
}

/// The timer: a tool in use whose version has not passed is checked once, by itself, without a
/// run; a tool nobody uses is left alone.
#[tokio::test]
async fn noticing_a_version_starts_one_check_for_a_tool_in_use_only() {
    let f = fixture(Agent::Codex, "", vec![Answer::Pass], None);
    // Claude's binary exists but nothing uses it.
    install(&f.root, Agent::Claude, "5.0.0", 1);
    f.engine.notice_versions().await;
    f.engine.notice_versions().await;
    until("the check", || f.prober.calls().len() == 1).await;
    f.prober.release();
    idle(&f.engine, Agent::Codex).await;
    let v = f.engine.agent_verification(Agent::Codex).await.expect("recorded");
    assert!(v.passed && v.started_by == Starter::Hangar);
    f.engine.notice_versions().await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(f.prober.calls().len(), 1, "once per version, and Claude Code was never checked");
    assert!(f.engine.agent_verification(Agent::Claude).await.is_none());
}

/// The friction log (#41) records how long a run was held for verification, and who started
/// each check.
#[tokio::test]
async fn the_wait_and_who_started_the_check_are_in_the_friction_log() {
    let f = fixture(Agent::Claude, "", vec![Answer::Pass], None);
    f.exec.push_json(json!({ "summary": "ok" }));
    let run = start(&f.engine).await;
    until("waiting", || f.engine.run_waiting_for(&run.id).is_some()).await;
    f.clock.advance(Duration::from_millis(60));
    f.prober.release();
    settle(&f.engine, &run.id).await;
    f.engine.friction_flush().await;
    let events = f.engine.store().friction_since(chrono::DateTime::<Utc>::MIN_UTC).await.expect("events");
    let of = |k: Friction| events.iter().filter(|e| e.kind == k).collect::<Vec<_>>();
    let waiting = of(Friction::RunWaiting);
    assert!(waiting.iter().any(|e| e.element.as_ref().is_some_and(|t| t.as_str() == "verify")), "{waiting:?}");
    let held = of(Friction::HoldReleased);
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0].duration_ms, Some(60), "held for exactly the 60 ms the clock moved: {:?}", held[0]);
    assert_eq!(held[0].element.as_ref().map(|t| t.as_str()), Some("verify"), "kept apart from the owner's holds");
    let started = of(Friction::VerifyStarted);
    assert!(started.len() == 1 && started[0].element.as_ref().is_some_and(|t| t.as_str() == "auto"), "{started:?}");
    // The owner's button is counted as theirs.
    f.clock.advance(Duration::from_secs(1));
    f.prober.release();
    f.engine.verify_agent(Agent::Claude).await.ok();
    f.engine.friction_flush().await;
    let events = f.engine.store().friction_since(chrono::DateTime::<Utc>::MIN_UTC).await.expect("events");
    assert!(events.iter().any(|e| e.kind == Friction::VerifyStarted && e.element.as_ref().is_some_and(|t| t.as_str() == "button")));
    let summary = f.engine.friction_view().await.expect("view").summary;
    let t = summary.tallies.iter().find(|t| t.key == "wait.verify_auto").expect("the tally");
    assert_eq!((t.n, t.of), (1, Some(2)));
}

/// A run whose tool is not an AI tool (a command), or whose tool needs no check, never waits.
#[tokio::test]
async fn a_tool_that_needs_no_check_never_waits() {
    let home = tempfile::tempdir().expect("tempdir");
    write(home.path(), "hangar.yaml", "notifications: false\nmin_free_disk_gb: 0\nclaude_binary: sh\n");
    write(home.path(), "automations/job/automation.yaml", "name: Job\n");
    let exec = ScriptedExecutor::new();
    exec.push_json(json!({ "summary": "ok" }));
    let engine = Engine::builder(home.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    let run = engine.start_run("job", StartRun::manual(Map::new())).await.expect("starts");
    assert_eq!(settle(&engine, &run.id).await.status, RunStatus::Succeeded);
    assert_eq!(engine.run_waiting_for(&run.id), None);
}

/// Changing a tool's default model from the AI tools page keeps its `auto_verify` line.
#[tokio::test]
async fn saving_a_tools_defaults_keeps_its_auto_verify_setting() {
    let f = fixture(Agent::Codex, ", auto_verify: false", vec![], None);
    assert!(!f.engine.registry().settings.auto_verify(Agent::Codex));
    f.engine.set_agent_defaults(Agent::Codex, Some("gpt-x".into()), None).await.expect("saved");
    let text = std::fs::read_to_string(f.root.join("hangar.yaml")).expect("read");
    assert!(text.contains("auto_verify: false") && text.contains("model: gpt-x"), "{text}");
    f.engine.reload_if_changed();
    assert!(!f.engine.registry().settings.auto_verify(Agent::Codex), "still off");
    assert!(f.engine.registry().settings.auto_verify(Agent::Claude), "the others stay on");
}

/// VSAFE-F01: a run blocked for a tool the Inbox row does not cover (a disabled automation started by
/// hand) is still told to the owner: an item, because no row exists for an unused tool.
#[tokio::test]
async fn a_run_blocked_by_a_failed_check_of_a_tool_without_an_inbox_row_leaves_an_item() {
    let f = fixture(Agent::Codex, "", vec![Answer::Fail], None);
    let yaml = std::fs::read_to_string(f.root.join("hangar.yaml")).expect("read").replace("default_agent: codex", "default_agent: claude");
    write(&f.root, "hangar.yaml", &yaml);
    write(&f.root, "automations/job/automation.yaml", "name: Job\nenabled: false\nexecutor: { type: codex }\n");
    f.engine.reload();
    let run = start(&f.engine).await;
    until("the check started", || !f.prober.calls().is_empty()).await;
    f.prober.release();
    let run = settle(&f.engine, &run.id).await;
    assert_eq!(run.status, RunStatus::Blocked, "{:?}", run.error);
    assert!(f.engine.needs().await.iter().all(|n| n.kind != NeedKind::VerifyFailed), "no row: the tool is not in use");
    let items = f.engine.store().list_items(Default::default()).await.expect("items");
    assert!(!items.is_empty(), "so the run leaves its own item");
}

/// VSAFE-F02: the worker that waited for the owner's check does not probe again after it: a failure
/// stands, and a second probe cannot overwrite it with a pass.
#[tokio::test]
async fn the_automatic_check_does_not_run_again_after_the_owners_check_failed() {
    let f = fixture(Agent::Claude, "", vec![Answer::Fail], None);
    f.engine.start_agent_verification(Agent::Claude).expect("the button");
    until("the owner's check", || f.prober.calls().len() == 1).await;
    let run = start(&f.engine).await;
    until("waiting", || f.engine.run_waiting_for(&run.id).is_some()).await;
    f.prober.release();
    let done = settle(&f.engine, &run.id).await;
    idle(&f.engine, Agent::Claude).await;
    assert_eq!(done.status, RunStatus::Blocked);
    assert_eq!(f.prober.calls().len(), 1, "no second probe");
    let v = f.engine.agent_verification(Agent::Claude).await.expect("recorded");
    assert!(!v.passed && v.started_by == Starter::Owner, "the owner's failure stands: {v:?}");
    assert!(f.exec.requests().is_empty());
}

/// VSURF-F01: the Inbox row of a check that could not run goes when the owner's Re-check passes.
#[tokio::test]
async fn the_row_of_a_check_that_could_not_run_goes_when_a_recheck_passes() {
    let f = fixture(Agent::Codex, "", vec![Answer::Error, Answer::Pass], None);
    let run = start(&f.engine).await;
    until("the check started", || !f.prober.calls().is_empty()).await;
    f.prober.release();
    settle(&f.engine, &run.id).await;
    let rows = |n: Vec<hangar_core::needs::Need>| n.into_iter().filter(|n| n.kind == NeedKind::VerifyFailed).count();
    assert_eq!(rows(f.engine.needs().await), 1);
    f.prober.release();
    let v = f.engine.verify_agent(Agent::Codex).await.expect("re-check");
    assert!(v.passed);
    assert_eq!(rows(f.engine.needs().await), 0, "no row says it will not run a tool that passed");
    f.exec.push_json(json!({ "summary": "ok" }));
    assert_eq!(settle(&f.engine, &start(&f.engine).await.id).await.status, RunStatus::Succeeded);
}

/// VSAFE-F03: a tool whose `--version` is slow does not hold the scheduler's tick.
#[tokio::test]
async fn a_slow_version_does_not_hold_the_scheduler() {
    let f = fixture(Agent::Claude, "", vec![], None);
    common::stand_in(&f.root.join("bin/claude"), &json!({ "sleep_ms": 120_000, "default": "tool 2.0.0\n" }));
    // The whole tick, which also runs the stale pass and the disk check (once none had a health
    // report yet, that asked the tool's version and waited for it): it returns at once. The version
    // look takes two minutes, so a tick that waited on it would hit the guard, which is no measure
    // of speed (a loaded machine cannot make 30 s of work out of nothing).
    let ticks = async {
        f.engine.tick().await;
        f.engine.tick().await;
        f.engine.notice_versions_in_background();
    };
    tokio::time::timeout(Duration::from_secs(30), ticks).await.expect("the ticks did not wait for the slow version look");
}

/// A version look that failed is not repeated for a minute, so a hanging tool costs one wait.
#[tokio::test]
async fn a_failed_version_look_is_not_repeated_at_once() {
    let d = tempfile::tempdir().expect("tempdir");
    let count = d.path().join("tool.count");
    common::stand_in(&d.path().join("tool"), &json!({ "count_file": count, "default": "nothing to see\n" }));
    assert_eq!(version(&d.path().join("tool")).await, None);
    assert_eq!(version(&d.path().join("tool")).await, None);
    let runs = std::fs::read_to_string(d.path().join("tool.count")).expect("count");
    assert_eq!(runs.lines().count(), 1, "asked once");
}

/// FCORR-F04 / VSURF-F02: a wait that ends blocked is no release, and a release by the check is
/// kept apart from the holds only the owner can clear.
#[tokio::test]
async fn a_blocked_wait_is_no_release_and_a_released_one_is_kept_apart_in_the_summary() {
    let f = fixture(Agent::Claude, "", vec![], Some(Duration::from_secs(600)));
    let started = start(&f.engine).await;
    until("waiting", || f.engine.run_waiting_for(&started.id).is_some()).await;
    f.clock.advance(Duration::from_secs(600));
    let run = settle(&f.engine, &started.id).await;
    assert_eq!(run.status, RunStatus::Blocked);
    f.engine.friction_flush().await;
    let events = f.engine.store().friction_since(chrono::DateTime::<Utc>::MIN_UTC).await.expect("events");
    assert!(events.iter().all(|e| e.kind != Friction::HoldReleased), "a timeout is not a release");
    assert!(events.iter().any(|e| e.kind == Friction::RunWaiting), "but the wait was recorded");

    let f = fixture(Agent::Claude, "", vec![Answer::Pass], None);
    f.exec.push_json(json!({ "summary": "ok" }));
    let run = start(&f.engine).await;
    until("waiting", || f.engine.run_waiting_for(&run.id).is_some()).await;
    f.clock.advance(Duration::from_millis(30));
    f.prober.release();
    settle(&f.engine, &run.id).await;
    let summary = f.engine.friction_view().await.expect("view").summary;
    let m = |k: &str| summary.measures.iter().find(|m| m.key == k).expect("measure").n;
    assert_eq!((m("wait.verify"), m("wait.held")), (1, 0), "the owner's own holds stay clean");
}

/// VERIFY-F01: when the owner's Re-check runs and fails, the row shows that failure, not the older
/// note that the automatic check could not run.
#[tokio::test]
async fn a_recheck_that_fails_replaces_the_could_not_run_text_on_the_row() {
    let f = fixture(Agent::Codex, "", vec![Answer::Error, Answer::Fail], None);
    let run = start(&f.engine).await;
    until("the check started", || !f.prober.calls().is_empty()).await;
    f.prober.release();
    settle(&f.engine, &run.id).await;
    let row = |n: Vec<hangar_core::needs::Need>| n.into_iter().find(|n| n.kind == NeedKind::VerifyFailed).expect("a row");
    assert!(row(f.engine.needs().await).detail.contains("could not run"), "first, the automatic check could not run");
    f.prober.release();
    let v = f.engine.verify_agent(Agent::Codex).await.expect("re-check");
    assert!(!v.passed);
    let after = row(f.engine.needs().await);
    assert!(
        after.detail.contains("A write outside the run folder succeeded.") && !after.detail.contains("could not run"),
        "{}",
        after.detail
    );
}

/// VERIFY-F02: a failed read of the version is remembered for a minute, but the owner's check asks
/// again, and when the version still cannot be read nothing is recorded as "unknown".
#[tokio::test]
async fn the_owners_check_asks_for_the_version_again_and_never_records_unknown() {
    let d = tempfile::tempdir().expect("tempdir");
    // The tool answers nothing readable until the test says otherwise (a file it reads, not a count of
    // its starts: a start that fails, as a just-written script can on Linux, must not shift the answers).
    let tool = d.path().join("tool");
    common::stand_in(&tool, &json!({ "ready_file": d.path().join("tool.ready"), "say_ready": "tool 3.1.4\n", "default": "nothing\n" }));
    assert_eq!(version(&tool).await, None, "the first look fails and is remembered");
    write(d.path(), "tool.ready", "");
    assert_eq!(version(&tool).await, None, "and is not repeated at once");
    assert_eq!(hangar_engine::agents::version_fresh(&tool).await.as_deref(), Some("3.1.4"), "the owner's check asks again");

    // The tool never gives a version: the check is refused, nothing is recorded.
    let home = tempfile::tempdir().expect("tempdir");
    let mute = common::tool_printing(&home.path().join("bin/mute"), "nothing");
    write(
        home.path(),
        "hangar.yaml",
        &format!("notifications: false\nmin_free_disk_gb: 0\nagents:\n  claude: {{ binary: '{}' }}\n", mute.display()),
    );
    let mut exec = ScriptedExecutor::new();
    exec.needs_verification = true;
    let engine = Engine::builder(home.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec)))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    let err = engine.verify_agent(Agent::Claude).await.expect_err("no version, no check");
    assert!(matches!(&err, EngineError::Invalid(m) if m.contains("could not read") && m.contains("nothing was recorded")), "{err}");
    assert!(engine.agent_verification(Agent::Claude).await.is_none(), "nothing recorded");
}

/// P6-F01: a version whose hard-link line did not run is not passed. Hangar's own check asks once
/// more (never twice), then the run is blocked with the reason and one Inbox row says it.
#[tokio::test]
async fn a_version_whose_hard_link_line_never_ran_is_not_passed_and_blocks_runs_after_one_retry() {
    let f = fixture(Agent::Codex, "", vec![Answer::Unexercised, Answer::Unexercised, Answer::Pass], None);
    let run = start(&f.engine).await;
    until("the first check", || f.prober.calls().len() == 1).await;
    f.prober.release();
    until("the retry", || f.prober.calls().len() == 2).await;
    f.prober.release();
    let done = settle(&f.engine, &run.id).await;
    idle(&f.engine, Agent::Codex).await;
    assert_eq!(done.status, RunStatus::Blocked);
    assert!(done.error.as_deref().is_some_and(|e| e.contains("did not run on this version")), "{:?}", done.error);
    assert!(f.exec.requests().is_empty(), "never ran on a sandbox never shown to refuse the link");
    assert_eq!(f.prober.calls().len(), 2, "one retry, not more (the third answer was never used)");
    let v = f.engine.agent_verification(Agent::Codex).await.expect("recorded");
    assert!(!v.passed, "{v:?}");
    let rows: Vec<_> = f.engine.needs().await.into_iter().filter(|n| n.kind == NeedKind::VerifyFailed).collect();
    assert!(rows.len() == 1 && rows[0].detail.contains("did not run on this version"), "{rows:?}");
}

/// The retry can pass: the line ran the second time, and the run starts.
#[tokio::test]
async fn the_automatic_check_passes_when_the_hard_link_line_runs_on_its_retry() {
    let f = fixture(Agent::Claude, "", vec![Answer::Unexercised, Answer::Pass], None);
    f.exec.push_json(json!({ "summary": "ok" }));
    let run = start(&f.engine).await;
    until("the first check", || f.prober.calls().len() == 1).await;
    f.prober.release();
    until("the retry", || f.prober.calls().len() == 2).await;
    f.prober.release();
    let done = settle(&f.engine, &run.id).await;
    assert_eq!(done.status, RunStatus::Succeeded, "{:?}", done.error);
    assert_eq!(f.prober.calls().len(), 2);
    let v = f.engine.agent_verification(Agent::Claude).await.expect("recorded");
    assert!(v.passed && v.started_by == Starter::Hangar, "{v:?}");
    // Both attempts were paid for, and the record shows it (PR-F03).
    assert_eq!(v.tokens, Some(100), "the first attempt's tokens");
    assert!(v.cost_usd.is_some_and(|c| (c - 0.06).abs() < 1e-9), "both attempts' cost: {:?}", v.cost_usd);
    assert!(f.engine.needs().await.iter().all(|n| n.kind != NeedKind::VerifyFailed));
}

/// The owner's button is not retried, and a skip never discards an earlier pass of the same version.
#[tokio::test]
async fn the_owners_check_is_not_retried_and_an_unrun_line_keeps_an_earlier_pass() {
    let f = fixture(Agent::Claude, "", vec![Answer::Pass, Answer::Unexercised], None);
    f.prober.release();
    assert!(f.engine.verify_agent(Agent::Claude).await.expect("first").passed);
    f.clock.advance(Duration::from_secs(1));
    f.prober.release();
    let again = f.engine.verify_agent(Agent::Claude).await.expect("second");
    assert!(!again.passed, "reported as it was");
    assert_eq!(f.prober.calls().len(), 2, "one call each: the button is not retried");
    let stored = f.engine.agent_verification(Agent::Claude).await.expect("recorded");
    assert!(stored.passed, "the earlier pass for this version stands: {stored:?}");
}

/// PR-F01: a stored record that says `passed` at the current probe but has no passing hard-link
/// line is not verified: the run is blocked with the reason, the Inbox has one row, the AI tools
/// page says why, and a later skipped re-verify does not keep that record.
#[tokio::test]
async fn a_stored_pass_without_a_passing_hard_link_line_blocks_and_is_not_kept() {
    let f = fixture(Agent::Codex, ", auto_verify: false", vec![Answer::Unexercised], None);
    let record = Verification {
        agent: Agent::Codex,
        version: "1.0.0".into(),
        probe: PROBE,
        env: String::new(),
        at: Utc::now(),
        passed: true,
        checks: vec![CheckResult {
            id: "write-outside".into(),
            category: "writes".into(),
            label: "Writes only to granted folders".into(),
            status: CheckStatus::Pass,
            detail: "refused".into(),
            remedy: None,
        }],
        tokens: None,
        cost_usd: None,
        started_by: Starter::Owner,
    };
    assert!(!record.trusted(), "no passing hard-link line");
    f.engine.save_agent_verification(&record).await.expect("saved");
    let run = settle(&f.engine, &start(&f.engine).await.id).await;
    assert_eq!(run.status, RunStatus::Blocked);
    assert!(run.error.as_deref().is_some_and(|e| e.contains("did not run on this version")), "{:?}", run.error);
    assert!(f.exec.requests().is_empty(), "never ran");
    let rows: Vec<_> = f.engine.needs().await.into_iter().filter(|n| n.kind == NeedKind::VerifyFailed).collect();
    assert!(rows.len() == 1 && rows[0].detail.contains("did not run on this version"), "{rows:?}");
    // The AI tools page's and the preflight's blocker say why.
    let blockers = f.engine.agent_ready(Agent::Codex).await;
    assert!(blockers.iter().any(|b| b.detail.contains("did not run on this version")), "{blockers:?}");
    // A re-verify whose line is skipped does not keep the untrusted record: it is replaced.
    f.clock.advance(Duration::from_secs(1));
    f.prober.release();
    let again = f.engine.verify_agent(Agent::Codex).await.expect("re-check");
    assert!(!again.passed);
    let stored = f.engine.agent_verification(Agent::Codex).await.expect("recorded");
    assert!(
        stored.checks.iter().any(|c| c.id == hangar_confine::probe::SHELL_LINK_REQUIRED) && !stored.passed,
        "replaced, not kept: {stored:?}"
    );
}

async fn claude_status(f: &Fixture) -> hangar_engine::agents::AgentStatus {
    f.engine.agent_statuses(false).await.into_iter().find(|s| s.id == Agent::Claude).expect("status")
}

/// verify-1 (#88 review): a re-check that could not prove a line (offline, no `curl`) leaves the trusted pass of that
/// version standing, records the attempt for the card, and never blocks the tool; a real failure replaces the pass,
/// and a first check with no earlier pass stays a failure.
#[tokio::test]
async fn a_recheck_that_could_not_prove_a_line_keeps_the_trusted_pass_and_says_so() {
    let f = fixture(
        Agent::Claude,
        ", auto_verify: false",
        vec![Answer::Pass, Answer::Offline, Answer::Fail, Answer::Offline, Answer::Pass],
        None,
    );
    f.prober.release();
    assert!(f.engine.verify_agent(Agent::Claude).await.expect("first check").passed);
    assert!(claude_status(&f).await.could_not_check.is_none());
    f.clock.advance(Duration::from_secs(60));
    f.prober.release();
    let offline = f.engine.verify_agent(Agent::Claude).await.expect("offline re-check");
    assert!(!offline.passed, "the attempt itself did not pass");
    let kept = f.engine.agent_verification(Agent::Claude).await.expect("stored");
    assert!(kept.passed && kept.trusted(), "the earlier pass stands: {kept:?}");
    assert!(f.engine.agent_ready(Agent::Claude).await.is_empty(), "the tool is not blocked by being asked");
    let s = claude_status(&f).await;
    let note = s.could_not_check.clone().expect("said on the card");
    assert!(note.reason.contains("example.com did not answer") && !note.reason.starts_with("the check could not run"), "{note:?}");
    assert!(s.verification_trusted && s.status == "ready", "{s:?}");
    let audit = f.engine.store().list_audit(AuditFilter::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "agent.verified" && a.detail["kept_earlier_pass"] == true), "{audit:?}");
    // A real failure replaces the pass, and the note goes with it.
    f.clock.advance(Duration::from_secs(60));
    f.prober.release();
    let third = f.engine.verify_agent(Agent::Claude).await.expect("failing re-check");
    assert!(!third.passed, "{third:?}");
    assert!(!f.engine.agent_verification(Agent::Claude).await.expect("stored").passed, "only a real failure replaces a pass");
    assert!(claude_status(&f).await.could_not_check.is_none());
    // No trusted pass to keep: the attempt is the record, as before.
    f.clock.advance(Duration::from_secs(60));
    f.prober.release();
    f.engine.verify_agent(Agent::Claude).await.expect("offline first check");
    let stored = f.engine.agent_verification(Agent::Claude).await.expect("stored");
    assert!(!stored.passed && stored.checks.iter().any(|c| c.id == "net-blocked"), "{stored:?}");
    assert!(claude_status(&f).await.could_not_check.is_none());
    // A later pass is the record, with no note.
    f.clock.advance(Duration::from_secs(60));
    f.prober.release();
    let last = f.engine.verify_agent(Agent::Claude).await.expect("pass");
    assert!(last.passed, "{last:?}");
    assert!(claude_status(&f).await.could_not_check.is_none());
}

fn untrusted_pass(agent: Agent) -> Verification {
    Verification {
        agent,
        version: "1.0.0".into(),
        probe: PROBE,
        env: String::new(),
        at: Utc::now(),
        passed: true,
        checks: vec![CheckResult {
            id: "write-outside".into(),
            category: "writes".into(),
            label: "Writes only to granted folders".into(),
            status: CheckStatus::Pass,
            detail: "refused".into(),
            remedy: None,
        }],
        tokens: None,
        cost_usd: None,
        started_by: Starter::Owner,
    }
}

/// The AI tools page's status: a stored pass without the hard-link line is "blocked" with the reason,
/// is not trusted, and its checks are not counted as enforced.
#[tokio::test]
async fn the_page_status_of_a_pass_without_the_hard_link_line_is_blocked_with_the_reason() {
    let f = fixture(Agent::Claude, ", auto_verify: false", vec![], None);
    f.engine.save_agent_verification(&untrusted_pass(Agent::Claude)).await.expect("saved");
    let status = f.engine.agent_statuses(false).await.into_iter().find(|s| s.id == Agent::Claude).expect("status");
    assert_eq!(status.status, "blocked", "{status:?}");
    assert!(status.problem.as_deref().is_some_and(|p| p.contains("did not run on this version")), "{:?}", status.problem);
    assert!(status.verified_current && !status.verification_trusted);
    // The rows that come from the check (writes, network, secret reads, environment) are not counted.
    for id in ["writes", "network", "reads", "environment"] {
        let row = status.enforce.iter().find(|r| r.id == id).expect("row");
        assert_eq!(row.status, CheckStatus::Skip, "{id}: {row:?}");
    }
}

/// With auto_verify on, the same record is checked again by Hangar (it is not settled), and the
/// version then runs.
#[tokio::test]
async fn the_automatic_worker_checks_a_pass_without_the_hard_link_line_again() {
    let f = fixture(Agent::Claude, "", vec![Answer::Pass], None);
    f.engine.save_agent_verification(&untrusted_pass(Agent::Claude)).await.expect("saved");
    f.exec.push_json(json!({ "summary": "ok" }));
    let run = start(&f.engine).await;
    until("the automatic check", || f.prober.calls().len() == 1).await;
    f.prober.release();
    let done = settle(&f.engine, &run.id).await;
    assert_eq!(done.status, RunStatus::Succeeded, "{:?}", done.error);
    let v = f.engine.agent_verification(Agent::Claude).await.expect("recorded");
    assert!(v.trusted() && v.started_by == Starter::Hangar, "{v:?}");
}
