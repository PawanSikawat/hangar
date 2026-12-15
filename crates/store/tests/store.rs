//! The store against an in-memory database.

use chrono::{Duration, Utc};
use hangar_core::enums::*;
use hangar_core::model::*;
use hangar_store::*;
use serde_json::json;

fn run(automation: &str, status: RunStatus) -> Run {
    Run {
        id: new_id(),
        automation_id: automation.into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: "t".into(),
        status,
        closure: Closure::Open,
        summary: None,
        error: None,
        inputs: json!({"rc": "1.0rc1"}),
        event: None,
        findings: vec![],
        cost_usd: None,
        agent: None,
        model: None,
        tokens: None,
        created_at: Utc::now(),
        started_at: None,
        finished_at: None,
    }
}

fn item(title: &str, priority: Priority, status: ItemStatus) -> ActionItem {
    let now = Utc::now();
    ActionItem {
        id: new_id(),
        run_id: None,
        case_id: None,
        automation_id: None,
        title: title.into(),
        detail: String::new(),
        priority,
        owner: Owner::Me,
        status,
        tags: vec!["pr".into()],
        due: None,
        source_url: None,
        how: None,
        prompt: None,
        blocked_on: None,
        drop_reason: None,
        triage: Triage::default(),
        created_at: now,
        updated_at: now,
        resolved_at: None,
    }
}

#[tokio::test]
async fn runs_round_trip_and_filter() {
    let s = Store::in_memory().expect("store");
    let mut a = run("vote", RunStatus::Running);
    s.save_run(a.clone()).await.expect("save");
    s.save_run(run("discuss", RunStatus::Succeeded)).await.expect("save");
    assert_eq!(s.get_run(&a.id).await.expect("get"), a);

    a.status = RunStatus::Succeeded;
    a.summary = Some("done".into());
    a.agent = Some(hangar_core::enums::Agent::Codex);
    a.model = Some("gpt-x".into());
    a.tokens = Some(62_700);
    s.save_run(a.clone()).await.expect("update");
    assert_eq!(s.get_run(&a.id).await.expect("get"), a, "tool, model and tokens are kept");

    let vote = s.list_runs(RunFilter { automation_id: Some("vote".into()), ..Default::default() }).await.expect("list");
    assert_eq!(vote.len(), 1);
    let ok = s.list_runs(RunFilter { statuses: vec![RunStatus::Succeeded], ..Default::default() }).await.expect("list");
    assert_eq!(ok.len(), 2);
    assert!(matches!(s.get_run("nope").await, Err(StoreError::NotFound(_))));
}

#[tokio::test]
async fn interrupted_runs_are_failed_on_restart() {
    let s = Store::in_memory().expect("store");
    s.save_run(run("vote", RunStatus::Running)).await.expect("save");
    s.save_run(run("vote", RunStatus::Queued)).await.expect("save");
    s.save_run(run("vote", RunStatus::Succeeded)).await.expect("save");
    let failed = s.fail_interrupted_runs().await.expect("fail");
    assert_eq!(failed.len(), 2);
    assert!(failed.iter().all(|r| r.status == RunStatus::Failed && r.error.is_some()));
    assert!(s.fail_interrupted_runs().await.expect("again").is_empty());
}

#[tokio::test]
async fn items_sort_by_urgency_and_filter_by_tag_and_text() {
    let s = Store::in_memory().expect("store");
    let mut done = item("Done thing", Priority::Required, ItemStatus::Done);
    done.tags = vec!["release".into()];
    let mut due = item("Due soon", Priority::Recommended, ItemStatus::Open);
    due.due = Some(Utc::now().date_naive());
    s.save_items(vec![
        item("Optional", Priority::Optional, ItemStatus::Open),
        done,
        due.clone(),
        item("Required", Priority::Required, ItemStatus::Blocked),
    ])
    .await
    .expect("save");

    let all = s.list_items(ItemFilter::default()).await.expect("list");
    let titles: Vec<_> = all.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, ["Required", "Due soon", "Optional", "Done thing"]);
    assert_eq!(s.get_item(&due.id).await.expect("get"), due);

    let open = s.list_items(ItemFilter::unresolved()).await.expect("list");
    assert_eq!(open.len(), 3);
    let tagged = s.list_items(ItemFilter { tag: Some("Release".into()), ..Default::default() }).await.expect("list");
    assert_eq!(tagged.len(), 1);
    let found = s.list_items(ItemFilter { text: Some("SOON".into()), ..Default::default() }).await.expect("list");
    assert_eq!(found[0].title, "Due soon");
    assert_eq!(s.item_tags().await.expect("tags"), vec![("pr".to_string(), 3)]);

    s.delete_item(&due.id).await.expect("delete");
    assert!(s.get_item(&due.id).await.is_err());
}

#[tokio::test]
async fn cases_are_unique_per_automation_and_key() {
    let s = Store::in_memory().expect("store");
    let now = Utc::now();
    let c = Case {
        id: new_id(),
        automation_id: "vote".into(),
        key: "thread-1".into(),
        title: "[VOTE] 1.0".into(),
        url: None,
        status: CaseStatus::Active,
        created_at: now,
        updated_at: now,
        closed: None,
    };
    s.save_case(c.clone()).await.expect("save");
    assert_eq!(s.find_case("vote", "thread-1").await.expect("find"), Some(c.clone()));
    assert_eq!(s.find_case("discuss", "thread-1").await.expect("find"), None);
    let dup = Case { id: new_id(), ..c.clone() };
    assert!(s.save_case(dup).await.is_err());
}

