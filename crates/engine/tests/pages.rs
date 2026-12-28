//! Pages kept in a wiki (#90): a draft for a `page` action is checked, approved with a diff, written by Hangar through
//! a pinned session and taken back by Undo. A stand-in provider (its own tool names and answers, none of a real
//! connector's) stands for Notion and Confluence; every scripted session goes through Hangar's real approver.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hangar_core::enums::{AccessLevel, DraftStatus};
use hangar_core::model::Draft;
use hangar_core::page::{Mode, PageRead, PageTools, Provider, UndoOp, WriteOp, Written};
use hangar_engine::approver::Planned;
use hangar_engine::deliver::Deliver;
use hangar_engine::drafts::DraftEdit;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::pages::{PageCx, PageProvider, PageProviders};
use hangar_engine::runner::StartRun;
use hangar_engine::{Clock, Engine, EngineError};
use hangar_store::{DraftFilter, Store};
use serde_json::{Map, Value, json};

type Calls<'a> = Vec<(&'a str, Value, Result<String, String>)>;

const READ: &str = "mcp__wiki__read";
const CREATE: &str = "mcp__wiki__create";
const UPDATE: &str = "mcp__wiki__update";
const TRASH: &str = "mcp__wiki__trash";
const PARENT: &str = "1f2e3d4c-5b6a-4798-9a0b-1c2d3e4f5a6b";
const LISTED: &str = "9a8b7c6d-5e4f-4321-8a9b-0c1d2e3f4a5b";
const OTHER: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
const NEW_ID: &str = "11111111-2222-4333-8444-555555555555";

/// A provider with its own tools and answers: names a connector never had.
struct StandIn;

impl PageProvider for StandIn {
    fn provider(&self) -> Provider {
        Provider::Notion
    }

    fn tools(&self, connector: &str, levels: &BTreeMap<AccessLevel, Vec<String>>) -> Result<PageTools, String> {
        let all: Vec<&String> = levels.values().flatten().collect();
        let has = |t: &str| all.iter().any(|x| x.as_str() == t);
        if !has(READ) {
            return Err(format!("connector `{connector}` must list {READ}"));
        }
        let pick = |t: &str| has(t).then(|| t.to_string());
        Ok(PageTools { read: READ.into(), create: pick(CREATE), update: pick(UPDATE), undo: pick(TRASH).into_iter().collect() })
    }

    fn read_call(&self, _: PageCx<'_>, page: &str) -> Planned {
        Planned { tool: READ.into(), input: json!({ "id": page }) }
    }

    fn parse_read(&self, _: PageCx<'_>, _: &str, answer: &str) -> Result<PageRead, String> {
        let v: Value = serde_json::from_str(answer).map_err(|e| e.to_string())?;
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        Ok(PageRead {
            id: s("id").ok_or("no id")?,
            title: s("title").unwrap_or_default(),
            text: s("text").unwrap_or_default(),
            parent_id: s("parent_id"),
            parent_title: s("parent_title"),
            url: s("url").and_then(|u| hangar_core::outside::WebUrl::parse(&u)),
            trashed: v.get("trashed").and_then(Value::as_bool).unwrap_or(false),
            has_children: v.get("has_children").and_then(Value::as_bool).unwrap_or(false),
            children: v
                .get("children")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
            refusal: v.get("foreign").and_then(Value::as_bool).unwrap_or(false).then(|| "the page is in another space".to_string()),
            raw: None,
        })
    }

    fn is_missing(&self, _: &str, error: &str) -> bool {
        error.contains("not found")
    }

    fn write_call(&self, _: PageCx<'_>, op: &WriteOp, _: Option<&PageRead>) -> Result<Planned, String> {
        if matches!(op, WriteOp::Create { title, .. } if title == "refuse") {
            return Err("this provider cannot build that call".into());
        }
        Ok(match op {
            WriteOp::Create { parent, title, text } => Planned {
                tool: CREATE.into(),
                input: json!({ "parent": { "type": "page", "id": parent }, "pages": [{ "properties": { "title": title }, "content": text }], "sync": true }),
            },
            WriteOp::Replace { page, title, text } => {
                Planned { tool: UPDATE.into(), input: json!({ "id": page, "title": title, "content": text }) }
            }
            WriteOp::Append { page, text } => Planned { tool: UPDATE.into(), input: json!({ "id": page, "append": text }) },
        })
    }

    fn parse_write(&self, _: PageCx<'_>, _: &WriteOp, answer: &str) -> Result<Written, String> {
        let v: Value = serde_json::from_str(answer).map_err(|e| e.to_string())?;
        if let Some(t) = v.get("async_task").and_then(Value::as_str) {
            return Ok(Written::Unsure(format!("task {t} is still running")));
        }
        let id = v.get("id").and_then(Value::as_str).ok_or("no id")?.to_string();
        Ok(Written::Done { page_id: id, url: v.get("url").and_then(Value::as_str).and_then(hangar_core::outside::WebUrl::parse) })
    }

    fn wrote_nothing(&self, error: &str) -> bool {
        error.contains("400")
    }

    fn undo_call(&self, _: PageCx<'_>, undo: &UndoOp) -> Result<Option<Planned>, String> {
        Ok(Some(match undo {
            UndoOp::Remove { page_id } => Planned { tool: TRASH.into(), input: json!({ "ids": [page_id] }) },
            UndoOp::Restore { page_id, base, .. } => Planned {
                tool: UPDATE.into(),
                input: json!({ "id": page_id, "title": base.title, "content": base.text.clone().unwrap_or_default() }),
            },
        }))
    }
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn actions(contract: &str) -> String {
    format!(
        "notes:\n  name: Notes\n  type: page\n  provider: notion\n  connector: wiki\n  undo_secs: 60\n  contract:\n{contract}\nlater:\n  name: Later\n  type: manual\n"
    )
}

const CONTRACT: &str =
    "    parents: [\"1f2e3d4c5b6a47989a0b1c2d3e4f5a6b\"]\n    pages: [\"9a8b7c6d5e4f43218a9b0c1d2e3f4a5b\"]\n    links: [example.org]\n";

struct H {
    home: tempfile::TempDir,
    exec: ScriptedExecutor,
    e: Engine,
    clock: Clock,
}

fn harness_with(permissions: &str, contract: &str) -> H {
    harness_on(permissions, contract, ScriptedExecutor::through_approver())
}

fn harness_on(permissions: &str, contract: &str, exec: ScriptedExecutor) -> H {
    let home = tempfile::tempdir().expect("home");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(
        r,
        "connectors.yaml",
        &format!("wiki:\n  name: Wiki\n  levels:\n    read: [{READ}]\n    write: [{CREATE}, {UPDATE}]\n    destructive: [{TRASH}]\n"),
    );
    write(r, "actions.yaml", &actions(contract));
    write(r, "automations/digest/automation.yaml", &format!("name: Digest\npermissions: {permissions}\n"));
    let clock = Clock::manual();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .clock(clock.clone())
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .page_providers(PageProviders::default().with(Arc::new(StandIn)))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, exec, e, clock }
}

fn harness() -> H {
    harness_with("{ default: approve }", CONTRACT)
}

/// One session's transcript: each call and its answer (`Err`: an error result).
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

fn page(id: &str, title: &str, text: &str) -> String {
    json!({ "id": id, "title": title, "text": text, "parent_id": PARENT, "parent_title": "Team", "url": format!("https://wiki.example.org/{id}") })
        .to_string()
}

/// The page as the connector answers once it is in the trash.
fn in_the_trash(h: &H, id: &str) {
    session(h, &[(READ, json!({ "id": id }), Ok(json!({ "id": id, "title": "T", "text": "", "trashed": true }).to_string()))]);
}

fn read(h: &H, id: &str, title: &str, text: &str) {
    session(h, &[(READ, json!({ "id": id }), Ok(page(id, title, text)))]);
}

fn create_input(parent: &str, title: &str, text: &str) -> Value {
    json!({ "parent": { "type": "page", "id": parent }, "pages": [{ "properties": { "title": title }, "content": text }], "sync": true })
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

/// One run proposing one page draft. `checks`: the transcripts of the sessions that check it (queued after the run's).
async fn propose(h: &H, subject: &str, body: &str, page: Value, checks: Vec<Calls<'_>>) -> Draft {
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "notes", "subject": subject, "body": body, "page": page }] }));
    h.exec.push_transcript(vec![]);
    for c in &checks {
        session(h, c);
    }
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    settle(h, &run.id).await;
    let d =
        h.e.store().list_drafts(DraftFilter::default()).await.expect("drafts").into_iter().find(|d| d.run_id == run.id).expect("its draft");
    // The check runs in the background: wait for it to finish.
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

fn create_page(parent: &str) -> Value {
    json!({ "mode": "create", "parent": parent })
}

