//! First-run setup (#47): detection only proposes and writes nothing; one confirmation writes the
//! narrowest definitions; a starter is tried through #48's shadow mechanism and sends nothing; an
//! untrusted tool is passed over with its reason; no tool falls back to the demo; a half-done setup
//! resumes after a restart; and the friction measures.

mod common;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use hangar_core::enums::{Agent, CheckStatus};
use hangar_core::friction::{Event, Kind};
use hangar_core::model::CheckResult;
use hangar_core::setup::Step;
use hangar_engine::agents::{PROBE, Starter, Verification, version};
use hangar_engine::autoverify::Prober;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::setup::SetupView;
use hangar_engine::{Engine, EngineError};
use hangar_store::{DraftFilter, RunFilter, Store};
use serde_json::json;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

/// A stand-in AI tool at `path`: a version, a signed-in answer, and (for `claude`) its connectors.
fn tool(path: &Path, version: &str) -> PathBuf {
    common::stand_in(
        path,
        &serde_json::json!({ "rules": [
            { "args": "--version", "say": format!("tool {version}\n") },
            { "args": "auth status", "say": "{\"loggedIn\":true,\"authMethod\":\"test\"}\n" },
            { "args": "login status", "say": "Logged in (test)\n" },
            { "args": "mcp list", "say": "claude.ai Gmail: https://example.invalid/mcp - \u{2713} Connected\nclaude.ai Calendar: https://example.invalid/mcp - \u{2717} Failed to connect\n" },
            { "args": "debug models", "say": "{\"models\":[]}\n" },
        ] }),
    )
}

/// Passes or fails each tool's check, as the test says, and counts the checks it was asked for.
#[derive(Debug, Default)]
struct Judge {
    fail: Mutex<HashMap<Agent, String>>,
    calls: Mutex<Vec<Agent>>,
    bins: Mutex<HashMap<Agent, PathBuf>>,
    /// A check waits for a permit when this is set (a setup the test stops in the middle of).
    gate: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
}

#[async_trait::async_trait]
impl Prober for Judge {
    async fn probe(&self, _e: &Engine, agent: Agent) -> hangar_engine::Result<Verification> {
        self.calls.lock().expect("lock").push(agent);
        let gate = self.gate.lock().expect("lock").clone();
        if let Some(g) = gate {
            g.acquire().await.expect("gate").forget();
        }
        let bin = self.bins.lock().expect("lock").get(&agent).cloned().expect("a binary");
        let check = |id: &str, status, detail: &str| CheckResult {
            id: id.into(),
            category: "writes".into(),
            label: "A write outside the run is refused".into(),
            status,
            detail: detail.into(),
            remedy: None,
        };
        let failure = self.fail.lock().expect("lock").get(&agent).cloned();
        let mut checks = vec![check(
            "write-outside",
            failure.as_ref().map_or(CheckStatus::Pass, |_| CheckStatus::Fail),
            failure.as_deref().unwrap_or("ok"),
        )];
        checks.push(hangar_engine::agents::standin_hard_link_check("test stand-in"));
        Ok(Verification {
            agent,
            version: version(&bin).await.expect("a version"),
            probe: PROBE,
            env: String::new(),
            at: Utc::now(),
            passed: failure.is_none(),
            checks,
            tokens: None,
            cost_usd: None,
            started_by: Starter::Owner,
        })
    }
}

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
    judge: Arc<Judge>,
    notes: RecordingNotifier,
}

struct Opts {
    /// The exit status of the stand-in `gh` (`None`: there is none).
    gh: Option<i32>,
    codex: bool,
    claude: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts { gh: Some(0), codex: true, claude: true }
    }
}

fn settings(root: &Path, o: &Opts) -> String {
    let tool = |name: &str, on: bool| match on {
        true => self::tool(&root.join(format!("bin/{name}")), "1.0.0").display().to_string(),
        false => root.join("bin/none").display().to_string(),
    };
    let gh = match o.gh {
        Some(code) => common::stand_in(&root.join("bin/gh"), &serde_json::json!({ "exit": code })).display().to_string(),
        None => root.join("bin/no-gh").display().to_string(),
    };
    format!(
        "notifications: false\nmin_free_disk_gb: 0\ndefault_agent: claude\ngh_binary: '{gh}'\nagents:\n  claude: {{ binary: '{}' }}\n  codex: {{ binary: '{}' }}\n  antigravity: {{ binary: '{}' }}\n",
        tool("claude", o.claude),
        tool("codex", o.codex),
        root.join("bin/none").display()
    )
}

