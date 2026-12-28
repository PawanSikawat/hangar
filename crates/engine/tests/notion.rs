//! Notion pages and page trees through the owner's Notion connector (#90 slice 3): every call pinned by Hangar's
//! approver, answers read by Hangar and checked against the page asked for, one session per page, a tree walked in
//! turn, careful removals, failures that wait only when they would happen again. The answers are the captured ones
//! (2026-12-28, `core/src/knotion/fixtures`), or built in exactly their shape.

use std::path::Path;
use std::sync::Arc;

use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_store::Store;
use serde_json::{Value, json};

const FETCH: &str = "mcp__claude_ai_Notion__notion-fetch";
const ROOT_FIXTURE: &str = include_str!("../../core/src/knotion/fixtures/03-fetch-root.json");
const CHILD_FIXTURE: &str = include_str!("../../core/src/knotion/fixtures/04-fetch-child.json");
const MISSING_FIXTURE: &str = include_str!("../../core/src/knotion/fixtures/05-fetch-missing.error.json");
const TRASHED_FIXTURE: &str = include_str!("../../core/src/knotion/fixtures/16-fetch-trashed.json");
const PARENT_AFTER_TRASH: &str = include_str!("../../core/src/knotion/fixtures/17-fetch-parent-after-child-trashed.json");

const ROOT: &str = "44440290-af6c-815a-a744-c4ba7d8a3e5e";
const CHILD: &str = "44440290-af6c-818a-b5fd-f69dacf26563";
const GONE: &str = "44440290-af6c-81ff-a744-c4ba7d8a0000";

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

struct H {
    home: tempfile::TempDir,
    exec: Arc<ScriptedExecutor>,
    e: Engine,
}

