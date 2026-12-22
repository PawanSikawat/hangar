//! Snoozing a draft (#50): it leaves the list until its time and is never snoozed past its
//! deadline; snoozing changes nothing about the draft itself.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use hangar_core::enums::DraftStatus;
use hangar_core::model::Draft;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::snooze::SnoozeFor;
use hangar_engine::{Engine, EngineError};
use hangar_store::{DraftFilter, Store};
use serde_json::{Map, Value, json};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn engine() -> (tempfile::TempDir, Engine, ScriptedExecutor) {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "actions.yaml", "reply:\n  name: Reply\n  type: manual\n");
    write(r, "automations/vote/automation.yaml", "name: Vote\npermissions: { default: approve }\n");
    let exec = ScriptedExecutor::new();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    (home, e, exec)
}

async fn propose(e: &Engine, exec: &ScriptedExecutor, extra: Value) -> Draft {
    let mut out = json!({ "summary": "s", "drafts": [{ "action": "reply", "subject": "Re: x", "body": "text" }] });
    if let (Some(o), Some(x)) = (out.as_object_mut(), extra.as_object()) {
        o.extend(x.clone());
    }
    exec.push_json(out);
    let run = e.start_run("vote", StartRun::manual(Map::new())).await.expect("starts");
    for _ in 0..3000 {
        let r = e.store().get_run(&run.id).await.expect("run");
        if r.status.is_terminal() && !e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    e.store().list_drafts(DraftFilter { run_id: Some(run.id), ..Default::default() }).await.expect("drafts").remove(0)
}

#[tokio::test]
async fn a_snoozed_draft_leaves_the_list_and_nothing_about_it_changes() {
    let (_home, e, exec) = engine();
    let d = propose(&e, &exec, json!({})).await;
    // The alert for a new draft declared that it lapses when this draft leaves pending, and may be held back by a snooze.
    // The record is written by the alert's own task: wait for it.
    let mut stored = vec![];
    for _ in 0..500 {
        stored = e.store().list_alerts(Some(hangar_core::alerts::Kind::Approval), None, 5).await.expect("alerts");
        if !stored.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(stored.first().map(|a| a.rules.clone()), Some(hangar_core::alerts::Rules::approval(&d.id)));
    let out = e.snooze("draft", &d.id, SnoozeFor::Preset("tomorrow".into()), false).await.expect("snoozed");
    assert!(out.clamped.is_none() && out.until > Utc::now());
    let pending = e.store().list_drafts(DraftFilter { statuses: vec![DraftStatus::Pending], ..Default::default() }).await.expect("drafts");
    assert_eq!(pending.len(), 1, "the draft is still waiting, undecided");
    assert!(e.awake_drafts(pending).await.is_empty(), "but not in the Inbox's list");
    let rows = e.snoozed_rows().await;
    assert_eq!((rows.len(), rows[0].kind.as_str(), rows[0].title.as_str()), (1, "draft", "vote: Re: x"));
    // The owner's own decision works as ever: snoozing is not a gate.
    e.approve_draft(&d.id, hangar_engine::drafts::DraftEdit::default()).await.expect("approved while snoozed");
    assert!(e.snoozed_rows().await.is_empty(), "a decided draft has nothing to come back to");
    assert!(e.snooze("draft", &d.id, SnoozeFor::Preset("1h".into()), false).await.is_err_and(|e| matches!(e, EngineError::Conflict(_))));
}

#[tokio::test]
async fn a_draft_is_never_snoozed_past_its_deadline() {
    let (_home, e, exec) = engine();
    let at = (Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
    let d = propose(&e, &exec, json!({ "deadline": { "at": at, "what": "the vote closes" } })).await;
    let out = e.snooze("draft", &d.id, SnoozeFor::Preset("monday".into()), false).await.expect("snoozed");
    assert!(out.clamped.as_deref().is_some_and(|c| c.contains("deadline")), "{out:?}");
    assert!(out.until <= Utc::now() + chrono::Duration::hours(2) + chrono::Duration::seconds(5), "{}", out.until);
    // Within the deadline is as asked.
    let out = e.snooze("draft", &d.id, SnoozeFor::Preset("1h".into()), false).await.expect("snoozed");
    assert!(out.clamped.is_none());
    // A deadline that has passed: decide it instead.
    let past = (Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    let late = propose(&e, &exec, json!({ "deadline": { "at": past, "what": "the vote closed" } })).await;
    assert!(matches!(e.snooze("draft", &late.id, SnoozeFor::Preset("1h".into()), false).await, Err(EngineError::Conflict(_))));
}

#[tokio::test]
async fn a_snoozed_suggestion_leaves_the_suggestions_list() {
    let (_home, e, _exec) = engine();
    let s = hangar_core::tune::Suggestion {
        id: "s1".into(),
        automation_id: "vote".into(),
        facet: "trigger.schedule".into(),
        from: "*/30 * * * *".into(),
        to: "0 * * * *".into(),
        runs: 5,
        evidence: vec![],
        days: 3,
        cost_usd: None,
        status: hangar_core::tune::SuggestionStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
    };
    e.store().add_suggestion(s).await.expect("suggestion");
    assert_eq!(e.overview().await.expect("overview").waiting_suggestions, 1);
    assert_eq!(e.today_since(None, true).await.now.lines.iter().filter(|l| l.kind == "suggestions").count(), 1);
    let out = e.snooze("suggestion", "s1", SnoozeFor::Preset("3h".into()), false).await.expect("snoozed");
    assert!(out.clamped.is_none());
    assert!(e.snoozed_keys().await.contains("suggestion:s1"));
    assert_eq!(e.overview().await.expect("overview").waiting_suggestions, 0, "the badge counts without it");
    assert_eq!(e.today_since(None, true).await.now.lines.iter().filter(|l| l.kind == "suggestions").count(), 0);
    assert_eq!(e.snoozed_rows().await[0].title, "vote: trigger.schedule");
    assert!(e.snooze("suggestion", "nope", SnoozeFor::Preset("1h".into()), false).await.is_err());
}

/// Today's "Now" is the Inbox's rows: a snoozed one is not on it, and it is back on it at its time.
#[tokio::test]
async fn todays_now_leaves_out_what_is_snoozed() {
    let (_home, e, exec) = engine();
    let d = propose(&e, &exec, json!({})).await;
    e.store().trip("vote", "r1").await.expect("held");
    let kinds = |t: &hangar_engine::today::Today| t.now.lines.iter().map(|l| l.kind).collect::<Vec<_>>();
    let before = e.today_since(None, true).await;
    assert!(kinds(&before).contains(&"need") && kinds(&before).contains(&"draft"), "{:?}", kinds(&before));
    e.snooze("need", "held:vote", SnoozeFor::Preset("1h".into()), false).await.expect("need");
    e.snooze("draft", &d.id, SnoozeFor::Preset("1h".into()), false).await.expect("draft");
    let after = e.today_since(None, true).await;
    assert!(!kinds(&after).contains(&"need") && !kinds(&after).contains(&"draft"), "{:?}", kinds(&after));
    e.unsnooze("need", "held:vote").await.expect("back");
    assert!(kinds(&e.today_since(None, true).await).contains(&"need"));
}
