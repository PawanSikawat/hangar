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
        steps: vec![],
        deadline: None,
        context: Default::default(),
        created_at: Utc::now(),
        started_at: None,
        finished_at: None,
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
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
    a.summary = Some(hangar_core::outside::Outside::new("done".to_string()));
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
async fn runs_are_looked_up_by_id_in_one_call_past_the_chunk_size() {
    let s = Store::in_memory().expect("store");
    let mut ids = Vec::new();
    for _ in 0..501 {
        let r = run("vote", RunStatus::Succeeded);
        ids.push(r.id.clone());
        s.save_run(r).await.expect("save");
    }
    let first = s.get_run(&ids[0]).await.expect("get");
    ids.push("gone".into());
    let found = s.runs_by_ids(ids).await.expect("lookup");
    assert_eq!(found.len(), 501, "every kept run, across two chunks; a missing id is left out");
    assert_eq!(found.get(&first.id), Some(&first));
    assert!(s.runs_by_ids(vec![]).await.expect("none").is_empty());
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
async fn only_the_named_unfinished_runs_are_failed() {
    let s = Store::in_memory().expect("store");
    let (gone, alive, done) = (run("vote", RunStatus::Running), run("vote", RunStatus::Running), run("vote", RunStatus::Succeeded));
    for r in [&gone, &alive, &done] {
        s.save_run(r.clone()).await.expect("save");
    }
    let failed = s.fail_interrupted_runs_of(vec![gone.id.clone(), done.id.clone()]).await.expect("fail");
    assert_eq!(failed.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), [gone.id.as_str()], "a finished run stays as it ended");
    assert_eq!(s.get_run(&alive.id).await.expect("alive").status, RunStatus::Running, "one not named is left alone");
    assert_eq!(s.get_run(&done.id).await.expect("done").status, RunStatus::Succeeded);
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
        deadline: None,
        flag: None,
    };
    s.save_case(c.clone()).await.expect("save");
    assert_eq!(s.find_case("vote", "thread-1").await.expect("find"), Some(c.clone()));
    assert_eq!(s.find_case("discuss", "thread-1").await.expect("find"), None);
    let dup = Case { id: new_id(), ..c.clone() };
    assert!(s.save_case(dup).await.is_err());
}

/// #40 RUN-F06: a case's status, activity time and deadline change by
/// compare-and-set updates, so a stale reader cannot undo a close.
#[tokio::test]
async fn a_case_status_changes_only_from_the_status_it_was_read_in() {
    let s = Store::in_memory().expect("store");
    let now = Utc::now();
    let c = Case {
        id: new_id(),
        automation_id: "vote".into(),
        key: "k".into(),
        title: "t".into(),
        url: None,
        status: CaseStatus::Active,
        created_at: now,
        updated_at: now,
        closed: None,
        deadline: None,
        flag: None,
    };
    s.save_case(c.clone()).await.expect("save");
    let closed = CaseClosed { at: now, by: CaseCloser::Me, reason: "done".into(), run_id: None };
    assert!(s.set_case_status(&c.id, CaseStatus::Active, CaseStatus::Closed, Some(closed.clone()), now).await.expect("closes"));
    // A second close, or one from a stale read, changes nothing.
    assert!(!s.set_case_status(&c.id, CaseStatus::Active, CaseStatus::Closed, Some(closed.clone()), now).await.expect("no-op"));
    // Activity on a case that closed meanwhile does not reopen it.
    assert!(!s.touch_case(&c.id, now + Duration::minutes(1)).await.expect("touch"));
    assert!(!s.set_case_deadline("missing", None).await.expect("no such case"));
    let got = s.get_case(&c.id).await.expect("case");
    assert_eq!((got.status, got.closed), (CaseStatus::Closed, Some(closed)));
    assert!(s.set_case_status(&c.id, CaseStatus::Closed, CaseStatus::Active, None, now).await.expect("reopens"));
    assert!(s.touch_case(&c.id, now + Duration::minutes(2)).await.expect("touch"));
    let dl = Deadline { at: now, what: "vote ends".into() };
    assert!(s.set_case_deadline(&c.id, Some(dl.clone())).await.expect("deadline"));
    let got = s.get_case(&c.id).await.expect("case");
    assert_eq!((got.status, got.closed, got.deadline), (CaseStatus::Active, None, Some(dl)));
    assert_eq!(got.updated_at, now + Duration::minutes(2));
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
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: false,
        page: None,
    };
    // An undo window is claimed only by its own timer (#40 OUT-F03).
    let mut w = d.clone();
    w.id = "w1".into();
    w.status = DraftStatus::Sending;
    w.send_at = Some(Utc::now());
    s.save_draft(w.clone()).await.expect("save");
    assert!(!s.claim_send("w1", w.send_at.expect("at") - chrono::Duration::seconds(5)).await.expect("stale"), "an earlier window");
    assert!(s.claim_send("w1", w.send_at.expect("at")).await.expect("own"), "its own window");
    assert_eq!(s.get_draft("w1").await.expect("get").status, DraftStatus::Approved);
    assert!(!s.claim_send("w1", w.send_at.expect("at")).await.expect("again"), "claimed once");
    s.save_draft(d.clone()).await.expect("save");
    // #40 Y3-F11: a list is capped at 200 by default, and an uncapped one sees them all.
    for i in 0..250 {
        let mut p = d.clone();
        p.id = format!("p{i}");
        p.status = DraftStatus::Rejected;
        s.save_draft(p).await.expect("save");
    }
    let rejected = |uncapped| DraftFilter { statuses: vec![DraftStatus::Rejected], uncapped, ..Default::default() };
    assert_eq!(s.list_drafts(rejected(false)).await.expect("capped").len(), 200);
    assert_eq!(s.list_drafts(rejected(true)).await.expect("all").len(), 250);
    // #88 ui-1: the Inbox's Load older continues after the last draft seen, with no overlap and nothing skipped.
    let page = |before: Option<String>, limit| DraftFilter {
        statuses: vec![DraftStatus::Rejected],
        limit: Some(limit),
        before,
        ..Default::default()
    };
    let first = s.list_drafts(page(None, 100)).await.expect("first");
    let second = s.list_drafts(page(first.last().map(|d| d.id.clone()), 1000)).await.expect("second");
    let mut seen: Vec<_> = first.iter().chain(&second).map(|d| d.id.clone()).collect();
    assert_eq!((first.len(), second.len()), (100, 150));
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 250, "every draft once");
    assert!(s.list_drafts(page(Some("nope".into()), 10)).await.expect("unknown").is_empty(), "an id that is not a draft is no cursor");
    assert!(s.transition_draft(&d.id, DraftStatus::Pending, DraftStatus::Approved).await.expect("first"));
    assert!(!s.transition_draft(&d.id, DraftStatus::Pending, DraftStatus::Rejected).await.expect("second"));
    let got = s.get_draft(&d.id).await.expect("get");
    assert_eq!(got.status, DraftStatus::Approved);
    assert!(got.decided_at.is_some());
    let pending = s.list_drafts(DraftFilter { statuses: vec![DraftStatus::Pending], ..Default::default() }).await.expect("list");
    assert!(pending.is_empty());
    // A save after a claim never undoes a decision that landed in between.
    let mut edited = got.clone();
    edited.body = "edited".into();
    assert!(!s.update_draft(edited.clone(), DraftStatus::Sending).await.expect("update"), "it is approved, not sending");
    assert_eq!(s.get_draft(&d.id).await.expect("get").body, d.body);
    edited.status = DraftStatus::Sent;
    assert!(s.update_draft(edited.clone(), DraftStatus::Approved).await.expect("update"));
    assert_eq!(s.get_draft(&d.id).await.expect("get").status, DraftStatus::Sent);

    // Where it goes is written only by set_delivery, never by update_draft.
    let target = DeliveryTarget { message_id: Some("m1".into()), to: vec!["dev@example.org".into()], ..Default::default() };
    s.set_delivery(&d.id, &target).await.expect("set");
    edited.delivery = Some(DeliveryTarget { message_id: Some("other".into()), ..Default::default() });
    s.update_draft(edited, DraftStatus::Sent).await.expect("update");
    assert_eq!(s.get_draft(&d.id).await.expect("get").delivery, Some(target));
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

/// #40 RUN-F09: a pause and a firing time are written one column at a time,
/// so neither undoes the other whatever order they land in.
#[tokio::test]
async fn a_pause_and_a_firing_time_do_not_overwrite_each_other() {
    let s = Store::in_memory().expect("store");
    let (t0, t1) = (Utc::now() - Duration::minutes(5), Utc::now());
    s.set_last_fired("d", t0).await.expect("fired");
    // A tick read the state (not paused, t0); the owner pauses; the tick then writes t1.
    s.set_paused("d", true).await.expect("pause");
    s.set_last_fired("d", t1).await.expect("fired");
    let st = s.trigger_state("d").await.expect("state");
    assert!(st.paused && st.last_fired_at == Some(t1), "{st:?}");
    // And the other way round: a resume does not bring an older firing time back.
    s.set_paused("d", false).await.expect("resume");
    let st = s.trigger_state("d").await.expect("state");
    assert!(!st.paused && st.last_fired_at == Some(t1), "{st:?}");
    s.set_paused("fresh", true).await.expect("an unseen automation");
    assert!(s.trigger_state("fresh").await.expect("state").paused);
}

#[tokio::test]
async fn a_poll_records_only_what_it_owns_and_failing_is_raised_once() {
    let s = Store::in_memory().expect("store");
    let now = Utc::now();
    let mins = |m: i64| now - Duration::minutes(m);
    // The owner's pause stands whatever a poll records.
    s.set_trigger_state("w", TriggerState { paused: true, ..Default::default() }).await.expect("pause");
    assert_eq!(s.record_poll("w", mins(20), Some("down".into()), true, mins(50)).await.expect("poll"), (Some(mins(20)), false));
    let st = s.trigger_state("w").await.expect("state");
    assert!(st.paused && st.last_error.as_deref() == Some("down") && st.last_polled_at == Some(mins(20)));
    // Still failing: the start stays; a raise is claimed once.
    assert_eq!(s.record_poll("w", mins(10), Some("down".into()), true, mins(40)).await.expect("poll"), (Some(mins(20)), false));
    assert!(s.claim_failing_raised("w", true).await.expect("claim"));
    assert!(!s.claim_failing_raised("w", true).await.expect("again"), "one raise per spell");
    assert_eq!(s.record_poll("w", now, Some("down".into()), true, mins(30)).await.expect("poll"), (Some(mins(20)), true));
    // A poll that works keeps it until it is cleared.
    assert_eq!(s.record_poll("w", now, None, false, now).await.expect("poll"), (Some(mins(20)), true));
    s.clear_failing("w").await.expect("clear");
    assert_eq!(s.trigger_state("w").await.expect("state").failing_since, None);
    assert!(!s.claim_failing_raised("w", true).await.expect("nothing to raise"));
    // After a gap in polling, a failure starts a new spell.
    s.record_poll("w", mins(100), Some("down".into()), true, mins(130)).await.expect("poll");
    assert!(s.claim_failing_raised("w", true).await.expect("claim"));
    assert_eq!(s.record_poll("w", now, Some("down".into()), true, mins(30)).await.expect("poll"), (Some(now), false));
    assert!(s.claim_failing_raised("w", true).await.expect("claim") && s.claim_failing_raised("w", false).await.expect("unclaim"));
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

    let k = KnowledgeState { refreshed_at: Some(Utc::now()), waiting: Some("source 1 waiting".into()), ..Default::default() };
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
        deadline: Some(hangar_core::model::Deadline { at: now, what: "the vote closes".into() }),
        flag: None,
    };
    s.save_case(c.clone()).await.expect("save");
    assert_eq!(s.get_case(&c.id).await.expect("get"), c);

    // The flag is set and cleared on its own; saving the case never touches it.
    s.set_case_flag(&c.id, Some("possible prompt injection".into())).await.expect("flag");
    s.save_case(c.clone()).await.expect("save again");
    assert_eq!(s.get_case(&c.id).await.expect("get").flag.as_deref(), Some("possible prompt injection"));
    s.set_case_flag(&c.id, None).await.expect("clear");
    assert_eq!(s.get_case(&c.id).await.expect("get").flag, None);
}