fn harness(sources: &str) -> H {
    let home = tempfile::tempdir().expect("home");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "connectors.yaml", &format!("notion:\n  name: Notion\n  levels:\n    read: [{FETCH}]\n"));
    write(r, "knowledge/wiki/knowledge.yaml", &format!("name: Wiki\nsources:\n{sources}access: lookup\ntrust: high\n"));
    let exec = Arc::new(ScriptedExecutor::new());
    let ix = hangar_store::KnowledgeIndex::open(&r.join("index.db")).expect("index");
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .knowledge_index(ix)
        .executors(Executors::default().with("claude", exec.clone()))
        .notifier(Arc::new(RecordingNotifier::default()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, exec, e }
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

fn plain(id: &str) -> String {
    id.replace('-', "")
}

fn input(id: &str) -> Value {
    json!({ "id": plain(id) })
}

/// A page id for a number.
fn uid(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// A fetch answer in the shape captured on 2026-12-28 (file 04), for any page.
fn answer(id: &str, title: &str, content: &str) -> String {
    let url = format!("https://app.notion.com/p/{}", plain(id));
    json!({
        "metadata": { "type": "page" }, "title": title, "url": format!("{url}?pvs=204"),
        "text": format!("Here is the result of \"fetch\" for the Page with URL {url} as of 2026-12-28T06:47:09.785Z:\n<page url=\"{url}\">\n<ancestor-path></ancestor-path>\n<properties>\n{{\"title\":\"{title}\"}}\n</properties>\n<iconMetadata>null</iconMetadata>\n<content>\n{content}\n</content>\n</page>"),
        "cover": null, "icon": null, "full_width": false, "small_text": false, "path": "Parent",
        "verification": { "state": "unverified" }, "page_last_edited_at": "2026-12-28T06:47:09.763Z"
    })
    .to_string()
}

/// The child blocks of a parent's content, as captured.
fn kids(ids: &[String]) -> String {
    ids.iter()
        .map(|i| format!("<page url=\"https://app.notion.com/p/{}\">\nPage {}\n</page>", plain(i), &i[i.len() - 4..]))
        .collect::<Vec<_>>()
        .join("\n")
}

fn read(h: &H, id: &str, title: &str, words: &str) {
    session(h, &[(FETCH, input(id), Ok(answer(id, title, &format!("## Steps\n\n{words}"))))]);
}

fn read_with(h: &H, id: &str, title: &str, words: &str, children: &[String]) {
    session(h, &[(FETCH, input(id), Ok(answer(id, title, &format!("{words}\n\n{}", kids(children)))))]);
}

fn fetches(h: &H) -> Vec<hangar_store::Fetch> {
    h.e.knowledge_index("wiki").expect("view").index.map(|i| i.fetches).unwrap_or_default()
}

/// The walk's state as stored (the API view only counts it).
fn walk(h: &H) -> String {
    index(h).1.fetches[0].version.clone().unwrap_or_default()
}

fn found(h: &H, q: &str) -> usize {
    h.e.search_knowledge("wiki", q).expect("search").len()
}

fn index(h: &H) -> (hangar_store::KnowledgeIndex, hangar_store::PackIndex) {
    let ix = hangar_store::KnowledgeIndex::open(&h.home.path().join("index.db")).expect("index");
    let row = ix.pack("wiki").expect("read").expect("row");
    (ix, row)
}

/// Make the last fetch older than the hourly limit, as a later refresh sees it.
fn an_hour_later(h: &H, hours: i64) {
    let (ix, mut row) = index(h);
    for f in &mut row.fetches {
        f.at = f.at.map(|t| t - chrono::Duration::hours(hours));
    }
    ix.set_pack(&row).expect("write");
}

/// Move pages that failed for good past their 24-hour hold.
fn a_day_later(h: &H) {
    let (ix, mut row) = index(h);
    for f in &mut row.fetches {
        f.at = f.at.map(|t| t - chrono::Duration::hours(2));
        f.version = f.version.as_ref().map(|v| {
            v.lines()
                .map(|l| {
                    if l.starts_with("h ") {
                        format!("{} 1999-01-01T00:00:00Z", l.rsplit_once(' ').map_or(l, |x| x.0))
                    } else {
                        l.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        });
    }
    ix.set_pack(&row).expect("write");
}

fn one(id: &str) -> String {
    format!("  - {{ type: notion, connector: notion, page: '{id}' }}\n")
}

fn tree(id: &str) -> String {
    format!("  - {{ type: notion, connector: notion, page: '{id}', tree: true }}\n")
}

#[tokio::test]
async fn a_page_is_read_through_one_pinned_call_and_compared_by_its_text() {
    // The source names the page by its address, with the id undashed: both are the same page.
    let h = harness(&one(&format!("https://app.notion.com/p/{}?pvs=204", plain(CHILD))));
    h.e.index_pack("wiki").await.expect("waits");
    assert_eq!(fetches(&h)[0].status, "waiting");
    assert!(h.exec.requests().is_empty(), "the owner starts it");
    session(&h, &[(FETCH, input(CHILD), Ok(CHILD_FIXTURE.to_string()))]);
    let r = h.e.reindex_pack("wiki").await.expect("indexed");
    assert_eq!(r.read, 1, "{r:?} {:?}", fetches(&h));
    let f = &fetches(&h)[0];
    assert_eq!((f.status.as_str(), f.title.as_deref()), ("changed", Some("Weekly notes")), "{f:?}");
    assert_eq!(h.e.search_knowledge("wiki", "release plan").expect("search")[0].key, format!("0/{CHILD}#Weekly notes/This week"));
    let req = &h.exec.requests()[0];
    assert!(req.grants.connector_tools.is_empty() && req.grants.programs.is_empty(), "nothing pre-allowed");
    assert!(req.prompt.contains(&format!("`{FETCH}` with exactly this input: {}", input(CHILD))), "{}", req.prompt);
    assert!(!req.approver.as_ref().expect("approver").expect.parent().expect("dir").exists(), "the session folder is gone");
    // Within the hour a refresh does nothing; later it reads to compare. The answer's "as of" time changes at every
    // read, and is not part of the text: the same page is unchanged.
    h.e.index_pack("wiki").await.expect("too soon");
    assert_eq!(h.exec.requests().len(), 1);
    an_hour_later(&h, 2);
    session(&h, &[(FETCH, input(CHILD), Ok(CHILD_FIXTURE.replace("2026-12-28T06:47:09.785Z", "2027-01-05T10:00:00.000Z")))]);
    let same = h.e.index_pack("wiki").await.expect("same");
    assert_eq!((same.read, fetches(&h)[0].status.as_str()), (0, "unchanged"));
    assert!(fetches(&h)[0].detail.contains("its text is the same"));
    // A renamed page is a change (the title is part of its text).
    an_hour_later(&h, 2);
    session(&h, &[(FETCH, input(CHILD), Ok(CHILD_FIXTURE.replace("\"title\":\"Weekly notes\"", "\"title\":\"Weekly notes v2\"")))]);
    let renamed = h.e.index_pack("wiki").await.expect("renamed");
    assert_eq!((renamed.read, fetches(&h)[0].status.as_str()), (1, "changed"));
    assert_eq!(h.e.search_knowledge("wiki", "release plan").expect("search")[0].key, format!("0/{CHILD}#Weekly notes v2/This week"));
}

#[tokio::test]
async fn a_page_that_is_gone_is_removed_and_only_the_exact_not_found_says_so() {
    let h = harness(&one(GONE));
    read(&h, GONE, "Release checklist", "Sign the tarball.");
    h.e.reindex_pack("wiki").await.expect("indexed");
    // An outage, or the error for another page, is not this page gone.
    session(&h, &[(FETCH, input(GONE), Err("503 Service Unavailable".into()))]);
    h.e.reindex_pack("wiki").await.expect("kept");
    assert_eq!((fetches(&h)[0].status.as_str(), found(&h, "tarball")), ("failed", 1));
    assert_eq!(fetches(&h)[0].title.as_deref(), Some("Release checklist"), "the title stays");
    session(&h, &[(FETCH, input(GONE), Err(MISSING_FIXTURE.replace("81ff-a744-c4ba7d8a0000", "81ff-a744-c4ba7d8a1111")))]);
    h.e.reindex_pack("wiki").await.expect("kept");
    assert_eq!((fetches(&h)[0].status.as_str(), found(&h, "tarball")), ("failed", 1), "another page's error");
    // The captured error: exactly this page.
    session(&h, &[(FETCH, input(GONE), Err(MISSING_FIXTURE.to_string()))]);
    h.e.reindex_pack("wiki").await.expect("gone");
    let f = &fetches(&h)[0];
    assert!(f.status == "removed" && f.detail.contains("not found, or it is in the trash"), "{f:?}");
    assert_eq!(found(&h, "tarball"), 0, "its text is no longer served");
    // Visible again: the next Reindex brings it back.
    read(&h, GONE, "Release checklist", "Sign the tarball.");
    h.e.reindex_pack("wiki").await.expect("back");
    assert_eq!(found(&h, "tarball"), 1);
    // In the trash: it still answers, with `deleted` and a blank page. Removed, never kept as a failure.
    let h2 = harness(&one(CHILD));
    session(&h2, &[(FETCH, input(CHILD), Ok(CHILD_FIXTURE.to_string()))]);
    h2.e.reindex_pack("wiki").await.expect("indexed");
    assert_eq!(found(&h2, "release plan"), 1);
    session(&h2, &[(FETCH, input(CHILD), Ok(TRASHED_FIXTURE.to_string()))]);
    h2.e.reindex_pack("wiki").await.expect("trashed");
    assert_eq!((fetches(&h2)[0].status.as_str(), found(&h2, "release plan")), ("removed", 0));
}

#[tokio::test]
async fn an_outage_is_tried_again_and_a_failure_for_good_waits_a_day() {
    let h = harness(&one(ROOT));
    read(&h, ROOT, "Release checklist", "Sign the tarball.");
    h.e.reindex_pack("wiki").await.expect("indexed");
    // A rate limit keeps the index, and the next refresh reads again.
    an_hour_later(&h, 2);
    session(&h, &[(FETCH, input(ROOT), Err("429 Too Many Requests".into()))]);
    h.e.index_pack("wiki").await.expect("limited");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.detail.contains("429") && walk(&h).is_empty(), "{f:?}");
    assert_eq!(found(&h, "tarball"), 1);
    // An answer for another page: refused, and not read again for a day.
    an_hour_later(&h, 2);
    session(&h, &[(FETCH, input(ROOT), Ok(answer(CHILD, "Release checklist", "planted")))]);
    h.e.index_pack("wiki").await.expect("other page");
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("another page") && walk(&h).starts_with(&format!("h {ROOT} ")), "{f:?}");
    assert_eq!((found(&h, "planted"), found(&h, "tarball")), (0, 1));
    an_hour_later(&h, 2);
    let before = h.exec.requests().len();
    h.e.index_pack("wiki").await.expect("held");
    assert_eq!(h.exec.requests().len(), before, "held: no session");
    assert!(fetches(&h)[0].detail.contains("read again after"), "{:?}", fetches(&h));
    a_day_later(&h);
    read(&h, ROOT, "Release checklist", "Sign and hash the tarball.");
    h.e.index_pack("wiki").await.expect("again");
    assert_eq!((fetches(&h)[0].status.as_str(), found(&h, "hash")), ("changed", 1));
    // A page Notion cut short is never indexed (its last text stays), and waits for good.
    an_hour_later(&h, 2);
    let cut = |a: String| {
        let mut v: Value = serde_json::from_str(&a).expect("json");
        v["truncated"] = json!(true);
        v.to_string()
    };
    session(&h, &[(FETCH, input(ROOT), Ok(cut(answer(ROOT, "Release checklist", "half a page"))))]);
    h.e.index_pack("wiki").await.expect("truncated");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.detail.contains("cut the page short") && !walk(&h).is_empty(), "{f:?}");
    assert_eq!((found(&h, "half"), found(&h, "hash")), (0, 1));
    // A page that makes the session call a write tool fails for good; the owner's Reindex tries again at once.
    an_hour_later(&h, 2);
    h.exec.push_transcript(vec![
        json!({"message": {"content": [{"type": "tool_use", "id": "x", "name": "mcp__claude_ai_Notion__notion-update-page", "input": {"page_id": "7"}}]}}).to_string(),
        json!({"message": {"content": [{"type": "tool_result", "tool_use_id": "x", "is_error": true, "content": "Hangar did not approve this call"}]}}).to_string(),
    ]);
    a_day_later(&h);
    h.e.index_pack("wiki").await.expect("refused");
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("did not plan (mcp__claude_ai_Notion__notion-update-page)") && !walk(&h).is_empty(), "{f:?}");
    read(&h, ROOT, "Release checklist", "Sign the tarball.");
    h.e.reindex_pack("wiki").await.expect("owner");
    assert_eq!(fetches(&h)[0].status, "changed");
    // No answer at all.
    an_hour_later(&h, 2);
    h.exec.push_transcript(vec![]);
    h.e.index_pack("wiki").await.expect("silent");
    assert!(fetches(&h)[0].detail.contains("did not answer"), "{:?}", fetches(&h));
}

#[tokio::test]
async fn blocks_the_connector_did_not_return_are_counted_and_shown() {
    let h = harness(&one(ROOT));
    let with = |extra: Value| {
        let mut v: Value = serde_json::from_str(&answer(ROOT, "Plan", "## Scope\n\nThe retry change.")).expect("json");
        for (k, x) in extra.as_object().cloned().unwrap_or_default() {
            v[k] = x;
        }
        v.to_string()
    };
    session(&h, &[(FETCH, input(ROOT), Ok(with(json!({ "unknown_block_count": 2 }))))]);
    h.e.reindex_pack("wiki").await.expect("indexed");
    let f = &fetches(&h)[0];
    assert!(f.status == "changed" && f.detail.contains("2 blocks the connector did not return"), "{f:?}");
    assert_eq!(found(&h, "blocks the connector did not return"), 1, "a gap never looks complete: the text says so");
}

#[tokio::test]
async fn a_tree_is_walked_from_its_root_one_page_per_session() {
    let h = harness(&tree(ROOT));
    session(&h, &[(FETCH, input(ROOT), Ok(ROOT_FIXTURE.to_string()))]);
    session(&h, &[(FETCH, input(CHILD), Ok(CHILD_FIXTURE.to_string()))]);
    let r = h.e.reindex_pack("wiki").await.expect("indexed");
    assert_eq!(r.read, 2, "{:?}", fetches(&h));
    let f = &fetches(&h)[0];
    assert_eq!(f.title.as_deref(), Some("Test Hangar"));
    assert!(f.status == "changed" && f.detail.contains("2 pages, 2 read"), "{f:?}");
    assert_eq!((found(&h, "alpha"), found(&h, "release plan")), (1, 1));
    assert!(found(&h, "Weekly notes") > 1, "the child is listed by its parent too");
    assert_eq!(h.exec.requests().len(), 2, "one session per page");
    // The pack's pages are served at trust low: anyone who can add a page under the tree adds a document.
    assert_eq!(h.e.registry().knowledge["wiki"].spec.served_trust(), hangar_core::enums::Trust::Low);
    // Next refresh: the page read longest ago first (the root), then the other; unchanged text is not re-indexed.
    an_hour_later(&h, 2);
    session(&h, &[(FETCH, input(ROOT), Ok(ROOT_FIXTURE.replace("as of 2026-12-28T06:47:09.763Z", "as of 2027-01-01T00:00:00.000Z")))]);
    session(&h, &[(FETCH, input(CHILD), Ok(CHILD_FIXTURE.replace("Wrote the release plan.", "Wrote the release plan and the notes.")))]);
    let r = h.e.index_pack("wiki").await.expect("refreshed");
    assert_eq!((r.read, found(&h, "and the notes")), (1, 1), "{:?}", fetches(&h));
    // The child is trashed: Notion's parent no longer lists it, so it is removed without reading it again.
    an_hour_later(&h, 2);
    session(&h, &[(FETCH, input(ROOT), Ok(PARENT_AFTER_TRASH.to_string()))]);
    let before = h.exec.requests().len();
    h.e.index_pack("wiki").await.expect("removed");
    assert_eq!(h.exec.requests().len() - before, 1, "only the parent is read");
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("1 removed"), "{f:?}");
    assert_eq!((found(&h, "release plan"), found(&h, "alpha")), (0, 1));
    // It never answers for a page that was not asked for, and a trashed page read directly is gone too.
    an_hour_later(&h, 2);
    session(&h, &[(FETCH, input(ROOT), Ok(ROOT_FIXTURE.to_string()))]);
    session(&h, &[(FETCH, input(CHILD), Ok(TRASHED_FIXTURE.to_string()))]);
    h.e.index_pack("wiki").await.expect("listed again, but in the trash");
    assert_eq!(found(&h, "release plan"), 0);
}

