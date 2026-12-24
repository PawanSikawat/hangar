//! Retrying runs that failed for a passing reason, on their own (#73).
//!
//! A run that failed because of a rate limit, a provider that is down or a lost connection (decided
//! from what the tool reports in its own fields, `ExecError::Temporary`, or from the executor's own
//! timeout before a single tool call, never from text) is tried again later, up to twice, after the
//! waits in `auto_retry_waits_secs` (5 and 30 minutes). The owner hears about it only when the last
//! attempt failed too, and the usual failed-run alert then names the retries.
//!
//! - **Only runs that cannot have acted yet**: the same rule as the cheaper-model twins
//!   (`Engine::acts_beyond_drafts`): drafts only, no writable folder, no host, no Hangar-run tool,
//!   connectors at most read. Any other run is never retried on its own.
//! - **Never held, never flagged, never tripped**: a held automation, a flagged case or any signal on
//!   the attempt stops the retries (the failure is announced as usual, with the reason).
//! - **Stored, settled once**: a pending retry is a row in `auto_retries` (a time, not a timer), so it
//!   survives a restart. `pending -> started` is one compare-and-set the caller acts on only when its
//!   own update took the row; a retry that was due more than an hour ago (Hangar was not running) is
//!   dropped and the failure announced, never run late.
//! - **One run at a time**: the automation's next run, whoever starts it (the schedule, an event, the
//!   owner), makes a pending retry give way (dropped, announced) and stops a running one (`give_way`).
//! - **Budgets**: the retry is an ordinary run, metered and refused over a cap like any other.
//! - **Only the last attempt alerts**: attempts that will be retried raise no item and no alert.
//!
//! What each tool reports is in `.agents/rules/security.md` (Claude Code only, today).

use chrono::Utc;
use futures::FutureExt as _;
use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::enums::{RunStatus, TriggerKind};
use hangar_core::friction::Kind as FrictionKind;
use hangar_core::model::{AutoRetry, Passing, Run, RunContext, RunKind};
use hangar_store::{AutoRetryRow, RETRY_DROPPED, RETRY_PENDING, RETRY_STARTED, RunFilter, StoreError};
use serde::Serialize;
use serde_json::Value;

use crate::context::RunEngine;
use crate::friction::tag;
use crate::runner::StartRun;
use crate::{Engine, Result};

/// A retry that was due longer ago than this is dropped, not run: Hangar was not running, and the
/// news is old.
const STALE_AFTER: chrono::Duration = chrono::Duration::hours(1);
/// A retry claimed but never turned into a run (Hangar stopped between the two) is reported after this.
const LOST_AFTER: chrono::Duration = chrono::Duration::minutes(5);

/// Whether a transcript shows the agent calling a tool (a block of type `tool_use`). A line that
/// cannot be read counts as one: a call that cannot be ruled out is a call.
pub(crate) fn made_a_tool_call(transcript: &str) -> bool {
    transcript.lines().filter(|l| !l.trim().is_empty()).any(|l| match serde_json::from_str::<Value>(l) {
        Ok(v) => {
            v["type"] == "assistant"
                && v.pointer("/message/content").and_then(Value::as_array).is_some_and(|c| c.iter().any(|b| b["type"] == "tool_use"))
        }
        Err(_) => true,
    })
}

/// One attempt of a chain, as the run page lists it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Attempt {
    pub id: String,
    /// 0 for the first attempt.
    pub attempt: u8,
    pub status: RunStatus,
    /// When it started.
    pub at: chrono::DateTime<Utc>,
}

/// The next retry of a chain, waiting for its time.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct NextRetry {
    /// The failed attempt it follows.
    pub after: String,
    /// The retry's number.
    pub attempt: u8,
    pub due_at: chrono::DateTime<Utc>,
}

/// What the run page shows about automatic retries of one run (#73).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AutoRetryView {
    /// The most retries a chain gets now (`auto_retry_waits_secs`).
    pub max: usize,
    /// This run's place in its chain: 0 for the first attempt.
    pub attempt: u8,
    /// The passing cause this run failed with.
    pub cause: Option<Passing>,
    /// Every attempt of the chain, in order.
    pub attempts: Vec<Attempt>,
    /// The retry that waits, when one does.
    pub next: Option<NextRetry>,
    /// Why this run was not (or no longer will be) retried on its own.
    pub why_not: Option<String>,
}

