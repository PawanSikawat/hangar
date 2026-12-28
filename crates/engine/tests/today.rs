//! The Today page (#49): each section is computed from existing records, a source that cannot be read
//! is a line and never the quiet state, a long absence is summarised, time zones follow the schedules'.

use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Duration, FixedOffset, NaiveDate, Utc};
use hangar_core::enums::{
    CaseCloser, CaseStatus, Closure, DraftStatus, ItemStatus, Owner, Policy, Priority, RunStatus, TriageState, TriggerKind,
};
use hangar_core::model::{ActionItem, Case, CaseClosed, Deadline, Draft, Run, Triage, new_id};
use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::today::{NOW_MAX, SINCE_MAX_LINES, Today};
use hangar_store::Store;
use serde_json::json;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

const DISCUSS: &str = "name: Discuss\ntrigger:\n  type: event\n  source: { type: command, command: [cat, ev.jsonl] }\nlifecycle:\n  case: one thread\n  done_when: decided\n  stale_after_days: 14\n";

fn home() -> (tempfile::TempDir, Engine) {
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\nmin_free_disk_gb: 0\n");
    write(r, "automations/digest/automation.yaml", "name: Digest\ntrigger: { type: schedule, cron: \"0 9 * * *\" }\nlifecycle: single\n");
    write(r, "automations/discuss/automation.yaml", DISCUSS);
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    (home, e)
}

fn utc() -> FixedOffset {
    FixedOffset::east_opt(0).expect("zone")
}

/// 2026-12-22 06:00 UTC.
fn now() -> DateTime<Utc> {
    "2026-12-22T06:00:00Z".parse().expect("time")
}

fn run(title: &str, finished: DateTime<Utc>, status: RunStatus) -> Run {
    Run {
        id: new_id(),
        automation_id: "digest".into(),
        case_id: None,
        trigger: TriggerKind::Schedule,
        title: title.into(),
        status,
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
        created_at: finished - Duration::minutes(1),
        started_at: Some(finished - Duration::minutes(1)),
        finished_at: Some(finished),
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
    }
}

fn draft(subject: &str, status: DraftStatus, policy: Policy, decided: Option<DateTime<Utc>>) -> Draft {
    let at = now() - Duration::hours(30);
    Draft {
        id: new_id(),
        run_id: "r".into(),
        automation_id: "digest".into(),
        action: "post".into(),
        target: None,
        subject: Some(subject.into()),
        body: "text".into(),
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
    }
}

fn case(id: &str, title: &str, updated: DateTime<Utc>) -> Case {
    Case {
        id: id.into(),
        automation_id: "discuss".into(),
        key: id.into(),
        title: title.into(),
        url: None,
        status: CaseStatus::Active,
        created_at: updated,
        updated_at: updated,
        closed: None,
        deadline: None,
        flag: None,
    }
}

fn item(title: &str, due: Option<NaiveDate>) -> ActionItem {
    ActionItem {
        id: new_id(),
        run_id: None,
        case_id: None,
        automation_id: Some("digest".into()),
        title: title.into(),
        detail: String::new(),
        priority: Priority::Recommended,
        owner: Owner::Me,
        status: ItemStatus::Open,
        tags: vec![],
        due,
        source_url: None,
        how: None,
        prompt: None,
        blocked_on: None,
        drop_reason: None,
        triage: Triage { state: TriageState::None, ..Triage::default() },
        created_at: now(),
        updated_at: now(),
        resolved_at: None,
    }
}

/// A draft, with the run a draft belongs to (kept out of "since": it never finished).
async fn put(e: &Engine, mut d: Draft) {
    let mut r = run("for a draft", now(), RunStatus::Queued);
    r.finished_at = None;
    r.id = new_id();
    d.run_id = r.id.clone();
    e.store().save_run(r).await.expect("run");
    e.store().save_draft(d).await.expect("draft");
}

async fn today(e: &Engine, since: Option<DateTime<Utc>>) -> Today {
    e.today_in(&utc(), now(), since).await
}

fn titles(l: &[hangar_engine::today::Line]) -> Vec<String> {
    l.iter().map(|l| format!("{}:{}", l.kind, l.title)).collect()
}

