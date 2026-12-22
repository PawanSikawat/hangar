//! Soft limits for a run's cost and time (#25): a run over one is only
//! marked; when that happens on enough measured runs and days, Health warns,
//! the owner is told once, and Hangar suggests a new soft limit that stays a
//! bounded step below the hard one. Evals, re-runs, stopped, suspect and
//! other-tool runs never count.

use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use hangar_core::enums::{Agent, CheckStatus, Closure, RunStatus, TriggerKind};
use hangar_core::model::{AuditEntry, Run, RunContext, new_id};
use hangar_core::tune::SuggestionStatus;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::{Engine, EngineError};
use hangar_store::Store;
use serde_json::json;

const REVIEW: &str = "name: Review\nexecutor: { type: claude, max_budget_usd: 5 }\ntimeout_secs: 3600\nlimits:\n  cost: { soft: 1.50 }\n  time: { soft: 20m }\nlifecycle: single\n";
const FILE: &str = "automations/review/automation.yaml";

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    home: tempfile::TempDir,
    e: Engine,
    notes: RecordingNotifier,
}

fn harness(def: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, FILE, def);
    let notes = RecordingNotifier::default();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(notes.clone()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, notes }
}

/// A finished run `days_ago`, costing `usd` and taking `mins`.
fn run(usd: f64, mins: i64, days_ago: i64) -> Run {
    let start: DateTime<Utc> = Utc::now() - Duration::days(days_ago) - Duration::hours(1);
    Run {
        id: new_id(),
        automation_id: "review".into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: "Review".into(),
        status: RunStatus::Succeeded,
        closure: Closure::Closed,
        summary: None,
        error: None,
        inputs: json!({}),
        event: None,
        findings: vec![],
        cost_usd: Some(usd),
        agent: Some(Agent::Claude),
        model: None,
        tokens: None,
        steps: vec![],
        deadline: None,
        context: RunContext::default(),
        created_at: start,
        started_at: Some(start),
        finished_at: Some(start + Duration::minutes(mins)),
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
    }
}

async fn save(e: &Engine, runs: Vec<Run>) {
    for r in runs {
        e.store().save_run(r).await.expect("run");
    }
}

async fn check(e: &Engine, id: &str) -> (CheckStatus, String) {
    let report = e.automation_health("review").await;
    let c = report.checks.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("{id} in {:?}", report.checks));
    (c.status, c.detail.clone())
}

#[tokio::test]
async fn a_soft_limit_passed_again_and_again_warns_once_and_a_bounded_new_one_is_suggested() {
    let h = harness(REVIEW);
    let e = &h.e;
    // Two over: marked, not a warning.
    save(e, vec![run(1.80, 10, 1), run(2.30, 10, 2), run(1.00, 10, 3)]).await;
    assert_eq!(check(e, "limits:cost").await, (CheckStatus::Pass, "2 of its last 3 measured runs over $1.50".into()));
    e.check_limits("review").await;
    assert!(h.notes.sent.lock().expect("lock").is_empty());
    // Four over on four days: a warning, told once, and a new soft limit suggested.
    save(e, vec![run(2.00, 10, 4), run(1.90, 10, 5)]).await;
    let (status, detail) = check(e, "limits:cost").await;
    assert_eq!(status, CheckStatus::Warn);
    assert_eq!(detail, "soft cost limit $1.50 passed in 4 of its last 5 measured runs, on 4 days (median of those $2.00)");
    assert_eq!(check(e, "limits:time").await.0, CheckStatus::Pass, "time is within");
    e.check_limits("review").await;
    e.check_limits("review").await;
    assert_eq!(h.notes.sent.lock().expect("lock").len(), 1, "told once");
    let s = e.store().suggestions(Some("review"), &[]).await.expect("suggestions");
    assert_eq!(s.len(), 1, "one suggestion: {s:?}");
    let s = &s[0];
    assert_eq!((s.facet.as_str(), s.from.as_str(), s.to.as_str(), s.runs, s.days), ("limits.cost.soft", "150", "220", 4, 4));
    // A run over it is marked on its page, against today's limit.
    let over = hangar_engine::limits::over_soft(&e.registry(), &run(1.80, 25, 0));
    assert_eq!(over.len(), 2, "{over:?}");

    // Change: the exact line, with the previewed hash; never a hard limit.
    let p = e.apply_suggestion(&s.id, None, true).await.expect("preview");
    assert_eq!(p.diff, "-   cost: { soft: 1.50 }\n+   cost: { soft: 2.20 }");
    e.apply_suggestion(&s.id, Some(&p.hash), false).await.expect("applied");
    let text = std::fs::read_to_string(h.home.path().join(FILE)).expect("read");
    assert!(text.contains("cost: { soft: 2.20 }") && text.contains("max_budget_usd: 5") && text.contains("timeout_secs: 3600"), "{text}");
    let history = e.history("automation:review", None).await.expect("history");
    assert_eq!(history.rows[0].what, "Soft cost limit: $1.50 → $2.20");
    // Under the new soft limit the warning clears, and that is remembered.
    assert_eq!(check(e, "limits:cost").await.0, CheckStatus::Pass);
    e.check_limits("review").await;
    let audit = e.store().list_audit(Default::default()).await.expect("audit");
    assert!(audit.iter().any(|a| a.action == hangar_engine::limits::CLEARED));
    e.undo_suggestion(&s.id).await.expect("undone");
    assert!(std::fs::read_to_string(h.home.path().join(FILE)).expect("read").contains("cost: { soft: 1.50 }"));
}

