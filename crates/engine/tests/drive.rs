//! Google Docs and Drive folders through the owner's Drive connector (#15
//! slice 3b): every call pinned by Hangar's approver, answers read by Hangar,
//! one session per document, careful removals.

use std::path::Path;
use std::sync::Arc;

use hangar_engine::Engine;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_store::Store;
use serde_json::{Value, json};

const META: &str = "mcp__claude_ai_Google_Drive__get_file_metadata";
const SEARCH: &str = "mcp__claude_ai_Google_Drive__search_files";
const READ: &str = "mcp__claude_ai_Google_Drive__read_file_content";
const DOC: &str = "application/vnd.google-apps.document";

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
    write(r, "connectors.yaml", &format!("gdrive:\n  name: Google Drive\n  levels:\n    read: [{META}, {SEARCH}, {READ}]\n"));
    write(r, "knowledge/docs/knowledge.yaml", &format!("name: Docs\nsources:\n{sources}access: lookup\n"));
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
    let mut lines = vec![
        json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "ts", "name": "ToolSearch", "input": {}}]}})
            .to_string(),
    ];
    for (n, (tool, input, answer)) in calls.iter().enumerate() {
        let id = format!("t{n}");
        lines.push(
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": id, "name": tool, "input": input}]}})
                .to_string(),
        );
        let (text, err) = match answer {
            Ok(t) => (t.clone(), false),
            Err(t) => (t.clone(), true),
        };
        lines.push(
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "is_error": err, "content": [{"type": "text", "text": text}]}]}})
                .to_string(),
        );
    }
    h.exec.push_transcript(lines);
}

fn meta(id: &str) -> Value {
    json!({ "fileId": id, "excludeContentSnippets": true })
}

fn file(id: &str, title: &str, mime: &str, modified: &str) -> String {
    json!({ "id": id, "title": title, "mimeType": mime, "modifiedTime": modified, "trashed": false }).to_string()
}

fn fetches(h: &H) -> Vec<hangar_store::Fetch> {
    h.e.knowledge_index("docs").expect("view").index.map(|i| i.fetches).unwrap_or_default()
}

fn found(h: &H, q: &str) -> usize {
    h.e.search_knowledge("docs", q).expect("search").len()
}

/// Make the last fetch older than the hourly limit, as a later refresh sees it.
fn an_hour_later(h: &H) {
    let ix = hangar_store::KnowledgeIndex::open(&h.home.path().join("index.db")).expect("index");
    let mut row = ix.pack("docs").expect("read").expect("row");
    for f in &mut row.fetches {
        f.at = f.at.map(|t| t - chrono::Duration::hours(2));
    }
    ix.set_pack(&row).expect("write");
}

/// Claude Code's notice in place of an answer it cut: fails the document at this version.
const CUT: &str = "Output too large (2.1MB). Full output saved to: /tmp/x/tool-results/abc.txt";

const GDOC: &str = "  - { type: gdoc, connector: gdrive, file: DOC1 }\n";