#[tokio::test]
async fn a_tree_whose_pages_vanish_waits_for_the_owner() {
    let h = harness(&tree(&uid(1)));
    let kids3 = [uid(2), uid(3), uid(4)];
    read_with(&h, &uid(1), "Handbook", "How we work.", &kids3);
    for (n, w) in [(2, "alpha rules"), (3, "beta rules"), (4, "gamma rules")] {
        read(&h, &uid(n), &format!("Page {n}"), w);
    }
    h.e.reindex_pack("wiki").await.expect("indexed");
    assert_eq!(found(&h, "rules"), 3);
    // One page of four no longer listed: applied.
    an_hour_later(&h, 2);
    read_with(&h, &uid(1), "Handbook", "How we work.", &kids3[..2]);
    h.e.index_pack("wiki").await.expect("one gone");
    // The root is read first (the page read longest ago); the others after it.
    assert!(fetches(&h)[0].detail.contains("1 removed"), "{:?}", fetches(&h));
    assert_eq!(found(&h, "gamma"), 0);
    // The root answers with nothing under it any more: 2 of 3 pages would go, so nothing goes until Reindex.
    an_hour_later(&h, 2);
    read_with(&h, &uid(1), "Handbook", "How we work.", &[]);
    h.e.index_pack("wiki").await.expect("held");
    let f = &fetches(&h)[0];
    assert!(f.status == "waiting" && f.detail.contains("2 of 3 pages are gone from the tree"), "{f:?}");
    assert_eq!((found(&h, "alpha"), found(&h, "beta")), (1, 1));
    assert_eq!(walk(&h).lines().filter(|l| l.starts_with("x ")).count(), 2, "{f:?}");
    assert_eq!(f.version.as_deref(), Some("3 pages tracked"), "the view counts the walk, it does not show it");
    // A later refresh that does not read the root keeps waiting; the owner's Reindex reads the root first and applies.
    read_with(&h, &uid(1), "Handbook", "How we work.", &[]);
    h.e.reindex_pack("wiki").await.expect("confirmed");
    assert_eq!((found(&h, "alpha"), found(&h, "beta"), found(&h, "work")), (0, 0, 1));
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("2 removed") && !walk(&h).contains("x "), "{f:?}");
    // The root itself gone (Notion's exact error): everything would go, so it waits again, and Reindex confirms.
    an_hour_later(&h, 2);
    session(&h, &[(FETCH, input(&uid(1)), Err(MISSING_FIXTURE.replace("44440290-af6c-81ff-a744-c4ba7d8a0000", &uid(1))))]);
    h.e.index_pack("wiki").await.expect("held");
    assert!(fetches(&h)[0].status == "waiting" && found(&h, "work") == 1, "{:?}", fetches(&h));
    session(&h, &[(FETCH, input(&uid(1)), Err(MISSING_FIXTURE.replace("44440290-af6c-81ff-a744-c4ba7d8a0000", &uid(1))))]);
    h.e.reindex_pack("wiki").await.expect("confirmed");
    assert_eq!(found(&h, "work"), 0);
    let f = &fetches(&h)[0];
    assert!(f.status == "removed" && f.detail.contains("root page is not found"), "{f:?}");
}