impl<S: crate::Scope> Engine<S> {
    /// The usual failure of a run, once nothing will retry it: a required item and an alert, the
    /// alert naming the automatic retries that came first and why no more follow (`why`).
    pub(crate) async fn announce_failure(&self, run: &Run) {
        let why = run.context.auto_retry.as_ref().and_then(|a| a.not_retried.as_deref());
        let error = run.error.as_deref().unwrap_or("unknown error");
        self.attach_failure_item(run, error).await;
        let retries = run.context.auto_retry.as_ref().map_or(0, |a| a.attempt);
        let mut body = error.to_string();
        if retries > 0 {
            body.push_str(&format!(" Retried automatically {retries} time{} first.", if retries == 1 { "" } else { "s" }));
        }
        if let Some(why) = why {
            body.push_str(&format!(" Not retried: {why}."));
        }
        self.friction(FrictionKind::FailedRunAlert, |e| {
            e.entity = tag(&run.id);
            e.automation = tag(&run.automation_id);
            e.count = Some(u32::from(retries));
            e.element = run.context.auto_retry.as_ref().and_then(|a| a.cause).and_then(|c| tag(c.as_str()));
        });
        self.alert(
            Alert::new(AlertKind::RunFailed, Rules::normal())
                .of(&run.automation_id)
                .at(format!("runs/{}", run.id))
                .count(usize::from(retries)),
            &format!("Failed: {}", run.title),
            &body,
        );
    }
}

impl RunEngine {
    /// A run just failed. Decide whether Hangar retries it on its own, and plan the retry if so.
    /// True when the failure is not announced yet: a retry is planned, or the chain's failure
    /// was already announced when this attempt was given way to another run. `passing` is the
    /// cause the executor reported; `clear` is that the attempt showed no sign of injection.
    /// Writes the attempt's place in its chain to `run.context`.
    pub(crate) async fn plan_auto_retry(&self, run: &mut Run, passing: Option<Passing>, clear: bool) -> bool {
        let waits = self.registry().settings.auto_retry_waits_secs.clone();
        let of = u8::try_from(waits.len()).unwrap_or(u8::MAX);
        let (root, attempt) = match &run.context.auto_retry {
            Some(a) => (a.root.clone(), a.attempt),
            None => (run.id.clone(), 0),
        };
        // A retry that was given way to the automation's next run: its chain was announced then.
        if attempt > 0 {
            // By its place in the chain, not by the link to this run: a run that failed before the link was written
            // still finds the row that was dropped for it.
            if let Ok(Some(row)) = self.inner.store.auto_retry_at(&root, attempt).await {
                if row.state == RETRY_DROPPED {
                    run.context.auto_retry = Some(AutoRetry { root, attempt, of, cause: passing, not_retried: row.why });
                    return true;
                }
            }
        }
        let why = match passing {
            None => None,
            Some(_) => self.why_not_retried(run, attempt, waits.len(), clear).await,
        };
        let cause_known = passing.is_some();
        if let (Some(cause), None) = (passing, &why) {
            let due = self.now() + chrono::Duration::seconds(i64::try_from(waits[usize::from(attempt)]).unwrap_or(i64::MAX));
            let row = AutoRetryRow {
                run_id: run.id.clone(),
                automation_id: run.automation_id.clone(),
                root_id: root.clone(),
                attempt: attempt + 1,
                cause: cause.as_str().to_string(),
                due_at: due,
                state: RETRY_PENDING.into(),
                why: None,
                new_run_id: None,
                created_at: self.now(),
                settled_at: None,
            };
            match self.inner.store.plan_auto_retry(row).await {
                // Planned now, or already planned by an earlier call: either way a retry is coming.
                Ok(_) => {
                    run.context.auto_retry = Some(AutoRetry { root, attempt, of, cause: Some(cause), not_retried: None });
                    self.friction(FrictionKind::RunAutoRetry, |e| {
                        e.entity = tag(&run.id);
                        e.automation = tag(&run.automation_id);
                        e.element = tag(cause.as_str());
                        e.count = Some(u32::from(attempt) + 1);
                    });
                    return true;
                }
                // The plan could not be written: the failure is announced, never silently kept.
                Err(e) => {
                    tracing::warn!("could not plan the retry of {}: {e}", run.id);
                    run.context.auto_retry =
                        Some(AutoRetry { root, attempt, of, cause: Some(cause), not_retried: Some("its retry could not be saved".into()) });
                    return false;
                }
            }
        }
        if attempt > 0 || cause_known {
            run.context.auto_retry = Some(AutoRetry { root, attempt, of, cause: passing, not_retried: why });
        }
        false
    }

