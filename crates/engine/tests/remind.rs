//! A later case reminder (#14 slice 6): only the owner's own "Too early"
//! clicks on three different cases suggest one, and only the owner's Change
//! writes it.

use std::path::Path;
use std::sync::Arc;

use chrono::{Duration, Utc};
use hangar_core::enums::{CaseStatus, ItemStatus};
use hangar_core::model::{Case, new_id};
use hangar_core::tune::SuggestionStatus;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::{Engine, EngineError};
use hangar_store::{ItemFilter, Store};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

const DISCUSS: &str = "name: Discuss\ntrigger:\n  type: event\n  source: { type: command, command: [cat, ev.jsonl] }\n  match: { title: '^\\[DISCUSS\\]' }\nlifecycle:\n  case: one thread\n  done_when: a decision is posted\n  stale_after_days: 14  # two weeks\n";

struct H {
    home: tempfile::TempDir,
    e: Engine,
    notes: RecordingNotifier,
}

fn harness(automation: &str) -> H {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "automations/discuss/automation.yaml", automation);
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

fn file(h: &H) -> String {
    std::fs::read_to_string(h.home.path().join("automations/discuss/automation.yaml")).expect("file")
}

/// `n` open cases quiet for 20 days, each reminded; their reminder items.
async fn reminded(e: &Engine, n: usize) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for k in 0..n {
        let then = Utc::now() - Duration::days(20);
        let c = Case {
            id: new_id(),
            automation_id: "discuss".into(),
            key: format!("thread-{k}"),
            title: format!("[DISCUSS] Topic {k}"),
            url: None,
            status: CaseStatus::Active,
            created_at: then,
            updated_at: then,
            closed: None,
            deadline: None,
            flag: None,
        };
        e.store().save_case(c.clone()).await.expect("case");
        out.push(c.id);
    }
    assert_eq!(e.check_stale_cases().await, n);
    let mut pairs = Vec::new();
    for case in out {
        let items = e.store().list_items(ItemFilter { case_id: Some(case.clone()), ..Default::default() }).await.expect("items");
        let item = items.into_iter().find(|i| i.title.starts_with("Check on a case open")).expect("reminder");
        pairs.push((case, item.id));
    }
    pairs
}

#[tokio::test]
async fn three_too_early_clicks_on_three_cases_suggest_a_week_later_and_only_change_writes_it() {
    let h = harness(DISCUSS);
    let e = &h.e;
    let r = reminded(e, 4).await;
    // One click: the item is dropped with why; a second click on it is refused.
    assert!(e.reminder_too_early(&r[0].1).await.expect("recorded").is_none());
    let item = e.store().get_item(&r[0].1).await.expect("item");
    assert_eq!((item.status, item.drop_reason.as_deref()), (ItemStatus::Dropped, Some("Too early: reminded after 14 days")));
    assert!(matches!(e.reminder_too_early(&r[0].1).await, Err(EngineError::Conflict(_))), "once");
    assert_eq!(e.too_early_count("discuss").await.expect("count"), 1);
    // Only a case reminder can be too early.
    let other = e.store().list_items(ItemFilter::default()).await.expect("items");
    let mut plain = other[0].clone();
    plain.id = new_id();
    plain.title = "Reply to the thread".into();
    e.store().save_item(plain.clone()).await.expect("item");
    assert!(matches!(e.reminder_too_early(&plain.id).await, Err(EngineError::Invalid(_))));
    // Two more cases: the third click suggests 21 days.
    assert!(e.reminder_too_early(&r[1].1).await.expect("recorded").is_none());
    let s = e.reminder_too_early(&r[2].1).await.expect("recorded").expect("suggested");
    assert_eq!((s.facet.as_str(), s.from.as_str(), s.to.as_str(), s.days), ("lifecycle.stale_after_days", "14", "21", 3));
    assert_eq!(s.evidence.len(), 3);
    assert_eq!(h.notes.sent.lock().expect("notes").iter().filter(|(t, _)| t == "Remind later about Discuss cases?").count(), 1);
    assert!(e.reminder_too_early(&r[3].1).await.expect("recorded").is_none(), "one open suggestion at a time");
    let view = e.suggestion(&s.id).await.expect("view");
    assert_eq!((view.from_words.as_str(), view.to_words.as_str()), ("after 14 days", "after 21 days"));
    // Change: the exact line first, then the hash back; only that key changes.
    let dry = e.apply_suggestion(&s.id, None, true).await.expect("dry run");
    assert!(dry.diff.contains("-   stale_after_days: 14  # two weeks") && dry.diff.contains("+   stale_after_days: 21"), "{}", dry.diff);
    assert!(matches!(e.apply_suggestion(&s.id, Some("nope"), false).await, Err(EngineError::Conflict(_))));
    let before = file(&h);
    e.apply_suggestion(&s.id, Some(&dry.hash), false).await.expect("applied");
    assert_eq!(file(&h), before.replace("stale_after_days: 14", "stale_after_days: 21"));
    assert_eq!(e.suggestion(&s.id).await.expect("view").suggestion.status, SuggestionStatus::Applied);
    // Undo puts 14 back.
    e.undo_suggestion(&s.id).await.expect("undone");
    assert_eq!(file(&h), before);
    // An undone value is never suggested again.
    e.reload();
    assert!(e.suggest_reminder("discuss").await.expect("judged").is_none());
}