/// A new page, checked, approved, written, read back, recorded as the action's own, and taken back by Undo.
#[tokio::test]
async fn a_new_page_is_checked_written_recorded_and_undone() {
    let h = harness();
    let d = propose(
        &h,
        "Weekly notes",
        "# Week 52\nShipped it. <b>x</b>",
        create_page("1f2e3d4c5b6a47989a0b1c2d3e4f5a6b"),
        vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]],
    )
    .await;
    let w = d.page.clone().expect("page");
    assert_eq!((w.mode, w.page.as_str(), w.base.is_none()), (Mode::Create, PARENT, true));
    assert_eq!(w.resolved.expect("read").title, "Team");
    assert_eq!(d.target.as_deref(), Some(PARENT), "Hangar names the target, in one spelling");
    assert_eq!(d.body, "# Week 52\nShipped it. \\<b>x\\</b>", "the text is Hangar's rendering");
    let view = h.e.page_view(&d).await.expect("view");
    assert!(view.approvable && view.diff.is_none() && view.new_text == d.body);

    let sent = h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    assert_eq!(sent.status, DraftStatus::Sending, "the undo window");
    let text = "# Week 52\nShipped it. \\<b>x\\</b>";
    // Re-read, the planned write, the read-back.
    session(&h, &[(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]);
    session(
        &h,
        &[(
            CREATE,
            create_input(PARENT, "Weekly notes", text),
            Ok(json!({ "id": NEW_ID, "url": "https://wiki.example.org/new" }).to_string()),
        )],
    );
    session(&h, &[(READ, json!({ "id": NEW_ID }), Ok(page(NEW_ID, "Weekly notes", text)))]);
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert!(done.outcome.as_deref().is_some_and(|o| o.contains("Created “Weekly notes”")), "{:?}", done.outcome);
    assert!(done.changed.is_empty());
    let written = done.page.and_then(|p| p.written).expect("written");
    assert_eq!(written.page_id, NEW_ID);
    assert!(written.after_hash.is_some());
    assert!(h.e.store().is_own_page("notes", "notion", NEW_ID).await.expect("own"));
    let reqs = h.exec.requests();
    let plan = &reqs.iter().rev().nth(1).expect("write session").prompt;
    assert!(plan.contains(&create_input(PARENT, "Weekly notes", text).to_string()), "{plan}");
    assert!(reqs.iter().all(|r| r.grants.connector_tools.is_empty()), "no tool is allowed by a rule: only the approver's plan");

    // Undo: the page is read, is as Hangar left it, and is taken back, once.
    let undo = h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view");
    assert!(undo.available, "{undo:?}");
    session(&h, &[(READ, json!({ "id": NEW_ID }), Ok(page(NEW_ID, "Weekly notes", text)))]);
    session(&h, &[(TRASH, json!({ "ids": [NEW_ID] }), Ok("{}".into()))]);
    in_the_trash(&h, NEW_ID);
    h.e.undo_page(&d.id).await.expect("undone");
    assert!(!h.e.store().is_own_page("notes", "notion", NEW_ID).await.expect("own"), "a page taken back is not the action's any more");
    let again = h.e.undo_page(&d.id).await.expect_err("once");
    assert!(matches!(again, EngineError::Conflict(_)), "{again}");
    assert!(h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view").done);
}

#[tokio::test]
async fn where_a_page_may_go_is_the_contracts_at_ingest_and_when_it_is_decided() {
    let h = harness();
    // Not a listed parent, not a listed page, a link outside the contract, an image, no title: refused, nothing read.
    for (subject, body, page, why) in [
        ("T", "x", create_page(OTHER), "would create a page under"),
        ("T", "x", json!({ "mode": "replace", "page": OTHER }), "not listed and was not created"),
        ("T", "see https://evil.example/x", create_page(PARENT), "links to evil.example"),
        ("T", "![b](https://example.org/p.png)", create_page(PARENT), "Markdown image"),
        ("", "x", create_page(PARENT), "needs a title"),
        ("T", "x", json!({ "mode": "delete", "page": PARENT }), "create, replace or append"),
        ("T", "x", json!({ "mode": "create" }), "page.parent"),
    ] {
        let d = propose(&h, subject, body, page, vec![]).await;
        assert_eq!(d.status, DraftStatus::Rejected, "{why}");
        assert!(d.outcome.as_deref().is_some_and(|o| o.contains(why)), "{why}: {:?}", d.outcome);
    }
    assert_eq!(h.exec.requests().len(), 7, "only the runs themselves: no session read a page that was refused");
    // A run that names no page.
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "notes", "subject": "T", "body": "x" }] }));
    h.exec.push_transcript(vec![]);
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    settle(&h, &run.id).await;
    let all = h.e.store().list_drafts(DraftFilter::default()).await.expect("drafts");
    assert!(all.iter().find(|d| d.run_id == run.id).and_then(|d| d.outcome.clone()).is_some_and(|o| o.contains("names no page")));

    // A draft the owner edits is judged again, and its target cannot move.
    let d = propose(&h, "T", "x", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    let e =
        h.e.decide_draft(&d.id, DraftEdit { target: Some(OTHER.into()), ..Default::default() }, Deliver::Send).await.expect_err("fixed");
    assert!(e.to_string().contains("target is fixed"), "{e}");
    let e =
        h.e.decide_draft(&d.id, DraftEdit { body: Some("go to https://evil.example/y".into()), ..Default::default() }, Deliver::Send)
            .await
            .expect_err("contract");
    assert!(e.to_string().contains("contract refuses"), "{e}");
    let e =
        h.e.decide_draft(&d.id, DraftEdit { body: Some("![x](https://example.org/a.png)".into()), ..Default::default() }, Deliver::Send)
            .await
            .expect_err("image");
    assert!(e.to_string().contains("cannot be written"), "{e}");
    // Tightened before it is carried out: refused then, nothing written.
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    write(h.home.path(), "actions.yaml", &actions("    parents: [\"aaaaaaaabbbb4cccdddd eeeeeeeeeeee\"]\n").replace(" eeee", "eeee"));
    h.e.reload();
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Failed, "{:?}", done.outcome);
    assert!(done.nothing_sent && done.outcome.as_deref().is_some_and(|o| o.contains("contract")), "{:?}", done.outcome);
    assert!(h.exec.requests().iter().all(|r| !r.prompt.contains(CREATE)), "no write was ever planned");
}

#[tokio::test]
async fn a_replace_is_a_diff_and_a_page_that_changed_sends_the_draft_back_with_a_new_one() {
    let h = harness();
    let old = "# Plan\none\ntwo\n\n# Notes\nkeep";
    let d = propose(
        &h,
        "Plan",
        "# Plan\none\n2\n\n# Notes\nkeep",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "Plan", old)))]],
    )
    .await;
    let view = h.e.page_view(&d).await.expect("view");
    let diff = view.diff.expect("a diff");
    assert_eq!((diff.added, diff.removed), (1, 1));
    assert_eq!(view.current_text.as_deref(), Some(old), "the page as it is now is one tab away");
    let first_seen = hangar_core::seen::draft(&d, &h.e.draft_shown(&d).await);

    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved");
    // Somebody edited the page meanwhile.
    read(&h, LISTED, "Plan", "# Plan\none\ntwo\nthree\n\n# Notes\nkeep");
    let back = after_window(&h, &d.id).await;
    assert_eq!(back.status, DraftStatus::Pending, "{:?}", back.outcome);
    assert!(back.outcome.as_deref().is_some_and(|o| o.contains("page changed")), "{:?}", back.outcome);
    let new_base = back.page.clone().and_then(|p| p.base).expect("a new base");
    assert!(new_base.text.as_deref().is_some_and(|t| t.contains("three")));
    assert_eq!(h.e.page_view(&back).await.expect("view").diff.expect("diff").removed, 2, "the new diff shows what is lost");
    assert_ne!(hangar_core::seen::draft(&back, &h.e.draft_shown(&back).await), first_seen, "an approval of the old diff is refused");
    assert!(h.exec.requests().iter().all(|r| !r.prompt.contains(UPDATE)), "nothing was planned for the page that changed");

    // Approved again on the new diff: written, and the read-back that differs is reported.
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("approved again");
    let text = "# Plan\none\n2\n\n# Notes\nkeep";
    read(&h, LISTED, "Plan", "# Plan\none\ntwo\nthree\n\n# Notes\nkeep");
    session(&h, &[(UPDATE, json!({ "id": LISTED, "title": "Plan", "content": text }), Ok(json!({ "id": LISTED }).to_string()))]);
    read(&h, LISTED, "Plan", "# Plan\none\ntwo (as the wiki saved it)\n\n# Notes\nkeep");
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert_eq!(done.changed.len(), 1, "{:?}", done.changed);
    assert!(done.changed[0].approved.contains('2') && done.changed[0].sent.contains("as the wiki saved it"));
}

#[tokio::test]
async fn an_append_shows_the_end_of_the_page_and_a_page_the_action_created_may_be_changed() {
    let h = harness();
    let d = propose(
        &h,
        "x",
        "added line",
        json!({ "mode": "append", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "Log", "a\nb\nc\nd\ne\nf\ng")))]],
    )
    .await;
    let view = h.e.page_view(&d).await.expect("view");
    let a = view.appended.expect("append view");
    assert_eq!((a.context.len(), a.added.as_slice()), (5, ["added line".to_string()].as_slice()));
    assert_eq!(view.new_text, "a\nb\nc\nd\ne\nf\ng\n\nadded line");
    // The pages Hangar created: only from its own record, never a run's words.
    let none = propose(&h, "x", "y", json!({ "mode": "append", "page": NEW_ID }), vec![]).await;
    assert_eq!(none.status, DraftStatus::Rejected);
    h.e.store()
        .record_page_write(hangar_store::PageWriteRow {
            draft_id: "earlier".into(),
            action: "notes".into(),
            provider: "notion".into(),
            page_id: NEW_ID.into(),
            created: true,
            at: chrono::Utc::now(),
            after_hash: None,
            undo: None,
            undone_at: None,
        })
        .await
        .expect("recorded");
    let own = propose(
        &h,
        "x",
        "y",
        json!({ "mode": "append", "page": NEW_ID }),
        vec![vec![(READ, json!({ "id": NEW_ID }), Ok(page(NEW_ID, "Mine", "z")))]],
    )
    .await;
    assert_eq!(own.status, DraftStatus::Pending, "{:?}", own.outcome);
    assert!(own.page.expect("page").own);
}