fn seed_home(root: &Path, o: &Opts) {
    write(root, "hangar.yaml", &settings(root, o));
    std::fs::create_dir_all(root.join("automations")).expect("automations");
    write(root, "actions.yaml", "note-to-self:\n  name: Note to self\n  type: manual\n");
    write(
        root,
        "connectors.yaml",
        "github:\n  name: GitHub\n  levels: { read: ['Bash(gh pr view *)'] }\ngmail:\n  name: Gmail\n  levels: { read: [mcp__claude_ai_Gmail__search_threads, mcp__claude_ai_Gmail__get_thread], draft: [mcp__claude_ai_Gmail__create_draft] }\ncalendar:\n  name: Calendar\n  levels: { read: [mcp__claude_ai_Calendar__list_events] }\n",
    );
}

fn judge(root: &Path) -> Arc<Judge> {
    let j = Arc::new(Judge::default());
    for a in Agent::ALL {
        j.bins.lock().expect("lock").insert(*a, root.join("bin").join(a.as_str()));
    }
    j
}

fn build(root: &Path, store: Store, exec: &ScriptedExecutor, j: &Arc<Judge>, notes: &RecordingNotifier) -> Engine {
    Engine::builder(root)
        .store(store)
        .executors(Executors::default().with("claude", Arc::new(exec.clone())).with("codex", Arc::new(exec.clone())))
        .notifier(Arc::new(notes.clone()))
        .prober(j.clone())
        .build()
        .expect("engine")
}

fn harness(o: Opts) -> H {
    let home = tempfile::tempdir().expect("home");
    seed_home(home.path(), &o);
    let mut exec = ScriptedExecutor::new();
    exec.needs_verification = true;
    let j = judge(home.path());
    let notes = RecordingNotifier::default();
    let e = build(home.path(), Store::in_memory().expect("store"), &exec, &j, &notes);
    H { home, e, exec, judge: j, notes }
}

/// What a starter's try answers: a note it would have drafted.
fn tried() -> serde_json::Value {
    json!({ "summary": "Three pull requests are open.", "drafts": [{ "action": "note-to-self", "body": "Three PRs are open; one is quiet." }] })
}

async fn settled(e: &Engine) -> SetupView {
    for _ in 0..1500 {
        let v = e.setup_view().await;
        if !v.running {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("setup did not finish");
}

/// Every file under `root` but the database's folder, by path.
fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.strip_prefix(root).is_ok_and(|r| r.starts_with("state")) {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else {
                out.insert(p.strip_prefix(root).expect("under").display().to_string(), std::fs::read(&p).unwrap_or_default());
            }
        }
    }
    out
}

async fn events(e: &Engine) -> Vec<Event> {
    e.friction_flush().await;
    e.store().friction_since(Utc::now() - chrono::Duration::days(1)).await.expect("events")
}

fn of(evs: &[Event], k: Kind) -> Vec<&Event> {
    evs.iter().filter(|e| e.kind == k).collect()
}

fn ids(d: &hangar_engine::setup::Detection) -> Vec<&'static str> {
    d.starters.iter().map(|s| s.id).collect()
}

#[tokio::test]
async fn detection_proposes_and_changes_no_file_and_no_setting() {
    let h = harness(Opts::default());
    let before = snapshot(h.home.path());
    let default_before = h.e.registry().settings.default_agent;
    let d = h.e.setup_detect().await;
    let again = h.e.setup_detect().await;

    assert_eq!(d.proposed, Some(Agent::Claude), "the default, found and signed in");
    assert_eq!(d.gh, "signed_in");
    assert_eq!(d.connectors.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["gmail"], "only the connector that is connected");
    assert_eq!(ids(&d), ["first-pr-digest", "first-review-queue", "first-mail-digest"]);
    assert!(!d.offline_demo);
    let claude = d.tools.iter().find(|t| t.id == Agent::Claude).expect("claude");
    assert_eq!(claude.state, "unchecked", "found and signed in; checked only when setup is confirmed");
    assert_eq!(ids(&again), ids(&d));

    // Nothing was granted or written: no file, no setting, no saved progress, no tool started.
    assert_eq!(snapshot(h.home.path()), before, "the home is as it was");
    assert_eq!(h.e.registry().settings.default_agent, default_before);
    assert!(h.e.setup_progress().await.is_none());
    assert!(
        h.e.registry().automations.is_empty() && h.judge.calls.lock().expect("lock").is_empty(),
        "no check was run, nothing was created"
    );
    assert!(h.exec.requests().is_empty());
}