#[tokio::test]
async fn a_flag_a_hold_another_value_or_kept_as_is_means_no_later_reminder() {
    let h = harness(DISCUSS);
    let e = &h.e;
    let r = reminded(e, 3).await;
    for (_, item) in &r[..2] {
        e.reminder_too_early(item).await.expect("recorded");
    }
    // A tripwire flagged one of the cases: no suggestion.
    e.store().set_case_flag(&r[0].0, Some("tripped".into())).await.expect("flag");
    assert!(e.reminder_too_early(&r[2].1).await.expect("recorded").is_none());
    e.store().set_case_flag(&r[0].0, None).await.expect("unflag");
    // Held after a possible injection: no suggestion either.
    e.store().trip("discuss", "run-1").await.expect("held");
    assert!(e.suggest_reminder("discuss").await.expect("judged").is_none());
    e.store().release_trip("discuss", None).await.expect("released");
    let s = e.suggest_reminder("discuss").await.expect("judged").expect("suggested");
    // A flag set later makes it stale.
    e.store().set_case_flag(&r[1].0, Some("tripped".into())).await.expect("flag");
    let v = e.suggestion(&s.id).await.expect("view").suggestion;
    assert_eq!((v.status, v.reason.as_deref()), (SuggestionStatus::Stale, Some("a case it was based on was flagged")));
    e.store().set_case_flag(&r[1].0, None).await.expect("unflag");
    // Kept as is: never again for 21.
    let s = e.suggest_reminder("discuss").await.expect("judged").expect("suggested again");
    e.dismiss_suggestion(&s.id).await.expect("kept");
    assert!(e.suggest_reminder("discuss").await.expect("judged").is_none());
}

#[tokio::test]
async fn a_suggestion_goes_stale_when_the_file_changes_and_clicks_at_an_older_value_do_not_count() {
    let h = harness(DISCUSS);
    let e = &h.e;
    let r = reminded(e, 3).await;
    for (_, item) in &r {
        e.reminder_too_early(item).await.expect("recorded");
    }
    let s = e
        .suggestion(&e.suggestions(Some("discuss"), &[SuggestionStatus::Pending]).await.expect("list")[0].suggestion.id)
        .await
        .expect("view");
    // The owner edits the value: the suggestion goes stale, and old clicks no longer count.
    write(h.home.path(), "automations/discuss/automation.yaml", &DISCUSS.replace("14  # two weeks", "10"));
    e.reload();
    let v = e.suggestion(&s.suggestion.id).await.expect("view").suggestion;
    assert_eq!((v.status, v.reason.as_deref()), (SuggestionStatus::Stale, Some("it reminds after 10 days now")));
    assert!(e.suggest_reminder("discuss").await.expect("judged").is_none());
    assert_eq!(e.too_early_count("discuss").await.expect("count"), 0);
    // No lifecycle reminder at all: nothing to suggest, and a click is refused once it is gone.
    write(h.home.path(), "automations/discuss/automation.yaml", &DISCUSS.replace("  stale_after_days: 14  # two weeks\n", ""));
    e.reload();
    assert!(e.suggest_reminder("discuss").await.expect("judged").is_none());
    assert_eq!(e.too_early_count("discuss").await.expect("count"), 0);
}