#[tokio::test]
async fn a_hold_keeps_its_first_run_and_survives_trigger_updates() {
    let s = Store::in_memory().expect("store");
    assert_eq!(s.trip("vote", "r1").await.expect("trip"), "r1");
    assert_eq!(s.trip("vote", "r2").await.expect("again"), "r1", "held for the first run");
    let mut st = s.trigger_state("vote").await.expect("get");
    st.paused = true;
    st.tripped_by = None; // a stale copy never clears the hold
    s.set_trigger_state("vote", st).await.expect("set");
    let st = s.trigger_state("vote").await.expect("get");
    assert_eq!((st.paused, st.tripped_by.as_deref()), (true, Some("r1")));
    s.release_trip("vote", Some("r2".into())).await.expect("hand on");
    assert_eq!(s.trigger_state("vote").await.expect("get").tripped_by.as_deref(), Some("r2"));
    s.set_trigger_state("daily", Default::default()).await.expect("another, not held");
    assert_eq!(s.held_automations().await.expect("held"), [("vote".to_string(), "r2".to_string())]);
    s.release_trip("vote", None).await.expect("release");
    assert!(s.held_automations().await.expect("none").is_empty());
    let st = s.trigger_state("vote").await.expect("get");
    assert_eq!((st.paused, st.tripped_by), (true, None), "the owner's own pause is untouched");
}

#[tokio::test]
async fn event_records_and_knowledge_versions_round_trip() {
    let s = Store::in_memory().expect("store");
    assert!(s.mark_event_seen("vote", "m1").await.expect("seen"));
    let rec = hangar_core::model::EventRecord {
        automation_id: "vote".into(),
        event_id: "m1".into(),
        seen_at: Utc::now(),
        outcome: hangar_core::enums::EventOutcome::Seeded,
        title: Some("[VOTE] 1.0".into()),
        case_id: None,
        run_id: None,
        event: Some(serde_json::json!({ "id": "m1", "title": "[VOTE] 1.0" })),
    };
    s.record_event(rec.clone()).await.expect("record");
    let got = s.get_event("vote", "m1").await.expect("get");
    assert_eq!((got.outcome, got.event.clone()), (rec.outcome, rec.event.clone()));
    // An older seen row without an outcome reads as remembered on the first poll.
    assert!(s.mark_event_seen("vote", "m0").await.expect("seen"));
    assert_eq!(s.get_event("vote", "m0").await.expect("get").outcome, hangar_core::enums::EventOutcome::Seeded);
    assert_eq!(s.list_events("vote", 10).await.expect("list").len(), 2);
    // #40 Y3-F07: at startup a claim with no recorded outcome is forgotten (it never ran); recorded ones stay.
    assert_eq!(s.forget_unrecorded_events().await.expect("forgets"), 1);
    assert!(s.mark_event_seen("vote", "m0").await.expect("claimable again"));
    assert!(!s.mark_event_seen("vote", "m1").await.expect("recorded stays seen"));
    // A claim whose event already has a run only lost its outcome: it stays (#40 Y3-F07 review).
    assert!(s.mark_event_seen("vote", "m2").await.expect("claimed"));
    let mut started = run("vote", RunStatus::Running);
    started.event = Some(serde_json::json!({ "id": "m2" }));
    s.save_run(started).await.expect("run");
    assert_eq!(s.forget_unrecorded_events().await.expect("forgets"), 1, "only m0, claimed again above");
    assert!(!s.mark_event_seen("vote", "m2").await.expect("still seen"), "its run exists: never run twice");

    let mut k = hangar_store::KnowledgeState::default();
    let now = Utc::now();
    for i in 0..9 {
        assert!(k.observe(&format!("v{i}"), now));
    }
    assert!(!k.observe("v8", now), "the same version is not new");
    assert_eq!((k.version.as_deref(), k.versions.len(), k.versions[0].version.as_str()), (Some("v8"), hangar_store::KEEP_VERSIONS, "v8"));
    s.set_knowledge_state("repo", k.clone()).await.expect("save");
    assert_eq!(s.knowledge_state("repo").await.expect("get"), k);
}

#[test]
fn the_state_folder_and_database_are_private() {
    use std::os::unix::fs::PermissionsExt as _;
    let t = tempfile::tempdir().expect("tempdir");
    let db = t.path().join("state/hangar.db");
    let _store = hangar_store::Store::open(&db).expect("opens");
    let mode = |p: &std::path::Path| std::fs::metadata(p).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode(&t.path().join("state")), 0o700);
    assert_eq!(mode(&db), 0o600);
}

#[tokio::test]
async fn signals_are_used_once_and_proposals_move_by_compare_and_set() {
    use hangar_core::analyse::{Proposal, ProposalStatus, Risk, Signal, SignalKind};
    let s = Store::in_memory().expect("store");
    let sig = |id: &str, kind: SignalKind| Signal {
        id: id.into(),
        element: "automation:vote".into(),
        facet: "guideline.text".into(),
        kind,
        run_id: Some("r".into()),
        draft_id: Some("d".into()),
        before: Some("removed".into()),
        after: Some("approved".into()),
        detail: String::new(),
        at: Utc::now(),
        used_by: None,
    };
    for (id, k) in [("s1", SignalKind::DraftEdited), ("s2", SignalKind::DraftAsWritten), ("s3", SignalKind::DraftRejected)] {
        s.add_signal(sig(id, k)).await.expect("add");
    }
    let edits = [SignalKind::DraftEdited, SignalKind::DraftRejected];
    assert_eq!(
        s.unused_signals("automation:vote", &edits).await.expect("unused").iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
        ["s1", "s3"]
    );
    assert_eq!(s.use_signals(&["s1".into(), "s3".into()], Some("p1")).await.expect("use"), 2);
    assert_eq!(s.use_signals(&["s1".into()], Some("p2")).await.expect("again"), 0, "a used signal is never taken twice");
    assert!(s.unused_signals("automation:vote", &edits).await.expect("unused").is_empty());
    s.use_signals(&["s1".into()], None).await.expect("release");
    assert_eq!(s.unused_signals("automation:vote", &edits).await.expect("unused").len(), 1);
    assert_eq!(s.signals("automation:vote", Utc::now() - chrono::Duration::days(30)).await.expect("all").len(), 3);

    let p = Proposal {
        id: "p1".into(),
        element: "automation:vote".into(),
        facet: "guideline.text".into(),
        file: "automations/vote/guidelines/learned.md".into(),
        rule: "Lead with the vote.".into(),
        rationale: "You moved the vote to the top twice.".into(),
        expected: "Fewer edits.".into(),
        evidence: vec!["s1".into(), "s3".into()],
        risk: Risk::Low,
        status: ProposalStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
        snooze_until: None,
        accepted_at: None,
        applied_by: None,
    };
    s.save_proposal(p.clone()).await.expect("save");
    assert_eq!(s.get_proposal("p1").await.expect("get"), p);
    assert!(s.set_proposal_rule("p1", "Lead with your vote.").await.expect("edit"));
    assert!(s.transition_proposal("p1", ProposalStatus::Pending, ProposalStatus::Applying, None, None).await.expect("claim"));
    assert!(!s.transition_proposal("p1", ProposalStatus::Pending, ProposalStatus::Rejected, Some("no".into()), None).await.expect("lost"));
    assert!(!s.set_proposal_rule("p1", "x").await.expect("too late"));
    // The notice that a rule turned out worse is claimed once (migration 49), by whoever sets the mark first.
    assert!(s.claim_worse_notice("p1").await.expect("claim"));
    assert!(!s.claim_worse_notice("p1").await.expect("second"));
    assert!(!s.claim_worse_notice("nope").await.expect("unknown"));
    assert!(s.transition_proposal("p1", ProposalStatus::Applying, ProposalStatus::Accepted, None, None).await.expect("done"));
    let got = s.get_proposal("p1").await.expect("get");
    assert_eq!((got.status, got.rule.as_str(), got.decided_at.is_some()), (ProposalStatus::Accepted, "Lead with your vote.", true));
    assert_eq!(s.proposals(Some("automation:vote"), &[ProposalStatus::Accepted]).await.expect("list").len(), 1);
    assert!(s.proposals(None, &[ProposalStatus::Pending]).await.expect("list").is_empty());
    assert!(s.get_proposal("nope").await.is_err());
}

#[tokio::test]
async fn the_spend_ledger_reserves_under_caps_and_settles_every_call() {
    use hangar_store::{Cap, SpendRow};
    let s = Store::in_memory().expect("store");
    let row = |id: &str, automation: &str, reserved: f64| SpendRow {
        id: id.into(),
        at: Utc::now(),
        period: "2026-12".into(),
        kind: "run".into(),
        automation_id: Some(automation.into()),
        run_id: None,
        tool: Some("claude".into()),
        status: "pending".into(),
        reserved,
        cost_usd: None,
        tokens: None,
    };
    let caps =
        |vote: f64| vec![Cap { automation_id: None, monthly_usd: 10.0 }, Cap { automation_id: Some("vote".into()), monthly_usd: vote }];
    assert_eq!(s.reserve(row("a", "vote", 2.0), caps(3.0), true).await.expect("reserve"), None);
    // While it runs, its reservation is held, not spent: what the month leaves is unchanged.
    assert_eq!(s.remaining("2026-12", caps(3.0)).await.expect("left"), Some(3.0));
    assert_eq!(s.spend_totals("2026-12", None).await.expect("totals").held, 2.0);
    s.settle_spend("a", Some(3.5), Some(1200)).await.expect("settle");
    let refused = s.reserve(row("b", "vote", 2.0), caps(3.0), true).await.expect("checked").expect("refused");
    assert_eq!((refused.0.automation_id.as_deref(), refused.1), (Some("vote"), 3.5));
    assert!(s.spend_row("b").await.expect("row").is_none(), "a refused call writes nothing");
    assert_eq!(s.reserve(row("v", "vote", 0.0), caps(3.0), false).await.expect("exempt"), None, "calls a cap never stops are recorded");
    // Another automation is held only by the home's cap.
    assert_eq!(s.reserve(row("c", "digest", 1.0), caps(3.0), true).await.expect("ok"), None);
    s.settle_spend("c", None, Some(500)).await.expect("unknown");
    assert_eq!(s.spend_row("c").await.expect("row").expect("c").status, "unknown");
    assert_eq!(s.reserve(row("d", "digest", 2.0), caps(3.0), true).await.expect("ok"), None);
    assert_eq!(s.settle_interrupted_spend().await.expect("settle"), 2, "the exempt one and d were still pending");
    let home = s.spend_totals("2026-12", None).await.expect("totals");
    assert_eq!((home.usd, home.tokens, home.calls, home.unknown), (6.5, 1700, 4, 3), "unknown calls count at what they reserved");
    assert_eq!(s.spend_totals("2026-12", Some("vote")).await.expect("vote").usd, 3.5);
    let by = s.spend_by("2026-12", "automation").await.expect("by");
    assert_eq!(by.iter().map(|(k, t)| (k.as_str(), t.usd)).collect::<Vec<_>>(), [("vote", 3.5), ("digest", 3.0)]);
    assert_eq!(s.spend_by("2026-12", "tool").await.expect("tool")[0].0, "claude");
    assert_eq!(s.spend_by("2026-12", "kind").await.expect("kind")[0].0, "run");
    assert_eq!(s.remaining("2026-12", vec![]).await.expect("none"), None, "no cap, no limit");
    assert_eq!(s.spend_totals("2026-11", None).await.expect("other month").calls, 0);
}

