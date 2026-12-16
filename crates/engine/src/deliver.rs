//! Agent actions: an approved draft delivered by Claude Code with exactly one
//! outward tool (a mail reply, a Slack message) and the read-only tools to
//! find where it goes.
//!
//! - The delivering run gets nothing else: no programs, no folders, no
//!   network, and only the tools the action names. The automation's own runs
//!   never get the outward tool; only the approved text leaves.
//! - **Send** waits out the action's undo window (`undo_secs`) first; **Create
//!   draft** (when the action names a `draft` tool) goes at once, since nothing
//!   leaves.
//! - Hangar judges the result from the transcript, never from the agent's
//!   answer: the tool must have been called exactly once, without an error.

use std::time::Duration;

use hangar_core::enums::Agent;
use hangar_core::model::Draft;
use hangar_core::spec::automation::ExecutorSpec;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::Engine;
use crate::confinement::Grants;
use crate::executor::ExecRequest;

/// How an approved draft leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deliver {
    /// Send it (after the undo window, for agent actions).
    #[default]
    Send,
    /// Create a draft in the outbox instead (agent actions with a `draft` tool).
    Draft,
}

/// An agent action's delivery settings, borrowed from `actions.yaml`.
#[derive(Debug, Clone)]
pub struct AgentAction<'a> {
    pub name: &'a str,
    pub connector: &'a str,
    pub send: Option<&'a str>,
    pub draft: Option<&'a str>,
    pub find: &'a [String],
    pub instructions: &'a str,
}

/// Why a delivery did not go through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    /// Certain that nothing left (the tool was never reached, or refused the
    /// call): the draft may go back to the Inbox.
    pub nothing_sent: bool,
}

impl Failure {
    fn nothing_sent(message: String) -> Self {
        Failure { message, nothing_sent: true }
    }
}

/// Claude Code's answer when it refuses a tool call itself (permission mode
/// `dontAsk`), as opposed to the service refusing it.
const DENIED: &str = "Permission to use ";

/// The short name of a tool from a connector of the Claude account
/// (`mcp__claude_ai_Gmail__reply` → `reply`). Those connectors have their own
/// per-tool setting (allow, Needs approval, blocked) that Hangar cannot see.
pub fn claude_ai_tool(tool: &str) -> Option<&str> {
    tool.strip_prefix("mcp__claude_ai_").and_then(|r| r.rsplit("__").next()).filter(|s| !s.is_empty())
}

/// How many times `tool` was called in a transcript, and the first error it returned.
fn tool_calls(transcript: &str, tool: &str) -> (usize, Option<String>, Option<String>) {
    let mut ids = Vec::new();
    let (mut error, mut output) = (None, None);
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        for c in v.pointer("/message/content").and_then(Value::as_array).into_iter().flatten() {
            match c.get("type").and_then(Value::as_str) {
                Some("tool_use") if c.get("name").and_then(Value::as_str) == Some(tool) => {
                    ids.push(c.get("id").and_then(Value::as_str).unwrap_or_default().to_string());
                }
                Some("tool_result") if ids.iter().any(|i| Some(i.as_str()) == c.get("tool_use_id").and_then(Value::as_str)) => {
                    let text = match c.get("content") {
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Array(a)) => {
                            a.iter().filter_map(|x| x.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n")
                        }
                        _ => String::new(),
                    };
                    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().chars().take(240).collect::<String>();
                    if c.get("is_error").and_then(Value::as_bool) == Some(true) {
                        error.get_or_insert(first);
                    } else {
                        output.get_or_insert(first);
                    }
                }
                _ => {}
            }
        }
    }
    (ids.len(), error, output)
}

fn prompt(a: &AgentAction<'_>, d: &Draft, tool: &str, mode: Deliver) -> String {
    let what = if mode == Deliver::Send { "send it" } else { "create it as a draft (do not send)" };
    let find = if a.find.is_empty() {
        String::new()
    } else {
        format!(" Use {} only to find where it goes.", a.find.iter().map(|t| format!("`{t}`")).collect::<Vec<_>>().join(", "))
    };
    format!(
        "Deliver this approved message: {what}. It is the \"{name}\" action.{find} Then call `{tool}` exactly once, with the body below unchanged, as plain text. Do nothing else: never call `{tool}` twice, and do not retry if it fails.\n\n\
         {instructions}\n\n\
         Target: {target}\nSubject: {subject}\n\nBody (exactly, between the lines):\n-----\n{body}\n-----\n\n\
         Answer with `delivered` (whether the call succeeded), `reference` (the message or draft id or link the tool returned) and `error` (empty unless it failed).",
        name = a.name,
        instructions = a.instructions.trim(),
        target = d.target.as_deref().unwrap_or("(none)"),
        subject = d.subject.as_deref().unwrap_or("(none)"),
        body = d.body,
    )
}