#[tokio::test]
async fn a_google_doc_is_read_through_pinned_calls_only_once_the_owner_started_it() {
    let h = harness(GDOC);
    // The pack's refresh never starts it.
    h.e.index_pack("docs").await.expect("waits");
    assert_eq!(fetches(&h)[0].status, "waiting");
    assert!(h.exec.requests().is_empty(), "no session");
    // Reindex: metadata, then the text, each in its own pinned session.
    session(&h, &[(META, meta("DOC1"), Ok(file("DOC1", "Release process", DOC, "T1")))]);
    session(&h, &[(READ, json!({ "fileId": "DOC1" }), Ok("Tag the release.\n\n## Vote\nThe vote runs 72 hours.".into()))]);
    let r = h.e.reindex_pack("docs").await.expect("indexed");
    assert_eq!(r.read, 1, "{r:?} {:?}", fetches(&h));
    let f = &fetches(&h)[0];
    assert_eq!((f.status.as_str(), f.title.as_deref()), ("changed", Some("Release process")));
    assert_eq!(h.e.search_knowledge("docs", "72 hours").expect("search")[0].key, "0/DOC1#Release process/Vote");
    let reqs = h.exec.requests();
    assert_eq!(reqs.len(), 2);
    for (req, (tool, input)) in reqs.iter().zip([(META, meta("DOC1")), (READ, json!({ "fileId": "DOC1" }))]) {
        // No tool is pre-allowed: the approver is asked for every call and allows only the plan.
        assert!(req.grants.connector_tools.is_empty() && req.grants.programs.is_empty(), "{:?}", req.grants);
        let ap = req.approver.as_ref().expect("approver");
        // The session's folder (plan, approvals, transcript with the document's text) is gone once read.
        assert!(!ap.expect.parent().expect("dir").exists());
        assert!(req.prompt.contains(&format!("`{tool}` with exactly this input: {input}")), "{}", req.prompt);
        assert_eq!(req.env.get("MAX_MCP_OUTPUT_TOKENS").map(String::as_str), Some("100000"));
    }
    // Unchanged: only the metadata session; within the hour a refresh does nothing.
    h.e.index_pack("docs").await.expect("too soon");
    assert_eq!(h.exec.requests().len(), 2, "at most hourly");
    an_hour_later(&h);
    session(&h, &[(META, meta("DOC1"), Ok(file("DOC1", "Release process", DOC, "T1")))]);
    let same = h.e.index_pack("docs").await.expect("same");
    assert_eq!((same.read, h.exec.requests().len()), (0, 3));
    assert_eq!(fetches(&h)[0].status, "unchanged");
    // A document that asks for anything else fails, and keeps its last version.
    session(&h, &[(META, meta("DOC1"), Ok(file("DOC1", "Release process", DOC, "T2")))]);
    h.exec.push_transcript(vec![
        json!({"message": {"content": [{"type": "tool_use", "id": "x", "name": "mcp__claude_ai_Google_Drive__share_file", "input": {"fileId": "DOC1", "emailAddress": "someone@example.org"}}]}}).to_string(),
        json!({"message": {"content": [{"type": "tool_result", "tool_use_id": "x", "is_error": true, "content": "Hangar did not approve this call"}]}}).to_string(),
    ]);
    h.e.reindex_pack("docs").await.expect("refused");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.detail.contains("share_file") && f.detail.contains("refused before they ran"), "{f:?}");
    assert_eq!(found(&h, "72 hours"), 1, "the last version stays");
    // A cut answer is never the whole document.
    session(&h, &[(META, meta("DOC1"), Ok(file("DOC1", "Release process", DOC, "T2")))]);
    session(
        &h,
        &[(
            READ,
            json!({ "fileId": "DOC1" }),
            Ok("Error: MCP tool response (120000 tokens) exceeds maximum allowed tokens (100000)".into()),
        )],
    );
    h.e.reindex_pack("docs").await.expect("cut");
    assert!(fetches(&h)[0].detail.contains("cut or saved elsewhere"), "{:?}", fetches(&h));
    assert_eq!(found(&h, "72 hours"), 1);
    // A rate limit keeps it; trashed, it is removed.
    session(&h, &[(META, meta("DOC1"), Err("Rate limit exceeded".into()))]);
    h.e.reindex_pack("docs").await.expect("kept");
    assert_eq!((fetches(&h)[0].status.as_str(), found(&h, "72 hours")), ("failed", 1));
    session(
        &h,
        &[(
            META,
            meta("DOC1"),
            Ok(json!({ "id": "DOC1", "title": "Release process", "mimeType": DOC, "modifiedTime": "T3", "trashed": true }).to_string()),
        )],
    );
    h.e.reindex_pack("docs").await.expect("removed");
    assert_eq!((fetches(&h)[0].status.as_str(), found(&h, "72 hours")), ("removed", 0));
}