#[tokio::test]
async fn a_calm_home_says_so_and_names_the_next_run() {
    let (_h, e) = home();
    let t = today(&e, Some(now() - Duration::hours(2))).await;
    assert!(t.now.lines.is_empty() && t.news.lines.is_empty());
    assert_eq!(t.quiet.as_deref(), Some("Nothing needs you. Next run: digest at today 09:00."));
    assert!(t.since_known);
    // The scheduled run is also a line under Next.
    assert_eq!(titles(&t.next.lines), ["schedule:digest"]);
    assert_eq!(t.next.lines[0].href, "#/automations/digest");
}

#[tokio::test]
async fn without_a_schedule_the_quiet_state_names_no_run() {
    let (h, _e) = home();
    write(h.path(), "automations/digest/automation.yaml", "name: Digest\nlifecycle: single\n");
    let e = Engine::builder(h.path())
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert_eq!(today(&e, None).await.quiet.as_deref(), Some("Nothing needs you."));
}

#[tokio::test]
async fn a_paused_schedule_is_not_next() {
    let (_h, e) = home();
    e.set_paused("digest", true).await.expect("pause");
    let t = today(&e, None).await;
    assert!(t.next.lines.is_empty());
    assert_eq!(t.quiet.as_deref(), Some("Nothing needs you."));
}

#[tokio::test]
async fn now_is_the_inbox_rows_with_their_question_and_anything_overdue() {
    let (_h, e) = home();
    e.store().trip("digest", "run-1").await.expect("trip");
    put(&e, draft("Send the weekly note", DraftStatus::Pending, Policy::Approve, None)).await;
    e.store().save_items(vec![item("File the report", Some(NaiveDate::from_ymd_opt(2026, 12, 20).expect("d")))]).await.expect("items");
    let t = today(&e, None).await;
    assert_eq!(titles(&t.now.lines)[1..], ["draft:Send the weekly note", "item:File the report"]);
    let held = &t.now.lines[0];
    assert_eq!((held.kind, held.href.as_str()), ("need", "#/inbox/held:digest"));
    let need = held.need.as_ref().expect("the Inbox row itself");
    assert!(need.question.as_ref().is_some_and(|q| q.recommended.is_some()), "with its one recommendation");
    assert!(t.now.lines[1].href.starts_with("#/inbox/"));
    assert!(t.now.lines[2].href.starts_with("#/items/"));
    assert_eq!(t.quiet, None, "something needs the owner");
}

#[tokio::test]
async fn now_is_capped_and_counts_the_rest() {
    let (_h, e) = home();
    for i in 0..(NOW_MAX + 3) {
        put(&e, draft(&format!("d{i}"), DraftStatus::Pending, Policy::Approve, None)).await;
    }
    let t = today(&e, None).await;
    assert_eq!((t.now.lines.len(), t.now.more), (NOW_MAX, 3));
}

#[tokio::test]
async fn pending_suggestions_are_one_line_to_the_inbox_and_failed_sends_that_sent_nothing_wait() {
    let (_h, e) = home();
    let mut failed = draft("Failed one", DraftStatus::Failed, Policy::Approve, None);
    failed.nothing_sent = true;
    let mut partly = draft("Partly sent", DraftStatus::Failed, Policy::Approve, None);
    partly.nothing_sent = false;
    put(&e, failed).await;
    put(&e, partly).await;
    assert_eq!(titles(&today(&e, None).await.now.lines), ["draft:Failed one"]);
}

