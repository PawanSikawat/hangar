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

/// The agent used a tool, with the id its result will carry (Claude's own
/// `id` / `tool_use_id` pairing), so a result is never matched to another call.
pub fn tool_use_with_id(agent: &str, id: &str, name: &str, input: Value) -> Value {
    json!({ "type": "assistant", "agent": agent, "message": { "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] } })
}

/// What a tool returned.
pub fn tool_result(output: &str, is_error: bool) -> Value {
    json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "content": output, "is_error": is_error }] } })
}

/// What the tool call `id` returned.
pub fn tool_result_with_id(id: &str, output: &str, is_error: bool) -> Value {
    json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "content": output, "is_error": is_error }] } })
}

/// Hangar says something about the run (not the agent): shown in the log, never read back as agent text.
pub fn note(text: &str) -> Value {
    json!({ "type": "system", "subtype": "hangar_note", "text": text })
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
        let u = tool_use_with_id("Codex", "i1", "Shell", json!({}));
        assert_eq!(u["message"]["content"][0]["id"], "i1");
        assert_eq!(tool_result_with_id("i1", "ok", false)["message"]["content"][0]["tool_use_id"], "i1");
        let r = result("Codex", false, "turn failed", Some(9));
        assert_eq!((r["is_error"].as_bool(), r["subtype"].as_str(), r["tokens"].as_u64()), (Some(true), Some("turn failed"), Some(9)));
    }

    /// A note is Hangar's own line: a `system` entry, never an `assistant` one the run page would read as agent text.
    #[test]
    fn a_note_is_a_system_line_and_never_agent_text() {
        let n = note("settled the git folders");
        assert_eq!(n["type"].as_str(), Some("system"));
        assert_eq!(n["subtype"].as_str(), Some("hangar_note"));
        assert_eq!(n["text"].as_str(), Some("settled the git folders"));
        assert!(n.get("message").is_none() && n.get("agent").is_none(), "{n}");
    }
}
