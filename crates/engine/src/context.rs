//! What one run works from (#64), and the type that makes the live registry unreachable from a run's code.
//!
//! A run executes from the definitions as they were when it started (and a shadow run from a private
//! snapshot no other code ever sees). That held only as long as every function that has a run
//! remembered to ask for the run's own registry instead of the live one, which a test checked by reading
//! the source text. It is now a property of the types:
//!
//! - The engine is `Engine<S>`, and `S` is what the handle is scoped to. `Engine` alone is `Engine<Live>`:
//!   its scope holds the live registry (a private field of `engine.rs`), and only it has `reload`, the
//!   scheduler, `start_run` and the other operations on the owner's home as it is now.
//! - `Engine<RunContext>` is made for one run by `Engine::scope_of`. It shares everything else the engine
//!   owns (the store, the bus, the executors) but its scope is a [`RunContext`]: the run's registry
//!   snapshot, its resolved executor and its kind. It does not hold the live registry, so there is no
//!   field, method or closure through which a run's code could reach it. `registry()` is the same call
//!   on both, and on a run's handle it can only ever return the run's snapshot.
//! - The run lifecycle (`execute_run`, `invoke`, `ingest`, `finish`, the tripwire checks, the settle and
//!   report steps) is written on `Engine<RunContext>`, so the compiler refuses to let it call anything that
//!   is only on the live engine.
//!
//! ```compile_fail
//! // A run's scope cannot reload the live definitions: this does not compile.
//! fn reloads(run_engine: &hangar_engine::Engine<hangar_engine::RunContext>) {
//!     run_engine.reload();
//! }
//! ```
//!
//! ```compile_fail
//! // Nor start another run, or reach the scheduler, or anything else that lives on the live engine.
//! async fn starts(run_engine: &hangar_engine::Engine<hangar_engine::RunContext>) {
//!     let _ = run_engine.start_run("job", hangar_engine::runner::StartRun::manual(Default::default())).await;
//! }
//! ```
//!
//! The same code against the live engine compiles, so the two failures above are about the scope and
//! nothing else:
//!
//! ```
//! async fn starts(live: &hangar_engine::Engine) {
//!     live.reload();
//!     let _ = live.start_run("job", hangar_engine::runner::StartRun::manual(Default::default())).await;
//! }
//! ```
//!
//! Where work that began in a run needs the live engine, there are two named doors, and each use is listed
//! at its definition: [`OwnerFiles`] (the autopilot gate switching a draft's autopilot back in the owner's file)
//! and [`LiveWork`] (a detached task on the live engine, which returns nothing to the run: the check of the AI tool
//! a run waited for, the twin of a run in a model trial, the timer of an automatic send, the analysis an outcome calls
//! for). A re-run, which starts a new real run of a saved automation, is on the live engine and is never called from a
//! run.

use std::sync::Arc;

use hangar_core::model::{Run, RunKind};
use hangar_core::registry::Registry;
use hangar_core::spec::automation::ExecutorSpec;

use crate::engine::{Currency, Inner, LiveWork, OwnerFiles, OwnerPolicy};
use crate::runner::run_with;

/// The engine as a run's code sees it (#64): everything the engine owns, and no live registry.
pub(crate) type RunEngine = crate::Engine<RunContext>;

/// The executor a run resolved to, and whether it is not the automation's own.
#[derive(Debug, Clone)]
struct Resolved {
    exec: ExecutorSpec,
    /// The run asked for another tool or model than the automation declares.
    overridden: bool,
}

/// What one run executes from: the registry snapshot taken as its scope was made, the executor
/// resolved from it (the automation's own, or "Run with" another tool or model) and the run's kind.
/// Both the call to the tool and the print an autopilot's record is judged by (#44) are derived from
/// this one value, so the print can never describe anything but what the run executed.
#[derive(Clone)]
pub struct RunContext {
    run_id: String,
    kind: RunKind,
    reg: Arc<Registry>,
    /// Whether a registry is still the one the engine has loaded: a yes or a no, never the registry.
    current: Currency,
    /// The one door to the owner's definition files (see [`OwnerFiles`]).
    owner_files: OwnerFiles,
    /// The one door to follow-up work on the live engine (see [`LiveWork`]).
    live_work: LiveWork,
    /// The owner's current permissions (see [`OwnerPolicy`]).
    owner_policy: OwnerPolicy,
    /// `None` when the automation is not in the snapshot (deleted while the run waited).
    resolved: Option<Resolved>,
}

impl RunContext {
    pub(crate) fn new(
        reg: Arc<Registry>,
        run: &Run,
        current: Currency,
        owner_files: OwnerFiles,
        live_work: LiveWork,
        owner_policy: OwnerPolicy,
    ) -> Self {
        let resolved = reg.resolve(&run.automation_id).map(|r| {
            let declared = reg.settings.complete(&r.executor);
            let exec = reg.settings.complete(&run_with(&r.executor, run.agent, run.model.clone()));
            let overridden = exec.agent() != declared.agent() || exec.model() != declared.model();
            Resolved { exec, overridden }
        });
        Self { run_id: run.id.clone(), kind: run.kind, reg, current, owner_files, live_work, owner_policy, resolved }
    }

    /// The run this is for.
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// The run's kind, as it was created.
    pub fn kind(&self) -> RunKind {
        self.kind
    }

    /// The registry the run executes from.
    pub(crate) fn reg(&self) -> &Arc<Registry> {
        &self.reg
    }

    /// The executor the run resolved to, or why it has none.
    pub(crate) fn executor(&self) -> Result<&ExecutorSpec, crate::executor::ExecError> {
        self.resolved.as_ref().map(|r| &r.exec).ok_or_else(|| crate::executor::ExecError::Failed("the automation no longer exists".into()))
    }

    /// The run asked for another tool or model than the automation declares.
    pub(crate) fn overridden(&self) -> bool {
        self.resolved.as_ref().is_some_and(|r| r.overridden)
    }
}

impl std::fmt::Debug for RunContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunContext")
            .field("run_id", &self.run_id)
            .field("kind", &self.kind)
            .field("resolved", &self.resolved)
            .finish_non_exhaustive()
    }
}

impl crate::Scope for RunContext {
    fn registry(&self) -> Arc<Registry> {
        Arc::clone(&self.reg)
    }

    fn is_current(&self, reg: &Arc<Registry>) -> bool {
        (self.current)(reg)
    }

    fn owner_files(&self) -> OwnerFiles {
        self.owner_files.clone()
    }

    fn live_work(&self, _: &Arc<Inner>) -> LiveWork {
        self.live_work.clone()
    }

    fn owner_policy(&self) -> OwnerPolicy {
        self.owner_policy.clone()
    }
}
