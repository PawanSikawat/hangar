//! Hangar as Claude Code's permission prompt during a delivery.
//!
//! Connector tools can ask for a person's approval on each call (a Claude
//! account connector set to "Needs approval"). An unattended Claude Code
//! cannot ask anyone, so a delivery runs with `--permission-prompt-tool`
//! pointing at this approver (`hangar approve-mcp`, a stdio MCP server). The
//! person already approved the message in the Inbox; the approver turns that
//! into exactly one approval:
//!
//! - only the delivery's one tool (send or draft), and only once;
//! - only with the approved text as one of the call's fields, unchanged;
//! - never with a field that carries other content (an HTML body, files).
//!
//! Every question and answer is appended to the attempt's `approvals.jsonl`,
//! which is also how "only once" holds across calls.

use std::io::{BufRead, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The MCP server name and the tool Claude Code is told to ask.
pub const SERVER: &str = "hangar_approver";
pub const PROMPT_TOOL: &str = "mcp__hangar_approver__approve";

/// Fields that carry content of their own: a call with one is not the text
/// that was approved.
const CONTENT_FIELDS: &[&str] = &["htmlBody", "html", "attachments", "files", "blocks"];

/// What this delivery may do, written by the engine before it starts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Expect {
    pub tool: String,
    pub body: String,
    /// The action's read-only tools to find where it goes: always approved,
    /// never counted.
    #[serde(default)]
    pub find: Vec<String>,
    /// Sent as HTML: the field, and Hangar's own rendering of `body` that
    /// must be in it, unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<HtmlBody>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HtmlBody {
    pub field: String,
    pub value: String,
}