#[tokio::test]
async fn one_page_a_parent_stops_listing_is_removed() {
    let h = harness(&tree(&uid(1)));
    read_with(&h, &uid(1), "Handbook", "How we work.", &[uid(2), uid(3), uid(4), uid(5)]);
    for n in 2..=5 {
        read(&h, &uid(n), &format!("Page {n}"), &format!("words{n}"));
    }
    h.e.reindex_pack("wiki").await.expect("indexed");
    // Page 5 leaves the root's list: one of five is a clean-up, not an outage.
    an_hour_later(&h, 2);
    read_with(&h, &uid(1), "Handbook", "How we work.", &[uid(2), uid(3), uid(4)]);
    h.e.index_pack("wiki").await.expect("one gone");
    assert_eq!((found(&h, "words5"), found(&h, "words4")), (0, 1));
}

#[tokio::test]
async fn a_large_tree_is_read_in_turn_25_pages_a_refresh() {
    let h = harness(&tree(&uid(1)));
    let kids: Vec<String> = (10..40).map(uid).collect();
    read_with(&h, &uid(1), "Handbook", "How we work.", &kids);
    for id in kids.iter().take(24) {
        read(&h, id, "P", "words");
    }
    h.e.reindex_pack("wiki").await.expect("first part");
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("31 pages, 25 read") && f.detail.contains("6 not read yet: read in turn, 25 a refresh"), "{f:?}");
    // Reindex again at once: the six never read come first, then the pages read longest ago (the root, then the children
    // in the order they were read).
    let mut order: Vec<String> = kids[24..].to_vec();
    order.push(uid(1));
    order.extend(kids.iter().take(24).cloned());
    for id in order.iter().take(25) {
        if *id == uid(1) {
            read_with(&h, id, "Handbook", "How we work.", &kids);
        } else {
            read(&h, id, "P", "words");
        }
    }
    let r = h.e.reindex_pack("wiki").await.expect("the rest");
    assert_eq!(r.read, 6, "{:?}", fetches(&h));
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("31 pages, 25 read") && f.detail.contains("a change is seen within 2 refreshes"), "{f:?}");
}

