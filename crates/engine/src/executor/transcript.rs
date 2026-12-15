//! One transcript shape for every AI tool.
//!
//! The run page reads Claude Code's `stream-json` lines. Codex and Antigravity
//! events are rewritten into the same few shapes (with an `agent` field naming
//! the tool), so the page needs no per-tool code; each tool's own lines are
//! kept unchanged in `transcript.raw.jsonl` next to the transcript.

use serde_json::{Value, json};

/// The raw-output file beside `transcript.jsonl`.
pub const RAW_FILE: &str = "transcript.raw.jsonl";

/// The run started.
pub fn init(agent: &str, model: Option<&str>) -> Value {
    json!({ "type": "system", "subtype": "init", "agent": agent, "model": model })
}

/// The agent said something.
pub fn text(agent: &str, text: &str) -> Value {
    json!({ "type": "assistant", "agent": agent, "message": { "content": [{ "type": "text", "text": text }] } })
}

/// The agent used a tool (a shell command, a file edit, a fetch).
pub fn tool_use(agent: &str, name: &str, input: Value) -> Value {
    json!({ "type": "assistant", "agent": agent, "message": { "content": [{ "type": "tool_use", "name": name, "input": input }] } })
}

/// What a tool returned.
pub fn tool_result(output: &str, is_error: bool) -> Value {
    json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "content": output, "is_error": is_error }] } })
}

/// The run ended.
pub fn result(agent: &str, ok: bool, detail: &str, tokens: Option<u64>) -> Value {
    json!({ "type": "result", "agent": agent, "subtype": if ok { "success" } else { detail }, "is_error": !ok, "tokens": tokens })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_match_what_the_run_page_reads() {
        assert_eq!(text("Codex", "hi")["message"]["content"][0]["text"], "hi");
        assert_eq!(tool_use("Codex", "Shell", json!({"command": "ls"}))["message"]["content"][0]["input"]["command"], "ls");
        assert_eq!(tool_result("boom", true)["message"]["content"][0]["is_error"], true);
        let r = result("Codex", false, "turn failed", Some(9));
        assert_eq!((r["is_error"].as_bool(), r["subtype"].as_str(), r["tokens"].as_u64()), (Some(true), Some("turn failed"), Some(9)));
    }
}