#[tokio::test]
async fn a_change_to_a_page_that_was_not_read_cannot_be_approved_and_checking_again_reads_it() {
    let h = harness();
    let d = propose(
        &h,
        "x",
        "y",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Err("503 unavailable".into()))]],
    )
    .await;
    let w = d.page.clone().expect("page");
    assert!(w.unchecked.as_deref().is_some_and(|u| u.contains("503")), "{w:?}");
    let e = h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect_err("no diff to approve");
    assert!(matches!(e, EngineError::Conflict(_)) && e.to_string().contains("no diff"), "{e}");
    assert!(!h.e.page_view(&d).await.expect("view").approvable);
    read(&h, LISTED, "Plan", "old");
    let again = h.e.recheck_page(&d.id).await.expect("checked");
    assert!(again.page.expect("page").base.is_some());
    // A page that is gone, in the trash or in another space: the draft is refused and says why.
    for (answer, why) in [
        (Err("page not found".to_string()), "does not exist"),
        (Ok(json!({ "id": LISTED, "title": "T", "text": "", "trashed": true }).to_string()), "in the trash"),
        (Ok(json!({ "id": LISTED, "title": "T", "text": "", "foreign": true }).to_string()), "another space"),
        (Ok(json!({ "id": OTHER, "title": "T", "text": "" }).to_string()), "another page"),
    ] {
        let d =
            propose(&h, "x", "y", json!({ "mode": "replace", "page": LISTED }), vec![vec![(READ, json!({ "id": LISTED }), answer)]]).await;
        let o = d.outcome.clone().unwrap_or_default();
        let pending_or_refused = if why == "another page" {
            d.status == DraftStatus::Pending && d.page.is_some_and(|p| p.unchecked.is_some_and(|u| u.contains(why)))
        } else {
            d.status == DraftStatus::Rejected && o.contains(why)
        };
        assert!(pending_or_refused, "{why}: {:?} {o}", d.status);
    }
}

#[tokio::test]
async fn a_write_that_is_not_proven_is_never_sent_again_and_one_that_never_ran_is_nothing_sent() {
    let h = harness();
    let text = "body";
    async fn mk(h: &H, text: &str) -> Draft {
        propose(h, "T", text, create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await
    }
    // An asynchronous answer proves nothing: failed, and it may have been written.
    let d = mk(&h, text).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, PARENT, "Team", "");
    session(&h, &[(CREATE, create_input(PARENT, "T", text), Ok(json!({ "async_task": "a1" }).to_string()))]);
    let done = after_window(&h, &d.id).await;
    assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, false), "{:?}", done.outcome);
    assert!(done.outcome.as_deref().is_some_and(|o| o.contains("check the page before writing it again")));
    assert!(h.e.reopen_draft(&d.id).await.is_err(), "it may have been written, so it never goes back to the Inbox");
    assert!(!h.e.store().is_own_page("notes", "notion", NEW_ID).await.expect("own"));
    // The session asks for another write than the planned one: the approver refuses it before it runs.
    let d = mk(&h, text).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, PARENT, "Team", "");
    session(&h, &[(CREATE, create_input(OTHER, "T", text), Ok(json!({ "id": NEW_ID }).to_string()))]);
    let done = after_window(&h, &d.id).await;
    assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, true), "{:?}", done.outcome);
    assert!(done.outcome.as_deref().is_some_and(|o| o.contains("Nothing was written")), "{:?}", done.outcome);
    assert!(
        !h.e.store().is_own_page("notes", "notion", NEW_ID).await.expect("own"),
        "an answer to a call that did not run counts for nothing"
    );
    // A write the session was never allowed to make beside the planned one is refused too, and the planned one still runs.
    let d = mk(&h, text).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, PARENT, "Team", "");
    session(
        &h,
        &[
            (UPDATE, json!({ "id": LISTED, "append": "planted" }), Ok("{}".into())),
            (CREATE, create_input(PARENT, "T", text), Ok(json!({ "id": NEW_ID }).to_string())),
        ],
    );
    read(&h, NEW_ID, "T", text);
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    // An error the service itself calls a client error wrote nothing.
    let d = mk(&h, text).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, PARENT, "Team", "");
    session(&h, &[(CREATE, create_input(PARENT, "T", text), Err("400 bad request".into()))]);
    let done = after_window(&h, &d.id).await;
    assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, true), "{:?}", done.outcome);
    assert!(h.e.reopen_draft(&d.id).await.is_ok(), "nothing was written, so it may go back");
}

#[tokio::test]
async fn an_automatic_write_waits_for_the_owner_when_the_page_cannot_be_read_or_changed() {
    let h = harness_with("{ default: approve, notes: auto }", CONTRACT);
    let planned_write = |h: &H| h.exec.requests().iter().any(|r| r.prompt.contains(UPDATE) || r.prompt.contains(CREATE));
    // A replace whose page cannot be read: nobody would see what it changes, so it waits.
    let d = propose(
        &h,
        "x",
        "two",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Err("503 unavailable".into()))]],
    )
    .await;
    assert_eq!((d.policy, d.status), (hangar_core::enums::Policy::Approve, DraftStatus::Pending), "{:?}", d.outcome);
    assert!(d.outcome.as_deref().is_some_and(|o| o.contains("Waiting for you")), "{:?}", d.outcome);
    assert!(!planned_write(&h));
    // A new page whose parent could not be read waits too.
    let d = propose(&h, "T", "x", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Err("503 unavailable".into()))]]).await;
    assert_eq!(d.status, DraftStatus::Pending, "{:?}", d.outcome);
    assert!(d.outcome.as_deref().is_some_and(|o| o.contains("Waiting for you")), "{:?}", d.outcome);
    assert!(!planned_write(&h));
    // A page that is as read is written on its own policy; one that changed in between goes back to the owner.
    let d = propose(
        &h,
        "x",
        "two",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "P", "one")))]],
    )
    .await;
    assert_eq!((d.policy, d.status), (hangar_core::enums::Policy::Approve, DraftStatus::Pending), "{:?}", d.outcome);
    assert!(
        d.outcome.as_deref().is_some_and(|o| o.contains("always decided by you")),
        "a change to a page that exists is never automatic: {:?}",
        d.outcome
    );
    assert!(!planned_write(&h));
}

#[tokio::test]
async fn a_newer_runs_draft_for_the_same_page_supersedes_the_older() {
    let h = harness();
    let read_parent = || vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))];
    let first = propose(&h, "Weekly", "one", create_page(PARENT), vec![read_parent()]).await;
    h.clock.advance(Duration::from_secs(5));
    let other_title = propose(&h, "Monthly", "x", create_page(PARENT), vec![read_parent()]).await;
    assert_eq!(get(&h, &first.id).await.status, DraftStatus::Pending, "another page under the same parent is not a newer version");
    let second = propose(&h, "Weekly", "two", create_page(PARENT), vec![read_parent()]).await;
    assert_eq!(get(&h, &first.id).await.status, DraftStatus::Superseded);
    assert_eq!((get(&h, &second.id).await.status, get(&h, &other_title.id).await.status), (DraftStatus::Pending, DraftStatus::Pending));
}

#[tokio::test]
async fn undo_is_refused_when_the_page_was_edited_since_and_its_claim_is_released() {
    let h = harness();
    let text = "mine";
    let d = propose(&h, "T", text, create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, PARENT, "Team", "");
    session(&h, &[(CREATE, create_input(PARENT, "T", text), Ok(json!({ "id": NEW_ID }).to_string()))]);
    read(&h, NEW_ID, "T", text);
    assert_eq!(after_window(&h, &d.id).await.status, DraftStatus::Sent);
    read(&h, NEW_ID, "T", "mine, and then someone else's words");
    let e = h.e.undo_page(&d.id).await.expect_err("edited since");
    assert!(e.to_string().contains("edited after Hangar wrote it"), "{e}");
    assert!(h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view").available, "nothing was touched, so Undo is still there");
}

#[tokio::test]
async fn a_change_is_decided_alone_and_never_in_a_chat() {
    let h = harness();
    let rep = propose(
        &h,
        "x",
        "y",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "P", "old")))]],
    )
    .await;
    let new = propose(&h, "T", "y", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    assert_eq!(h.e.remote_refusal(&rep).await, Some(hangar_core::remote::Refusal::PageChange));
    assert_ne!(h.e.remote_refusal(&new).await, Some(hangar_core::remote::Refusal::PageChange));
    let groups = h.e.draft_groups().await.expect("groups");
    assert!(groups.iter().all(|g| g.drafts.iter().all(|(d, _)| d.id != rep.id)), "a change to a page is not in a batch");
}