#[tokio::test]
async fn a_tree_deeper_than_ten_levels_or_past_a_thousand_pages_is_cut_visibly() {
    // A chain of 12 pages: the page at depth 10 lists one more, which is not followed.
    let h = harness(&tree(&uid(100)));
    for n in 0..=10u32 {
        let kid = [uid(101 + n)];
        read_with(&h, &uid(100 + n), &format!("Level {n}"), &format!("level{n} words"), &kid);
    }
    h.e.reindex_pack("wiki").await.expect("indexed");
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("11 pages, 11 read") && f.detail.contains("1 pages deeper than 10 levels are not followed"), "{f:?}");
    assert_eq!((found(&h, "level10"), found(&h, "level11")), (1, 0));
    // 1,100 children of one root: the first 1,000 pages are known, nothing is removed until the tree is seen under that again.
    let h = harness(&tree(&uid(1)));
    let kids: Vec<String> = (10..1110).map(uid).collect();
    read_with(&h, &uid(1), "Handbook", "How we work.", &kids);
    for id in kids.iter().take(24) {
        read(&h, id, "P", "words");
    }
    h.e.reindex_pack("wiki").await.expect("big");
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("1000 pages, 25 read") && f.detail.contains("more than 1000 pages under it"), "{f:?}");
    assert!(f.detail.contains("nothing is removed until the tree is seen under that again"), "{f:?}");
    // The next refresh reads the pages never read first, and the tree is still this big.
    an_hour_later(&h, 2);
    for id in kids.iter().skip(24).take(25) {
        read(&h, id, "P", "words");
    }
    h.e.index_pack("wiki").await.expect("still big");
    assert_eq!(index(&h).1.docs, 50, "the root and 49 pages: nothing was removed");
    assert!(
        fetches(&h)[0].detail.contains("more than 1000 pages under it") && walk(&h).lines().any(|l| l == "c"),
        "the pause is remembered: {:?}",
        fetches(&h)
    );
}

