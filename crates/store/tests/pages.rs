//! Pages kept in a wiki (#90): what a draft holds, and Hangar's own record of the pages it wrote.

use chrono::{Duration, Utc};
use hangar_core::enums::{DraftStatus, Policy};
use hangar_core::model::Draft;
use hangar_core::page::{Mode, PageBase, PageWrite, PageWritten};
use hangar_store::{PageWriteRow, Store};

fn run(s: &Store) -> impl std::future::Future<Output = ()> + '_ {
    let now = Utc::now();
    let r = hangar_core::model::Run {
        id: "r".into(),
        automation_id: "a".into(),
        case_id: None,
        trigger: hangar_core::enums::TriggerKind::Manual,
        title: "T".into(),
        status: hangar_core::enums::RunStatus::Succeeded,
        closure: hangar_core::enums::Closure::Closed,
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
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
        created_at: now,
        started_at: Some(now),
        finished_at: Some(now),
    };
    async move { s.save_run(r).await.expect("run") }
}

fn draft(id: &str, status: DraftStatus, page: Option<PageWrite>) -> Draft {
    Draft {
        id: id.into(),
        run_id: "r".into(),
        automation_id: "a".into(),
        action: "notes".into(),
        target: Some("p".into()),
        subject: Some("T".into()),
        body: "body".into(),
        rationale: None,
        policy: Policy::Approve,
        status,
        outcome: None,
        created_at: Utc::now() - Duration::days(30),
        decided_at: None,
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: false,
        page,
    }
}

fn write(text: Option<&str>, written_at: Option<chrono::DateTime<Utc>>) -> PageWrite {
    PageWrite {
        mode: Mode::Replace,
        page: "p".into(),
        own: false,
        resolved: None,
        base: Some(PageBase {
            hash: "h".into(),
            read_at: Utc::now(),
            title: "T".into(),
            text: text.map(Into::into),
            raw: text.map(|t| serde_json::json!(t)),
        }),
        unchecked: None,
        written: written_at.map(|at| PageWritten { page_id: "p".into(), url: None, at, after_hash: None, no_undo: None }),
    }
}

fn row(draft_id: &str, page_id: &str, created: bool) -> PageWriteRow {
    PageWriteRow {
        draft_id: draft_id.into(),
        action: "notes".into(),
        provider: "notion".into(),
        page_id: page_id.into(),
        created,
        at: Utc::now(),
        after_hash: None,
        undo: None,
        undone_at: None,
    }
}

#[tokio::test]
async fn a_draft_keeps_its_page_and_only_set_page_changes_it() {
    let s = Store::in_memory().expect("store");
    run(&s).await;
    s.save_draft(draft("d", DraftStatus::Pending, Some(write(Some("old"), None)))).await.expect("saved");
    let got = s.get_draft("d").await.expect("draft").page.expect("page");
    assert_eq!((got.mode, got.base.expect("base").text.as_deref()), (Mode::Replace, Some("old")));
    // A later save of the draft (a decision) never touches what Hangar read.
    let mut later = draft("d", DraftStatus::Pending, None);
    later.body = "edited".into();
    s.save_draft(later).await.expect("saved again");
    assert!(s.get_draft("d").await.expect("draft").page.is_some());
    s.set_page("d", &write(Some("new"), None)).await.expect("set");
    assert_eq!(s.get_draft("d").await.expect("draft").page.and_then(|p| p.base).and_then(|b| b.text).as_deref(), Some("new"));
}