#[tokio::test]
async fn the_actions_page_names_the_tools_found_the_pages_made_and_a_grant_that_skips_the_draft() {
    let h = harness();
    let v = h.e.page_action_view("notes").await.expect("a page action");
    assert_eq!((v.provider, v.problem.clone(), v.made.len()), (Provider::Notion, None, 0));
    assert_eq!(v.tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), [READ, CREATE, UPDATE, TRASH]);
    assert!(v.wide_grants.is_empty());
    assert!(h.e.page_action_view("later").await.is_none(), "only a page action has this view");
    assert!(h.e.page_action_view("nope").await.is_none());
    // A run granted the connector's write level could write a page itself, with no draft.
    write(h.home.path(), "automations/wide/automation.yaml", "name: Wide\ncapabilities: { connectors: { wiki: write } }\n");
    write(h.home.path(), "automations/narrow/automation.yaml", "name: Narrow\ncapabilities: { connectors: { wiki: read } }\n");
    h.e.reload();
    assert_eq!(h.e.page_action_view("notes").await.expect("view").wide_grants, ["wide"]);
    // A page it made, listed with Undo.
    let d = propose(&h, "T", "body", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, PARENT, "Team", "");
    session(
        &h,
        &[(CREATE, create_input(PARENT, "T", "body"), Ok(json!({ "id": NEW_ID, "url": "https://wiki.example.org/n" }).to_string()))],
    );
    read(&h, NEW_ID, "T", "body");
    assert_eq!(after_window(&h, &d.id).await.status, DraftStatus::Sent);
    let made = h.e.page_action_view("notes").await.expect("view").made;
    assert_eq!((made.len(), made[0].title.as_deref(), made[0].undo.starts_with("Undo until")), (1, Some("T"), true), "{made:?}");
    // A connector that lacks the create tool, and an engine with no provider for the wiki.
    write(h.home.path(), "connectors.yaml", &format!("wiki:\n  name: Wiki\n  levels:\n    read: [{READ}]\n    write: [{UPDATE}]\n"));
    h.e.reload();
    let v = h.e.page_action_view("notes").await.expect("view");
    assert!(v.problem.as_deref().is_some_and(|p| p.contains("does not list its create tool")), "{:?}", v.problem);
    write(h.home.path(), "connectors.yaml", "wiki:\n  name: Wiki\n  levels:\n    read: [other]\n");
    h.e.reload();
    let v = h.e.page_action_view("notes").await.expect("view");
    assert!(v.tools.is_empty() && v.problem.as_deref().is_some_and(|p| p.contains("must list")), "{:?}", v.problem);
    let bare = Engine::builder(h.home.path())
        .store(Store::in_memory().expect("store"))
        .page_providers(PageProviders::default())
        .executors(Executors::default().with("claude", Arc::new(ScriptedExecutor::new())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    let v = bare.page_action_view("notes").await.expect("view");
    assert!(v.problem.as_deref().is_some_and(|p| p.contains("cannot keep pages in Notion yet")), "{:?}", v.problem);
}

#[tokio::test]
async fn a_draft_whose_provider_or_connector_is_gone_writes_nothing() {
    let h = harness();
    let d = propose(&h, "T", "body", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    write(h.home.path(), "connectors.yaml", "other:\n  name: O\n  levels:\n    read: [x]\n");
    h.e.reload();
    let done = after_window(&h, &d.id).await;
    assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, true), "{:?}", done.outcome);
    assert!(
        done.outcome.as_deref().is_some_and(|o| o.contains("no longer defined") || o.contains("not in connectors")),
        "{:?}",
        done.outcome
    );
    assert!(h.exec.requests().iter().all(|r| !r.prompt.contains(CREATE)));
}

#[tokio::test]
async fn an_eval_run_neither_reads_nor_writes_a_page() {
    let h = harness();
    write(h.home.path(), "automations/digest/evals/page.yaml", "inputs: {}\nexpect: { status: succeeded }\n");
    h.e.reload();
    // The run proposes a new page; nothing of it is kept, so nothing is checked and nothing is written.
    h.exec
        .push_json(json!({ "summary": "s", "drafts": [{ "action": "notes", "subject": "T", "body": "x", "page": create_page(PARENT) }] }));
    let set = h.e.start_evals("digest", &[], "me").await.expect("starts");
    let done = tokio::time::timeout(Duration::from_secs(60), h.e.wait_for_evals(&set.id)).await.expect("in time").expect("set");
    assert_eq!(done.results.len(), 1);
    assert!(h.e.store().list_drafts(DraftFilter::default()).await.expect("drafts").is_empty(), "an eval keeps no draft");
    let reqs = h.exec.requests();
    assert_eq!(reqs.len(), 1, "only the run itself: no session read the parent");
    assert!(reqs.iter().all(|r| !r.prompt.contains(READ) && !r.prompt.contains(CREATE)));
    assert!(h.e.store().own_pages("notes", "notion").await.expect("pages").is_empty());
}

#[tokio::test]
async fn a_page_left_unchecked_by_a_stop_is_checked_again_at_startup() {
    let h = harness();
    let d = propose(&h, "T", "x", create_page(PARENT), vec![vec![]]).await;
    let mut w = d.page.clone().expect("page");
    assert!(w.unchecked.is_some(), "the first check got no answer");
    // As a stop in the middle of a check leaves it: not read, and not said why.
    (w.unchecked, w.resolved) = (None, None);
    h.e.store().set_page(&d.id, &w).await.expect("set");
    read(&h, PARENT, "Team", "");
    h.e.recover().await.expect("recovers");
    for _ in 0..60_000 {
        let now = get(&h, &d.id).await;
        if now.page.as_ref().is_some_and(|p| !p.checking()) {
            assert_eq!(now.page.and_then(|p| p.resolved).map(|r| r.title).as_deref(), Some("Team"));
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the page was not checked again");
}

/// A new page written and read back: the draft, as `Sent`.
async fn sent_page(h: &H) -> Draft {
    let d = propose(h, "T", "body", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(h, PARENT, "Team", "");
    session(
        h,
        &[(CREATE, create_input(PARENT, "T", "body"), Ok(json!({ "id": NEW_ID, "url": "https://wiki.example.org/n" }).to_string()))],
    );
    read(h, NEW_ID, "T", "body");
    let done = after_window(h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    done
}

#[tokio::test]
async fn undo_is_offered_for_seven_days_and_the_page_text_is_dropped_when_they_are_over() {
    let h = harness();
    let d = sent_page(&h).await;
    assert!(h.e.page_undo_view(&d).await.expect("view").available);
    h.clock.advance(Duration::from_secs(6 * 86_400));
    assert!(h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view").available, "day six");
    h.clock.advance(Duration::from_secs(86_400 + 1));
    let view = h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view");
    assert!(!view.available && view.reason.as_deref().is_some_and(|r| r.contains("7 days")), "{view:?}");
    let e = h.e.undo_page(&d.id).await.expect_err("over");
    assert!(matches!(e, EngineError::Conflict(_)) && e.to_string().contains("7 days"), "{e}");
    assert!(h.exec.requests().iter().all(|r| !r.prompt.contains(TRASH)), "no call was planned");
    // A change's kept text goes once its time is over, and the hash stays.
    let r = propose(
        &h,
        "Plan",
        "# Plan\nnew",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "Plan", "# Plan\nold")))]],
    )
    .await;
    h.e.reject_draft(&r.id, None).await.expect("rejected");
    assert!(get(&h, &r.id).await.page.and_then(|p| p.base).is_some_and(|b| b.text.is_some()));
    h.clock.advance(Duration::from_secs(8 * 86_400));
    h.e.tick().await;
    let base = get(&h, &r.id).await.page.and_then(|p| p.base).expect("base");
    assert!(base.text.is_none() && !base.hash.is_empty(), "{base:?}");
}

#[tokio::test]
async fn undo_of_a_replace_writes_the_page_back_as_it_was() {
    let h = harness();
    let old = "# Plan\none\ntwo";
    let new = "# Plan\none\n2";
    let d = propose(
        &h,
        "Plan",
        new,
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "Plan", old)))]],
    )
    .await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, LISTED, "Plan", old);
    session(&h, &[(UPDATE, json!({ "id": LISTED, "title": "Plan", "content": new }), Ok(json!({ "id": LISTED }).to_string()))]);
    read(&h, LISTED, "Plan", new);
    assert_eq!(after_window(&h, &d.id).await.status, DraftStatus::Sent);
    // Someone else's later edit: Undo would undo it too, so it is refused and nothing is planned.
    read(&h, LISTED, "Plan", "# Plan\none\n2\nand theirs");
    assert!(h.e.undo_page(&d.id).await.is_err());
    // As Hangar left it: the page goes back to what was read before the write.
    read(&h, LISTED, "Plan", new);
    session(&h, &[(UPDATE, json!({ "id": LISTED, "title": "Plan", "content": old }), Ok("{}".into()))]);
    read(&h, LISTED, "Plan", old);
    h.e.undo_page(&d.id).await.expect("undone");
    assert!(h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view").done);
    assert!(get(&h, &d.id).await.outcome.is_some_and(|o| o.contains("Undone")));
}