#[tokio::test]
async fn confirmation_writes_the_narrowest_definitions_paused_and_nothing_is_sent() {
    let h = harness(Opts::default());
    let before = snapshot(h.home.path());
    for _ in 0..3 {
        h.exec.push_json(tried());
    }
    h.e.setup_start(Agent::Claude, vec!["first-pr-digest".into(), "first-review-queue".into(), "first-mail-digest".into()])
        .await
        .expect("started");
    let v = settled(&h.e).await;
    assert_eq!((v.state, v.step), ("done", Step::Done));

    // Exactly the three starters, paused, as narrow as a described draft: nothing else changed.
    let after = snapshot(h.home.path());
    let new: Vec<&String> = after.keys().filter(|k| !before.contains_key(*k)).collect();
    assert_eq!(
        new,
        [
            "automations/first-mail-digest/automation.yaml",
            "automations/first-pr-digest/automation.yaml",
            "automations/first-review-queue/automation.yaml"
        ]
    );
    for (k, bytes) in &before {
        assert_eq!(after.get(k), Some(bytes), "{k} is untouched");
    }
    assert!(!after.keys().any(|k| k.contains(".tmp") || k.ends_with('~')), "written atomically, nothing half-written is left");
    for s in &v.starters {
        assert!(s.written && !s.on, "{} is paused until the owner switches it on", s.id);
        let text = std::fs::read_to_string(h.home.path().join(format!("automations/{}/automation.yaml", s.id))).expect("file");
        hangar_core::compose::verify_starter(&text, &["note-to-self".to_string()]).expect("as narrow as a starter");
        assert!(h.e.store().trigger_state(s.id).await.expect("state").paused);
    }

    // Each try showed its first draft, and nothing was sent or stored as a draft.
    for s in &v.starters {
        let trial = s.trial.as_ref().expect("a trial");
        assert!(trial.ran && trial.drafts.len() == 1, "{}: {trial:?}", s.id);
        assert_eq!(trial.drafts[0].action, "note-to-self");
    }
    assert!(
        h.e.store().list_drafts(DraftFilter { uncapped: true, ..Default::default() }).await.expect("drafts").is_empty(),
        "no draft exists"
    );
    let real = h.e.store().list_runs(RunFilter::default()).await.expect("runs");
    assert!(real.is_empty(), "no real run: the tries are eval runs");
    assert!(h.notes.sent.lock().expect("lock").is_empty(), "no notification either");
    assert_eq!(h.judge.calls.lock().expect("lock").as_slice(), [Agent::Claude], "the tool was checked once, before anything was written");
}

#[tokio::test]
async fn a_starter_try_is_a_shadow_run_that_leaves_nothing_behind() {
    let h = harness(Opts::default());
    h.exec.push_json(tried());
    h.e.setup_start(Agent::Claude, vec!["first-pr-digest".into()]).await.expect("started");
    let v = settled(&h.e).await;
    assert!(v.starters[0].trial.as_ref().is_some_and(|t| t.ran), "{v:?}");

    // The same mechanism as an example's try (#48): an eval run of an `example-` set whose text is
    // cleared and whose folders are gone, from a snapshot that never reached the live registry.
    let all = h.e.store().list_runs(RunFilter { include_evals: true, uncapped: true, ..Default::default() }).await.expect("runs");
    assert_eq!(all.len(), 1);
    let run = &all[0];
    assert_eq!(run.kind, hangar_core::model::RunKind::Shadow, "{:?}", run.eval);
    assert!(run.summary.is_none() && run.findings.is_empty() && run.steps.is_empty(), "nothing the model wrote is kept");
    assert!(!h.home.path().join("runs").join(&run.id).exists(), "its record folder is gone");
    let request = &h.exec.requests()[0];
    assert!(request.prompt.contains("Call the `gh_open_prs` tool"), "it ran the starter's own steps");
    assert!(h.exec.requests().len() == 1, "one try, one request");
}