#[tokio::test]
async fn only_measured_runs_count() {
    let h = harness(REVIEW);
    let e = &h.e;
    let mut eval = run(9.0, 50, 1);
    eval.eval = Some("set".into());
    eval.kind = hangar_core::model::RunKind::Eval;
    let mut rerun = run(9.0, 50, 2);
    rerun.context.rerun_of = Some("r0".into());
    let mut stopped = run(4.9, 50, 3);
    stopped.stop = Some(hangar_core::model::StopReason::Timeout { limit_secs: 3600 });
    let mut codex = run(9.0, 50, 4);
    codex.agent = Some(Agent::Codex);
    let tripped = run(9.0, 50, 5);
    let mut failed = run(9.0, 50, 6);
    failed.status = RunStatus::Failed;
    let mut unstarted = run(9.0, 50, 7);
    unstarted.started_at = None;
    e.store().audit(AuditEntry::new("hangar", "run.tripped", format!("run:{}", tripped.id), json!({}))).await.expect("audit");
    save(e, vec![eval, rerun, stopped, codex, tripped, failed, unstarted, run(1.0, 5, 8)]).await;
    assert_eq!(check(e, "limits:cost").await, (CheckStatus::Pass, "0 of its last 1 measured runs over $1.50".into()));
    assert_eq!(check(e, "limits:time").await, (CheckStatus::Pass, "0 of its last 1 measured runs over 20 min".into()));
}

#[tokio::test]
async fn near_the_hard_limit_it_only_warns_and_a_soft_limit_never_stops_runs() {
    let h = harness(&REVIEW.replace("max_budget_usd: 5", "max_budget_usd: 2"));
    let e = &h.e;
    save(e, vec![run(1.90, 10, 1), run(1.95, 10, 2), run(1.80, 10, 3)]).await;
    assert_eq!(check(e, "limits:cost").await.0, CheckStatus::Warn);
    e.check_limits("review").await;
    assert!(e.store().suggestions(Some("review"), &[]).await.expect("suggestions").is_empty(), "no soft limit near the hard one");
    // A soft limit at the hard one: a warning, never a load problem.
    let h = harness(&REVIEW.replace("soft: 1.50", "soft: 5"));
    assert_eq!(h.e.registry().problems.len(), 0);
    let (status, detail) = check(&h.e, "limits:cost").await;
    assert_eq!(status, CheckStatus::Warn);
    assert!(detail.contains("not below the hard limit ($5.00)"), "{detail}");
    // A tool that reports no cost: only time applies.
    let h = harness(&REVIEW.replace("{ type: claude, max_budget_usd: 5 }", "{ type: codex }"));
    let (status, detail) = check(&h.e, "limits:cost").await;
    assert_eq!(status, CheckStatus::Warn);
    assert!(detail.contains("does not report a run's cost"), "{detail}");
    assert!(hangar_engine::limits::over_soft(&h.e.registry(), &run(9.0, 1, 0)).is_empty());
    // No limits: no checks at all.
    let h = harness("name: Review\nlifecycle: single\n");
    assert!(!h.e.automation_health("review").await.checks.iter().any(|c| c.id.starts_with("limits:")));
    assert!(matches!(h.e.limit_states("nope").await, Err(EngineError::NotFound(_))));
}