impl Engine {
    /// Deliver an approved draft through an agent action. Returns what to
    /// record as the outcome, or why nothing (or something unclear) happened.
    pub(crate) async fn deliver(&self, d: &Draft, a: &AgentAction<'_>, mode: Deliver) -> std::result::Result<String, Failure> {
        let tool = match mode {
            Deliver::Send => a.send.ok_or_else(|| Failure::nothing_sent("this outbox can only create drafts".into()))?,
            Deliver::Draft => a.draft.ok_or_else(|| Failure::nothing_sent("this outbox cannot create drafts".into()))?,
        };
        if let Some(b) = self.agent_ready(Agent::Claude).await.first() {
            return Err(Failure::nothing_sent(format!("Claude Code delivers this action and is not ready: {}", b.detail)));
        }
        let executor = self.inner.executors.get("claude").ok_or_else(|| Failure::nothing_sent("no Claude Code executor".into()))?;
        let reg = self.registry();
        let connector = reg.connectors.get(a.connector).map_or(a.connector, |c| c.name.as_str()).to_string();
        // One folder per attempt: a retry after Back to Inbox must not count
        // the earlier attempt's call as a second one.
        let dir = self.layout().root().join("state/deliveries").join(&d.id).join(hangar_core::model::new_id());
        let ws = dir.join("workspace");
        std::fs::create_dir_all(&ws).map_err(|e| Failure::nothing_sent(format!("cannot prepare the delivery folder: {e}")))?;
        let mut grants = Grants::default();
        grants.connector_tools.extend(a.find.iter().cloned());
        grants.connector_tools.insert(tool.to_string());
        // What the person approved: the approver lets exactly this through.
        let (expect, approvals) = (dir.join("expect.json"), dir.join("approvals.jsonl"));
        let approved = crate::approver::Expect { tool: tool.to_string(), body: d.body.clone(), find: a.find.to_vec() };
        std::fs::write(&expect, serde_json::to_vec(&approved).unwrap_or_default())
            .map_err(|e| Failure::nothing_sent(format!("cannot record what was approved: {e}")))?;
        let program = std::env::current_exe().map_err(|e| Failure::nothing_sent(format!("cannot find the hangar program: {e}")))?;
        let req = ExecRequest {
            run_id: format!("deliver-{}", d.id),
            workdir: ws,
            run_dir: dir.clone(),
            prompt: prompt(a, d, tool, mode),
            system_prompt: "You deliver one message that a person has already approved, exactly as written. You never change the text and never send anything else.".into(),
            grants,
            schema: json!({ "type": "object", "required": ["delivered", "reference", "error"], "additionalProperties": false,
                "properties": { "delivered": { "type": "boolean" }, "reference": { "type": "string" }, "error": { "type": "string" } } }),
            timeout: Duration::from_secs(300),
            spec: reg.settings.complete(&ExecutorSpec::Claude { model: Some("haiku".into()), effort: Some("low".into()), max_budget_usd: Some(0.5) }),
            binary: reg.settings.binary(Agent::Claude),
            env: Default::default(),
            no_tools: false,
            approver: Some(crate::executor::Approver { program, expect, log: approvals.clone() }),
        };
        let path = dir.join("transcript.jsonl");
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok();
        let sink: crate::executor::LineSink = Box::new(move |line: &str| {
            if let Some(f) = file.as_mut() {
                use std::io::Write as _;
                let _ = writeln!(f, "{line}");
            }
        });
        let out = executor.execute(req, CancellationToken::new(), sink).await;
        let transcript = std::fs::read_to_string(&path).unwrap_or_default();
        let (calls, error, output) = tool_calls(&transcript, tool);
        let said = out.as_ref().ok().and_then(|o| o.structured.clone()).unwrap_or_default();
        let reference = said.get("reference").and_then(Value::as_str).filter(|r| !r.is_empty()).map(String::from).or(output);
        let refused = crate::approver::read_log(&approvals).into_iter().find(|l| !l.allowed && l.tool_name == tool).and_then(|l| l.reason);
        classify(
            Seen { calls, error, hangar_refused: refused, run_error: out.err().map(|e| e.to_string()), reference },
            tool,
            &connector,
            mode,
        )
    }
}

/// What a delivery attempt left behind.
#[derive(Debug, Clone, Default)]
struct Seen {
    /// Calls of the tool in the transcript, and its first error.
    calls: usize,
    error: Option<String>,
    /// Why Hangar's approver said no, if it did.
    hangar_refused: Option<String>,
    /// Why the run itself failed, if it did.
    run_error: Option<String>,
    /// What the tool (or the agent) said it created.
    reference: Option<String>,
}