#[tokio::test]
async fn a_change_a_stop_interrupted_is_settled_from_the_file() {
    let h = harness(DISCUSS);
    let e = &h.e;
    for (_, item) in &reminded(e, 3).await {
        e.reminder_too_early(item).await.expect("recorded");
    }
    let id = e.suggestions(Some("discuss"), &[SuggestionStatus::Pending]).await.expect("list")[0].suggestion.id.clone();
    assert!(e.store().transition_suggestion(&id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await.expect("claimed"));
    write(h.home.path(), "automations/discuss/automation.yaml", &DISCUSS.replace("stale_after_days: 14", "stale_after_days: 21"));
    assert_eq!(e.settle_applying_suggestions_older_than(std::time::Duration::ZERO).await, 1);
    assert_eq!(e.store().get_suggestion(&id).await.expect("s").status, SuggestionStatus::Applied);
    // A reminder set in flow style is changed in place too.
    let flow = "name: Discuss\ntrigger:\n  type: event\n  source: { type: command, command: [cat, ev.jsonl] }\nlifecycle: { case: one thread, done_when: decided, stale_after_days: 21 }\n";
    write(h.home.path(), "automations/discuss/automation.yaml", flow);
    e.reload();
    e.undo_suggestion(&id).await.expect("undone");
    assert!(file(&h).contains("stale_after_days: 14 }"), "{}", file(&h));
}

#[tokio::test]
async fn a_case_said_too_early_on_is_reminded_again_a_week_later() {
    let h = harness(DISCUSS);
    let e = &h.e;
    let r = reminded(e, 1).await;
    e.reminder_too_early(&r[0].1).await.expect("recorded");
    // Quiet for 20 days: under 14 + 7, no second reminder yet.
    assert_eq!(e.check_stale_cases().await, 0);
    let mut c = e.store().get_case(&r[0].0).await.expect("case");
    c.updated_at = Utc::now() - Duration::days(22);
    e.store().save_case(c).await.expect("older");
    assert_eq!(e.check_stale_cases().await, 1, "the safety net stays for this case");
    assert_eq!(e.check_stale_cases().await, 0, "one open reminder at a time");
    let items = e.store().list_items(ItemFilter { case_id: Some(r[0].0.clone()), ..Default::default() }).await.expect("items");
    let second = items.iter().find(|i| i.status == ItemStatus::Open).expect("the second reminder");
    assert!(second.detail.ends_with("(the limit is 21)."), "{}", second.detail);
    // A click on it is recorded under 21, so it never counts at 14.
    e.reminder_too_early(&second.id).await.expect("recorded");
    assert_eq!(e.too_early_count("discuss").await.expect("count"), 1, "still one case at 14");
    // Done (not too early) ends the reminders for that case, as before.
    let mut c = e.store().get_case(&r[0].0).await.expect("case");
    c.updated_at = Utc::now() - Duration::days(40);
    e.store().save_case(c).await.expect("older");
    assert_eq!(e.check_stale_cases().await, 1);
    let third = e
        .store()
        .list_items(ItemFilter { case_id: Some(r[0].0.clone()), ..Default::default() })
        .await
        .expect("items")
        .into_iter()
        .find(|i| i.status == ItemStatus::Open)
        .expect("third");
    let mut done = third.clone();
    done.status = ItemStatus::Done;
    e.store().save_item(done).await.expect("done");
    let mut c = e.store().get_case(&r[0].0).await.expect("case");
    c.updated_at = Utc::now() - Duration::days(80);
    e.store().save_case(c).await.expect("older");
    assert_eq!(e.check_stale_cases().await, 0, "you handled it: no more reminders");
}

#[tokio::test]
async fn a_hold_or_a_removed_reminder_makes_it_stale_and_undo_never_overwrites_an_edit() {
    let h = harness(DISCUSS);
    let e = &h.e;
    for (_, item) in &reminded(e, 3).await {
        e.reminder_too_early(item).await.expect("recorded");
    }
    let pending = |e: &Engine| {
        let e = e.clone();
        async move { e.suggestions(Some("discuss"), &[SuggestionStatus::Pending]).await.expect("list") }
    };
    let s = pending(e).await[0].suggestion.clone();
    // Held after a possible injection while it waits: stale.
    e.store().trip("discuss", "run-1").await.expect("held");
    let v = e.suggestion(&s.id).await.expect("view").suggestion;
    assert_eq!((v.status, v.reason.as_deref()), (SuggestionStatus::Stale, Some("it is held after a possible prompt injection")));
    e.store().release_trip("discuss", None).await.expect("released");
    // The periodic check suggests it again; then the reminder is removed from the file.
    assert_eq!(e.check_suggestions().await, 1);
    let s = pending(e).await[0].suggestion.clone();
    let path = h.home.path().join("automations/discuss/automation.yaml");
    std::fs::write(&path, DISCUSS.replace("  stale_after_days: 14  # two weeks\n", "")).expect("edit");
    e.reload();
    let v = e.suggestion(&s.id).await.expect("view").suggestion;
    assert_eq!((v.status, v.reason.as_deref()), (SuggestionStatus::Stale, Some("it no longer reminds about cases")));
    // Back, suggested and applied; then the owner edits the value: Undo writes nothing.
    std::fs::write(&path, DISCUSS).expect("restore");
    e.reload();
    assert_eq!(e.check_suggestions().await, 1);
    let s = pending(e).await[0].suggestion.clone();
    let dry = e.apply_suggestion(&s.id, None, true).await.expect("dry");
    e.apply_suggestion(&s.id, Some(&dry.hash), false).await.expect("applied");
    std::fs::write(&path, DISCUSS.replace("stale_after_days: 14", "stale_after_days: 30")).expect("edit");
    e.reload();
    assert!(matches!(e.undo_suggestion(&s.id).await, Err(EngineError::Conflict(m)) if m.contains("reminds after 30 days now")));
    std::fs::write(&path, DISCUSS.replace("  stale_after_days: 14  # two weeks\n", "")).expect("edit");
    e.reload();
    assert!(matches!(e.undo_suggestion(&s.id).await, Err(EngineError::Conflict(m)) if m.contains("no longer has a case reminder")));
}

fn open_case(k: usize, updated: chrono::DateTime<Utc>, deadline: Option<hangar_core::model::Deadline>) -> Case {
    Case {
        id: new_id(),
        automation_id: "discuss".into(),
        key: format!("busy-{k}"),
        title: format!("[DISCUSS] Busy {k}"),
        url: None,
        status: CaseStatus::Active,
        created_at: updated,
        updated_at: updated,
        closed: None,
        deadline,
        flag: None,
    }
}

/// The stalest cases are the ones the reminder exists for: a busy home with more than 200 active
/// cases still reminds about the oldest (#40 Y3-F03).
#[tokio::test]
async fn the_stalest_cases_are_reminded_on_a_home_with_hundreds_of_active_cases() {
    let h = harness(DISCUSS);
    for k in 0..250 {
        // 200 touched a minute ago, then 50 quiet for 20 days or more.
        let updated = if k < 200 { Utc::now() - Duration::minutes(1) } else { Utc::now() - Duration::days(20 + k as i64) };
        h.e.store().save_case(open_case(k, updated, None)).await.expect("case");
    }
    assert_eq!(h.e.check_stale_cases().await, 50);
    assert_eq!(h.e.check_stale_cases().await, 0, "once each");
}

/// A deadline case whose pending draft's run is older than the newest 300 runs of the home still
/// gets its reminder (#40 Y3-F03).
#[tokio::test]
async fn a_deadline_case_is_reminded_although_its_runs_are_far_back() {
    let h = harness(DISCUSS);
    let at = Utc::now() + Duration::hours(2);
    let case = open_case(0, Utc::now(), Some(hangar_core::model::Deadline { at, what: "the vote closes".into() }));
    h.e.store().save_case(case.clone()).await.expect("case");
    let run = |case_id: Option<String>, status, at: chrono::DateTime<Utc>| hangar_core::model::Run {
        id: new_id(),
        automation_id: "discuss".into(),
        case_id,
        trigger: hangar_core::enums::TriggerKind::Manual,
        title: "Discuss".into(),
        status,
        closure: hangar_core::enums::Closure::Open,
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
        created_at: at,
        started_at: Some(at),
        finished_at: Some(at),
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
    };
    let old = run(Some(case.id.clone()), hangar_core::enums::RunStatus::Failed, Utc::now() - Duration::days(30));
    h.e.store().save_run(old).await.expect("old run");
    for _ in 0..310 {
        h.e.store().save_run(run(None, hangar_core::enums::RunStatus::Succeeded, Utc::now() - Duration::minutes(5))).await.expect("run");
    }
    assert_eq!(h.e.check_deadlines().await, 1, "its failed run is 311 runs back");
}