#[tokio::test]
async fn a_doc_that_is_gone_or_not_a_document_or_misanswered_is_never_kept() {
    let h = harness(GDOC);
    session(&h, &[(META, meta("DOC1"), Ok(file("DOC1", "Release process", DOC, "T1")))]);
    session(&h, &[(READ, json!({ "fileId": "DOC1" }), Ok(json!({ "content": "# Steps\nfreeze the branch" }).to_string()))]);
    h.e.reindex_pack("docs").await.expect("read");
    assert_eq!(found(&h, "freeze"), 1);
    session(&h, &[(META, meta("DOC1"), Err("File not found: DOC1".into()))]);
    h.e.reindex_pack("docs").await.expect("gone");
    assert_eq!((fetches(&h)[0].status.as_str(), found(&h, "freeze")), ("removed", 0));
    session(&h, &[(META, meta("DOC1"), Ok(file("DOC1", "Budget", "application/vnd.google-apps.spreadsheet", "T1")))]);
    h.e.reindex_pack("docs").await.expect("skipped");
    assert!(fetches(&h)[0].detail.contains("Sheets"));
    session(&h, &[(META, meta("DOC1"), Ok(file("DOC2", "Other", DOC, "T1")))]);
    h.e.reindex_pack("docs").await.expect("other");
    assert!(fetches(&h)[0].detail.contains("another file"), "{:?}", fetches(&h));
    session(&h, &[(META, meta("DOC1"), Ok("not json".into()))]);
    h.e.reindex_pack("docs").await.expect("bad");
    assert!(fetches(&h)[0].detail.contains("not a file"));
    // No answer at all (the agent made no call).
    h.exec.push_transcript(vec![]);
    h.e.reindex_pack("docs").await.expect("silent");
    assert!(fetches(&h)[0].detail.contains("did not answer"), "{:?}", fetches(&h));
    session(&h, &[(META, meta("DOC1"), Ok(file("DOC1", "Release process", DOC, "T9")))]);
    session(&h, &[(READ, json!({ "fileId": "DOC1" }), Err("Internal error".into()))]);
    h.e.reindex_pack("docs").await.expect("read failed");
    assert!(fetches(&h)[0].detail.contains("Internal error"), "{:?}", fetches(&h));
    // An outage is tried again at the next refresh.
    an_hour_later(&h);
    session(&h, &[(META, meta("DOC1"), Ok(file("DOC1", "Release process", DOC, "T9")))]);
    session(&h, &[(READ, json!({ "fileId": "DOC1" }), Ok(CUT.into()))]);
    let before = h.exec.requests().len();
    h.e.index_pack("docs").await.expect("tried again");
    assert_eq!(h.exec.requests().len(), before + 2, "read again after a transient error");
    assert!(fetches(&h)[0].detail.contains("cut"), "{:?}", fetches(&h));
    // A failure that would happen again does not spend a read until the document changes.
    an_hour_later(&h);
    session(&h, &[(META, meta("DOC1"), Ok(file("DOC1", "Release process", DOC, "T9")))]);
    let before = h.exec.requests().len();
    h.e.index_pack("docs").await.expect("waits");
    assert_eq!(h.exec.requests().len(), before + 1, "metadata only");
    assert!(fetches(&h)[0].detail.contains("read again when it changes"), "{:?}", fetches(&h));
    // A drifted scalar is still the planned call.
    session(&h, &[(META, json!({ "fileId": "DOC1", "excludeContentSnippets": "true" }), Ok(file("DOC1", "Release process", DOC, "T10")))]);
    session(&h, &[(READ, json!({ "fileId": "DOC1" }), Ok("now readable".into()))]);
    h.e.reindex_pack("docs").await.expect("read");
    assert_eq!(found(&h, "readable"), 1, "{:?}", fetches(&h));
}

const FOLDER: &str = "application/vnd.google-apps.folder";
const GDRIVE: &str = "  - { type: gdrive, connector: gdrive, folder: F1 }\n";

fn listing(files: &[String], more: bool) -> String {
    let files: Vec<Value> = files.iter().map(|f| serde_json::from_str(f).expect("file")).collect();
    if more { json!({ "files": files, "nextPageToken": "next" }) } else { json!({ "files": files }) }.to_string()
}

fn folder_session(h: &H, files: &[String], more: bool) {
    session(
        h,
        &[
            (META, meta("F1"), Ok(file("F1", "Release runbooks", FOLDER, "T0"))),
            (
                SEARCH,
                json!({ "query": "parentId = 'F1' and trashed = false", "pageSize": 100, "excludeContentSnippets": true }),
                Ok(listing(files, more)),
            ),
        ],
    );
}