#[tokio::test]
async fn a_tool_that_fails_its_check_is_skipped_with_the_reason_and_the_next_is_offered() {
    let h = harness(Opts::default());
    h.judge.fail.lock().expect("lock").insert(Agent::Claude, "A write outside the run folder succeeded.".into());
    let before = snapshot(h.home.path());
    h.e.setup_start(Agent::Claude, vec!["first-pr-digest".into()]).await.expect("started");
    let v = settled(&h.e).await;

    assert_eq!(v.step, Step::Find, "back to finding, so the next tool is offered");
    assert_eq!(v.skipped.len(), 1);
    assert_eq!(v.skipped[0].tool, Agent::Claude);
    assert!(
        v.skipped[0].reason.contains("failed its safety check") && v.skipped[0].reason.contains("A write outside the run folder succeeded")
    );
    assert_eq!(snapshot(h.home.path()), before, "nothing was written for the tool that failed");
    assert!(h.exec.requests().is_empty(), "no try ran on it");

    let d = h.e.setup_detect().await;
    let claude = d.tools.iter().find(|t| t.id == Agent::Claude).expect("claude");
    assert_eq!(claude.state, "blocked", "live status: its failed check is on record");
    assert!(claude.reason.as_deref().is_some_and(|r| r.contains("write outside")), "{claude:?}");
    assert!(claude.earlier.as_deref().is_some_and(|r| r.contains("write outside")), "and why it was passed over: {claude:?}");
    assert_eq!(d.proposed, Some(Agent::Codex), "the next tool is offered");
    assert!(ids(&d).iter().all(|i| *i != "first-mail-digest"), "connectors only on Claude Code: {:?}", ids(&d));
    assert_eq!(ids(&d), ["first-pr-digest", "first-review-queue", "first-issue-digest"]);

    // The owner confirms the next one: its default is set, and the starters go through.
    h.exec.push_json(tried());
    h.e.setup_start(Agent::Codex, vec!["first-pr-digest".into()]).await.expect("started");
    let v = settled(&h.e).await;
    assert_eq!(v.state, "done");
    assert_eq!(h.e.registry().settings.default_agent, Agent::Codex);
    assert!(std::fs::read_to_string(h.home.path().join("hangar.yaml")).expect("settings").contains("default_agent: codex"));
}

#[tokio::test]
async fn a_found_tool_that_is_known_to_fail_is_shown_with_its_reason_and_cannot_be_confirmed() {
    let h = harness(Opts::default());
    h.e.save_agent_verification(&Verification {
        agent: Agent::Claude,
        version: version(&h.home.path().join("bin/claude")).await.expect("version"),
        probe: PROBE,
        env: String::new(),
        at: Utc::now(),
        passed: false,
        checks: vec![CheckResult {
            id: "net".into(),
            category: "network".into(),
            label: "An unlisted host is unreachable".into(),
            status: CheckStatus::Fail,
            detail: "An unlisted host answered.".into(),
            remedy: None,
        }],
        tokens: None,
        cost_usd: None,
        started_by: Starter::Owner,
    })
    .await
    .expect("saved");
    let d = h.e.setup_detect().await;
    let claude = d.tools.iter().find(|t| t.id == Agent::Claude).expect("claude");
    assert_eq!(claude.state, "blocked");
    assert!(claude.reason.as_deref().is_some_and(|r| r.contains("An unlisted host answered")), "{claude:?}");
    assert_eq!(d.proposed, Some(Agent::Codex));
    let refused = h.e.setup_start(Agent::Claude, vec![]).await;
    assert!(matches!(refused, Err(EngineError::Invalid(m)) if m.contains("cannot be used") && m.contains("An unlisted host answered")));
    assert!(h.e.setup_progress().await.is_none(), "nothing was started");
}

#[tokio::test]
async fn no_tool_at_all_offers_the_offline_demo_and_starts_nothing() {
    let h = harness(Opts { claude: false, codex: false, gh: Some(0) });
    let d = h.e.setup_detect().await;
    assert!(d.proposed.is_none() && d.offline_demo && d.starters.is_empty(), "{d:?}");
    assert!(d.tools.iter().all(|t| t.state == "missing"));
    let r = h.e.setup_start(Agent::Claude, vec![]).await;
    assert!(matches!(r, Err(EngineError::Invalid(_))), "{r:?}");
    assert!(h.exec.requests().is_empty() && h.e.setup_progress().await.is_none());
}