#[tokio::test]
async fn a_call_without_a_cap_reserves_a_share_and_held_money_is_not_spent() {
    use hangar_store::{Cap, Reservation, SpendRow};
    let s = Store::in_memory().expect("store");
    let row = |id: &str, automation: Option<&str>| SpendRow {
        id: id.into(),
        at: Utc::now(),
        period: "2026-12".into(),
        kind: "run".into(),
        automation_id: automation.map(String::from),
        run_id: None,
        tool: Some("claude".into()),
        status: "pending".into(),
        reserved: 0.0,
        cost_usd: None,
        tokens: None,
    };
    let home = vec![Cap { automation_id: None, monthly_usd: 10.0 }];
    // Two runs may go together: each is reserved half of what the month leaves.
    assert_eq!(s.reserve_share(row("a", None), home.clone(), None, 2).await.expect("a"), Reservation::Held(5.0));
    assert_eq!(s.reserve_share(row("b", None), home.clone(), None, 2).await.expect("b"), Reservation::Held(5.0));
    let t = s.spend_totals("2026-12", None).await.expect("totals");
    assert_eq!((t.usd, t.held, t.calls, t.unknown), (0.0, 10.0, 2, 2), "held is not spent");
    assert_eq!(s.remaining("2026-12", home.clone()).await.expect("left"), Some(10.0));
    // A third does not fit beside them: it waits (nothing is written), the month is not spent.
    match s.reserve_share(row("c", None), home.clone(), None, 2).await.expect("c") {
        Reservation::Full { spent, held, .. } => assert_eq!((spent, held), (0.0, 10.0)),
        other => panic!("{other:?}"),
    }
    assert!(s.spend_row("c").await.expect("row").is_none());
    // a settles at $1: it is spent, its hold is gone, and the next call gets its share of what is left, read in the
    // transaction, but no more than is free beside b.
    s.settle_spend("a", Some(1.0), None).await.expect("settle");
    assert_eq!(s.reserve_share(row("c", None), home.clone(), None, 2).await.expect("c"), Reservation::Held(4.0));
    // b ends without a cost: it counts at its share, as spent.
    s.settle_spend("b", None, None).await.expect("unknown");
    let t = s.spend_totals("2026-12", None).await.expect("totals");
    assert_eq!((t.usd, t.held), (6.0, 4.0));
    // A cap of the call's own is reserved as it is, but never more than the month leaves.
    s.settle_spend("c", Some(0.0), None).await.expect("c");
    assert_eq!(s.reserve_share(row("d", None), home.clone(), Some(1.0), 2).await.expect("d"), Reservation::Held(1.0));
    assert_eq!(
        s.reserve_share(row("e", None), home.clone(), Some(50.0), 2).await.expect("e"),
        Reservation::Full { cap: home[0].clone(), spent: 6.0, held: 1.0 }
    );
    s.settle_spend("d", Some(0.0), None).await.expect("d");
    assert_eq!(s.reserve_share(row("e", None), home.clone(), Some(50.0), 2).await.expect("e"), Reservation::Held(4.0));
    // The tighter cap sets the share, and a spent month is refused whatever is held.
    let both = vec![home[0].clone(), Cap { automation_id: Some("x".into()), monthly_usd: 1.0 }];
    s.settle_spend("e", Some(0.0), None).await.expect("e");
    assert_eq!(s.reserve_share(row("f", Some("x")), both.clone(), None, 2).await.expect("f"), Reservation::Held(0.5));
    assert_eq!(
        s.reserve_share(row("g", Some("y")), both.clone(), None, 1).await.expect("g"),
        Reservation::Held(3.5),
        "another automation sees the home's cap only"
    );
    s.settle_spend("f", Some(1.0), None).await.expect("f");
    assert_eq!(
        s.reserve_share(row("h", Some("x")), both, None, 2).await.expect("h"),
        Reservation::Spent(Cap { automation_id: Some("x".into()), monthly_usd: 1.0 }, 1.0)
    );
    // No cap and no cap of its own: nothing to reserve.
    assert_eq!(s.reserve_share(row("i", None), vec![], None, 2).await.expect("i"), Reservation::Held(0.0));
    // A fixed row is refused only by a spent month.
    assert!(
        s.reserve(row("j", Some("x")), vec![Cap { automation_id: Some("x".into()), monthly_usd: 1.0 }], true)
            .await
            .expect("checked")
            .is_some()
    );
}

#[tokio::test]
async fn a_share_too_small_to_work_waits_or_counts_as_spent_and_a_released_hold_frees_its_room() {
    use hangar_store::{Cap, MIN_SHARE_USD, Reservation, SpendRow};
    let s = Store::in_memory().expect("store");
    let row = |id: &str| SpendRow {
        id: id.into(),
        at: Utc::now(),
        period: "2026-12".into(),
        kind: "run".into(),
        automation_id: None,
        run_id: None,
        tool: Some("claude".into()),
        status: "pending".into(),
        reserved: 0.0,
        cost_usd: None,
        tokens: None,
    };
    let home = vec![Cap { automation_id: None, monthly_usd: 10.0 }];
    // Many slots: the share is never below the floor while the month leaves that much.
    assert_eq!(s.reserve_share(row("a"), home.clone(), None, 1000).await.expect("a"), Reservation::Held(MIN_SHARE_USD));
    // A hold leaving less free than the floor makes the call wait, not start with a sliver.
    s.reserve(SpendRow { reserved: 9.6, ..row("big") }, vec![], false).await.expect("big");
    match s.reserve_share(row("b"), home.clone(), None, 2).await.expect("b") {
        Reservation::Full { held, .. } => assert!((held - 9.85).abs() < 1e-9),
        other => panic!("{other:?}"),
    }
    assert!(s.spend_row("b").await.expect("row").is_none(), "waiting writes nothing");
    // Releasing a hold gives its room back and leaves a skipped row, once.
    assert!(s.release_spend("big").await.expect("release"));
    assert!(!s.release_spend("big").await.expect("again"), "only a pending row is released");
    assert!(!s.release_spend("nothing").await.expect("none"));
    let t = s.spend_totals("2026-12", None).await.expect("totals");
    assert_eq!((t.held, t.skipped), (MIN_SHARE_USD, 1));
    // $9.90 spent: $0.10 is left, less than a run can work with, so the month counts as spent.
    s.settle_spend("a", Some(9.9), None).await.expect("a");
    match s.reserve_share(row("c"), home.clone(), None, 2).await.expect("c") {
        Reservation::Spent(_, spent) => assert!((spent - 9.9).abs() < 1e-9),
        other => panic!("{other:?}"),
    }
    // A cap of its own that fits what is left is the owner's choice and goes ahead.
    assert_eq!(s.reserve_share(row("d"), home.clone(), Some(0.05), 2).await.expect("d"), Reservation::Held(0.05));
    assert!(matches!(s.reserve_share(row("e"), home, Some(1.0), 2).await.expect("e"), Reservation::Spent(..)));
}

#[tokio::test]
async fn reservations_made_together_never_pass_the_cap_between_them() {
    use hangar_store::{Cap, Reservation, SpendRow};
    let s = Store::in_memory().expect("store");
    let caps = vec![Cap { automation_id: None, monthly_usd: 10.0 }];
    let mut tasks = Vec::new();
    for i in 0..8 {
        let (s, caps) = (s.clone(), caps.clone());
        tasks.push(tokio::spawn(async move {
            let row = SpendRow {
                id: format!("r{i}"),
                at: Utc::now(),
                period: "2026-12".into(),
                kind: "run".into(),
                automation_id: None,
                run_id: None,
                tool: Some("claude".into()),
                status: "pending".into(),
                reserved: 0.0,
                cost_usd: None,
                tokens: None,
            };
            s.reserve_share(row, caps, None, 2).await.expect("reserve")
        }));
    }
    let mut held = 0.0;
    for t in tasks {
        if let Reservation::Held(x) = t.await.expect("task") {
            held += x;
        }
    }
    assert_eq!(held, 10.0, "two shares fit, the rest wait");
    assert_eq!(s.spend_totals("2026-12", None).await.expect("totals").held, 10.0);
}

#[tokio::test]
async fn a_trial_runs_one_twin_at_a_time_and_never_more_than_it_may() {
    use hangar_core::trial::{PairState, TRIAL_MAX_TWINS, Trial, TrialOutcome, TrialStatus};
    let s = Store::in_memory().expect("store");
    let now = Utc::now();
    let t = Trial {
        id: "t1".into(),
        automation_id: "a".into(),
        model: "sonnet".into(),
        print: "p".into(),
        status: TrialStatus::Running,
        reason: None,
        outcome: None,
        actor: "me".into(),
        started_at: now,
        ends_at: now + Duration::days(14),
        finished_at: None,
    };
    assert!(s.start_trial(t.clone()).await.expect("start"));
    assert!(!s.start_trial(Trial { id: "t2".into(), ..t.clone() }).await.expect("start"), "one running trial per automation");
    assert_eq!(s.latest_trial("a").await.expect("latest").map(|t| t.id), Some("t1".into()));
    assert!(s.latest_trial("b").await.expect("latest").is_none());
    // One pair in flight at a time.
    assert!(s.claim_pair("t1", "r1", now).await.expect("claim"));
    assert!(!s.claim_pair("t1", "r2", now).await.expect("claim"), "r1's twin is still in flight");
    assert!(s.move_pair("t1", "r1", PairState::Claimed, PairState::Running, Some("w1")).await.expect("move"));
    assert!(!s.move_pair("t1", "r1", PairState::Claimed, PairState::Running, None).await.expect("move"), "compare-and-set");
    assert!(s.move_pair("t1", "r1", PairState::Running, PairState::Done, None).await.expect("move"));
    // Discarded pairs do not count; the cap is on the rest.
    for i in 2..=TRIAL_MAX_TWINS {
        let r = format!("r{i}");
        assert!(s.claim_pair("t1", &r, now + Duration::seconds(i as i64)).await.expect("claim"), "{r}");
        assert!(s.move_pair("t1", &r, PairState::Claimed, PairState::Done, None).await.expect("move"));
    }
    assert!(!s.claim_pair("t1", "r-extra", now).await.expect("claim"), "at most {TRIAL_MAX_TWINS}");
    let pairs = s.trial_pairs("t1").await.expect("pairs");
    assert_eq!((pairs.len(), pairs[0].twin_run.as_deref()), (TRIAL_MAX_TWINS, Some("w1")));
    // Ended once; a stopped trial takes no pair.
    let out = TrialOutcome::TooFew { informative: 1 };
    assert!(s.end_trial("t1", TrialStatus::Done, None, Some(out.clone())).await.expect("end"));
    assert!(!s.end_trial("t1", TrialStatus::Stopped, Some("x".into()), None).await.expect("end"));
    let got = s.get_trial("t1").await.expect("trial");
    assert_eq!((got.status, got.outcome, got.finished_at.is_some()), (TrialStatus::Done, Some(out), true));
    assert!(s.get_trial("nope").await.is_err());
    assert!(s.start_trial(Trial { id: "t3".into(), started_at: now + Duration::seconds(60), ..t.clone() }).await.expect("a new one after"));
    assert!(s.claim_pair("t3", "q1", now).await.expect("claim"));
    assert_eq!(s.discard_unfinished_pairs().await.expect("discard"), 1);
    assert!(s.claim_pair("t3", "q2", now).await.expect("claim"), "a discarded pair frees the slot");
    assert!(s.end_trial("t3", TrialStatus::Stopped, Some("you stopped it".into()), None).await.expect("end"));
    assert!(!s.claim_pair("t3", "q3", now).await.expect("claim"), "not after it ended");
}

#[test]
fn the_knowledge_index_migrates_to_ordered_nodes_and_keeps_approvals() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("knowledge.db");
    let ix = KnowledgeIndex::open(&path).expect("open");
    ix.set_pack(&PackIndex { pack: "p".into(), approved: Some("sig".into()), generation: 4, ..Default::default() }).expect("pack");
    drop(ix);
    // As version 2 left it: no node order, no split version.
    let c = rusqlite::Connection::open(&path).expect("sqlite");
    c.execute_batch("ALTER TABLE kn_nodes DROP COLUMN ord; ALTER TABLE kn_docs DROP COLUMN split; PRAGMA user_version = 2;").expect("v2");
    drop(c);
    let ix = KnowledgeIndex::open(&path).expect("migrated");
    let p = ix.pack("p").expect("pack").expect("kept");
    assert_eq!((p.approved.as_deref(), p.generation), (Some("sig"), 4), "the owner's approval survives");
    let text = "fn a() {}\nfn b() {}\n";
    let stat = DocStat { size: 1, mtime_ns: 1, inode: 1, hash: hangar_core::kindex::hash(text), deleted: false, split: 2 };
    let nodes = hangar_core::kindex::nodes("0/a.rs", text, false, hangar_core::ksplit::lang_of("a.rs"));
    ix.apply("p", 5, &[DocChange::Text { key: "0/a.rs".into(), stat, nodes }]).expect("apply");
    assert_eq!(ix.docs("p").expect("docs")["0/a.rs"].split, 2);
    assert_eq!(ix.document_sections("p", "0/a.rs").expect("nodes").len(), 3);
}

