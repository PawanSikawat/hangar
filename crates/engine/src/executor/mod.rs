//! Executors carry out a run (or a triage) and return structured output.
//!
//! An executor is chosen by the automation's `executor.type`. New kinds plug in
//! by implementing [`Executor`] and registering under their type name in
//! [`Executors`].

mod claude;
mod command;
mod scripted;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use hangar_core::spec::automation::ExecutorSpec;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

pub use claude::{ClaudeExecutor, build_args as claude_args};
pub use command::CommandExecutor;
pub use scripted::ScriptedExecutor;

use crate::confinement::Confinement;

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
    pub confinement: Confinement,
    /// JSON Schema the structured output must match.
    pub schema: Value,
    pub timeout: Duration,
    pub spec: ExecutorSpec,
    pub claude_binary: String,
    pub env: BTreeMap<String, String>,
    /// No tools at all (triage only reasons over the text it is given).
    pub no_tools: bool,
}

/// What an executor produced.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExecOutput {
    /// Output matching the request's schema, when the executor produced it.
    pub structured: Option<Value>,
    /// Free text (the final message, or program output).
    pub text: String,
    pub cost_usd: Option<f64>,
    /// Tools the agent tried to use but was not allowed to.
    pub denials: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExecError {
    #[error("could not start: {0}")]
    Spawn(String),
    #[error("{0}")]
    Failed(String),
    #[error("timed out")]
    TimedOut,
    #[error("cancelled")]
    Cancelled,
}

/// Receives each line of the executor's transcript as it happens.
pub type LineSink = Box<dyn FnMut(&str) + Send>;

#[async_trait]
pub trait Executor: Send + Sync + Debug {
    async fn execute(&self, req: ExecRequest, cancel: CancellationToken, on_line: LineSink) -> Result<ExecOutput, ExecError>;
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
