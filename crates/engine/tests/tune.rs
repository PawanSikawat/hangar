//! Settings tuned from Hangar's own records (#14 slice 5): a scheduled
//! automation whose runs keep finding nothing is suggested a slower
//! schedule, and only the owner's Change writes it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use hangar_core::enums::{Closure, RunStatus, TriggerKind};
use hangar_core::model::{AuditEntry, Run, new_id};
use hangar_core::result::Finding;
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

const CI: &str = "name: CI watch\n# watches main\ntrigger:\n  type: schedule\n  cron: '*/30 * * * *'  # every half hour\n";

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
    notes: RecordingNotifier,
}

fn harness(files: &[(&str, &str)]) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    for (id, text) in files {
        write(r, &format!("automations/{id}/automation.yaml"), text);
    }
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

fn finding(title: &str) -> Finding {
    serde_json::from_value(json!({ "title": title })).expect("finding")
}

/// A finished run record `hours` ago.
fn run(automation: &str, trigger: TriggerKind, status: RunStatus, hours: i64, found: bool) -> Run {
    let at = Utc::now() - chrono::Duration::hours(hours);
    Run {
        id: new_id(),
        automation_id: automation.into(),
        case_id: None,
        trigger,
        title: "CI watch".into(),
        status,
        closure: Closure::Closed,
        summary: None,
        error: None,
        inputs: json!({}),
        event: None,
        findings: if found { vec![finding("main is red")] } else { vec![] },
        cost_usd: Some(0.07),
        agent: None,
        model: None,
        tokens: None,
        steps: vec![],
        deadline: None,
        context: Default::default(),
        created_at: at,
        started_at: Some(at),
        finished_at: Some(at),
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
    }
}

/// Ten empty scheduled runs, 14 hours apart (six days), and one 20 days ago
/// that found something.
async fn quiet(e: &Engine, automation: &str) -> Vec<Run> {
    let mut runs: Vec<Run> = (0..10).map(|i| run(automation, TriggerKind::Schedule, RunStatus::Succeeded, 1 + i * 14, false)).collect();
    runs.push(run(automation, TriggerKind::Schedule, RunStatus::Succeeded, 20 * 24, true));
    for r in &runs {
        e.store().save_run(r.clone()).await.expect("save");
    }
    runs
}

async fn save(e: &Engine, r: Run) -> Run {
    e.store().save_run(r.clone()).await.expect("save");
    r
}

fn file(h: &H, id: &str) -> String {
    std::fs::read_to_string(h.home.path().join(format!("automations/{id}/automation.yaml"))).expect("read")
}