#[tokio::test]
async fn a_root_that_fails_or_misanswers_keeps_the_index() {
    let h = harness(&tree(ROOT));
    session(&h, &[(FETCH, input(ROOT), Ok(ROOT_FIXTURE.to_string()))]);
    session(&h, &[(FETCH, input(CHILD), Ok(CHILD_FIXTURE.to_string()))]);
    h.e.reindex_pack("wiki").await.expect("indexed");
    for (answer, says) in [
        (Err("401 Unauthorized".to_string()), "401"),
        (Ok("not json".to_string()), "not JSON"),
        (Ok(answer(CHILD, "x", "y")), "another page"),
        (Ok("{\"metadata\":{\"type\":\"database\"}}".to_string()), "not a page"),
    ] {
        session(&h, &[(FETCH, input(ROOT), answer)]);
        session(&h, &[(FETCH, input(CHILD), Ok(CHILD_FIXTURE.to_string()))]);
        h.e.reindex_pack("wiki").await.expect("kept");
        let f = &fetches(&h)[0];
        assert!(f.status == "failed" && f.detail.contains(says), "{says}: {f:?}");
        assert_eq!((found(&h, "alpha"), found(&h, "release plan")), (1, 1));
    }
    h.exec.push_transcript(vec![
        json!({"message": {"content": [{"type": "tool_use", "id": "x", "name": "mcp__claude_ai_Notion__notion-create-pages", "input": {}}]}}).to_string(),
    ]);
    session(&h, &[(FETCH, input(CHILD), Ok(CHILD_FIXTURE.to_string()))]);
    h.e.reindex_pack("wiki").await.expect("refused");
    assert!(fetches(&h)[0].detail.contains("did not plan"), "{:?}", fetches(&h));
}