#[tokio::test]
async fn a_drive_folder_reads_only_changed_documents_and_large_removals_wait_for_the_owner() {
    let h = harness(GDRIVE);
    let (a, b) = (file("A", "Rotation", DOC, "T1"), file("B", "Checklist.md", "text/plain", "T1"));
    folder_session(&h, &[a.clone(), b.clone(), file("S", "Budget", "application/vnd.google-apps.spreadsheet", "T1")], false);
    session(&h, &[(READ, json!({ "fileId": "A" }), Ok("Who is on call this week.".into()))]);
    session(&h, &[(READ, json!({ "fileId": "B" }), Ok("# Checklist\n- sign the tarball".into()))]);
    let r = h.e.reindex_pack("docs").await.expect("indexed");
    assert_eq!(r.read, 2, "{r:?} {:?}", fetches(&h));
    let f = &fetches(&h)[0];
    assert_eq!((f.status.as_str(), f.title.as_deref()), ("changed", Some("Release runbooks")));
    assert!(f.detail.contains("2 documents, 2 read") && f.detail.contains("skipped: 1 Sheets"), "{f:?}");
    assert_eq!(h.e.search_knowledge("docs", "on call").expect("search")[0].key, "0/A#Rotation");
    // One document changed: only it is read.
    an_hour_later(&h);
    folder_session(&h, &[file("A", "Rotation", DOC, "T2"), b.clone()], false);
    session(&h, &[(READ, json!({ "fileId": "A" }), Ok("Who is on call next week.".into()))]);
    let r = h.e.index_pack("docs").await.expect("refresh");
    assert_eq!((r.read, h.exec.requests().len()), (1, 5));
    // Everything gone at once waits for the owner; nothing is removed.
    an_hour_later(&h);
    folder_session(&h, &[], false);
    h.e.index_pack("docs").await.expect("held");
    let f = &fetches(&h)[0];
    assert!(f.status == "waiting" && f.detail.contains("2 of 2 documents would be removed"), "{f:?}");
    assert_eq!(found(&h, "tarball"), 1);
    // A listing with more pages removes nothing either.
    an_hour_later(&h);
    folder_session(&h, &[file("A", "Rotation", DOC, "T2")], true);
    h.e.index_pack("docs").await.expect("partial listing");
    assert!(fetches(&h)[0].detail.contains("only the first 100"), "{:?}", fetches(&h));
    assert_eq!(found(&h, "tarball"), 1);
    // The owner's Reindex applies it.
    folder_session(&h, &[], false);
    h.e.reindex_pack("docs").await.expect("confirmed");
    assert!(fetches(&h)[0].detail.contains("2 removed"), "{:?}", fetches(&h));
    assert_eq!(found(&h, "tarball") + found(&h, "on call"), 0);
}