#[tokio::test]
async fn a_pending_suggestion_goes_stale_and_apply_rechecks_the_hard_limit() {
    let h = harness(REVIEW);
    let e = &h.e;
    save(e, vec![run(1.80, 10, 1), run(2.30, 10, 2), run(2.00, 10, 3), run(1.90, 10, 4)]).await;
    e.check_limits("review").await;
    let s = e.store().suggestions(Some("review"), &[]).await.expect("suggestions").remove(0);
    let p = e.apply_suggestion(&s.id, None, true).await.expect("preview");
    // The hard limit lowered since: the change would warn too late.
    write(h.home.path(), FILE, &REVIEW.replace("max_budget_usd: 5", "max_budget_usd: 2.1"));
    e.reload();
    let v = e.suggestion(&s.id).await.expect("view");
    assert_eq!(
        (v.suggestion.status, v.suggestion.reason.as_deref()),
        (SuggestionStatus::Stale, Some("it would no longer stay below the hard limit"))
    );
    assert!(e.apply_suggestion(&s.id, Some(&p.hash), false).await.is_err());
    // The soft limit changed by hand: stale with that reason.
    let h = harness(REVIEW);
    save(&h.e, vec![run(1.80, 10, 1), run(2.30, 10, 2), run(2.00, 10, 3)]).await;
    h.e.check_limits("review").await;
    let s = h.e.store().suggestions(Some("review"), &[]).await.expect("suggestions").remove(0);
    write(h.home.path(), FILE, &REVIEW.replace("soft: 1.50", "soft: 1.75"));
    h.e.reload();
    let v = h.e.suggestion(&s.id).await.expect("view");
    assert_eq!(v.suggestion.reason.as_deref(), Some("its soft cost limit is $1.75 now"));
}

#[tokio::test]
async fn limits_never_mark_evals_changed() {
    let h = harness("name: Review\nexecutor: { type: claude }\nlifecycle: single\n");
    let print = h.e.eval_fingerprint("review").await.expect("print");
    write(h.home.path(), FILE, "name: Review\nexecutor: { type: claude }\nlifecycle: single\nlimits:\n  time: { soft: 10m }\n");
    h.e.reload();
    assert_eq!(h.e.eval_fingerprint("review").await.expect("print"), print);
}

#[tokio::test]
async fn kept_as_is_held_or_unwritable_means_no_new_suggestion() {
    let over = || vec![run(1.80, 10, 1), run(2.30, 10, 2), run(2.00, 10, 3)];
    // Kept as is: that value is not suggested again.
    let h = harness(REVIEW);
    save(&h.e, over()).await;
    h.e.check_limits("review").await;
    let s = h.e.store().suggestions(Some("review"), &[]).await.expect("suggestions").remove(0);
    h.e.dismiss_suggestion(&s.id).await.expect("kept");
    h.e.check_limits("review").await;
    assert_eq!(h.e.store().suggestions(Some("review"), &[]).await.expect("suggestions").len(), 1);
    // Held after a possible prompt injection: nothing new.
    let h = harness(REVIEW);
    save(&h.e, over()).await;
    h.e.store().trip("review", "r-held").await.expect("held");
    h.e.check_limits("review").await;
    assert!(h.e.store().suggestions(Some("review"), &[]).await.expect("suggestions").is_empty());
    // `limits:` on one flow line: Change could not write it, so it is not offered.
    let h = harness("name: Review\nexecutor: { type: claude, max_budget_usd: 5 }\nlimits: { cost: { soft: 1.50 } }\nlifecycle: single\n");
    save(&h.e, over()).await;
    h.e.check_limits("review").await;
    assert!(h.e.store().suggestions(Some("review"), &[]).await.expect("suggestions").is_empty());
    assert_eq!(check(&h.e, "limits:cost").await.0, CheckStatus::Warn, "the warning still shows");
}