#[tokio::test]
async fn a_connector_without_notion_fetch_is_a_problem_and_the_source_is_skipped() {
    let h = harness(&tree(ROOT));
    write(h.home.path(), "connectors.yaml", "notion:\n  name: Notion\n  levels:\n    read: [mcp__claude_ai_Notion__notion-search]\n");
    h.e.reload();
    let problems = &h.e.registry().problems;
    assert!(problems.iter().any(|p| p.message.contains("notion-fetch")), "{problems:#?}");
    h.e.reindex_pack("wiki").await.expect("skipped");
    let f = &fetches(&h)[0];
    assert!(f.status == "skipped" && f.detail.contains("does not list the Notion tool notion-fetch"), "{f:?}");
    assert!(h.exec.requests().is_empty());
    write(h.home.path(), "connectors.yaml", "other:\n  name: Other\n");
    h.e.reload();
    assert!(h.e.registry().problems.iter().any(|p| p.message.contains("connector `notion` is not in connectors.yaml")));
}

#[tokio::test]
async fn the_workspace_is_passed_on_every_call_and_a_root_that_is_no_page_is_refused_at_load() {
    let h = harness(&format!("  - {{ type: notion, connector: notion, page: '{ROOT}', workspace: ws-1 }}\n"));
    let mut with_ws = input(ROOT);
    with_ws["workspace"] = json!("ws-1");
    session(&h, &[(FETCH, with_ws, Ok(answer(ROOT, "Plan", "words")))]);
    h.e.reindex_pack("wiki").await.expect("indexed");
    assert_eq!(fetches(&h)[0].status, "changed", "{:?}", fetches(&h));
    write(
        h.home.path(),
        "knowledge/wiki/knowledge.yaml",
        "name: Wiki\nsources:\n  - { type: notion, connector: notion, page: 'https://example.com/x' }\naccess: lookup\n",
    );
    h.e.reload();
    assert!(h.e.registry().problems.iter().any(|p| p.message.contains("is not a Notion page id")), "{:#?}", h.e.registry().problems);
}

#[tokio::test]
async fn a_root_that_is_not_there_says_so_and_is_never_unchanged_with_no_pages() {
    let h = harness(&tree(GONE));
    session(&h, &[(FETCH, input(GONE), Err(MISSING_FIXTURE.to_string()))]);
    h.e.reindex_pack("wiki").await.expect("nothing indexed");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.detail.contains("root page is not found") && f.detail.contains("nothing indexed"), "{f:?}");
    // A root that failed for good is held, and the held refresh says it failed (not "unchanged").
    let h = harness(&tree(ROOT));
    session(&h, &[(FETCH, input(ROOT), Ok(answer(CHILD, "x", "y")))]);
    h.e.reindex_pack("wiki").await.expect("misanswered");
    an_hour_later(&h, 2);
    let before = h.exec.requests().len();
    h.e.index_pack("wiki").await.expect("held");
    assert_eq!(h.exec.requests().len(), before, "held: no session");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.detail.contains("its root page could not be read; read again after"), "{f:?}");
}