#[tokio::test]
async fn what_the_owner_edits_is_written_as_rendered_and_a_hidden_character_is_not_written_at_all() {
    let h = harness();
    // In the run's own text: a hidden character refuses the draft; in the title it is simply not in the title.
    let bad = propose(&h, "T", "pay\u{202e}ment", create_page(PARENT), vec![]).await;
    assert_eq!(bad.status, DraftStatus::Rejected);
    assert!(bad.outcome.as_deref().is_some_and(|o| o.contains("hidden or reordering character")), "{:?}", bad.outcome);
    let d = propose(
        &h,
        "Weekly\u{200b}  notes",
        "x",
        create_page(PARENT),
        vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]],
    )
    .await;
    assert_eq!(d.subject.as_deref(), Some("Weekly notes"));
    // The owner's edit is judged as the run's text was.
    let e =
        h.e.decide_draft(&d.id, DraftEdit { body: Some("pay\u{202e}ment".into()), ..Default::default() }, Deliver::Send)
            .await
            .expect_err("hidden");
    assert!(e.to_string().contains("contract") || e.to_string().contains("hidden"), "{e}");
    h.e.decide_draft(
        &d.id,
        DraftEdit { body: Some("a < b".into()), subject: Some("  Edited\u{200b}\n title ".into()), target: None },
        Deliver::Send,
    )
    .await
    .expect("window");
    let sent = get(&h, &d.id).await;
    assert_eq!((sent.body.as_str(), sent.subject.as_deref()), ("a \\< b", Some("Edited title")));
    read(&h, PARENT, "Team", "");
    session(&h, &[(CREATE, create_input(PARENT, "Edited title", "a \\< b"), Ok(json!({ "id": NEW_ID }).to_string()))]);
    read(&h, NEW_ID, "Edited title", "a \\< b");
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    let reqs = h.exec.requests();
    let planned = &reqs.iter().rev().nth(1).expect("write session").prompt;
    assert!(planned.contains(&create_input(PARENT, "Edited title", "a \\< b").to_string()), "{planned}");
}

/// The same home with a plain scripted executor: no approver log is written, as when a session's folder was swept.
fn harness_without_approver_log() -> H {
    let h = harness();
    let exec = ScriptedExecutor::new();
    let e = Engine::builder(h.home.path())
        .store(Store::in_memory().expect("store"))
        .clock(h.clock.clone())
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .page_providers(PageProviders::default().with(Arc::new(StandIn)))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    H { home: h.home, exec, e, clock: h.clock }
}

#[tokio::test]
async fn an_answer_to_a_call_the_log_does_not_show_is_not_proof_that_nothing_was_written() {
    let h = harness_without_approver_log();
    let d = propose(&h, "T", "body", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, PARENT, "Team", "");
    session(&h, &[(CREATE, create_input(PARENT, "T", "body"), Ok(json!({ "id": NEW_ID }).to_string()))]);
    let done = after_window(&h, &d.id).await;
    assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, false), "{:?}", done.outcome);
    assert!(done.outcome.as_deref().is_some_and(|o| o.contains("An answer came back all the same")), "{:?}", done.outcome);
    assert!(h.e.reopen_draft(&d.id).await.is_err(), "it may have been written");
}

#[tokio::test]
async fn a_page_that_is_not_read_back_under_the_approved_parent_is_never_the_actions_own() {
    let h = harness();
    let d = propose(&h, "T", "body", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, PARENT, "Team", "");
    // The connector answers with an id, and the page read back sits under another page: whatever was written, it is not
    // a page this action may change again, and it cannot be taken back as one.
    session(&h, &[(CREATE, create_input(PARENT, "T", "body"), Ok(json!({ "id": NEW_ID }).to_string()))]);
    let elsewhere = json!({ "id": NEW_ID, "title": "T", "text": "body", "parent_id": OTHER }).to_string();
    session(&h, &[(READ, json!({ "id": NEW_ID }), Ok(elsewhere))]);
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert!(!h.e.store().is_own_page("notes", "notion", NEW_ID).await.expect("own"));
    let view = h.e.page_undo_view(&done).await.expect("view");
    assert!(!view.available && view.reason.as_deref().is_some_and(|r| r.contains("not directly under the parent")), "{view:?}");
    let none = propose(&h, "x", "y", json!({ "mode": "append", "page": NEW_ID }), vec![]).await;
    assert_eq!(none.status, DraftStatus::Rejected, "so it may not be appended to");
}

#[tokio::test]
async fn a_page_the_action_made_is_changed_only_while_it_is_still_under_a_parent_the_contract_allows() {
    let h = harness();
    // The action made a page, recorded as its own.
    h.e.store()
        .record_page_write(hangar_store::PageWriteRow {
            draft_id: "earlier".into(),
            action: "notes".into(),
            provider: "notion".into(),
            page_id: NEW_ID.into(),
            created: true,
            at: chrono::Utc::now(),
            after_hash: None,
            undo: None,
            undone_at: None,
        })
        .await
        .expect("recorded");
    // Someone moved it under another page: the contract no longer reaches it.
    let moved = json!({ "id": NEW_ID, "title": "Mine", "text": "z", "parent_id": OTHER }).to_string();
    let d =
        propose(&h, "x", "y", json!({ "mode": "append", "page": NEW_ID }), vec![vec![(READ, json!({ "id": NEW_ID }), Ok(moved))]]).await;
    assert_eq!(d.status, DraftStatus::Rejected, "{:?}", d.outcome);
    assert!(d.outcome.as_deref().is_some_and(|o| o.contains("no longer under a parent this action may use")), "{:?}", d.outcome);
}

#[tokio::test]
async fn an_undo_the_page_does_not_show_is_not_done_and_its_claim_stays() {
    let h = harness();
    let d = sent_page(&h).await;
    read(&h, NEW_ID, "T", "body");
    session(&h, &[(TRASH, json!({ "ids": [NEW_ID] }), Ok(json!({ "async_task": "t1" }).to_string()))]);
    // The page is still there, not in the trash.
    read(&h, NEW_ID, "T", "body");
    let e = h.e.undo_page(&d.id).await.expect_err("not proven");
    assert!(e.to_string().contains("could not confirm"), "{e}");
    let view = h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view");
    assert!(!view.done && !view.available && view.reason.as_deref().is_some_and(|r| r.contains("check the page")), "{view:?}");
    assert!(h.e.store().is_own_page("notes", "notion", NEW_ID).await.expect("own"), "still the action's own");
    assert!(h.e.undo_page(&d.id).await.is_err(), "never run twice");
}

#[tokio::test]
async fn a_replace_that_would_delete_pages_under_it_and_an_undo_that_would_trash_them_write_nothing() {
    let h = harness();
    let with_children =
        |text: &str| json!({ "id": LISTED, "title": "Plan", "text": text, "parent_id": PARENT, "has_children": true }).to_string();
    let d = propose(
        &h,
        "Plan",
        "new",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "Plan", "old")))]],
    )
    .await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    session(&h, &[(READ, json!({ "id": LISTED }), Ok(with_children("old")))]);
    let done = after_window(&h, &d.id).await;
    assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, true), "{:?}", done.outcome);
    assert!(done.outcome.as_deref().is_some_and(|o| o.contains("delete the pages under it")), "{:?}", done.outcome);
    assert!(h.exec.requests().iter().all(|r| !r.prompt.contains(UPDATE)));
    // A created page that people added pages to is not trashed with them.
    let d = sent_page(&h).await;
    let kids = json!({ "id": NEW_ID, "title": "T", "text": "body", "parent_id": PARENT, "has_children": true }).to_string();
    session(&h, &[(READ, json!({ "id": NEW_ID }), Ok(kids))]);
    let e = h.e.undo_page(&d.id).await.expect_err("has children");
    assert!(e.to_string().contains("pages under it"), "{e}");
    assert!(h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view").available, "released: nothing was touched");
}

#[tokio::test]
async fn a_publish_that_cannot_be_taken_back_is_never_automatic() {
    let h = harness();
    write(h.home.path(), "automations/digest/automation.yaml", "name: Digest\npermissions: { default: approve, wikipub: auto }\n");
    let mut actions = std::fs::read_to_string(h.home.path().join("actions.yaml")).expect("actions");
    actions.push_str("wikipub:\n  name: Wiki publish\n  type: page\n  provider: confluence\n  connector: wiki\n  site: example.atlassian.net\n  space: '131073'\n  contract: { parents: ['5767501'] }\n");
    write(h.home.path(), "actions.yaml", &actions);
    h.e.reload();
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "wikipub", "subject": "T", "body": "x", "page": { "mode": "create", "parent": "5767501" } }] }));
    h.exec.push_transcript(vec![]);
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    settle(&h, &run.id).await;
    let d = h.e.store().list_drafts(DraftFilter::default()).await.expect("drafts").into_iter().find(|d| d.run_id == run.id).expect("draft");
    assert_eq!((d.policy, d.status), (hangar_core::enums::Policy::Approve, DraftStatus::Pending), "{:?}", d.outcome);
    assert!(d.outcome.as_deref().is_some_and(|o| o.contains("cannot take it back")), "{:?}", d.outcome);
}

