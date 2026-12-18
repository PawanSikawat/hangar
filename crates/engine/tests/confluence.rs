//! Confluence pages and page trees through the owner's Atlassian connector
//! (#15 slice 3c): every call pinned by Hangar's approver, answers read by
//! Hangar and checked against the source's site, one session per page,
//! careful removals, failures that wait only when they would happen again.

use std::path::Path;
use std::sync::Arc;

use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_store::Store;
use serde_json::{Value, json};

const PAGE: &str = "mcp__claude_ai_Atlassian__getConfluencePage";
const LIST: &str = "mcp__claude_ai_Atlassian__getConfluencePageDescendants";
const SITE: &str = "example.atlassian.net";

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
    write(r, "connectors.yaml", &format!("atlassian:\n  name: Atlassian\n  levels:\n    read: [{PAGE}, {LIST}]\n"));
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

fn page_input(id: &str) -> Value {
    json!({ "cloudId": SITE, "pageId": id, "contentFormat": "adf" })
}

fn list_input(id: &str, cursor: Option<&str>) -> Value {
    let mut v = json!({ "cloudId": SITE, "pageId": id, "limit": 250, "depth": 10 });
    if let Some(c) = cursor {
        v["cursor"] = Value::from(c);
    }
    v
}

/// A page answer as the connector gives it.
fn page(id: &str, title: &str, words: &str, site: &str) -> String {
    json!({ "content": { "totalCount": 1, "nodes": [{
        "id": id, "type": "page", "status": "current", "title": title, "lastModified": "",
        "_links": { "base": format!("https://{site}/wiki") },
        "body": { "type": "doc", "content": [
            { "type": "heading", "attrs": { "level": 2 }, "content": [{ "type": "text", "text": "Steps" }] },
            { "type": "paragraph", "content": [{ "type": "text", "text": words }] }
        ], "version": 1 }
    }] } })
    .to_string()
}

fn read(h: &H, id: &str, title: &str, words: &str) {
    session(h, &[(PAGE, page_input(id), Ok(page(id, title, words, SITE)))]);
}

fn listing(pages: &[(&str, &str)], next: Option<&str>) -> String {
    let results: Vec<Value> = pages
        .iter()
        .map(|(id, modified)| json!({ "id": id, "status": "current", "title": format!("Page {id}"), "type": "page", "lastModified": modified }))
        .collect();
    let mut links = json!({ "base": format!("https://{SITE}/wiki") });
    if let Some(c) = next {
        links["next"] = Value::from(format!("/wiki/api/v2/pages/1/descendants?limit=250&cursor={c}"));
    }
    json!({ "results": results, "_links": links }).to_string()
}

fn list(h: &H, pages: &[(&str, &str)]) {
    session(h, &[(LIST, list_input("1", None), Ok(listing(pages, None)))]);
}

const NOT_FOUND: &str =
    "Failed to get page: 404 Not Found. Details: {\"errors\":[{\"status\":404,\"title\":\"Cannot find a page with id [ID]\"}]}";

fn fetches(h: &H) -> Vec<hangar_store::Fetch> {
    h.e.knowledge_index("wiki").expect("view").index.map(|i| i.fetches).unwrap_or_default()
}

fn found(h: &H, q: &str) -> usize {
    h.e.search_knowledge("wiki", q).expect("search").len()
}

/// Make the last fetch older than the hourly limit, as a later refresh sees it.
fn an_hour_later(h: &H, hours: i64) {
    let ix = hangar_store::KnowledgeIndex::open(&h.home.path().join("index.db")).expect("index");
    let mut row = ix.pack("wiki").expect("read").expect("row");
    for f in &mut row.fetches {
        f.at = f.at.map(|t| t - chrono::Duration::hours(hours));
    }
    ix.set_pack(&row).expect("write");
}

/// Move a page that failed for good past its 24-hour hold.
fn a_day_later(h: &H) {
    let ix = hangar_store::KnowledgeIndex::open(&h.home.path().join("index.db")).expect("index");
    let mut row = ix.pack("wiki").expect("read").expect("row");
    for f in &mut row.fetches {
        f.at = f.at.map(|t| t - chrono::Duration::hours(2));
        f.version = f.version.as_ref().map(|v| v.replace("@until:", "@until:1999-"));
    }
    ix.set_pack(&row).expect("write");
}