#[tokio::test]
async fn a_page_moved_inside_the_tree_keeps_what_is_under_it_and_the_first_listing_wins() {
    let h = harness(&tree(&uid(1)));
    let (a, b, a1) = (uid(2), uid(3), uid(4));
    read_with(&h, &uid(1), "Handbook", "How we work.", &[a.clone(), b.clone()]);
    read_with(&h, &a, "Page A", "alpha words", std::slice::from_ref(&a1));
    read(&h, &b, "Page B", "beta words");
    read(&h, &a1, "Page A1", "deep words");
    h.e.reindex_pack("wiki").await.expect("indexed");
    assert_eq!(index(&h).1.docs, 4);
    // The root stops listing A, and B lists it: A moved, and A1 under it stays. The first parent to list a page wins: the
    // root listing B again, A listing the root, and B listing B change nothing.
    an_hour_later(&h, 2);
    read_with(&h, &uid(1), "Handbook", "How we work.", std::slice::from_ref(&b));
    read_with(&h, &b, "Page B", "beta words", &[a.clone(), b.clone(), uid(1)]);
    h.e.index_pack("wiki").await.expect("moved");
    let f = &fetches(&h)[0];
    assert!(!f.detail.contains("removed"), "{f:?}");
    assert_eq!((index(&h).1.docs, found(&h, "deep")), (4, 1), "A and A1 are kept");
    let state = walk(&h);
    assert!(state.contains(&format!("t {a} {b} ")), "A is under B now: {state}");
    assert!(state.contains(&format!("t {a1} {a} ")), "A1 is still under A: {state}");
    assert!(state.contains(&format!("t {} - 0 ", uid(1))), "the root is never moved: {state}");
    // The page left the tree for good: it and what is under it go.
    an_hour_later(&h, 2);
    // Read in turn, oldest first: A, A1, the root, then B, which no longer lists A.
    read_with(&h, &a, "Page A", "alpha words", std::slice::from_ref(&a1));
    read(&h, &a1, "Page A1", "deep words");
    read_with(&h, &uid(1), "Handbook", "How we work.", std::slice::from_ref(&b));
    read(&h, &b, "Page B", "beta words");
    h.e.index_pack("wiki").await.expect("left");
    // A page that left a parent may have a new one that was not read yet: it waits until the whole tree was read since.
    let f = &fetches(&h)[0];
    assert!(f.status == "waiting" && f.detail.contains("may be gone from the tree"), "{f:?}");
    assert_eq!((index(&h).1.docs, found(&h, "deep")), (4, 1));
    assert!(walk(&h).lines().filter(|l| l.starts_with("x ")).count() == 2, "{}", walk(&h));
    an_hour_later(&h, 2);
    read_with(&h, &a, "Page A", "alpha words", std::slice::from_ref(&a1));
    read(&h, &a1, "Page A1", "deep words");
    read_with(&h, &uid(1), "Handbook", "How we work.", std::slice::from_ref(&b));
    read(&h, &b, "Page B", "beta words");
    h.e.index_pack("wiki").await.expect("confirmed");
    assert_eq!((index(&h).1.docs, found(&h, "deep")), (2, 0));
    assert!(fetches(&h)[0].detail.contains("2 removed"), "{:?}", fetches(&h));
}

#[tokio::test]
async fn the_walk_is_remembered_while_a_source_waits_and_the_view_only_counts_it() {
    let h = harness(&tree(&uid(1)));
    read_with(&h, &uid(1), "Handbook", "How we work.", &[uid(2)]);
    read(&h, &uid(2), "Page 2", "words");
    h.e.reindex_pack("wiki").await.expect("indexed");
    let before = walk(&h);
    assert!(before.lines().filter(|l| l.starts_with("t ")).count() == 2);
    // The connector's tools changed: the source waits for Reindex, and still knows where its pages are.
    write(h.home.path(), "connectors.yaml", "notion:\n  name: Notion\n  levels:\n    read: [mcp__other__notion-fetch]\n");
    h.e.reload();
    h.e.index_pack("wiki").await.expect("waits");
    assert_eq!(fetches(&h)[0].status, "waiting");
    assert_eq!(walk(&h), before);
    // ... and so does a source skipped because its connector lost the tool.
    write(h.home.path(), "connectors.yaml", "notion:\n  name: Notion\n  levels:\n    read: [mcp__claude_ai_Notion__notion-search]\n");
    h.e.reload();
    h.e.reindex_pack("wiki").await.expect("skipped");
    assert_eq!((fetches(&h)[0].status.as_str(), walk(&h)), ("skipped", before));
}

#[tokio::test]
async fn a_page_that_cannot_be_converted_has_had_its_turn_and_is_not_read_again_for_a_day() {
    let h = harness(&tree(&uid(1)));
    read_with(&h, &uid(1), "Handbook", "How we work.", &[uid(2), uid(3)]);
    // Too large to index (400 KB of text): a failure for good, whatever else is read.
    session(&h, &[(FETCH, input(&uid(2)), Ok(answer(&uid(2), "Big", &"words ".repeat(80_000))))]);
    read(&h, &uid(3), "Page 3", "small words");
    h.e.reindex_pack("wiki").await.expect("indexed");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.detail.contains("larger than 400 KB") && f.detail.contains("1 that could not be read wait"), "{f:?}");
    assert_eq!(found(&h, "small"), 1);
    let big = walk(&h).lines().find(|l| l.starts_with(&format!("t {} ", uid(2)))).map(str::to_string).expect("tracked");
    assert!(!big.ends_with(" 0"), "its turn counted: {big}");
    assert!(walk(&h).lines().any(|l| l.starts_with(&format!("h {} ", uid(2)))));
}
