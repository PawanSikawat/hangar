//! An executor that returns prepared answers, for tests and demos.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use super::{ExecError, ExecOutput, ExecRequest, Executor, LineSink};

/// Returns queued outputs in order, recording every request it receives.
#[derive(Debug, Clone, Default)]
pub struct ScriptedExecutor {
    answers: Arc<Mutex<VecDeque<Result<ExecOutput, ExecError>>>>,
    /// Transcript lines the next calls write, in order (none: one placeholder line).
    transcripts: Arc<Mutex<VecDeque<Vec<String>>>>,
    requests: Arc<Mutex<Vec<ExecRequest>>>,
    /// How long each call takes (to test cancellation and concurrency).
    pub delay: Option<std::time::Duration>,
    /// Act like a real AI tool: runs need a passed safety check.
    pub needs_verification: bool,
}

impl ScriptedExecutor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue the next answer.
    pub fn push(&self, answer: Result<ExecOutput, ExecError>) -> &Self {
        if let Ok(mut q) = self.answers.lock() {
            q.push_back(answer);
        }
        self
    }

    /// Queue a structured answer.
    pub fn push_json(&self, v: serde_json::Value) -> &Self {
        self.push(Ok(ExecOutput { structured: Some(v), ..ExecOutput::default() }))
    }

    /// Queue the transcript lines the next call writes.
    pub fn push_transcript(&self, lines: Vec<String>) -> &Self {
        if let Ok(mut q) = self.transcripts.lock() {
            q.push_back(lines);
        }
        self
    }

    /// Every request received so far.
    pub fn requests(&self) -> Vec<ExecRequest> {
        self.requests.lock().map(|r| r.clone()).unwrap_or_default()
    }
}

#[async_trait]
impl Executor for ScriptedExecutor {
    fn needs_verification(&self) -> bool {
        self.needs_verification
    }

    async fn execute(&self, req: ExecRequest, cancel: CancellationToken, mut on_line: LineSink) -> Result<ExecOutput, ExecError> {
        if let Ok(mut r) = self.requests.lock() {
            r.push(req);
        }
        match self.transcripts.lock().ok().and_then(|mut q| q.pop_front()) {
            Some(lines) => lines.iter().for_each(|l| on_line(l)),
            None => on_line(r#"{"type":"scripted"}"#),
        }
        if let Some(d) = self.delay {
            tokio::select! {
                () = tokio::time::sleep(d) => {}
                () = cancel.cancelled() => return Err(ExecError::Cancelled),
            }
        }
        let next = self.answers.lock().ok().and_then(|mut q| q.pop_front());
        next.unwrap_or_else(|| Ok(ExecOutput { structured: Some(serde_json::json!({"summary": "scripted"})), ..ExecOutput::default() }))
    }
}
