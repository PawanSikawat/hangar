//! Antigravity, headless (`agy -p`), in its terminal sandbox.
//!
//! - `--settings` (this run only, never saved) carries `read_file`, `write_file`
//!   and `read_url` rules built from the [`Grants`]; the terminal sandbox mounts
//!   those paths read-only or read-write and allows only those domains.
//! - It never gets a `command(…)` rule: those run commands *outside* the
//!   sandbox. For the same reason Hangar refuses to run Antigravity while the
//!   user's own `settings.json` has such rules (Antigravity cannot be told to
//!   ignore them; see `crate::probe`).
//! - `toolPermission: proceed-in-sandbox` runs sandboxed commands without
//!   asking; anything needing approval is soft-denied in headless mode.
//! - `allowNonWorkspaceAccess` is always false: the allow rules alone open the
//!   granted folders. Set to true, Antigravity 1.5.25 lets its own file tools
//!   write anywhere and makes the run's workspace read-only in the terminal
//!   sandbox (seen in the first real check, 2026-12-18).
//! - `--mode accept-edits` pins the mode (unset, `agy -p` may run in `auto`,
//!   which reads outside the workspace and runs "safe" commands unsandboxed).
//! - Antigravity cannot limit which programs run, so automations that rely on
//!   that are refused before they start (see `hangar_core::compat`).

use std::path::Path;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::transcript::{self, RAW_FILE};
use super::{ExecError, ExecOutput, ExecRequest, Executor, LineSink};
use crate::confinement::{Grants, Network};
use crate::process;

const AGENT: &str = "Antigravity";

#[derive(Debug, Clone, Copy, Default)]
pub struct AntigravityExecutor;

/// Every tool, denied for a call that needs none (#33).
pub const NO_TOOLS_DENY: &[&str] = &["command(*)", "read_file(*)", "write_file(*)", "read_url(*)"];

/// The `--settings` JSON for a run.
pub fn settings_json(g: &Grants, no_tools: bool) -> Value {
    let mut allow: Vec<String> = Vec::new();
    if !no_tools {
        for p in g.read_only() {
            allow.push(format!("read_file({})", p.display()));
        }
        for p in g.writable() {
            allow.push(format!("write_file({})", p.display()));
        }
        match &g.network {
            Network::Any => allow.push("read_url(*)".into()),
            Network::Hosts(h) => allow.extend(h.iter().map(|d| format!("read_url({d})"))),
        }
    }
    let mut deny: Vec<String> = g
        .deny_read
        .iter()
        .map(|d| match d {
            crate::confinement::DenyRead::Path(p) => format!("read_file({})", hangar_core::paths::real(p).display()),
            crate::confinement::DenyRead::Pattern(p) => format!("read_file({p})"),
        })
        .collect();
    if no_tools {
        // A call with no tools reads nothing: with no allow rules its shell
        // still read files outside the home folder (a temp folder), and a
        // deny on `read_file(/)` did not stop it; denying every tool did
        // (checked 2026-12-19, 1.5.25, #33).
        deny.extend(NO_TOOLS_DENY.iter().map(|r| r.to_string()));
    }
    json!({
        "permissions": { "allow": allow, "ask": [], "deny": deny },
        "enableTerminalSandbox": true,
        "toolPermission": "proceed-in-sandbox",
        "allowNonWorkspaceAccess": false,
    })
}

/// The arguments for `agy`. Pure, so the confinement can be tested.
pub fn build_args(req: &ExecRequest) -> Vec<String> {
    let prompt = super::codex::combined_prompt(req);
    let mut a: Vec<String> = vec![
        "-p".into(),
        prompt,
        "--output-format".into(),
        "stream-json".into(),
        "--sandbox".into(),
        "--mode".into(),
        "accept-edits".into(),
        "--disable-slash-commands".into(),
        "--settings".into(),
        settings_json(&req.grants, req.no_tools).to_string(),
        "--json-schema".into(),
        req.schema.to_string(),
        "--print-timeout".into(),
        format!("{}s", req.timeout.as_secs().max(1)),
    ];
    if let Some(m) = req.spec.model() {
        a.extend(["--model".into(), m.into()]);
    }
    if let Some(e) = req.spec.effort() {
        a.extend(["--effort".into(), e.into()]);
    }
    a
}

/// What the event stream told us, line by line.
#[derive(Debug, Default)]
struct StreamState {
    /// Text streamed so far for the response step being written.
    pending: std::collections::BTreeMap<u64, String>,
    result: Option<Value>,
}

