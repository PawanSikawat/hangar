//! Earned autopilot (#44): offered from the owner's own unchanged approvals,
//! accepted into the automation's file, narrow, undoable, and switched back
//! at the first rejection or undo.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use hangar_core::analyse::{Signal, SignalKind};
use hangar_core::autopilot::AutopilotSpec;
use hangar_core::enums::{CheckStatus, Closure, DraftStatus, Policy, RunStatus, TriggerKind};
use hangar_core::friction::Kind;
use hangar_core::model::{AuditEntry, Draft, Run, new_id};
use hangar_core::tune::SuggestionStatus;
use hangar_engine::drafts::DraftEdit;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::tune::SuggestionView;
use hangar_engine::{Clock, Engine, EngineError};
use hangar_store::Store;
use serde_json::{Map, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

const ACTIONS: &str = "\
note:
  name: Team note
  type: manual
locked:
  name: Locked
  type: manual
  never_auto: true
private:
  name: Private
  type: manual
  never_remote: true
purge:
  name: Purge
  type: agent
  connector: ops
  send: mcp__ops__delete_thing
";
const CONNECTORS: &str = "ops:\n  name: Ops\n  levels:\n    read: [mcp__ops__list]\n    destructive: [mcp__ops__delete_thing]\n";
const FILE: &str = "name: PR digest\npermissions: { default: approve }\n";

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
    /// The engine's clock, which only the test moves: an undo window ends when the test says so (#66).
    clock: Clock,
}

fn harness_with(file: &str) -> H {
    let h = harness_raw(file);
    assert!(h.e.registry().problems.is_empty(), "{:#?}", h.e.registry().problems);
    h
}

fn harness_raw(file: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\nfriction_log: true\n");
    write(r, "actions.yaml", ACTIONS);
    write(r, "connectors.yaml", CONNECTORS);
    write(r, "automations/digest/automation.yaml", file);
    write(r, "automations/other/automation.yaml", FILE);
    let exec = ScriptedExecutor::new();
    let clock = Clock::manual();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .clock(clock.clone())
        .build()
        .expect("engine");
    H { home, e, exec, clock }
}

fn harness() -> H {
    harness_with(FILE)
}

fn now() -> DateTime<Utc> {
    Utc::now()
}

/// What to change about one decision in the record.
#[derive(Default, Clone)]
struct Opt {
    action: Option<&'static str>,
    edited: bool,
    rejected: bool,
    eval: bool,
    shadow: bool,
    rerun: bool,
    tripped: bool,
    undone: bool,
    auto: bool,
    changed_text: bool,
    nosignal: bool,
    /// Record a decision signal even for an automatic or shadow draft, so only the guard can leave it out.
    signal_anyway: bool,
    /// When the owner decided it, in days ago (default: an hour after it was made).
    decided_days_ago: Option<i64>,
    no_target: bool,
    other_print: Option<&'static str>,
    body: Option<String>,
    to: Option<&'static str>,
    status: Option<DraftStatus>,
}

/// One owner decision on a `note` draft of `digest`, `days_ago` days back, written to the store directly.
async fn decide(h: &H, days_ago: i64, o: Opt) -> Draft {
    let at = now() - chrono::Duration::days(days_ago);
    let run_id = new_id();
    let print = match o.other_print {
        Some(p) => p.to_string(),
        None => h.e.autopilot_print("digest").await.expect("print"),
    };
    let mut run = Run {
        id: run_id.clone(),
        automation_id: "digest".into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: "Digest".into(),
        status: RunStatus::Succeeded,
        closure: Closure::Closed,
        summary: None,
        error: None,
        inputs: json!({}),
        event: None,
        findings: vec![],
        cost_usd: None,
        agent: None,
        model: None,
        tokens: None,
        steps: vec![],
        deadline: None,
        context: Default::default(),
        created_at: at,
        started_at: Some(at),
        finished_at: Some(at),
        kind: if o.eval { hangar_core::model::RunKind::Eval } else { hangar_core::model::RunKind::Real },
        eval: o.eval.then(|| "set".to_string()),
        stop: None,
    };
    run.context.print = Some(print);
    if o.rerun {
        run.context.rerun_of = Some("earlier".into());
    }
    let status = o.status.unwrap_or(if o.rejected { DraftStatus::Rejected } else { DraftStatus::Sent });
    let decided = o.decided_days_ago.map_or(at + chrono::Duration::hours(1), |d| now() - chrono::Duration::days(d));
    let mut d = Draft {
        id: new_id(),
        run_id: run_id.clone(),
        automation_id: "digest".into(),
        action: o.action.unwrap_or("note").into(),
        target: (!o.no_target).then(|| "example/lumen#7".into()),
        subject: Some("Weekly digest".into()),
        body: o.body.clone().unwrap_or_else(|| "Digest ready: https://github.com/example/lumen/pull/7".into()),
        rationale: None,
        policy: if o.auto { Policy::Auto } else { Policy::Approve },
        status,
        outcome: None,
        created_at: at,
        decided_at: Some(decided),
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: o.shadow,
        page: None,
    };
    if let Some(to) = o.to {
        d.delivery = Some(hangar_core::model::DeliveryTarget { to: vec![to.to_string()], ..Default::default() });
    }
    if o.changed_text {
        d.changed = vec![hangar_core::model::TextChange { approved: "a".into(), sent: "b".into() }];
    }
    h.e.store().save_run(run).await.expect("run");
    h.e.store().save_draft(d.clone()).await.expect("draft");
    let kind = if o.rejected {
        SignalKind::DraftRejected
    } else if o.edited {
        SignalKind::DraftEdited
    } else {
        SignalKind::DraftAsWritten
    };
    let signal = Signal {
        id: new_id(),
        element: "automation:digest".into(),
        facet: "guideline.text".into(),
        kind,
        run_id: Some(run_id.clone()),
        draft_id: Some(d.id.clone()),
        before: None,
        after: None,
        detail: d.action.clone(),
        at: decided,
        used_by: None,
    };
    if ((!o.auto && !o.shadow) || o.signal_anyway) && !o.nosignal {
        h.e.store().add_signal(signal).await.expect("signal");
    }
    if o.tripped {
        h.e.store().audit(AuditEntry::new("hangar", "run.tripped", format!("run:{run_id}"), json!({}))).await.expect("audit");
    }
    if o.undone {
        h.e.store().audit(AuditEntry::new("me", "draft.undone", format!("draft:{}", d.id), json!({}))).await.expect("audit");
    }
    d
}

/// `n` clean decisions spread over `span` days, oldest first.
async fn record(h: &H, n: i64, span: i64) {
    for i in 0..n {
        decide(h, span - span * i / n.max(1), Opt::default()).await;
    }
}

async fn offers(h: &H) -> Vec<SuggestionView> {
    h.e.suggestions(Some("digest"), &[SuggestionStatus::Pending])
        .await
        .expect("suggestions")
        .into_iter()
        .filter(|s| s.suggestion.facet.starts_with("autopilot."))
        .collect()
}

async fn offered(h: &H, action: &str) -> Option<SuggestionView> {
    h.e.suggest_autopilot("digest", action).await.expect("judged");
    offers(h).await.into_iter().find(|s| s.suggestion.facet == format!("autopilot.{action}"))
}

fn file(h: &H) -> String {
    std::fs::read_to_string(h.home.path().join("automations/digest/automation.yaml")).expect("file")
}

async fn accept(h: &H, v: &SuggestionView) {
    let dry = h.e.apply_suggestion(&v.suggestion.id, None, true).await.expect("dry run");
    h.e.apply_suggestion(&v.suggestion.id, Some(&dry.hash), false).await.expect("applied");
}

/// A run of `digest` proposing one `note` draft with `body`, waiting until it is recorded.
async fn propose(h: &H, body: &str) -> Draft {
    h.exec.push_json(
        json!({ "summary": "s", "drafts": [{ "action": "note", "target": "example/lumen#7", "subject": "Weekly digest", "body": body }] }),
    );
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        let r = h.e.store().get_run(&run.id).await.expect("run");
        if r.status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.e.store().list_drafts(Default::default()).await.expect("drafts").into_iter().find(|d| d.run_id == run.id).expect("its draft")
}