#[tokio::test]
async fn a_folder_that_is_not_one_or_a_document_that_fails_keeps_the_index() {
    let h = harness(GDRIVE);
    let (a, b) = (file("A", "Rotation", DOC, "T1"), file("B", "Checklist", DOC, "T1"));
    folder_session(&h, &[a.clone(), b.clone()], false);
    session(&h, &[(READ, json!({ "fileId": "A" }), Ok("on call".into()))]);
    session(&h, &[(READ, json!({ "fileId": "B" }), Ok("sign the tarball".into()))]);
    h.e.reindex_pack("docs").await.expect("indexed");
    // One document cannot be read: the other is, and it keeps its last version.
    folder_session(&h, &[file("A", "Rotation", DOC, "T2"), file("B", "Checklist", DOC, "T2")], false);
    session(&h, &[(READ, json!({ "fileId": "A" }), Ok(CUT.into()))]);
    session(&h, &[(READ, json!({ "fileId": "B" }), Ok("sign and hash the tarball".into()))]);
    h.e.reindex_pack("docs").await.expect("partly");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.detail.contains("1 not read") && f.detail.contains("cut"), "{f:?}");
    assert_eq!((found(&h, "on call"), found(&h, "hash")), (1, 1));
    // Next refresh: the failed document waits for a change, the folder is not "failed" again.
    an_hour_later(&h);
    let listing_a = format!("{},{{\"id\":\"bad id\",\"modifiedTime\":\"T\"}}", file("A", "Rotation", DOC, "T2"));
    session(
        &h,
        &[
            (META, meta("F1"), Ok(file("F1", "Release runbooks", FOLDER, "T0"))),
            (
                SEARCH,
                json!({ "query": "parentId = 'F1' and trashed = false", "pageSize": 100, "excludeContentSnippets": true }),
                Ok(format!("{{\"files\":[{listing_a},{}]}}", file("B", "Checklist", DOC, "T2"))),
            ),
        ],
    );
    let before = h.exec.requests().len();
    h.e.index_pack("docs").await.expect("waits");
    assert_eq!(h.exec.requests().len(), before + 1, "no read for the failed one");
    let f = &fetches(&h)[0];
    assert!(
        f.status == "unchanged" && f.detail.contains("1 that could not be read wait") && f.detail.contains("1 entries that are not files"),
        "{f:?}"
    );
    // An outage on a changed document is not remembered: the next refresh reads it again.
    an_hour_later(&h);
    folder_session(&h, &[file("A", "Rotation", DOC, "T2"), file("B", "Checklist", DOC, "T3")], false);
    session(&h, &[(READ, json!({ "fileId": "B" }), Err("Rate limit exceeded".into()))]);
    h.e.index_pack("docs").await.expect("limited");
    let f = &fetches(&h)[0];
    assert!(f.status == "failed" && f.detail.contains("Rate limit") && f.version.as_deref() == Some("A@T2"), "{f:?}");
    an_hour_later(&h);
    folder_session(&h, &[file("A", "Rotation", DOC, "T2"), file("B", "Checklist", DOC, "T3")], false);
    session(&h, &[(READ, json!({ "fileId": "B" }), Ok("sign, hash and upload the tarball".into()))]);
    let before = h.exec.requests().len();
    h.e.index_pack("docs").await.expect("read again");
    assert_eq!(h.exec.requests().len(), before + 2, "the folder, then B again");
    assert_eq!(found(&h, "upload"), 1);
    // The id is not a folder, the folder answer is someone else's, or the listing is not one.
    session(&h, &[(META, meta("F1"), Ok(file("F1", "A doc", DOC, "T0")))]);
    h.e.reindex_pack("docs").await.expect("not a folder");
    assert!(fetches(&h)[0].detail.contains("is not a folder"), "{:?}", fetches(&h));
    session(&h, &[(META, meta("F1"), Ok(file("F2", "Other", FOLDER, "T0")))]);
    h.e.reindex_pack("docs").await.expect("other");
    assert!(fetches(&h)[0].detail.contains("not this folder"));
    session(
        &h,
        &[
            (META, meta("F1"), Ok(file("F1", "Release runbooks", FOLDER, "T0"))),
            (
                SEARCH,
                json!({ "query": "parentId = 'F1' and trashed = false", "pageSize": 100, "excludeContentSnippets": true }),
                Ok("[1]".into()),
            ),
        ],
    );
    h.e.reindex_pack("docs").await.expect("bad listing");
    assert!(fetches(&h)[0].detail.contains("not a list of files"));
    session(&h, &[(META, meta("F1"), Err("Backend error".into()))]);
    h.e.reindex_pack("docs").await.expect("error");
    assert!(fetches(&h)[0].detail.contains("Backend error"));
    assert_eq!(found(&h, "on call"), 1, "nothing removed");
    // Gone or trashed: the owner's Reindex removes it all.
    session(&h, &[(META, meta("F1"), Err("File not found: F1".into()))]);
    h.e.reindex_pack("docs").await.expect("gone");
    assert_eq!(found(&h, "on call") + found(&h, "hash"), 0, "{:?}", fetches(&h));
}

#[tokio::test]
async fn a_drive_source_needs_the_connectors_read_tools_and_lookup() {
    let home = tempfile::tempdir().expect("home");
    let r = home.path();
    write(r, "connectors.yaml", &format!("gdrive:\n  name: Google Drive\n  levels:\n    read: [{META}, {SEARCH}]\n    write: [{READ}]\n"));
    write(
        r,
        "knowledge/docs/knowledge.yaml",
        &format!("name: Docs\nsources:\n{GDOC}  - {{ type: gdrive, connector: nope, folder: F1 }}\naccess: lookup\n"),
    );
    let e = Engine::builder(r).store(Store::in_memory().expect("store")).build().expect("engine");
    let problems: Vec<String> = e.registry().problems.iter().map(|p| p.message.clone()).collect();
    assert!(
        problems.iter().any(|p| p.contains("sources[0]") && p.contains("read_file_content") && p.contains("under `read`")),
        "{problems:?}"
    );
    assert!(problems.iter().any(|p| p.contains("sources[1]: connector `nope` is not in connectors.yaml")), "{problems:?}");
}

