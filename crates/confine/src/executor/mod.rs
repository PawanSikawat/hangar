//! Executors carry out a run (or a triage) and return structured output.
//!
//! An executor is chosen by the automation's `executor.type` (or a run's "Run
//! with" choice). New kinds plug in by implementing [`Executor`] and
//! registering under their type name in [`Executors`].
//!
//! The AI tools (Claude Code, Codex, Antigravity) each turn the same
//! [`Grants`] plan into their own controls, and write their transcript in one
//! shape (Claude Code's `stream-json` lines, see [`transcript`]) with the tool's
//! own output kept beside it in `transcript.raw.jsonl`.

mod antigravity;
mod claude;
mod codex;
mod command;
mod scripted;
pub mod transcript;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use hangar_core::spec::automation::ExecutorSpec;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

pub use antigravity::{
    AntigravityExecutor, build_args as antigravity_args, settings_json as antigravity_settings, transcript_of as antigravity_transcript,
};
pub use claude::{ClaudeExecutor, build_args as claude_args, settings_json as claude_settings};
pub use codex::{
    CodexExecutor, build_args as codex_args, no_tools_denies as codex_no_tools_denies, run_in_sandbox as codex_run_in_sandbox,
    transcript_of as codex_transcript,
};
pub use command::CommandExecutor;
pub use scripted::ScriptedExecutor;

use crate::confinement::Grants;

/// The temp-folder variables of a run in `workdir`, and the folder made: temporary files go inside the run's own
/// workspace, the one place every tool's sandbox lets it write, and never shared between runs. A real run and every
/// Verify safety call take it from here so they cannot drift: a call that keeps the owner's `/var/folders/…/T` reads
/// a folder Antigravity's sandbox always opens (#69 review CF1).
pub fn run_temp_env(workdir: &std::path::Path) -> std::io::Result<BTreeMap<String, String>> {
    let tmp = workdir.join(".tmp");
    std::fs::create_dir_all(&tmp)?;
    Ok(["TMPDIR", "TMP", "TEMP"].iter().map(|k| ((*k).to_string(), tmp.display().to_string())).collect())
}

/// Everything an executor needs for one job.
#[derive(Debug, Clone)]
pub struct ExecRequest {
    pub run_id: String,
    /// The working directory (the run's workspace).
    pub workdir: PathBuf,
    /// Where the executor keeps its files (`result.json`, `prompt.md`).
    pub run_dir: PathBuf,
    pub prompt: String,
    pub system_prompt: String,
    pub grants: Grants,
    /// JSON Schema the structured output must match.
    pub schema: Value,
    pub timeout: Duration,
    /// The executor with its model and effort filled from `hangar.yaml`.
    pub spec: ExecutorSpec,
    /// The AI tool's program (unused by the command executor).
    pub binary: String,
    pub env: BTreeMap<String, String>,
    /// No tools at all (triage only reasons over the text it is given).
    pub no_tools: bool,
    /// Deliveries only: Hangar answers the tool's permission prompts (see
    /// `crate::approver`). Claude Code only.
    pub approver: Option<Approver>,
}

/// How to start Hangar's approver for one delivery attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approver {
    /// The `hangar` program.
    pub program: PathBuf,
    /// What was approved (`approver::Expect`) and where answers are logged.
    pub expect: PathBuf,
    pub log: PathBuf,
}