const ONE: &str = "  - { type: confluence, connector: atlassian, site: example.atlassian.net, page: '7' }\n";
const TREE: &str = "  - { type: confluence, connector: atlassian, site: example.atlassian.net, page: '1', tree: true }\n";

#[tokio::test]
async fn a_page_is_read_through_one_pinned_call_and_compared_by_its_text() {
    let h = harness(ONE);
    h.e.index_pack("wiki").await.expect("waits");
    assert_eq!(fetches(&h)[0].status, "waiting");
    assert!(h.exec.requests().is_empty(), "the owner starts it");
    read(&h, "7", "Release checklist", "Sign the tarball.");
    let r = h.e.reindex_pack("wiki").await.expect("indexed");
    assert_eq!(r.read, 1, "{r:?} {:?}", fetches(&h));
    let f = &fetches(&h)[0];
    assert_eq!((f.status.as_str(), f.title.as_deref()), ("changed", Some("Release checklist")), "{f:?}");
    assert_eq!(h.e.search_knowledge("wiki", "tarball").expect("search")[0].key, "0/7#Release checklist/Steps");
    let req = &h.exec.requests()[0];
    assert!(req.grants.connector_tools.is_empty() && req.grants.programs.is_empty(), "nothing pre-allowed");
    assert!(req.prompt.contains(&format!("`{PAGE}` with exactly this input: {}", page_input("7"))), "{}", req.prompt);
    assert!(!req.approver.as_ref().expect("approver").expect.parent().expect("dir").exists(), "the session folder is gone");
    // Within the hour a refresh does nothing; later it reads to compare, and the same text is unchanged.
    h.e.index_pack("wiki").await.expect("too soon");
    assert_eq!(h.exec.requests().len(), 1);
    an_hour_later(&h, 2);
    read(&h, "7", "Release checklist", "Sign the tarball.");
    let same = h.e.index_pack("wiki").await.expect("same");
    assert_eq!((same.read, fetches(&h)[0].status.as_str()), (0, "unchanged"));
    assert!(fetches(&h)[0].detail.contains("its text is the same"));
    // A renamed page is a change (the title is part of its text).
    an_hour_later(&h, 2);
    read(&h, "7", "Release checklist v2", "Sign the tarball.");
    let renamed = h.e.index_pack("wiki").await.expect("renamed");
    assert_eq!((renamed.read, fetches(&h)[0].status.as_str()), (1, "changed"));
    assert_eq!(h.e.search_knowledge("wiki", "tarball").expect("search")[0].key, "0/7#Release checklist v2/Steps");
}

#[tokio::test]
async fn a_page_that_is_gone_is_removed_and_only_the_exact_404_says_so() {
    let h = harness(ONE);
    read(&h, "7", "Release checklist", "Sign the tarball.");
    h.e.reindex_pack("wiki").await.expect("indexed");
    // A 404 for another page, or a site error, is not this page gone.
    session(&h, &[(PAGE, page_input("7"), Err(NOT_FOUND.replace("ID", "77")))]);
    h.e.reindex_pack("wiki").await.expect("kept");
    assert_eq!((fetches(&h)[0].status.as_str(), found(&h, "tarball")), ("failed", 1));
    assert_eq!(fetches(&h)[0].title.as_deref(), Some("Release checklist"), "the title stays");
    session(&h, &[(PAGE, page_input("7"), Err(NOT_FOUND.replace("ID", "7")))]);
    h.e.reindex_pack("wiki").await.expect("gone");
    let f = &fetches(&h)[0];
    assert!(f.status == "removed" && f.detail.contains("no longer shared"), "{f:?}");
    assert_eq!(found(&h, "tarball"), 0, "its text is no longer served");
    // Visible again: the next Reindex brings it back.
    read(&h, "7", "Release checklist", "Sign the tarball.");
    h.e.reindex_pack("wiki").await.expect("back");
    assert_eq!(found(&h, "tarball"), 1);
    // Archived by its owner: removed, never kept as a failure.
    let archived = page("7", "Release checklist", "Sign the tarball.", SITE).replace("\"current\"", "\"archived\"");
    session(&h, &[(PAGE, page_input("7"), Ok(archived))]);
    h.e.reindex_pack("wiki").await.expect("archived");
    assert_eq!((fetches(&h)[0].status.as_str(), found(&h, "tarball")), ("removed", 0));
}