#[tokio::test]
async fn an_automations_drafts_are_counted_per_action_from_its_kept_runs_only() {
    let s = Store::in_memory().expect("store");
    let now = Utc::now();
    let draft = |run: &Run,
                 action: &str,
                 policy: Policy,
                 status: DraftStatus,
                 decided: Option<chrono::DateTime<Utc>>,
                 at: chrono::DateTime<Utc>| Draft {
        id: new_id(),
        run_id: run.id.clone(),
        automation_id: run.automation_id.clone(),
        action: action.into(),
        target: None,
        subject: None,
        body: "b".into(),
        rationale: None,
        policy,
        status,
        outcome: None,
        created_at: at,
        decided_at: decided,
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: false,
        page: None,
    };
    let kept = run("a", RunStatus::Succeeded);
    let mut eval = run("a", RunStatus::Succeeded);
    eval.eval = Some("set".into());
    eval.kind = hangar_core::model::RunKind::Eval;
    let tripped = run("a", RunStatus::Succeeded);
    let mut on_flagged = run("a", RunStatus::Succeeded);
    let case = Case {
        id: new_id(),
        automation_id: "a".into(),
        key: "k".into(),
        title: "t".into(),
        url: None,
        status: CaseStatus::Active,
        created_at: now,
        updated_at: now,
        closed: None,
        deadline: None,
        flag: None,
    };
    s.save_case(case.clone()).await.expect("case");
    s.set_case_flag(&case.id, Some("tripped".into())).await.expect("flag");
    on_flagged.case_id = Some(case.id.clone());
    let other = run("b", RunStatus::Succeeded);
    for r in [&kept, &eval, &tripped, &on_flagged, &other] {
        s.save_run(r.clone()).await.expect("run");
    }
    s.audit(AuditEntry::new("hangar", "run.tripped", format!("run:{}", tripped.id), json!({}))).await.expect("audit");
    let old = now - Duration::days(100);
    let earlier = now - Duration::days(2);
    for d in [
        draft(&kept, "reply", Policy::Approve, DraftStatus::Pending, None, earlier),
        draft(&kept, "reply", Policy::Approve, DraftStatus::Rejected, Some(now), now - Duration::hours(1)),
        draft(&kept, "comment", Policy::Approve, DraftStatus::Rejected, Some(now), now),
        draft(&kept, "post", Policy::Never, DraftStatus::Rejected, Some(earlier), earlier),
        draft(&tripped, "post", Policy::Never, DraftStatus::Rejected, Some(now), now),
        draft(&tripped, "reply", Policy::Approve, DraftStatus::Pending, None, now),
        draft(&on_flagged, "reply", Policy::Auto, DraftStatus::Approved, Some(now), now),
        draft(&eval, "reply", Policy::Approve, DraftStatus::Pending, None, now),
        draft(&eval, "post", Policy::Never, DraftStatus::Rejected, Some(now), now),
        draft(&kept, "note", Policy::Approve, DraftStatus::Pending, None, old),
        draft(&other, "reply", Policy::Approve, DraftStatus::Pending, None, now),
    ] {
        s.save_draft(d).await.expect("draft");
    }
    let counts = s.automation_action_counts("a", now - Duration::days(90)).await.expect("counts");
    let by: std::collections::BTreeMap<&str, &ActionCount> = counts.iter().map(|c| (c.action.as_str(), c)).collect();
    assert_eq!(by.keys().copied().collect::<Vec<_>>(), ["comment", "post", "reply"], "old drafts and other automations are out");
    let reply = by["reply"];
    assert_eq!(reply.used, 2, "the owner's later rejection counts; suspect runs, flagged cases and evals do not");
    assert_eq!(reply.last_used.map(|t| t.timestamp()), Some((now - Duration::hours(1)).timestamp()));
    assert_eq!((by["comment"].used, by["comment"].last_used), (0, None), "refused at ingest");
    assert_eq!((by["post"].used, by["post"].refused), (0, 2), "refused by policy, the tripped run included, never the eval");
    assert_eq!(by["post"].last_refused_run.as_deref(), Some(tripped.id.as_str()));
    assert_eq!(by["post"].last_refused.map(|t| t.timestamp()), Some(now.timestamp()));
}

/// #40 Y3-F09: a closure is set only while the run still has the status it was worked out from.
#[tokio::test]
async fn a_closure_is_set_only_while_the_status_is_unchanged() {
    let s = Store::in_memory().expect("store");
    let r = run("vote", RunStatus::Running);
    s.save_run(r.clone()).await.expect("run");
    let mut done = r.clone();
    done.status = RunStatus::Succeeded;
    s.save_run(done).await.expect("finished meanwhile");
    assert!(!s.set_run_closure(&r.id, RunStatus::Running, Closure::Closed).await.expect("stale"), "the run finished: nothing is written");
    let got = s.get_run(&r.id).await.expect("run");
    assert_eq!((got.status, got.closure), (RunStatus::Succeeded, Closure::Open));
    assert!(s.set_run_closure(&r.id, RunStatus::Succeeded, Closure::Closed).await.expect("current"));
    assert_eq!(s.get_run(&r.id).await.expect("run").closure, Closure::Closed);
}

/// #40 Z4-F04: a deleted action item's text is gone from the database file and its log.
#[tokio::test]
async fn a_deleted_item_leaves_no_text_in_the_database_files() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("hangar.db");
    let s = Store::open(&path).expect("open");
    let marker = "zq-private-detail-4417";
    let mut it = item("Reply to the lender", Priority::Recommended, ItemStatus::Open);
    it.detail = format!("Account note: {marker}");
    s.save_item(it.clone()).await.expect("save");
    let holds = |marker: &str| {
        ["", "-wal"].iter().any(|suffix| {
            let bytes = std::fs::read(format!("{}{suffix}", path.display())).unwrap_or_default();
            bytes.windows(marker.len()).any(|w| w == marker.as_bytes())
        })
    };
    assert!(holds(marker), "sanity: the text is stored before the delete");
    s.delete_item(&it.id).await.expect("delete");
    assert!(!holds(marker), "the text is in neither the file nor the write-ahead log");
}

fn offer(id: &str, draft: &str, channel: hangar_core::alerts::ChannelKind, hours: i64) -> hangar_store::Offer {
    let now = Utc::now();
    hangar_store::Offer {
        id: id.into(),
        draft_id: draft.into(),
        channel,
        text_hash: "h".into(),
        chat: "1".into(),
        message_ref: String::new(),
        created_at: now,
        expires_at: now + chrono::Duration::hours(hours),
        state: "open".into(),
        decided_via: None,
        config: "c".into(),
        retiring: false,
    }
}

#[tokio::test]
async fn a_chat_token_is_used_once_in_time_and_takes_its_sibling_with_it() {
    use hangar_core::alerts::ChannelKind;
    use hangar_core::remote::{Verb, Via};
    use hangar_store::TokenUse;
    let s = Store::in_memory().expect("store");
    let tokens = vec![("ta".to_string(), Verb::Approve), ("tr".to_string(), Verb::Reject)];
    s.add_offer(offer("o1", "d1", ChannelKind::Telegram, 24), tokens.clone()).await.expect("offer");
    s.set_offer_message("o1", "77").await.expect("message");
    assert_eq!(s.use_token("nope", Utc::now()).await.expect("unknown"), TokenUse::Unknown);
    let TokenUse::Consumed(o, v) = s.use_token("ta", Utc::now()).await.expect("first") else { panic!("first use") };
    assert_eq!((o.draft_id.as_str(), o.message_ref.as_str(), v), ("d1", "77", Verb::Approve));
    assert_eq!(s.use_token("ta", Utc::now()).await.expect("replay"), TokenUse::Used);
    assert_eq!(s.use_token("tr", Utc::now()).await.expect("sibling"), TokenUse::Used, "one message decides once");

    // Past its expiry, nothing is consumed.
    s.add_offer(offer("o2", "d2", ChannelKind::Slack, 24), vec![("tb".into(), Verb::Approve)]).await.expect("offer");
    assert_eq!(s.use_token("tb", Utc::now() + chrono::Duration::hours(25)).await.expect("late"), TokenUse::Expired);
    assert!(matches!(s.use_token("tb", Utc::now()).await.expect("in time"), TokenUse::Consumed(..)), "an expired press consumed nothing");

    // A decision closes every open offer of the draft and says where it was made.
    s.add_offer(offer("o3", "d3", ChannelKind::Telegram, 24), vec![("tc".into(), Verb::Approve)]).await.expect("offer");
    s.add_offer(offer("o4", "d3", ChannelKind::Slack, 24), vec![("td".into(), Verb::Approve)]).await.expect("offer");
    assert_eq!(s.decided_via("d3").await.expect("none yet"), None);
    let closed = s.close_offers("d3", Via::Inbox).await.expect("closes");
    assert_eq!(closed.len(), 2);
    assert!(s.close_offers("d3", Via::Inbox).await.expect("again").is_empty());
    assert_eq!(s.use_token("tc", Utc::now()).await.expect("dead"), TokenUse::Used);
    assert_eq!(s.decided_via("d3").await.expect("via"), Some(Via::Inbox));
    assert_eq!(s.offers_for("d3").await.expect("offers").len(), 2);

    // An offer that was never posted leaves nothing behind.
    s.add_offer(offer("o5", "d5", ChannelKind::Telegram, 24), vec![("te".into(), Verb::Approve)]).await.expect("offer");
    s.drop_offer("o5").await.expect("dropped");
    assert_eq!(s.use_token("te", Utc::now()).await.expect("gone"), TokenUse::Unknown);

    // Finishing one offer, closing a channel's, expiring and pruning.
    s.add_offer(offer("o6", "d6", ChannelKind::Telegram, 24), vec![("tf".into(), Verb::Approve)]).await.expect("offer");
    assert!(s.finish_offer("o6").await.expect("finished"), "this call closed it");
    assert_eq!(s.use_token("tf", Utc::now()).await.expect("finished"), TokenUse::Used);
    assert!(!s.finish_offer("o6").await.expect("again"), "an offer already closed is not closed again");
    s.add_offer(offer("o7", "d7", ChannelKind::Slack, 24), vec![("tg".into(), Verb::Approve)]).await.expect("offer");
    s.set_offer_message("o7", "78").await.expect("posted");
    s.set_offer_message("o2", "79").await.expect("posted");
    s.add_offer(offer("o10", "d10", ChannelKind::Slack, 24), vec![]).await.expect("unposted claim");
    assert_eq!(s.close_channel_offers(ChannelKind::Slack).await.expect("channel").len(), 2, "o2 (pressed, never closed) and o7");
    assert!(s.prune_offers(Utc::now() - chrono::Duration::days(30)).await.expect("keeps recent") == 0);
    assert!(
        s.prune_offers(Utc::now() + chrono::Duration::days(1)).await.expect("prunes closed") == 5,
        "o2, o3, o4, o6 and o7; o1 (pressed, never closed) stays"
    );
    assert!(s.offers_for("d3").await.expect("pruned").is_empty());
}

#[cfg(feature = "test-support")]
#[tokio::test]
async fn offers_past_their_expiry_are_closed_once() {
    use hangar_core::alerts::ChannelKind;
    use hangar_core::remote::Verb;
    let s = Store::in_memory().expect("store");
    s.add_offer(offer("o8", "d8", ChannelKind::Slack, 1), vec![("th".into(), Verb::Approve)]).await.expect("offer");
    s.add_offer(offer("o9", "d9", ChannelKind::Slack, 24), vec![("ti".into(), Verb::Approve)]).await.expect("offer");
    s.age_offers(2).await.expect("aged");
    let due = s.expire_offers(Utc::now()).await.expect("expired");
    assert_eq!(due.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["o8"]);
    assert!(s.expire_offers(Utc::now()).await.expect("once").is_empty());
}