    /// Why a failed attempt with a passing cause is not retried; `None` when it may be.
    async fn why_not_retried(&self, run: &Run, attempt: u8, waits: usize, clear: bool) -> Option<String> {
        if waits == 0 {
            return Some("automatic retries are off (auto_retry_waits_secs)".into());
        }
        if usize::from(attempt) >= waits {
            return Some("the automatic retries were used up".into());
        }
        if run.kind != RunKind::Real {
            return Some("it is not real work".into());
        }
        if let Some(acts) = self.acts_beyond_drafts(&run.automation_id) {
            return Some(acts.for_retry());
        }
        if !clear || self.held(run).await {
            return Some("it is held or flagged after possible prompt injection".into());
        }
        if let Some(r) = self.over_budget(Some(&run.automation_id)).await {
            return Some(r.message);
        }
        None
    }

    /// The cause of a timeout that passes on its own: it timed out before it made a tool call, an AI
    /// tool's run only. A transcript that cannot be read is not ruled out.
    pub(crate) fn timeout_before_any_call(&self, run: &Run) -> Option<Passing> {
        run.agent?;
        let text = match std::fs::read_to_string(self.inner.layout.run_dir(&run.id).join(crate::workspace::TRANSCRIPT_FILE)) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return None,
        };
        (!made_a_tool_call(&text)).then_some(Passing::Timeout)
    }

    /// An attempt that succeeded after automatic retries: the alert it saved is counted.
    pub(crate) fn friction_recovered(&self, run: &Run) {
        let Some(a) = run.context.auto_retry.as_ref().filter(|a| a.attempt > 0) else { return };
        self.friction(FrictionKind::RunAutoRecovered, |e| {
            e.entity = tag(&run.id);
            e.automation = tag(&run.automation_id);
            e.count = Some(u32::from(a.attempt));
        });
    }
}

impl Engine {
    /// Start the retries whose time has come (one pass of the scheduler, `Engine::tick`).
    pub(crate) async fn tick_auto_retries(&self) {
        let now = self.now();
        // A claimed retry that never became a run: Hangar stopped between the two.
        for row in self.inner.store.lost_auto_retries(now - LOST_AFTER).await.unwrap_or_default() {
            // The run may have been made and only its link lost: find it before saying nothing started.
            match self.run_of_attempt(&row).await {
                Ok(Some(run)) => {
                    if let Err(e) = self.inner.store.set_auto_retry_run(&row.run_id, &run.id).await {
                        tracing::warn!("could not link the retry of {} to {}: {e}", row.run_id, run.id);
                    }
                }
                Ok(None) => {
                    self.give_up(&row, RETRY_STARTED, "Hangar stopped before it could start", true).await;
                }
                // Not told wrongly for a store that could not be read: the next tick looks again.
                Err(e) => tracing::warn!("could not look for the run of a retry of {}: {e}", row.run_id),
            }
        }
        for row in self.inner.store.due_auto_retries(now).await.unwrap_or_default() {
            let one = self.start_auto_retry(row, now);
            if std::panic::AssertUnwindSafe(one).catch_unwind().await.is_err() {
                tracing::error!("an automatic retry panicked; the rest still run");
            }
        }
    }

