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
    pub send: &'a str,
    pub draft: Option<&'a str>,
    pub find: &'a [String],
    pub instructions: &'a str,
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
    pub(crate) async fn deliver(&self, d: &Draft, a: &AgentAction<'_>, mode: Deliver) -> std::result::Result<String, String> {
        let tool = match mode {
            Deliver::Send => a.send,
            Deliver::Draft => a.draft.ok_or("this outbox cannot create drafts")?,
        };
        if let Some(b) = self.agent_ready(Agent::Claude).await.first() {
            return Err(format!("Claude Code delivers this action and is not ready: {}", b.detail));
        }
        let executor = self.inner.executors.get("claude").ok_or("no Claude Code executor")?;
        let reg = self.registry();
        let connector = reg.connectors.get(a.connector).map_or(a.connector, |c| c.name.as_str()).to_string();
        let dir = self.layout().root().join("state/deliveries").join(&d.id);
        let ws = dir.join("workspace");
        std::fs::create_dir_all(&ws).map_err(|e| format!("cannot prepare the delivery folder: {e}"))?;
        let mut grants = Grants::default();
        grants.connector_tools.extend(a.find.iter().cloned());
        grants.connector_tools.insert(tool.to_string());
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
        let done = if mode == Deliver::Send { format!("Sent through {connector}") } else { format!("Draft created in {connector}") };
        match (calls, error) {
            (0, _) => Err(match out {
                Err(e) => format!("{connector} was not reached: {e}. Nothing was sent."),
                Ok(_) => format!("{connector} was not reached: the delivery never called {tool}. Nothing was sent."),
            }),
            (1, None) => Ok(match reference {
                Some(r) => format!("{done}: {r}"),
                None => format!("{done}."),
            }),
            (1, Some(e)) => Err(format!("{connector} refused it: {e}. Nothing was sent.")),
            (n, _) => Err(format!("{tool} was called {n} times; check {connector} for duplicates before doing anything else.")),
        }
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
}
