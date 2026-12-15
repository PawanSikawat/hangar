//! Claude Code, headless (`claude -p`), confined to the run's capabilities.
//!
//! - The prompt goes on stdin; guidelines and context go in the appended system prompt.
//! - `--settings` carries the permission rules from [`crate::confinement`], and
//!   `--setting-sources project` keeps the user's own allow-lists from widening them.
//! - `--permission-mode dontAsk` denies anything not pre-approved.
//! - `--json-schema` makes the final answer structured; it arrives as
//!   `structured_output` on the stream's `result` event.

use std::path::Path;

use async_trait::async_trait;
use hangar_core::spec::automation::ExecutorSpec;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{ExecError, ExecOutput, ExecRequest, Executor, LineSink};
use crate::process;

#[derive(Debug, Clone, Copy, Default)]
pub struct ClaudeExecutor;

/// The arguments for `claude`. Pure, so the confinement can be tested.
pub fn build_args(req: &ExecRequest) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--permission-mode",
        "dontAsk",
        "--setting-sources",
        "project",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    a.push("--append-system-prompt".into());
    a.push(req.system_prompt.clone());
    a.push("--json-schema".into());
    a.push(req.schema.to_string());
    if req.no_tools {
        a.push("--tools".into());
        a.push(String::new());
    } else {
        a.push("--settings".into());
        a.push(req.confinement.settings_json().to_string());
        for d in &req.confinement.add_dirs {
            a.push("--add-dir".into());
            a.push(d.display().to_string());
        }
    }
    if let ExecutorSpec::Claude { model, effort, max_budget_usd } = &req.spec {
        if let Some(m) = model {
            a.extend(["--model".into(), m.clone()]);
        }
        if let Some(e) = effort {
            a.extend(["--effort".into(), e.clone()]);
        }
        if let Some(b) = max_budget_usd {
            a.extend(["--max-budget-usd".into(), b.to_string()]);
        }
    }
    a
}

/// What the stream told us, accumulated line by line.
#[derive(Debug, Default)]
struct StreamState {
    result: Option<Value>,
}

impl StreamState {
    fn observe(&mut self, line: &str) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        if v.get("type").and_then(Value::as_str) == Some("result") {
            self.result = Some(v);
        }
    }

    fn finish(self, out: &process::Output) -> Result<ExecOutput, ExecError> {
        let Some(r) = self.result else {
            return Err(ExecError::Failed(format!("Claude ended without a result ({})", out.summary())));
        };
        let text = r.get("result").and_then(Value::as_str).unwrap_or_default().to_string();
        let cost_usd = r.get("total_cost_usd").and_then(Value::as_f64);
        let denials = r
            .get("permission_denials")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|d| d.get("tool_name").and_then(Value::as_str).map(String::from)).collect())
            .unwrap_or_default();
        if r.get("is_error").and_then(Value::as_bool).unwrap_or(false) {
            let subtype = r.get("subtype").and_then(Value::as_str).unwrap_or("error");
            let turns = r.get("num_turns").and_then(Value::as_u64).map(|n| format!(" after {n} turns")).unwrap_or_default();
            let detail = if text.is_empty() || text == "done" { String::new() } else { format!(" ({text})") };
            return Err(ExecError::Failed(format!("Claude stopped{turns}: {}{detail}", stop_reason(subtype))));
        }
        let structured = r.get("structured_output").filter(|v| !v.is_null()).cloned();
        Ok(ExecOutput { structured, text, cost_usd, denials })
    }
}

#[async_trait]
impl Executor for ClaudeExecutor {
    async fn execute(&self, req: ExecRequest, cancel: CancellationToken, mut on_line: LineSink) -> Result<ExecOutput, ExecError> {
        let program = Path::new(&req.claude_binary);
        let program = process::locate(program)
            .ok_or_else(|| ExecError::Spawn(format!("`{}` was not found; install Claude Code", req.claude_binary)))?;
        let spec = process::Spec {
            program,
            args: build_args(&req),
            cwd: Some(req.workdir.clone()),
            env: req.env.clone(),
            stdin: Some(req.prompt.clone()),
            timeout: req.timeout,
        };
        let mut state = StreamState::default();
        let out = process::run_streaming(spec, Some(&cancel), |line| {
            state.observe(line);
            on_line(line);
        })
        .await
        .map_err(|e| ExecError::Spawn(e.to_string()))?;
        if out.timed_out {
            return Err(ExecError::TimedOut);
        }
        if out.cancelled {
            return Err(ExecError::Cancelled);
        }
        state.finish(&out)
    }
}

