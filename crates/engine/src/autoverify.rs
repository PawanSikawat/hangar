//! Verify safety by itself (#42): a new version of an AI tool is noticed, checked in the
//! background with the same probe the button runs, and the runs that need it wait instead of
//! failing.
//!
//! **Never run unverified.** A run starts only when the version installed *now* passed the
//! current probe. This module only decides whether a run may *wait*; the gate that lets it
//! start is still `Engine::agent_ready`, read again after the wait, once the run holds its slot,
//! from the binary's version at that moment. A check that fails, cannot run, or is for another
//! version never releases a run.
//!
//! **Once per version, one at a time.** Each tool has at most one background worker. It checks
//! the installed version, then looks again: a newer version that arrived meanwhile supersedes
//! whatever was queued (only the latest is ever checked), and a version already tried is never
//! tried again (the cost: at most one automatic check per tool version). The owner's button and
//! the worker share one slot per tool.
//!
//! **A pass is quiet** (an audit line by `hangar`, the AI tools page). **A failure is one
//! Inbox row** per tool (`needs`, kind `verify_failed`), not one per run, and one alert.

use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::time::Duration;

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::enums::{Agent, CheckStatus};
use hangar_core::model::Run;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::agents::{PROBE, Starter, Verification, version};
use crate::{Engine, Result, process};

/// How long a run waits for a check at most before it is blocked, loudly. The probe makes about
/// eight short tool calls with a four-minute limit each, so a healthy check ends well inside it.
pub const MAX_WAIT: Duration = Duration::from_secs(45 * 60);

/// How often a waiting run looks again when nothing woke it.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// Judges a tool instead of the real probe (tests only: nothing in Hangar sets one).
#[async_trait::async_trait]
pub trait Prober: Debug + Send + Sync {
    async fn probe(&self, engine: &Engine, agent: Agent) -> Result<Verification>;
}

/// What background checks and waiting runs remember.
#[derive(Debug, Default)]
pub struct AutoState {
    /// Tools with a worker going.
    working: HashSet<Agent>,
    /// The version last checked by Hangar, per tool: never checked twice.
    tried: HashMap<Agent, String>,
    /// A check that could not run at all: the version and why.
    errors: HashMap<Agent, (String, String)>,
    /// The version whose failure was already told.
    told: HashMap<Agent, String>,
    /// Runs waiting for a tool's check, and since when.
    waiting: HashMap<String, (Agent, crate::Mono)>,
    /// A look at the tools' versions is going (one at a time).
    noticing: bool,
}

/// Whether a run may start, wait or must stop.
#[doc(hidden)]
#[derive(Debug, PartialEq)]
pub enum Gate {
    /// Nothing to wait for: either verified, or today's behaviour applies (the preflight decides).
    Clear,
    /// A check is pending or running for the installed version.
    Wait,
    /// A check ended without a result for the installed version.
    Stop(String),
}

/// How a run's wait ended.
#[derive(Debug, PartialEq)]
pub(crate) enum Held {
    Go,
    Cancelled,
    /// Blocked: why, and whether the tool's Inbox row already tells the owner.
    Blocked {
        why: String,
        row: bool,
    },
}

/// What an automatic check is remembered under: the version and the machine state it ran for, so a
/// changed machine is checked again though the version is the same.
fn attempt(version: &str) -> String {
    format!("{version}@{}", crate::agents::environment())
}

pub(crate) fn verified_for(v: &Verification, current: &str) -> bool {
    v.version == current && v.trusted()
}

impl<S: crate::Scope> Engine<S> {
    fn auto_state<T>(&self, f: impl FnOnce(&mut AutoState) -> T) -> Option<T> {
        self.inner.auto_verify.lock().ok().map(|mut s| f(&mut s))
    }

    /// The installed version of a tool, read from the binary Hangar would start.
    async fn installed_version(&self, agent: Agent) -> Option<String> {
        let binary = self.registry().settings.binary(agent);
        let path = process::locate(&process::resolve_program(&binary, std::path::Path::new("/")))?;
        version(&path).await
    }