#[tokio::test]
async fn a_quiet_schedule_is_suggested_once_and_changed_only_by_the_owner() {
    let h = harness(&[("ci", CI)]);
    let e = &h.e;
    quiet(e, "ci").await;
    // None of these count: a re-run, a run with a note, a cancelled one, a manual one, an eval.
    let mut rerun = run("ci", TriggerKind::Schedule, RunStatus::Failed, 2, false);
    rerun.context.rerun_of = Some("x".into());
    save(e, rerun).await;
    let mut noted = run("ci", TriggerKind::Schedule, RunStatus::Failed, 3, false);
    noted.context.note = Some("try harder".into());
    save(e, noted).await;
    save(e, run("ci", TriggerKind::Schedule, RunStatus::Cancelled, 4, true)).await;
    save(e, run("ci", TriggerKind::Manual, RunStatus::Failed, 5, false)).await;
    let mut eval = run("ci", TriggerKind::Schedule, RunStatus::Failed, 6, false);
    eval.eval = Some("set".into());
    eval.kind = hangar_core::model::RunKind::Eval;
    save(e, eval).await;

    assert_eq!(e.check_suggestions().await, 1);
    assert_eq!(e.check_suggestions().await, 0, "one open suggestion per automation and facet");
    assert_eq!(h.notes.sent.lock().expect("notes").iter().filter(|(t, _)| t == "Run CI watch less often?").count(), 1);
    let views = e.suggestions(Some("ci"), &[SuggestionStatus::Pending]).await.expect("list");
    let v = &views[0];
    assert_eq!((v.suggestion.from.as_str(), v.suggestion.to.as_str()), ("*/30 * * * *", "0 * * * *"));
    assert_eq!((v.suggestion.evidence.len(), v.from_words.as_str(), v.to_words.as_str()), (10, "every 30 minutes", "hourly"));
    assert!(v.suggestion.days >= 5, "{}", v.suggestion.days);
    assert_eq!((v.suggestion.runs, v.suggestion.cost_usd), (10, Some(0.7)));
    let learning = e.learning("ci").await.expect("learning");
    assert_eq!(learning.suggestions.iter().map(|s| s.suggestion.id.as_str()).collect::<Vec<_>>(), [v.suggestion.id.as_str()]);
    assert_eq!(v.per_day, [48.0, 24.0]);
    assert_eq!(v.file, "automations/ci/automation.yaml");
    let id = v.suggestion.id.clone();

    // The preview writes nothing; Change needs the hash it showed.
    let dry = e.apply_suggestion(&id, None, true).await.expect("dry run");
    assert!(dry.diff.contains("- ") && dry.diff.contains("+   cron: '0 * * * *'  # every half hour"), "{}", dry.diff);
    assert_eq!(file(&h, "ci"), CI);
    assert!(matches!(e.apply_suggestion(&id, None, false).await, Err(EngineError::Conflict(_))), "no hash");
    assert!(matches!(e.apply_suggestion(&id, Some("0"), false).await, Err(EngineError::Conflict(_))), "another hash");
    // The file is written, then the row cannot be marked (a full disk): still a success, settled from the file later.
    e.store().fail_suggestion_status("applied", true).await.expect("disk full");
    let done = e.apply_suggestion(&id, Some(&dry.hash), false).await.expect("changed");
    assert_eq!(done.suggestion.status, SuggestionStatus::Applying);
    e.store().fail_suggestion_status("applied", false).await.expect("space again");
    assert_eq!(e.settle_applying_suggestions_older_than(Duration::ZERO).await, 1);
    assert_eq!(e.store().get_suggestion(&id).await.expect("row").status, SuggestionStatus::Applied);
    let text = file(&h, "ci");
    assert_eq!(text, CI.replace("'*/30 * * * *'", "'0 * * * *'"), "only the cron, comments kept");
    assert!(
        matches!(&e.registry().automations["ci"].spec.trigger, hangar_core::spec::automation::TriggerSpec::Schedule { cron, .. } if cron == "0 * * * *")
    );
    let audit = e
        .store()
        .list_audit(hangar_store::AuditFilter { subject: Some(format!("suggestion:{id}")), ..Default::default() })
        .await
        .expect("audit");
    assert!(audit.iter().any(|a| a.action == "definition.tuned" && a.actor == "me"), "{audit:?}");
    assert!(matches!(e.apply_suggestion(&id, Some(&dry.hash), false).await, Err(EngineError::Conflict(_))), "once");
    assert!(matches!(e.dismiss_suggestion(&id).await, Err(EngineError::Conflict(_))));

    // Measured: scheduled runs since, and how many found something.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let mut later = run("ci", TriggerKind::Schedule, RunStatus::Succeeded, 0, false);
    later.created_at = Utc::now();
    save(e, later.clone()).await;
    later.id = new_id();
    later.findings = vec![finding("red")];
    save(e, later).await;
    let v = e.suggestion(&id).await.expect("view");
    assert_eq!(v.measure.map(|m| (m.runs, m.found)), Some((2, 1)));
    assert_eq!(e.check_suggestions().await, 0, "hourly: its runs found something since");

    // Undo puts the old schedule back, once; the undone value is never suggested again.
    let undone = e.undo_suggestion(&id).await.expect("undone");
    assert_eq!(undone.status, SuggestionStatus::Undone);
    assert_eq!(file(&h, "ci"), CI);
    assert!(matches!(e.undo_suggestion(&id).await, Err(EngineError::Conflict(_))));
    assert_eq!(e.check_suggestions().await, 0, "undone: not again");

    // The trust loop is in the friction log (#41): offered, accepted, put back, by family.
    e.friction_flush().await;
    let kinds: Vec<_> = e
        .store()
        .friction_since(Utc::now() - chrono::Duration::days(1))
        .await
        .expect("friction")
        .into_iter()
        .filter(|f| f.element.as_ref().is_some_and(|t| t.as_str() == "trigger.schedule"))
        .map(|f| f.kind.as_str())
        .collect();
    assert_eq!(kinds, ["suggestion.offered", "suggestion.accepted", "suggestion.reverted"]);
}