/// A run of `digest` proposing one `note` draft with `body`: the draft as it was seen *inside* its undo window
/// (taken from the store the moment it is there, so "sending" is seen however slow the rest of the run is),
/// and the run it came from, which is still finishing.
async fn enter_window(h: &H, body: &str) -> (Draft, String) {
    h.exec.push_json(
        json!({ "summary": "s", "drafts": [{ "action": "note", "target": "example/lumen#7", "subject": "Weekly digest", "body": body }] }),
    );
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..3000 {
        let found = h.e.store().list_drafts(Default::default()).await.expect("drafts").into_iter().find(|d| d.run_id == run.id);
        if let Some(d) = found.filter(|d| d.status != DraftStatus::Pending && (d.status != DraftStatus::Sending || d.send_at.is_some())) {
            return (d, run.id);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for the draft to enter its window");
}

/// `enter_window`, then the run let finish. The engine re-checks the run's own print when the window closes,
/// so a test that waits for the send needs the run done by then. The window is on the test's clock, which
/// stands still until the test advances it, so a slow machine cannot close it early.
async fn propose_in_window(h: &H, body: &str) -> Draft {
    let (d, run) = enter_window(h, body).await;
    wait_for("the run to finish", || async { h.e.store().get_run(&run).await.expect("run").status.is_terminal() && !h.e.is_active(&run) })
        .await;
    let closes = d.send_at.expect("its window");
    assert!(h.clock.now() < closes, "the window is open until the test advances the clock");
    // The window's timer is started by a task spawned just after the draft shows as sending, and it counts its wait from
    // the clock as it is when that task first runs: a test that advanced before then would move the window out of reach.
    tokio::time::timeout(Duration::from_secs(30), h.clock.until_timers(1)).await.expect("the window's timer started");
    d
}

/// The undo window the tests write by hand.
const WINDOW_SECS: u64 = 8;

async fn wait_for<F: std::future::Future<Output = bool>>(what: &str, mut f: impl FnMut() -> F) {
    for _ in 0..3000 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

// ---- when an offer is made ------------------------------------------------------

#[tokio::test]
async fn ten_unchanged_approvals_over_seven_days_earn_one_offer_with_the_record_and_a_narrow_contract() {
    let h = harness();
    record(&h, 9, 12).await;
    assert!(offered(&h, "note").await.is_none(), "nine are not ten");
    decide(&h, 0, Opt::default()).await;
    let v = offered(&h, "note").await.expect("offered at ten");
    let (s, a) = (&v.suggestion, v.autopilot.clone().expect("view"));
    assert_eq!((s.automation_id.as_str(), s.facet.as_str(), s.from.as_str()), ("digest", "autopilot.note", "approve"));
    assert_eq!((a.count, a.days >= 7, a.undo_secs, a.record.len()), (10, true, 600, 5));
    assert!(a.first.is_some() && a.last.is_some() && a.last > a.first);
    let spec = AutopilotSpec::from_json(&s.to).expect("spec");
    assert_eq!(spec.contract.targets, ["example/lumen#7"]);
    assert_eq!(spec.contract.links, Some(vec!["github.com".to_string()]), "the hosts it used, nothing wider");
    assert_eq!(spec.contract.max_chars, Some(100));
    assert!(spec.undo_secs > 0);
    // One at a time: judging again changes nothing.
    h.e.suggest_autopilot("digest", "note").await.expect("again");
    assert_eq!(offers(&h).await.len(), 1);
    let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "suggestion.made" && a.detail["approved"] == 10));
    assert!(h.e.store().friction_since(now() - chrono::Duration::days(1)).await.is_ok());
}

#[tokio::test]
async fn ten_in_two_days_are_too_soon_and_the_count_is_configurable() {
    let h = harness();
    record(&h, 10, 3).await;
    assert!(offered(&h, "note").await.is_none(), "fewer than seven days");
    let h = harness_with("name: PR digest\npermissions: { default: approve }\nanalyse: { autopilot_after: 5 }\n");
    record(&h, 5, 10).await;
    assert!(offered(&h, "note").await.is_some(), "five is enough when configured");
    let h = harness_with("name: PR digest\npermissions: { default: approve }\nanalyse: { autopilot_after: 2 }\n");
    record(&h, 5, 10).await;
    assert!(offered(&h, "note").await.is_none(), "below the floor the default of ten applies");
}

/// Each thing that blocks an offer, on its own, on top of a record that would earn one.
async fn blocked_by(name: &str, o: Opt) {
    let h = harness();
    record(&h, 9, 12).await;
    decide(&h, 0, o).await;
    // The blocker is the newest decision: the record behind it is nine, and the one newest is not clean or not counted.
    assert!(offered(&h, "note").await.is_none(), "{name} must block the offer");
}

#[tokio::test]
async fn an_edit_a_rejection_an_undo_a_changed_text_a_tripped_run_each_end_the_record() {
    blocked_by("an edit", Opt { edited: true, ..Default::default() }).await;
    blocked_by("a rejection", Opt { rejected: true, ..Default::default() }).await;
    blocked_by("an undo", Opt { undone: true, ..Default::default() }).await;
    blocked_by("a text the outbox changed", Opt { changed_text: true, ..Default::default() }).await;
    blocked_by("a run that tripped", Opt { tripped: true, ..Default::default() }).await;
    blocked_by("another print", Opt { other_print: Some("old"), ..Default::default() }).await;
}

#[tokio::test]
async fn evals_shadow_runs_re_runs_and_automatic_sends_never_count() {
    for (name, o) in [
        ("an eval", Opt { eval: true, ..Default::default() }),
        ("a shadow run", Opt { shadow: true, signal_anyway: true, ..Default::default() }),
        ("a re-run", Opt { rerun: true, ..Default::default() }),
        ("an automatic send", Opt { auto: true, signal_anyway: true, ..Default::default() }),
    ] {
        let h = harness();
        record(&h, 9, 12).await;
        for _ in 0..3 {
            decide(&h, 0, o.clone()).await;
        }
        assert!(offered(&h, "note").await.is_none(), "{name} must not count");
    }
}

#[tokio::test]
async fn an_edit_in_the_middle_of_the_record_means_ten_new_ones_are_needed() {
    let h = harness();
    record(&h, 6, 20).await;
    decide(&h, 8, Opt { edited: true, ..Default::default() }).await;
    for i in 0..9 {
        decide(&h, 7 - i / 2, Opt::default()).await;
    }
    assert!(offered(&h, "note").await.is_none(), "only nine since the edit");
    decide(&h, 0, Opt::default()).await;
    assert!(offered(&h, "note").await.is_some());
}

#[tokio::test]
async fn a_flagged_case_a_held_automation_and_a_failed_send_block_or_skip() {
    // A draft from a flagged case is a break.
    let h = harness();
    record(&h, 9, 12).await;
    let d = decide(&h, 0, Opt::default()).await;
    let case = hangar_core::model::Case {
        id: new_id(),
        automation_id: "digest".into(),
        key: "k".into(),
        title: "Thread".into(),
        url: None,
        status: hangar_core::enums::CaseStatus::Active,
        created_at: now(),
        updated_at: now(),
        closed: None,
        deadline: None,
        flag: None,
    };
    h.e.store().save_case(case.clone()).await.expect("case");
    let mut run = h.e.store().get_run(&d.run_id).await.expect("run");
    run.case_id = Some(case.id.clone());
    h.e.store().save_run(run).await.expect("run");
    h.e.store().set_case_flag(&case.id, Some("possible injection".into())).await.expect("flag");
    assert!(offered(&h, "note").await.is_none(), "a flagged case");
    // A held automation gets no offer.
    let h = harness();
    record(&h, 10, 12).await;
    h.e.store().trip("digest", "some-run").await.expect("trip");
    assert!(offered(&h, "note").await.is_none(), "held");
    // A failed send says nothing either way.
    let h = harness();
    record(&h, 9, 12).await;
    decide(&h, 0, Opt { status: Some(DraftStatus::Failed), ..Default::default() }).await;
    assert!(offered(&h, "note").await.is_none(), "nine clean ones and a failure that counts as none");
}

#[tokio::test]
async fn destructive_never_auto_never_remote_and_non_approve_actions_are_never_offered() {
    for (action, why) in [("locked", "never_auto"), ("private", "never_remote"), ("purge", "destructive")] {
        let h = harness();
        for i in 0..10 {
            decide(&h, 12 - i, Opt { action: Some(action), ..Default::default() }).await;
        }
        assert!(offered(&h, action).await.is_none(), "{why}");
    }
    // The same record for `note` is offered: the record itself was fine.
    let h = harness();
    record(&h, 10, 12).await;
    assert!(offered(&h, "note").await.is_some());
    // Already auto, or already with an autopilot: nothing to offer.
    let h = harness_with("name: PR digest\npermissions: { default: approve, note: auto }\n");
    record(&h, 10, 12).await;
    assert!(offered(&h, "note").await.is_none(), "already auto");
    // Skipped by the owner.
    let h = harness_with("name: PR digest\npermissions: { default: approve }\nanalyse: { skip: [autopilot] }\n");
    record(&h, 10, 12).await;
    assert!(offered(&h, "note").await.is_none(), "skipped in analyse");
}

#[tokio::test]
async fn a_change_of_model_skill_or_guideline_resets_the_count() {
    let file = "name: PR digest\npermissions: { default: approve }\nexecutor: { type: claude, model: sonnet }\nskills: [triage]\nguidelines: [tone]\n";
    let h = harness_raw(file);
    write(h.home.path(), "skills/triage/SKILL.md", "---\nname: Triage\ndescription: x\n---\nsteps\n");
    write(h.home.path(), "guidelines/tone.md", "---\nname: Tone\n---\nbe brief\n");
    h.e.reload();
    assert!(h.e.registry().problems.is_empty(), "{:#?}", h.e.registry().problems);
    record(&h, 10, 88).await;
    let v = offered(&h, "note").await.expect("offered");
    // The pending offer goes stale when the guideline changes: the record no longer describes what will send.
    write(h.home.path(), "guidelines/tone.md", "---\nname: Tone\n---\nbe long\n");
    h.e.reload();
    let after = h.e.suggestion(&v.suggestion.id).await.expect("view");
    assert_eq!(after.suggestion.status, SuggestionStatus::Stale, "{:?}", after.suggestion.reason);
    assert!(after.suggestion.reason.as_deref().is_some_and(|r| r.contains("model, a skill or a guideline")));
    assert!(offered(&h, "note").await.is_none(), "the old drafts were made under another print");
    // A new skill file, then the model, each change the print.
    let print = h.e.autopilot_print("digest").await.expect("print");
    write(h.home.path(), "skills/triage/SKILL.md", "---\nname: Triage\ndescription: x\n---\nother steps\n");
    h.e.reload();
    let skill = h.e.autopilot_print("digest").await.expect("print");
    assert_ne!(print, skill, "a linked skill");
    write(h.home.path(), "automations/digest/automation.yaml", &file.replace("sonnet", "opus"));
    h.e.reload();
    assert_ne!(skill, h.e.autopilot_print("digest").await.expect("print"), "the model");
    // Ten new ones under the new print earn a new offer.
    for days in [7, 7, 6, 5, 4, 3, 2, 1, 0, 0] {
        decide(&h, days, Opt::default()).await;
    }
    assert!(offered(&h, "note").await.is_some());
}

// ---- accepting, running, reverting ----------------------------------------------

#[tokio::test]
async fn accepting_writes_exactly_the_policy_and_the_contract_and_undo_puts_the_file_back() {
    let h = harness_with("# my digest\nname: PR digest\npermissions: { default: approve }\nsteps: []  # none\n");
    let before = file(&h);
    record(&h, 10, 12).await;
    let v = offered(&h, "note").await.expect("offered");
    let dry = h.e.apply_suggestion(&v.suggestion.id, None, true).await.expect("dry");
    assert!(dry.diff.contains("note: auto") && dry.diff.contains("autopilot:") && dry.diff.contains("undo_secs: 600"), "{}", dry.diff);
    assert_eq!(file(&h), before, "a dry run writes nothing");
    assert!(matches!(h.e.apply_suggestion(&v.suggestion.id, Some("nope"), false).await, Err(EngineError::Conflict(_))));
    h.e.apply_suggestion(&v.suggestion.id, Some(&dry.hash), false).await.expect("applied");
    let after = file(&h);
    // Only the policy and the autopilot entry changed; every other line, comment included, is as written.
    let changed = dry.diff.lines().filter(|l| l.starts_with('-')).count();
    assert_eq!(changed, 1, "one line replaced (the permissions), the entry only added: {}", dry.diff);
    for line in before.lines().filter(|l| !l.starts_with("permissions:")) {
        assert!(after.lines().any(|l| l == line), "{line} must stay as written");
    }
    assert!(after.contains("permissions: { default: approve, note: auto }"));
    let reg = h.e.registry();
    let a = &reg.automations["digest"].spec;
    assert_eq!(a.permissions.policy_for("note"), Policy::Auto);
    assert_eq!(a.autopilot["note"], AutopilotSpec::from_json(&v.suggestion.to).expect("spec"));
    assert_eq!(h.e.suggestion(&v.suggestion.id).await.expect("view").suggestion.status, SuggestionStatus::Applied);
    let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|x| x.action == "definition.tuned"));
    // Undo: the file is exactly as it was, but for the policy the owner now sees written out.
    h.e.undo_suggestion(&v.suggestion.id).await.expect("undone");
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Approve);
    assert!(h.e.registry().automations["digest"].spec.autopilot.is_empty());
    assert_eq!(file(&h), before.replace("default: approve }", "default: approve, note: approve }"));
}

#[tokio::test]
async fn the_friction_log_counts_offered_accepted_rejected_reverted_and_automatic_sends() {
    let h = harness();
    record(&h, 10, 12).await;
    let v = offered(&h, "note").await.expect("offered");
    accept(&h, &v).await;
    // An undo of the autopilot's own draft: reverted.
    let d = propose(&h, "Digest ready").await;
    assert_eq!(d.status, DraftStatus::Sending);
    h.e.undo_send(&d.id).await.expect("undone");
    h.e.friction_flush().await;
    let evs = h.e.store().friction_since(now() - chrono::Duration::days(1)).await.expect("events");
    let n = |k: Kind| evs.iter().filter(|e| e.kind == k).count();
    assert_eq!((n(Kind::SuggestionOffered), n(Kind::SuggestionAccepted), n(Kind::AutopilotReverted), n(Kind::DraftUndone)), (1, 1, 1, 1));
    let r = evs.iter().find(|e| e.kind == Kind::AutopilotReverted).expect("reverted");
    assert_eq!((r.element.as_ref().map(|t| t.as_str()), r.action.as_ref().map(|t| t.as_str())), (Some("undone"), Some("note")));
    // Dismissing a later offer is a rejection.
    record(&h, 10, 12).await;
    let again = offered(&h, "note").await.expect("offered again after ten more");
    h.e.dismiss_suggestion(&again.suggestion.id).await.expect("dismissed");
    h.e.friction_flush().await;
    let evs = h.e.store().friction_since(now() - chrono::Duration::days(1)).await.expect("events");
    assert_eq!(evs.iter().filter(|e| e.kind == Kind::SuggestionRejected).count(), 1);
    let s = hangar_core::friction::summarise(&evs, now());
    let t = |k: &str| s.tallies.iter().find(|t| t.key == k).map(|t| t.n);
    assert_eq!(
        (t("trust.offered"), t("trust.accepted"), t("trust.rejected"), t("trust.autopilot_reverted")),
        (Some(2), Some(1), Some(1), Some(1))
    );
}

#[tokio::test]
async fn an_autopilot_draft_inside_its_contract_waits_out_the_undo_window_then_goes_as_an_automatic_send() {
    let h = harness();
    record(&h, 10, 12).await;
    let v = offered(&h, "note").await.expect("offered");
    accept(&h, &v).await;
    // A short window, written by hand, to wait it out.
    write(h.home.path(), "automations/digest/automation.yaml", &file(&h).replace("undo_secs: 600", "undo_secs: 8"));
    h.e.reload();
    let d = propose_in_window(&h, "Digest ready: https://github.com/example/lumen/pull/8").await;
    assert_eq!((d.status, d.policy), (DraftStatus::Sending, Policy::Auto), "it is in its undo window, not sent");
    assert!(d.send_at.is_some_and(|at| at > h.clock.now()));
    let id = d.id.clone();
    h.clock.advance(Duration::from_secs(WINDOW_SECS));
    wait_for("the send", || async { h.e.store().get_draft(&id).await.expect("draft").status == DraftStatus::Sent }).await;
    let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "draft.sent" && a.actor == "digest"), "sent as the automation, not as the owner");
    assert!(!audit.iter().any(|a| a.action == "draft.sent" && a.actor == "me"));
    h.e.friction_flush().await;
    let evs = h.e.store().friction_since(now() - chrono::Duration::days(1)).await.expect("events");
    assert_eq!(evs.iter().filter(|e| e.kind == Kind::DraftAutoSent).count(), 1);
    // Still on: nothing was rejected or undone.
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Auto);
}

/// An autopilot draft in its undo window whose timer is gone (the process that started the window was a foreground
/// `hangar run`, which exited): the window ended `ago` seconds back.
async fn window_without_timer(h: &H, ago: i64) -> Draft {
    let d = decide(h, 0, Opt { auto: true, status: Some(DraftStatus::Sending), ..Default::default() }).await;
    let mut lapsed = d.clone();
    lapsed.send_at = Some(h.clock.now() - chrono::Duration::seconds(ago));
    lapsed.outcome = Some(hangar_engine::autopilot::AUTO_NOTE.into());
    assert!(h.e.store().update_draft(lapsed, DraftStatus::Sending).await.expect("saved"));
    d
}