/// What an executor produced.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExecOutput {
    /// Output matching the request's schema, when the executor produced it.
    pub structured: Option<Value>,
    /// Free text (the final message, or program output).
    pub text: String,
    pub cost_usd: Option<f64>,
    /// Input + output tokens, for tools that report usage rather than cost.
    pub tokens: Option<u64>,
    /// Tools the agent tried to use but was not allowed to.
    pub denials: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ExecError {
    #[error("could not start: {0}")]
    Spawn(String),
    #[error("{0}")]
    Failed(String),
    #[error("timed out")]
    TimedOut,
    /// Claude Code stopped at its cost cap (its own `error_max_budget_usd`);
    /// `metered` adds which cap it was.
    #[error("{message}")]
    BudgetStopped { message: String, cap_usd: Option<f64>, cap_from: Option<hangar_core::model::CapSource> },
    /// The tool reported, in its own error fields, a cause that passes on its own (#73): a rate
    /// limit, an overloaded or unavailable provider, a refused connection. Never decided from text.
    #[error("{message}")]
    Temporary { message: String, cause: hangar_core::model::Passing },
    #[error("cancelled")]
    Cancelled,
    /// Not started: a folder the run may write holds a hard link to a file
    /// outside it, which the tool's file-writing tool would write through
    /// (`links::hard_links_out`). `names` are the linked files (empty when a
    /// folder could not be looked through); `message` says what to do.
    #[error("{message}")]
    LinkedOut { message: String, names: Vec<String> },
}

/// Receives each line of the executor's transcript as it happens.
pub type LineSink = Box<dyn FnMut(&str) + Send>;

#[async_trait]
pub trait Executor: Send + Sync + Debug {
    async fn execute(&self, req: ExecRequest, cancel: CancellationToken, on_line: LineSink) -> Result<ExecOutput, ExecError>;

    /// Whether a run may start only after this tool's current version passed
    /// "Verify safety" (true for the real AI tools).
    fn needs_verification(&self) -> bool {
        false
    }
}

/// Executors by type name.
#[derive(Debug, Clone)]
pub struct Executors {
    by_kind: HashMap<String, Arc<dyn Executor>>,
}

impl Default for Executors {
    fn default() -> Self {
        let mut by_kind: HashMap<String, Arc<dyn Executor>> = HashMap::new();
        by_kind.insert("claude".into(), Arc::new(ClaudeExecutor));
        by_kind.insert("codex".into(), Arc::new(CodexExecutor));
        by_kind.insert("antigravity".into(), Arc::new(AntigravityExecutor));
        by_kind.insert("command".into(), Arc::new(CommandExecutor));
        Self { by_kind }
    }
}

impl Executors {
    /// Register (or replace) the executor for a type.
    pub fn with(mut self, kind: &str, executor: Arc<dyn Executor>) -> Self {
        self.by_kind.insert(kind.to_string(), executor);
        self
    }

    pub fn get(&self, kind: &str) -> Option<Arc<dyn Executor>> {
        self.by_kind.get(kind).cloned()
    }
}

/// Refuse to start a tool that writes through a hard link in place (Codex's
/// `apply_patch`, Antigravity's `write_file`, Claude Code's sandboxed shell
/// when it has programs; checked 2026-12-20, #40 Y5-F01, Z3-F03) while a folder it may write holds one to a file
/// outside it. Looks in the workspace and every write grant, off the async
/// workers; a folder it cannot look through refuses too, never assumed clean.
/// A call with no tools writes nothing and is not looked at.
/// A cancel (Stop, a timeout) ends the look at once.
pub(crate) async fn refuse_linked_out(req: &ExecRequest, tool: &str, cancel: &CancellationToken) -> Result<(), ExecError> {
    use crate::links::{HardLinks, SCAN_LIMIT, SCAN_TIME, hard_links_out};
    if req.no_tools {
        return Ok(());
    }
    let dirs: Vec<PathBuf> = std::iter::once(req.workdir.clone()).chain(req.grants.writable().cloned()).collect();
    let walk = tokio::task::spawn_blocking(move || {
        let refs: Vec<&std::path::Path> = dirs.iter().map(PathBuf::as_path).collect();
        hard_links_out(&refs, SCAN_LIMIT, SCAN_TIME)
    });
    let look = tokio::select! {
        () = cancel.cancelled() => return Err(ExecError::Cancelled),
        look = walk => look.map_err(|e| ExecError::Spawn(format!("the look for hard links failed: {e}")))?,
    };
    let remedy = "Remove the extra name or narrow the folder grant.";
    match look {
        HardLinks::Found(files) if files.is_empty() => Ok(()),
        HardLinks::Found(files) => {
            let names: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
            let shown = names.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
            let more = if names.len() > 5 { format!(" and {} more", names.len() - 5) } else { String::new() };
            Err(ExecError::LinkedOut {
                message: format!(
                    "{tool} was not started: {} file(s) in a folder it may write have another name outside it (a hard link), and {tool} can write a file through such a link in place: {shown}{more}. {remedy}",
                    names.len()
                ),
                names,
            })
        }
        HardLinks::Unchecked(dir, why) => Err(ExecError::LinkedOut { message: not_looked_through(tool, &dir, why), names: vec![] }),
    }
}

