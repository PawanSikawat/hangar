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
pub use codex::{CodexExecutor, build_args as codex_args, transcript_of as codex_transcript};
pub use command::CommandExecutor;
pub use scripted::ScriptedExecutor;

use crate::confinement::Grants;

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
        HardLinks::Unchecked(dir) => Err(ExecError::LinkedOut {
            message: format!(
                "{tool} was not started: Hangar could not look through {} (more than {SCAN_LIMIT} entries, over {} seconds, or unreadable) for hard links to files outside it, which {tool} can write through in place. \
                 Make everything in it readable to you (a folder a run locked needs `chmod -R u+rwx`) or narrow the folder grant.",
                dir.display(),
                SCAN_TIME.as_secs()
            ),
            names: vec![],
        }),
    }
}

/// A final message as JSON (a fenced block is accepted), for tools that return
/// their structured answer as text.
pub(crate) fn parse_json(text: &str) -> Option<Value> {
    serde_json::from_str(hangar_core::result::strip_fence(text.trim())).ok().filter(Value::is_object)
}