    /// One due retry: start it, wait for it, or give it up with the reason.
    async fn start_auto_retry(&self, row: AutoRetryRow, now: chrono::DateTime<Utc>) {
        let old = match self.inner.store.get_run(&row.run_id).await {
            Ok(old) => old,
            // Only a run that is not there is gone; a store that could not be read leaves the row for the next tick.
            Err(StoreError::NotFound(_)) => {
                self.give_up(&row, RETRY_PENDING, "the failed run is gone", false).await;
                return;
            }
            Err(e) => {
                tracing::warn!("could not read {} for its retry: {e}", row.run_id);
                return;
            }
        };
        let reg = self.registry();
        let state = self.inner.store.trigger_state(&row.automation_id).await.ok();
        let refusal: Option<&str> = if now - row.due_at > STALE_AFTER {
            Some("Hangar was not running when it was due")
        } else if !reg.automations.get(&row.automation_id).is_some_and(|a| a.spec.enabled) {
            Some("the automation is off or gone")
        } else if reg.settings.auto_retry_waits_secs.is_empty() {
            Some("automatic retries were turned off")
        } else if state.as_ref().is_none_or(|s| s.paused) {
            Some("the automation is paused")
        } else if state.as_ref().is_none_or(|s| s.tripped_by.is_some()) || self.held(&old).await {
            Some("it is held or flagged after possible prompt injection")
        } else if self.acts_beyond_drafts(&row.automation_id).is_some() {
            // Its grants changed since it failed: judged again, from what a run would be granted now.
            Some("it may now act beyond drafts: its grants changed")
        } else {
            None
        };
        if let Some(why) = refusal {
            self.give_up(&row, RETRY_PENDING, why, true).await;
            return;
        }
        // Another run of the automation is going now (one that began before this one failed): wait.
        let busy = RunFilter {
            automation_id: Some(row.automation_id.clone()),
            statuses: vec![RunStatus::Queued, RunStatus::Running],
            limit: Some(1),
            ..Default::default()
        };
        if self.inner.store.list_runs(busy).await.map(|r| !r.is_empty()).unwrap_or(true) {
            return;
        }
        // The one place a retry is started: whoever's update takes the row runs it.
        if !self.inner.store.claim_auto_retry(&row.run_id, now).await.unwrap_or(false) {
            return;
        }
        let req = StartRun {
            trigger: TriggerKind::Retry,
            inputs: old.inputs.as_object().cloned().unwrap_or_default(),
            event: old.event.clone(),
            case_id: old.case_id.clone(),
            title: Some(old.title.clone()),
            retry_of: Some(old.id.clone()),
            actor: "hangar".into(),
            via: None,
            agent: None,
            model: None,
            context: RunContext {
                rerun_of: old.context.rerun_of.clone(),
                focus: old.context.focus.clone(),
                note: old.context.note.clone(),
                max_budget_usd: old.context.max_budget_usd,
                auto_retry: Some(AutoRetry {
                    root: row.root_id.clone(),
                    attempt: row.attempt,
                    of: u8::try_from(self.registry().settings.auto_retry_waits_secs.len()).unwrap_or(u8::MAX),
                    cause: None,
                    not_retried: None,
                }),
                ..RunContext::default()
            },
        };
        match self.start_run(&row.automation_id, req).await {
            Ok(run) => {
                // A link that cannot be written is found again by the sweep for claims with no run.
                if let Err(e) = self.inner.store.set_auto_retry_run(&row.run_id, &run.id).await {
                    tracing::warn!("could not link the retry of {} to {}: {e}", row.run_id, run.id);
                }
                // The automation's next run began while this one was being made: it gave way, and so does this.
                let given_way =
                    self.inner.store.auto_retry_after(&row.run_id).await.ok().flatten().is_some_and(|r| r.state == RETRY_DROPPED);
                if given_way {
                    let _ = self.cancel_run(&run.id).await;
                }
            }
            // Refused (a budget, a hold, a full disk, Hangar stopping): given up and told, never kept.
            Err(e) => {
                self.give_up(&row, RETRY_STARTED, &format!("it could not start: {e}"), true).await;
            }
        }
    }

    /// Give a retry up, saying why. When `announce`, the failed run's usual failure (item and alert)
    /// is raised now, since nothing retries it any more. True when this call took the row.
    async fn give_up(&self, row: &AutoRetryRow, from: &str, why: &str, announce: bool) -> bool {
        // The failed run is read first: a failure that cannot be announced must not be dropped with its row.
        let old = match self.inner.store.get_run(&row.run_id).await {
            Ok(old) => Some(old),
            Err(StoreError::NotFound(_)) => None,
            Err(e) => {
                tracing::warn!("could not read {} to give up its retry: {e}", row.run_id);
                return false;
            }
        };
        let took = self.inner.store.drop_auto_retry(&row.run_id, from, why, self.now()).await.unwrap_or(false);
        if took {
            if let Some(mut old) = old {
                // A run saved before Hangar stopped may lack its place in the chain: the row knows it.
                let of = u8::try_from(self.registry().settings.auto_retry_waits_secs.len()).unwrap_or(u8::MAX);
                let mut a = old.context.auto_retry.clone().unwrap_or_else(|| AutoRetry {
                    root: row.root_id.clone(),
                    attempt: row.attempt.saturating_sub(1),
                    of,
                    cause: None,
                    not_retried: None,
                });
                a.not_retried = Some(why.to_string());
                old.context.auto_retry = Some(a);
                let _ = self.inner.store.set_run_context(&old.id, old.context.clone()).await;
                self.inner.bus.publish("run", Some(&old.id));
                if announce {
                    self.announce_failure(&old).await;
                }
            }
        }
        took
    }