/// The refusal for a folder that could not be looked through: which limit was reached, and what to do.
fn not_looked_through(tool: &str, dir: &std::path::Path, why: crate::links::Stop) -> String {
    use crate::links::{NOT_LOOKED_THROUGH, SCAN_TIME, Stop};
    let (reason, fix) = match why {
        Stop::Entries(n) => (
            format!("it holds more than {n} entries"),
            "Give the automation a smaller writable folder, or clear out old content in it (old builds, caches, unpacked downloads).",
        ),
        Stop::Time => (
            format!("looking took longer than {} seconds", SCAN_TIME.as_secs()),
            "Give the automation a smaller writable folder, or clear out old content in it (old builds, caches, unpacked downloads).",
        ),
        Stop::Unreadable => (
            "part of it is unreadable".to_string(),
            "Make everything in it readable to you (a folder a run locked needs `chmod -R u+rwx`) or narrow the folder grant.",
        ),
    };
    format!(
        "{tool} was not started: Hangar {NOT_LOOKED_THROUGH} {} for hard links to files outside it, which {tool} can write through in place: {reason}. {fix}",
        dir.display()
    )
}

/// A final message as JSON (a fenced block is accepted), for tools that return
/// their structured answer as text.
pub(crate) fn parse_json(text: &str) -> Option<Value> {
    serde_json::from_str(hangar_core::result::strip_fence(text.trim())).ok().filter(Value::is_object)
}

#[cfg(test)]
mod look_tests {
    use super::*;
    use crate::links::Stop;

    #[test]
    fn the_refusal_names_the_limit_that_was_reached_and_what_to_do() {
        let dir = std::path::Path::new("/work/release-check");
        let entries = not_looked_through("Claude Code", dir, Stop::Entries(5_000_000));
        assert!(entries.contains("/work/release-check") && entries.contains("more than 5000000 entries"), "{entries}");
        assert!(entries.contains("smaller writable folder") && entries.contains("clear out old content"), "{entries}");
        let time = not_looked_through("Codex", dir, Stop::Time);
        assert!(time.contains("longer than 30 seconds") && time.contains("smaller writable folder"), "{time}");
        let unreadable = not_looked_through("Codex", dir, Stop::Unreadable);
        assert!(unreadable.contains("unreadable") && unreadable.contains("chmod -R u+rwx"), "{unreadable}");
        assert!(entries.contains(crate::links::NOT_LOOKED_THROUGH));
    }
}

#[cfg(test)]
mod temp_env_tests {
    use super::run_temp_env;

    /// F5's source: a workspace whose `.tmp` cannot be made is an error, never an empty environment.
    #[test]
    fn the_temp_environment_is_made_in_the_workspace_and_an_unmakeable_folder_is_an_error() {
        let t = tempfile::tempdir().expect("tempdir");
        let env = run_temp_env(t.path()).expect("made");
        let tmp = t.path().join(".tmp").display().to_string();
        assert_eq!(env.len(), 3);
        assert!(env.values().all(|v| *v == tmp) && t.path().join(".tmp").is_dir());
        let blocked = tempfile::tempdir().expect("tempdir");
        std::fs::write(blocked.path().join(".tmp"), "a file where the folder goes").expect("w");
        assert!(run_temp_env(blocked.path()).is_err());
    }
}