/// A run's kind is what lists, yields and counts decide by (#64), never its eval set's name: a shadow
/// run with an unremarkable set id is left out of every list of real runs, and a real run is kept
/// whatever its set looks like.
#[tokio::test]
async fn lists_decide_by_a_runs_kind_not_by_its_set() {
    let s = Store::in_memory().expect("store");
    let mut real = run("a", RunStatus::Succeeded);
    real.eval = Some("example-looks-like-a-shadow-set".into());
    let mut shadow = run("a", RunStatus::Succeeded);
    shadow.kind = RunKind::Shadow;
    shadow.eval = Some("plain-set".into());
    let mut eval = run("a", RunStatus::Succeeded);
    eval.kind = RunKind::Eval;
    eval.eval = Some("example-x".into());
    let mut trial = run("a", RunStatus::Succeeded);
    trial.kind = RunKind::Trial;
    trial.eval = Some("t1".into());
    for r in [&real, &shadow, &eval, &trial] {
        s.save_run(r.clone()).await.expect("run");
    }
    let ids = |runs: Vec<Run>| {
        let mut v: Vec<String> = runs.into_iter().map(|r| r.id).collect();
        v.sort();
        v
    };
    let listed = s.list_runs(RunFilter::default()).await.expect("list");
    assert_eq!(ids(listed), [real.id.clone()], "only the real run is listed");
    let all = s.list_runs(RunFilter { include_evals: true, ..Default::default() }).await.expect("all");
    assert_eq!(all.len(), 4);
    let kinds = |id: &str| all.iter().find(|r| r.id == id).map(|r| r.kind);
    assert_eq!(kinds(&shadow.id), Some(RunKind::Shadow));
    assert_eq!(kinds(&trial.id), Some(RunKind::Trial));
    assert_eq!(kinds(&real.id), Some(RunKind::Real));
    let by_set = s.list_runs(RunFilter { eval_set: Some("plain-set".into()), ..Default::default() }).await.expect("by set");
    assert_eq!(ids(by_set), [shadow.id.clone()], "a set is still looked up by its name");
}

#[tokio::test]
async fn one_open_offer_per_draft_and_channel_is_a_claim_the_insert_takes_or_loses() {
    use hangar_core::alerts::ChannelKind;
    use hangar_core::remote::Verb;
    use hangar_store::TokenUse;
    let s = Store::in_memory().expect("store");
    let tokens = |t: &str| vec![(t.to_string(), Verb::Approve)];
    assert!(s.add_offer(offer("c1", "d1", ChannelKind::Telegram, 24), tokens("t1")).await.expect("claim"));
    assert!(
        !s.add_offer(offer("c2", "d1", ChannelKind::Telegram, 24), tokens("t2")).await.expect("lost"),
        "the draft is claimed in this channel"
    );
    assert_eq!(s.use_token("t2", Utc::now()).await.expect("no token for a lost claim"), TokenUse::Unknown);
    assert!(s.add_offer(offer("c3", "d1", ChannelKind::Slack, 24), tokens("t3")).await.expect("another channel"));
    assert!(s.add_offer(offer("c4", "d2", ChannelKind::Telegram, 24), tokens("t4")).await.expect("another draft"));
    // Released (a failed post), the claim can be taken again.
    s.drop_offer("c1").await.expect("released");
    assert!(s.add_offer(offer("c5", "d1", ChannelKind::Telegram, 24), tokens("t5")).await.expect("retaken"));
    // A decision closes it, and a closed offer holds nothing.
    s.close_offers("d1", hangar_core::remote::Via::Inbox).await.expect("closed");
    assert!(s.add_offer(offer("c6", "d1", ChannelKind::Telegram, 24), tokens("t6")).await.expect("after a decision"));
}

#[tokio::test]
async fn stale_offers_are_retired_so_a_fresh_claim_can_be_made() {
    use hangar_core::alerts::ChannelKind;
    use hangar_core::remote::Verb;
    use hangar_store::TokenUse;
    let s = Store::in_memory().expect("store");
    let now = Utc::now();
    let mut unposted = offer("u1", "d1", ChannelKind::Telegram, 24);
    unposted.message_ref = String::new();
    s.add_offer(unposted, vec![("tu".into(), Verb::Approve)]).await.expect("claim");
    let chat = offer("u1", "d1", ChannelKind::Telegram, 24).chat;
    // Young and in the same chat: kept, a process may be posting it.
    assert!(s.retire_stale_offers("d1", ChannelKind::Telegram, &chat, "c", now).await.expect("retire").is_empty());
    // Another chat (the bot changed), too old to be still posting, or past its expiry: retired, tokens dead.
    let later = now + chrono::Duration::minutes(hangar_store::CLAIM_LEASE_MINUTES + 1);
    assert_eq!(s.retire_stale_offers("d1", ChannelKind::Telegram, "other chat", "c", now).await.expect("chat").len(), 1);
    assert_eq!(s.use_token("tu", Utc::now()).await.expect("dead"), TokenUse::Used);
    let mut posted = offer("u2", "d2", ChannelKind::Telegram, 24);
    posted.message_ref = String::new();
    s.add_offer(posted, vec![]).await.expect("claim");
    assert!(
        s.retire_stale_offers("d2", ChannelKind::Telegram, &chat, "c", later).await.expect("not retired").is_empty(),
        "the sweep owns it"
    );
    s.add_offer(offer("u3", "d3", ChannelKind::Telegram, 24), vec![]).await.expect("claim");
    assert_eq!(
        s.retire_stale_offers("d3", ChannelKind::Telegram, &chat, "c", now + chrono::Duration::hours(25)).await.expect("expired").len(),
        1
    );
    assert!(s.add_offer(offer("u4", "d3", ChannelKind::Telegram, 24), vec![]).await.expect("claim again"));
}

#[tokio::test]
async fn one_telling_per_failing_spell_and_one_report_per_error_go_to_whoever_changes_the_row() {
    use hangar_core::alerts::ChannelKind;
    let s = Store::in_memory().expect("store");
    assert!(s.claim_channel_told(ChannelKind::Telegram).await.expect("first"));
    assert!(!s.claim_channel_told(ChannelKind::Telegram).await.expect("second"));
    s.set_channel_status(ChannelKind::Telegram, Default::default()).await.expect("recovered");
    assert!(s.claim_channel_told(ChannelKind::Telegram).await.expect("a new spell"));

    // A switch-back error is news once per distinct error; with no stop recorded it is always news.
    assert!(s.note_autopilot_error("vote", "reply", "disk full").await.expect("no stop"));
    s.stop_autopilot("vote", "reply", "undone", "d1").await.expect("stop");
    assert!(s.note_autopilot_error("vote", "reply", "disk full").await.expect("first report"));
    assert!(!s.note_autopilot_error("vote", "reply", "disk full").await.expect("same error"));
    assert!(s.note_autopilot_error("vote", "reply", "read-only").await.expect("different error"));
}

#[tokio::test]
async fn a_countdown_moves_by_compare_and_set_and_is_one_per_draft() {
    let s = Store::in_memory().expect("store");
    let t0 = Utc::now();
    assert!(s.add_countdown("d1", "vote", "reply", 1800, t0).await.expect("added"));
    assert!(!s.add_countdown("d1", "vote", "reply", 60, t0).await.expect("again"), "one countdown per draft, ever");
    let c = s.countdown("d1").await.expect("read").expect("row");
    assert_eq!((c.state.as_str(), c.delay_secs, c.is_live()), ("awaiting", 1800, true));
    // It cannot start before a notification reached the owner.
    let due = t0 + Duration::seconds(1800);
    assert!(!s.start_countdown("d1", "seen", t0, due).await.expect("start"));
    assert!(s.note_countdown_delivered("d1", t0, "telegram", None).await.expect("delivered"));
    assert!(!s.note_countdown_delivered("d1", t0 + Duration::seconds(5), "macos", None).await.expect("second"), "the first is kept");
    assert!(s.start_countdown("d1", "seen", t0, due).await.expect("start"));
    assert!(!s.start_countdown("d1", "seen", t0, due).await.expect("twice"));
    assert!(s.touch_countdown("d1", t0 + Duration::seconds(10)).await.expect("touch"));
    // Paused, it keeps what is left and cannot fire; resumed, it counts again.
    assert!(s.pause_countdown("d1", 1700, "quiet").await.expect("pause"));
    assert!(!s.pause_countdown("d1", 1700, "quiet").await.expect("twice"));
    assert!(!s.touch_countdown("d1", t0).await.expect("not running"));
    assert!(!s.claim_countdown_fire("d1", due + Duration::hours(1)).await.expect("paused never fires"));
    let t1 = t0 + Duration::hours(2);
    assert!(s.resume_countdown("d1", t1, t1 + Duration::seconds(1700)).await.expect("resume"));
    assert!(!s.claim_countdown_fire("d1", t1).await.expect("not due"));
    assert!(s.claim_countdown_fire("d1", t1 + Duration::seconds(1700)).await.expect("due"));
    assert!(!s.claim_countdown_fire("d1", t1 + Duration::seconds(1701)).await.expect("one winner"));
    // A Stop or an approval cannot take a send already made; only the firing one ends it.
    assert!(!s.end_countdown_waiting("d1", "stopped", None, t1).await.expect("too late"));
    assert!(s.end_countdown_firing("d1", "sent", None, t1).await.expect("sent"));
    assert!(!s.end_countdown("d1", "stopped", None, t1).await.expect("over"));
    assert_eq!(s.countdown_counts("vote", "reply", t0).await.expect("counts"), (1, 0));
    // An undo of the send is kept until the step is switched back.
    assert!(s.countdown_undone("d1").await.expect("undone"));
    assert!(s.countdown_undone_pending("vote", "reply").await.expect("pending"));
    assert_eq!(s.countdowns_in("undone").await.expect("list").len(), 1);
    assert!(s.countdown_switched_off("d1").await.expect("off"));
    assert!(!s.countdown_undone_pending("vote", "reply").await.expect("settled"));
    assert_eq!(s.countdown_counts("vote", "reply", t0).await.expect("counts"), (1, 0), "an undone send still went");
    // A send that went back to the Inbox another way is closed, so no later undo is taken for the countdown's.
    s.add_countdown("d3", "vote", "reply", 60, t0).await.expect("added");
    assert!(!s.close_sent_countdown("d3", "back", t1).await.expect("not sent"));
    s.note_countdown_delivered("d3", t0, "inbox", None).await.expect("seen");
    s.start_countdown("d3", "seen", t0, t0 + Duration::seconds(60)).await.expect("started");
    assert!(s.claim_countdown_fire("d3", t0 + Duration::seconds(60)).await.expect("claimed"));
    assert!(s.countdown_undone("d3").await.expect("an undo that lands on a send still firing is the countdown's"));
    let d3 = s.countdown("d3").await.expect("read").expect("row");
    assert!((d3.state.as_str(), d3.ended_at.is_some()) == ("undone", true), "it went, so it has an end and counts as sent");
    // A send that went back to the Inbox while it was still firing is closed too (the claim may not have been settled yet).
    s.add_countdown("d5", "vote", "reply", 60, t0).await.expect("added");
    s.note_countdown_delivered("d5", t0, "inbox", None).await.expect("seen");
    s.start_countdown("d5", "seen", t0, t0 + Duration::seconds(60)).await.expect("started");
    assert!(s.claim_countdown_fire("d5", t0 + Duration::seconds(60)).await.expect("claimed"));
    assert!(s.close_sent_countdown("d5", "back", t1).await.expect("closed while firing"));
    assert_eq!(s.countdown("d5").await.expect("read").map(|c| c.state).as_deref(), Some("returned"));
    s.add_countdown("d4", "vote", "reply", 60, t0).await.expect("added");
    s.note_countdown_delivered("d4", t0, "inbox", None).await.expect("seen");
    s.start_countdown("d4", "seen", t0, t0 + Duration::seconds(60)).await.expect("started");
    s.claim_countdown_fire("d4", t0 + Duration::seconds(60)).await.expect("claimed");
    s.end_countdown_firing("d4", "sent", None, t1).await.expect("sent");
    assert!(s.close_sent_countdown("d4", "back", t1).await.expect("closed"));
    assert!(!s.countdown_undone("d4").await.expect("a returned send is no longer undoable as the countdown's"));
    assert_eq!(s.countdown("d4").await.expect("read").map(|c| c.state).as_deref(), Some("returned"));
    // Stopped while counting.
    s.add_countdown("d2", "vote", "reply", 60, t0).await.expect("added");
    assert!(s.end_countdown_waiting("d2", "stopped", Some("you stopped it"), t1).await.expect("stop"));
    assert_eq!(s.countdown_counts("vote", "reply", t0).await.expect("counts"), (2, 1), "d3's send went, d2 was stopped");
    assert!(s.live_countdowns().await.expect("live").is_empty());
    let listed = s.countdowns_of(vec!["d1".into(), "d2".into(), "nope".into()]).await.expect("list");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[1].why.as_deref(), Some("you stopped it"));
}