    /// Whether the check running for `agent` is Hangar's own.
    pub(crate) fn auto_checking(&self, agent: Agent) -> bool {
        self.auto_state(|s| s.working.contains(&agent)).unwrap_or(false)
    }

    /// Runs waiting for `agent`'s check.
    pub(crate) fn runs_waiting_for(&self, agent: Agent) -> usize {
        self.auto_state(|s| s.waiting.values().filter(|(a, _)| *a == agent).count()).unwrap_or(0)
    }

    /// What a run is waiting for, when it waits: `verify`.
    pub fn run_waiting_for(&self, run_id: &str) -> Option<&'static str> {
        self.auto_state(|s| s.waiting.contains_key(run_id)).unwrap_or(false).then_some("verify")
    }

    /// A newer result for `agent`'s `version` (a pass or a real failure) replaces the note that its
    /// automatic check could not run, so the Inbox row shows what the result says (#42 review
    /// VSURF-F01, VERIFY-F01).
    pub(crate) fn clear_auto_error(&self, agent: Agent, version: &str) {
        self.auto_state(|s| {
            if s.errors.get(&agent).is_some_and(|(v, _)| *v == attempt(version)) {
                s.errors.remove(&agent);
            }
        });
    }

    /// Whether `agent` is a tool Hangar will start: the default, or the executor of an enabled
    /// automation. Its failed check has an Inbox row exactly when this holds (`needs`).
    pub(crate) fn agent_in_use(&self, agent: Agent) -> bool {
        let reg = self.registry();
        reg.settings.default_agent == agent
            || reg.automations.values().any(|a| a.spec.enabled && reg.executor_of(&a.spec).agent() == Some(agent))
    }

    /// A check that could not run for `agent`'s version `current`, and why.
    pub(crate) fn auto_error(&self, agent: Agent, current: &str) -> Option<String> {
        self.auto_state(|s| s.errors.get(&agent).filter(|(v, _)| *v == attempt(current)).map(|(_, why)| why.clone())).flatten()
    }

    /// Whether a run of `agent` may start, wait or must stop (see the module docs).
    pub(crate) async fn verify_gate(&self, agent: Agent) -> Gate {
        let reg = self.registry();
        if !self.inner.executors.get(agent.as_str()).is_some_and(|e| e.needs_verification()) || !reg.settings.auto_verify(agent) {
            return Gate::Clear;
        }
        // Antigravity's own settings block it before any check could matter.
        if agent == Agent::Antigravity && hangar_confine::probe::antigravity_user_settings_problem().is_some() {
            return Gate::Clear;
        }
        let Some(current) = self.installed_version(agent).await else { return Gate::Clear };
        let stored = self.agent_verification(agent).await;
        self.gate_for(agent, &current, stored).await
    }

    /// [`Engine::verify_gate`] once the version and the stored check have been read. The stored
    /// check may be older than the worker's state by the time this runs: see `Next::Stop` below.
    #[doc(hidden)]
    pub async fn gate_for(&self, agent: Agent, current: &str, stored: Option<Verification>) -> Gate {
        let current = current.to_string();
        if stored.as_ref().is_some_and(|v| verified_for(v, &current)) {
            return Gate::Clear;
        }
        // This very version failed the current probe: blocked with that reason, not checked again.
        if stored.as_ref().is_some_and(|v| v.version == current && v.probe >= PROBE && !v.passed) {
            return Gate::Clear;
        }
        enum Next {
            Wait,
            Stop(String),
            Start,
        }
        let next = self
            .auto_state(|s| {
                if s.working.contains(&agent) {
                    Next::Wait
                } else if s.tried.get(&agent) == Some(&attempt(&current)) {
                    let why = s.errors.get(&agent).filter(|(v, _)| *v == attempt(&current)).map(|(_, why)| why.clone());
                    Next::Stop(why.unwrap_or_else(|| "the check ended without a result".into()))
                } else {
                    Next::Start
                }
            })
            .unwrap_or(Next::Wait);
        match next {
            Next::Wait => Gate::Wait,
            // The check above was read before the worker's state, and the worker may have recorded its
            // result and gone idle in between: "tried, not working, no result" is then what a pass for
            // this very version looks like through the older read. Read the record again before
            // blocking a run on it.
            Next::Stop(why) => match self.agent_verification(agent).await {
                Some(v) if verified_for(&v, &current) || (v.version == current && v.probe >= PROBE && !v.passed) => Gate::Clear,
                _ => Gate::Stop(why),
            },
            Next::Start => {
                self.ensure_auto_verify(agent);
                Gate::Wait
            }
        }
    }

    /// Start the tool's background worker unless one is going.
    fn ensure_auto_verify(&self, agent: Agent) {
        if !self.auto_state(|s| s.working.insert(agent)).unwrap_or(false) {
            return;
        }
        self.scope.live_work(&self.inner).spawn(|engine| async move {
            engine.auto_verify_loop(agent).await;
            engine.auto_state(|s| s.working.remove(&agent));
            engine.inner.verify_changed.notify_waiters();
            engine.inner.bus.publish("agents", Some(agent.as_str()));
        });
        self.inner.bus.publish("agents", Some(agent.as_str()));
    }
}

