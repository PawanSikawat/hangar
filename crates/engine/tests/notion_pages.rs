//! Pages kept in Notion (#90 slice 4): the real Notion provider, with the answers of the claude.ai Notion connector as
//! captured on 2026-12-28 (`core/src/knotion/fixtures`) in scripted sessions, through Hangar's real approver. What the
//! provider plans is checked against the captured calls; a child's answer does not name its parent, so "this page is
//! under that parent" is proven by reading the parent.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::DraftStatus;
use hangar_core::model::Draft;
use hangar_engine::deliver::Deliver;
use hangar_engine::drafts::DraftEdit;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::runner::StartRun;
use hangar_engine::{Clock, Engine};
use hangar_store::{DraftFilter, Store};
use serde_json::{Map, Value, json};

type Calls<'a> = Vec<(&'a str, Value, Result<String, String>)>;

const READ: &str = "mcp__claude_ai_Notion__notion-fetch";
const CREATE: &str = "mcp__claude_ai_Notion__notion-create-pages";
const UPDATE: &str = "mcp__claude_ai_Notion__notion-update-page";
const DELETE: &str = "mcp__claude_ai_Notion__notion-delete-pages";
const RESTORE: &str = "mcp__claude_ai_Notion__notion-restore-version";
const VIEW: &str = "mcp__claude_ai_Notion__notion-view-version";

const ROOT: &str = "44440290-af6c-815a-a744-c4ba7d8a3e5e";
const CHILD: &str = "44440290-af6c-818a-b5fd-f69dacf26563";

fn fx(name: &str) -> Value {
    let raw = match name {
        "02" => include_str!("../../core/src/knotion/fixtures/02-create-child.json"),
        "03" => include_str!("../../core/src/knotion/fixtures/03-fetch-root.json"),
        "04" => include_str!("../../core/src/knotion/fixtures/04-fetch-child.json"),
        "06" => include_str!("../../core/src/knotion/fixtures/06-insert-end.json"),
        "07" => include_str!("../../core/src/knotion/fixtures/07-fetch-after-insert.json"),
        "08" => include_str!("../../core/src/knotion/fixtures/08-replace.json"),
        "09" => include_str!("../../core/src/knotion/fixtures/09-replace-with-children.error.json"),
        "10" => include_str!("../../core/src/knotion/fixtures/10-fetch-after-replace.json"),
        "11" => include_str!("../../core/src/knotion/fixtures/11-view-version.json"),
        "13" => include_str!("../../core/src/knotion/fixtures/13-restore-version.json"),
        "14" => include_str!("../../core/src/knotion/fixtures/14-fetch-after-restore.json"),
        "15" => include_str!("../../core/src/knotion/fixtures/15-delete-child.json"),
        "16" => include_str!("../../core/src/knotion/fixtures/16-fetch-trashed.json"),
        "17" => include_str!("../../core/src/knotion/fixtures/17-fetch-parent-after-child-trashed.json"),
        other => panic!("no fixture {other}"),
    };
    serde_json::from_str(raw).expect("fixture")
}

/// A captured fetch answer, whole.
fn page(name: &str) -> Result<String, String> {
    Ok(fx(name).to_string())
}

/// A captured write answer (`output`), and the call it answered (`input`).
fn output(name: &str) -> Result<String, String> {
    Ok(fx(name)["output"].to_string())
}

fn captured_input(name: &str) -> Value {
    fx(name)["input"].clone()
}

/// The captured create call (file 02), plus the flag that keeps a link to a Notion page a link.
fn create_input() -> Value {
    let mut v = captured_input("02");
    v["pages"][0]["preserve_internal_links"] = json!(true);
    v
}

/// The version time Notion gave when the page was read as file 07.
const BASE_TIME: &str = "2026-12-28T06:47:36.246Z";

fn view_input() -> Value {
    json!({ "page": plain(CHILD), "time": BASE_TIME })
}

fn plain(id: &str) -> String {
    id.replace('-', "")
}

fn read_input(id: &str) -> Value {
    json!({ "id": plain(id) })
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    home: tempfile::TempDir,
    exec: ScriptedExecutor,
    e: Engine,
    clock: Clock,
}

fn harness_levels(levels: &str) -> H {
    harness_with(levels, &[ROOT, CHILD])
}

