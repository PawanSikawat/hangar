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
    /// When set, each call waits for one [`release`](Self::release) before
    /// answering, so a test can act while a run is in flight without racing
    /// a clock.
    hold: Option<Arc<tokio::sync::Semaphore>>,
    /// Calls that panic instead of answering (to test what a panic leaves behind).
    panics: Arc<Mutex<usize>>,
}

impl ScriptedExecutor {
    pub fn new() -> Self {
        Self::default()
    }

    /// An executor whose calls each wait for a [`release`](Self::release).
    pub fn holding() -> Self {
        Self { hold: Some(Arc::new(tokio::sync::Semaphore::new(0))), ..Self::default() }
    }

    /// Let one held call (now or the next one) answer. A release no call
    /// takes is kept for the next call, so release once per call that
    /// reaches the executor. Does nothing unless built with
    /// [`holding`](Self::holding).
    pub fn release(&self) {
        if let Some(h) = &self.hold {
            h.add_permits(1);
        }
    }

    /// Queue the next answer.
    pub fn push(&self, answer: Result<ExecOutput, ExecError>) -> &Self {
        if let Ok(mut q) = self.answers.lock() {
            q.push_back(answer);
        }
        self
    }

    /// Make the next call panic.
    pub fn push_panic(&self) -> &Self {
        if let Ok(mut n) = self.panics.lock() {
            *n += 1;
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
        let panic_now = self.panics.lock().is_ok_and(|mut n| {
            let now = *n > 0;
            *n = n.saturating_sub(1);
            now
        });
        if panic_now {
            panic!("scripted executor panic");
        }
        match self.transcripts.lock().ok().and_then(|mut q| q.pop_front()) {
            Some(lines) => lines.iter().for_each(|l| on_line(l)),
            None => on_line(r#"{"type":"scripted"}"#),
        }
        if let Some(d) = self.delay {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(ExecError::Cancelled),
                () = tokio::time::sleep(d) => {}
            }
        }
        if let Some(h) = &self.hold {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(ExecError::Cancelled),
                p = h.acquire() => p.map(tokio::sync::SemaphorePermit::forget).unwrap_or_default(),
            }
        }
        let next = self.answers.lock().ok().and_then(|mut q| q.pop_front());
        next.unwrap_or_else(|| Ok(ExecOutput { structured: Some(serde_json::json!({"summary": "scripted"})), ..ExecOutput::default() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req() -> ExecRequest {
        ExecRequest {
            run_id: "r1".into(),
            workdir: "/nowhere".into(),
            run_dir: "/nowhere".into(),
            prompt: String::new(),
            system_prompt: String::new(),
            grants: crate::confinement::Grants::default(),
            schema: serde_json::Value::Null,
            timeout: std::time::Duration::from_secs(5),
            spec: super::super::ExecutorSpec::Command { command: vec![] },
            binary: String::new(),
            env: Default::default(),
            no_tools: false,
            approver: None,
        }
    }

    #[tokio::test]
    async fn a_held_call_answers_only_once_released_and_a_cancel_still_ends_it() {
        // Without a hold, a release does nothing and calls answer at once.
        ScriptedExecutor::new().release();
        let exec = ScriptedExecutor::holding();
        exec.push_json(serde_json::json!({ "summary": "held" }));
        let call = tokio::spawn({
            let exec = exec.clone();
            async move { exec.execute(req(), CancellationToken::new(), Box::new(|_| {})).await }
        });
        while exec.requests().is_empty() {
            tokio::task::yield_now().await;
        }
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert!(!call.is_finished(), "a call that reached the executor waits for its release");
        exec.release();
        let out = call.await.expect("joins").expect("answers");
        assert_eq!(out.structured, Some(serde_json::json!({ "summary": "held" })));

        // A release given before the call lets it through at once.
        exec.release();
        assert!(exec.execute(req(), CancellationToken::new(), Box::new(|_| {})).await.is_ok());

        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(exec.execute(req(), cancel, Box::new(|_| {})).await, Err(ExecError::Cancelled)));
    }
}