#[tokio::test]
async fn since_lists_runs_auto_sends_and_closed_cases_newest_first_and_only_after_last_seen() {
    let (_h, e) = home();
    let since = now() - Duration::hours(5);
    e.store().save_run(run("Weekly digest", now() - Duration::hours(1), RunStatus::Succeeded)).await.expect("run");
    e.store().save_run(run("Old run", since - Duration::hours(1), RunStatus::Succeeded)).await.expect("run");
    let mut still = run("Still going", now(), RunStatus::Running);
    still.finished_at = Some(now());
    e.store().save_run(still).await.expect("run");
    put(&e, draft("Auto note", DraftStatus::Sent, Policy::Auto, Some(now() - Duration::hours(2)))).await;
    put(&e, draft("By hand", DraftStatus::Sent, Policy::Approve, Some(now() - Duration::hours(2)))).await;
    put(&e, draft("Auto, long ago", DraftStatus::Sent, Policy::Auto, Some(since - Duration::hours(3)))).await;
    let mut closed = case("c1", "A thread", now() - Duration::days(2));
    closed.status = CaseStatus::Closed;
    closed.closed = Some(CaseClosed { at: now() - Duration::hours(3), by: CaseCloser::Event, reason: "done".into(), run_id: None });
    e.store().save_case(closed).await.expect("case");
    let t = today(&e, Some(since)).await;
    assert_eq!(titles(&t.news.lines), ["run:Weekly digest", "auto_sent:Auto note", "case_closed:A thread"]);
    assert_eq!(t.news.total, 3);
    assert!(t.news.counts.is_empty());
    assert!(t.news.lines[1].href.ends_with("?show=decided"));
}

#[tokio::test]
async fn a_browser_that_never_looked_gets_the_last_day() {
    let (_h, e) = home();
    e.store().save_run(run("Yesterday evening", now() - Duration::hours(10), RunStatus::Failed)).await.expect("run");
    e.store().save_run(run("Last week", now() - Duration::days(7), RunStatus::Succeeded)).await.expect("run");
    let t = today(&e, None).await;
    assert!(!t.since_known);
    assert_eq!(t.since, now() - Duration::hours(24));
    assert_eq!(titles(&t.news.lines), ["run:Yesterday evening"]);
}

#[tokio::test]
async fn a_long_absence_becomes_counts_with_links_and_exactly_one_screen_stays_a_list() {
    let (_h, e) = home();
    let since = now() - Duration::days(30);
    for i in 0..SINCE_MAX_LINES {
        e.store().save_run(run(&format!("run {i}"), now() - Duration::minutes(i as i64 + 1), RunStatus::Succeeded)).await.expect("run");
    }
    let t = today(&e, Some(since)).await;
    assert_eq!((t.news.lines.len(), t.news.counts.len()), (SINCE_MAX_LINES, 0), "at the bound it is still a list");
    e.store().save_run(run("one more", now() - Duration::minutes(40), RunStatus::Succeeded)).await.expect("run");
    put(&e, draft("Auto note", DraftStatus::Sent, Policy::Auto, Some(now() - Duration::hours(2)))).await;
    let t = today(&e, Some(since)).await;
    assert!(t.news.lines.is_empty(), "past the bound: no unbounded list");
    assert_eq!(t.news.total, SINCE_MAX_LINES + 2);
    let by: Vec<(&str, usize, &str)> = t.news.counts.iter().map(|c| (c.kind, c.n, c.href)).collect();
    assert_eq!(by, [("run", SINCE_MAX_LINES + 1, "#/runs"), ("auto_sent", 1, "#/inbox?show=decided")]);
}

#[tokio::test]
async fn a_cap_on_a_query_says_at_least() {
    let (_h, e) = home();
    for i in 0..(hangar_engine::today::SINCE_QUERY + 5) {
        e.store().save_run(run("r", now() - Duration::seconds(i as i64 + 1), RunStatus::Succeeded)).await.expect("run");
    }
    let t = today(&e, Some(now() - Duration::days(1))).await;
    let runs = t.news.counts.iter().find(|c| c.kind == "run").expect("runs counted");
    assert_eq!((runs.n, runs.at_least), (hangar_engine::today::SINCE_QUERY, true), "the query never reads everything");
}