#[tokio::test]
async fn how_a_chat_decided_a_draft_is_written_with_where() {
    use hangar_core::alerts::ChannelKind;
    use hangar_core::remote::Via;
    let s = Store::in_memory().expect("store");
    s.add_offer(offer("o1", "d1", ChannelKind::Telegram, 24), vec![]).await.expect("offer");
    s.add_offer(offer("o2", "d2", ChannelKind::Telegram, 24), vec![]).await.expect("offer");
    s.close_offers_by("d1", Via::Telegram, Some("reply")).await.expect("by reply");
    s.close_offers("d2", Via::Telegram).await.expect("by button");
    assert_eq!(
        (s.decided_via("d1").await.expect("via"), s.decided_by("d1").await.expect("by")),
        (Some(Via::Telegram), Some("reply".to_string()))
    );
    assert_eq!((s.decided_via("d2").await.expect("via"), s.decided_by("d2").await.expect("by")), (Some(Via::Telegram), None));
    // Undone: neither is kept.
    s.clear_decided("d1").await.expect("cleared");
    assert_eq!((s.decided_via("d1").await.expect("via"), s.decided_by("d1").await.expect("by")), (None, None));
}

#[tokio::test]
async fn the_chats_a_snooze_closed_are_settled_one_by_one_and_the_snooze_when_none_is_left() {
    let s = Store::in_memory().expect("store");
    let now = Utc::now();
    let row = |key: &str| SnoozeRow {
        key: key.into(),
        kind: "draft".into(),
        until: now - Duration::hours(1),
        silence_critical: false,
        created_at: now - Duration::hours(2),
        cause: String::new(),
        returned_at: None,
        via: None,
    };
    let a = row("draft:a");
    s.set_snooze(a.clone()).await.expect("snoozed");
    s.add_reoffer_channels("draft:a", &["telegram".into(), "slack".into()]).await.expect("closed two");
    s.add_reoffer_channels("draft:a", &["slack".into()]).await.expect("again");
    assert_eq!(s.reoffer_state("draft:a").await.expect("state").on, ["telegram", "slack"], "each once");
    // One done: the other waits, and the snooze is not settled.
    assert!(s.settle_reoffer_channel(&a, "telegram", now).await.expect("one"));
    let state = s.reoffer_state("draft:a").await.expect("state");
    assert_eq!((state.on, state.settled_at), (vec!["slack".to_string()], None));
    assert!(s.settle_reoffer_channel(&a, "slack", now).await.expect("two"));
    assert!(s.reoffer_state("draft:a").await.expect("state").settled_at.is_some());
    assert!(!s.settle_reoffer_channel(&a, "slack", now).await.expect("settled"), "once");
    // A snooze that is not running gains no chats, and a re-snooze starts with none.
    s.add_reoffer_channels("draft:nothing", &["slack".into()]).await.expect("ignored");
    s.set_snooze(a).await.expect("again");
    assert!(s.reoffer_state("draft:a").await.expect("state").on.is_empty());
}

#[tokio::test]
async fn one_row_per_alert_and_channel_moves_only_by_its_holder() {
    use hangar_core::alerts::{ChannelKind, Kind};
    use hangar_store::{Delivery, Slot};
    let s = Store::in_memory().expect("store");
    let row = |id: &str, state: &str| Delivery {
        id: id.into(),
        alert_id: "a".into(),
        channel: ChannelKind::Slack,
        kind: Kind::Approval,
        state: state.into(),
        attempts: 0,
        code: 0,
        at: Utc::now(),
        next_try: None,
        automation: None,
    };
    assert!(matches!(s.open_slot(row("r1", "offering"), "me", false).await.expect("won"), Slot::Won(_)));
    match s.open_slot(row("r2", "pending"), "you", false).await.expect("taken") {
        Slot::Taken(n) => assert_eq!((n.delivery.id.as_str(), n.holder.as_deref()), ("r1", Some("me"))),
        Slot::Won(_) => panic!("a second row for the same alert and channel"),
    }
    // Only the holder settles, and only from the state it claimed.
    assert!(!s.step("r1", "you", "offering", "dropped", true).await.expect("not yours"));
    assert!(!s.offered("r1", "you", "m").await.expect("not yours"));
    assert!(!s.settle("r1", "me", "sent", 1, 200).await.expect("not pending"));
    assert!(s.bind_offer("r1", "me", "o1").await.expect("bound"));
    assert!(s.step("r1", "me", "offering", "pending", false).await.expect("moved on"));
    assert!(!s.give_back("r1", "you", "pending").await.expect("not yours"));
    assert!(s.settle("r1", "me", "sent", 1, 200).await.expect("settled"));
    assert!(!s.settle("r1", "me", "failed", 1, 500).await.expect("once"));
    // A claim past its lease goes to the sweeper that gets it first, once.
    assert!(s.take("r1", &["sent"], "offering", "me", None).await.expect("upgrade"));
    s.touch_held("nobody").await.expect("touch");
    let cutoff = Utc::now() + chrono::Duration::minutes(1);
    assert_eq!(s.take_stale(&["offering"], Utc::now() - chrono::Duration::minutes(1), "x", None).await.expect("young").len(), 0);
    let taken = s.take_stale(&["offering"], cutoff, "sweeper", None).await.expect("stale");
    assert_eq!((taken.len(), taken[0].holder.as_deref(), taken[0].was.as_deref()), (1, Some("sweeper"), Some("sent")));
    assert!(s.give_back("r1", "sweeper", "offering").await.expect("back"));
    assert_eq!(s.notification("a", ChannelKind::Slack).await.expect("row").map(|n| n.delivery.state).as_deref(), Some("sent"));
    assert_eq!(s.notification("none", ChannelKind::Slack).await.expect("row"), None);
    assert_eq!(s.approval_alert_of("d").await.expect("none"), None);
}

fn delivery(id: &str, alert: &str, state: &str) -> hangar_store::Delivery {
    hangar_store::Delivery {
        id: id.into(),
        alert_id: alert.into(),
        channel: hangar_core::alerts::ChannelKind::Slack,
        kind: hangar_core::alerts::Kind::Approval,
        state: state.into(),
        attempts: 0,
        code: 0,
        at: Utc::now(),
        next_try: None,
        automation: None,
    }
}

#[tokio::test]
async fn a_sweeper_takes_a_claim_past_its_lease_once_whatever_its_state_or_age() {
    use hangar_core::alerts::ChannelKind;
    let s = Store::in_memory().expect("store");
    // A plain send, a summary and a row whose claim time was never written (a row from before): all stale.
    s.open_slot(delivery("p", "a1", "pending"), "dead", false).await.expect("pending");
    s.add_delivery(delivery("n", "a2", "pending")).await.expect("no claim time");
    s.add_delivery(delivery("d", "a3", "digest")).await.expect("held");
    s.claim_held_by(ChannelKind::Slack, "day:b", &["digest"], None, "pass").await.expect("claimed");
    let n = s.notification("a3", ChannelKind::Slack).await.expect("row").expect("there");
    assert_eq!((n.holder.as_deref(), n.was.as_deref(), n.delivery.state.as_str()), (Some("pass"), Some("digest"), "digesting"));
    assert!(n.claimed_at.is_some());
    // Two sweepers at once, a lease after the claims were made: the rows go to the one that gets each, and to nobody twice.
    s.age_claims(30).await.expect("aged");
    let future = Utc::now() - chrono::Duration::minutes(15);
    let (a, b) = tokio::join!(
        s.take_stale(&["pending", "digesting"], future, "x:1", None),
        s.take_stale(&["pending", "digesting"], future, "y:2", None)
    );
    let (a, b) = (a.expect("a"), b.expect("b"));
    assert_eq!(a.len() + b.len(), 3, "every row once: {} + {}", a.len(), b.len());
    // This engine's own claims are left alone by a start.
    let s2 = Store::in_memory().expect("store");
    s2.open_slot(delivery("m", "a1", "pending"), "engine1:abc", false).await.expect("mine");
    s2.open_slot(delivery("o", "a2", "pending"), "engine0:zzz", false).await.expect("older");
    let got = s2.take_stale(&["pending"], Utc::now() + chrono::Duration::hours(1), "engine1:new", Some("engine1")).await.expect("start");
    assert_eq!(got.iter().map(|n| n.delivery.id.as_str()).collect::<Vec<_>>(), ["o"]);
}

#[tokio::test]
async fn a_summary_that_settles_clears_its_claim_and_a_stale_one_waits_again_and_reopens_its_day() {
    use hangar_core::alerts::ChannelKind;
    use hangar_store::DigestOutcome;
    let s = Store::in_memory().expect("store");
    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 24).expect("date");
    s.add_delivery(delivery("d1", "a1", "digest")).await.expect("held");
    s.claim_held_by(ChannelKind::Slack, "day:b1", &["digest"], Some(today), "pass").await.expect("claim");
    s.finish_batch(ChannelKind::Slack, "day:b1", DigestOutcome::Sent, Utc::now(), true).await.expect("sent");
    let n = s.notification("a1", ChannelKind::Slack).await.expect("row").expect("there");
    assert_eq!((n.delivery.state.as_str(), n.claimed_at), ("digested", None), "a settled row holds no claim time");
    // A claim of the day whose holder is gone: past its lease it waits again and the day is reopened.
    s.add_delivery(delivery("d2", "a2", "digest")).await.expect("held");
    s.claim_held_by(ChannelKind::Slack, "day:b2", &["digest"], Some(today), "dead").await.expect("claim");
    assert_eq!(s.reset_stale_digesting(Utc::now() - chrono::Duration::minutes(1)).await.expect("young"), 0);
    assert_eq!(s.reset_stale_digesting(Utc::now() + chrono::Duration::minutes(1)).await.expect("stale"), 1);
    assert_eq!(s.digest_state("slack").await.expect("state").on, None, "the day it claimed is open again");
    assert_eq!(s.digest_waiting(ChannelKind::Slack).await.expect("waiting"), 1);
    // Renewing a pass's claims moves only its own.
    s.claim_held_by(ChannelKind::Slack, "nod:b3", &["digest"], None, "live").await.expect("claim");
    let before = s.notification("a2", ChannelKind::Slack).await.expect("row").expect("there").claimed_at;
    s.age_claims(10).await.expect("aged");
    s.touch_held("someone else").await.expect("not theirs");
    let aged = s.notification("a2", ChannelKind::Slack).await.expect("row").expect("there").claimed_at;
    assert!(aged < before);
    s.touch_held("live").await.expect("touched");
    assert!(s.notification("a2", ChannelKind::Slack).await.expect("row").expect("there").claimed_at > aged);
}

