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

/// Absolute, because the child runs in another folder than Hangar does.
fn abs(path: &std::path::Path) -> std::path::PathBuf {
    hangar_core::layout::absolute(path.to_path_buf())
}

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
        spec.env.insert("HANGAR_WORKSPACE".into(), abs(&req.workdir).display().to_string());
        spec.env.insert("HANGAR_RUN_ID".into(), req.run_id.clone());
        spec.env.insert("HANGAR_RUN_DIR".into(), abs(&req.run_dir).display().to_string());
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
        let structured = match tokio::fs::read_to_string(abs(&req.run_dir).join(RESULT_FILE)).await {
            Ok(text) => {
                Some(serde_json::from_str::<Value>(&text).map_err(|e| ExecError::Failed(format!("{RESULT_FILE} is not JSON: {e}")))?)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(ExecError::Failed(format!("cannot read {RESULT_FILE}: {e}"))),
        };
        let text = out.stdout.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default().to_string();
        Ok(ExecOutput { structured, text, ..ExecOutput::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confinement::Grants;
    use std::time::Duration;

    fn req(dir: &std::path::Path, script: &str) -> ExecRequest {
        ExecRequest {
            run_id: "r1".into(),
            workdir: dir.to_path_buf(),
            run_dir: dir.to_path_buf(),
            prompt: "the prompt".into(),
            system_prompt: String::new(),
            grants: Grants::default(),
            schema: Value::Null,
            timeout: Duration::from_secs(5),
            spec: ExecutorSpec::Command { command: vec!["sh".into(), "-c".into(), script.into()] },
            binary: String::new(),
            env: Default::default(),
            no_tools: false,
            approver: None,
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
    async fn relative_run_and_workspace_folders_reach_the_child_as_absolute_paths() {
        let auto = tempfile::tempdir().expect("tempdir");
        // The folder lives under the system temp folder; the path the executor gets is relative to the
        // process's folder, built by walking up from it (no scratch folder in the source tree).
        let rel = tempfile::tempdir().expect("tempdir");
        let cwd = std::env::current_dir().expect("cwd");
        let up = cwd.components().count() - 1;
        let rel_path: std::path::PathBuf =
            std::iter::repeat_n("..", up).collect::<std::path::PathBuf>().join(rel.path().strip_prefix("/").expect("absolute"));
        assert!(rel_path.is_relative());
        let mut r = req(&rel_path, r#"echo '{"summary":"ok"}' > "$HANGAR_RUN_DIR/result.json"; test -d "$HANGAR_WORKSPACE""#);
        r.env.insert("HANGAR_AUTOMATION_DIR".into(), auto.path().display().to_string());
        let out = CommandExecutor.execute(r, CancellationToken::new(), Box::new(|_| {})).await.expect("runs");
        assert_eq!(out.structured, Some(serde_json::json!({"summary": "ok"})));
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