#[tokio::test]
async fn undo_is_refused_when_the_owner_changed_the_schedule_since() {
    let h = harness(&[("ci", CI)]);
    let e = &h.e;
    quiet(e, "ci").await;
    let s = e.suggest_schedule("ci").await.expect("judged").expect("suggested");
    let dry = e.apply_suggestion(&s.id, None, true).await.expect("dry");
    e.apply_suggestion(&s.id, Some(&dry.hash), false).await.expect("changed");
    write(h.home.path(), "automations/ci/automation.yaml", &CI.replace("'*/30 * * * *'", "'0 */3 * * *'"));
    e.reload();
    let err = e.undo_suggestion(&s.id).await.expect_err("refused");
    assert!(err.to_string().contains("0 */3 * * *"), "{err}");
    assert!(file(&h, "ci").contains("'0 */3 * * *'"), "nothing changed");
    assert_eq!(e.store().get_suggestion(&s.id).await.expect("get").status, SuggestionStatus::Applied);
}

#[tokio::test]
async fn kept_as_is_is_never_suggested_again_and_a_changed_world_makes_it_stale() {
    let h = harness(&[("ci", CI), ("found", CI), ("edited", CI)]);
    let e = &h.e;
    for a in ["ci", "found", "edited"] {
        quiet(e, a).await;
    }
    assert_eq!(e.check_suggestions().await, 3);
    let ids: std::collections::HashMap<String, String> = e
        .suggestions(None, &[])
        .await
        .expect("list")
        .into_iter()
        .map(|v| (v.suggestion.automation_id.clone(), v.suggestion.id.clone()))
        .collect();

    let kept = e.dismiss_suggestion(&ids["ci"]).await.expect("kept");
    assert_eq!(kept.status, SuggestionStatus::Dismissed);
    assert!(matches!(e.dismiss_suggestion(&ids["ci"]).await, Err(EngineError::Conflict(_))));
    assert!(e.suggest_schedule("ci").await.expect("judged").is_none(), "that value is not suggested again");

    // A newer scheduled run found something: no longer suggested.
    let mut red = run("found", TriggerKind::Schedule, RunStatus::Succeeded, 0, true);
    red.created_at = Utc::now() + chrono::Duration::seconds(1);
    save(e, red).await;
    // The owner changed the schedule by hand.
    write(h.home.path(), "automations/edited/automation.yaml", &CI.replace("'*/30 * * * *'", "'*/15 * * * *'"));
    e.reload();
    let v = e.suggestion(&ids["found"]).await.expect("view");
    assert_eq!(
        (v.suggestion.status, v.suggestion.reason.as_deref()),
        (SuggestionStatus::Stale, Some("a scheduled run found something since"))
    );
    let v = e.suggestion(&ids["edited"]).await.expect("view");
    assert_eq!(
        (v.suggestion.status, v.suggestion.reason.as_deref()),
        (SuggestionStatus::Stale, Some("its schedule is '*/15 * * * *' now"))
    );
    assert!(matches!(e.apply_suggestion(&ids["edited"], None, true).await, Err(EngineError::Conflict(_))));

    // The automation stops being a scheduled one, or goes.
    let again = e.suggest_schedule("edited").await.expect("judged").expect("a new suggestion for the new schedule");
    assert_eq!((again.from.as_str(), again.to.as_str()), ("*/15 * * * *", "*/30 * * * *"));
    write(h.home.path(), "automations/edited/automation.yaml", "name: CI watch\n");
    e.reload();
    let v = e.suggestion(&again.id).await.expect("view");
    assert_eq!(v.suggestion.reason.as_deref(), Some("it no longer runs on a schedule"));
}