/// `pages`: what the contract lists besides the pages the action created.
fn harness_with(levels: &str, pages: &[&str]) -> H {
    let home = tempfile::tempdir().expect("home");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "connectors.yaml", &format!("notion:\n  name: Notion\n  levels:\n{levels}"));
    write(
        r,
        "actions.yaml",
        &format!(
            "weekly:\n  name: Weekly notes\n  type: page\n  provider: notion\n  connector: notion\n  undo_secs: 60\n  contract:\n    parents: [\"{}\"]\n    pages: [{}]\n",
            plain(ROOT),
            pages.iter().map(|p| format!("\"{}\"", plain(p))).collect::<Vec<_>>().join(", ")
        ),
    );
    write(r, "automations/digest/automation.yaml", "name: Digest\npermissions: { default: approve }\n");
    let exec = ScriptedExecutor::through_approver();
    let clock = Clock::manual();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .clock(clock.clone())
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, exec, e, clock }
}

fn harness() -> H {
    harness_levels(&format!("    read: [{READ}]\n    write: [{CREATE}, {UPDATE}]\n    destructive: [{DELETE}, {RESTORE}, {VIEW}]\n"))
}

fn session(h: &H, calls: &[(&str, Value, Result<String, String>)]) {
    let mut lines = vec![];
    for (n, (tool, input, answer)) in calls.iter().enumerate() {
        let id = format!("t{n}");
        lines.push(json!({"message": {"content": [{"type": "tool_use", "id": id, "name": tool, "input": input}]}}).to_string());
        let (text, err) = match answer {
            Ok(t) => (t.clone(), false),
            Err(t) => (t.clone(), true),
        };
        lines.push(
            json!({"message": {"content": [{"type": "tool_result", "tool_use_id": id, "is_error": err, "content": [{"type": "text", "text": text}]}]}})
                .to_string(),
        );
    }
    h.exec.push_transcript(lines);
}

fn read(h: &H, id: &str, answer: Result<String, String>) {
    session(h, &[(READ, read_input(id), answer)]);
}