#[tokio::test]
async fn an_autopilot_window_nobody_is_timing_ends_at_the_next_tick_with_the_automations_own_send() {
    let h = harness();
    on(&h).await;
    let d = window_without_timer(&h, 5).await;
    h.e.tick().await;
    wait_for("the send", || async { h.e.store().get_draft(&d.id).await.expect("draft").status == DraftStatus::Sent }).await;
    let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "draft.sent" && a.actor == "digest"), "as the automation, not the owner");
    assert!(audit.iter().any(|a| a.action == "draft.approved" && a.actor == "digest"), "with its row first");
}

#[tokio::test]
async fn a_window_nobody_is_timing_is_still_held_back_when_the_automation_was_held_meanwhile() {
    let h = harness();
    on(&h).await;
    let d = window_without_timer(&h, 5).await;
    write(h.home.path(), "automations/digest/automation.yaml", &file(&h).replace("note: auto", "note: approve"));
    h.e.reload();
    h.e.tick().await;
    wait_for("the draft back with the owner", || async {
        h.e.store().get_draft(&d.id).await.expect("draft").status == DraftStatus::Pending
    })
    .await;
}

#[tokio::test]
async fn an_owners_approved_window_that_ended_long_ago_with_no_timer_goes_back_to_the_inbox_unsent() {
    let h = harness();
    let d = decide(&h, 0, Opt { status: Some(DraftStatus::Sending), ..Default::default() }).await;
    let mut lapsed = d.clone();
    lapsed.send_at = Some(h.clock.now() - chrono::Duration::seconds(600));
    h.e.store().update_draft(lapsed, DraftStatus::Sending).await.expect("saved");
    h.e.tick().await;
    let back = h.e.store().get_draft(&d.id).await.expect("draft");
    assert_eq!((back.status, back.send_at), (DraftStatus::Pending, None));
    assert!(back.outcome.as_deref().is_some_and(|o| o.contains("nothing was sent")), "{:?}", back.outcome);
    // Just late (a timer a moment behind) is left to its timer.
    let fresh = decide(&h, 0, Opt { status: Some(DraftStatus::Sending), ..Default::default() }).await;
    let mut late = fresh.clone();
    late.send_at = Some(h.clock.now() - chrono::Duration::seconds(3));
    h.e.store().update_draft(late, DraftStatus::Sending).await.expect("saved");
    h.e.tick().await;
    assert_eq!(h.e.store().get_draft(&fresh.id).await.expect("draft").status, DraftStatus::Sending);
}

#[tokio::test]
async fn an_autopilot_send_whose_audit_row_cannot_be_written_waits_for_the_owner() {
    let h = harness();
    on(&h).await;
    h.e.store().fail_writes(&["audit"], true).await.expect("breaks");
    let d = propose(&h, "Digest ready").await;
    h.e.store().fail_writes(&["audit"], false).await.expect("heals");
    assert_eq!(d.status, DraftStatus::Pending, "no row, no window, no send");
    assert!(d.outcome.as_deref().is_some_and(|o| o.contains("audit log")), "{:?}", d.outcome);
    assert!(d.send_at.is_none());
}

#[tokio::test]
async fn a_draft_outside_the_contract_waits_for_the_owner_and_does_not_switch_it_back() {
    let h = harness();
    record(&h, 10, 12).await;
    let v = offered(&h, "note").await.expect("offered");
    accept(&h, &v).await;
    // Another host, and a body past the cap.
    let d = propose(&h, "Digest ready: https://evil.example/x").await;
    assert_eq!((d.status, d.policy), (DraftStatus::Pending, Policy::Approve), "it waits as today");
    assert!(d.outcome.as_deref().is_some_and(|o| o.starts_with("Waiting for you: outside what autopilot sends")), "{:?}", d.outcome);
    // The owner decides it as for any draft; rejecting one that waited changes nothing.
    h.e.reject_draft(&d.id, None).await.expect("rejected");
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Auto);
    let long = propose(&h, &"x ".repeat(100)).await;
    assert_eq!(long.status, DraftStatus::Pending);
    h.e.approve_draft(&long.id, DraftEdit { body: Some("short".into()), ..Default::default() }).await.expect("approved");
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Auto);
}

async fn on(h: &H) -> SuggestionView {
    record(h, 10, 12).await;
    let v = offered(h, "note").await.expect("offered");
    accept(h, &v).await;
    v
}

#[tokio::test]
async fn the_first_undo_switches_it_back_atomically_with_an_audit_entry_and_a_note_in_the_inbox() {
    let h = harness();
    let v = on(&h).await;
    let d = propose(&h, "Digest ready").await;
    assert_eq!(d.status, DraftStatus::Sending);
    h.e.undo_send(&d.id).await.expect("undone");
    let reg = h.e.registry();
    assert_eq!(reg.automations["digest"].spec.permissions.policy_for("note"), Policy::Approve);
    assert!(reg.automations["digest"].spec.autopilot.is_empty(), "the entry goes with it");
    assert!(file(&h).contains("note: approve") && !file(&h).contains("autopilot"), "{}", file(&h));
    let s = h.e.suggestion(&v.suggestion.id).await.expect("view");
    assert_eq!(s.suggestion.status, SuggestionStatus::Undone);
    assert!(
        s.suggestion.reason.as_deref().is_some_and(|r| r.starts_with("Switched back to approve: you undid")),
        "{:?}",
        s.suggestion.reason
    );
    assert!(s.autopilot.as_ref().is_some_and(|a| a.reverted.is_some()));
    let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
    let a = audit.iter().find(|a| a.action == "autopilot.reverted").expect("audited");
    assert_eq!((a.actor.as_str(), a.detail["how"].as_str(), a.detail["draft"].as_str()), ("hangar", Some("undone"), Some(d.id.as_str())));
    let notes: Vec<_> = h.e.needs().await.into_iter().filter(|n| n.key.starts_with("autopilot:")).collect();
    assert_eq!(notes.len(), 1, "an Inbox note");
    assert_eq!(
        notes[0].question.as_ref().map(|q| (q.kind, q.recommended)),
        Some((hangar_core::question::QuestionKind::Autopilot, Some("open")))
    );
    assert!(notes[0].title.contains("went back to approval") && notes[0].detail.contains("you undid"), "{notes:?}");
    // The draft is back with the owner, and the next one waits for them.
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    assert_eq!(propose(&h, "Digest ready").await.status, DraftStatus::Pending);
    // Switching back twice finds nothing to switch.
    h.e.undo_send(&d.id).await.expect_err("not in a window any more");
}

#[tokio::test]
async fn the_first_rejection_of_a_waiting_autopilot_draft_switches_it_back_too() {
    let h = harness();
    on(&h).await;
    let d = propose(&h, "Digest ready").await;
    h.e.undo_send(&d.id).await.expect("undone");
    assert!(h.e.registry().automations["digest"].spec.autopilot.is_empty());
    // Switch it on by hand and reject a draft that waited (held, say): also switches back.
    let text = file(&h).replace("note: approve", "note: auto") + "autopilot:\n  note:\n    undo_secs: 600\n";
    write(h.home.path(), "automations/digest/automation.yaml", &text);
    h.e.reload();
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Auto);
    h.e.store().trip("digest", "r").await.expect("trip");
    let held = propose_held(&h).await;
    assert_eq!((held.status, held.policy), (DraftStatus::Pending, Policy::Auto), "held: it waits");
    h.e.reject_draft(&held.id, Some("not like this".into())).await.expect("rejected");
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Approve);
}

async fn propose_held(h: &H) -> Draft {
    // A held automation starts no runs: this is a draft a run made before it was held, still waiting.
    decide(h, 0, Opt { auto: true, status: Some(DraftStatus::Pending), ..Default::default() }).await
}

#[tokio::test]
async fn a_change_of_what_produces_the_drafts_switches_an_earned_autopilot_back_before_it_sends() {
    let h = harness();
    let v = on(&h).await;
    write(h.home.path(), "guidelines/tone.md", "---\nname: Tone\n---\nbe brief\n");
    write(h.home.path(), "automations/digest/automation.yaml", &file(&h).replace("name: PR digest", "name: PR digest\nguidelines: [tone]"));
    h.e.reload();
    assert!(h.e.registry().problems.is_empty(), "{:#?}", h.e.registry().problems);
    let d = propose(&h, "Digest ready").await;
    assert_eq!((d.status, d.policy), (DraftStatus::Pending, Policy::Approve), "it waits for the owner");
    assert!(d.outcome.as_deref().is_some_and(|o| o.contains("switched back")), "{:?}", d.outcome);
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Approve);
    let s = h.e.suggestion(&v.suggestion.id).await.expect("view");
    assert_eq!(s.suggestion.status, SuggestionStatus::Undone);
    assert!(s.suggestion.reason.as_deref().is_some_and(|r| r.contains("changed")));
}

#[tokio::test]
async fn an_automation_held_during_the_window_does_not_send_and_waits_for_the_owner() {
    let h = harness();
    on(&h).await;
    write(h.home.path(), "automations/digest/automation.yaml", &file(&h).replace("undo_secs: 600", "undo_secs: 3"));
    h.e.reload();
    let d = propose_in_window(&h, "Digest ready").await;
    assert_eq!(d.status, DraftStatus::Sending);
    h.e.store().trip("digest", "r").await.expect("trip");
    let id = d.id.clone();
    // Held, it does not go early either: until its window is over it is still counting down.
    let closes = d.send_at.expect("its window");
    h.clock.advance((closes - h.clock.now() - chrono::Duration::milliseconds(1)).to_std().expect("positive"));
    h.clock.settle_timers(1).await;
    assert_eq!(
        h.e.store().get_draft(&id).await.expect("draft").status,
        DraftStatus::Sending,
        "nothing happens to it before its window closes"
    );
    h.clock.advance(Duration::from_millis(1));
    wait_for("it to go back", || async { h.e.store().get_draft(&id).await.expect("draft").status == DraftStatus::Pending }).await;
    let back = h.e.store().get_draft(&id).await.expect("draft");
    assert_eq!(back.outcome.as_deref(), Some(hangar_engine::hold::HELD_OUTCOME));
}

#[tokio::test]
async fn a_hand_written_auto_action_without_an_autopilot_goes_as_it_always_did() {
    let h = harness_with("name: PR digest\npermissions: { default: approve, note: auto }\n");
    let d = propose(&h, "x").await;
    assert_eq!(d.status, DraftStatus::Sent, "no window, no contract: unchanged behaviour");
}

#[tokio::test]
async fn an_autopilot_entry_is_validated_and_must_name_a_real_action() {
    let h = harness_raw("name: PR digest\nautopilot:\n  ghost:\n    undo_secs: 600\n");
    assert!(h.e.registry().problems.iter().any(|p| p.message.contains("autopilot names action `ghost`")), "{:#?}", h.e.registry().problems);
    let h = harness_raw("name: PR digest\nautopilot:\n  note:\n    undo_secs: 0\n");
    assert!(h.e.registry().problems.iter().any(|p| p.message.contains("undo window")), "{:#?}", h.e.registry().problems);
}

#[tokio::test]
async fn a_suggestion_the_owner_kept_as_is_is_not_made_again_for_the_same_contract() {
    let h = harness();
    record(&h, 10, 12).await;
    let v = offered(&h, "note").await.expect("offered");
    h.e.dismiss_suggestion(&v.suggestion.id).await.expect("dismissed");
    assert!(offered(&h, "note").await.is_none(), "kept as is: not again");
}

#[tokio::test]
async fn other_automations_and_actions_are_not_touched_by_an_offer_or_its_acceptance() {
    let h = harness();
    let other_before = std::fs::read_to_string(h.home.path().join("automations/other/automation.yaml")).expect("other");
    let actions_before = std::fs::read_to_string(h.home.path().join("actions.yaml")).expect("actions");
    on(&h).await;
    assert_eq!(std::fs::read_to_string(h.home.path().join("automations/other/automation.yaml")).expect("other"), other_before);
    assert_eq!(std::fs::read_to_string(h.home.path().join("actions.yaml")).expect("actions"), actions_before);
    assert_eq!(h.e.registry().automations["other"].spec.permissions.policy_for("note"), Policy::Approve);
}

#[tokio::test]
async fn a_send_nobody_decided_says_nothing_and_an_undefined_action_is_not_judged() {
    let h = harness();
    record(&h, 9, 12).await;
    decide(&h, 0, Opt { nosignal: true, ..Default::default() }).await;
    assert!(offered(&h, "note").await.is_none(), "a send with no decision of yours is no approval");
    assert!(h.e.suggest_autopilot("digest", "ghost").await.expect("judged").is_none());
    assert!(h.e.suggest_autopilot("nobody", "note").await.expect("judged").is_none());
}