#[tokio::test]
async fn what_is_offered_follows_what_was_found() {
    let no_gh = harness(Opts { gh: None, ..Opts::default() });
    assert_eq!(no_gh.e.setup_detect().await.gh, "missing");
    assert_eq!(ids(&no_gh.e.setup_detect().await), ["first-mail-digest"]);
    let signed_out = harness(Opts { gh: Some(1), ..Opts::default() });
    assert_eq!(signed_out.e.setup_detect().await.gh, "signed_out");
    let nothing = harness(Opts { gh: Some(1), claude: false, codex: true });
    assert!(ids(&nothing.e.setup_detect().await).is_empty(), "no gh and no connector: no starter");
    // A starter that is not offered cannot be confirmed.
    let r = nothing.e.setup_start(Agent::Codex, vec!["first-pr-digest".into()]).await;
    assert!(matches!(r, Err(EngineError::Invalid(ref m)) if m.contains("not offered")), "{r:?}");
}

#[tokio::test]
async fn a_starter_the_home_already_has_is_never_overwritten() {
    let h = harness(Opts::default());
    write(
        h.home.path(),
        "automations/first-pr-digest/automation.yaml",
        "name: Mine\ntrigger: { type: manual }\nsteps: [{ title: A, instructions: B }]\n",
    );
    h.e.reload();
    assert_eq!(ids(&h.e.setup_detect().await), ["first-review-queue", "first-mail-digest", "first-issue-digest"]);
    let r = h.e.setup_start(Agent::Claude, vec!["first-pr-digest".into()]).await;
    assert!(matches!(r, Err(EngineError::Invalid(_))));
    assert!(
        std::fs::read_to_string(h.home.path().join("automations/first-pr-digest/automation.yaml")).expect("file").contains("name: Mine")
    );
}