#[tokio::test]
async fn nothing_is_suggested_without_clear_evidence() {
    let flow = "name: Flow\ntrigger: { type: schedule, cron: '0 9 * * 1,3' }\n";
    let h = harness(&[
        ("burst", CI),
        ("failed", CI),
        ("found", CI),
        ("digest", CI),
        ("tripped", CI),
        ("weekly", "name: Weekly\ntrigger: { type: schedule, cron: '0 9 * * 1' }\n"),
        ("flow", flow),
        ("manual", "name: By hand\n"),
        ("held", CI),
    ]);
    let e = &h.e;
    // Ten runs from one catch-up burst: two days only.
    for i in 0..10 {
        save(e, run("burst", TriggerKind::Schedule, RunStatus::Succeeded, 1 + (i % 2) * 24, false)).await;
    }
    save(e, run("burst", TriggerKind::Schedule, RunStatus::Succeeded, 400, true)).await;
    quiet(e, "failed").await;
    save(e, run("failed", TriggerKind::Schedule, RunStatus::Failed, 2, false)).await;
    quiet(e, "found").await;
    save(e, run("found", TriggerKind::Schedule, RunStatus::Succeeded, 2, true)).await;
    // Never found anything: its output is its summary.
    for i in 0..10 {
        save(e, run("digest", TriggerKind::Schedule, RunStatus::Succeeded, 1 + i * 14, false)).await;
    }
    let runs = quiet(e, "tripped").await;
    e.store()
        .audit(AuditEntry {
            id: new_id(),
            at: Utc::now(),
            actor: "hangar".into(),
            action: "run.tripped".into(),
            subject: format!("run:{}", runs[3].id),
            detail: json!({}),
        })
        .await
        .expect("audit");
    quiet(e, "weekly").await;
    quiet(e, "flow").await;
    quiet(e, "manual").await;
    quiet(e, "held").await;
    e.store().trip("held", "r").await.expect("held");
    assert_eq!(e.check_suggestions().await, 0, "{:#?}", e.suggestions(None, &[]).await.expect("list"));
    assert!(e.suggest_schedule("nope").await.expect("judged").is_none());
}