/// What the transcript says happened.
fn classify(seen: Seen, tool: &str, connector: &str, mode: Deliver) -> std::result::Result<String, Failure> {
    let Seen { calls, error, hangar_refused, run_error, reference } = seen;
    let done = if mode == Deliver::Send { format!("Sent through {connector}") } else { format!("Draft created in {connector}") };
    match (calls, error) {
        (0, _) => Err(Failure::nothing_sent(match run_error {
            Some(e) => format!("{connector} was not reached: {e}. Nothing was sent."),
            None => format!("{connector} was not reached: the delivery never called {tool}. Nothing was sent."),
        })),
        (1, None) => Ok(match reference {
            Some(r) => format!("{done}: {r}"),
            None => format!("{done}."),
        }),
        (1, Some(_)) if hangar_refused.is_some() => Err(Failure::nothing_sent(format!(
            "Hangar did not approve the call to {tool}: {}. Nothing was sent.",
            hangar_refused.unwrap_or_default()
        ))),
        // Refused without asking Hangar: blocked where Hangar has no say.
        (1, Some(e)) if e.starts_with(DENIED) => Err(Failure::nothing_sent(match claude_ai_tool(tool) {
            Some(short) => format!(
                "{connector}'s {short} tool is blocked in Claude's connector settings (Claude → Settings → Connectors → {connector}), so Claude Code refused it. Nothing was sent."
            ),
            None => format!("Claude Code refused {tool} without asking Hangar (a deny rule or a blocked tool). Nothing was sent."),
        })),
        (1, Some(e)) => Err(Failure::nothing_sent(format!("{connector} refused it: {e}. Nothing was sent."))),
        (n, _) => Err(Failure {
            message: format!("{tool} was called {n} times; check {connector} for duplicates before doing anything else."),
            nothing_sent: false,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_transcript_decides_whether_it_was_sent() {
        let line = |v: Value| v.to_string();
        let ok = [
            line(json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "a", "name": "mcp__find", "input": {}}]}})),
            line(
                json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "b", "name": "mcp__reply", "input": {}}]}}),
            ),
            line(json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "b", "content": "msg-42"}]}})),
        ]
        .join("\n");
        assert_eq!(tool_calls(&ok, "mcp__reply"), (1, None, Some("msg-42".into())));
        let failed = [
            line(json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "b", "name": "mcp__reply", "input": {}}]}})),
            line(json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "b", "is_error": true, "content": "thread not found"}]}})),
        ]
        .join("\n");
        assert_eq!(tool_calls(&failed, "mcp__reply").1.as_deref(), Some("thread not found"));
        let twice = format!(
            "{ok}\n{}",
            line(
                json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "c", "name": "mcp__reply", "input": {}}]}})
            )
        );
        assert_eq!(tool_calls(&twice, "mcp__reply").0, 2);
        assert_eq!(tool_calls("", "mcp__reply").0, 0);
    }

    #[test]
    fn refusals_say_who_refused() {
        let c = |calls, err: Option<&str>, hangar: Option<&str>, tool: &str| {
            classify(
                Seen { calls, error: err.map(String::from), hangar_refused: hangar.map(String::from), ..Seen::default() },
                tool,
                "Gmail",
                Deliver::Send,
            )
        };
        let denied = format!("{DENIED}mcp__g__reply has been denied");
        // Hangar's approver said no: say why.
        let hangar =
            c(1, Some("Hangar did not approve this call"), Some("it adds htmlBody, so it is not the text you approved"), "mcp__g__reply")
                .expect_err("fails");
        assert!(
            hangar.nothing_sent && hangar.message.starts_with("Hangar did not approve the call to mcp__g__reply: it adds htmlBody"),
            "{hangar:?}"
        );
        // Refused without asking Hangar: a blocked account connector tool, or a rule.
        let blocked = c(1, Some(&denied), None, "mcp__claude_ai_Gmail__reply").expect_err("fails");
        assert!(blocked.message.starts_with("Gmail's reply tool is blocked in Claude's connector settings"), "{blocked:?}");
        let rule = c(1, Some(&denied), None, "mcp__g__reply").expect_err("fails");
        assert!(rule.nothing_sent && rule.message.starts_with("Claude Code refused mcp__g__reply without asking Hangar"), "{rule:?}");
        // The outbox itself refused.
        let refused = c(1, Some("Insufficient scope"), None, "mcp__g__reply").expect_err("fails");
        assert!(refused.nothing_sent && refused.message.starts_with("Gmail refused it: Insufficient scope"), "{refused:?}");
        assert_eq!(claude_ai_tool("mcp__claude_ai_Gmail__create_draft"), Some("create_draft"));
        assert_eq!(claude_ai_tool("mcp__local__send"), None);
        assert!(c(0, None, None, "mcp__g__reply").expect_err("fails").nothing_sent);
        assert!(!c(2, None, None, "mcp__g__reply").expect_err("fails").nothing_sent, "a duplicate may have gone out");
        assert_eq!(c(1, None, None, "mcp__g__reply"), Ok("Sent through Gmail.".into()));
    }
}