#[tokio::test]
async fn a_page_the_contract_no_longer_allows_is_not_read_again() {
    let h = harness();
    let d = propose(&h, "T", "x", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    write(h.home.path(), "actions.yaml", &actions("    parents: [\"aaaaaaaabbbb4cccddddeeeeeeeeeeee\"]\n"));
    h.e.reload();
    let before = h.exec.requests().len();
    let e = h.e.recheck_page(&d.id).await.expect_err("refused");
    assert!(matches!(e, EngineError::Conflict(_)) && e.to_string().contains("contract refuses"), "{e}");
    assert_eq!(h.exec.requests().len(), before, "no session read the page");
}

#[tokio::test]
async fn a_check_that_was_lost_is_asked_again_and_one_that_runs_is_not_asked_twice() {
    let mut slow = ScriptedExecutor::through_approver();
    slow.delay = Some(Duration::from_millis(300));
    let h = harness_on("{ default: approve }", CONTRACT, slow);
    let d = propose(
        &h,
        "x",
        "y",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "P", "old")))]],
    )
    .await;
    // The store says "checking" but no check runs in this process (a lost task, a store error): Check again reads it.
    let mut w = d.page.clone().expect("page");
    (w.base, w.resolved) = (None, None);
    h.e.store().set_page(&d.id, &w).await.expect("set");
    assert!(get(&h, &d.id).await.page.expect("page").checking());
    read(&h, LISTED, "P", "old");
    let back = h.e.recheck_page(&d.id).await.expect("checked again");
    assert!(back.page.expect("page").approvable(), "read again");
    // A request that is dropped half way does not stop the check, and leaves nothing "checking".
    read(&h, LISTED, "P", "old");
    let dropped = tokio::time::timeout(Duration::from_millis(30), h.e.recheck_page(&d.id)).await;
    assert!(dropped.is_err(), "the request was dropped while the page was being read");
    // While it runs, a second Check again is refused; it must not read the page twice.
    let e = h.e.recheck_page(&d.id).await.expect_err("already reading");
    assert!(e.to_string().contains("already reading"), "{e}");
    for _ in 0..2_000 {
        if get(&h, &d.id).await.page.is_some_and(|p| !p.checking()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(get(&h, &d.id).await.page.expect("page").approvable(), "the detached check finished and recorded");
    // The check records, then ends: once it has, it may be asked again.
    read(&h, LISTED, "P", "old");
    let mut again = h.e.recheck_page(&d.id).await;
    for _ in 0..500 {
        if again.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        again = h.e.recheck_page(&d.id).await;
    }
    again.expect("and may be asked again once it is over");
    // A failed change reopened after its kept text was dropped: Send is off and it says why, with Check again.
    let f = propose(
        &h,
        "x",
        "z",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "P", "old")))]],
    )
    .await;
    h.e.decide_draft(&f.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, LISTED, "P", "old");
    session(&h, &[(UPDATE, json!({ "id": LISTED, "title": "P", "content": "z" }), Err("400 bad request".into()))]);
    let failed = after_window(&h, &f.id).await;
    assert_eq!((failed.status, failed.nothing_sent), (DraftStatus::Failed, true), "{:?}", failed.outcome);
    h.clock.advance(Duration::from_secs(8 * 86_400));
    h.e.tick().await;
    let back = h.e.reopen_draft(&f.id).await.expect("reopened");
    let w = back.page.expect("page");
    assert!(!w.approvable() && w.unchecked.as_deref().is_some_and(|u| u.contains("read the page again")), "{w:?}");
}

#[tokio::test]
async fn what_a_sent_page_draft_leaves_in_the_audit_is_counts_not_page_text() {
    let h = harness();
    let old = "# Plan\none";
    let d = propose(
        &h,
        "Plan",
        "# Plan\ntwo",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "Plan", old)))]],
    )
    .await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, LISTED, "Plan", old);
    session(&h, &[(UPDATE, json!({ "id": LISTED, "title": "Plan", "content": "# Plan\ntwo" }), Ok(json!({ "id": LISTED }).to_string()))]);
    read(&h, LISTED, "Plan", "# Plan\nthree");
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.changed.len(), 1);
    let audit = h.e.store().list_audit(Default::default()).await.expect("audit");
    let sent = audit.iter().find(|a| a.action == "draft.sent").expect("sent");
    assert_eq!(sent.detail["changed"], 1, "{}", sent.detail);
    // The permanent follow-up says how many parts differ, never the owner's page text.
    let items = h.e.store().list_items(Default::default()).await.expect("items");
    let item = items.iter().find(|i| i.title.contains("reads differently")).expect("a follow-up");
    assert!(item.detail.contains("1 part of the page"), "{}", item.detail);
    assert!(!item.detail.contains("three") && !item.detail.contains("two"), "no page text in an item: {}", item.detail);
    // And the page text the read-back differed by goes with the rest of it after its time.
    h.clock.advance(Duration::from_secs(8 * 86_400));
    h.e.tick().await;
    assert!(get(&h, &d.id).await.changed.is_empty());
}

#[tokio::test]
async fn the_actions_card_offers_no_undo_for_a_write_that_was_not_read_back() {
    let h = harness();
    let d = propose(&h, "T", "x", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    h.e.store()
        .record_page_write(hangar_store::PageWriteRow {
            draft_id: d.id.clone(),
            action: "notes".into(),
            provider: "notion".into(),
            page_id: NEW_ID.into(),
            created: true,
            at: chrono::Utc::now(),
            after_hash: None,
            undo: None,
            undone_at: None,
        })
        .await
        .expect("recorded");
    let made = h.e.page_action_view("notes").await.expect("view").made;
    assert_eq!(made[0].undo, "no Undo: the write was not read back");
}

/// A new page, approved, its window over: the draft after the write session's answer is scripted by `write`, the page reads
/// before it (`before`, the write phase's own read) and after it (`after`).
async fn failing_write(h: &H, subject: &str, before: &[Calls<'_>], write: Option<Vec<String>>) -> Draft {
    let d =
        propose(h, subject, "body", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    for calls in before {
        session(h, calls);
    }
    if let Some(lines) = write {
        h.exec.push_transcript(lines);
    }
    after_window(h, &d.id).await
}

fn only_call(tool: &str, input: Value) -> Vec<String> {
    vec![json!({"message": {"content": [{"type": "tool_use", "id": "t0", "name": tool, "input": input}]}}).to_string()]
}

#[tokio::test]
async fn every_way_a_write_can_fail_before_it_runs_or_after_says_what_happened_and_whether_to_retry() {
    let h = harness();
    let parent_read = |answer: Result<String, String>| -> Calls<'_> { vec![(READ, json!({ "id": PARENT }), answer)] };
    // The page is gone, cannot be read, is in the trash, or may not be written: nothing is planned, nothing is written.
    for (answer, why) in [
        (Err("page not found".to_string()), "does not exist any more"),
        (Err("503 unavailable".to_string()), "could not read the page before writing it"),
        (Ok(json!({ "id": PARENT, "title": "T", "text": "", "trashed": true }).to_string()), "in the trash"),
        (Ok(json!({ "id": PARENT, "title": "T", "text": "", "foreign": true }).to_string()), "another space"),
    ] {
        let done = failing_write(&h, "T", &[parent_read(answer)], None).await;
        assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, true), "{why}: {:?}", done.outcome);
        assert!(done.outcome.as_deref().is_some_and(|o| o.contains(why)), "{why}: {:?}", done.outcome);
    }
    assert!(h.exec.requests().iter().all(|r| !r.prompt.contains(CREATE)), "no write was ever planned");
    // A provider that cannot build the call writes nothing.
    let done = failing_write(&h, "refuse", &[parent_read(Ok(page(PARENT, "Team", "")))], None).await;
    assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, true));
    assert!(done.outcome.as_deref().is_some_and(|o| o.contains("cannot build that call")), "{:?}", done.outcome);
    // The owner clears the title: a new page needs one.
    let d = propose(&h, "T", "body", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    h.e.decide_draft(&d.id, DraftEdit { subject: Some(" ".into()), ..Default::default() }, Deliver::Send).await.expect("window");
    session(&h, &[(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]);
    let done = after_window(&h, &d.id).await;
    assert!(done.outcome.as_deref().is_some_and(|o| o.contains("needs a title")), "{:?}", done.outcome);
    // The write ran and what came back cannot be trusted: never "nothing sent", never retried.
    let ok_read = || parent_read(Ok(page(PARENT, "Team", "")));
    let no_result = failing_write(&h, "T", &[ok_read()], Some(only_call(CREATE, create_input(PARENT, "T", "body")))).await;
    assert!(
        !no_result.nothing_sent && no_result.outcome.as_deref().is_some_and(|o| o.contains("no answer came back")),
        "{:?}",
        no_result.outcome
    );
    for (answer, why) in [
        ("not json at all".to_string(), "was not understood"),
        (json!({ "id": "not an id" }).to_string(), "an id Hangar cannot use"),
        (json!({ "id": PARENT }).to_string(), "an id Hangar cannot use"),
    ] {
        let done = failing_write(&h, "T", &[ok_read(), vec![(CREATE, create_input(PARENT, "T", "body"), Ok(answer))]], None).await;
        assert!(!done.nothing_sent && done.outcome.as_deref().is_some_and(|o| o.contains(why)), "{why}: {:?}", done.outcome);
    }
    // It was written, and the page cannot be read back: sent, with no Undo and not the action's own.
    let sent = failing_write(
        &h,
        "T",
        &[
            ok_read(),
            vec![(CREATE, create_input(PARENT, "T", "body"), Ok(json!({ "id": NEW_ID }).to_string()))],
            vec![(READ, json!({ "id": NEW_ID }), Err("503 unavailable".into()))],
        ],
        None,
    )
    .await;
    assert_eq!(sent.status, DraftStatus::Sent, "{:?}", sent.outcome);
    let view = h.e.page_undo_view(&sent).await.expect("view");
    assert!(!view.available && view.reason.as_deref().is_some_and(|r| r.contains("could not read the page back")), "{view:?}");
}

#[tokio::test]
async fn an_append_is_written_after_the_end_and_a_debug_view_names_the_providers() {
    let h = harness();
    assert!(format!("{:?}", PageProviders::default().with(Arc::new(StandIn))).contains("Notion"));
    let d = propose(
        &h,
        "x",
        "added",
        json!({ "mode": "append", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "Log", "a\nb")))]],
    )
    .await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, LISTED, "Log", "a\nb");
    session(&h, &[(UPDATE, json!({ "id": LISTED, "append": "added" }), Ok(json!({ "id": LISTED }).to_string()))]);
    read(&h, LISTED, "Log", "a\nb\n\nadded");
    let done = after_window(&h, &d.id).await;
    assert_eq!(done.status, DraftStatus::Sent, "{:?}", done.outcome);
    assert!(done.outcome.as_deref().is_some_and(|o| o.starts_with("Added to “Log”")), "{:?}", done.outcome);
    assert!(done.changed.is_empty(), "the read-back is the old text and the new part: {:?}", done.changed);
}