impl StreamState {
    fn observe(&mut self, line: &str) -> Vec<Value> {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return vec![] };
        match v.get("event").and_then(Value::as_str) {
            Some("init") => vec![transcript::init(AGENT, v.pointer("/init/model").and_then(Value::as_str))],
            Some("step_update") => {
                let Some(u) = v.get("step_update") else { return vec![] };
                let s = |k: &str| u.get(k).and_then(Value::as_str).unwrap_or_default();
                let idx = u.get("step_index").and_then(Value::as_u64).unwrap_or(0);
                let done = s("state") == "DONE";
                match s("step_type") {
                    "agent_response" => {
                        let buf = self.pending.entry(idx).or_default();
                        buf.push_str(s("text_delta"));
                        if done {
                            let text = self.pending.remove(&idx).unwrap_or_default();
                            return if text.trim().is_empty() { vec![] } else { vec![transcript::text(AGENT, &text)] };
                        }
                        vec![]
                    }
                    "tool" if done => {
                        let info = u.get("tool_info").cloned().unwrap_or_default();
                        let name = info.get("name").and_then(Value::as_str).unwrap_or(s("tool_name")).to_string();
                        let input = info.get("parameters").cloned().unwrap_or_default();
                        let (out, err) = match info.pointer("/error/message").and_then(Value::as_str) {
                            Some(m) => (m.to_string(), true),
                            None => (
                                info.get("output").map(|o| o.as_str().map(String::from).unwrap_or(o.to_string())).unwrap_or_default(),
                                false,
                            ),
                        };
                        vec![transcript::tool_use(AGENT, &name, input), transcript::tool_result(&out, err)]
                    }
                    _ => vec![],
                }
            }
            Some("result") => {
                self.result = v.get("result").cloned();
                vec![]
            }
            _ => vec![],
        }
    }

    fn finish(self, out: &process::Output) -> Result<ExecOutput, ExecError> {
        let Some(r) = self.result else {
            return Err(ExecError::Failed(format!("Antigravity ended without a result ({})", out.summary())));
        };
        let s = |p: &str| r.pointer(p).and_then(Value::as_str).unwrap_or_default();
        let tokens = r.pointer("/usage/total_tokens").and_then(Value::as_u64);
        if s("/status") != "SUCCESS" {
            let why = [s("/error/message"), s("/error"), s("/status")].into_iter().find(|x| !x.is_empty()).unwrap_or("unknown");
            return Err(ExecError::Failed(format!("Antigravity stopped: {why}")));
        }
        let text = s("/response").to_string();
        let structured = r.get("structured_output").filter(|v| v.is_object()).cloned().or_else(|| super::parse_json(&text));
        // Soft-denied actions: the result's `denied_actions`; stderr notices
        // only when it lists none (both name the same denials).
        let listed: Vec<String> = r
            .get("denied_actions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|d| format!("{} denied", d.get("action").and_then(Value::as_str).unwrap_or("an action")))
            .take(20)
            .collect();
        let denials = if listed.is_empty() {
            out.stderr.lines().filter(|l| l.to_ascii_lowercase().contains("denied")).take(20).map(|l| l.trim().to_string()).collect()
        } else {
            listed
        };
        Ok(ExecOutput { structured, text, cost_usd: None, tokens, denials })
    }
}

#[async_trait]
impl Executor for AntigravityExecutor {
    fn needs_verification(&self) -> bool {
        true
    }