#[tokio::test]
async fn a_created_page_is_recorded_once_per_action_and_stops_being_its_own_once_taken_back() {
    let s = Store::in_memory().expect("store");
    assert!(s.record_page_write(row("d1", "P", true)).await.expect("recorded"));
    assert!(!s.record_page_write(row("d1", "P", true)).await.expect("again"), "one row per draft");
    assert!(!s.record_page_write(row("d2", "P", true)).await.expect("another draft"), "a created page once per action");
    assert!(s.record_page_write(row("d3", "P", false)).await.expect("a change to it"), "a change is a row of its own");
    assert!(s.is_own_page("notes", "notion", "P").await.expect("own"));
    assert!(!s.is_own_page("other", "notion", "P").await.expect("own") && !s.is_own_page("notes", "confluence", "P").await.expect("own"));
    assert!(!s.is_own_page("notes", "notion", "Q").await.expect("own"));
    assert_eq!(s.own_pages("notes", "notion").await.expect("pages").len(), 1, "a change does not make a page its own");
    assert_eq!(s.page_write("d1").await.expect("row").map(|r| r.page_id), Some("P".into()));
    assert!(s.page_write("none").await.expect("row").is_none());
    s.set_after_hash("d1", "hash").await.expect("hash");
    assert_eq!(s.page_write("d1").await.expect("row").and_then(|r| r.after_hash).as_deref(), Some("hash"));
    // Undo: claimed once, released only when nothing was touched, done for good.
    assert!(s.claim_page_undo("d1").await.expect("claim"));
    assert!(!s.claim_page_undo("d1").await.expect("claim"), "claimed once");
    assert!(s.finish_page_undo("d1", false).await.expect("release"));
    assert!(s.claim_page_undo("d1").await.expect("claim again"));
    assert!(s.finish_page_undo("d1", true).await.expect("done"));
    assert!(!s.finish_page_undo("d1", true).await.expect("twice"));
    assert!(!s.claim_page_undo("d1").await.expect("claim"), "done is done");
    assert!(!s.is_own_page("notes", "notion", "P").await.expect("own"), "taken back");
    assert!(s.page_write("d1").await.expect("row").is_some_and(|r| r.undo.as_deref() == Some("done") && r.undone_at.is_some()));
    assert!(!s.record_page_write(row("d4", "P", true)).await.expect("again"), "a page id is never created twice, taken back or not");
}

#[tokio::test]
async fn the_page_text_kept_for_a_diff_goes_when_the_draft_is_old_and_decided() {
    let s = Store::in_memory().expect("store");
    run(&s).await;
    let old = Utc::now() - Duration::days(10);
    s.save_draft(draft("pending", DraftStatus::Pending, Some(write(Some("a"), None)))).await.expect("saved");
    s.save_draft(draft("sent", DraftStatus::Sent, Some(write(Some("b"), Some(old))))).await.expect("saved");
    s.save_draft(draft("recent", DraftStatus::Sent, Some(write(Some("c"), Some(Utc::now()))))).await.expect("saved");
    s.save_draft(draft("rejected", DraftStatus::Rejected, Some(write(Some("d"), None)))).await.expect("saved");
    s.save_draft(draft("plain", DraftStatus::Sent, None)).await.expect("saved");
    let n = s.purge_page_texts(Utc::now() - Duration::days(7)).await.expect("purged");
    assert_eq!(n, 2, "the old sent one and the old rejected one");
    let text = |id: &str| {
        let s = s.clone();
        let id = id.to_string();
        async move { s.get_draft(&id).await.expect("draft").page.and_then(|p| p.base).map(|b| (b.text, b.raw)) }
    };
    assert!(matches!(text("pending").await, Some((Some(_), Some(_)))), "waiting for a decision: kept");
    assert!(matches!(text("recent").await, Some((Some(_), Some(_)))), "Undo is still offered: kept");
    assert_eq!(text("sent").await, Some((None, None)));
    assert_eq!(text("rejected").await, Some((None, None)));
    assert_eq!(s.get_draft("sent").await.expect("draft").page.expect("page").base.expect("base").hash, "h", "the hash stays");
    assert_eq!(s.purge_page_texts(Utc::now() - Duration::days(7)).await.expect("again"), 0);
    // What a read-back differed by is page text too: it goes with the rest, from the same drafts.
    let mut old_sent = draft("old-changed", DraftStatus::Sent, Some(write(None, Some(old))));
    old_sent.changed = vec![hangar_core::model::TextChange { approved: "a".into(), sent: "b".into() }];
    let mut recent = draft("new-changed", DraftStatus::Sent, Some(write(None, Some(Utc::now()))));
    recent.changed = old_sent.changed.clone();
    s.save_draft(old_sent).await.expect("saved");
    s.save_draft(recent).await.expect("saved");
    s.purge_page_texts(Utc::now() - Duration::days(7)).await.expect("purged");
    assert!(s.get_draft("old-changed").await.expect("draft").changed.is_empty());
    assert_eq!(s.get_draft("new-changed").await.expect("draft").changed.len(), 1, "Undo's time is not over");
}