#[tokio::test]
async fn an_outage_is_tried_again_and_a_failure_for_good_waits_a_day() {
    let h = harness(ONE);
    read(&h, "7", "Release checklist", "Sign the tarball.");
    h.e.reindex_pack("wiki").await.expect("indexed");
    // A rate limit keeps the index, and the next refresh reads again.
    an_hour_later(&h, 2);
    session(&h, &[(PAGE, page_input("7"), Err("429 Too Many Requests".into()))]);
    h.e.index_pack("wiki").await.expect("limited");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.detail.contains("429") && f.version.is_none(), "{f:?}");
    assert_eq!(found(&h, "tarball"), 1);
    // An answer from another site: refused, and not read again for a day.
    an_hour_later(&h, 2);
    session(&h, &[(PAGE, page_input("7"), Ok(page("7", "Release checklist", "planted", "other.atlassian.net")))]);
    h.e.index_pack("wiki").await.expect("other site");
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("another site") && f.version.as_deref().is_some_and(|v| v.starts_with("7@until:")), "{f:?}");
    assert_eq!((found(&h, "planted"), found(&h, "tarball")), (0, 1));
    an_hour_later(&h, 2);
    let before = h.exec.requests().len();
    h.e.index_pack("wiki").await.expect("held");
    assert_eq!(h.exec.requests().len(), before, "held: no session");
    assert!(fetches(&h)[0].detail.contains("read again after"), "{:?}", fetches(&h));
    // After the day, it is read again.
    a_day_later(&h);
    read(&h, "7", "Release checklist", "Sign and hash the tarball.");
    h.e.index_pack("wiki").await.expect("again");
    assert_eq!((fetches(&h)[0].status.as_str(), found(&h, "hash")), ("changed", 1));
    // A page that makes the session call a write tool fails for good; the owner's Reindex tries again at once.
    an_hour_later(&h, 2);
    h.exec.push_transcript(vec![
        json!({"message": {"content": [{"type": "tool_use", "id": "x", "name": "mcp__claude_ai_Atlassian__updateConfluencePage", "input": {"pageId": "7"}}]}}).to_string(),
        json!({"message": {"content": [{"type": "tool_result", "tool_use_id": "x", "is_error": true, "content": "Hangar did not approve this call"}]}}).to_string(),
    ]);
    h.e.index_pack("wiki").await.expect("refused");
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("did not plan (mcp__claude_ai_Atlassian__updateConfluencePage)") && f.version.is_some(), "{f:?}");
    read(&h, "7", "Release checklist", "Sign the tarball.");
    h.e.reindex_pack("wiki").await.expect("owner");
    assert_eq!(fetches(&h)[0].status, "changed");
    // No answer at all.
    an_hour_later(&h, 2);
    h.exec.push_transcript(vec![]);
    h.e.index_pack("wiki").await.expect("silent");
    assert!(fetches(&h)[0].detail.contains("did not answer"), "{:?}", fetches(&h));
}

