//! A program as the executor: for automations that are scripts.
//!
//! Like every program a definition names, it runs in the automation's folder.
//! It gets the prompt on stdin and these environment variables: `HANGAR_RUN_ID`,
//! `HANGAR_RUN_DIR`, `HANGAR_WORKSPACE` (a scratch directory for the run) and
//! anything the run adds (inputs and the event as JSON). It reports by writing `result.json` (a run result) into
//! `HANGAR_RUN_DIR`; without one, a zero exit is a plain success whose summary is
//! the last line of output.

use async_trait::async_trait;
use hangar_core::spec::automation::ExecutorSpec;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{ExecError, ExecOutput, ExecRequest, Executor, LineSink};
use crate::process;

/// The file a command executor writes its result to.
pub const RESULT_FILE: &str = "result.json";

#[derive(Debug, Clone, Copy, Default)]
pub struct CommandExecutor;

#[async_trait]
impl Executor for CommandExecutor {
    async fn execute(&self, req: ExecRequest, cancel: CancellationToken, mut on_line: LineSink) -> Result<ExecOutput, ExecError> {
        let ExecutorSpec::Command { command } = &req.spec else {
            return Err(ExecError::Spawn("the command executor needs `executor.type: command`".into()));
        };
        let base = req.env.get("HANGAR_AUTOMATION_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| req.workdir.clone());
        let mut spec = process::Spec::from_argv(command, &base, req.timeout).map_err(ExecError::Spawn)?;
        spec.env = req.env.clone();
        spec.env.insert("HANGAR_WORKSPACE".into(), req.workdir.display().to_string());
        spec.env.insert("HANGAR_RUN_ID".into(), req.run_id.clone());
        spec.env.insert("HANGAR_RUN_DIR".into(), req.run_dir.display().to_string());
        spec.stdin = Some(req.prompt.clone());
        let out = process::run_streaming(spec, Some(&cancel), |l| on_line(l)).await.map_err(|e| ExecError::Spawn(e.to_string()))?;
        if out.timed_out {
            return Err(ExecError::TimedOut);
        }
        if out.cancelled {
            return Err(ExecError::Cancelled);
        }
        if !out.success() {
            return Err(ExecError::Failed(format!("the command failed: {}", out.summary())));
        }
        let structured = match tokio::fs::read_to_string(req.run_dir.join(RESULT_FILE)).await {
            Ok(text) => {
                Some(serde_json::from_str::<Value>(&text).map_err(|e| ExecError::Failed(format!("{RESULT_FILE} is not JSON: {e}")))?)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(ExecError::Failed(format!("cannot read {RESULT_FILE}: {e}"))),
        };
        let text = out.stdout.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default().to_string();
        Ok(ExecOutput { structured, text, cost_usd: None, denials: vec![] })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confinement::Confinement;
    use std::time::Duration;

    fn req(dir: &std::path::Path, script: &str) -> ExecRequest {
        ExecRequest {
            run_id: "r1".into(),
            workdir: dir.to_path_buf(),
            run_dir: dir.to_path_buf(),
            prompt: "the prompt".into(),
            system_prompt: String::new(),
            confinement: Confinement::default(),
            schema: Value::Null,
            timeout: Duration::from_secs(5),
            spec: ExecutorSpec::Command { command: vec!["sh".into(), "-c".into(), script.into()] },
            claude_binary: String::new(),
            env: Default::default(),
            no_tools: false,
        }
    }

    async fn exec(dir: &std::path::Path, script: &str) -> Result<ExecOutput, ExecError> {
        CommandExecutor.execute(req(dir, script), CancellationToken::new(), Box::new(|_| {})).await
    }

    #[tokio::test]
    async fn result_json_becomes_structured_output() {
        let t = tempfile::tempdir().expect("tempdir");
        let out = exec(t.path(), r#"read p; echo "{\"summary\":\"$p $HANGAR_RUN_ID\"}" > "$HANGAR_RUN_DIR/result.json"; echo done"#)
            .await
            .expect("runs");
        assert_eq!(out.structured, Some(serde_json::json!({"summary": "the prompt r1"})));
        assert_eq!(out.text, "done");
    }

    #[tokio::test]
    async fn without_result_json_the_last_line_is_the_text() {
        let t = tempfile::tempdir().expect("tempdir");
        let out = exec(t.path(), "echo one; echo two").await.expect("runs");
        assert_eq!(out.structured, None);
        assert_eq!(out.text, "two");
    }

    #[tokio::test]
    async fn a_failing_program_or_bad_result_is_an_error() {
        let t = tempfile::tempdir().expect("tempdir");
        assert!(matches!(exec(t.path(), "echo nope >&2; exit 1").await, Err(ExecError::Failed(m)) if m.contains("nope")));
        assert!(exec(t.path(), r#"echo '{' > "$HANGAR_RUN_DIR/result.json""#).await.is_err());
    }
}