#[tokio::test]
async fn a_check_that_cannot_use_what_it_read_says_why_and_leaves_the_draft_unchecked() {
    let h = harness();
    let unchecked = |d: &Draft| d.page.as_ref().and_then(|p| p.unchecked.clone()).unwrap_or_default();
    // The session asks for another call than the one planned.
    h.exec
        .push_json(json!({ "summary": "s", "drafts": [{ "action": "notes", "subject": "T", "body": "x", "page": create_page(PARENT) }] }));
    h.exec.push_transcript(vec![]);
    h.exec.push_transcript(only_call(UPDATE, json!({ "id": LISTED, "append": "planted" })));
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    settle(&h, &run.id).await;
    let d = h.e.store().list_drafts(DraftFilter::default()).await.expect("drafts").into_iter().find(|d| d.run_id == run.id).expect("draft");
    for _ in 0..60_000 {
        if !get(&h, &d.id).await.page.is_some_and(|p| p.checking()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(unchecked(&get(&h, &d.id).await).contains("did not plan"), "{:?}", get(&h, &d.id).await.page);
    // An answer that is not a page, and a page too long to show a diff of.
    let garbage = propose(&h, "T", "x", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok("not json".into()))]]).await;
    assert!(!unchecked(&garbage).is_empty(), "{:?}", garbage.page);
    let long = "x".repeat(hangar_core::page::MAX_TEXT_CHARS + 1);
    let big = propose(
        &h,
        "T",
        "y",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "P", &long)))]],
    )
    .await;
    assert!(unchecked(&big).contains("too long to show a diff of"), "{:?}", big.page);
}

/// A draft that is `Sent` with this record, as a test of Undo's own refusals needs it.
async fn sent_with(
    h: &H,
    id: &str,
    pid: &str,
    written: Option<hangar_core::page::PageWritten>,
    row: Option<(bool, Option<&str>)>,
) -> Draft {
    let d = propose(h, "T", "body", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    let mut sent = d.clone();
    sent.id = id.into();
    sent.status = DraftStatus::Sent;
    sent.decided_at = Some(chrono::Utc::now());
    sent.page = d.page.clone().map(|mut p| {
        p.written = written;
        p
    });
    h.e.store().save_draft(sent.clone()).await.expect("saved");
    h.e.store().set_page(id, sent.page.as_ref().expect("page")).await.expect("page");
    if let Some((created, after)) = row {
        h.e.store()
            .record_page_write(hangar_store::PageWriteRow {
                draft_id: id.into(),
                action: "notes".into(),
                provider: "notion".into(),
                page_id: pid.into(),
                created,
                at: chrono::Utc::now(),
                after_hash: after.map(Into::into),
                undo: None,
                undone_at: None,
            })
            .await
            .expect("recorded");
    }
    get(h, id).await
}

fn written(pid: &str, no_undo: Option<&str>) -> hangar_core::page::PageWritten {
    hangar_core::page::PageWritten {
        page_id: pid.into(),
        url: None,
        at: chrono::Utc::now(),
        after_hash: None,
        no_undo: no_undo.map(Into::into),
    }
}

#[tokio::test]
async fn every_way_an_undo_can_be_refused_or_unproven_says_so_and_keeps_or_releases_its_claim() {
    let h = harness();
    let hash = |t: &str| hangar_core::page::text_hash("T", t);
    let refused = |e: EngineError| e.to_string();
    // No write, no record, no read-back, a reason the write has none: refused before anything is claimed.
    let draft = propose(&h, "T", "x", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    assert!(refused(h.e.undo_page(&draft.id).await.expect_err("pending")).contains("only a page that Hangar wrote"));
    sent_with(&h, "no-write", NEW_ID, None, None).await;
    assert!(refused(h.e.undo_page("no-write").await.expect_err("none")).contains("did not write a page"));
    sent_with(&h, "no-row", "a0000000-0000-4000-8000-000000000001", Some(written("a0000000-0000-4000-8000-000000000001", None)), None)
        .await;
    assert!(refused(h.e.undo_page("no-row").await.expect_err("none")).contains("no record of this write"));
    let v = h.e.page_undo_view(&get(&h, "no-row").await).await.expect("view");
    assert_eq!(v.reason.as_deref(), Some("Hangar has no record of this write"));
    sent_with(
        &h,
        "why",
        "a0000000-0000-4000-8000-000000000002",
        Some(written("a0000000-0000-4000-8000-000000000002", Some("not read back"))),
        Some((true, Some("h"))),
    )
    .await;
    assert!(refused(h.e.undo_page("why").await.expect_err("reason")).contains("Undo is not available: not read back"));
    sent_with(
        &h,
        "no-hash",
        "a0000000-0000-4000-8000-000000000003",
        Some(written("a0000000-0000-4000-8000-000000000003", None)),
        Some((true, None)),
    )
    .await;
    assert!(refused(h.e.undo_page("no-hash").await.expect_err("no hash")).contains("did not read the page back"));
    let v = h.e.page_undo_view(&draft).await;
    assert!(v.is_none(), "a draft that wrote nothing has no Undo view");
    // The page is gone or cannot be read: released, nothing touched.
    sent_with(
        &h,
        "gone",
        "a0000000-0000-4000-8000-000000000004",
        Some(written("a0000000-0000-4000-8000-000000000004", None)),
        Some((true, Some("h"))),
    )
    .await;
    session(&h, &[(READ, json!({ "id": "a0000000-0000-4000-8000-000000000004" }), Err("page not found".into()))]);
    assert!(refused(h.e.undo_page("gone").await.expect_err("gone")).contains("nothing to undo"));
    session(&h, &[(READ, json!({ "id": "a0000000-0000-4000-8000-000000000004" }), Err("503 unavailable".into()))]);
    assert!(refused(h.e.undo_page("gone").await.expect_err("unreadable")).contains("could not read the page"));
    // A change whose earlier text is no longer kept cannot be put back.
    sent_with(
        &h,
        "kept",
        "a0000000-0000-4000-8000-000000000005",
        Some(written("a0000000-0000-4000-8000-000000000005", None)),
        Some((false, Some(&hash("body")))),
    )
    .await;
    read(&h, "a0000000-0000-4000-8000-000000000005", "T", "body");
    assert!(refused(h.e.undo_page("kept").await.expect_err("not kept")).contains("is not kept any more"));
    // The session never makes the call; or the service says it refused it: released.
    sent_with(
        &h,
        "idle",
        "a0000000-0000-4000-8000-000000000006",
        Some(written("a0000000-0000-4000-8000-000000000006", None)),
        Some((true, Some(&hash("body")))),
    )
    .await;
    read(&h, "a0000000-0000-4000-8000-000000000006", "T", "body");
    h.exec.push_transcript(vec![]);
    assert!(refused(h.e.undo_page("idle").await.expect_err("never called")).contains("never made the call"));
    read(&h, "a0000000-0000-4000-8000-000000000006", "T", "body");
    session(&h, &[(TRASH, json!({ "ids": ["a0000000-0000-4000-8000-000000000006"] }), Err("400 bad".into()))]);
    assert!(refused(h.e.undo_page("idle").await.expect_err("refused")).contains("Notion refused: 400 bad; the page was not touched"));
    // Called and answered, but the page cannot be read after: not proven, the claim stays; unreadable is not proof either.
    read(&h, "a0000000-0000-4000-8000-000000000006", "T", "body");
    session(&h, &[(TRASH, json!({ "ids": ["a0000000-0000-4000-8000-000000000006"] }), Ok("{}".into()))]);
    session(&h, &[(READ, json!({ "id": "a0000000-0000-4000-8000-000000000006" }), Err("503 unavailable".into()))]);
    assert!(refused(h.e.undo_page("idle").await.expect_err("unproven")).contains("could not confirm"));
    // A page that is gone after a Remove is proof; the Actions card tells what each write's Undo is.
    sent_with(
        &h,
        "proven",
        "a0000000-0000-4000-8000-000000000007",
        Some(written("a0000000-0000-4000-8000-000000000007", None)),
        Some((true, Some(&hash("body")))),
    )
    .await;
    read(&h, "a0000000-0000-4000-8000-000000000007", "T", "body");
    session(&h, &[(TRASH, json!({ "ids": ["a0000000-0000-4000-8000-000000000007"] }), Ok("{}".into()))]);
    session(&h, &[(READ, json!({ "id": "a0000000-0000-4000-8000-000000000007" }), Err("page not found".into()))]);
    h.e.undo_page("proven").await.expect("undone: the page is gone");
    let made = h.e.page_action_view("notes").await.expect("view").made;
    let says = |id: &str| made.iter().find(|m| m.draft_id == id).map(|m| m.undo.clone()).unwrap_or_default();
    assert_eq!(says("proven"), "undone");
    assert!(says("idle").contains("check the page"), "{}", says("idle"));
    assert_eq!(says("why"), "no Undo: not read back");
    // The draft's own status is why a rejected one has no Undo.
    let v = h.e.page_undo_view(&get(&h, "no-row").await).await.expect("view");
    assert!(!v.available);
    h.clock.advance(Duration::from_secs(8 * 86_400));
    assert!(h.e.page_action_view("notes").await.expect("view").made.iter().any(|m| m.undo == "Undo ended after 7 days"));
}

#[tokio::test]
async fn a_draft_still_being_read_is_not_approved_and_an_automatic_one_whose_parent_is_gone_is_refused_with_nothing_written() {
    let h = harness_with("{ default: approve, notes: auto }", CONTRACT);
    // Approving while the page is being read is refused: there is nothing yet to approve.
    let d = propose(&h, "T", "x", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Err("503 unavailable".into()))]]).await;
    let mut w = d.page.clone().expect("page");
    w.unchecked = None;
    h.e.store().set_page(&d.id, &w).await.expect("set");
    let e = h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect_err("still reading");
    assert!(e.to_string().contains("still reading the page"), "{e}");
    // An automatic new page whose parent turns out to be in the trash is refused as it is carried out.
    let trashed = json!({ "id": PARENT, "title": "Team", "text": "", "trashed": true }).to_string();
    h.exec
        .push_json(json!({ "summary": "s", "drafts": [{ "action": "notes", "subject": "T", "body": "x", "page": create_page(PARENT) }] }));
    h.exec.push_transcript(vec![]);
    session(&h, &[(READ, json!({ "id": PARENT }), Ok(trashed))]);
    let run = h.e.start_run("digest", StartRun::manual(Map::new())).await.expect("starts");
    settle(&h, &run.id).await;
    let auto =
        h.e.store().list_drafts(DraftFilter::default()).await.expect("drafts").into_iter().find(|d| d.run_id == run.id).expect("draft");
    assert_eq!(auto.status, DraftStatus::Failed, "{:?}", auto.outcome);
    assert!(auto.nothing_sent && auto.outcome.as_deref().is_some_and(|o| o.contains("in the trash")), "{:?}", auto.outcome);
}