#[tokio::test]
async fn a_row_made_by_a_claim_is_not_given_back_to_a_state_it_never_had_and_a_settled_row_keeps_no_was() {
    use hangar_core::alerts::ChannelKind;
    let s = Store::in_memory().expect("store");
    s.open_slot(delivery("fresh", "a1", "offering"), "me", false).await.expect("fresh");
    assert!(!s.give_back("fresh", "me", "offering").await.expect("nothing to give back to"));
    assert_eq!(s.notification("a1", ChannelKind::Slack).await.expect("row").map(|n| n.delivery.state).as_deref(), Some("offering"));
    // A claim that took a held row gives it back; a settled row forgets where it was.
    s.open_slot(delivery("held", "a2", "quiet"), "me", false).await.expect("held");
    assert!(s.take("held", &["quiet"], "pending", "me", None).await.expect("taken"));
    assert!(s.settle("held", "me", "sent", 1, 200).await.expect("settled"));
    assert_eq!(s.notification("a2", ChannelKind::Slack).await.expect("row").expect("there").was, None);
    s.open_slot(delivery("up", "a3", "digest"), "me", false).await.expect("held");
    assert!(s.take("up", &["digest"], "offering", "me", None).await.expect("taken"));
    assert!(s.step("up", "me", "offering", "dropped", true).await.expect("released"));
    assert_eq!(s.notification("a3", ChannelKind::Slack).await.expect("row").expect("there").was, None);
    // A step that goes on holding refreshes the lease.
    s.open_slot(delivery("go", "a4", "offering"), "me", false).await.expect("claim");
    s.age_claims(30).await.expect("aged");
    let old = s.notification("a4", ChannelKind::Slack).await.expect("row").expect("there").claimed_at;
    assert!(s.step("go", "me", "offering", "pending", false).await.expect("moved on"));
    assert!(s.notification("a4", ChannelKind::Slack).await.expect("row").expect("there").claimed_at > old);
}

#[tokio::test]
async fn unposted_offers_are_closed_past_the_lease_and_a_second_row_for_a_slot_has_none_and_waiting_rows_survive_a_prune() {
    use hangar_core::alerts::{ChannelKind, Kind};
    use hangar_core::remote::Verb;
    let s = Store::in_memory().expect("store");
    let mut young = offer("young", "d1", ChannelKind::Telegram, 24);
    young.message_ref = String::new();
    let mut old = offer("old", "d2", ChannelKind::Telegram, 24);
    old.message_ref = String::new();
    old.created_at = Utc::now() - chrono::Duration::minutes(30);
    s.add_offer(young, vec![("ty".into(), Verb::Approve)]).await.expect("young");
    s.add_offer(old, vec![("to".into(), Verb::Approve)]).await.expect("old");
    let closed = s.close_unposted_offers(Utc::now() - chrono::Duration::minutes(15)).await.expect("closed");
    assert_eq!(closed.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["old"]);
    assert_eq!(s.use_token("to", Utc::now()).await.expect("dead"), hangar_store::TokenUse::Used);
    // A second row for one alert and channel is written with no slot: it is no claim.
    s.add_delivery(delivery("r1", "a", "sent")).await.expect("first");
    s.add_delivery(delivery("r2", "a", "sent")).await.expect("second");
    assert_eq!(s.notification("a", ChannelKind::Slack).await.expect("row").map(|n| n.delivery.id).as_deref(), Some("r1"));
    // The prune that comes with saving an alert leaves a row that is being offered.
    let mut w = delivery("w", "waiting", "offering");
    w.at = Utc::now() - chrono::Duration::days(200);
    s.open_slot(w, "me", false).await.expect("offering");
    let mut gone = delivery("g", "finished", "sent");
    gone.at = Utc::now() - chrono::Duration::days(200);
    s.add_delivery(gone).await.expect("old and settled");
    s.save_alert(hangar_store::AlertRow {
        id: "new".into(),
        at: Utc::now(),
        kind: Kind::Held,
        automation: None,
        link: None,
        text: "t".into(),
        sent_to: vec![],
        rules: hangar_core::alerts::Rules::normal(),
        count: None,
    })
    .await
    .expect("saved");
    assert!(s.notification("waiting", ChannelKind::Slack).await.expect("row").is_some(), "a claim is not pruned with the old rows");
    assert!(s.notification("finished", ChannelKind::Slack).await.expect("row").is_none(), "a settled old one is");
}

#[tokio::test]
async fn the_recap_and_away_messages_a_dead_sender_left_are_due_again_past_the_lease() {
    let s = Store::in_memory().expect("store");
    let now = Utc::now();
    assert!(s.claim_recap("2026-W50", "macos", now - chrono::Duration::minutes(40), now, 3).await.expect("claimed"));
    assert_eq!(s.reset_stale_recaps(now - chrono::Duration::minutes(50)).await.expect("young"), 0);
    assert_eq!(s.reset_stale_recaps(now - chrono::Duration::minutes(15)).await.expect("stale"), 1);
    assert_eq!(s.recap_state("2026-W50", "macos").await.expect("state").as_deref(), Some("retry"));
    assert_eq!(s.reset_stale_away_back(now).await.expect("nothing claimed"), 0);
}

#[tokio::test]
async fn a_start_takes_every_claim_but_this_engines_and_an_engine_id_is_not_taken_for_the_start_of_another() {
    use hangar_core::alerts::ChannelKind;
    let s = Store::in_memory().expect("store");
    s.open_slot(delivery("old", "a1", "pending"), "before-68", false).await.expect("migrated");
    s.open_slot(delivery("foreign", "a2", "pending"), "other:abc", false).await.expect("another engine's");
    s.add_delivery(delivery("none", "a3", "pending")).await.expect("no holder at all");
    s.open_slot(delivery("mine", "a4", "pending"), "e1:live", false).await.expect("this engine's");
    s.open_slot(delivery("sibling", "a5", "pending"), "e10:other", false).await.expect("an engine whose id starts like this one's");
    let later = Utc::now() + chrono::Duration::hours(1);
    let got = s.take_stale(&["pending"], later, "e1:new", Some("e1:")).await.expect("start");
    let mut ids: Vec<&str> = got.iter().map(|n| n.delivery.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["foreign", "none", "old", "sibling"], "everything but the claim this engine is making");
    assert_eq!(
        s.notification("a4", ChannelKind::Slack).await.expect("row").and_then(|n| n.holder).as_deref(),
        Some("e1:live"),
        "untouched"
    );
}

#[tokio::test]
async fn a_cap_below_the_floor_hands_out_the_whole_cap_until_it_is_spent() {
    use hangar_store::{Cap, Reservation, SpendRow};
    let s = Store::in_memory().expect("store");
    let row = |id: &str| SpendRow {
        id: id.into(),
        at: Utc::now(),
        period: "2026-12".into(),
        kind: "run".into(),
        automation_id: None,
        run_id: None,
        tool: Some("claude".into()),
        status: "pending".into(),
        reserved: 0.0,
        cost_usd: None,
        tokens: None,
    };
    let small = vec![Cap { automation_id: None, monthly_usd: 0.2 }];
    // A fresh month under a $0.20 cap is not spent: the share is the whole cap.
    assert_eq!(s.reserve_share(row("a"), small.clone(), None, 1).await.expect("a"), Reservation::Held(0.2));
    // While it is held, a second call waits instead of being refused.
    assert!(matches!(s.reserve_share(row("b"), small.clone(), None, 1).await.expect("b"), Reservation::Full { .. }));
    // It settles at $0.05: less than the cap is left, so the month counts as spent.
    s.settle_spend("a", Some(0.05), None).await.expect("settle");
    assert!(matches!(s.reserve_share(row("c"), small.clone(), None, 1).await.expect("c"), Reservation::Spent(_, _)));
    // A call with a cap of its own that fits what is left is still handed it.
    assert_eq!(s.reserve_share(row("d"), small, Some(0.1), 1).await.expect("d"), Reservation::Held(0.1));
}

fn files_hold(path: &std::path::Path, marker: &str) -> bool {
    ["", "-wal"].iter().any(|suffix| {
        let bytes = std::fs::read(format!("{}{suffix}", path.display())).unwrap_or_default();
        bytes.windows(marker.len()).any(|w| w == marker.as_bytes())
    })
}

/// #88 A08-F007: a forgotten conversation, a pruned one, a rolled-back change and a dropped journal row leave
/// no owner text in the database file or its log.
#[tokio::test]
async fn deleted_conversations_changes_and_fix_journals_leave_no_text_behind() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("hangar.db");
    let s = Store::open(&path).expect("open");
    let now = Utc::now();

    s.create_conversation("c1", now, r#"{"transcript":"zq-conversation-one-7731"}"#).await.expect("create");
    assert!(files_hold(&path, "zq-conversation-one-7731"), "sanity: stored");
    assert!(s.delete_conversation("c1").await.expect("delete"));
    assert!(!files_hold(&path, "zq-conversation-one-7731"), "delete_conversation");

    s.create_conversation("c2", now - Duration::days(30), r#"{"transcript":"zq-conversation-two-7732"}"#).await.expect("create");
    assert!(files_hold(&path, "zq-conversation-two-7732"), "sanity: stored");
    assert_eq!(s.prune_conversations(now).await.expect("prune"), 1);
    assert!(!files_hold(&path, "zq-conversation-two-7732"), "prune_conversations");

    let change = |id: &str, text: &str| ChangeRecord {
        id: id.into(),
        automation_id: "a".into(),
        applied_at: now,
        reverted_at: None,
        state: "applying".into(),
        sentence: "s".into(),
        files: vec![ChangeFile { file: "automations/a/automation.yaml".into(), before: Some(text.into()), after: "x".into() }],
        included: 1,
        total: 1,
        widening_offered: 0,
        widening_ticked: 0,
        checked: "untried".into(),
        cost_usd: None,
    };
    s.add_change(change("ch1", "zq-before-text-7733")).await.expect("add");
    assert!(files_hold(&path, "zq-before-text-7733"), "sanity: stored");
    assert!(s.roll_back_change("ch1", None).await.expect("roll back"));
    assert!(!files_hold(&path, "zq-before-text-7733"), "roll_back_change");
    s.add_change(change("ch2", "zq-before-text-7734")).await.expect("add");
    assert!(s.roll_back_change_audits("ch2", vec![]).await.expect("roll back"));
    assert!(!files_hold(&path, "zq-before-text-7734"), "roll_back_change_audits");

    let fix = BatchFix {
        id: "f1".into(),
        batch: "b".into(),
        seq: 1,
        kind: "definition".into(),
        subject: "a".into(),
        file: Some("automations/a/automation.yaml".into()),
        words: "w".into(),
        suggestions: vec![],
        patch: Some(hangar_core::fixall::Patch { start: 0, removed: vec!["zq-patch-line-7735".into()], added: vec!["n".into()] }),
        before_hash: None,
        after_hash: None,
        state: "pending".into(),
        why: None,
        applied_at: now,
        reverted_at: None,
    };
    s.add_batch_fix(fix).await.expect("add");
    assert!(files_hold(&path, "zq-patch-line-7735"), "sanity: stored");
    assert!(s.drop_pending_batch_fix("f1").await.expect("drop"));
    assert!(!files_hold(&path, "zq-patch-line-7735"), "drop_pending_batch_fix");
}

/// #88 A08-F002: every store transaction that reads then writes begins immediate; a plain `.transaction()` is deferred.
#[test]
fn no_store_transaction_begins_deferred() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in std::fs::read_dir(src).expect("src") {
        let path = entry.expect("entry").path();
        let text = std::fs::read_to_string(&path).expect("read");
        let code = text.split("#[cfg(test)]").next().unwrap_or("");
        assert!(!code.contains(".transaction()"), "{} begins a deferred transaction: use TransactionBehavior::Immediate", path.display());
        assert!(
            !code.contains(".unchecked_transaction()"),
            "{} begins a deferred transaction: use TransactionBehavior::Immediate",
            path.display()
        );
    }
}

fn tripwire_item(run: &str, automation: &str, case: Option<&str>, priority: Priority) -> ActionItem {
    let mut i = item("Check the run", priority, ItemStatus::Open);
    i.run_id = Some(run.into());
    i.automation_id = Some(automation.into());
    i.case_id = case.map(str::to_string);
    i.tags = vec!["tripwire".into()];
    i
}