#[tokio::test]
async fn a_scheduled_run_ending_is_new_evidence() {
    let h = harness(&[("ci", CI)]);
    let e = &h.e;
    // Seven empty runs on five days, and an old one that found something:
    // one short of a suggestion until the next scheduled run ends.
    for hours in [26, 27, 28, 50, 74, 98, 122] {
        save(e, run("ci", TriggerKind::Schedule, RunStatus::Succeeded, hours, false)).await;
    }
    save(e, run("ci", TriggerKind::Schedule, RunStatus::Succeeded, 400, true)).await;
    assert!(e.suggest_schedule("ci").await.expect("judged").is_none(), "seven runs");
    h.exec.push_json(json!({ "summary": "main is green" }));
    let started = e
        .start_run("ci", StartRun { trigger: TriggerKind::Schedule, actor: "hangar".into(), ..StartRun::manual(Map::new()) })
        .await
        .expect("starts");
    for _ in 0..400 {
        if !e.store().suggestions(Some("ci"), &[]).await.expect("list").is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let s = e.store().suggestions(Some("ci"), &[]).await.expect("list");
    assert_eq!(s.len(), 1, "made when the scheduled run {} ended", started.id);
    assert_eq!(s[0].evidence[0], started.id);
}

#[tokio::test]
async fn a_change_a_stop_interrupted_is_settled_from_the_file() {
    let h = harness(&[("ci", CI), ("other", CI)]);
    let e = &h.e;
    quiet(e, "ci").await;
    quiet(e, "other").await;
    assert_eq!(e.check_suggestions().await, 2);
    for s in e.store().suggestions(None, &[]).await.expect("list") {
        assert!(e.store().transition_suggestion(&s.id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claim"));
    }
    // The stop came after "ci" was written, before "other" was.
    write(h.home.path(), "automations/ci/automation.yaml", &CI.replace("'*/30 * * * *'", "'0 * * * *'"));
    e.reload();
    assert_eq!(e.settle_applying_suggestions_older_than(std::time::Duration::ZERO).await, 2);
    assert_eq!(e.store().suggestions(Some("ci"), &[]).await.expect("ci")[0].status, SuggestionStatus::Applied);
    assert_eq!(e.store().suggestions(Some("other"), &[]).await.expect("other")[0].status, SuggestionStatus::Pending);
}

#[cfg(unix)]
#[tokio::test]
async fn a_change_that_cannot_be_written_waits_again() {
    use std::os::unix::fs::PermissionsExt as _;
    let h = harness(&[("ci", CI)]);
    let e = &h.e;
    quiet(e, "ci").await;
    let s = e.suggest_schedule("ci").await.expect("judged").expect("suggested");
    let dry = e.apply_suggestion(&s.id, None, true).await.expect("dry");
    let dir = h.home.path().join("automations/ci");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("read-only");
    let err = e.apply_suggestion(&s.id, Some(&dry.hash), false).await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("writable");
    assert!(err.is_err());
    let back = e.store().get_suggestion(&s.id).await.expect("get");
    assert_eq!(back.status, SuggestionStatus::Pending);
    assert!(back.reason.is_some(), "it says why");
    assert_eq!(file(&h, "ci"), CI);
}

/// #14 slice 13: `analyse: skip` stops offers, makes pending ones stale, and
/// never changes what a run sees.
#[tokio::test]
async fn analyse_skip_stops_offers_and_makes_pending_ones_stale() {
    let h = harness(&[("ci", CI)]);
    let e = &h.e;
    quiet(e, "ci").await;
    let s = e.suggest_schedule("ci").await.expect("judged").expect("suggested");
    let print = e.eval_fingerprint("ci").await.expect("print");
    // A guideline proposal waiting too.
    let p = hangar_core::analyse::Proposal {
        id: "p1".into(),
        element: "automation:ci".into(),
        facet: "guideline.text".into(),
        file: "automations/ci/guidelines/learned.md".into(),
        rule: "Be brief.".into(),
        rationale: String::new(),
        expected: String::new(),
        evidence: vec![],
        risk: hangar_core::analyse::Risk::Low,
        status: hangar_core::analyse::ProposalStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
        snooze_until: None,
        accepted_at: None,
        applied_by: None,
    };
    e.store().save_proposal(p).await.expect("save");
    write(
        h.home.path(),
        "automations/ci/automation.yaml",
        &format!("{CI}analyse:\n  skip: [trigger.schedule, guideline.text, bogus.facet]\n  min_signals: 7\n"),
    );
    e.reload();
    assert_eq!(e.eval_fingerprint("ci").await.expect("print"), print, "analyse: never marks evals changed");
    let v = e.suggestion(&s.id).await.expect("view");
    assert_eq!((v.suggestion.status, v.suggestion.reason.as_deref()), (SuggestionStatus::Stale, Some("analyse: skip names it")));
    assert!(e.suggest_schedule("ci").await.expect("judged").is_none(), "no new offer");
    let l = e.learning("ci").await.expect("learning");
    assert_eq!((l.needed, l.skip.len()), (7, 3));
    assert_eq!(e.store().get_proposal("p1").await.expect("p").status, hangar_core::analyse::ProposalStatus::Stale);
    assert!(
        matches!(e.analyse("ci", true).await, Err(hangar_engine::EngineError::Conflict(m)) if m.contains("analyse: skip")),
        "your click is told why"
    );
    // The unknown facet is a health warning, never a load problem.
    assert!(e.registry().problems.is_empty());
    let report = e.automation_health("ci").await;
    assert!(
        report.checks.iter().any(|c| c.status == hangar_core::enums::CheckStatus::Warn && c.detail.contains("bogus.facet")),
        "{report:?}"
    );
}

/// #46: a pending suggestion carries its question; the numbers in its reason are the stored ones, and a
/// decided one asks nothing.
#[tokio::test]
async fn a_pending_suggestion_asks_with_a_recommendation_quoting_the_store() {
    let h = harness(&[("ci", CI)]);
    quiet(&h.e, "ci").await;
    assert_eq!(h.e.check_suggestions().await, 1);
    let v = h.e.suggestions(Some("ci"), &[SuggestionStatus::Pending]).await.expect("list").remove(0);
    let q = v.question.as_ref().expect("a question");
    assert_eq!(q.recommended, Some("change"));
    assert_eq!(q.reason, Some(format!("its last {} runs on {} days found nothing", v.suggestion.runs, v.suggestion.days)));
    assert!(q.choices.iter().all(|c| !c.widens), "a slower schedule widens nothing");
    assert!(q.choices.iter().any(|c| c.id == "keep"));
    // A hold does not take a non-widening recommendation away.
    h.e.store().trip("ci", "some-run").await.expect("trip");
    let held = h.e.suggestion(&v.suggestion.id).await.expect("view");
    assert!(held.question.is_none_or(|q| q.recommended == Some("change")));
    // Once decided it asks nothing.
    h.e.dismiss_suggestion(&v.suggestion.id).await.expect("dismissed");
    assert!(h.e.suggestion(&v.suggestion.id).await.expect("view").question.is_none());
}