    /// A run of the automation is about to start by something other than a retry: a pending retry
    /// gives way, and a running one is stopped, so only one runs (#73). `retried` is the run the
    /// owner is retrying by hand, whose own retry is dropped without a word.
    pub(crate) async fn auto_retry_give_way(&self, automation_id: &str, retried: Option<&str>) {
        const WHY: &str = "the automation's next run started, and only one run goes at a time";
        for row in self.inner.store.auto_retries_in(automation_id, RETRY_PENDING).await.unwrap_or_default() {
            self.give_up(&row, RETRY_PENDING, WHY, retried != Some(row.run_id.as_str())).await;
        }
        for row in self.inner.store.auto_retries_in(automation_id, RETRY_STARTED).await.unwrap_or_default() {
            // Claimed, but its run is not made yet (the start finds it dropped and stops it), or
            // running here now.
            let running = row.new_run_id.as_deref().filter(|id| self.is_active(id));
            if row.new_run_id.is_some() && running.is_none() {
                continue;
            }
            if self.give_up(&row, RETRY_STARTED, WHY, retried != Some(row.run_id.as_str())).await {
                if let Some(id) = running {
                    let _ = self.cancel_run(id).await;
                }
            }
        }
    }

    /// The run made for a retry, found by its place in the chain (its own context says it), when the link to it was lost.
    async fn run_of_attempt(&self, row: &AutoRetryRow) -> Result<Option<Run>> {
        let recent = RunFilter { automation_id: Some(row.automation_id.clone()), limit: Some(200), ..Default::default() };
        let runs = self.inner.store.list_runs(recent).await?;
        Ok(runs.into_iter().find(|r| r.context.auto_retry.as_ref().is_some_and(|a| a.root == row.root_id && a.attempt == row.attempt)))
    }

    /// A retry of this automation running in another Hangar process (a foreground `hangar run`, or the server when
    /// this is the foreground) cannot be stopped from here, so a new run is refused instead of overlapping it (#73).
    pub(crate) async fn refuse_beside_a_retry_elsewhere(&self, automation_id: &str) -> Result<()> {
        for row in self.inner.store.auto_retries_in(automation_id, RETRY_STARTED).await? {
            let Some(id) = row.new_run_id.filter(|id| !self.is_active(id)) else { continue };
            if !self.inner.store.get_run(&id).await?.status.is_terminal() {
                return Err(crate::EngineError::Conflict(format!(
                    "a retry of {automation_id} is running in another Hangar process; stop it there or wait for it"
                )));
            }
        }
        Ok(())
    }

    /// What the run page shows about automatic retries of `run`; `None` when they have nothing to do with it.
    pub async fn auto_retry_view(&self, run: &Run) -> Result<Option<AutoRetryView>> {
        let mine = run.context.auto_retry.as_ref();
        let root = mine.map_or_else(|| run.id.clone(), |a| a.root.clone());
        let rows = self.inner.store.auto_retries_of(&root).await?;
        let own_row = rows.iter().find(|r| r.run_id == run.id);
        if mine.is_none() && rows.is_empty() {
            return Ok(None);
        }
        let mut attempts = vec![];
        for (attempt, id) in
            std::iter::once((0u8, root.clone())).chain(rows.iter().filter_map(|r| Some((r.attempt, r.new_run_id.clone()?))))
        {
            if let Ok(r) = self.inner.store.get_run(&id).await {
                attempts.push(Attempt { id, attempt, status: r.status, at: r.created_at });
            }
        }
        let next = rows.iter().find(|r| r.state == RETRY_PENDING).map(|r| NextRetry {
            after: r.run_id.clone(),
            attempt: r.attempt,
            due_at: r.due_at,
        });
        Ok(Some(AutoRetryView {
            max: self.registry().settings.auto_retry_waits_secs.len(),
            attempt: mine.map_or(0, |a| a.attempt),
            cause: mine.and_then(|a| a.cause),
            attempts,
            next,
            why_not: own_row.and_then(|r| r.why.clone()).or_else(|| mine.and_then(|a| a.not_retried.clone())),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::made_a_tool_call;

    #[test]
    fn a_tool_call_is_a_block_of_that_type_and_anything_unreadable_counts_as_one() {
        let text = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"tool_use"}]}}"#;
        assert!(!made_a_tool_call(""), "no transcript, no call");
        assert!(!made_a_tool_call(&format!("{text}\n\n{{\"type\":\"system\"}}")), "words are not a call");
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{}}]}}"#;
        assert!(made_a_tool_call(&format!("{text}\n{call}")));
        // A user line (a tool's output) that spells one is not the agent calling.
        assert!(!made_a_tool_call(r#"{"type":"user","message":{"content":[{"type":"tool_use"}]}}"#));
        assert!(made_a_tool_call("{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_u"), "a cut line could hide one");
    }
}