#[tokio::test]
async fn a_page_action_with_an_autopilot_entry_still_waits_for_the_owner() {
    let h = harness();
    write(
        h.home.path(),
        "automations/digest/automation.yaml",
        "name: Digest\npermissions: { default: approve, notes: auto }\nautopilot: { notes: { undo_secs: 60 } }\n",
    );
    h.e.reload();
    let d = propose(&h, "T", "x", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    assert_eq!(d.status, DraftStatus::Pending, "{:?}", d.outcome);
    assert!(d.outcome.as_deref().is_some_and(|o| o.contains("only ever written once you approve it")), "{:?}", d.outcome);
}

/// A replace of `LISTED` that was written, read back, and recorded: the page as Hangar left it is `new`.
async fn sent_replace(h: &H, old: &str, new: &str) -> Draft {
    let d = propose(
        h,
        "Plan",
        new,
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(page(LISTED, "Plan", old)))]],
    )
    .await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(h, LISTED, "Plan", old);
    session(h, &[(UPDATE, json!({ "id": LISTED, "title": "Plan", "content": new }), Ok(json!({ "id": LISTED }).to_string()))]);
    read(h, LISTED, "Plan", new);
    assert_eq!(after_window(h, &d.id).await.status, DraftStatus::Sent);
    d
}

fn with_children(text: &str) -> String {
    json!({ "id": LISTED, "title": "Plan", "text": text, "parent_id": PARENT, "has_children": true }).to_string()
}

#[tokio::test]
async fn a_replace_of_a_page_with_pages_under_it_is_refused_when_it_is_checked() {
    let h = harness();
    let d = propose(
        &h,
        "Plan",
        "new",
        json!({ "mode": "replace", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(with_children("old")))]],
    )
    .await;
    assert_eq!(d.status, DraftStatus::Rejected, "{:?}", d.outcome);
    assert!(
        d.outcome.as_deref().is_some_and(|o| o.contains("delete the pages under it") && o.contains("Nothing was written")),
        "{:?}",
        d.outcome
    );
    // An append leaves what is under the page alone: it is checked as usual.
    let a = propose(
        &h,
        "x",
        "more",
        json!({ "mode": "append", "page": LISTED }),
        vec![vec![(READ, json!({ "id": LISTED }), Ok(with_children("old")))]],
    )
    .await;
    assert_eq!(a.status, DraftStatus::Pending, "{:?}", a.outcome);
}

#[tokio::test]
async fn undo_of_a_replace_or_an_append_is_refused_when_the_page_has_pages_under_it() {
    let h = harness();
    let (old, new) = ("# Plan\none", "# Plan\ntwo");
    let d = sent_replace(&h, old, new).await;
    // The page is as Hangar left it, but people added pages under it: putting the old text back could remove them.
    session(&h, &[(READ, json!({ "id": LISTED }), Ok(with_children(new)))]);
    let e = h.e.undo_page(&d.id).await.expect_err("has children");
    assert!(e.to_string().contains("pages under it") && e.to_string().contains("not touched"), "{e}");
    assert!(!h.exec.requests().iter().any(|r| r.prompt.contains(&json!({ "id": LISTED, "title": "Plan", "content": old }).to_string())));
    assert!(h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view").available, "released: nothing was touched");
}

#[tokio::test]
async fn a_lost_approver_log_means_a_write_or_an_undo_may_have_run() {
    let h = harness_on("{ default: approve }", CONTRACT, ScriptedExecutor::losing_the_log());
    let d = propose(&h, "T", "body", create_page(PARENT), vec![vec![(READ, json!({ "id": PARENT }), Ok(page(PARENT, "Team", "")))]]).await;
    h.e.decide_draft(&d.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    read(&h, PARENT, "Team", "");
    // The write session leaves no answer and no log: it is not "nothing was written".
    h.exec.push_transcript(vec![]);
    let done = after_window(&h, &d.id).await;
    assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, false), "{:?}", done.outcome);
    assert!(h.e.reopen_draft(&d.id).await.is_err(), "it may have been written");
    // The same for an Undo: it is not released as untouched.
    let row = |id: &str| hangar_store::PageWriteRow {
        draft_id: id.into(),
        action: "notes".into(),
        provider: "notion".into(),
        page_id: NEW_ID.into(),
        created: true,
        at: chrono::Utc::now(),
        after_hash: Some(hangar_core::page::text_hash("T", "body")),
        undo: None,
        undone_at: None,
    };
    sent_with(&h, "lost", NEW_ID, Some(written(NEW_ID, None)), None).await;
    h.e.store().record_page_write(row("lost")).await.expect("row");
    read(&h, NEW_ID, "T", "body");
    h.exec.push_transcript(vec![]);
    let e = h.e.undo_page("lost").await.expect_err("unknown");
    assert!(e.to_string().contains("could not confirm"), "{e}");
    assert!(h.e.undo_page("lost").await.is_err(), "the claim stays: never run twice");
}

#[tokio::test]
async fn an_undo_of_a_restore_the_page_reads_back_differently_is_not_confirmed() {
    let h = harness();
    let (old, new) = ("# Plan\none\ntwo", "# Plan\none\n2");
    let d = sent_replace(&h, old, new).await;
    read(&h, LISTED, "Plan", new);
    session(&h, &[(UPDATE, json!({ "id": LISTED, "title": "Plan", "content": old }), Ok("{}".into()))]);
    // The wiki stores the old text with another blank line: not the hash Hangar read before the write, so not proof.
    read(&h, LISTED, "Plan", "# Plan\n\none\ntwo");
    let e = h.e.undo_page(&d.id).await.expect_err("not proven");
    assert!(e.to_string().contains("could not confirm"), "{e}");
    assert!(h.e.undo_page(&d.id).await.is_err(), "the claim stays");
    let view = h.e.page_undo_view(&get(&h, &d.id).await).await.expect("view");
    assert!(!view.done && !view.available, "{view:?}");
}

#[tokio::test]
async fn an_undo_and_a_write_to_the_same_page_wait_for_each_other() {
    let mut slow = ScriptedExecutor::through_approver();
    slow.delay = Some(Duration::from_millis(100));
    let h = harness_on("{ default: approve }", CONTRACT, slow);
    let made = sent_page(&h).await;
    // A change to the page the action made, approved and waiting out its undo window.
    let c = propose(
        &h,
        "T",
        "changed",
        json!({ "mode": "replace", "page": NEW_ID }),
        vec![vec![(READ, json!({ "id": NEW_ID }), Ok(page(NEW_ID, "T", "body")))]],
    )
    .await;
    assert_eq!(c.status, DraftStatus::Pending, "{:?}", c.outcome);
    h.e.decide_draft(&c.id, DraftEdit::default(), Deliver::Send).await.expect("window");
    // Undo takes the page to the trash; the write that comes while it runs reads the page only after it is over.
    read(&h, NEW_ID, "T", "body");
    session(&h, &[(TRASH, json!({ "ids": [NEW_ID] }), Ok("{}".into()))]);
    in_the_trash(&h, NEW_ID);
    in_the_trash(&h, NEW_ID);
    let (e, id) = (h.e.clone(), made.id.clone());
    let undo = tokio::spawn(async move { e.undo_page(&id).await });
    tokio::time::sleep(Duration::from_millis(30)).await;
    let done = after_window(&h, &c.id).await;
    undo.await.expect("joined").expect("undone");
    assert_eq!((done.status, done.nothing_sent), (DraftStatus::Failed, true), "{:?}", done.outcome);
    assert!(done.outcome.as_deref().is_some_and(|o| o.contains("in the trash")), "{:?}", done.outcome);
    assert!(h.exec.requests().iter().all(|r| !r.prompt.contains(&json!({ "id": NEW_ID, "title": "T", "content": "changed" }).to_string())));
}