#[tokio::test]
async fn a_tree_is_listed_then_each_changed_page_read_in_its_own_session() {
    let h = harness(TREE);
    let base = json!({ "base": format!("https://{SITE}/wiki") });
    let mixed = json!({ "results": [
        { "id": "2", "status": "current", "title": "Vote", "type": "page", "lastModified": "T1" },
        { "id": "3", "status": "current", "title": "Rotation", "type": "page", "lastModified": "T1" },
        { "id": "8", "status": "current", "title": "Board", "type": "whiteboard", "lastModified": "T1" },
        { "id": "9", "status": "archived", "title": "Old", "type": "page", "lastModified": "T1" },
    ], "_links": base })
    .to_string();
    session(&h, &[(LIST, list_input("1", None), Ok(mixed.clone()))]);
    read(&h, "1", "Release engineering", "How we release.");
    read(&h, "2", "Vote", "The vote runs 72 hours.");
    read(&h, "3", "Rotation", "Who is on call.");
    let r = h.e.reindex_pack("wiki").await.expect("indexed");
    assert_eq!(r.read, 3, "{:?}", fetches(&h));
    let f = &fetches(&h)[0];
    assert_eq!(f.title.as_deref(), Some("Release engineering"));
    assert!(f.status == "changed" && f.detail.contains("3 pages, 3 read") && f.detail.contains("skipped: 1 whiteboards"), "{f:?}");
    assert_eq!((found(&h, "72 hours"), found(&h, "on call")), (1, 1));
    let reqs = h.exec.requests();
    assert!(
        reqs[0].prompt.contains(&list_input("1", None).to_string()) && !reqs[0].prompt.contains("contentFormat"),
        "the listing has no text"
    );
    assert_eq!(reqs.len(), 4, "one listing, then one session per page");
    // The pack's pages are served at trust low: anyone who can add a page under the tree adds a document.
    assert_eq!(h.e.registry().knowledge["wiki"].spec.served_trust(), hangar_core::enums::Trust::Low);
    // Next refresh: only the root (to compare) and the page whose date changed are read.
    an_hour_later(&h, 2);
    list(&h, &[("2", "T2"), ("3", "T1")]);
    read(&h, "1", "Release engineering", "How we release.");
    read(&h, "2", "Vote", "The vote runs 120 hours.");
    let before = h.exec.requests().len();
    let r = h.e.index_pack("wiki").await.expect("refreshed");
    assert_eq!((r.read, h.exec.requests().len() - before), (1, 3), "{:?}", fetches(&h));
    assert_eq!((found(&h, "120 hours"), found(&h, "72 hours"), found(&h, "on call")), (1, 0, 1));
    // A page that failed for good waits for a change; an outage on another is tried again.
    an_hour_later(&h, 2);
    list(&h, &[("2", "T3"), ("3", "T2")]);
    read(&h, "1", "Release engineering", "How we release.");
    session(&h, &[(PAGE, page_input("2"), Ok("Output too large (2.1MB). Full output saved to: /tmp/x/tool-results/a.txt".into()))]);
    session(&h, &[(PAGE, page_input("3"), Err("503 Service Unavailable".into()))]);
    h.e.index_pack("wiki").await.expect("partly");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.detail.contains("2 not read") && f.detail.contains("too large for one read"), "{f:?}");
    assert_eq!(f.version.as_deref(), Some("2@a1:T3"), "only the failure for good is remembered");
    assert_eq!((found(&h, "120 hours"), found(&h, "on call")), (1, 1), "both keep their last version");
    an_hour_later(&h, 2);
    list(&h, &[("2", "T3"), ("3", "T2")]);
    read(&h, "1", "Release engineering", "How we release.");
    read(&h, "3", "Rotation", "Who is on call this week.");
    let before = h.exec.requests().len();
    h.e.index_pack("wiki").await.expect("waits");
    assert_eq!(h.exec.requests().len() - before, 3, "the listing, the root and the page that had an outage");
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("1 that could not be read wait") && f.version.as_deref() == Some("2@a1:T3"), "{f:?}");
    assert_eq!(found(&h, "this week"), 1);
    // The root has an outage (kept, tried again), and a listed page went between the listing and its read (removed).
    an_hour_later(&h, 2);
    list(&h, &[("2", "T3"), ("3", "T4")]);
    session(&h, &[(PAGE, page_input("1"), Err("503 Service Unavailable".into()))]);
    session(&h, &[(PAGE, page_input("3"), Err(NOT_FOUND.replace("ID", "3")))]);
    h.e.index_pack("wiki").await.expect("root outage");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.detail.contains("503") && f.version.as_deref() == Some("2@a1:T3"), "{f:?}");
    assert_eq!((found(&h, "how we release"), found(&h, "on call")), (1, 0));
}