#[tokio::test]
async fn a_suggestion_goes_stale_when_its_tool_or_evidence_changes() {
    let over = || vec![run(1.80, 10, 1), run(2.30, 10, 2), run(2.00, 10, 3)];
    let h = harness(REVIEW);
    let runs = over();
    let first = runs[0].id.clone();
    save(&h.e, runs).await;
    h.e.check_limits("review").await;
    let s = h.e.store().suggestions(Some("review"), &[]).await.expect("suggestions").remove(0);
    h.e.store().audit(AuditEntry::new("hangar", "run.flagged", format!("run:{first}"), json!({}))).await.expect("audit");
    let v = h.e.suggestion(&s.id).await.expect("view");
    assert_eq!(v.suggestion.reason.as_deref(), Some("a run it was based on showed signs of prompt injection"));
    // Its tool changed to one that reports no cost.
    let h = harness(REVIEW);
    save(&h.e, over()).await;
    h.e.check_limits("review").await;
    let s = h.e.store().suggestions(Some("review"), &[]).await.expect("suggestions").remove(0);
    write(h.home.path(), FILE, &REVIEW.replace("{ type: claude, max_budget_usd: 5 }", "{ type: codex }"));
    h.e.reload();
    assert_eq!(
        h.e.suggestion(&s.id).await.expect("view").suggestion.reason.as_deref(),
        Some("its AI tool does not report a run's cost now")
    );
    // Held since.
    let h = harness(REVIEW);
    save(&h.e, over()).await;
    h.e.check_limits("review").await;
    let s = h.e.store().suggestions(Some("review"), &[]).await.expect("suggestions").remove(0);
    h.e.store().trip("review", "r-held").await.expect("held");
    assert_eq!(h.e.suggestion(&s.id).await.expect("view").suggestion.reason.as_deref(), Some("the automation is held"));
}

#[tokio::test]
async fn change_refuses_a_value_that_moved_or_a_limit_that_is_gone() {
    let h = harness(REVIEW);
    save(&h.e, vec![run(1.80, 10, 1), run(2.30, 10, 2), run(2.00, 10, 3)]).await;
    h.e.check_limits("review").await;
    let s = h.e.store().suggestions(Some("review"), &[]).await.expect("suggestions").remove(0);
    let p = h.e.apply_suggestion(&s.id, None, true).await.expect("preview");
    h.e.apply_suggestion(&s.id, Some(&p.hash), false).await.expect("applied");
    // Undo needs the file to hold what Change wrote.
    write(h.home.path(), FILE, &REVIEW.replace("soft: 1.50", "soft: 3"));
    h.e.reload();
    let err = h.e.undo_suggestion(&s.id).await.expect_err("moved");
    assert!(err.to_string().contains("has a soft cost limit of $3.00 now"), "{err}");
    write(h.home.path(), FILE, "name: Review\nexecutor: { type: claude, max_budget_usd: 5 }\nlifecycle: single\n");
    h.e.reload();
    let err = h.e.undo_suggestion(&s.id).await.expect_err("gone");
    assert!(err.to_string().contains("no longer has a soft cost limit"), "{err}");
}

#[tokio::test]
async fn a_facet_hangar_does_not_know_is_never_treated_as_a_schedule() {
    let h = harness(REVIEW);
    let s = hangar_core::tune::Suggestion {
        id: new_id(),
        automation_id: "review".into(),
        facet: "something.new".into(),
        from: "a".into(),
        to: "b".into(),
        runs: 1,
        evidence: vec![],
        days: 1,
        cost_usd: None,
        status: SuggestionStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
    };
    assert!(h.e.store().add_suggestion(s.clone()).await.expect("added"));
    let v = h.e.suggestion(&s.id).await.expect("view");
    assert_eq!(v.suggestion.reason.as_deref(), Some("Hangar no longer suggests `something.new`"));
    assert_eq!((v.from_words.as_str(), v.to_words.as_str()), ("a", "b"));
}

#[tokio::test]
async fn a_limit_removed_and_added_again_is_told_again() {
    let h = harness(REVIEW);
    save(&h.e, vec![run(1.80, 10, 1), run(2.30, 10, 2), run(2.00, 10, 3)]).await;
    h.e.check_limits("review").await;
    write(h.home.path(), FILE, "name: Review\nexecutor: { type: claude, max_budget_usd: 5 }\nlifecycle: single\n");
    h.e.reload();
    h.e.check_limits("review").await;
    write(h.home.path(), FILE, REVIEW);
    h.e.reload();
    h.e.check_limits("review").await;
    assert_eq!(h.notes.sent.lock().expect("lock").len(), 2, "told, cleared when removed, told again");
}