/// #88 T07-F004: the hold, the case flag and the item are one write; lifting the hold reads what is stored when it writes.
#[tokio::test]
async fn a_hold_and_its_item_are_written_together_and_lifted_by_what_is_stored_then() {
    let s = Store::in_memory().expect("store");
    let now = Utc::now();
    let c = Case {
        id: "c1".into(),
        automation_id: "vote".into(),
        key: "k".into(),
        title: "t".into(),
        url: None,
        status: CaseStatus::Active,
        created_at: now,
        updated_at: now,
        closed: None,
        deadline: None,
        flag: None,
    };
    s.save_case(c).await.expect("case");
    for id in ["ra", "rb", "rc", "rd"] {
        let mut r = run("vote", RunStatus::Succeeded);
        r.id = id.into();
        s.save_run(r).await.expect("run");
    }
    assert_eq!(s.lift_hold("vote", "ra", "tripwire").await.expect("lift"), None, "nothing held");

    let a = tripwire_item("ra", "vote", Some("c1"), Priority::Required);
    assert_eq!(s.record_signs(Some(("vote", "ra")), Some(("c1", "flagged")), vec![a.clone()]).await.expect("a"), Some("ra".into()));
    let b = tripwire_item("rb", "vote", Some("c1"), Priority::Required);
    let held = s.record_signs(Some(("vote", "rb")), Some(("c1", "flagged")), vec![b.clone()]).await.expect("b");
    assert_eq!(held.as_deref(), Some("ra"), "held for the first run, and b's item is there with it");
    assert_eq!(s.get_case("c1").await.expect("case").flag.as_deref(), Some("flagged"));
    // Nothing to write: not held, no flag, no items.
    assert_eq!(s.record_signs(None, None, vec![]).await.expect("none"), None);

    // a is looked at: its item is done, the hold passes to b, whose item was written with its hold.
    s.modify_item(&a.id, |i| {
        i.status = ItemStatus::Done;
        Ok(())
    })
    .await
    .expect("closes")
    .expect("done");
    assert!(!s.clear_case_flag_unless_waiting("c1", "tripwire").await.expect("clear"), "b's item still waits on the case");
    assert_eq!(s.lift_hold("vote", "ra", "tripwire").await.expect("lift"), Some(Some("rb".into())));
    assert_eq!(s.trigger_state("vote").await.expect("state").tripped_by.as_deref(), Some("rb"));
    // An item of another tag, a resolved one and a recommended one hand the hold to no one.
    s.modify_item(&b.id, |i| {
        i.status = ItemStatus::Dropped;
        Ok(())
    })
    .await
    .expect("closes")
    .expect("dropped");
    let mut other_tag = tripwire_item("rc", "vote", None, Priority::Required);
    other_tag.tags = vec!["pr".into()];
    s.save_items(vec![other_tag, tripwire_item("rd", "vote", None, Priority::Recommended)]).await.expect("items");
    assert!(s.clear_case_flag_unless_waiting("c1", "tripwire").await.expect("clear"));
    assert_eq!(s.get_case("c1").await.expect("case").flag, None);
    assert_eq!(s.lift_hold("vote", "rb", "tripwire").await.expect("lift"), Some(None));
    assert_eq!(s.trigger_state("vote").await.expect("state").tripped_by, None);
}

/// #88 mcr-7: an item raised once for the machine is the database's once: the second insert does nothing, whoever makes
/// it, and a resolved one gives its key up so the next occurrence is new.
#[tokio::test]
async fn an_item_raised_once_is_inserted_once_until_it_is_resolved() {
    let s = Store::in_memory().expect("store");
    let (one, two) =
        (item("Could not check", Priority::Required, ItemStatus::Open), item("Could not check", Priority::Required, ItemStatus::Open));
    let (a, b) = tokio::join!(s.save_item_once(one.clone(), "blind"), s.save_item_once(two.clone(), "blind"));
    let (a, b) = (a.expect("a"), b.expect("b"));
    assert_eq!([a, b].iter().filter(|made| **made).count(), 1, "exactly one took the row");
    // Either may win the race; the one that did is the one whose id is now taken.
    let first = if a { one } else { two };
    assert_eq!(s.list_items(ItemFilter::default()).await.expect("list").len(), 1);
    // A different key is a different item; the same id is never taken twice.
    assert!(s.save_item_once(item("Other", Priority::Required, ItemStatus::Open), "other").await.expect("other"));
    assert!(!s.save_item_once(first.clone(), "elsewhere").await.expect("same id"));
    // Resolving gives the key up (and a reopened one holds none, so it never collides).
    let held = s.list_items(ItemFilter::default()).await.expect("list").into_iter().find(|i| i.title == "Could not check").expect("held");
    s.modify_item(&held.id, |i| {
        i.status = ItemStatus::Done;
        i.resolved_at = Some(Utc::now());
        Ok(())
    })
    .await
    .expect("modify")
    .expect("done");
    assert!(s.save_item_once(item("Could not check", Priority::Required, ItemStatus::Open), "blind").await.expect("new one"));
    s.modify_item(&held.id, |i| {
        i.status = ItemStatus::Open;
        i.resolved_at = None;
        Ok(())
    })
    .await
    .expect("modify")
    .expect("reopened beside the new one");
    assert!(!s.save_item_once(item("Could not check", Priority::Required, ItemStatus::Open), "blind").await.expect("taken"));
}

#[tokio::test]
async fn the_recipients_of_sent_drafts_are_read_as_distinct_rows() {
    let s = Store::in_memory().expect("store");
    let r = run("vote", RunStatus::Succeeded);
    s.save_run(r.clone()).await.expect("run");
    let draft = |id: &str, status: DraftStatus, target: &str| Draft {
        id: id.into(),
        run_id: r.id.clone(),
        automation_id: "vote".into(),
        action: "reply".into(),
        target: Some(target.into()),
        subject: None,
        body: "a long body that is never read for this".into(),
        rationale: None,
        policy: Policy::Approve,
        status,
        outcome: None,
        created_at: Utc::now(),
        decided_at: None,
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: false,
        page: None,
    };
    for i in 0..5 {
        s.save_draft(draft(&format!("a{i}"), DraftStatus::Sent, "ann@example.org")).await.expect("save");
    }
    s.save_draft(draft("b", DraftStatus::Sent, "bob@example.org")).await.expect("save");
    s.save_draft(draft("c", DraftStatus::Pending, "carol@example.org")).await.expect("save");
    let mut got: Vec<_> = s.sent_reach().await.expect("reach").into_iter().map(|r| (r.automation_id, r.action, r.target)).collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("vote".to_string(), "reply".to_string(), Some("ann@example.org".to_string())),
            ("vote".to_string(), "reply".to_string(), Some("bob@example.org".to_string()))
        ],
        "five drafts to one person are one row; a draft not sent is not read"
    );
}

/// An offer closed as `inbox` for want of better (it finished posting after the decision landed, before it was recorded)
/// never hides the channel the decision was made in, whichever row was written first.
#[tokio::test]
async fn a_decision_s_channel_wins_over_an_offer_closed_for_want_of_better() {
    use hangar_core::alerts::ChannelKind;
    use hangar_core::remote::Via;
    let s = Store::in_memory().expect("store");
    for (draft, guess_first) in [("d6", true), ("d7", false)] {
        let (tg, desk) = (format!("{draft}-tg"), format!("{draft}-desk"));
        let close = |o: &str, via: Via| {
            let (s, o, draft) = (&s, o.to_string(), draft.to_string());
            async move {
                s.add_offer(offer(&o, &draft, ChannelKind::Telegram, 24), vec![]).await.expect("offer");
                s.close_offers(&draft, via).await.expect("closes");
            }
        };
        if guess_first {
            close(&tg, Via::Inbox).await;
            close(&desk, Via::Desktop).await;
        } else {
            close(&desk, Via::Desktop).await;
            close(&tg, Via::Inbox).await;
        }
        assert_eq!(s.decided_via(draft).await.expect("via"), Some(Via::Desktop), "{draft}");
    }
}

/// #89: a pack that came with an imported automation is held until the owner's Reindex; the hold is taken once and
/// released once, and the row count says who did it.
#[tokio::test]
async fn a_knowledge_hold_is_taken_once_and_released_once() {
    let s = Store::in_memory().expect("store");
    assert!(!s.knowledge_held("docs").await.expect("held"));
    assert!(s.hold_knowledge("docs", Utc::now()).await.expect("hold"));
    assert!(!s.hold_knowledge("docs", Utc::now()).await.expect("again"), "the second call finds it taken");
    assert!(s.hold_knowledge("notes", Utc::now()).await.expect("hold"));
    assert!(s.knowledge_held("docs").await.expect("held"));
    assert_eq!(s.held_knowledge().await.expect("list"), ["docs", "notes"]);
    assert!(s.release_knowledge("docs").await.expect("release"), "this call released it");
    assert!(!s.release_knowledge("docs").await.expect("again"), "and only this one");
    assert!(!s.knowledge_held("docs").await.expect("held"));
}

#[tokio::test]
async fn an_id_with_any_record_is_known_and_a_shared_change_is_not_one() {
    let s = Store::in_memory().expect("store");
    assert!(s.known_automation_ids().await.expect("ids").is_empty());
    s.set_trigger_state("paused-one", TriggerState { paused: true, ..Default::default() }).await.expect("state");
    s.save_run(run("ran", RunStatus::Succeeded)).await.expect("run");
    assert_eq!(s.known_automation_ids().await.expect("ids"), ["paused-one", "ran"]);
    assert!(s.automation_has_history("ran").await.expect("history"));
    assert!(!s.automation_has_history("paused-one").await.expect("history"), "a pause alone is not history");
    s.forget_trigger_state("paused-one").await.expect("forget");
    assert_eq!(s.known_automation_ids().await.expect("ids"), ["ran"]);
}

#[tokio::test]
async fn a_trigger_state_is_forgotten_only_while_it_is_the_one_an_import_wrote() {
    let s = Store::in_memory().expect("store");
    let at = Utc::now();
    s.set_trigger_state("a", TriggerState { paused: true, last_fired_at: Some(at), ..Default::default() }).await.expect("state");
    assert!(!s.forget_trigger_state_written_at("a", at + Duration::seconds(5)).await.expect("other"), "another process's row stays");
    assert!(s.trigger_state("a").await.expect("state").paused);
    assert!(s.forget_trigger_state_written_at("a", at).await.expect("own"));
    assert!(!s.trigger_state("a").await.expect("state").paused);
}

#[tokio::test]
async fn an_id_the_tuning_loop_or_the_alerts_remember_is_known() {
    use hangar_core::alerts::Kind;
    use hangar_core::analyse::{Proposal, ProposalStatus, Risk, Signal, SignalKind};
    let s = Store::in_memory().expect("store");
    s.add_signal(Signal {
        id: "s1".into(),
        element: "automation:signalled".into(),
        facet: "guideline.text".into(),
        kind: SignalKind::DraftEdited,
        run_id: None,
        draft_id: None,
        before: None,
        after: None,
        detail: String::new(),
        at: Utc::now(),
        used_by: None,
    })
    .await
    .expect("signal");
    s.save_proposal(Proposal {
        id: "p1".into(),
        element: "automation:proposed".into(),
        facet: "guideline.text".into(),
        file: "x".into(),
        rule: "r".into(),
        rationale: String::new(),
        expected: String::new(),
        evidence: vec![],
        risk: Risk::Low,
        status: ProposalStatus::Pending,
        reason: None,
        created_at: Utc::now(),
        decided_at: None,
        snooze_until: None,
        accepted_at: None,
        applied_by: None,
    })
    .await
    .expect("proposal");
    s.save_alert(hangar_store::AlertRow {
        id: "a1".into(),
        at: Utc::now(),
        kind: Kind::Held,
        automation: Some("alerted".into()),
        link: None,
        text: "t".into(),
        sent_to: vec![],
        rules: hangar_core::alerts::Rules::normal(),
        count: None,
    })
    .await
    .expect("alert");
    assert_eq!(s.known_automation_ids().await.expect("ids"), ["alerted", "proposed", "signalled"]);
}

#[tokio::test]
async fn a_trigger_state_is_claimed_once_and_never_overwritten() {
    let s = Store::in_memory().expect("store");
    let mine = TriggerState { paused: true, last_fired_at: Some(Utc::now()), ..Default::default() };
    assert!(s.claim_trigger_state("one", mine.clone()).await.expect("claims"));
    assert!(!s.claim_trigger_state("one", TriggerState::default()).await.expect("again"), "the second finds it taken");
    assert!(s.trigger_state("one").await.expect("state").paused, "and the first row stands");
}