impl Engine {
    /// Check the installed version, then look again: whatever is installed when a check ends is
    /// what the next check is for, so a newer version supersedes an older one.
    async fn auto_verify_loop(&self, agent: Agent) {
        loop {
            let Some(current) = self.installed_version(agent).await else { return };
            if self.checked_for(agent, &current).await {
                return;
            }
            if self.auto_state(|s| s.tried.get(&agent) == Some(&attempt(&current))).unwrap_or(true) {
                return;
            }
            // One check per tool at a time, the owner's button and setup's included.
            let slot = self.claim_verify(agent);
            // The owner's check may have ended between the look above and taking the slot: its
            // result, a failure too, stands (#42 review VSAFE-F02).
            if slot.is_some() && self.checked_for(agent, &current).await {
                return;
            }
            let Some(slot) = slot else {
                let woken = self.inner.verify_changed.notified();
                tokio::pin!(woken);
                woken.as_mut().enable();
                tokio::select! { () = woken => {}, () = self.inner.clock.sleep(LOOK_EVERY) => {} }
                continue;
            };
            self.auto_state(|s| {
                s.tried.insert(agent, attempt(&current));
                s.errors.remove(&agent);
            });
            self.inner.bus.publish("agents", Some(agent.as_str()));
            let outcome = self.verify_slotted(agent, Starter::Hangar, slot).await;
            match outcome {
                Ok(v) if v.passed => {}
                Ok(v) => {
                    let why = v.checks.iter().find(|c| c.status == CheckStatus::Fail).map(|c| c.detail.clone()).unwrap_or_default();
                    self.tell_failure(agent, &v.version, &why);
                }
                Err(e) => {
                    tracing::warn!("verifying {agent} by itself failed: {e}");
                    let why = e.to_string();
                    self.auto_state(|s| s.errors.insert(agent, (attempt(&current), why.clone())));
                    self.tell_failure(agent, &current, &why);
                }
            }
            self.inner.verify_changed.notify_waiters();
            self.inner.bus.publish("agents", Some(agent.as_str()));
            self.refresh_health_in_background();
        }
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Whether the stored check is for `current` at the current probe, passed or failed: that
    /// version is not checked again by Hangar (a failure stands until the owner presses Re-check).
    async fn checked_for(&self, agent: Agent, current: &str) -> bool {
        // A pass without the hard-link line is not settled: it is checked again.
        self.agent_verification(agent).await.is_some_and(|v| v.version == current && v.probe >= PROBE && (v.trusted() || !v.passed))
    }

    /// One alert per tool version that fails (the Inbox row is the lasting one).
    fn tell_failure(&self, agent: Agent, version: &str, why: &str) {
        let first = self.auto_state(|s| s.told.insert(agent, version.to_string()).as_deref() != Some(version)).unwrap_or(false);
        if first {
            self.alert(
                Alert::new(AlertKind::System, Rules::critical()).at("agents"),
                &format!("{} {version} did not pass its safety check", agent.name()),
                &hangar_core::needs::one_line(why, 200),
            );
        }
    }

    /// Notice a changed version of every tool in use, cheaply (the tool's `--version`, cached by
    /// the binary's modified time), and start the one check each needs. Called at start and
    /// by the scheduler's timer.
    pub async fn notice_versions(&self) {
        for agent in Agent::ALL.iter().copied() {
            if self.agent_in_use(agent) {
                // Starts the check itself when the version has not passed.
                let _ = self.verify_gate(agent).await;
            }
        }
    }

    /// [`Engine::notice_versions`] off the scheduler's tick, one look at a time: a tool whose
    /// `--version` hangs (20 s each) must not hold every schedule and poll behind it (#42 review
    /// VSAFE-F03).
    pub fn notice_versions_in_background(&self) {
        if !self.auto_state(|s| !std::mem::replace(&mut s.noticing, true)).unwrap_or(false) {
            return;
        }
        let engine = self.clone();
        tokio::spawn(async move {
            engine.notice_versions().await;
            engine.auto_state(|s| s.noticing = false);
        });
    }

    /// Hold a run while the check its tool needs is pending or running. Returns when the run may
    /// go on to take a slot (and be judged by the preflight), or must be blocked or cancelled.
    pub(crate) async fn hold_for_verification(&self, run: &Run, cancel: &CancellationToken) -> Held {
        let Some(agent) = run.agent else { return Held::Go };
        let (started, mut waiting) = (self.inner.clock.mono(), false);
        let held = loop {
            let woken = self.inner.verify_changed.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            match self.verify_gate(agent).await {
                Gate::Clear => break Held::Go,
                Gate::Stop(why) => break Held::Blocked { why: format!("{} could not be checked: {why}", agent.name()), row: true },
                Gate::Wait => {
                    if !waiting {
                        waiting = true;
                        self.auto_state(|s| s.waiting.insert(run.id.clone(), (agent, started)));
                        self.inner.bus.publish("run", Some(&run.id));
                        self.audit("hangar", "run.waiting_verify", format!("run:{}", run.id), json!({ "agent": agent })).await;
                        self.friction_run_waiting(run, "verify");
                    }
                    let left = self.inner.verify_wait.saturating_sub(self.inner.clock.mono().since(started));
                    if left.is_zero() {
                        break Held::Blocked {
                            why: format!(
                                "Waited {} minutes for Verify safety on {}, which had not finished: the run did not start.",
                                self.inner.verify_wait.as_secs() / 60,
                                agent.name()
                            ),
                            row: false,
                        };
                    }
                    tokio::select! {
                        () = woken => {}
                        () = cancel.cancelled() => break Held::Cancelled,
                        () = self.inner.clock.sleep(left.min(LOOK_EVERY)) => {}
                    }
                }
            }
        };
        if waiting {
            self.auto_state(|s| s.waiting.remove(&run.id));
            let held_for = chrono::Duration::from_std(self.inner.clock.mono().since(started)).unwrap_or_default();
            // Only a real release counts, and apart from the holds only the owner can clear.
            if matches!(held, Held::Go) {
                self.friction_hold_released(run, held_for, Some("verify"));
            }
            self.audit(
                "hangar",
                "run.released_verify",
                format!("run:{}", run.id),
                json!({ "agent": agent, "waited_ms": self.inner.clock.mono().since(started).as_millis() as u64, "at": self.now() }),
            )
            .await;
            self.inner.bus.publish("run", Some(&run.id));
        }
        held
    }

    /// Whether a run blocked for `agent` is covered by the tool's one Inbox row: the row exists
    /// (the tool is in use, `needs`), Hangar verifies it by itself and the installed version has
    /// a failed record or a check that could not run, that no pass has replaced.
    pub(crate) async fn failure_row_covers(&self, agent: Agent) -> bool {
        if !self.registry().settings.auto_verify(agent) || !self.agent_in_use(agent) {
            return false;
        }
        let Some(current) = self.installed_version(agent).await else { return false };
        let stored = self.agent_verification(agent).await;
        let passed = stored.as_ref().is_some_and(|v| verified_for(v, &current));
        (self.auto_error(agent, &current).is_some() && !passed)
            || stored.is_some_and(|v| v.version == current && v.probe >= PROBE && !v.trusted())
    }
}