#[tokio::test]
async fn a_pending_offer_goes_stale_when_the_policy_is_held_or_a_wider_draft_was_approved() {
    // The owner wrote auto by hand meanwhile.
    let h = harness();
    record(&h, 10, 12).await;
    let v = offered(&h, "note").await.expect("offered");
    write(h.home.path(), "automations/digest/automation.yaml", "name: PR digest\npermissions: { default: approve, note: auto }\n");
    h.e.reload();
    let s = h.e.suggestion(&v.suggestion.id).await.expect("view");
    assert_eq!(s.suggestion.status, SuggestionStatus::Stale, "{:?}", s.suggestion.reason);
    // Held.
    let h = harness();
    record(&h, 10, 12).await;
    let v = offered(&h, "note").await.expect("offered");
    h.e.store().trip("digest", "r").await.expect("trip");
    let s = h.e.suggestion(&v.suggestion.id).await.expect("view");
    assert!(s.suggestion.reason.as_deref().is_some_and(|r| r.contains("held")), "{:?}", s.suggestion.reason);
    // A clean approval outside the proposed contract: the owner saw a narrower contract than the record now needs.
    let h = harness();
    record(&h, 10, 12).await;
    let v = offered(&h, "note").await.expect("offered");
    decide(&h, 0, Opt { body: Some("see https://other.example/x".into()), ..Default::default() }).await;
    let s = h.e.suggestion(&v.suggestion.id).await.expect("view");
    assert!(s.suggestion.reason.as_deref().is_some_and(|r| r.contains("outside the proposed contract")), "{:?}", s.suggestion.reason);
    // An edit since shortens the record below what is needed.
    let h = harness();
    record(&h, 10, 12).await;
    let v = offered(&h, "note").await.expect("offered");
    decide(&h, 0, Opt { edited: true, ..Default::default() }).await;
    let s = h.e.suggestion(&v.suggestion.id).await.expect("view");
    assert!(s.suggestion.reason.as_deref().is_some_and(|r| r.contains("record ended")), "{:?}", s.suggestion.reason);
}

#[tokio::test]
async fn a_change_a_stop_caught_while_being_written_is_settled_from_the_file_at_startup() {
    let h = harness();
    record(&h, 10, 12).await;
    let v = offered(&h, "note").await.expect("offered");
    let id = v.suggestion.id.clone();
    // Claimed, but the file was not written: it waits again.
    h.e.store().transition_suggestion(&id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claimed");
    h.e.settle_applying_suggestions_older_than(std::time::Duration::ZERO).await;
    assert_eq!(h.e.store().get_suggestion(&id).await.expect("s").status, SuggestionStatus::Pending);
    // Claimed and written: applied.
    h.e.store().transition_suggestion(&id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claimed");
    let spec = AutopilotSpec::from_json(&v.suggestion.to).expect("spec");
    let text = hangar_core::autopilot::add_entry(
        &hangar_core::autopilot::set_policy(&file(&h), "note", Policy::Auto).expect("policy"),
        "note",
        &spec,
    )
    .expect("entry");
    write(h.home.path(), "automations/digest/automation.yaml", &text);
    h.e.reload();
    h.e.settle_applying_suggestions_older_than(std::time::Duration::ZERO).await;
    assert_eq!(h.e.store().get_suggestion(&id).await.expect("s").status, SuggestionStatus::Applied);
}

#[tokio::test]
async fn an_autopilot_written_by_hand_sends_after_its_window_and_shows_what_it_sent_since() {
    let h = harness_with(
        "name: PR digest\npermissions: { default: approve, note: auto }\nautopilot:\n  note:\n    undo_secs: 8\n    contract:\n      targets: [\"example/lumen#7\"]\n      links: [\"github.com\"]\n",
    );
    let d = propose_in_window(&h, "Digest https://github.com/example/lumen/pull/9").await;
    assert_eq!(d.status, DraftStatus::Sending);
    let id = d.id.clone();
    h.clock.advance(Duration::from_secs(WINDOW_SECS));
    wait_for("the send", || async { h.e.store().get_draft(&id).await.expect("draft").status == DraftStatus::Sent }).await;
    let on = h.e.autopilots().await.expect("on");
    assert_eq!((on.len(), on[0].since, on[0].action.as_str()), (1, None, "note"), "written by hand: no date");
    // A record made for the same action, applied, shows its sent and waiting drafts.
    let h = harness();
    let v = on_with_record(&h).await;
    write(h.home.path(), "automations/digest/automation.yaml", &file(&h).replace("undo_secs: 600", "undo_secs: 8"));
    h.e.reload();
    let d = propose_in_window(&h, "Digest https://github.com/example/lumen/pull/9").await;
    let id = d.id.clone();
    h.clock.advance(Duration::from_secs(WINDOW_SECS));
    wait_for("the send", || async { h.e.store().get_draft(&id).await.expect("draft").status == DraftStatus::Sent }).await;
    let view = h.e.suggestion(&v.suggestion.id).await.expect("view");
    assert_eq!(view.autopilot.and_then(|a| a.since), Some((1, 0)));
    assert!(h.e.autopilots().await.expect("on")[0].since.is_some());
}

async fn on_with_record(h: &H) -> SuggestionView {
    record(h, 10, 12).await;
    let v = offered(h, "note").await.expect("offered");
    accept(h, &v).await;
    v
}

#[tokio::test]
async fn rejecting_a_waiting_draft_of_a_plain_auto_action_changes_nothing() {
    let h = harness_with("name: PR digest\npermissions: { default: approve, note: auto }\n");
    let held = decide(&h, 0, Opt { auto: true, status: Some(DraftStatus::Pending), ..Default::default() }).await;
    h.e.reject_draft(&held.id, None).await.expect("rejected");
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Auto, "no autopilot, nothing to switch");
}

#[tokio::test]
async fn a_switch_back_that_cannot_be_written_still_stops_the_sending_and_is_retried() {
    let h = harness();
    on(&h).await;
    let d = propose(&h, "Digest ready").await;
    // A file that mixes line endings is one Hangar refuses to edit: the write fails, whatever the permissions.
    let mixed = file(&h).replacen("name: PR digest\n", "name: PR digest\r\n", 1);
    write(h.home.path(), "automations/digest/automation.yaml", &mixed);
    h.e.reload();
    assert!(h.e.registry().problems.is_empty(), "{:#?}", h.e.registry().problems);
    h.e.undo_send(&d.id).await.expect("undone");
    assert_eq!(file(&h), mixed, "nothing was written");
    let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == "autopilot.revert_failed" && a.detail["draft"] == d.id.as_str()), "the failure is on record");
    assert!(h.e.store().autopilot_stop("digest", "note").await.expect("read").is_some(), "the stop is durable");
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending, "the draft is back with the owner");
    // The file still says auto, and the next draft waits all the same.
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Auto);
    let next = propose(&h, "Digest ready again").await;
    assert_eq!(next.status, DraftStatus::Pending);
    assert!(next.outcome.as_deref().is_some_and(|o| o.contains("autopilot is stopped")), "{:?}", next.outcome);
    // Once the file can be written, the next look finishes the switch-back and lifts the stop.
    write(h.home.path(), "automations/digest/automation.yaml", &mixed.replace("\r\n", "\n"));
    h.e.reload();
    h.e.retry_autopilot_stops().await;
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Approve);
    assert!(h.e.store().autopilot_stop("digest", "note").await.expect("read").is_none());
}

#[tokio::test]
async fn an_undo_pulls_every_sibling_still_in_its_window_back_to_the_inbox() {
    let h = harness();
    on(&h).await;
    let first = propose(&h, "Digest one").await;
    let second = propose(&h, "Digest two").await;
    // The second run's draft superseded the first (same message): use another target for a true sibling.
    let first = if first.status == DraftStatus::Sending { first } else { h.e.store().get_draft(&first.id).await.expect("d") };
    let sibling = {
        h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "note", "target": "example/lumen#7", "subject": "Other", "body": "Digest three" }] }));
        second
    };
    assert_eq!(sibling.status, DraftStatus::Sending);
    let _ = first;
    // Make a second, distinct draft in a window by writing it directly.
    let mut other = sibling.clone();
    other.id = new_id();
    other.target = Some("example/lumen#8".into());
    other.subject = Some("Elsewhere".into());
    h.e.store().save_draft(other.clone()).await.expect("saved");
    assert_eq!(h.e.store().get_draft(&other.id).await.expect("d").status, DraftStatus::Sending);
    h.e.undo_send(&sibling.id).await.expect("undone");
    let back = h.e.store().get_draft(&other.id).await.expect("d");
    assert_eq!(back.status, DraftStatus::Pending, "the sibling waits for the owner now");
    assert!(back.outcome.as_deref().is_some_and(|o| o.contains("autopilot was stopped")), "{:?}", back.outcome);
    assert!(back.send_at.is_none());
}

#[tokio::test]
async fn a_draft_in_its_window_does_not_go_when_the_autopilot_was_narrowed_or_removed_meanwhile() {
    for (name, edit) in [("narrowed", "links: [\"github.com\"]"), ("switched to approve", "note: auto")] {
        let h = harness();
        on(&h).await;
        write(h.home.path(), "automations/digest/automation.yaml", &file(&h).replace("undo_secs: 600", "undo_secs: 8"));
        h.e.reload();
        let d = propose_in_window(&h, "Digest https://github.com/example/lumen/pull/9").await;
        assert_eq!(d.status, DraftStatus::Sending, "{name}");
        let text = if name == "narrowed" { file(&h).replace(edit, "links: []") } else { file(&h).replace(edit, "note: approve") };
        write(h.home.path(), "automations/digest/automation.yaml", &text);
        h.e.reload();
        let id = d.id.clone();
        h.clock.advance(Duration::from_secs(WINDOW_SECS));
        wait_for("it to wait for the owner", || async { h.e.store().get_draft(&id).await.expect("draft").status == DraftStatus::Pending })
            .await;
        assert_ne!(h.e.store().get_draft(&id).await.expect("draft").status, DraftStatus::Sent, "{name}");
    }
}

#[tokio::test]
async fn a_flow_style_autopilot_is_switched_back_by_its_policy_alone() {
    let h = harness_with("name: PR digest\npermissions: { default: approve, note: auto }\nautopilot: { note: { undo_secs: 600 } }\n");
    let d = decide(&h, 0, Opt { auto: true, status: Some(DraftStatus::Pending), ..Default::default() }).await;
    let sending = {
        let mut s = d.clone();
        s.status = DraftStatus::Sending;
        s.id = new_id();
        s.send_at = Some(now() + chrono::Duration::minutes(10));
        s
    };
    h.e.store().save_draft(sending.clone()).await.expect("saved");
    h.e.undo_send(&sending.id).await.expect("undone");
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Approve, "never left auto: {}", file(&h));
    assert!(h.e.store().autopilot_stop("digest", "note").await.expect("read").is_none(), "the switch-back was written");
}

#[tokio::test]
async fn what_the_record_never_used_waits_and_an_action_that_says_never_auto_never_sends_on_an_entry() {
    // No target in the record: the autopilot allows none.
    let h = harness();
    for i in 0..10 {
        decide(&h, 12 - i, Opt { no_target: true, ..Default::default() }).await;
    }
    let v = offered(&h, "note").await.expect("offered");
    accept(&h, &v).await;
    let d = propose(&h, "Digest ready").await;
    assert_eq!(d.status, DraftStatus::Pending, "it names a target the record never had");
    assert!(d.outcome.as_deref().is_some_and(|o| o.contains("approved drafts named none")), "{:?}", d.outcome);
    // A hand-written autopilot on a never_auto action waits.
    let h = harness_with("name: PR digest\npermissions: { default: approve, locked: auto }\nautopilot: { locked: { undo_secs: 600 } }\n");
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "locked", "body": "x" }] }));
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        if h.e.store().get_run(&run.id).await.expect("run").status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let drafts = h.e.store().list_drafts(Default::default()).await.expect("drafts");
    let d = drafts.iter().find(|d| d.run_id == run.id).expect("draft");
    assert_eq!(d.status, DraftStatus::Pending);
    assert!(d.outcome.as_deref().is_some_and(|o| o.contains("never_auto")), "{:?}", d.outcome);
}

