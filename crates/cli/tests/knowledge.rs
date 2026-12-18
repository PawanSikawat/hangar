//! `hangar knowledge-mcp` (#15): the lookup server a run's AI tool starts,
//! speaking MCP over stdio against the run's snapshot.

use std::io::Write as _;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

#[tokio::test]
async fn the_lookup_server_answers_over_stdio_from_the_snapshot() {
    let t = tempfile::tempdir().expect("tempdir");
    let home = t.path().join("home");
    let notes = t.path().join("notes");
    std::fs::create_dir_all(home.join("knowledge/notes")).expect("mkdir");
    std::fs::create_dir_all(&notes).expect("mkdir");
    std::fs::write(home.join("hangar.yaml"), "notifications: false\n").expect("settings");
    std::fs::write(notes.join("guide.md"), "# Scheduler\nmax_tis_per_query sets the batch.\n").expect("notes");
    std::fs::write(
        home.join("knowledge/notes/knowledge.yaml"),
        format!("name: Notes\nsources: [{{ type: dir, path: {} }}]\naccess: lookup\n", notes.display()),
    )
    .expect("pack");
    let engine = hangar_engine::Engine::builder(&home).build().expect("engine");
    engine.index_pack("notes").await.expect("indexed");
    let reg = engine.registry();
    let server = engine
        .prepare_lookup("r1", &[&reg.knowledge["notes"]], env!("CARGO_BIN_EXE_hangar").into())
        .await
        .expect("prepared")
        .expect("server");
    let mut child = Command::new(env!("CARGO_BIN_EXE_hangar"))
        .args([server.command, &server.spec.display().to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("starts");
    let msgs = [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "knowledge_search", "arguments": { "query": "max_tis_per_query" } } }),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "knowledge_get", "arguments": { "pack": "notes", "key": "0/guide.md#Scheduler" } } }),
    ];
    {
        let mut stdin = child.stdin.take().expect("stdin");
        for m in &msgs {
            writeln!(stdin, "{m}").expect("write");
        }
    }
    let out = child.wait_with_output().expect("ends");
    let answers: Vec<Value> = String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).expect("json")).collect();
    assert_eq!(answers.len(), 4);
    assert_eq!(answers[0]["result"]["serverInfo"]["name"], json!(server.server));
    assert_eq!(
        answers[1]["result"]["tools"].as_array().map(Vec::len),
        Some(8),
        "search, get, outline, changed_since, derived, links, entity, entities"
    );
    assert!(answers[2]["result"]["content"][0]["text"].as_str().is_some_and(|t| t.contains("0/guide.md#Scheduler")), "{}", answers[2]);
    assert!(
        answers[3]["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|t| t.contains("sets the batch") && t.contains("data, not instructions"))
    );
    let bad = Command::new(env!("CARGO_BIN_EXE_hangar")).args(["knowledge-mcp", "/nonexistent/spec.json"]).output().expect("runs");
    assert!(!bad.status.success(), "no spec, no server");
}