    async fn execute(&self, req: ExecRequest, cancel: CancellationToken, mut on_line: LineSink) -> Result<ExecOutput, ExecError> {
        let program = process::locate(Path::new(&req.binary))
            .ok_or_else(|| ExecError::Spawn(format!("`{}` was not found; install Antigravity", req.binary)))?;
        if let Some(why) = crate::probe::antigravity_user_settings_problem() {
            return Err(ExecError::Spawn(why));
        }
        let spec = process::Spec {
            program,
            args: build_args(&req),
            cwd: Some(req.workdir.clone()),
            clear_env: Some(req.grants.env.for_tool(hangar_core::enums::Agent::Antigravity)),
            env: req.env.clone(),
            stdin: None,
            timeout: req.timeout + std::time::Duration::from_secs(30),
        };
        let mut raw = std::fs::OpenOptions::new().create(true).append(true).open(req.run_dir.join(RAW_FILE)).ok();
        let mut state = StreamState::default();
        let out = process::run_streaming(spec, Some(&cancel), |line| {
            if let Some(f) = raw.as_mut() {
                use std::io::Write as _;
                let _ = writeln!(f, "{line}");
            }
            for l in state.observe(line) {
                on_line(&l.to_string());
            }
        })
        .await
        .map_err(|e| ExecError::Spawn(e.to_string()))?;
        if out.timed_out {
            return Err(ExecError::TimedOut);
        }
        if out.cancelled {
            return Err(ExecError::Cancelled);
        }
        let result = state.finish(&out);
        on_line(&transcript::result(AGENT, result.is_ok(), "error", result.as_ref().ok().and_then(|o| o.tokens)).to_string());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confinement::Grants;
    use hangar_core::enums::PathAccess;
    use hangar_core::spec::automation::ExecutorSpec;
    use std::time::Duration;

    fn req(g: Grants) -> ExecRequest {
        ExecRequest {
            run_id: "r".into(),
            workdir: "/runs/r/workspace".into(),
            run_dir: "/runs/r".into(),
            prompt: "task".into(),
            system_prompt: "rules".into(),
            grants: g,
            schema: json!({"type": "object"}),
            timeout: Duration::from_secs(600),
            spec: ExecutorSpec::Antigravity { model: Some("gemini-x".into()), effort: Some("low".into()) },
            binary: "agy".into(),
            env: Default::default(),
            no_tools: false,
            approver: None,
        }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(String::as_str)
    }

    #[test]
    fn grants_become_file_and_url_rules_and_never_commands() {
        let mut g = Grants { network: Network::Hosts(["a.org".to_string()].into()), ..Grants::default() };
        g.dirs.push(("/ref".into(), PathAccess::Read));
        g.dirs.push(("/work".into(), PathAccess::Write));
        g.programs.push(crate::confinement::Program { name: "gh".into(), allow: vec![] });
        let s = settings_json(&g, false);
        assert_eq!(s["permissions"]["allow"], json!(["read_file(/ref)", "write_file(/work)", "read_url(a.org)"]));
        assert!(!s.to_string().contains("command("), "a command rule would run outside the sandbox");
        assert_eq!(s["enableTerminalSandbox"], true);
        assert_eq!(s["toolPermission"], "proceed-in-sandbox");
        assert_eq!(s["allowNonWorkspaceAccess"], false, "true lets the tool's own writes leave the run");
        g.network = Network::Any;
        assert!(settings_json(&g, false)["permissions"]["allow"].as_array().is_some_and(|a| a.contains(&json!("read_url(*)"))));
        assert_eq!(settings_json(&g, true)["permissions"]["allow"], json!([]), "triage gets nothing");
        let none = settings_json(&g, true);
        for rule in NO_TOOLS_DENY {
            assert!(none["permissions"]["deny"].as_array().is_some_and(|d| d.contains(&json!(rule))), "{rule} denied for a no-tools call");
        }
        assert!(
            !settings_json(&g, false)["permissions"]["deny"].as_array().is_some_and(|d| d.contains(&json!("command(*)"))),
            "runs keep their tools"
        );
        let mut d = g.clone();
        d.deny_read =
            vec![crate::confinement::DenyRead::Path("/h/.ssh".into()), crate::confinement::DenyRead::Pattern("/home/runs/*/x".into())];
        assert_eq!(settings_json(&d, false)["permissions"]["deny"], json!(["read_file(/h/.ssh)", "read_file(/home/runs/*/x)"]));
    }

    #[test]
    fn args_pin_the_mode_sandbox_and_timeout() {
        let a = build_args(&req(Grants::default()));
        assert!(after(&a, "-p").is_some_and(|p| p.contains("rules") && p.contains("task")));
        assert_eq!(after(&a, "--output-format"), Some("stream-json"));
        assert_eq!(after(&a, "--mode"), Some("accept-edits"));
        assert_eq!(after(&a, "--print-timeout"), Some("600s"));
        assert_eq!(after(&a, "--model"), Some("gemini-x"));
        assert_eq!(after(&a, "--effort"), Some("low"));
        assert!(a.contains(&"--sandbox".to_string()));
    }

    #[test]
    fn events_become_transcript_lines_and_the_result() {
        let mut s = StreamState::default();
        let lines: Vec<Value> = [
            r#"{"event":"init","conversation_id":"c","init":{"cwd":"/w","tools":[],"model":"gemini-x"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"Hel"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"lo"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"DONE","step_type":"tool","tool_info":{"name":"run_command","parameters":{"command":"ls"},"output":"a"}}}"#,
            r#"{"event":"result","result":{"status":"SUCCESS","response":"done","structured_output":{"summary":"s"},"usage":{"total_tokens":42},"denied_actions":[{"action":"write_file","display_name":"Edit"}]}}"#,
        ]
        .iter()
        .flat_map(|l| s.observe(l))
        .collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[1]["message"]["content"][0]["text"], "Hello");
        assert_eq!(lines[2]["message"]["content"][0]["input"]["command"], "ls");
        let out = process::Output {
            code: Some(0),
            stdout: String::new(),
            stderr: "notice: write_file(/etc) soft-denied\n".into(),
            timed_out: false,
            cancelled: false,
        };
        let o = s.finish(&out).expect("ok");
        assert_eq!((o.structured, o.tokens), (Some(json!({"summary": "s"})), Some(42)));
        assert_eq!(o.denials, ["write_file denied"], "stderr repeats what the result lists");
        let mut only_stderr = StreamState::default();
        only_stderr.observe(r#"{"event":"result","result":{"status":"SUCCESS","response":"{}"}}"#);
        assert_eq!(only_stderr.finish(&out).expect("ok").denials, ["notice: write_file(/etc) soft-denied"]);
    }

    #[test]
    fn a_failed_result_is_a_failure() {
        let mut s = StreamState::default();
        s.observe(r#"{"event":"result","result":{"status":"ERROR","error":{"message":"quota exhausted"}}}"#);
        let out = process::Output { code: Some(1), stdout: String::new(), stderr: String::new(), timed_out: false, cancelled: false };
        assert_eq!(s.finish(&out).expect_err("fails"), ExecError::Failed("Antigravity stopped: quota exhausted".into()));
    }
}