async fn settle(h: &H, run_id: &str) {
    for _ in 0..60_000 {
        let r = h.e.store().get_run(run_id).await.expect("run");
        if r.status.is_terminal() && !h.e.is_active(run_id) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the run did not end");
}

async fn propose(h: &H, subject: &str, body: &str, page: Value, checks: Vec<Calls<'_>>) -> Draft {
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "weekly", "subject": subject, "body": body, "page": page }] }));
    h.exec.push_transcript(vec![]);
    for c in &checks {
        session(h, c);
    }
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    settle(h, &run.id).await;
    let d =
        h.e.store().list_drafts(DraftFilter::default()).await.expect("drafts").into_iter().find(|d| d.run_id == run.id).expect("its draft");
    for _ in 0..60_000 {
        let now = h.e.store().get_draft(&d.id).await.expect("draft");
        if now.status != DraftStatus::Pending || now.page.as_ref().is_some_and(|p| !p.checking()) {
            return now;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the page was not checked");
}

async fn get(h: &H, id: &str) -> Draft {
    h.e.store().get_draft(id).await.expect("draft")
}

async fn after_window(h: &H, id: &str) -> Draft {
    h.clock.until_timers(1).await;
    h.clock.advance(Duration::from_secs(61));
    for _ in 0..60_000 {
        let d = get(h, id).await;
        if !matches!(d.status, DraftStatus::Sending | DraftStatus::Approved) {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the send did not end");
}

/// Undo on a task of its own while the manual clock moves, so each wait between two reads ends.
async fn undo_while_time_passes(h: &H, id: &str) -> hangar_engine::Result<Draft> {
    let (e, id) = (h.e.clone(), id.to_string());
    let undo = tokio::spawn(async move { e.undo_page(&id).await });
    while !undo.is_finished() {
        h.clock.advance(Duration::from_secs(3));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    undo.await.expect("task")
}

const WEEKLY_TEXT: &str = "## This week\n\n- Reviewed three pull requests.\n- Wrote the release plan.";

/// A new page under a parent, then the page Hangar made is its own (proven by the parent listing it), may be changed
/// while it stays under an allowed parent, and Undo trashes it.
#[tokio::test]
async fn a_page_is_created_under_its_parent_proven_by_the_parent_and_undone_by_the_trash() {
    let h = harness_with(
        &format!("    read: [{READ}]\n    write: [{CREATE}, {UPDATE}]\n    destructive: [{DELETE}, {RESTORE}, {VIEW}]\n"),
        &[ROOT],
    );
    let d = propose(
        &h,
        "Weekly notes",
        WEEKLY_TEXT,
        json!({ "mode": "create", "parent": ROOT }),
        vec![vec![(READ, read_input(ROOT), page("03"))]],
    )
    .await;
    assert_eq!(d.page.as_ref().map(|p| p.page.as_str()), Some(ROOT));
    assert_eq!(d.page.as_ref().and_then(|p| p.resolved.as_ref()).map(|r| r.title.as_str()), Some("Test Hangar"));
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(&h, ROOT, page("03"));
    // The call is the captured one: nothing added, `allow_async: false`.
    session(&h, &[(CREATE, create_input(), output("02"))]);
    read(&h, CHILD, page("04"));
    read(&h, ROOT, page("03"));
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert!(
        done.outcome.as_deref().is_some_and(|o| o.contains("Created “Weekly notes”") && o.contains("app.notion.com")),
        "{:?}",
        done.outcome
    );
    assert!(done.changed.is_empty(), "the read-back is the approved text: {:?}", done.changed);
    assert!(h.e.store().is_own_page("weekly", "notion", CHILD).await.expect("own"), "the parent lists it: it is the action's own");
    assert!(h.exec.requests().iter().all(|r| r.grants.connector_tools.is_empty()), "nothing is allowed by a rule");

    // The page it made: changed only while it is listed under a parent the contract allows (the parent is read for that).
    let own = propose(
        &h,
        "",
        "Replaced text.",
        json!({ "mode": "replace", "page": CHILD }),
        vec![vec![(READ, read_input(CHILD), page("04"))], vec![(READ, read_input(ROOT), page("03"))]],
    )
    .await;
    assert_eq!(own.status, DraftStatus::Pending, "{:?}", own.outcome);
    assert!(own.page.as_ref().is_some_and(|p| p.own && p.base.is_some()));
    // The parent no longer lists it (it was moved away): refused.
    let moved = propose(
        &h,
        "",
        "Replaced text.",
        json!({ "mode": "replace", "page": CHILD }),
        vec![vec![(READ, read_input(CHILD), page("04"))], vec![(READ, read_input(ROOT), page("17"))]],
    )
    .await;
    assert_eq!(moved.status, DraftStatus::Rejected);
    assert!(moved.outcome.as_deref().is_some_and(|o| o.contains("no longer under a parent")), "{:?}", moved.outcome);

    // Undo: the page is read, still as Hangar left it, trashed with the owner's confirmation, and read again.
    assert!(h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view").available);
    read(&h, CHILD, page("04"));
    session(&h, &[(DELETE, captured_input("15"), output("15"))]);
    read(&h, CHILD, page("16"));
    h.e.undo_page(&d.id).await.expect("undone");
    assert!(!h.e.store().is_own_page("weekly", "notion", CHILD).await.expect("own"));
    assert!(h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view").done);
}

/// A page whose parent does not list it is not the action's own.
#[tokio::test]
async fn a_created_page_the_parent_does_not_list_is_not_the_actions_own() {
    let h = harness();
    let d = propose(
        &h,
        "Weekly notes",
        WEEKLY_TEXT,
        json!({ "mode": "create", "parent": ROOT }),
        vec![vec![(READ, read_input(ROOT), page("03"))]],
    )
    .await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(&h, ROOT, page("03"));
    session(&h, &[(CREATE, create_input(), output("02"))]);
    read(&h, CHILD, page("04"));
    read(&h, ROOT, page("17"));
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert!(
        !h.e.store().is_own_page("weekly", "notion", CHILD).await.expect("own"),
        "the connector's answer alone never makes a page its own"
    );
    let w = done.page.and_then(|p| p.written).expect("written");
    assert!(w.no_undo.as_deref().is_some_and(|n| n.contains("not directly under the parent")), "{w:?}");
}

/// A replace, written exactly as captured, read back, and undone by restoring the version: the restore runs in the
/// background, so the page is read again until it reads as before.
#[tokio::test]
async fn a_replace_is_written_as_captured_and_undone_by_restoring_the_version() {
    let h = harness();
    let new_str = captured_input("08")["new_str"].as_str().expect("text").to_string();
    let d = propose(&h, "", &new_str, json!({ "mode": "replace", "page": CHILD }), vec![vec![(READ, read_input(CHILD), page("07"))]]).await;
    let view = h.e.page_view(&d).await.expect("view");
    assert_eq!(view.diff.map(|d| (d.added, d.removed)), Some((2, 3)), "the diff against the page as read");
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(&h, CHILD, page("07"));
    session(&h, &[(UPDATE, captured_input("08"), output("08"))]);
    read(&h, CHILD, page("10"));
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert!(done.changed.is_empty(), "{:?}", done.changed);
    assert!(done.outcome.as_deref().is_some_and(|o| o.contains("Replaced the text of “Weekly notes”")), "{:?}", done.outcome);

    // Undo: restore the version from when the approved text was read, then read until it reads as it did.
    assert_eq!(
        done.page.as_ref().and_then(|p| p.base.as_ref()).and_then(|b| b.raw.as_ref()).map(|r| r["edited_at"].clone()),
        Some(json!(BASE_TIME))
    );
    let restore = json!({ "page": plain(CHILD), "time": BASE_TIME, "user_confirmed": true });
    read(&h, CHILD, page("10"));
    // The version Notion keeps from that time is the page Hangar read: only then is it restored.
    session(&h, &[(VIEW, view_input(), output("11"))]);
    session(&h, &[(RESTORE, restore, output("13"))]);
    read(&h, CHILD, page("10"));
    read(&h, CHILD, page("14"));
    let undone = undo_while_time_passes(&h, &d.id).await;
    undone.expect("undone");
    assert!(h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view").done);
}

/// An undo that never reads as before stays claimed: it is not run twice.
#[tokio::test]
async fn a_restore_that_never_shows_is_not_confirmed_and_not_run_again() {
    let h = harness();
    let new_str = captured_input("08")["new_str"].as_str().expect("text").to_string();
    let d = propose(&h, "", &new_str, json!({ "mode": "replace", "page": CHILD }), vec![vec![(READ, read_input(CHILD), page("07"))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(&h, CHILD, page("07"));
    session(&h, &[(UPDATE, captured_input("08"), output("08"))]);
    read(&h, CHILD, page("10"));
    let done = after_window(&h, &d.id).await;
    assert_eq!(
        done.page.as_ref().and_then(|p| p.base.as_ref()).and_then(|b| b.raw.as_ref()).map(|r| r["edited_at"].clone()),
        Some(json!(BASE_TIME))
    );
    let restore = json!({ "page": plain(CHILD), "time": BASE_TIME, "user_confirmed": true });
    read(&h, CHILD, page("10"));
    // The version Notion keeps from that time is the page Hangar read: only then is it restored.
    session(&h, &[(VIEW, view_input(), output("11"))]);
    session(&h, &[(RESTORE, restore, output("13"))]);
    for _ in 0..4 {
        read(&h, CHILD, page("10"));
    }
    let undone = undo_while_time_passes(&h, &d.id).await;
    assert!(undone.expect_err("not confirmed").to_string().contains("could not confirm"));
    assert!(h.e.undo_page(&d.id).await.is_err(), "the claim stays: never run twice");
}

/// An append as captured; a replace of a page with pages under it is refused before anything is written; a service
/// "validation_error" proves nothing was written; a new title is not something `replace_content` does.
#[tokio::test]
async fn an_append_is_as_captured_and_what_would_delete_pages_or_rename_one_is_refused() {
    let h = harness();
    let part = captured_input("06")["content"].as_str().expect("text").to_string();
    let d = propose(&h, "", &part, json!({ "mode": "append", "page": CHILD }), vec![vec![(READ, read_input(CHILD), page("04"))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(&h, CHILD, page("04"));
    session(&h, &[(UPDATE, captured_input("06"), output("06"))]);
    read(&h, CHILD, page("07"));
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert!(
        done.changed.is_empty() && done.outcome.as_deref().is_some_and(|o| o.contains("Added to")),
        "{:?} {:?}",
        done.changed,
        done.outcome
    );

    // The page has a page under it: a replace would delete it, so it is refused at the check.
    let kids = propose(&h, "", "x", json!({ "mode": "replace", "page": ROOT }), vec![vec![(READ, read_input(ROOT), page("03"))]]).await;
    assert_eq!(kids.status, DraftStatus::Rejected);
    assert!(kids.outcome.as_deref().is_some_and(|o| o.contains("delete the pages under it")), "{:?}", kids.outcome);

    // Notion itself refuses (a page appeared under it meanwhile): a structured client error, so nothing was written.
    let text = captured_input("08")["new_str"].as_str().expect("text").to_string();
    let d = propose(&h, "", &text, json!({ "mode": "replace", "page": CHILD }), vec![vec![(READ, read_input(CHILD), page("07"))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(&h, CHILD, page("07"));
    session(&h, &[(UPDATE, captured_input("08"), Err(fx("09").to_string()))]);
    let done = after_window(&h, &d.id).await;
    assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, true), "{:?}", done.outcome);
    assert!(
        done.outcome.as_deref().is_some_and(|o| o.contains("Notion refused the write") && o.contains("Nothing was written")),
        "{:?}",
        done.outcome
    );

    // A different title in the subject, or a link to a Notion page that would become a mention: refused when the draft is
    // checked, before anyone approves it. Nothing is read twice or written.
    for (subject, body, why) in [
        ("Another title", text.as_str(), "never its title"),
        ("", "see [the plan](https://www.notion.so/team/Plan-44440290af6c815aa744c4ba7d8a3e5e)", "inside Notion"),
    ] {
        let d = propose(&h, subject, body, json!({ "mode": "replace", "page": CHILD }), vec![vec![(READ, read_input(CHILD), page("07"))]])
            .await;
        assert_eq!(d.status, DraftStatus::Rejected, "{why}");
        assert!(d.outcome.as_deref().is_some_and(|o| o.contains(why)), "{:?}", d.outcome);
    }
    let d = propose(
        &h,
        "",
        "see https://app.notion.com/p/44440290af6c815aa744c4ba7d8a3e5e",
        json!({ "mode": "append", "page": CHILD }),
        vec![vec![(READ, read_input(CHILD), page("07"))]],
    )
    .await;
    assert_eq!(d.status, DraftStatus::Rejected);
}

/// A page Markdown cannot keep whole is not written to: no diff the owner approved could be trusted.
#[tokio::test]
async fn a_page_with_what_markdown_cannot_keep_is_not_read_for_writing() {
    let h = harness();
    let mut callout = fx("04");
    callout["text"] =
        Value::from(callout["text"].as_str().expect("text").replace("## This week", "<callout icon=\"x\">\n\tHeads up\n</callout>"));
    let d =
        propose(&h, "", "x", json!({ "mode": "replace", "page": CHILD }), vec![vec![(READ, read_input(CHILD), Ok(callout.to_string()))]])
            .await;
    let w = d.page.expect("page");
    assert!(w.unchecked.as_deref().is_some_and(|u| u.contains("callout") && u.contains("does not write to it")), "{w:?}");
    assert!(w.base.is_none(), "no diff to approve");
}

/// What the Actions page shows: the tools found by their names, and what is missing.
#[tokio::test]
async fn the_actions_page_lists_the_tools_found_and_says_what_undo_lacks() {
    let h = harness();
    let v = h.e.page_action_view("weekly").await.expect("view");
    assert!(v.problem.is_none(), "{:?}", v.problem);
    let names: Vec<&str> = v.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, [READ, CREATE, UPDATE, DELETE, RESTORE, VIEW]);
    // No tools of the connector but the read and update ones: it cannot create, and says so.
    let h = harness_levels(&format!("    read: [{READ}]\n    write: [{UPDATE}]\n"));
    let v = h.e.page_action_view("weekly").await.expect("view");
    assert!(v.problem.as_deref().is_some_and(|p| p.contains("create")), "{:?}", v.problem);
    let d = propose(
        &h,
        "Weekly notes",
        WEEKLY_TEXT,
        json!({ "mode": "create", "parent": ROOT }),
        vec![vec![(READ, read_input(ROOT), page("03"))]],
    )
    .await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(&h, ROOT, page("03"));
    let done = after_window(&h, &d.id).await;
    assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, true), "{:?}", done.outcome);
    assert!(done.outcome.as_deref().is_some_and(|o| o.contains("notion-create-pages")), "{:?}", done.outcome);
    // A connector without `notion-fetch` is a problem with its name.
    write(h.home.path(), "connectors.yaml", "notion:\n  name: Notion\n  levels:\n    write: [mcp__claude_ai_Notion__notion-update-page]\n");
    h.e.reload();
    let v = h.e.page_action_view("weekly").await.expect("view");
    assert!(v.problem.as_deref().is_some_and(|p| p.contains("notion-fetch")), "{:?}", v.problem);
}

/// An undo that would restore a version other than the page Hangar read touches nothing and can be tried again.
#[tokio::test]
async fn a_version_that_is_not_the_page_hangar_read_is_not_restored() {
    let h = harness();
    let new_str = captured_input("08")["new_str"].as_str().expect("text").to_string();
    let d = propose(&h, "", &new_str, json!({ "mode": "replace", "page": CHILD }), vec![vec![(READ, read_input(CHILD), page("07"))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(&h, CHILD, page("07"));
    session(&h, &[(UPDATE, captured_input("08"), output("08"))]);
    read(&h, CHILD, page("10"));
    after_window(&h, &d.id).await;
    // The version at that time reads differently: refused, nothing restored, the claim released.
    let mut other: Value = fx("11")["output"].clone();
    other["content"] = json!("## Something else");
    read(&h, CHILD, page("10"));
    session(&h, &[(VIEW, view_input(), Ok(other.to_string()))]);
    let e = h.e.undo_page(&d.id).await.expect_err("refused");
    assert!(e.to_string().contains("is not the page Hangar read") && e.to_string().contains("not touched"), "{e}");
    // Not readable at all: the same, and still not restored.
    read(&h, CHILD, page("10"));
    session(&h, &[(VIEW, view_input(), Err("503 busy".into()))]);
    let e = h.e.undo_page(&d.id).await.expect_err("refused");
    assert!(e.to_string().contains("could not read the earlier version"), "{e}");
    read(&h, CHILD, page("10"));
    h.exec.push_transcript(vec![]);
    let e = h.e.undo_page(&d.id).await.expect_err("refused");
    assert!(e.to_string().contains("could not read the earlier version"), "{e}");
    assert!(h.exec.requests().iter().all(|r| !r.prompt.contains(RESTORE)), "no restore was ever planned");
    assert!(h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view").available, "it can be tried again");
}

/// A parent with what Markdown cannot keep still proves a child is under it; one whose title is not the one the child names
/// does not.
#[tokio::test]
async fn a_parent_only_has_to_list_its_children_and_be_the_one_the_child_names() {
    let h = harness_with(
        &format!("    read: [{READ}]\n    write: [{CREATE}, {UPDATE}]\n    destructive: [{DELETE}, {RESTORE}, {VIEW}]\n"),
        &[ROOT],
    );
    // The parent has a callout: it could not be written to, and it still lists the child.
    let mut callout = fx("03");
    callout["text"] = Value::from(
        callout["text"].as_str().expect("text").replace("## Notes", "<callout icon=\"x\">\n\tHeads up\n</callout>\n\n## Notes"),
    );
    let d = make_created(&h).await;
    read(&h, ROOT, Ok(callout.to_string()));
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert!(h.e.store().is_own_page("weekly", "notion", CHILD).await.expect("own"), "a lossy parent still lists it");
    // The parent that lists it is not titled as the child says its parent is: not the action's own.
    let h = harness_with(
        &format!("    read: [{READ}]\n    write: [{CREATE}, {UPDATE}]\n    destructive: [{DELETE}, {RESTORE}, {VIEW}]\n"),
        &[ROOT],
    );
    let d = make_created(&h).await;
    let mut renamed = fx("03");
    renamed["title"] = json!("Another title");
    read(&h, ROOT, Ok(renamed.to_string()));
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent);
    assert!(!h.e.store().is_own_page("weekly", "notion", CHILD).await.expect("own"));
}

/// Notion rewrites a bare address into a link: that is not somebody else's edit.
#[tokio::test]
async fn notions_own_link_for_a_bare_address_is_not_reported_as_a_change() {
    let h = harness();
    let part = "see https://example.com/a?b=c";
    let d = propose(&h, "", part, json!({ "mode": "append", "page": CHILD }), vec![vec![(READ, read_input(CHILD), page("04"))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(&h, CHILD, page("04"));
    let call = json!({ "page_id": plain(CHILD), "command": "insert_content", "content": part, "position": { "type": "end" }, "allow_async": false });
    session(&h, &[(UPDATE, call, output("06"))]);
    let mut back = fx("04");
    back["text"] = Value::from(
        back["text"]
            .as_str()
            .expect("text")
            .replace("Wrote the release plan.", "Wrote the release plan.\n\nsee [https://example.com/a?b=c](https://example.com/a?b=c)"),
    );
    read(&h, CHILD, Ok(back.to_string()));
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert!(done.changed.is_empty(), "{:?}", done.changed);
}

/// A create approved and written, up to the read-back of the page (the parent is read next).
async fn make_created(h: &H) -> Draft {
    let d = propose(
        h,
        "Weekly notes",
        WEEKLY_TEXT,
        json!({ "mode": "create", "parent": ROOT }),
        vec![vec![(READ, read_input(ROOT), page("03"))]],
    )
    .await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(h, ROOT, page("03"));
    session(h, &[(CREATE, create_input(), output("02"))]);
    read(h, CHILD, page("04"));
    d
}

/// A child's `path` that is a breadcrumb names its parent by its last element.
#[tokio::test]
async fn a_path_that_is_a_breadcrumb_names_the_parent_by_its_last_element() {
    let h = harness_with(
        &format!("    read: [{READ}]\n    write: [{CREATE}, {UPDATE}]\n    destructive: [{DELETE}, {RESTORE}, {VIEW}]\n"),
        &[ROOT],
    );
    let d = propose(
        &h,
        "Weekly notes",
        WEEKLY_TEXT,
        json!({ "mode": "create", "parent": ROOT }),
        vec![vec![(READ, read_input(ROOT), page("03"))]],
    )
    .await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(&h, ROOT, page("03"));
    session(&h, &[(CREATE, create_input(), output("02"))]);
    let mut child = fx("04");
    child["path"] = json!("Workspace / Test Hangar");
    read(&h, CHILD, Ok(child.to_string()));
    read(&h, ROOT, page("03"));
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert!(h.e.store().is_own_page("weekly", "notion", CHILD).await.expect("own"));
}

/// A parent whose own title holds a separator is the parent its child names by the whole title.
#[tokio::test]
async fn a_parent_title_with_a_separator_is_matched_whole_or_by_its_last_element() {
    let h = harness_with(
        &format!("    read: [{READ}]\n    write: [{CREATE}, {UPDATE}]\n    destructive: [{DELETE}, {RESTORE}, {VIEW}]\n"),
        &[ROOT],
    );
    let d = make_created(&h).await;
    let mut parent = fx("03");
    parent["title"] = json!("Plans / Roadmap");
    let mut child = fx("04");
    child["path"] = json!("Plans / Roadmap");
    // `make_created` queued the child's read as the page 04 (path "Test Hangar"): the whole title is what matches here.
    let _ = (&parent, &child);
    read(&h, ROOT, Ok(parent.to_string()));
    let done = after_window(&h, &d.id).await;
    // The path says "Test Hangar", the parent says "Plans / Roadmap": neither whole nor last element: not its own.
    assert!(!h.e.store().is_own_page("weekly", "notion", CHILD).await.expect("own"), "{:?}", done.outcome);
    let h = harness_with(
        &format!("    read: [{READ}]\n    write: [{CREATE}, {UPDATE}]\n    destructive: [{DELETE}, {RESTORE}, {VIEW}]\n"),
        &[ROOT],
    );
    let d = propose(
        &h,
        "Weekly notes",
        WEEKLY_TEXT,
        json!({ "mode": "create", "parent": ROOT }),
        vec![vec![(READ, read_input(ROOT), Ok(parent.to_string()))]],
    )
    .await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    read(&h, ROOT, Ok(parent.to_string()));
    session(&h, &[(CREATE, create_input(), output("02"))]);
    read(&h, CHILD, Ok(child.to_string()));
    read(&h, ROOT, Ok(parent.to_string()));
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert!(h.e.store().is_own_page("weekly", "notion", CHILD).await.expect("own"), "the whole title matches");
}
