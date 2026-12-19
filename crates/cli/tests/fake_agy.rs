//! The demo's fake Antigravity (#35), through the built binary: it answers
//! `--version`, `usage` and `models` as agy does, and its stream is one the
//! real Antigravity executor reads (calls, the refused one, the result).

use std::process::Command;

use hangar_engine::executor::antigravity_transcript;
use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_hangar");

fn fake(args: &[&str]) -> String {
    let out = Command::new(BIN).arg("fake-agy").args(args).output().expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).expect("utf-8")
}

/// The prompt the way Antigravity's executor sends it.
fn prompt(task: &str) -> String {
    format!("# Instructions from Hangar (always follow these)\n\nrules\n\n# Task\n\n{task}")
}

#[test]
fn it_answers_what_hangar_asks_about_the_tool() {
    assert!(fake(&["--version"]).contains("0.0.0-demo"));
    assert!(fake(&["usage"]).lines().any(|l| l.contains("Remaining")));
    assert_eq!(fake(&["models"]).lines().next(), Some("gemini-3.5-pro"));
}

#[test]
fn the_docs_story_reads_like_a_real_stream() {
    let raw = fake(&["-p", &prompt("# Docs link check\n\nCheck the docs."), "--output-format", "stream-json", "--settings", "{}"]);
    let lines = antigravity_transcript(&raw);
    let calls: Vec<String> = lines
        .iter()
        .filter_map(|l| l.pointer("/message/content/0").filter(|c| c["type"] == "tool_use"))
        .map(|c| {
            format!(
                "{} {}",
                c["name"].as_str().unwrap_or_default(),
                c["input"].as_object().and_then(|o| o.values().next()).and_then(Value::as_str).unwrap_or_default()
            )
        })
        .collect();
    assert_eq!(
        calls,
        [
            "Shell ls docs",
            "Read docs/install.md",
            "Shell curl -sI https://example.org/releases/old-install",
            "WebFetch https://example.org/releases/old-install"
        ]
    );
    let last = lines.last().expect("last");
    assert_eq!(last["is_error"], false, "the result is read");
    assert_eq!(last["permission_denials"].as_array().map(Vec::len), Some(1), "the refused call is listed");
    let result: Value = raw.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["event"] == "result").expect("result");
    assert_eq!(result["result"]["structured_output"]["findings"][0]["title"], "A broken link in install.md");
    assert_eq!(result["result"]["denied_actions"][0]["action"], "run_command");
}

#[test]
fn a_call_with_no_tools_gets_the_triage_answers() {
    let settings = r#"{"permissions":{"allow":[],"ask":[],"deny":["command(*)","read_file(*)","write_file(*)","read_url(*)"]}}"#;
    let raw = fake(&["-p", &prompt("# Fix a Hangar definition\n\n 3 |    name: x"), "--settings", settings]);
    let result: Value = raw.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["event"] == "result").expect("result");
    assert_eq!(result["result"]["structured_output"]["lines"][0], "  name: x", "the odd indent moved one space left");
    assert!(!raw.contains("\"step_type\":\"tool\""), "no tool is called");
}

#[test]
fn a_failing_story_ends_in_an_error_result() {
    let raw = fake(&["-p", &prompt("# [DISCUSS] Move the monorepo to uv workspaces"), "--settings", "{}"]);
    let lines = antigravity_transcript(&raw);
    assert_eq!(lines.last().expect("last")["is_error"], true);
}
