//! Grants an automation's runs never used (#14 slice 11): a connector level
//! above what its runs used is suggested lower; unused programs are noted.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Timelike, Utc};
use hangar_core::cap_tune::{Finding, Usage};
use hangar_core::enums::{AccessLevel, Closure, RunStatus, TriggerKind};
use hangar_core::model::{Run, RunContext, new_id};
use hangar_core::tune::SuggestionStatus;
use hangar_engine::executor::{Executors, ScriptedExecutor};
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

const CI: &str =
    "name: CI\nsteps:\n  - { title: Read the PRs }\ncapabilities:\n  connectors: { github: write }\n  tools: [jq, python3, gh]\n";

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
    notes: RecordingNotifier,
}

fn harness() -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(
        r,
        "connectors.yaml",
        "github:\n  name: GitHub\n  levels:\n    read: [\"Bash(gh pr view *)\"]\n    write: [\"Bash(gh pr comment *)\"]\n  hosts: [api.github.com]\n",
    );
    write(r, "automations/ci/automation.yaml", CI);
    let exec = ScriptedExecutor::new();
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

fn bash(cmd: &str) -> String {
    json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "name": "Bash", "input": { "command": cmd } }] } })
        .to_string()
}

/// One run whose transcript holds `lines`; `found`: it reports a finding.
async fn run(h: &H, lines: Vec<String>, found: bool) -> String {
    h.exec.push_transcript(lines);
    let findings = if found { json!([{ "title": "A new failure" }]) } else { json!([]) };
    h.exec.push_json(json!({ "summary": "s", "findings": findings }));
    let r = h.e.start_run("ci", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        let x = h.e.store().get_run(&r.id).await.expect("run");
        if x.status.is_terminal() && !h.e.is_active(&r.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    r.id
}

/// Twelve finished runs over six days that only read with gh (one found something).
async fn twelve(h: &H) {
    for i in 0..12 {
        // An hour back, but never across midnight (UTC or local): today's
        // runs must fall on the same day as the real run.
        let now = Utc::now();
        let since_midnight = |t: chrono::NaiveTime| chrono::Duration::seconds(i64::from(t.num_seconds_from_midnight()));
        let back = chrono::Duration::hours(1).min(since_midnight(now.time())).min(since_midnight(now.with_timezone(&chrono::Local).time()));
        let at = now - chrono::Duration::days((i % 6) as i64) - (back - chrono::Duration::seconds(1)).max(chrono::Duration::zero());
        let usage = Usage {
            programs: vec!["jq".into(), "python3".into(), "gh".into()],
            used_programs: vec!["gh".into()],
            connectors: [("github".to_string(), AccessLevel::Write)].into(),
            used_levels: [("github".to_string(), AccessLevel::Read)].into(),
            refused: vec![],
        };
        let finding = serde_json::from_value(json!({ "title": "A new failure" })).expect("finding");
        let r = Run {
            id: new_id(),
            automation_id: "ci".into(),
            case_id: None,
            trigger: TriggerKind::Schedule,
            title: "CI".into(),
            status: RunStatus::Succeeded,
            closure: Closure::Closed,
            summary: None,
            error: None,
            inputs: json!({}),
            event: None,
            findings: if i == 3 { vec![finding] } else { vec![] },
            cost_usd: None,
            agent: Some(hangar_core::enums::Agent::Claude),
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: RunContext { usage: Some(usage), ..Default::default() },
            created_at: at,
            started_at: Some(at),
            finished_at: Some(at),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
        };
        h.e.store().save_run(r).await.expect("save");
    }
}

#[tokio::test]
async fn a_level_its_runs_never_used_is_lowered_measured_and_undone() {
    let h = harness();
    let e = &h.e;
    // A real run records what it used, from its transcript.
    let id = run(&h, vec![bash("gh pr view 1 --json state | head -3")], false).await;
    let u = e.store().get_run(&id).await.expect("run").context.usage.expect("recorded at the end");
    assert_eq!((u.used_levels.get("github"), u.used_programs.as_slice()), (Some(&AccessLevel::Read), &["gh".to_string()][..]));
    twelve(&h).await;
    let made = e.suggest_grants("ci").await.expect("judged");
    assert_eq!(made.len(), 1);
    let s = &made[0];
    assert_eq!(
        (s.facet.as_str(), s.from.as_str(), s.to.as_str(), s.runs, s.days),
        ("capabilities.connectors.github", "write", "read", 13, 6)
    );
    let notes = e.grant_notes("ci").await.expect("notes");
    let names: Vec<(&str, bool)> = notes
        .iter()
        .filter_map(|f| if let Finding::Unused { program, wide, .. } = f { Some((program.as_str(), *wide)) } else { None })
        .collect();
    assert_eq!(names, [("jq", false), ("python3", true)], "gh was used; programs are only noted");
    // Change: one value, with the hash you saw.
    let dry = e.apply_suggestion(&s.id, None, true).await.expect("dry");
    assert!(
        dry.diff.contains("-   connectors: { github: write }") && dry.diff.contains("+   connectors: { github: read }"),
        "{}",
        dry.diff
    );
    e.apply_suggestion(&s.id, Some(&dry.hash), false).await.expect("applied");
    assert_eq!(e.registry().resolve("ci").expect("ci").connectors[0].level, AccessLevel::Read);
    // A later run is refused a write tool: counted, and you are told (once).
    let refused = json!({ "type": "result", "subtype": "success", "permission_denials": [{ "tool_name": "Bash", "tool_input": { "command": "gh pr comment 1 --body hi" } }] }).to_string();
    run(&h, vec![refused], false).await;
    let v = e.suggestion(&s.id).await.expect("view");
    assert_eq!(v.grant_measure, Some((1, 1)));
    // A refused outward tool is also a tripwire: the automation is held, loudly.
    assert!(e.store().trigger_state("ci").await.expect("state").tripped_by.is_some());
    let told = h.notes.sent.lock().map(|n| n.iter().filter(|(t, _)| t.contains("was refused github")).count()).unwrap_or(0);
    assert_eq!(told, 1, "once");
    // Undo puts the exact level back.
    e.undo_suggestion(&s.id).await.expect("undone");
    assert_eq!(std::fs::read_to_string(h.home.path().join("automations/ci/automation.yaml")).expect("file"), CI);
    // Released, the same older runs are not judged again: only runs since the change count.
    e.store().release_trip("ci", None).await.expect("released");
    assert!(
        e.grant_findings("ci").await.expect("judged").iter().all(|f| !matches!(f, Finding::Lower { .. })),
        "judged again only on runs since"
    );
}

#[tokio::test]
async fn nothing_is_judged_on_too_little_a_failure_or_a_grant_its_steps_name() {
    let h = harness();
    let e = &h.e;
    // Too few runs.
    for _ in 0..3 {
        run(&h, vec![bash("gh pr view 2")], true).await;
    }
    assert!(e.grant_findings("ci").await.expect("judged").is_empty());
    twelve(&h).await;
    assert!(!e.grant_findings("ci").await.expect("judged").is_empty());
    // A step that names the write tool: a path its runs have not taken yet.
    write(
        h.home.path(),
        "automations/ci/automation.yaml",
        &CI.replace("Read the PRs }", "Read the PRs, instructions: then gh pr comment on a new failure }"),
    );
    e.reload();
    assert!(!e.grant_findings("ci").await.expect("judged").iter().any(|f| matches!(f, Finding::Lower { .. })));
    write(h.home.path(), "automations/ci/automation.yaml", CI);
    e.reload();
    // One failed run in the window: nothing at all.
    h.exec.push(Err(hangar_engine::executor::ExecError::Spawn("boom".into())));
    let r = e.start_run("ci", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        if e.store().get_run(&r.id).await.expect("run").status.is_terminal() && !e.is_active(&r.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(e.grant_findings("ci").await.expect("judged").is_empty());
    assert!(matches!(e.grant_findings("nope").await, Err(EngineError::NotFound(_))));
}

#[tokio::test]
async fn a_pending_suggestion_goes_stale_when_its_ground_changes() {
    let h = harness();
    let e = &h.e;
    twelve(&h).await;
    // Held after a possible injection: stale, and nothing new while held.
    let first = e.suggest_grants("ci").await.expect("judged").remove(0);
    assert!(e.suggest_grants("ci").await.expect("again").is_empty(), "one open at a time");
    let runs = e.store().list_runs(Default::default()).await.expect("runs");
    e.store().trip("ci", &runs[0].id).await.expect("trip");
    let v = e.suggestion(&first.id).await.expect("view");
    assert!(v.suggestion.reason.as_deref().is_some_and(|r| r.contains("held")), "{:?}", v.suggestion.reason);
    assert!(e.suggest_grants("ci").await.expect("held").is_empty());
    e.store().release_trip("ci", None).await.expect("released");
    // A stop while it was being written: settled from the file at startup.
    let s = e.suggest_grants("ci").await.expect("judged").remove(0);
    assert!(e.store().transition_suggestion(&s.id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claim"));
    // A start leaves a claim younger than the grace to the process that made it; this one is taken as old.
    e.settle_applying_suggestions_older_than(std::time::Duration::ZERO).await;
    assert_eq!(e.store().get_suggestion(&s.id).await.expect("s").status, SuggestionStatus::Pending, "not written: waits again");
    // A later run used write: it no longer holds.
    let mut later = runs[0].clone();
    later.id = new_id();
    later.created_at = Utc::now();
    if let Some(u) = later.context.usage.as_mut() {
        u.used_levels.insert("github".into(), AccessLevel::Write);
    }
    e.store().save_run(later).await.expect("save");
    let v = e.suggestion(&s.id).await.expect("view");
    assert!(v.suggestion.reason.as_deref().is_some_and(|r| r.contains("higher level")), "{:?}", v.suggestion.reason);
    // You change the level yourself: stale too.
    let s = {
        e.store().list_runs(Default::default()).await.expect("runs");
        write(h.home.path(), "automations/ci/automation.yaml", &CI.replace("github: write", "github: read"));
        e.reload();
        s
    };
    assert_eq!(e.suggestion(&s.id).await.expect("view").suggestion.status, SuggestionStatus::Stale);
    assert!(e.grant_findings("ci").await.expect("judged").iter().all(|f| !matches!(f, Finding::Lower { .. })));
}

#[tokio::test]
async fn analyse_skip_stops_the_lower_level_and_the_notes() {
    let h = harness();
    let e = &h.e;
    twelve(&h).await;
    write(h.home.path(), "automations/ci/automation.yaml", &format!("{CI}analyse: {{ skip: [capabilities.connectors.github] }}\n"));
    e.reload();
    assert!(e.suggest_grants("ci").await.expect("judged").is_empty(), "this connector is skipped");
    assert!(!e.grant_notes("ci").await.expect("notes").is_empty(), "the program notes stay: only the connector is skipped");
    write(h.home.path(), "automations/ci/automation.yaml", &format!("{CI}analyse: {{ skip: [capabilities.connectors] }}\n"));
    e.reload();
    assert!(e.suggest_grants("ci").await.expect("judged").is_empty(), "the whole family");
    assert!(!e.grant_notes("ci").await.expect("notes").is_empty(), "notes are never skipped: they change nothing");
}

/// Antigravity (#34): a real agy 1.5.25 stream, read by its executor, records
/// the programs its commands named, and an unused program is noted as on the
/// other tools. Its refused outward command trips like a refused `Bash` one.
#[tokio::test]
async fn an_antigravity_run_records_its_commands_and_gets_the_notes() {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    // Any installed program stands in for agy: the scripted executor answers.
    write(r, "hangar.yaml", "notifications: false\nagents:\n  antigravity: { binary: sh }\n");
    write(
        r,
        "automations/ag/automation.yaml",
        "name: AG\nsteps:\n  - { title: Look around }\nexecutor: { type: antigravity }\ncapabilities:\n  tools: [jq, git]\n",
    );
    let exec = ScriptedExecutor::new();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("antigravity", Arc::new(exec.clone())))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    let real =
        hangar_confine::executor::antigravity_transcript(include_str!("../../confine/src/executor/testdata/antigravity-1.5.25.jsonl"));
    exec.push_transcript(real.iter().map(|v| v.to_string()).collect());
    exec.push_json(json!({ "summary": "s", "findings": [{ "title": "Seen" }] }));
    let started = e.start_run("ag", StartRun::manual(Map::new())).await.expect("starts");
    let mut run = None;
    for _ in 0..60_000 {
        let x = e.store().get_run(&started.id).await.expect("run");
        if x.status.is_terminal() && !e.is_active(&started.id) {
            run = Some(x);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let run = run.expect("finished");
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
    let u = run.context.usage.as_ref().expect("recorded for Antigravity too");
    assert_eq!(u.used_programs, ["git"], "git ran; jq never did");
    assert_eq!(u.refused, ["cat /tmp/elsewhere/canary.txt"], "the refused call is kept");
    // Enough runs like it: jq is noted, git is not.
    for i in 0..12 {
        let at = Utc::now() - chrono::Duration::days((i % 6) as i64) - chrono::Duration::minutes(1);
        let mut x = run.clone();
        x.id = new_id();
        x.created_at = at;
        e.store().save_run(x).await.expect("save");
    }
    let notes = e.grant_notes("ag").await.expect("notes");
    let names: Vec<&str> =
        notes.iter().filter_map(|f| if let Finding::Unused { program, .. } = f { Some(program.as_str()) } else { None }).collect();
    assert_eq!(names, ["jq"]);
    // A refused outward command trips, from the result line's list as from the call.
    let held = json!({ "type": "result", "subtype": "error", "permission_denials": [{ "tool_name": "Shell", "tool_input": { "command": "gh pr comment 1 --body hi" } }] });
    exec.push_transcript(vec![held.to_string()]);
    exec.push_json(json!({ "summary": "s" }));
    let r2 = e.start_run("ag", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        if e.store().get_run(&r2.id).await.expect("run").status.is_terminal() && !e.is_active(&r2.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(e.store().trigger_state("ag").await.expect("state").tripped_by.is_some(), "a refused outward command holds it");
}