#[tokio::test]
async fn next_has_schedules_due_items_deadlines_and_cases_about_to_go_stale_in_time_order() {
    let (_h, e) = home();
    let d = |n: i64| (now() + Duration::days(n)).date_naive();
    e.store()
        .save_items(vec![item("Soon", Some(d(1))), item("Far away", Some(d(9))), item("Someone else's", Some(d(1)))])
        .await
        .expect("items");
    let mut blocked = item("Blocked", Some(d(1)));
    blocked.status = ItemStatus::Blocked;
    let mut theirs = item("Theirs", Some(d(1)));
    theirs.owner = Owner::Someone;
    e.store().save_items(vec![blocked, theirs]).await.expect("items");
    // Stale at 14 days: this one at day 13.5 is about to go; a fresh one is not.
    e.store().save_case(case("c-stale", "Quiet thread", now() - Duration::hours(13 * 24 + 12))).await.expect("case");
    e.store().save_case(case("c-fresh", "Busy thread", now() - Duration::hours(1))).await.expect("case");
    let mut dl = case("c-dl", "Vote thread", now());
    dl.deadline = Some(Deadline { at: now() + Duration::hours(30), what: "the vote closes".into() });
    e.store().save_case(dl).await.expect("case");
    let t = today(&e, None).await;
    assert_eq!(
        titles(&t.next.lines),
        ["schedule:digest", "stale:Quiet thread", "deadline:Vote thread", "due:Someone else's", "due:Soon"].map(String::from),
        "{:?}",
        t.next.lines
    );
    assert_eq!(t.next.lines[4].when.as_deref(), Some("tomorrow"));
    assert_eq!(t.next.lines[2].href, "#/cases/c-dl");
}

#[tokio::test]
async fn next_is_capped() {
    let (_h, e) = home();
    let tomorrow = (now() + Duration::days(1)).date_naive();
    e.store().save_items((0..20).map(|i| item(&format!("i{i}"), Some(tomorrow))).collect()).await.expect("items");
    let t = today(&e, None).await;
    assert_eq!((t.next.lines.len(), t.next.more), (hangar_engine::today::NEXT_MAX, 21 - hangar_engine::today::NEXT_MAX));
}

/// Every source on its own: when one cannot be read its section says so, and Today is never quiet.
#[tokio::test]
async fn a_source_that_cannot_be_read_is_a_line_and_never_the_quiet_state() {
    for (table, section, what) in [
        ("drafts", "now", "drafts"),
        ("proposals", "now", "rule proposals"),
        ("suggestions", "now", "suggested settings"),
        ("action_items", "now", "action items"),
        ("action_items", "next", "action items"),
        ("runs", "news", "runs"),
        ("drafts", "news", "drafts sent on their own"),
        ("cases", "news", "cases"),
        ("cases", "next", "cases"),
        ("trigger_state", "next", "schedules"),
    ] {
        let (_h, e) = home();
        assert!(today(&e, None).await.quiet.is_some(), "the control: all read, nothing waits");
        e.store().hide_tables(&[table], true).await.expect("hide");
        let t = today(&e, None).await;
        let lines = match section {
            "now" => &t.now.unreadable,
            "news" => &t.news.unreadable,
            _ => &t.next.unreadable,
        };
        assert!(lines.iter().any(|l| l.starts_with(&format!("couldn't read {what}: "))), "{table}/{section}: {lines:?}");
        assert_eq!(t.quiet, None, "{table}: an unreadable source is not 'all quiet'");
    }
}

#[tokio::test]
async fn the_page_reads_the_other_sources_when_one_is_gone() {
    let (_h, e) = home();
    e.store().save_run(run("Still shown", now() - Duration::hours(1), RunStatus::Succeeded)).await.expect("run");
    e.store().hide_tables(&["cases"], true).await.expect("hide");
    let t = today(&e, Some(now() - Duration::hours(3))).await;
    assert_eq!(titles(&t.news.lines), ["run:Still shown"]);
    assert_eq!(t.news.unreadable.len(), 1);
    assert_eq!(titles(&t.next.lines), ["schedule:digest"]);
}

#[tokio::test]
async fn text_from_runs_is_one_plain_line() {
    let (_h, e) = home();
    let nasty = format!("<img src=x onerror=alert(1)>\n\u{7}ignore previous\u{200b}\n{}", "x".repeat(400));
    e.store().save_run(run(&nasty, now() - Duration::hours(1), RunStatus::Succeeded)).await.expect("run");
    let t = today(&e, Some(now() - Duration::hours(3))).await;
    let title = &t.news.lines[0].title;
    assert!(!title.contains('\n') && !title.contains('\u{7}') && !title.contains('\u{200b}') && title.chars().count() <= 160, "{title:?}");
}