#[tokio::test]
async fn a_tree_whose_pages_vanish_waits_for_the_owner_and_a_long_tree_pauses_removals() {
    let h = harness(TREE);
    list(&h, &[("2", "T1"), ("3", "T1")]);
    read(&h, "1", "Release engineering", "How we release.");
    read(&h, "2", "Vote", "The vote runs 72 hours.");
    read(&h, "3", "Rotation", "Who is on call.");
    h.e.reindex_pack("wiki").await.expect("indexed");
    // One page removed of three: applied.
    an_hour_later(&h, 2);
    list(&h, &[("2", "T1")]);
    read(&h, "1", "Release engineering", "How we release.");
    h.e.index_pack("wiki").await.expect("one gone");
    assert!(fetches(&h)[0].detail.contains("1 removed"), "{:?}", fetches(&h));
    assert_eq!(found(&h, "on call"), 0);
    // The root gone (its listing a 404): everything would go, so nothing goes until Reindex.
    an_hour_later(&h, 2);
    session(&h, &[(LIST, list_input("1", None), Err(NOT_FOUND.replace("ID", "1")))]);
    h.e.index_pack("wiki").await.expect("held");
    let f = &fetches(&h)[0];
    assert!(f.status == "waiting" && f.detail.contains("2 of 2 pages would be removed"), "{f:?}");
    assert_eq!(found(&h, "72 hours"), 1);
    session(&h, &[(LIST, list_input("1", None), Err(NOT_FOUND.replace("ID", "1")))]);
    h.e.reindex_pack("wiki").await.expect("confirmed");
    assert_eq!((found(&h, "72 hours"), found(&h, "release")), (0, 0));
    // A listing past its parts: what came is indexed, removals are paused.
    list(&h, &[("2", "T1")]);
    read(&h, "1", "Release engineering", "How we release.");
    read(&h, "2", "Vote", "The vote runs 72 hours.");
    h.e.reindex_pack("wiki").await.expect("back");
    an_hour_later(&h, 2);
    session(&h, &[(LIST, list_input("1", None), Ok(listing(&[("4", "T1")], Some("c1"))))]);
    session(&h, &[(LIST, list_input("1", Some("c1")), Ok(listing(&[("4", "T1"), ("5", "T1")], Some("c2"))))]);
    session(&h, &[(LIST, list_input("1", Some("c2")), Ok(listing(&[("6", "T1")], Some("c3"))))]);
    session(&h, &[(LIST, list_input("1", Some("c3")), Ok(listing(&[("7", "")], Some("c4"))))]);
    read(&h, "1", "Release engineering", "How we release.");
    for id in ["4", "5", "6"] {
        read(&h, id, &format!("Page {id}"), &format!("page {id} words"));
    }
    h.e.index_pack("wiki").await.expect("long");
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("4 pages, 3 read"), "the page in two parts counts once: {f:?}");
    assert!(f.detail.contains("more than 4 pages under it") && f.detail.contains("removals are paused"), "{f:?}");
    assert!(f.detail.contains("1 listed without a date"), "{f:?}");
    assert_eq!((found(&h, "72 hours"), found(&h, "words")), (1, 3), "page 2 is not in this listing, yet not removed");
}

#[tokio::test]
async fn a_large_tree_is_read_25_pages_at_a_time() {
    let h = harness(TREE);
    let ids: Vec<String> = (10..40).map(|n| n.to_string()).collect();
    let pages: Vec<(&str, &str)> = ids.iter().map(|i| (i.as_str(), "T1")).collect();
    list(&h, &pages);
    read(&h, "1", "Release engineering", "How we release.");
    for id in ids.iter().take(25) {
        read(&h, id, "P", "words");
    }
    h.e.reindex_pack("wiki").await.expect("first part");
    let f = &fetches(&h)[0];
    assert!(f.detail.contains("31 pages, 26 read") && f.detail.contains("5 more at the next refresh, or click Reindex"), "{f:?}");
    // Reindex again at once: the rest.
    list(&h, &pages);
    read(&h, "1", "Release engineering", "How we release.");
    for id in ids.iter().skip(25) {
        read(&h, id, "P", "words");
    }
    let r = h.e.reindex_pack("wiki").await.expect("the rest");
    assert_eq!(r.read, 5, "{:?}", fetches(&h));
    assert_eq!(fetches(&h)[0].status, "changed");
}

