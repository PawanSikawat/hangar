//! Tools Hangar runs, through the built binary: the demo's fake Claude Code
//! and Codex start `hangar tools-mcp` from the flags Hangar gives them, call
//! the tools that need no values, and Hangar logs each call.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

/// A spec with one tool that needs no values (`echo hi there`) and one that does.
fn spec(dir: &Path) -> std::path::PathBuf {
    std::fs::create_dir_all(dir.join("cwd")).expect("cwd");
    let command = |id: &str, args: Value, params: Value| json!({ "id": id, "description": "", "args": args, "params": params });
    let tool = |name: &str, c: Value| json!({ "name": name, "program": "echo", "path": "/bin/echo", "command": c, "env": [] });
    let spec = json!({
        "server": "hangar_tools_test", "log": dir.join("calls.jsonl"), "cwd": dir.join("cwd"), "limit": 10,
        "env": [["PATH", std::env::var("PATH").unwrap_or_default()]],
        "tools": [
            tool("echo_hi", command("hi", json!(["hi", "there"]), json!({}))),
            tool("echo_say", command("say", json!(["said", "{word}"]), json!({ "word": "word" }))),
        ],
    });
    let path = dir.join("spec.json");
    std::fs::write(&path, spec.to_string()).expect("spec");
    path
}

fn run(args: &[String]) -> String {
    let mut child = Command::new(BIN).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("starts");
    child.stdin.take().expect("stdin").write_all(b"# Task: hello\n\nNothing special.\n").expect("prompt");
    let out = child.wait_with_output().expect("finishes");
    assert!(out.status.success());
    String::from_utf8(out.stdout).expect("utf8")
}

fn logged(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("calls.jsonl")).expect("log").lines().map(|l| serde_json::from_str(l).expect("json")).collect()
}

#[test]
fn fake_claude_calls_the_tools_hangar_serves_it() {
    let t = tempfile::tempdir().expect("tempdir");
    let spec = spec(t.path());
    let config = json!({ "mcpServers": { "hangar_tools_test": { "command": BIN, "args": ["tools-mcp", spec] } } }).to_string();
    let out = run(&["fake-claude".into(), "-p".into(), "--mcp-config".into(), config]);
    assert!(out.contains("mcp__hangar_tools__echo_hi"), "{out}");
    assert!(out.contains("hi there"), "the output comes back to the run: {out}");
    assert!(!out.contains("echo_say"), "a tool that needs values is not called");
    let log = logged(t.path());
    assert_eq!(log.iter().map(|c| c["phase"].as_str().unwrap_or_default()).collect::<Vec<_>>(), ["started", "done"]);
    assert_eq!(log[1]["argv"], json!(["echo", "hi", "there"]));

    // A server that cannot start is a failed tool call, not a crash.
    let gone = json!({ "mcpServers": { "hangar_tools_x": { "command": t.path().join("nope"), "args": [] } } }).to_string();
    let out = run(&["fake-claude".into(), "-p".into(), "--mcp-config".into(), gone]);
    assert!(out.contains("could not start"), "{out}");
}

#[test]
fn fake_codex_calls_them_from_its_config_flag() {
    let t = tempfile::tempdir().expect("tempdir");
    let spec = spec(t.path());
    let flag = format!(
        "mcp_servers.hangar_tools_test={{ command = \"{BIN}\", args = [\"tools-mcp\", \"{}\"], default_tools_approval_mode = \"approve\" }}",
        spec.display()
    );
    let out = run(&["fake-codex".into(), "exec".into(), "--json".into(), "-c".into(), flag]);
    let items: Vec<Value> =
        out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|e| e["item"]["type"] == "mcp_tool_call").collect();
    assert_eq!(items.len(), 2, "started and completed: {out}");
    assert_eq!((items[1]["item"]["tool"].as_str(), items[1]["item"]["status"].as_str()), (Some("echo_hi"), Some("completed")));
    assert!(items[1]["item"]["result"]["content"][0]["text"].as_str().is_some_and(|t| t.contains("hi there")));
    assert_eq!(logged(t.path()).len(), 2);
}