/// Why Claude Code ended a run with an error, from the result's `subtype`.
fn stop_reason(subtype: &str) -> String {
    match subtype {
        "error_max_budget_usd" => "it reached its budget (max_budget_usd)".into(),
        "error_max_turns" => "it reached its turn limit".into(),
        "error_during_execution" => "an error during execution".into(),
        other => other.replace('_', " "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confinement::Confinement;
    use std::time::Duration;

    fn req() -> ExecRequest {
        let mut c = Confinement::default();
        c.allow.insert("Read".into());
        c.add_dirs.push("/work".into());
        ExecRequest {
            run_id: "r".into(),
            workdir: "/tmp".into(),
            run_dir: "/tmp".into(),
            prompt: "p".into(),
            system_prompt: "sys".into(),
            confinement: c,
            schema: serde_json::json!({"type": "object"}),
            timeout: Duration::from_secs(1),
            spec: ExecutorSpec::Claude { model: Some("sonnet".into()), effort: None, max_budget_usd: Some(2.5) },
            claude_binary: "claude".into(),
            env: Default::default(),
            no_tools: false,
        }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(String::as_str)
    }

    #[test]
    fn args_carry_confinement_and_options() {
        let a = build_args(&req());
        assert_eq!(after(&a, "--permission-mode"), Some("dontAsk"));
        assert_eq!(after(&a, "--setting-sources"), Some("project"));
        assert_eq!(after(&a, "--add-dir"), Some("/work"));
        assert_eq!(after(&a, "--model"), Some("sonnet"));
        assert_eq!(after(&a, "--max-budget-usd"), Some("2.5"));
        assert!(after(&a, "--settings").is_some_and(|s| s.contains("\"Read\"")));
        assert!(!a.contains(&"--tools".to_string()));
    }

    #[test]
    fn no_tools_drops_every_tool_and_directory() {
        let mut r = req();
        r.no_tools = true;
        let a = build_args(&r);
        assert_eq!(after(&a, "--tools"), Some(""));
        assert!(!a.contains(&"--add-dir".to_string()) && !a.contains(&"--settings".to_string()));
    }

    fn finish(lines: &[&str]) -> Result<ExecOutput, ExecError> {
        let mut s = StreamState::default();
        for l in lines {
            s.observe(l);
        }
        s.finish(&process::Output { code: Some(0), stdout: String::new(), stderr: String::new(), timed_out: false, cancelled: false })
    }

    #[test]
    fn the_result_event_yields_structured_output_cost_and_denials() {
        let out = finish(&[
            r#"{"type":"system","subtype":"init"}"#,
            "not json",
            r#"{"type":"result","subtype":"success","is_error":false,"result":"done","total_cost_usd":0.12,"structured_output":{"summary":"s"},"permission_denials":[{"tool_name":"Bash"}]}"#,
        ])
        .expect("ok");
        assert_eq!(out.structured, Some(serde_json::json!({"summary": "s"})));
        assert_eq!(out.cost_usd, Some(0.12));
        assert_eq!(out.denials, ["Bash"]);
    }

    #[test]
    fn an_error_result_or_none_at_all_is_a_failure() {
        let e = finish(&[r#"{"type":"result","subtype":"error_max_budget_usd","is_error":true}"#]).expect_err("fails");
        assert_eq!(e, ExecError::Failed("Claude stopped: it reached its budget (max_budget_usd)".into()));
        let e = finish(&[r#"{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":40,"result":"out of turns"}"#])
            .expect_err("fails");
        assert_eq!(e, ExecError::Failed("Claude stopped after 40 turns: it reached its turn limit (out of turns)".into()));
        assert!(finish(&[]).is_err());
    }
}