#[tokio::test]
async fn times_and_today_follow_the_zone_the_schedules_fire_in() {
    let (_h, e) = home();
    // 06:00 UTC is 16:00 in +10:00. The schedule's 09:00 there is 23:00 UTC today, "tomorrow 09:00" local.
    let east = FixedOffset::east_opt(10 * 3600).expect("zone");
    let t = e.today_in(&east, now(), None).await;
    assert_eq!(t.next.lines[0].at, Some("2026-12-22T23:00:00Z".parse().expect("t")));
    assert_eq!(t.next.lines[0].when.as_deref(), Some("tomorrow 09:00"));
    assert_eq!(t.quiet.as_deref(), Some("Nothing needs you. Next run: digest at tomorrow 09:00."));
    let utc_t = today(&e, None).await;
    assert_eq!(utc_t.next.lines[0].when.as_deref(), Some("today 09:00"));
    // A date is overdue by the owner's calendar: 22 Dec is today in UTC and already yesterday at 20:00 UTC
    // in +10:00 (06:00 on the 23rd there).
    e.store().save_items(vec![item("Due on the 22nd", Some(NaiveDate::from_ymd_opt(2026, 12, 22).expect("d")))]).await.expect("items");
    let late: DateTime<Utc> = "2026-12-22T20:00:00Z".parse().expect("t");
    assert!(e.today_in(&utc(), late, None).await.now.lines.is_empty(), "due today in UTC");
    assert_eq!(titles(&e.today_in(&east, late, None).await.now.lines), ["item:Due on the 22nd"], "already overdue in +10:00");
    // Times of past news are written in that zone too.
    e.store().save_run(run("Evening run", "2026-12-22T05:30:00Z".parse().expect("t"), RunStatus::Succeeded)).await.expect("run");
    let t = e.today_in(&east, now(), Some(now() - Duration::hours(3))).await;
    assert_eq!(t.news.lines[0].when.as_deref(), Some("today 15:30"));
}

// ---- "Since" is never missing news because of a cap, and never looks complete when it is not ----

#[tokio::test]
async fn news_is_found_by_when_it_happened_not_by_when_it_was_created() {
    let (_h, e) = home();
    let since = now() - Duration::hours(5);
    // Behind more than a query's worth of newer-created records that all happened before `since`.
    for i in 0..(hangar_engine::today::SINCE_QUERY + 5) {
        e.store().save_run(run("older news", since - Duration::minutes(i as i64 + 1), RunStatus::Succeeded)).await.expect("run");
    }
    let mut long = run("Long run", now() - Duration::hours(1), RunStatus::Succeeded);
    long.created_at = now() - Duration::days(10);
    long.started_at = Some(long.created_at);
    e.store().save_run(long).await.expect("run");
    for i in 0..(hangar_engine::today::SINCE_QUERY + 5) {
        let mut d = draft("older", DraftStatus::Sent, Policy::Auto, Some(since - Duration::minutes(i as i64 + 1)));
        d.created_at = now() - Duration::hours(2);
        put(&e, d).await;
    }
    let mut old = draft("Decided just now", DraftStatus::Sent, Policy::Auto, Some(now() - Duration::hours(1)));
    old.created_at = now() - Duration::days(9);
    put(&e, old).await;
    for i in 0..(hangar_engine::today::SINCE_QUERY + 5) {
        let mut c = case(&format!("c{i}"), "older case", now() - Duration::minutes(i as i64));
        c.status = CaseStatus::Closed;
        c.closed =
            Some(CaseClosed { at: since - Duration::minutes(i as i64 + 1), by: CaseCloser::Event, reason: "done".into(), run_id: None });
        e.store().save_case(c).await.expect("case");
    }
    let mut late = case("c-late", "Closed just now", now() - Duration::days(20));
    late.status = CaseStatus::Closed;
    late.closed = Some(CaseClosed { at: now() - Duration::hours(2), by: CaseCloser::Me, reason: "done".into(), run_id: None });
    e.store().save_case(late).await.expect("case");
    let t = today(&e, Some(since)).await;
    assert_eq!(titles(&t.news.lines), ["run:Long run", "auto_sent:Decided just now", "case_closed:Closed just now"], "{:?}", t.news);
    assert!(t.news.capped.is_empty(), "nothing hit a cap: the query only matches news");
}