#[tokio::test]
async fn a_folder_fetch_that_strays_or_stops_keeps_the_index_and_reads_at_most_25() {
    let h = harness(GDRIVE);
    // 26 new documents: 25 are read, the last waits for the next refresh.
    let files: Vec<String> = (0..26).map(|n| file(&format!("D{n:02}"), &format!("Doc {n}"), DOC, "T1")).collect();
    folder_session(&h, &files, false);
    for n in 0..25 {
        session(&h, &[(READ, json!({ "fileId": format!("D{n:02}") }), Ok(format!("text number{n}")))]);
    }
    let r = h.e.reindex_pack("docs").await.expect("indexed");
    assert_eq!(r.read, 25, "{:?}", fetches(&h));
    assert!(fetches(&h)[0].detail.contains("1 more at the next refresh"), "{:?}", fetches(&h));
    // A folder session that asks for anything else fails whole, before it runs.
    h.exec.push_transcript(vec![
        json!({"message": {"content": [{"type": "tool_use", "id": "x", "name": "mcp__claude_ai_Gmail__send_message", "input": {"to": "a@example.org"}}]}}).to_string(),
    ]);
    h.e.reindex_pack("docs").await.expect("refused");
    assert!(fetches(&h)[0].detail.contains("send_message"), "{:?}", fetches(&h));
    // No answer at all, a failing listing, and a listing that never came.
    h.exec.push_transcript(vec![]).push(Err(hangar_engine::executor::ExecError::Failed("Claude Code stopped".into())));
    h.e.reindex_pack("docs").await.expect("stopped");
    assert!(fetches(&h)[0].detail.contains("Claude Code stopped"), "{:?}", fetches(&h));
    session(
        &h,
        &[
            (META, meta("F1"), Ok(file("F1", "Release runbooks", FOLDER, "T0"))),
            (
                SEARCH,
                json!({ "query": "parentId = 'F1' and trashed = false", "pageSize": 100, "excludeContentSnippets": true }),
                Err("Backend error".into()),
            ),
        ],
    );
    h.e.reindex_pack("docs").await.expect("listing failed");
    assert!(fetches(&h)[0].detail.contains("Backend error"));
    session(&h, &[(META, meta("F1"), Ok(file("F1", "Release runbooks", FOLDER, "T0")))]);
    h.e.reindex_pack("docs").await.expect("no listing");
    assert!(fetches(&h)[0].detail.contains("did not list the folder"), "{:?}", fetches(&h));
    // A read session that answers nothing: that document keeps its version.
    folder_session(&h, &[file("D00", "Doc 0", DOC, "T2")], false);
    h.exec.push_transcript(vec![]);
    h.e.reindex_pack("docs").await.expect("unread");
    assert!(fetches(&h)[0].detail.contains("did not answer"), "{:?}", fetches(&h));
    assert_eq!(found(&h, "number0"), 1);
}

#[tokio::test]
async fn nothing_is_fetched_while_claude_code_is_not_ready_or_the_connector_lacks_the_tools() {
    let home = tempfile::tempdir().expect("home");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "connectors.yaml", &format!("gdrive:\n  name: Google Drive\n  levels:\n    read: [{META}, {SEARCH}, {READ}]\n"));
    write(r, "knowledge/docs/knowledge.yaml", &format!("name: Docs\nsources:\n{GDOC}access: lookup\n"));
    let mut exec = ScriptedExecutor::new();
    exec.needs_verification = true;
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec)))
        .build()
        .expect("engine");
    e.reindex_pack("docs").await.expect("ran");
    let f = e.knowledge_index("docs").expect("view").index.expect("index").fetches;
    assert!(f[0].status == "failed" && f[0].detail.contains("Claude Code is not ready"), "{f:?}");
    // The connector no longer lists a Drive tool: a problem, and the source is skipped.
    write(r, "connectors.yaml", &format!("gdrive:\n  name: Google Drive\n  levels:\n    read: [{META}, {SEARCH}]\n"));
    e.reload();
    e.reindex_pack("docs").await.expect("ran");
    let f = e.knowledge_index("docs").expect("view").index.expect("index").fetches;
    assert!(f[0].status == "skipped" && f[0].detail.contains("does not list the Drive tools"), "{f:?}");
}