/// The approved plain text as the simplest HTML: escaped, line breaks kept,
/// nothing added (the outbox makes bare URLs into links on its own).
pub fn render_html(text: &str) -> String {
    let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    format!("<div dir=\"auto\">{}</div>", escaped.replace("\r\n", "\n").trim().replace('\n', "<br>"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny(String),
}

fn norm(s: &str) -> String {
    s.replace("\r\n", "\n").trim().to_string()
}

/// The rule, pure. `already` is how many calls were approved before.
pub fn decide(e: &Expect, already: usize, tool_name: &str, input: &Value) -> Decision {
    if e.find.iter().any(|f| f == tool_name) {
        return Decision::Allow;
    }
    if tool_name != e.tool {
        return Decision::Deny(format!("this delivery may only call {}", e.tool));
    }
    if already > 0 {
        return Decision::Deny("it was already approved once".into());
    }
    let Some(fields) = input.as_object() else { return Decision::Deny("the call has no fields".into()) };
    let html_field = e.html.as_ref().map(|h| h.field.as_str());
    if let Some(k) = CONTENT_FIELDS
        .iter()
        .filter(|k| Some(**k) != html_field)
        .find(|k| fields.get(**k).is_some_and(|v| !v.is_null() && v != &json!("") && v != &json!([])))
    {
        return Decision::Deny(format!("it adds {k}, so it is not the text you approved"));
    }
    let want = norm(&e.body);
    if let Some(h) = &e.html {
        if fields.get(&h.field).and_then(Value::as_str).map(norm) != Some(norm(&h.value)) {
            return Decision::Deny(format!("its {} is not Hangar's HTML of the text you approved", h.field));
        }
        // Nothing else may carry other text: short fields (subject, ids, addresses) or the approved text itself.
        let stray = fields.iter().find(|(k, v)| *k != &h.field && v.as_str().is_some_and(|s| s.chars().count() > 200 && norm(s) != want));
        if let Some((k, _)) = stray {
            return Decision::Deny(format!("its {k} carries other text than you approved"));
        }
        return Decision::Allow;
    }
    if !fields.values().any(|v| v.as_str().is_some_and(|s| norm(s) == want)) {
        return Decision::Deny("its text is not the text you approved".into());
    }
    Decision::Allow
}

/// One logged question and answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Logged {
    pub tool_name: String,
    pub input: Value,
    pub allowed: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Everything the approver was asked during an attempt.
pub fn read_log(log: &Path) -> Vec<Logged> {
    std::fs::read_to_string(log).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Answer one question: decide, append it to the log, and return Claude
/// Code's answer (`{"behavior": "allow" | "deny", …}`). Anything unreadable
/// is a denial.
pub fn answer(expect: &Path, log: &Path, tool_name: &str, input: &Value) -> Value {
    let decision = match std::fs::read_to_string(expect).ok().and_then(|s| serde_json::from_str::<Expect>(&s).ok()) {
        None => Decision::Deny("Hangar could not read what was approved".into()),
        Some(e) => decide(&e, read_log(log).iter().filter(|l| l.allowed && l.tool_name == e.tool).count(), tool_name, input),
    };
    let (allowed, reason) = match &decision {
        Decision::Allow => (true, None),
        Decision::Deny(r) => (false, Some(r.clone())),
    };
    let line = Logged { tool_name: tool_name.to_string(), input: input.clone(), allowed, reason: reason.clone() };
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .and_then(|mut f| writeln!(f, "{}", serde_json::to_string(&line).unwrap_or_default()));
    match (decision, written) {
        // An approval that is not on record could be given twice: refuse it.
        (Decision::Allow, Err(_)) => json!({ "behavior": "deny", "message": "Hangar could not record the approval." }),
        (Decision::Allow, Ok(())) => json!({ "behavior": "allow", "updatedInput": input }),
        (Decision::Deny(r), _) => json!({ "behavior": "deny", "message": format!("Hangar did not approve this call: {r}.") }),
    }
}

/// Serve the approver over stdio (newline-delimited JSON-RPC, MCP).
pub fn serve(expect: &Path, log: &Path) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(msg) = serde_json::from_str::<Value>(&line?) else { continue };
        let id = msg.get("id").cloned();
        let result = match msg.get("method").and_then(Value::as_str) {
            Some("initialize") => json!({
                "protocolVersion": msg.pointer("/params/protocolVersion").cloned().unwrap_or(json!("2025-06-18")),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
            }),
            Some("tools/list") => json!({ "tools": [{
                "name": "approve",
                "description": "Hangar answers Claude Code's permission prompts during a delivery.",
                "inputSchema": { "type": "object", "properties": { "tool_name": { "type": "string" }, "input": { "type": "object" }, "tool_use_id": { "type": "string" } }, "required": ["tool_name", "input"] },
            }] }),
            Some("tools/call") => {
                let args = msg.pointer("/params/arguments").cloned().unwrap_or_default();
                let tool = args.get("tool_name").and_then(Value::as_str).unwrap_or_default();
                let input = args.get("input").cloned().unwrap_or_default();
                json!({ "content": [{ "type": "text", "text": answer(expect, log, tool, &input).to_string() }] })
            }
            _ => json!({}),
        };
        // Notifications (no id) get no answer.
        if let Some(id) = id {
            writeln!(out, "{}", json!({ "jsonrpc": "2.0", "id": id, "result": result }))?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_approved_text_through_the_one_tool_once() {
        let e = Expect {
            tool: "mcp__g__reply".into(),
            body: "+1 (non-binding)\n\nSam".into(),
            find: vec!["mcp__g__search".into()],
            html: None,
        };
        assert_eq!(decide(&e, 1, "mcp__g__search", &json!({ "q": "x" })), Decision::Allow, "finding the thread is always fine");
        let ok = json!({ "messageId": "m1", "to": ["dev@example.org"], "body": "+1 (non-binding)\r\n\r\nSam\n" });
        assert_eq!(decide(&e, 0, "mcp__g__reply", &ok), Decision::Allow, "line endings and edges do not matter");
        assert!(matches!(decide(&e, 1, "mcp__g__reply", &ok), Decision::Deny(r) if r.contains("once")));
        assert!(matches!(decide(&e, 0, "mcp__g__send_message", &ok), Decision::Deny(_)), "another tool");
        let changed = json!({ "messageId": "m1", "body": "+1 (binding)\n\nSam" });
        assert!(matches!(decide(&e, 0, "mcp__g__reply", &changed), Decision::Deny(r) if r.contains("not the text")));
        let html = json!({ "messageId": "m1", "body": "+1 (non-binding)\n\nSam", "htmlBody": "<p>other</p>" });
        assert!(matches!(decide(&e, 0, "mcp__g__reply", &html), Decision::Deny(r) if r.contains("htmlBody")));
        let empty_html = json!({ "messageId": "m1", "body": "+1 (non-binding)\n\nSam", "htmlBody": "", "attachments": [] });
        assert_eq!(decide(&e, 0, "mcp__g__reply", &empty_html), Decision::Allow, "empty content fields add nothing");
    }

    #[test]
    fn html_must_be_hangars_rendering_of_the_approved_text() {
        let body = "+1, see https://github.com/x/y/issues/1\n\nSam <me>";
        let html = render_html(body);
        assert_eq!(html, "<div dir=\"auto\">+1, see https://github.com/x/y/issues/1<br><br>Sam &lt;me&gt;</div>");
        let e = Expect {
            tool: "mcp__g__reply".into(),
            body: body.into(),
            find: vec![],
            html: Some(HtmlBody { field: "htmlBody".into(), value: html.clone() }),
        };
        assert_eq!(decide(&e, 0, "mcp__g__reply", &json!({ "messageId": "m", "htmlBody": html })), Decision::Allow);
        let other = json!({ "messageId": "m", "htmlBody": "<div>+1, see <a href=\"https://evil.example\">https://github.com/x/y/issues/1</a></div>" });
        assert!(matches!(decide(&e, 0, "mcp__g__reply", &other), Decision::Deny(r) if r.contains("not Hangar's HTML")));
        let long_other = "x".repeat(300);
        let stray = json!({ "messageId": "m", "htmlBody": render_html(body), "body": long_other });
        assert!(matches!(decide(&e, 0, "mcp__g__reply", &stray), Decision::Deny(r) if r.contains("other text")));
        assert!(matches!(
            decide(&e, 0, "mcp__g__reply", &json!({ "attachments": [{ "content": "x" }], "htmlBody": render_html(body) })),
            Decision::Deny(_)
        ));
    }

    #[test]
    fn answers_are_logged_and_approve_once() {
        let t = tempfile::tempdir().expect("tempdir");
        let (expect, log) = (t.path().join("expect.json"), t.path().join("approvals.jsonl"));
        let call = json!({ "body": "hi" });
        assert_eq!(answer(&expect, &log, "mcp__g__reply", &call)["behavior"], "deny", "nothing approved yet");
        std::fs::write(
            &expect,
            serde_json::to_string(&Expect { tool: "mcp__g__reply".into(), body: "hi".into(), find: vec![], html: None }).expect("json"),
        )
        .expect("write");
        assert_eq!(answer(&expect, &log, "mcp__g__reply", &call), json!({ "behavior": "allow", "updatedInput": call }));
        assert_eq!(answer(&expect, &log, "mcp__g__reply", &call)["behavior"], "deny", "only once");
        let logged = read_log(&log);
        assert_eq!(logged.iter().map(|l| l.allowed).collect::<Vec<_>>(), [false, true, false]);
    }
}