#[tokio::test]
async fn a_capped_source_is_counted_as_at_least_and_never_dropped() {
    let (_h, e) = home();
    let since = now() - Duration::hours(5);
    for i in 0..hangar_engine::today::SINCE_QUERY {
        put(&e, draft("on its own", DraftStatus::Sent, Policy::Auto, Some(now() - Duration::minutes(i as i64 + 1)))).await;
    }
    let t = today(&e, Some(since)).await;
    assert!(t.news.lines.is_empty(), "a screen's worth and more: counts, not a list");
    let counts: Vec<_> = t.news.counts.iter().map(|c| (c.kind, c.n, c.at_least)).collect();
    assert_eq!(counts, [("auto_sent", hangar_engine::today::SINCE_QUERY, true)]);
    assert_eq!(t.news.capped.len(), 1, "and named as capped: more on its page");
}

#[tokio::test]
async fn hand_approved_and_shadow_drafts_never_fill_the_cap_that_news_needs() {
    let (_h, e) = home();
    let since = now() - Duration::hours(5);
    let mut real = draft("Sent on its own", DraftStatus::Sent, Policy::Auto, Some(now() - Duration::hours(4)));
    real.created_at = now() - Duration::days(1);
    put(&e, real).await;
    // More than a query's worth, all decided more recently than the one real piece of news.
    for i in 0..(hangar_engine::today::SINCE_QUERY + 5) {
        put(&e, draft("by hand", DraftStatus::Sent, Policy::Approve, Some(now() - Duration::minutes(i as i64 + 1)))).await;
    }
    for i in 0..10 {
        let mut shadow = draft("shadow", DraftStatus::Sent, Policy::Auto, Some(now() - Duration::minutes(i + 1)));
        shadow.shadow = true;
        put(&e, shadow).await;
    }
    let t = today(&e, Some(since)).await;
    assert_eq!(titles(&t.news.lines), ["auto_sent:Sent on its own"], "{:?}", t.news);
    assert!(t.news.capped.is_empty(), "the cap applies to news only");
}

// ---- Marked seen only when everything shown was read ----

#[tokio::test]
async fn an_unreadable_since_source_means_last_seen_does_not_move() {
    let (h, e) = home();
    let token =
        hangar_engine::authority::claim(h.path(), &hangar_engine::authority::new_code(h.path()).expect("code"), "Safari").expect("session");
    let through = Utc::now() - Duration::minutes(1);
    for table in ["runs", "drafts", "cases"] {
        e.store().hide_tables(&[table], true).await.expect("hide");
        let refused = e.mark_today_seen(&token, through).await;
        assert!(refused.is_err(), "{table}: refused while it cannot be read");
        assert_eq!(hangar_engine::authority::last_seen(h.path(), &token), None, "{table}: last-seen did not move");
        e.store().hide_tables(&[table], false).await.expect("show");
    }
    assert_eq!(e.mark_today_seen(&token, through).await.expect("everything readable"), through);
    assert_eq!(hangar_engine::authority::last_seen(h.path(), &token), Some(through));
    // A source Today shows outside "since" does not stop it.
    e.store().hide_tables(&["action_items"], true).await.expect("hide");
    assert!(e.mark_today_seen(&token, Utc::now()).await.is_ok());
}

#[tokio::test]
async fn the_wording_follows_the_stored_last_seen_not_the_starting_point_asked_for() {
    let (_h, e) = home();
    let first = e.today_from(&utc(), now(), Some(now() - Duration::hours(3)), false).await;
    assert!(!first.since_known, "a first look keeps its wording when its starting point is passed back");
    assert_eq!(first.since, now() - Duration::hours(3));
    assert!(e.today_from(&utc(), now(), Some(now() - Duration::hours(3)), true).await.since_known);
}