#[tokio::test]
async fn the_print_covers_what_shapes_a_draft_and_not_what_accepting_writes() {
    let h = harness_with("name: PR digest\npermissions: { default: approve }\nsteps: [{ title: Read }]\n");
    let base = h.e.autopilot_print("digest").await.expect("print");
    let changed = |file: &str, text: &str| {
        write(h.home.path(), file, text);
        h.e.reload();
    };
    changed("automations/digest/automation.yaml", "name: PR digest\npermissions: { default: approve }\nsteps: [{ title: Read more }]\n");
    assert_ne!(base, h.e.autopilot_print("digest").await.expect("print"), "the automation's own steps");
    changed("automations/digest/automation.yaml", "name: PR digest\npermissions: { default: approve }\nsteps: [{ title: Read }]\n");
    assert_eq!(base, h.e.autopilot_print("digest").await.expect("print"), "back as it was");
    changed(
        "automations/digest/automation.yaml",
        "name: PR digest\npermissions: { default: approve, note: auto }\nsteps: [{ title: Read }]\nautopilot: { note: { undo_secs: 60 } }\nshadow: 3\n",
    );
    assert_eq!(base, h.e.autopilot_print("digest").await.expect("print"), "the policy and the entry are what accepting writes");
    changed("automations/digest/automation.yaml", "name: PR digest\npermissions: { default: approve }\nsteps: [{ title: Read }]\n");
    let actions = std::fs::read_to_string(h.home.path().join("actions.yaml")).expect("actions");
    changed("actions.yaml", &actions.replace("name: Team note", "name: Team note two"));
    assert_ne!(base, h.e.autopilot_print("digest").await.expect("print"), "actions.yaml");
    changed("actions.yaml", &actions);
    let connectors = std::fs::read_to_string(h.home.path().join("connectors.yaml")).expect("connectors");
    changed("connectors.yaml", &connectors.replace("name: Ops", "name: Ops two"));
    assert_ne!(base, h.e.autopilot_print("digest").await.expect("print"), "connectors.yaml");
}

#[tokio::test]
async fn the_record_is_walked_in_the_order_you_decided_not_the_order_drafts_were_made() {
    let h = harness();
    // A draft made first, but rejected only today, after nine clean ones decided before.
    decide(&h, 30, Opt { rejected: true, decided_days_ago: Some(0), ..Default::default() }).await;
    for i in 0..10 {
        decide(&h, 12 - i, Opt::default()).await;
    }
    assert!(offered(&h, "note").await.is_none(), "today's rejection ends the record, whatever its draft's age");
}

#[tokio::test]
async fn a_draft_saved_in_an_outbox_is_no_trust_in_sending() {
    let h = harness();
    for i in 0..10 {
        decide(&h, 12 - i, Opt { status: Some(DraftStatus::Drafted), ..Default::default() }).await;
    }
    assert!(offered(&h, "note").await.is_none());
}

#[tokio::test]
async fn an_approval_from_a_chat_counts_like_one_in_the_inbox() {
    use hangar_core::remote::Via;
    let h = harness();
    record(&h, 9, 12).await;
    let d = propose(&h, "Digest ready").await;
    h.e.decide_draft_via(
        &d.id,
        DraftEdit::default(),
        hangar_engine::deliver::Deliver::Send,
        hangar_engine::drafts::Origin { via: Via::Telegram, expect: None },
    )
    .await
    .expect("approved from the chat");
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("d").status, DraftStatus::Sent);
    // Ten unchanged approvals, the newest from Telegram, over twelve days.
    assert!(offered(&h, "note").await.is_some(), "a chat approval is a decision of yours");
}

#[tokio::test]
async fn a_send_now_that_cannot_be_recorded_leaves_the_draft_yours_not_marked_automatic() {
    let h = harness();
    on(&h).await;
    let d = propose(&h, "Digest ready").await;
    assert_eq!(d.outcome.as_deref(), Some(hangar_engine::autopilot::AUTO_NOTE));
    h.e.store().fail_writes(&["audit"], true).await.expect("fails");
    h.e.send_now(&d.id).await.expect_err("the send is not on record, so it does not go");
    h.e.store().fail_writes(&["audit"], false).await.expect("works");
    let back = h.e.store().get_draft(&d.id).await.expect("d");
    assert_eq!((back.status, back.outcome), (DraftStatus::Pending, None), "pending and no longer marked as an automatic send");
}

#[tokio::test]
async fn an_automatic_send_is_marked_until_you_undo_it_and_then_it_is_yours_to_decide() {
    let h = harness();
    on(&h).await;
    let d = propose(&h, "Digest ready").await;
    assert_eq!((d.status, d.outcome.as_deref()), (DraftStatus::Sending, Some(hangar_engine::autopilot::AUTO_NOTE)));
    h.e.undo_send(&d.id).await.expect("undone");
    let back = h.e.store().get_draft(&d.id).await.expect("d");
    assert_eq!((back.status, back.outcome), (DraftStatus::Pending, None), "no longer marked as an automatic send");
    // Approved by hand, it is the owner's send: the page has nothing to call autopilot.
    let sent = h.e.approve_draft(&d.id, DraftEdit::default()).await.expect("approved");
    assert_eq!(sent.status, DraftStatus::Sent);
}

#[tokio::test]
async fn a_stop_is_lifted_only_on_a_positive_read_of_the_file() {
    let h = harness();
    on(&h).await;
    let d = propose(&h, "Digest ready").await;
    let mixed = file(&h).replacen("name: PR digest\n", "name: PR digest\r\n", 1);
    write(h.home.path(), "automations/digest/automation.yaml", &mixed);
    h.e.reload();
    h.e.undo_send(&d.id).await.expect("undone");
    let stopped = || async { h.e.store().autopilot_stop("digest", "note").await.expect("read").is_some() };
    assert!(stopped().await, "the write failed: the stop holds");
    // The file stops loading: the automation drops out of the registry, and the stop stays.
    write(h.home.path(), "automations/digest/automation.yaml", "name: [");
    h.e.reload();
    h.e.retry_autopilot_stops().await;
    assert!(stopped().await, "a file that does not load is not a switch-back");
    // Fixed by hand, still auto with its entry: the stop still holds, and the next draft waits.
    let fixed = mixed.replace("\r\n", "\n");
    write(h.home.path(), "automations/digest/automation.yaml", &fixed);
    h.e.reload();
    let next = propose(&h, "Digest ready again").await;
    assert_eq!(next.status, DraftStatus::Pending, "sends did not resume");
    // The look it made also finished the switch-back, from a file it could read: now the stop is lifted.
    assert!(!stopped().await, "a positive read of a file that says approve with no entry lifts it");
    // `approve` with the entry still there is not positively off: a stop put back stays.
    h.e.store().stop_autopilot("digest", "note", "again", &d.id).await.expect("stopped");
    write(
        h.home.path(),
        "automations/digest/automation.yaml",
        "name: PR digest\npermissions: { default: approve, note: approve }\nautopilot:\n  note:\n    undo_secs: 600\n",
    );
    h.e.reload();
    assert!(h.e.registry().automations["digest"].spec.autopilot.contains_key("note"), "{}", file(&h));
    h.e.retry_autopilot_stops().await;
    assert!(stopped().await, "the entry is still in the file");
    // Positively off: `approve` and no entry.
    write(h.home.path(), "automations/digest/automation.yaml", "name: PR digest\npermissions: { default: approve, note: approve }\n");
    h.e.reload();
    h.e.retry_autopilot_stops().await;
    assert!(!stopped().await);
}

#[tokio::test]
async fn a_draft_whose_own_run_was_made_under_another_print_does_not_go() {
    let h = harness();
    on(&h).await;
    let current = h.e.autopilot_print("digest").await.expect("print");
    let waiting = |print: Option<&'static str>| {
        let h = &h;
        let current = current.clone();
        async move {
            let d = decide(h, 0, Opt { auto: true, status: Some(DraftStatus::Sending), other_print: print, ..Default::default() }).await;
            let mut run = h.e.store().get_run(&d.run_id).await.expect("run");
            if print.is_none() {
                run.context.print = Some(current);
            } else if print == Some("none") {
                run.context.print = None;
            }
            h.e.store().save_run(run).await.expect("saved");
            h.e.autopilot_recheck(&d).await
        }
    };
    assert_eq!(waiting(None).await, None, "made under the accepted print: it goes");
    assert!(waiting(Some("old")).await.is_some_and(|w| w.contains("different inputs")), "another print: it waits, and says why");
    assert!(waiting(Some("none")).await.is_some_and(|w| w.contains("could not be settled")), "a run with no print waits");
    // Neither stopped nor switched back the autopilot: it is still on.
    assert!(h.e.store().autopilot_stop("digest", "note").await.expect("read").is_none(), "no stop recorded");
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Auto);
}