#[tokio::test]
async fn drafts_are_decided_exactly_once() {
    let s = Store::in_memory().expect("store");
    let r = run("vote", RunStatus::Succeeded);
    s.save_run(r.clone()).await.expect("run");
    let d = Draft {
        id: new_id(),
        run_id: r.id,
        automation_id: "vote".into(),
        action: "reply".into(),
        target: None,
        subject: None,
        body: "+1".into(),
        rationale: None,
        policy: Policy::Approve,
        status: DraftStatus::Pending,
        outcome: None,
        created_at: Utc::now(),
        decided_at: None,
    };
    s.save_draft(d.clone()).await.expect("save");
    assert!(s.transition_draft(&d.id, DraftStatus::Pending, DraftStatus::Approved).await.expect("first"));
    assert!(!s.transition_draft(&d.id, DraftStatus::Pending, DraftStatus::Rejected).await.expect("second"));
    let got = s.get_draft(&d.id).await.expect("get");
    assert_eq!(got.status, DraftStatus::Approved);
    assert!(got.decided_at.is_some());
    let pending = s.list_drafts(DraftFilter { statuses: vec![DraftStatus::Pending], ..Default::default() }).await.expect("list");
    assert!(pending.is_empty());
}

#[tokio::test]
async fn audit_lists_newest_first_and_by_subject_prefix() {
    let s = Store::in_memory().expect("store");
    let mut old = AuditEntry::new("me", "item.status", "item:1", json!({}));
    old.at = Utc::now() - Duration::minutes(5);
    s.audit(old).await.expect("audit");
    s.audit(AuditEntry::new("vote", "draft.created", "draft:9", json!({"action": "reply"}))).await.expect("audit");
    let all = s.list_audit(AuditFilter::default()).await.expect("list");
    assert_eq!(all[0].action, "draft.created");
    let drafts = s.list_audit(AuditFilter { subject: Some("draft:".into()), ..Default::default() }).await.expect("list");
    assert_eq!(drafts.len(), 1);
    let me = s.list_audit(AuditFilter { actor: Some("me".into()), ..Default::default() }).await.expect("list");
    assert_eq!(me[0].subject, "item:1");
}

#[tokio::test]
async fn engine_state_round_trips() {
    let s = Store::in_memory().expect("store");
    assert_eq!(s.trigger_state("vote").await.expect("get"), TriggerState::default());
    let st = TriggerState { last_fired_at: Some(Utc::now()), paused: true, ..Default::default() };
    s.set_trigger_state("vote", st.clone()).await.expect("set");
    assert_eq!(s.trigger_state("vote").await.expect("get"), st);

    assert!(!s.has_seen_events("vote").await.expect("seen"));
    assert!(s.mark_event_seen("vote", "e1").await.expect("first"));
    assert!(!s.mark_event_seen("vote", "e1").await.expect("again"));
    assert!(s.has_seen_events("vote").await.expect("seen"));

    let k = KnowledgeState { refreshed_at: Some(Utc::now()), ..Default::default() };
    s.set_knowledge_state("repo", k.clone()).await.expect("set");
    assert_eq!(s.knowledge_state("repo").await.expect("get"), k);

    assert!(!s.paused_all().await.expect("get"));
    s.set_paused_all(true).await.expect("set");
    assert!(s.paused_all().await.expect("get"));
}

#[tokio::test]
async fn a_file_database_survives_reopening() {
    let dir = tempfile_dir();
    let path = dir.join("state/hangar.db");
    let r = run("vote", RunStatus::Succeeded);
    Store::open(&path).expect("open").save_run(r.clone()).await.expect("save");
    assert_eq!(Store::open(&path).expect("reopen").get_run(&r.id).await.expect("get"), r);
    std::fs::remove_dir_all(dir).ok();
}

fn tempfile_dir() -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("hangar-store-test-{}", new_id()));
    std::fs::create_dir_all(&d).expect("mkdir");
    d
}

#[tokio::test]
async fn app_values_round_trip() {
    let s = Store::in_memory().expect("store");
    assert_eq!(s.app_value("verify:codex").await.expect("get"), None);
    let v = serde_json::json!({ "version": "1.0", "passed": true });
    s.set_app_value("verify:codex", &v).await.expect("set");
    assert_eq!(s.app_value("verify:codex").await.expect("get"), Some(v));
}

#[tokio::test]
async fn description_records_round_trip() {
    let s = Store::in_memory().expect("store");
    assert_eq!(s.description("skill:a").await.expect("get"), None);
    let mut d = hangar_store::DescRecord {
        subject: "skill:a@vote".into(),
        source: hangar_core::enums::DescSource::Generated,
        content_hash: "h1".into(),
        written_at: Utc::now(),
        error: None,
        attempted_at: None,
    };
    s.save_description(d.clone()).await.expect("save");
    d.source = hangar_core::enums::DescSource::Yours;
    d.content_hash = "h2".into();
    s.save_description(d.clone()).await.expect("update");
    assert_eq!(s.description("skill:a@vote").await.expect("get"), Some(d.clone()));
    assert_eq!(s.descriptions().await.expect("list"), vec![d]);
}

#[tokio::test]
async fn a_case_keeps_who_closed_it() {
    let s = Store::in_memory().expect("store");
    let now = Utc::now();
    let c = Case {
        id: new_id(),
        automation_id: "pr".into(),
        key: "7".into(),
        title: "PR 7".into(),
        url: None,
        status: CaseStatus::Closed,
        created_at: now,
        updated_at: now,
        closed: Some(hangar_core::model::CaseClosed {
            at: now,
            by: hangar_core::enums::CaseCloser::Run,
            reason: "merged".into(),
            run_id: Some("r".into()),
        }),
    };
    s.save_case(c.clone()).await.expect("save");
    assert_eq!(s.get_case(&c.id).await.expect("get"), c);
}