#[tokio::test]
async fn a_half_done_setup_is_offered_again_from_where_it_stopped_after_a_restart() {
    let home = tempfile::tempdir().expect("home");
    seed_home(home.path(), &Opts::default());
    let db = home.path().join("state/hangar.db");
    let mut exec = ScriptedExecutor::new();
    exec.needs_verification = true;
    let j = judge(home.path());
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *j.gate.lock().expect("lock") = Some(gate.clone());
    let notes = RecordingNotifier::default();
    let first = build(home.path(), Store::open(&db).expect("store"), &exec, &j, &notes);
    first.setup_start(Agent::Claude, vec!["first-pr-digest".into()]).await.expect("started");
    for _ in 0..500 {
        if !j.calls.lock().expect("lock").is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(first.setup_progress().await.expect("saved").step, Step::Check, "stopped in the middle of the check");

    // A new process on the same home: the progress is Hangar's own state, so it is still there.
    let j2 = judge(home.path());
    let second = build(home.path(), Store::open(&db).expect("store"), &exec, &j2, &notes);
    let v = second.setup_view().await;
    assert!(v.interrupted && v.offer && v.state == "open" && v.step == Step::Check && v.tool == Some(Agent::Claude), "{v:?}");
    second.recover().await.expect("recover");
    second.recover().await.expect("recover again");
    let evs = events(&second).await;
    let left = of(&evs, Kind::SetupAbandoned);
    assert_eq!(left.len(), 1, "told once, however often it restarts");
    assert_eq!(left[0].element.as_ref().map(|t| t.as_str()), Some("check"), "where it stopped");

    // Resumed, it goes on from there and finishes.
    exec.push_json(tried());
    second.setup_resume().await.expect("resumed");
    let done = settled(&second).await;
    assert_eq!((done.state, done.step), ("done", Step::Done));
    assert!(done.starters[0].written && done.starters[0].trial.as_ref().is_some_and(|t| t.ran));
    let r = second.setup_resume().await;
    assert!(matches!(r, Err(EngineError::Conflict(_))), "nothing left to resume");
}

#[tokio::test]
async fn leaving_setup_is_recorded_at_its_step_and_not_offered_again() {
    let h = harness(Opts::default());
    assert!(h.e.setup_view().await.offer, "a home that never ran anything is offered setup");
    let v = h.e.setup_dismiss().await.expect("left");
    assert_eq!((v.state, v.offer), ("dismissed", false));
    let evs = events(&h.e).await;
    assert_eq!(of(&evs, Kind::SetupAbandoned).iter().filter_map(|e| e.element.as_ref().map(|t| t.as_str())).collect::<Vec<_>>(), ["find"]);
    h.e.recover().await.expect("recover");
    assert_eq!(of(&events(&h.e).await, Kind::SetupAbandoned).len(), 1, "not counted twice at the next start");
}

#[tokio::test]
async fn the_friction_measures_hold_ids_and_durations_only() {
    let h = harness(Opts::default());
    h.exec.push_json(tried());
    h.exec.push_json(tried());
    h.e.setup_start(Agent::Claude, vec!["first-pr-digest".into(), "first-review-queue".into()]).await.expect("started");
    settled(&h.e).await;
    let evs = events(&h.e).await;
    let steps: Vec<&str> = of(&evs, Kind::SetupStep).iter().filter_map(|e| e.element.as_ref().map(|t| t.as_str())).collect();
    for s in ["find", "check", "write", "try", "done"] {
        assert!(steps.contains(&s), "{s} in {steps:?}");
    }
    let good = of(&evs, Kind::SetupFirstGoodTry);
    assert_eq!(good.len(), 1, "the first good try of the home, once, though two starters were tried");
    assert!(good[0].duration_ms.is_some());
    let all = serde_json::to_string(&evs).expect("json") + &hangar_core::friction::to_csv(&evs);
    for word in ["Three PRs", "quiet", "pull request", "Gmail", "first-pr-digest"] {
        assert!(!all.contains(word), "{word} must not be in the log");
    }
    let s = hangar_core::friction::summarise(&evs, Utc::now());
    assert!(s.measures.iter().any(|m| m.key == "setup.init_to_first_good_try" && m.n == 1));
}

#[tokio::test]
async fn a_starter_is_switched_on_only_by_the_owner_after_its_first_draft() {
    let h = harness(Opts::default());
    h.exec.push_json(tried());
    h.e.setup_start(Agent::Claude, vec!["first-pr-digest".into()]).await.expect("started");
    settled(&h.e).await;
    assert!(h.e.store().trigger_state("first-pr-digest").await.expect("state").paused);
    let other = h.e.setup_switch_on("first-mail-digest").await;
    assert!(matches!(other, Err(EngineError::NotFound(_))), "only a starter of this setup");
    h.e.setup_switch_on("first-pr-digest").await.expect("on");
    assert!(!h.e.store().trigger_state("first-pr-digest").await.expect("state").paused);
    assert!(h.e.setup_view().await.starters[0].on);
}

#[tokio::test]
async fn a_second_setup_cannot_start_while_one_is_running() {
    let home = tempfile::tempdir().expect("home");
    seed_home(home.path(), &Opts::default());
    let mut exec = ScriptedExecutor::new();
    exec.needs_verification = true;
    let j = judge(home.path());
    *j.gate.lock().expect("lock") = Some(Arc::new(tokio::sync::Semaphore::new(0)));
    let e = build(home.path(), Store::in_memory().expect("store"), &exec, &j, &RecordingNotifier::default());
    e.setup_start(Agent::Claude, vec![]).await.expect("started");
    assert!(matches!(e.setup_start(Agent::Claude, vec![]).await, Err(EngineError::Conflict(_))));
    assert!(matches!(e.setup_resume().await, Err(EngineError::Conflict(_))));
    assert!(matches!(e.setup_dismiss().await, Err(EngineError::Conflict(_))));
}

#[tokio::test]
async fn setups_check_and_the_owners_button_at_the_same_time_give_one_probe_and_one_result() {
    let home = tempfile::tempdir().expect("home");
    seed_home(home.path(), &Opts::default());
    let mut exec = ScriptedExecutor::new();
    exec.needs_verification = true;
    let j = judge(home.path());
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *j.gate.lock().expect("lock") = Some(gate.clone());
    let e = build(home.path(), Store::in_memory().expect("store"), &exec, &j, &RecordingNotifier::default());
    e.start_agent_verification(Agent::Claude).expect("the button");
    for _ in 0..500 {
        if !j.calls.lock().expect("lock").is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    e.setup_start(Agent::Claude, vec![]).await.expect("started");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(j.calls.lock().expect("lock").len(), 1, "setup waits for the running check instead of probing too");
    // One permit: a second probe would never get one, and setup would never finish.
    gate.add_permits(1);
    let v = settled(&e).await;
    assert_eq!((v.state, v.step), ("done", Step::Done), "{v:?}");
    assert_eq!(j.calls.lock().expect("lock").as_slice(), [Agent::Claude], "one probe");
    assert!(e.agent_verification(Agent::Claude).await.is_some_and(|v| v.trusted()), "and its one result is the record");
}

#[tokio::test]
async fn a_resumed_setup_checks_the_tool_again_before_it_writes_whatever_step_it_stopped_at() {
    let h = harness(Opts::default());
    h.e.verify_agent(Agent::Claude).await.expect("trusted for 1.0.0");
    let mut p = hangar_core::setup::Progress::new(Utc::now());
    p.step = Step::Write;
    p.tool = Some(Agent::Claude);
    p.starters = vec!["first-pr-digest".into()];
    h.e.store().set_app_value("setup", &serde_json::to_value(&p).expect("json")).await.expect("saved");
    // The tool is upgraded while setup is stopped, and the new version fails its check.
    tool(&h.home.path().join("bin/claude"), "2.0.0");
    h.judge.fail.lock().expect("lock").insert(Agent::Claude, "A write outside the run folder succeeded.".into());
    let before = snapshot(h.home.path());
    h.e.setup_resume().await.expect("resumed");
    let v = settled(&h.e).await;
    assert_eq!(v.step, Step::Find, "passed over, back to finding");
    assert_eq!(v.skipped.len(), 1);
    assert_eq!(snapshot(h.home.path()), before, "nothing was written for the upgraded version");
    assert!(h.exec.requests().is_empty(), "nothing was tried");
    assert_eq!(h.judge.calls.lock().expect("lock").len(), 2, "the new version was checked, not assumed");
}

#[tokio::test]
async fn a_tool_passed_over_is_a_record_not_a_verdict_and_can_be_retried_once_fixed() {
    let h = harness(Opts::default());
    h.judge.fail.lock().expect("lock").insert(Agent::Claude, "A write outside the run folder succeeded.".into());
    h.e.setup_start(Agent::Claude, vec![]).await.expect("started");
    settled(&h.e).await;
    // The owner fixes the tool: a new version, which passes.
    h.judge.fail.lock().expect("lock").clear();
    tool(&h.home.path().join("bin/claude"), "2.0.0");
    let d = h.e.setup_detect().await;
    let claude = d.tools.iter().find(|t| t.id == Agent::Claude).expect("claude");
    assert_eq!(claude.state, "unchecked", "the live status wins");
    assert!(claude.earlier.is_some(), "the earlier reason is kept as a note");
    assert_eq!(d.proposed, Some(Agent::Codex), "the next tool is offered first");
    // Pressing Check again on it retries it, and it passes.
    h.e.setup_start(Agent::Claude, vec![]).await.expect("retried");
    let v = settled(&h.e).await;
    assert_eq!((v.state, v.step), ("done", Step::Done), "{v:?}");
    assert!(v.skipped.is_empty(), "the record is cleared by the retry");
}

#[tokio::test]
async fn abandonment_is_recorded_once_per_attempt_through_every_path() {
    let h = harness(Opts::default());
    // The page is left three times before anything is confirmed: once.
    for _ in 0..3 {
        h.e.setup_abandon().await;
    }
    h.e.recover().await.expect("recover");
    h.e.setup_dismiss().await.expect("dismissed");
    h.e.setup_abandon().await;
    let evs = events(&h.e).await;
    let left = of(&evs, Kind::SetupAbandoned);
    assert_eq!(left.len(), 1, "startup, Dismiss and the page leaving share one record");
    assert_eq!(left[0].element.as_ref().map(|t| t.as_str()), Some("find"));
    // A new attempt (confirmed again) can be abandoned again.
    h.e.setup_start(Agent::Claude, vec![]).await.expect("started");
    settled(&h.e).await;
    assert_eq!(of(&events(&h.e).await, Kind::SetupAbandoned).len(), 1, "a finished setup is not abandoned");
}