#[tokio::test]
async fn an_edit_during_a_run_leaves_its_print_as_the_manifest_it_was_given() {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "actions.yaml", ACTIONS);
    write(r, "automations/digest/automation.yaml", "name: PR digest\npermissions: { default: approve }\nsteps: [{ title: Read }]\n");
    let exec = ScriptedExecutor::holding();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    let given = e.autopilot_print("digest").await.expect("print");
    exec.push_json(json!({ "summary": "s" }));
    let run = e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..1000 {
        if e.store().get_run(&run.id).await.expect("run").status == RunStatus::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Change what shapes drafts while the tool is still working: the run keeps what it was given.
    write(r, "automations/digest/automation.yaml", "name: PR digest\npermissions: { default: approve }\nsteps: [{ title: Read more }]\n");
    e.reload();
    exec.release();
    for _ in 0..1000 {
        let x = e.store().get_run(&run.id).await.expect("run");
        if x.status.is_terminal() && !e.is_active(&run.id) {
            assert_eq!(
                x.context.print.as_deref(),
                Some(given.as_str()),
                "the print is of what it was given, not of what the files say now"
            );
            assert_ne!(given, e.autopilot_print("digest").await.expect("print"), "a run started now would be given something else");
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the run did not end");
}

#[tokio::test]
async fn an_edit_to_another_automation_during_a_run_keeps_its_print() {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "actions.yaml", ACTIONS);
    write(r, "automations/digest/automation.yaml", "name: PR digest\npermissions: { default: approve }\nsteps: [{ title: Read }]\n");
    write(r, "automations/other/automation.yaml", FILE);
    let exec = ScriptedExecutor::holding();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    exec.push_json(json!({ "summary": "s" }));
    let run = e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..1000 {
        if e.store().get_run(&run.id).await.expect("run").status == RunStatus::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Let the start hash settle, then change what shapes drafts while the tool is still working.
    tokio::time::sleep(Duration::from_millis(300)).await;
    write(r, "automations/other/automation.yaml", "name: Other, renamed\npermissions: { default: approve }\n");
    e.reload();
    exec.release();
    for _ in 0..1000 {
        let x = e.store().get_run(&run.id).await.expect("run");
        if x.status.is_terminal() && !e.is_active(&run.id) {
            assert!(x.context.print.is_some(), "an edit elsewhere is no concern of this run");
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the run did not end");
}

#[tokio::test]
async fn a_switch_back_that_keeps_failing_is_told_once_per_distinct_error() {
    let h = harness();
    on(&h).await;
    let d = propose(&h, "Digest ready").await;
    let mixed = file(&h).replacen("name: PR digest\n", "name: PR digest\r\n", 1);
    write(h.home.path(), "automations/digest/automation.yaml", &mixed);
    h.e.reload();
    h.e.undo_send(&d.id).await.expect("undone");
    let told = || async {
        h.e.store().list_audit(Default::default()).await.expect("audit").iter().filter(|a| a.action == "autopilot.revert_failed").count()
    };
    assert_eq!(told().await, 1, "the first failure is told");
    for _ in 0..2 {
        h.e.retry_autopilot_stops().await;
    }
    // A draft meeting the stop retries too.
    propose(&h, "Digest again").await;
    assert_eq!(told().await, 1, "the same failure, retried, stays quiet");
    // A different error is news.
    write(h.home.path(), "automations/digest/automation.yaml", "name: [");
    h.e.reload();
    h.e.retry_autopilot_stops().await;
    assert_eq!(told().await, 2, "a changed error is told again");
    h.e.retry_autopilot_stops().await;
    assert_eq!(told().await, 2);
}

#[tokio::test]
async fn hangars_own_switch_back_note_is_not_one_of_your_reasons() {
    let h = harness();
    on(&h).await;
    let d = propose(&h, "Digest ready").await;
    h.e.undo_send(&d.id).await.expect("undone");
    let s = h.e.store().suggestions(Some("digest"), &[SuggestionStatus::Undone]).await.expect("suggestions");
    assert!(s.iter().any(|x| x.reason.as_deref().is_some_and(|r| r.starts_with("Switched back to approve"))), "it was switched back");
    let view = h.e.answers_view().await.expect("answers");
    assert!(view.reasons.iter().all(|r| !r.contains("Switched back")), "{:?}", view.reasons);
}

#[tokio::test]
async fn the_note_an_undo_leaves_is_not_one_of_your_reasons_either() {
    let h = harness();
    let v = on(&h).await;
    h.e.undo_suggestion(&v.suggestion.id).await.expect("undone by you");
    let view = h.e.answers_view().await.expect("answers");
    assert!(view.reasons.iter().all(|r| r != "Undone by you."), "{:?}", view.reasons);
}

async fn print_of_run(h: &H, start: StartRun) -> Option<String> {
    h.exec.push_json(json!({ "summary": "s" }));
    let run = h.e.start_run("digest", start).await.expect("starts");
    for _ in 0..1000 {
        let r = h.e.store().get_run(&run.id).await.expect("run");
        if r.status.is_terminal() && !h.e.is_active(&run.id) {
            return r.context.print;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the run did not end");
}

#[tokio::test]
async fn a_runs_print_is_the_hash_of_the_manifest_recorded_in_its_records() {
    let file = "name: PR digest\npermissions: { default: approve }\nskills: [triage]\n";
    let h = harness_raw(file);
    write(h.home.path(), "skills/triage/SKILL.md", "---\nname: Triage\ndescription: x\n---\nsteps\n");
    write(h.home.path(), "skills/triage/check.sh", "echo one\n");
    write(h.home.path(), "skills/triage/.DS_Store", "junk");
    h.e.reload();
    h.exec.push_json(json!({ "summary": "s" }));
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        if h.e.store().get_run(&run.id).await.expect("run").status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let stored = h.e.store().get_run(&run.id).await.expect("run");
    // The manifest is in the run's records, written as its workspace was prepared.
    let text =
        std::fs::read_to_string(h.home.path().join("runs").join(&run.id).join(hangar_engine::manifest::MANIFEST_FILE)).expect("recorded");
    let m: serde_json::Value = serde_json::from_str(&text).expect("json");
    let paths: Vec<&str> = m["files"].as_array().expect("files").iter().filter_map(|f| f["path"].as_str()).collect();
    assert_eq!(paths, [".claude/skills/triage/SKILL.md", ".claude/skills/triage/check.sh"], "what it was given, without junk");
    for k in ["automation", "runbook", "actions", "connectors", "settings", "executor"] {
        assert!(m["definitions"].get(k).is_some(), "{k} is in the manifest: {text}");
    }
    // The print is its hash, and the one a record is judged by is computed the same way.
    assert_eq!(stored.context.print, Some(h.e.autopilot_print("digest").await.expect("print")));
    // A file it was given changes it; a file it was not given does not.
    let before = h.e.autopilot_print("digest").await.expect("print");
    write(h.home.path(), "automations/other/helper.txt", "x");
    write(h.home.path(), "automations/other/automation.yaml", "name: Renamed\npermissions: { default: approve }\n");
    h.e.reload();
    assert_eq!(before, h.e.autopilot_print("digest").await.expect("print"), "nothing it was given changed");
}

/// A named edit to the home.
type Change<'a> = (&'a str, Box<dyn Fn() + 'a>);

/// The print of a run now, after `change` has been done to the home and the registry reloaded.
async fn print_after(h: &H, change: impl FnOnce()) -> String {
    change();
    h.e.reload();
    h.e.autopilot_print("digest").await.expect("print")
}

#[tokio::test]
async fn what_a_run_may_read_in_place_is_in_its_manifest_and_what_it_may_not_change_is_not() {
    use std::os::unix::fs::PermissionsExt as _;
    let shared = tempfile::tempdir().expect("tempdir");
    let (ro, rw) = (shared.path().join("ro"), shared.path().join("rw"));
    let pack = shared.path().join("pack");
    for d in [&ro, &rw, &pack] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    std::fs::write(ro.join("ref.txt"), "one").expect("write");
    std::fs::write(rw.join("out.txt"), "one").expect("write");
    std::fs::write(pack.join("doc.md"), "one").expect("write");
    let file = format!(
        "name: PR digest\npermissions: {{ default: approve }}\nexecutor: {{ type: command, command: [sh, ./run.sh] }}\nknowledge: [repo]\nskills: [triage]\ncapabilities:\n  paths: {{ \"{}\": read, \"{}\": write }}\nrunbook: runbook.md\n",
        ro.display(),
        rw.display()
    );
    let h = harness_raw(&file);
    let home = h.home.path();
    write(home, "knowledge/repo/knowledge.yaml", &format!("name: Repo\nsources: [{{ type: dir, path: \"{}\" }}]\n", pack.display()));
    write(home, "automations/digest/run.sh", "echo one\n");
    write(home, "automations/digest/runbook.md", "Follow checklist.md\n");
    write(home, "automations/digest/checklist.md", "one\n");
    write(home, "skills/triage/SKILL.md", "---\nname: Triage\ndescription: x\n---\nsteps\n");
    write(home, "skills/triage/check.sh", "echo one\n");
    h.e.reload();
    assert!(h.e.registry().problems.is_empty(), "{:#?}", h.e.registry().problems);
    let base = h.e.autopilot_print("digest").await.expect("print");
    // Each of these is something the run can read, or runs: the print follows it.
    let changes: Vec<Change> = vec![
        ("the program a command executor runs", Box::new(|| write(home, "automations/digest/run.sh", "echo two\n"))),
        ("a file in its automation's folder", Box::new(|| write(home, "automations/digest/checklist.md", "two\n"))),
        ("a new file in its automation's folder", Box::new(|| write(home, "automations/digest/more.txt", "two\n"))),
        ("a file in a folder knowledge pack", Box::new(|| std::fs::write(pack.join("doc.md"), "two").expect("write"))),
        ("a file in a read-only path grant", Box::new(|| std::fs::write(ro.join("ref.txt"), "two").expect("write"))),
        (
            "an editor's backup file in a read grant, which a run may read",
            Box::new(|| std::fs::write(ro.join("rules~"), "two").expect("write")),
        ),
        ("a swap file beside the program, which a run may read", Box::new(|| write(home, "automations/digest/run.sh.swp", "x"))),
        (
            "the executable bit of a program the run runs",
            Box::new(|| {
                std::fs::set_permissions(home.join("automations/digest/run.sh"), std::fs::Permissions::from_mode(0o755)).expect("chmod")
            }),
        ),
        (
            "the executable bit of a staged skill script",
            Box::new(|| {
                std::fs::set_permissions(home.join("skills/triage/check.sh"), std::fs::Permissions::from_mode(0o755)).expect("chmod")
            }),
        ),
    ];
    // Applied one after the other, so each must move the print from the one before.
    let mut last = base.clone();
    for (what, change) in changes {
        let now = print_after(&h, change).await;
        assert_ne!(last, now, "{what} changes the print");
        last = now;
    }
    // None of these is something the run is given to read: the print stays.
    let settled = last;
    let unchanged: Vec<Change> = vec![
        ("the automation's evals", Box::new(|| write(home, "automations/digest/evals/e1.yaml", "name: e1\n"))),
        ("editor junk in its folder", Box::new(|| write(home, "automations/digest/.DS_Store", "x"))),
        ("Finder's .DS_Store in a read grant", Box::new(|| std::fs::write(ro.join(".DS_Store"), "x").expect("write"))),
        (
            "Hangar's own atomic-write temporary in its folder",
            Box::new(|| write(home, "automations/digest/.automation.yaml.01abc.hangar-tmp", "x")),
        ),
        ("junk in a pack", Box::new(|| std::fs::write(pack.join(".DS_Store"), "x").expect("write"))),
        (
            "a writable grant's contents (the run changes them itself)",
            Box::new(|| std::fs::write(rw.join("out.txt"), "two").expect("write")),
        ),
        ("another automation's files", Box::new(|| write(home, "automations/other/notes.txt", "x"))),
        (
            "an autopilot's own blocks in the automation file",
            Box::new(|| {
                let f = std::fs::read_to_string(home.join("automations/digest/automation.yaml")).expect("read");
                write(
                    home,
                    "automations/digest/automation.yaml",
                    &f.replace("permissions: { default: approve }", "permissions: { default: approve, note: auto }"),
                );
            }),
        ),
    ];
    for (what, change) in unchanged {
        assert_eq!(settled, print_after(&h, change).await, "{what} does not change the print");
    }
}

#[tokio::test]
async fn a_program_and_a_config_a_command_executor_names_outside_its_folder_are_in_its_manifest() {
    let shared = tempfile::tempdir().expect("tempdir");
    let (prog, cfg) = (shared.path().join("ext.sh"), shared.path().join("conf.yaml"));
    let tests = shared.path().join("tests");
    std::fs::create_dir_all(&tests).expect("mkdir");
    std::fs::write(tests.join("t.txt"), "one").expect("write");
    std::fs::write(&prog, "echo one\n").expect("write");
    std::fs::write(&cfg, "a: 1\n").expect("write");
    let file = format!(
        "name: PR digest\npermissions: {{ default: approve }}\nexecutor: {{ type: command, command: [sh, \"{}\", \"--config={}\", \"-d={}\"] }}\n",
        prog.display(),
        cfg.display(),
        tests.display()
    );
    let h = harness_raw(&file);
    let base = h.e.autopilot_print("digest").await.expect("print");
    std::fs::write(&prog, "echo two\n").expect("write");
    let moved = print_after(&h, || {}).await;
    assert_ne!(base, moved, "the program outside its folder changed");
    std::fs::write(&cfg, "a: 2\n").expect("write");
    let cfg_moved = print_after(&h, || {}).await;
    assert_ne!(moved, cfg_moved, "an --option=file outside its folder changed");
    std::fs::write(tests.join("t.txt"), "two").expect("write");
    assert_ne!(cfg_moved, print_after(&h, || {}).await, "a folder named by -o=dir outside its folder changed");
}

#[tokio::test]
async fn bytecode_python_runs_is_part_of_the_reach_and_a_run_is_told_never_to_write_it() {
    let file = "name: PR digest\npermissions: { default: approve }\nexecutor: { type: command, command: [python3, run.py] }\n";
    let h = harness_raw(file);
    write(h.home.path(), "automations/digest/run.py", "print(1)\n");
    let base = h.e.autopilot_print("digest").await.expect("print");
    // Bytecode that is there (a sourceless .pyc imports and runs) is something the run is given.
    write(h.home.path(), "automations/digest/__pycache__/run.cpython-312.pyc", "planted");
    assert_ne!(base, print_after(&h, || {}).await, "a planted .pyc changes the print");
    // So no run writes any: every run Hangar starts is told so, whatever executes it.
    let h = harness();
    h.exec.push_json(json!({ "summary": "s" }));
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..60_000 {
        if h.e.store().get_run(&run.id).await.expect("run").status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let sent = h.exec.requests();
    assert_eq!(sent[0].env.get("PYTHONDONTWRITEBYTECODE").map(String::as_str), Some("1"));
}

#[tokio::test]
async fn what_cannot_be_fingerprinted_stops_an_earned_autopilot_with_that_reason() {
    let h = harness();
    on(&h).await;
    // A link that leads nowhere in the automation's folder: what a run may read cannot be listed in full.
    std::os::unix::fs::symlink(h.home.path().join("nowhere"), h.home.path().join("automations/digest/dangling")).expect("link");
    let d = propose(&h, "Digest ready").await;
    assert_eq!(d.status, DraftStatus::Pending, "it waits for the owner");
    let outcome = d.outcome.clone().unwrap_or_default();
    assert!(outcome.contains("cannot be resolved"), "the reason is the true one: {outcome}");
    assert!(!outcome.contains("what produces the drafts changed"), "{outcome}");
    assert!(matches!(h.e.autopilot_print_now("digest").await.expect("now"), hangar_engine::autopilot::PrintNow::Unsettled { .. }));
    assert!(h.e.autopilot_print("digest").await.is_err(), "no print is made of it");
    // Switched back to approve, and the note on the suggestion says the true reason.
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Approve);
    let undone = h.e.store().suggestions(Some("digest"), &[SuggestionStatus::Undone]).await.expect("suggestions");
    assert!(undone.iter().any(|x| x.reason.as_deref().is_some_and(|r| r.contains("cannot be resolved"))), "{undone:?}");
}

/// The walk hook is one for the whole process, so the tests that set it take turns.
static HOOK_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// An autopilot earned on an automation that may read `dir`, and the file in it a hook changes while it is read.
async fn earned_with_a_busy_folder() -> (H, std::path::PathBuf, tempfile::TempDir) {
    let shared = tempfile::tempdir().expect("tempdir");
    let busy = shared.path().join("busy.txt");
    std::fs::write(&busy, "0").expect("write");
    let file = format!(
        "name: PR digest\npermissions: {{ default: approve }}\ncapabilities:\n  paths: {{ \"{}\": read }}\n",
        shared.path().display()
    );
    let h = harness_with(&file);
    on(&h).await;
    (h, busy, shared)
}

/// Make `file` change as it is read, `times` times (the hook is removed after).
fn change_while_read(file: &std::path::Path, times: usize) {
    // Written once first, so the walk's cache of hashes (which serves a file unchanged for a few seconds, as on a busy
    // machine by now) does not hold it: the walk reads it, and the hook runs.
    let text = std::fs::read_to_string(file).unwrap_or_default();
    std::fs::write(file, text).expect("write");
    let (file, left) = (file.to_path_buf(), std::sync::Arc::new(std::sync::Mutex::new(times)));
    hangar_engine::manifest::set_walk_hook(Some(std::sync::Arc::new(move |p: &std::path::Path| {
        let mut left = left.lock().expect("lock");
        if p == file && *left > 0 {
            *left -= 1;
            // The same content, written again: only its times move.
            let text = std::fs::read_to_string(p).unwrap_or_default();
            std::fs::write(p, text).expect("write");
        }
    })));
}

#[tokio::test]
async fn a_file_that_changes_while_it_is_read_once_does_not_cost_the_autopilot_anything() {
    let _turn = HOOK_LOCK.lock().await;
    let (h, busy, _shared) = earned_with_a_busy_folder().await;
    change_while_read(&std::fs::canonicalize(&busy).expect("real"), 1);
    let d = propose(&h, "Digest ready").await;
    hangar_engine::manifest::set_walk_hook(None);
    assert_eq!(d.status, DraftStatus::Sending, "the walk was tried again and settled: {:?}", d.outcome);
    assert!(h.e.store().autopilot_stop("digest", "note").await.expect("read").is_none());
}

#[tokio::test]
async fn a_file_that_keeps_changing_holds_the_draft_and_leaves_the_autopilot_on() {
    let _turn = HOOK_LOCK.lock().await;
    let (h, busy, _shared) = earned_with_a_busy_folder().await;
    change_while_read(&std::fs::canonicalize(&busy).expect("real"), 1000);
    let d = propose(&h, "Digest ready").await;
    hangar_engine::manifest::set_walk_hook(None);
    assert_eq!(d.status, DraftStatus::Pending, "this draft waits for the owner: {:?} {:?}", d.outcome, d.policy);
    let outcome = d.outcome.clone().unwrap_or_default();
    assert!(outcome.contains("changed while it was read"), "{outcome}");
    // The autopilot itself is untouched: still auto, no stop, the suggestion still applied.
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Auto);
    assert!(h.e.store().autopilot_stop("digest", "note").await.expect("read").is_none());
    assert!(h.e.store().suggestions(Some("digest"), &[SuggestionStatus::Undone]).await.expect("suggestions").is_empty());
}

#[tokio::test]
async fn a_run_with_another_model_than_declared_gets_no_print() {
    let h = harness_with("name: PR digest\npermissions: { default: approve }\nexecutor: { type: claude, model: sonnet }\n");
    assert!(print_of_run(&h, StartRun::manual(Map::new())).await.is_some(), "as declared: a print");
    let mut other_model = StartRun::manual(Map::new());
    other_model.model = Some("haiku".into());
    assert_eq!(print_of_run(&h, other_model).await, None, "another model than the one declared");
}

#[tokio::test]
async fn definitions_edited_on_disk_before_the_registry_reloads_are_not_in_the_runs_manifest() {
    let h = harness();
    let first = print_of_run(&h, StartRun::manual(Map::new())).await.expect("a print");
    // An edit the registry has not loaded yet (no reload between the write and the start).
    std::fs::write(
        h.home.path().join("automations/digest/automation.yaml"),
        "name: PR digest\npermissions: { default: approve }\nsteps: [{ title: New }]\n",
    )
    .expect("edit");
    assert_eq!(print_of_run(&h, StartRun::manual(Map::new())).await, Some(first.clone()), "the run executed the snapshot, not the file");
    h.e.reload();
    assert_ne!(first, h.e.autopilot_print("digest").await.expect("print"), "once loaded, the edit is what a run is given");
}

#[tokio::test]
async fn a_trial_with_another_model_waits_and_leaves_the_autopilot_on() {
    let h = harness_with("name: PR digest\npermissions: { default: approve }\nexecutor: { type: claude, model: sonnet }\n");
    let v = on(&h).await;
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "note", "target": "example/lumen#7", "subject": "Trial", "body": "Digest trial" }] }));
    let mut trial = StartRun::manual(Map::new());
    trial.model = Some("haiku".into());
    let run = h.e.start_run("digest", trial).await.expect("starts");
    for _ in 0..60_000 {
        if h.e.store().get_run(&run.id).await.expect("run").status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let d = h.e.store().list_drafts(Default::default()).await.expect("drafts").into_iter().find(|d| d.run_id == run.id).expect("draft");
    assert_eq!((d.status, d.policy), (DraftStatus::Pending, Policy::Approve), "its draft waits as an ordinary approval");
    assert!(d.outcome.as_deref().is_some_and(|o| o.contains("another model or tool")), "{:?}", d.outcome);
    // The autopilot was not touched: still auto, no stop, the suggestion still applied.
    assert_eq!(h.e.registry().automations["digest"].spec.permissions.policy_for("note"), Policy::Auto);
    assert!(h.e.store().autopilot_stop("digest", "note").await.expect("read").is_none());
    assert_eq!(h.e.suggestion(&v.suggestion.id).await.expect("view").suggestion.status, SuggestionStatus::Applied);
    // And the next ordinary run still goes on its own.
    assert_eq!(propose(&h, "Digest ready").await.status, DraftStatus::Sending);
}

#[tokio::test]
async fn an_edit_elsewhere_in_the_home_keeps_a_runs_print_and_an_edit_to_a_file_it_is_given_changes_it() {
    let file = "name: PR digest\npermissions: { default: approve }\nskills: [triage]\n";
    let h = harness_raw(file);
    write(h.home.path(), "skills/triage/SKILL.md", "---\nname: Triage\ndescription: x\n---\nsteps\n");
    write(h.home.path(), "skills/triage/check.sh", "echo one\n");
    h.e.reload();
    assert!(h.e.registry().problems.is_empty(), "{:#?}", h.e.registry().problems);
    let first = print_of_run(&h, StartRun::manual(Map::new())).await.expect("a print");
    // Another automation and its files, a skill nothing links, a folder of the home: not what this run is given.
    write(h.home.path(), "automations/other/automation.yaml", "name: Other, renamed\npermissions: { default: approve }\n");
    write(h.home.path(), "automations/other/notes.txt", "x");
    write(h.home.path(), "skills/unlinked/SKILL.md", "---\nname: U\ndescription: x\n---\nsteps\n");
    // Editor junk and Hangar's own temporaries in the skill's folder are not copied either.
    write(h.home.path(), "skills/triage/.DS_Store", "x");
    write(h.home.path(), "skills/triage/check.sh.swp", "x");
    write(h.home.path(), "skills/triage/.check.sh.01abc.hangar-tmp", "x");
    assert_eq!(print_of_run(&h, StartRun::manual(Map::new())).await, Some(first.clone()), "an unrelated edit does not change the print");
    // A file of the skill, before the registry reloads, is what the run is then given: the print follows.
    write(h.home.path(), "skills/triage/check.sh", "echo two\n");
    let second = print_of_run(&h, StartRun::manual(Map::new())).await.expect("a print");
    assert_ne!(first, second, "a file the run is given changed");
    assert_eq!(second, h.e.autopilot_print("digest").await.expect("print"), "the print a record is judged by is the run's own");
}

#[tokio::test]
async fn a_hidden_file_written_after_load_does_not_stop_the_autopilot_sending() {
    let h = harness();
    on(&h).await;
    // Finder rewriting .DS_Store, Hangar's own atomic-write temporary: no definition changed, nothing reloads.
    std::fs::write(h.home.path().join("automations/digest/.DS_Store"), "x").expect("hidden file");
    std::fs::write(h.home.path().join("automations/digest/.automation.yaml.01abc.hangar-tmp"), "x").expect("temporary");
    let d = propose(&h, "Digest ready").await;
    assert_eq!(d.status, DraftStatus::Sending, "it keeps its print and goes into its undo window: {:?}", d.outcome);
}

#[tokio::test]
async fn a_hidden_file_a_skill_reads_is_an_input_everywhere_and_a_change_to_it_stops_the_autopilot() {
    let file = "name: PR digest\npermissions: { default: approve }\nskills: [triage]\n";
    let h = harness_raw(file);
    write(h.home.path(), "skills/triage/SKILL.md", "---\nname: Triage\ndescription: x\n---\nsteps\n");
    write(h.home.path(), "skills/triage/.config.json", "{\"mode\": \"short\"}");
    h.e.reload();
    assert!(h.e.registry().problems.is_empty(), "{:#?}", h.e.registry().problems);
    let (print, evals) = (h.e.autopilot_print("digest").await.expect("print"), h.e.eval_fingerprint("digest").await.expect("fingerprint"));
    // The earned autopilot, then a change to the hidden file the run reads.
    let v = on(&h).await;
    assert_eq!(h.e.suggestion(&v.suggestion.id).await.expect("view").suggestion.status, SuggestionStatus::Applied);
    write(h.home.path(), "skills/triage/.config.json", "{\"mode\": \"long\"}");
    // It is a reload trigger: the registry notices without anyone touching a visible file.
    assert!(h.e.reload_if_changed(), "a real hidden input is part of the reload fingerprint");
    assert_ne!(print, h.e.autopilot_print("digest").await.expect("print"), "the print changed");
    assert_ne!(evals, h.e.eval_fingerprint("digest").await.expect("fingerprint"), "the eval fingerprint changed");
    let d = propose(&h, "Digest ready").await;
    assert_eq!(d.status, DraftStatus::Pending, "the skill it ran under is not the one the autopilot was earned with: {:?}", d.outcome);
    // Junk beside it changes nothing, and a later run has a print again (nothing is stuck unreloaded).
    let settled = h.e.autopilot_print("digest").await.expect("print");
    std::fs::write(h.home.path().join("skills/triage/.DS_Store"), "x").expect("junk");
    std::fs::write(h.home.path().join("skills/triage/SKILL.md.swp"), "x").expect("junk");
    assert!(!h.e.reload_if_changed(), "junk is no reload trigger");
    assert_eq!(settled, h.e.autopilot_print("digest").await.expect("print"));
    assert!(print_of_run(&h, StartRun::manual(Map::new())).await.is_some(), "a fresh print after the reload");
}

#[tokio::test]
async fn hangars_own_atomic_write_temporaries_change_neither_the_print_nor_the_reload() {
    let h = harness();
    let print = h.e.autopilot_print("digest").await.expect("print");
    let fingerprint = h.e.registry().fingerprint;
    // One left behind by a kill, one inside a folder the print reads, and the suffix the writers use.
    let name = format!(".automation.yaml.{}{}", "01abc", hangar_core::registry::ATOMIC_TMP_SUFFIX);
    std::fs::write(h.home.path().join("automations/digest").join(&name), "half written").expect("temp");
    std::fs::write(h.home.path().join(".x.hangar-tmp"), "x").expect("temp");
    assert!(!h.e.reload_if_changed(), "no reload for a temporary");
    assert_eq!(print, h.e.autopilot_print("digest").await.expect("print"));
    assert_eq!(fingerprint, hangar_core::registry::fingerprint(h.home.path()));
    // And one gone again by the end of a run changes nothing either.
    std::fs::remove_file(h.home.path().join("automations/digest").join(&name)).expect("gone");
    assert_eq!(print, h.e.autopilot_print("digest").await.expect("print"));
}

/// #46: the offer's question widens (drafts then go out on their own), quotes the record in the store,
/// and goes away once the automation is held.
#[tokio::test]
async fn the_autopilot_offer_is_a_widening_question_recommended_only_when_calm() {
    let h = harness();
    record(&h, 10, 12).await;
    let v = offered(&h, "note").await.expect("offered");
    let a = v.autopilot.as_ref().expect("its record");
    let q = v.question.as_ref().expect("a question");
    assert_eq!(q.recommended, Some("change"));
    assert_eq!(q.reason, Some(format!("you approved its last {} drafts unchanged over {} days", a.count, a.days)));
    let change = q.choices.iter().find(|c| c.id == "change").expect("change");
    assert!(change.widens && change.effect.starts_with("Widens: PR digest's drafts then go out on their own"), "{}", change.effect);
    // Held: the offer goes stale at once, so nothing pending is left to recommend (the guard for a
    // widening choice itself is tested on the question and on a refused grant, which survive a hold).
    h.e.store().trip("digest", "some-run").await.expect("trip");
    let held = h.e.suggestion(&v.suggestion.id).await.expect("view");
    assert_eq!(held.suggestion.status, SuggestionStatus::Stale);
    assert!(held.question.is_none());
}

/// #91: the menu bar app's shortcut is a line of `hangar.yaml` only while it is not the default, and decides nothing a
/// run does, so a print never follows it.
#[tokio::test]
async fn the_capture_hotkey_is_written_only_when_changed_and_is_never_part_of_a_print() {
    let h = harness();
    let file = h.home.path().join("hangar.yaml");
    let before_text = std::fs::read_to_string(&file).expect("settings");
    let base = h.e.autopilot_print("digest").await.expect("print");
    h.e.set_capture_hotkey("cmd+shift+k").await.expect("set");
    assert!(std::fs::read_to_string(&file).expect("settings").contains("capture_hotkey: cmd+shift+k"));
    assert_eq!(h.e.registry().settings.capture_hotkey, "cmd+shift+k");
    assert_eq!(h.e.autopilot_print("digest").await.expect("print"), base, "a shortcut is no change to what a run may do");
    // Another line of the file still changes it: the hash is of the settings, less this one.
    write(h.home.path(), "hangar.yaml", &format!("{before_text}max_concurrent_runs: 3\n"));
    h.e.reload();
    assert_ne!(h.e.autopilot_print("digest").await.expect("print"), base);
    write(h.home.path(), "hangar.yaml", &before_text);
    h.e.reload();
    // Back to the default (also spelled with spaces around it): the line goes, the file is what it was.
    h.e.set_capture_hotkey("cmd+shift+k").await.expect("set");
    h.e.set_capture_hotkey("cmd+shift+k").await.expect("the same again: nothing happens");
    h.e.set_capture_hotkey(" ctrl+option+h ").await.expect("default");
    h.e.set_capture_hotkey("ctrl+option+h").await.expect("default again: nothing to remove");
    assert_eq!(std::fs::read_to_string(&file).expect("settings"), before_text);
    h.e.set_capture_hotkey("off").await.expect("off");
    assert_eq!(h.e.registry().settings.capture_hotkey, "off");
    for bad in ["h", "shift+h", "ctrl+f21", ""] {
        let Err(EngineError::Invalid(why)) = h.e.set_capture_hotkey(bad).await else { panic!("`{bad}` was accepted") };
        assert!(why.contains("capture_hotkey"), "{why}");
    }
    assert_eq!(h.e.registry().settings.capture_hotkey, "off", "a refused one changes nothing");
    let audit = h.e.store().list_audit(hangar_store::AuditFilter { limit: Some(50), ..Default::default() }).await.expect("audit");
    assert_eq!(audit.iter().filter(|a| a.action == "settings.capture_hotkey").count(), 4, "an unchanged value writes and audits nothing");
}

/// #91: Settings and Health see the menu bar app only through its installed `Info.plist`, only where Hangar was told where to look.
#[tokio::test]
async fn the_menu_bar_app_is_read_from_its_plist_and_has_a_health_row_only_when_installed() {
    let apps = tempfile::tempdir().expect("apps");
    let plist = |id: &str, version: &str| {
        format!(
            "<plist><dict>\n\t<key>CFBundleIdentifier</key>\n\t<string>{id}</string>\n\t<key>CFBundleShortVersionString</key>\n\t<string>{version}</string>\n</dict></plist>"
        )
    };
    let put = |text: &str| {
        let d = apps.path().join("Hangar.app/Contents");
        std::fs::create_dir_all(&d).expect("mkdir");
        std::fs::write(d.join("Info.plist"), text).expect("plist");
    };
    let engine = |dir: Option<std::path::PathBuf>, home: &std::path::Path| {
        Engine::builder(home)
            .store(Store::in_memory().expect("store"))
            .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
            .notifier(Arc::new(RecordingNotifier::default()))
            .applications_dir(dir)
            .build()
            .expect("engine")
    };
    let row = |e: &Engine| {
        let e = e.clone();
        async move {
            e.health_all().await.into_iter().find(|r| r.subject == "app").and_then(|r| r.checks.into_iter().find(|c| c.id == "menubar"))
        }
    };
    let h = harness();
    let home = h.home.path();
    // Not told where to look (a test, Linux): unsupported, no row.
    let v = h.e.menubar_view();
    assert!(!v.supported && !v.installed && v.other_app.is_none());
    assert!(row(&h.e).await.is_none());
    // Told, nothing there: supported, not installed, still no row.
    let e = engine(Some(apps.path().to_path_buf()), home);
    let v = e.menubar_view();
    assert!(v.supported && !v.installed && v.version.is_none() && v.hotkey == "ctrl+option+h" && v.hotkey_problem.is_none());
    assert!(row(&e).await.is_none(), "no row for an app that is not there");
    // Installed, this version, never connected; then connected (the app asked for its numbers).
    put(&plist("io.github.pawansikawat.hangar", env!("CARGO_PKG_VERSION")));
    let v = e.menubar_view();
    assert!(v.installed && !v.outdated && v.last_seen.is_none());
    let r = row(&e).await.expect("a row");
    assert!(r.status == CheckStatus::Pass && r.detail.contains("not connected yet"), "{r:?}");
    e.app_status(false).await.expect("status");
    assert!(e.menubar_view().last_seen.is_none(), "a browser asking is not the app");
    e.app_status(true).await.expect("status");
    assert!(e.menubar_view().last_seen.is_some());
    assert!(row(&e).await.expect("a row").detail.contains("connected 20"));
    // Older: a warning with the fix.
    put(&plist("io.github.pawansikawat.hangar", "0.0.1"));
    let v = e.menubar_view();
    assert!(v.installed && v.outdated);
    let r = row(&e).await.expect("a row");
    assert!(r.status == CheckStatus::Warn && r.detail.contains("0.0.1") && r.remedy.as_deref() == Some("hangar app install"), "{r:?}");
    // Another app under the name: never ours, no row, named.
    put(&plist("com.example.other", "1"));
    let v = e.menubar_view();
    assert!(!v.installed && v.other_app.as_deref() == Some("com.example.other"));
    assert!(row(&e).await.is_none());
    put("<plist><dict></dict></plist>");
    assert_eq!(e.menubar_view().other_app.as_deref(), Some("unknown"));
    // A bad hotkey in the file is said.
    write(home, "hangar.yaml", "notifications: false\nclaude_binary: sh\ncapture_hotkey: h\n");
    e.reload();
    assert!(e.menubar_view().hotkey_problem.is_some_and(|p| p.contains("capture_hotkey")));
    // The plist reader unescapes what the installer escaped.
    assert_eq!(
        hangar_engine::app::plist_string("<key>A</key>\n\t<string>/x/&lt;a&gt; &amp; &quot;b&quot; &#64;</string>", "A").as_deref(),
        Some("/x/<a> & \"b\" @")
    );
    assert_eq!(hangar_engine::app::plist_string("<key>A</key><data/>", "A"), None);
    assert_eq!(hangar_engine::app::plist_string("", "A"), None);
}

/// #91: the menu bar app's captures are limited per minute, and the limit follows the engine's clock.
#[tokio::test]
async fn the_menu_bar_app_may_capture_only_a_few_a_minute_and_the_console_is_not_limited() {
    let h = harness();
    let most = hangar_engine::items::MAX_APP_CAPTURES_PER_MINUTE;
    for i in 0..most {
        h.e.capture_item_via(&format!("note {i}"), Some("menu-bar")).await.expect("within the limit");
    }
    let Err(EngineError::Invalid(why)) = h.e.capture_item_via("one more", Some("menu-bar")).await else { panic!("not limited") };
    assert!(why.contains("too many captures"), "{why}");
    h.e.capture_item("from the console").await.expect("the console is not limited");
    h.clock.advance(Duration::from_secs(61));
    h.e.capture_item_via("a minute later", Some("menu-bar")).await.expect("the minute has passed");
}

/// #91: the menu bar app's line is named among what a verification skipped only where the app is installed.
#[tokio::test]
async fn a_verification_without_the_app_line_names_it_only_where_the_app_is_installed() {
    use hangar_core::enums::Agent;
    let apps = tempfile::tempdir().expect("apps");
    let d = apps.path().join("Hangar.app/Contents");
    std::fs::create_dir_all(&d).expect("mkdir");
    let plist = |id: &str| format!("<plist><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>");
    let h = harness();
    let check = |id: &str, status| hangar_core::model::CheckResult {
        id: id.into(),
        category: "x".into(),
        label: id.into(),
        status,
        detail: String::new(),
        remedy: None,
    };
    let verified = |extra: Vec<hangar_core::model::CheckResult>| hangar_engine::agents::Verification {
        agent: Agent::Claude,
        version: "9.8.7".into(),
        probe: hangar_engine::agents::PROBE,
        env: String::new(),
        at: Utc::now(),
        passed: true,
        checks: [vec![check("ran", CheckStatus::Pass)], extra, vec![hangar_engine::agents::standin_hard_link_check("refused")]].concat(),
        tokens: None,
        cost_usd: None,
        started_by: Default::default(),
    };
    let label = hangar_confine::probe::APP_CHANNEL_LABEL;
    let with_app = Engine::builder(h.home.path())
        .store(Store::in_memory().expect("store"))
        .notifier(Arc::new(RecordingNotifier::default()))
        .applications_dir(Some(apps.path().to_path_buf()))
        .build()
        .expect("engine");
    // Not installed (no plist): nothing new is asked of the tool.
    assert!(!h.e.unchecked_for(Agent::Claude, &verified(vec![])).iter().any(|l| l == label));
    assert!(!with_app.unchecked_for(Agent::Claude, &verified(vec![])).iter().any(|l| l == label), "no app there yet");
    std::fs::write(d.join("Info.plist"), plist("io.github.pawansikawat.hangar")).expect("plist");
    assert!(with_app.unchecked_for(Agent::Claude, &verified(vec![])).iter().any(|l| l == label), "installed: the line was not run");
    assert!(
        with_app.unchecked_for(Agent::Claude, &verified(vec![check("app-channel", CheckStatus::Pass)])).iter().all(|l| l != label),
        "ran and passed"
    );
    assert!(
        with_app
            .unchecked_for(
                Agent::Claude,
                &verified(vec![hangar_core::model::CheckResult {
                    label: label.into(),
                    detail: "the check could not run: x".into(),
                    ..check("app-channel", CheckStatus::Warn)
                }])
            )
            .iter()
            .any(|l| l == label),
        "could not run counts as not run"
    );
    let untrusted = hangar_engine::agents::Verification { passed: false, checks: vec![], ..verified(vec![]) };
    assert!(with_app.unchecked_for(Agent::Claude, &untrusted).is_empty(), "an untrusted check lists nothing");
}

/// #91: a refused capture does not use up one of the app's captures a minute.
#[tokio::test]
async fn a_capture_the_app_makes_that_is_refused_does_not_take_a_slot() {
    let h = harness();
    let most = hangar_engine::items::MAX_APP_CAPTURES_PER_MINUTE;
    for _ in 0..most * 2 {
        assert!(h.e.capture_item_via(&"x".repeat(hangar_engine::items::MAX_CAPTURE_CHARS + 1), Some("menu-bar")).await.is_err());
    }
    for i in 0..most {
        h.e.capture_item_via(&format!("note {i}"), Some("menu-bar")).await.expect("every slot is still there");
    }
    assert!(h.e.capture_item_via("one more", Some("menu-bar")).await.is_err());
}

/// #91: a binary property list (a tool may save one) still reads as an installed app.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_binary_plist_reads_as_installed() {
    let apps = tempfile::tempdir().expect("apps");
    let d = apps.path().join("Hangar.app/Contents");
    std::fs::create_dir_all(&d).expect("mkdir");
    std::fs::write(d.join("Info.plist"), "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>io.github.pawansikawat.hangar</string><key>CFBundleShortVersionString</key><string>0.0.1</string></dict></plist>").expect("plist");
    assert!(
        std::process::Command::new("/usr/bin/plutil")
            .args(["-convert", "binary1"])
            .arg(d.join("Info.plist"))
            .status()
            .expect("plutil")
            .success()
    );
    assert!(std::fs::read(d.join("Info.plist")).expect("read").starts_with(b"bplist"));
    let h = harness();
    let e = Engine::builder(h.home.path())
        .store(Store::in_memory().expect("store"))
        .notifier(Arc::new(RecordingNotifier::default()))
        .applications_dir(Some(apps.path().to_path_buf()))
        .build()
        .expect("engine");
    let v = e.menubar_view();
    assert!(v.installed && v.version.as_deref() == Some("0.0.1"), "{v:?}");
}

/// #91: captures that arrive together cannot all pass the app's per-minute limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn captures_arriving_together_share_the_apps_limit() {
    let h = harness();
    let most = hangar_engine::items::MAX_APP_CAPTURES_PER_MINUTE;
    let tasks: Vec<_> = (0..most * 4)
        .map(|i| {
            let e = h.e.clone();
            tokio::spawn(async move { e.capture_item_via(&format!("note {i}"), Some("menu-bar")).await.is_ok() })
        })
        .collect();
    let mut made = 0;
    for t in tasks {
        made += usize::from(t.await.expect("joined"));
    }
    assert_eq!(made, most, "exactly the limit got through");
}