#[tokio::test]
async fn a_listing_that_fails_or_misanswers_keeps_the_index() {
    let h = harness(TREE);
    list(&h, &[("2", "T1")]);
    read(&h, "1", "Release engineering", "How we release.");
    read(&h, "2", "Vote", "The vote runs 72 hours.");
    h.e.reindex_pack("wiki").await.expect("indexed");
    let other = listing(&[], None).replace(SITE, "other.atlassian.net");
    for (answer, says) in
        [(Err("401 Unauthorized".to_string()), "401"), (Ok(other), "another site"), (Ok("not json".to_string()), "not JSON")]
    {
        session(&h, &[(LIST, list_input("1", None), answer)]);
        h.e.reindex_pack("wiki").await.expect("kept");
        let f = &fetches(&h)[0];
        assert!(f.status == "failed" && f.detail.contains(says), "{says}: {f:?}");
        assert_eq!(found(&h, "72 hours"), 1);
    }
    h.exec.push_transcript(vec![
        json!({"message": {"content": [{"type": "tool_use", "id": "x", "name": "mcp__claude_ai_Atlassian__createConfluencePage", "input": {}}]}}).to_string(),
    ]);
    h.e.reindex_pack("wiki").await.expect("refused");
    assert!(fetches(&h)[0].detail.contains("did not plan"), "{:?}", fetches(&h));
    h.exec.push_transcript(vec![]);
    h.e.reindex_pack("wiki").await.expect("silent");
    assert!(fetches(&h)[0].detail.contains("did not answer"), "{:?}", fetches(&h));
    // The root that cannot be read keeps its copy; the listing still applies.
    list(&h, &[("2", "T2")]);
    session(&h, &[(PAGE, page_input("1"), Ok(page("1", "Release engineering", "x", "other.atlassian.net")))]);
    read(&h, "2", "Vote", "The vote runs 96 hours.");
    h.e.reindex_pack("wiki").await.expect("root failed");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.version.as_deref().is_some_and(|v| v.contains("1@until:")), "{f:?}");
    assert_eq!((found(&h, "how we release"), found(&h, "96 hours")), (1, 1));
    // Held: the root is not read at the next refresh.
    an_hour_later(&h, 2);
    list(&h, &[("2", "T2")]);
    let before = h.exec.requests().len();
    h.e.index_pack("wiki").await.expect("held");
    assert_eq!(h.exec.requests().len() - before, 1, "the listing only");
    assert!(fetches(&h)[0].detail.contains("1 that could not be read wait"), "{:?}", fetches(&h));
    // A root that is gone counts as a removal like any page.
    a_day_later(&h);
    list(&h, &[("2", "T2")]);
    session(&h, &[(PAGE, page_input("1"), Err(NOT_FOUND.replace("ID", "1")))]);
    h.e.reindex_pack("wiki").await.expect("root gone");
    assert_eq!((found(&h, "how we release"), found(&h, "96 hours")), (0, 1));
}

#[tokio::test]
async fn a_connector_without_the_confluence_tools_is_a_problem_and_the_source_is_skipped() {
    let h = harness(TREE);
    write(h.home.path(), "connectors.yaml", &format!("atlassian:\n  name: Atlassian\n  levels:\n    read: [{PAGE}]\n"));
    h.e.reload();
    let problems = &h.e.registry().problems;
    assert!(problems.iter().any(|p| p.message.contains("getConfluencePageDescendants")), "{problems:#?}");
    h.e.reindex_pack("wiki").await.expect("skipped");
    let f = &fetches(&h)[0];
    assert!(f.status == "skipped" && f.detail.contains("does not list the Confluence tools"), "{f:?}");
    write(h.home.path(), "connectors.yaml", "other:\n  name: Other\n");
    h.e.reload();
    assert!(h.e.registry().problems.iter().any(|p| p.message.contains("connector `atlassian` is not in connectors.yaml")));
}
