//! The engine handle and how it is built.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use hangar_core::layout::Layout;
use hangar_core::model::{AuditEntry, HealthReport};
use hangar_core::registry::Registry;
use hangar_store::Store;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::bus::Bus;
use crate::executor::Executors;
use crate::notify::{Notifier, RecordingNotifier};

/// What a shadow run (#48) executes from, kept in memory for the run's length.
#[derive(Debug, Clone)]
pub(crate) struct ShadowRun {
    pub reg: Arc<Registry>,
    pub inputs: serde_json::Map<String, serde_json::Value>,
}

/// The engine. Cheap to clone; every clone shares the same state.
///
/// `S` is what the handle is scoped to (#64). `Engine` alone is [`Live`]: it holds the live
/// registry and is what the server, the scheduler and the CLI use. A run's own code uses
/// `Engine<RunContext>`, a handle made for one run by `Engine::scope_of`: it shares everything
/// the engine owns except the live registry, which it does not hold, so no code written against
/// it can read the definitions as they are now instead of as the run started with them. That is
/// checked by the compiler, not by a scan of the source (`crate::context`).
#[derive(Clone, Debug)]
pub struct Engine<S = Live> {
    pub(crate) inner: Arc<Inner>,
    pub(crate) scope: S,
}

/// The scope of the engine every caller outside a run has: it holds the live registry. The field
/// is private to this module, so `Engine::registry` is the only way to it.
#[derive(Clone, Debug)]
pub struct Live {
    registry: Arc<RwLock<Arc<Registry>>>,
}

/// Whether a registry is still the loaded one: a yes or a no, never the registry (see [`Scope`]).
pub(crate) type Currency = Arc<dyn Fn(&Arc<Registry>) -> bool + Send + Sync>;

/// What a scope of the engine gives: the definitions its code works from, and whether they are still
/// the loaded ones (#64). `Live` gives the registry as it is loaded now. A run's scope gives the
/// snapshot the run started with, and can only say yes or no to "is this still the loaded one", through
/// a predicate made when it was created: it never holds the live registry, so nothing written against it
/// can read the definitions as they are now.
pub trait Scope: Clone + Send + Sync + 'static {
    /// The definitions this scope's code works from.
    fn registry(&self) -> Arc<Registry>;
    /// Whether `reg` is the registry the engine has loaded now.
    fn is_current(&self, reg: &Arc<Registry>) -> bool;
    /// The one way a scope edits the owner's definition files (see [`OwnerFiles`]).
    fn owner_files(&self) -> OwnerFiles;
    /// The one way a scope hands follow-up work to the live engine (see [`LiveWork`]).
    fn live_work(&self, inner: &Arc<Inner>) -> LiveWork;
    /// The owner's current permissions, whatever the scope (see [`OwnerPolicy`]).
    fn owner_policy(&self) -> OwnerPolicy;
}

/// What may leave, and how, as the owner has it now (#64). A run *executes* from the snapshot taken when
/// it starts executing (prompt, skills, knowledge, executor, confinement, grants). But every decision about
/// what may leave or how it is sent is the owner's current definitions, read at the moment of the decision:
/// a draft's policy, an action's contract, recipients and target, the action's kind and connector at send
/// time, whether a chat may be offered it, the shadow threshold. An action set to approve or never, a contract
/// tightened, or an action or connector removed while a run was going must hold for that run's drafts too.
///
/// This is the one way run-scoped code reads them. A run's scope holds no live registry, so it cannot
/// read them from its snapshot, and the helpers that decide (`contract_violations`, `unexpected_recipients`,
/// `unexpected_target`, `autopilot_gate`) take a [`CurrentPolicy`], which only this handle makes: handing
/// them the snapshot does not compile. `CurrentPolicy` shows policies, actions, contracts, connectors and the
/// automation's own spec for permissions, autopilot and shadow, and nothing a run is executed from.
#[derive(Clone, Debug)]
pub struct OwnerPolicy {
    live: Live,
}

impl OwnerPolicy {
    /// The owner's definitions as they are at this call.
    pub(crate) fn now(&self) -> CurrentPolicy {
        CurrentPolicy { reg: self.live.registry() }
    }
}

/// The owner's permissions at one moment (see [`OwnerPolicy`]): read at the decision, never kept.
#[derive(Debug)]
pub struct CurrentPolicy {
    reg: Arc<Registry>,
}

impl CurrentPolicy {
    /// A policy over a registry loaded for a test.
    #[cfg(test)]
    pub(crate) fn of(reg: Registry) -> Self {
        Self { reg: Arc::new(reg) }
    }

    /// An action as defined now, with its contract and kind.
    pub(crate) fn action(&self, name: &str) -> Option<&hangar_core::spec::ActionSpec> {
        self.reg.actions.get(name)
    }

    /// Whether the action is still defined.
    pub(crate) fn has_action(&self, name: &str) -> bool {
        self.reg.actions.contains_key(name)
    }

    /// A connector as defined now.
    pub(crate) fn connector(&self, name: &str) -> Option<&hangar_core::spec::ConnectorSpec> {
        self.reg.connectors.get(name)
    }

    /// An automation's own spec as it is now: its permissions, autopilots and shadow mode.
    pub(crate) fn automation_spec(&self, id: &str) -> Option<&hangar_core::spec::AutomationSpec> {
        self.reg.automations.get(id).map(|a| &a.spec)
    }

    /// What the Inbox shows of a draft besides the draft itself (#62), from the definitions as they are now: the
    /// one place a draft's view and its `seen` read the action, its contract and its connector, so both follow
    /// the owner's current definitions (#64), whatever scope asks.
    pub(crate) fn draft_view(&self, d: &hangar_core::model::Draft, flagged: bool) -> hangar_core::seen::DraftShown {
        hangar_core::seen::DraftShown::of(&self.reg, d, flagged)
    }

    /// The action's policy for this automation as it is now; none when the automation no longer exists.
    pub(crate) fn policy_now_of(&self, automation: &str, action: &str) -> Option<hangar_core::enums::Policy> {
        self.automation_spec(automation).map(|s| s.permissions.policy_for(action))
    }

    /// An automation's per-action permissions as they are now (none when it no longer exists).
    pub(crate) fn permissions_of(&self, id: &str) -> hangar_core::spec::automation::PermissionsSpec {
        self.automation_spec(id).map(|s| s.permissions.clone()).unwrap_or_default()
    }
}

/// Work a run hands to the live engine to do on its own, after the run (#64). A run's end can start
/// things that are not the run's: a check of the AI tool it waited for, the twin of a run in a model
/// trial, the timer of an automatic send's undo window, the analysis its drafts' outcome calls for. They run
/// on the live engine, with the definitions as they are by then, because they belong to the owner's
/// whole home and not to the run. The run gets nothing back from them: `spawn` returns nothing, so
/// this is a way to start live work, never to read live state. Every use is named here:
///
/// - `ensure_auto_verify`: the check of an AI tool a run is waiting for (`autoverify.rs`);
/// - `send_after_undo_window`: the timer of an automatic send (`drafts.rs`);
/// - `after_real_run`: the twin of a finished run in a model trial (`modeltrial.rs`);
/// - `record_decision`: the analysis an outcome calls for (`analyse.rs`).
#[derive(Clone, Debug)]
pub struct LiveWork {
    live: Live,
    inner: Arc<Inner>,
}

impl LiveWork {
    /// Run `work` on a task of the live engine.
    pub(crate) fn spawn<F, Fut>(&self, work: F)
    where
        F: FnOnce(Engine) -> Fut,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let engine = Engine { inner: Arc::clone(&self.inner), scope: self.live.clone() };
        tokio::spawn(work(engine));
    }
}

/// The owner's definition files, as a run reaches them (#64). A run reads the definitions it started
/// with, but some of what it finds must be written into the owner's files as they are now: an
/// autopilot whose contract no longer holds is switched back to `approve` in the file on disk, and the
/// loaded definitions are reloaded. That is a change to the live definitions, so it is the one door a
/// run's scope has to them, and it opens on exactly one operation, never on a registry. Every use of it
/// is named here:
///
/// - `revert_autopilot`: the autopilot gate (`autopilot_gate`) switching a draft's autopilot back.
#[derive(Clone, Debug)]
pub struct OwnerFiles {
    live: Live,
}

impl OwnerFiles {
    /// Switch an autopilot back to `approve` in the owner's file (`Engine::revert_autopilot`).
    pub(crate) async fn revert_autopilot(
        &self,
        inner: &Arc<Inner>,
        automation_id: &str,
        action: &str,
        how: &'static str,
        draft_id: &str,
        why: &str,
    ) {
        let engine = Engine { inner: Arc::clone(inner), scope: self.live.clone() };
        engine.revert_autopilot(automation_id, action, how, draft_id, why).await;
    }
}

impl Scope for Live {
    fn registry(&self) -> Arc<Registry> {
        self.registry.read().map(|r| Arc::clone(&r)).unwrap_or_else(|p| Arc::clone(&p.into_inner()))
    }

    fn is_current(&self, reg: &Arc<Registry>) -> bool {
        self.registry.read().map(|r| Arc::ptr_eq(&r, reg)).unwrap_or(false)
    }

    fn owner_files(&self) -> OwnerFiles {
        OwnerFiles { live: self.clone() }
    }

    fn live_work(&self, inner: &Arc<Inner>) -> LiveWork {
        LiveWork { live: self.clone(), inner: Arc::clone(inner) }
    }

    fn owner_policy(&self) -> OwnerPolicy {
        OwnerPolicy { live: self.clone() }
    }
}

impl Live {
    /// A predicate for a run's scope: whether a registry is still the loaded one.
    pub(crate) fn currency(&self) -> Currency {
        let me = self.clone();
        Arc::new(move |reg| me.is_current(reg))
    }
}

#[derive(Debug)]
#[doc(hidden)]
pub struct Inner {
    pub(crate) layout: Layout,
    pub(crate) store: Store,
    /// What the engine reads for "now" and for every timer (#66).
    pub(crate) clock: crate::Clock,
    pub(crate) bus: Bus,
    pub(crate) executors: Executors,
    /// The wikis Hangar can keep pages in (#90).
    pub(crate) page_providers: crate::pages::PageProviders,
    pub(crate) notifier: Arc<dyn Notifier>,
    /// What sends alerts to channels (#26): `curl`, or a recorder in tests.
    pub(crate) alert_sender: Arc<dyn crate::alerts::AlertSender>,
    /// Retries without waiting (an injected sender on the system clock, in tests).
    pub(crate) fast_alerts: bool,
    /// The Telegram and Slack connections that let a draft be decided in a chat (#43).
    pub(crate) chat: crate::chat::ChatKit,
    pub(crate) chat_state: crate::remote::ChatState,
    /// Held while a delivery is counted against the hour's cap and recorded.
    pub(crate) alert_gate: tokio::sync::Mutex<()>,
    /// Woken when a call settles in the spend ledger: calls waiting for budget that calls going hold try again.
    pub(crate) budget_freed: tokio::sync::Notify,
    /// Who this engine is in the one notification record (#68): the `holder` of every row it claims, new at each start.
    pub(crate) holder: String,
    /// Drafts from Describe it (#32), kept for Save.
    pub(crate) described: Mutex<Vec<crate::compose::KeptDraft>>,
    /// Bundles read for an import and shown to the owner, kept 30 minutes and used once (#89).
    pub(crate) imports: Mutex<Vec<crate::import::KeptImport>>,
    /// Held for the length of one shadow run of a draft made from an example (#48), by the task
    /// that owns the run, until the run has ended.
    pub(crate) trial_gate: Arc<tokio::sync::Mutex<()>>,
    /// First-run setup (#47): whether it is going, and what its tries showed (memory only).
    pub(crate) setup: Mutex<crate::setup::SetupMem>,
    /// Shadow runs (#48), by run id: the private registry snapshot the run executes from (the live
    /// registry plus its unsaved draft, which nothing else ever sees) and the example it was given,
    /// which is never written to the run's row.
    pub(crate) shadow: Mutex<HashMap<String, ShadowRun>>,
    /// A pass of daily summaries (#31) is going: `tick` starts at most one.
    pub(crate) digesting: std::sync::atomic::AtomicBool,
    /// Some row may be snoozed (#50): set when one is, and at start when one is stored. While it is
    /// off, an alert never needs to look.
    pub(crate) snoozing: std::sync::atomic::AtomicBool,
    /// Set once Hangar is stopping (`stop_all_runs`): no run starts after it.
    pub(crate) stopping: std::sync::atomic::AtomicBool,
    /// Background tasks a run's end starts that a foreground command must not outlive (#88 T06-F005, T02-F005): the
    /// delivery of an alert, the check of where a reply goes. Counted from before the task is spawned until it ends.
    pub(crate) background: std::sync::atomic::AtomicUsize,
    /// Notified each time `background` reaches zero.
    pub(crate) background_idle: tokio::sync::Notify,
    /// Cancellation for runs that are queued or executing.
    pub(crate) active: Mutex<HashMap<String, CancellationToken>>,
    /// Runs being queued right now: saved, or about to be, but not yet in `active`. The sweep for runs whose process is
    /// gone does not look while any is (a run of this process is not an orphan).
    pub(crate) starting: std::sync::atomic::AtomicUsize,
    /// Drafts this process is carrying out (claimed, or about to be): the sweep for runs whose process is gone leaves them
    /// alone, however old their run is. A count, since a send and its window's timer may both hold one.
    pub(crate) delivering: Mutex<HashMap<String, usize>>,
    /// One write to a page at a time (#90), by provider and page.
    pub(crate) page_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Page checks this process runs (#90), by draft: a draft that reads "checking" in the store but is not in here lost
    /// its check (a dropped task, a store error), and may be checked again.
    pub(crate) page_checks: Mutex<HashSet<String>>,
    /// Eval sets this process runs, from before the set is saved until its task ends: a running set not in here belongs to
    /// a process that is gone.
    pub(crate) evaluating: Mutex<HashSet<String>>,
    /// Bounds how many runs execute at once.
    pub(crate) slots: Arc<Semaphore>,
    /// The slots (`live/slot-<n>`) no running run holds, and how many there are.
    pub(crate) free_slots: Arc<Mutex<std::collections::BTreeSet<usize>>>,
    pub(crate) slot_count: usize,
    /// The latest health report per subject (`app`, `automation:<id>`).
    pub(crate) health: RwLock<BTreeMap<String, HealthReport>>,
    /// Event sources being polled right now (never two polls of one source at once).
    pub(crate) polling: Mutex<HashSet<String>>,
    /// Polls in a row, per event automation, whose run could not be created for a storage or file error (cleared by
    /// the next event that starts): the owner is told when it lasts (#88 review, triggers-defs-5).
    pub(crate) start_failures: Mutex<HashMap<String, u32>>,
    /// Runs whose transcript lost a line (a full disk): held like unverifiable ones (#40 X1-F02).
    pub(crate) transcript_lost: Mutex<HashSet<String>>,
    /// Runs whose leftover processes were already stopped before the git settle: the settle of the workspace that
    /// follows does not sweep a second time (the sweep is slow), and a late retry of it does.
    pub(crate) swept: Mutex<HashSet<String>>,
    /// One look at the git folders of a run's grants at a time: a copy is never taken while another run's record of
    /// what it must put back is being written, so two runs never copy each other's state (#88 review, wiring8-1).
    pub(crate) git_gate: tokio::sync::Mutex<()>,
    /// What the periodic pass last said for a run whose record could not be cleared: it is not said again until it changes,
    /// so a repository that cannot be put back is not a new item every pass.
    pub(crate) git_pending_said: Mutex<HashMap<String, String>>,
    /// Whether this engine writes missing descriptions in the background.
    pub(crate) auto_describe: bool,
    pub(crate) describe_running: std::sync::atomic::AtomicBool,
    pub(crate) describe_again: std::sync::atomic::AtomicBool,
    /// The definition whose description is being written now (its key).
    pub(crate) describing: Mutex<Option<String>>,
    /// Whether this engine asks for proposed changes in the background (#4).
    pub(crate) analyse: bool,
    /// The automations being analysed now: one proposal in flight per automation.
    pub(crate) analysing: Mutex<std::collections::BTreeSet<String>>,
    /// Whether `evals: on_change` automations run their evals after a change (#3).
    pub(crate) evals_on_change: bool,
    /// Whether runs wait when the disk is nearly full (#19).
    pub(crate) watch_disk: bool,
    /// When the scheduler last looked for stalled cases.
    pub(crate) stale_checked: Mutex<Option<crate::Mono>>,
    /// The last problem with `state/away.json` that was said, so one that stays is said once (#71).
    pub(crate) away_warned: Mutex<Option<String>>,
    /// When the owner was last told Hangar could not save its records (#18).
    pub(crate) records_alarm: Mutex<Option<crate::Mono>>,
    /// When the last pass over the countdowns began (the monotonic clock): a longer gap is Hangar not running (#75).
    pub(crate) countdown_pass: Mutex<Option<crate::Mono>>,
    /// Held by every edit of a definition file, from reading it to keeping
    /// or undoing the change: two edits never interleave and lose one.
    pub(crate) edits: tokio::sync::Mutex<()>,
    /// One decision at a time on a non-draft item (#62): its `seen` is compared and the decision made
    /// under this, so two decisions cannot both pass on one fingerprint.
    pub(crate) decisions: tokio::sync::Mutex<()>,
    /// Free GB on the home's disk and when it was measured (#19).
    pub(crate) disk: Mutex<Option<(crate::Mono, Option<f64>)>>,
    /// When the owner was last told the disk is low, and how low (#19).
    pub(crate) disk_alarm: Mutex<Option<(crate::Mono, hangar_core::enums::CheckStatus)>>,
    /// Whether the scheduler is waiting for room on the disk (#19).
    pub(crate) disk_waiting: std::sync::atomic::AtomicBool,
    /// AI tools whose safety check is running.
    pub(crate) verifying: Mutex<HashSet<hangar_core::enums::Agent>>,
    /// Verify safety by itself, and the runs waiting for it (#42).
    pub(crate) auto_verify: Mutex<crate::autoverify::AutoState>,
    /// Woken when a check ends, so waiting runs look again at once (#42).
    pub(crate) verify_changed: tokio::sync::Notify,
    /// How long a run waits for a check at most (#42).
    pub(crate) verify_wait: std::time::Duration,
    /// Stands in for the real probe (tests, #42).
    pub(crate) prober: Option<Arc<dyn crate::autoverify::Prober>>,
    /// What [`crate::agents::detect`] found, and when.
    pub(crate) detected: Mutex<HashMap<hangar_core::enums::Agent, (crate::Mono, crate::agents::AgentInfo)>>,
    /// The knowledge index (#15), `state/knowledge.db`.
    pub(crate) kindex: hangar_store::KnowledgeIndex,
    /// Packs being indexed right now (one job per pack).
    pub(crate) indexing: Mutex<HashSet<String>>,
    /// Packs whose files changed (a refresh pulled) while an index job was running: indexed again when it ends (#88 R04-F001).
    pub(crate) reindex_after: Mutex<HashSet<String>>,
    /// Knowledge packs being refreshed now (a slow pull is never started twice, #40 X1-F04).
    pub(crate) refreshing: Mutex<HashSet<String>>,
    /// Held from reading a pack's state to writing it back: a refresh, a settled reindex, a run's version note and the
    /// scheduler each change their own columns on the row as it is now, so none writes back an older view (rule 6).
    pub(crate) knowledge_state_gate: tokio::sync::Mutex<()>,
    /// Live change feeds open on this engine (the server caps them).
    pub(crate) live: std::sync::atomic::AtomicUsize,
    /// Values derived from packs (#15), `state/derived.db`.
    pub(crate) derived: hangar_store::DerivedStore,
    /// Packs being derived right now (one job per pack).
    pub(crate) deriving: Mutex<HashSet<String>>,
    /// How remote knowledge sources' hosts are resolved (#15).
    pub(crate) resolver: crate::kremote::Resolver,
    /// Where the menu bar app is looked for, and when it last asked for its numbers (#91).
    pub(crate) applications: Option<std::path::PathBuf>,
    pub(crate) app_seen: Mutex<Option<chrono::DateTime<chrono::Utc>>>,
    /// When the menu bar app's recent captures were made (a small cap per minute).
    pub(crate) app_captures: Mutex<std::collections::VecDeque<chrono::DateTime<chrono::Utc>>>,
    /// Model fixes waiting for the owner's Apply (#14 slice 16).
    pub(crate) fixes: Mutex<Vec<crate::fix::Kept>>,
    /// Problems whose fix is being asked for right now (one ask each).
    pub(crate) fix_asking: Mutex<HashSet<String>>,
    /// Proposed changes (#83) waiting for the owner's tick and Apply.
    pub(crate) changes: Mutex<Vec<crate::change::Kept>>,
    /// What a pass over the home reads for shared guidelines (#87), kept while no definition file changes.
    pub(crate) share_scan: Mutex<Option<crate::share::KeptScan>>,
    /// The last `analyse.md` problem the owner was told about (told once).
    pub(crate) rules_told: Mutex<Option<String>>,
    /// Packs' declared names, per pack generation (#15 slice 6).
    pub(crate) entity_maps: Mutex<HashMap<String, Arc<crate::kentity::NameMap>>>,
    /// This process's friction session id, its monotonic clock and the writes waiting (#41).
    pub(crate) friction_session: hangar_core::friction::Tag,
    pub(crate) friction_clock: crate::Mono,
    pub(crate) friction_pending: std::sync::atomic::AtomicUsize,
}

/// Configures an [`Engine`].
#[derive(Debug)]
pub struct EngineBuilder {
    home: PathBuf,
    store: Option<Store>,
    clock: Option<crate::Clock>,
    executors: Executors,
    page_providers: crate::pages::PageProviders,
    notifier: Option<Arc<dyn Notifier>>,
    alert_sender: Option<Arc<dyn crate::alerts::AlertSender>>,
    chat: Option<crate::chat::ChatKit>,
    auto_describe: bool,
    analyse: bool,
    evals_on_change: bool,
    watch_disk: bool,
    resolver: Option<crate::kremote::Resolver>,
    kindex: Option<hangar_store::KnowledgeIndex>,
    verify_wait: Option<std::time::Duration>,
    prober: Option<Arc<dyn crate::autoverify::Prober>>,
    applications: Option<std::path::PathBuf>,
}

impl EngineBuilder {
    /// How long a run waits for Verify safety at most (default [`crate::autoverify::MAX_WAIT`]).
    pub fn verify_wait(mut self, d: std::time::Duration) -> Self {
        self.verify_wait = Some(d);
        self
    }

    /// Judge a tool with this instead of running the real probe (tests).
    pub fn prober(mut self, p: Arc<dyn crate::autoverify::Prober>) -> Self {
        self.prober = Some(p);
        self
    }

    /// Where the macOS menu bar app is looked for (`~/Applications`): without it Hangar does not look, which is how every
    /// test and every non-Mac home stays as it was (#91).
    pub fn applications_dir(mut self, dir: Option<std::path::PathBuf>) -> Self {
        self.applications = dir;
        self
    }

    /// Resolve remote knowledge hosts with this instead of the system (tests).
    pub fn resolver(mut self, r: crate::kremote::Resolver) -> Self {
        self.resolver = Some(r);
        self
    }

    /// Use this knowledge index instead of the store's (tests that also open it).
    pub fn knowledge_index(mut self, ix: hangar_store::KnowledgeIndex) -> Self {
        self.kindex = Some(ix);
        self
    }

    /// Use this store instead of the home's `state/hangar.db`.
    pub fn store(mut self, store: Store) -> Self {
        self.store = Some(store);
        self
    }

    /// Read time from this clock instead of the system's (tests: a manual clock they advance).
    pub fn clock(mut self, clock: crate::Clock) -> Self {
        self.clock = Some(clock);
        self
    }

    pub fn executors(mut self, executors: Executors) -> Self {
        self.executors = executors;
        self
    }

    /// The wikis pages can be kept in (#90).
    pub fn page_providers(mut self, providers: crate::pages::PageProviders) -> Self {
        self.page_providers = providers;
        self
    }

    pub fn notifier(mut self, notifier: Arc<dyn Notifier>) -> Self {
        self.notifier = Some(notifier);
        self
    }

    /// Send alerts with this instead of `curl` (tests: nothing reaches the network).
    pub fn alert_sender(mut self, s: Arc<dyn crate::alerts::AlertSender>) -> Self {
        self.alert_sender = Some(s);
        self
    }

    /// Reach Telegram and Slack with these connections instead of the real
    /// services (tests and the demo: stand-ins on loopback, never the network).
    pub fn chat_kit(mut self, kit: crate::chat::ChatKit) -> Self {
        self.chat = Some(kit);
        self
    }

    /// Write missing descriptions in the background after each reload (for
    /// `hangar serve`; off by default so tools and tests never spend on it).
    pub fn auto_describe(mut self, on: bool) -> Self {
        self.auto_describe = on;
        self
    }

    /// Ask for proposed changes from the owner's decisions in the background
    /// (for `hangar serve`; off by default so tools and tests never spend on it).
    pub fn analyse(mut self, on: bool) -> Self {
        self.analyse = on;
        self
    }

    /// Make runs wait while the home's disk is nearly full, and tell the
    /// owner when it is low (#19): for a long-lived Hangar (`serve`, the
    /// served demo, a foreground `run`); off by default so tools and tests
    /// do not depend on the machine's free space.
    pub fn watch_disk(mut self, on: bool) -> Self {
        self.watch_disk = on;
        self
    }

    /// Run `evals: on_change` automations' evals after a change (for `hangar
    /// serve`; off by default so tools and tests never spend on it).
    pub fn evals_on_change(mut self, on: bool) -> Self {
        self.evals_on_change = on;
        self
    }

    pub fn build(self) -> crate::Result<Engine> {
        let layout = Layout::new(self.home);
        let registry = Registry::load(layout.root());
        let (store, kindex, derived) = match self.store {
            Some(s) => {
                let kindex = match self.kindex {
                    Some(ix) => ix,
                    None => hangar_store::KnowledgeIndex::in_memory()?,
                };
                (s, kindex, hangar_store::DerivedStore::in_memory()?)
            }
            None => {
                // Runs keep prompts, transcripts and workspaces: private, like state/.
                let _ = hangar_store::private_dir(&layout.runs());
                // A home kept in git must not commit what is in these folders (best effort).
                let _ = hangar_core::layout::write_gitignore(layout.root());
                (
                    Store::open(&layout.db())?,
                    hangar_store::KnowledgeIndex::open(&crate::kindex::index_path(layout.root()))?,
                    hangar_store::DerivedStore::open(&layout.root().join(hangar_core::layout::STATE_DIR).join("derived.db"))?,
                )
            }
        };
        let notifier: Arc<dyn Notifier> = match self.notifier {
            Some(n) => n,
            None if registry.settings.notifications => crate::notify::platform_notifier(&self.clock.clone().unwrap_or_default()),
            None => Arc::new(RecordingNotifier::default()),
        };
        let slot_count = registry.settings.max_concurrent_runs.max(1);
        let slots = Arc::new(Semaphore::new(slot_count));
        let free_slots = Arc::new(Mutex::new((0..slot_count).collect()));
        let resolver = self.resolver.unwrap_or_else(crate::kremote::system_resolver);
        // A test's sender on the system clock retries without waiting; on a manual clock the
        // waits are real ones that the test advances.
        let clock = self.clock.clone().unwrap_or_default();
        let fast_alerts = self.alert_sender.is_some() && !clock.is_manual();
        let curl = || crate::alerts::CurlSender {
            scratch: layout.root().join(hangar_core::layout::STATE_DIR).join("scratch").join("alerts"),
            resolve: resolver.clone(),
            curl: PathBuf::from("curl"),
        };
        let alert_sender: Arc<dyn crate::alerts::AlertSender> = match self.alert_sender {
            Some(s) => s,
            None => Arc::new(curl()),
        };
        let chat = self.chat.unwrap_or_else(|| crate::chat::ChatKit::real(curl(), resolver.clone()));
        // The store stamps the times it sets itself from the same clock.
        let store = store.with_clock({
            let clock = clock.clone();
            move || clock.now()
        });
        let engine = Engine {
            scope: Live { registry: Arc::new(RwLock::new(Arc::new(registry))) },
            inner: Arc::new(Inner {
                layout,
                store,
                clock: clock.clone(),
                bus: Bus::default(),
                executors: self.executors,
                page_providers: self.page_providers,
                notifier,
                alert_sender,
                fast_alerts,
                chat,
                chat_state: Default::default(),
                alert_gate: tokio::sync::Mutex::new(()),
                budget_freed: tokio::sync::Notify::new(),
                holder: hangar_core::model::new_id(),
                digesting: std::sync::atomic::AtomicBool::new(false),
                snoozing: std::sync::atomic::AtomicBool::new(false),
                stopping: std::sync::atomic::AtomicBool::new(false),
                background: std::sync::atomic::AtomicUsize::new(0),
                background_idle: tokio::sync::Notify::new(),
                described: Mutex::new(Vec::new()),
                imports: Mutex::new(Vec::new()),
                trial_gate: Arc::new(tokio::sync::Mutex::new(())),
                setup: Mutex::new(Default::default()),
                shadow: Mutex::new(HashMap::new()),
                active: Mutex::new(HashMap::new()),
                starting: std::sync::atomic::AtomicUsize::new(0),
                delivering: Mutex::new(HashMap::new()),
                page_locks: Mutex::new(HashMap::new()),
                page_checks: Mutex::new(HashSet::new()),
                evaluating: Mutex::new(HashSet::new()),
                slots,
                free_slots,
                slot_count,
                health: RwLock::new(BTreeMap::new()),
                polling: Mutex::new(HashSet::new()),
                start_failures: Mutex::new(HashMap::new()),
                transcript_lost: Mutex::new(HashSet::new()),
                swept: Mutex::new(HashSet::new()),
                git_gate: tokio::sync::Mutex::new(()),
                git_pending_said: Mutex::new(HashMap::new()),
                auto_describe: self.auto_describe,
                describe_running: std::sync::atomic::AtomicBool::new(false),
                describe_again: std::sync::atomic::AtomicBool::new(false),
                describing: Mutex::new(None),
                analyse: self.analyse,
                analysing: Mutex::new(Default::default()),
                evals_on_change: self.evals_on_change,
                watch_disk: self.watch_disk,
                stale_checked: Mutex::new(None),
                away_warned: Mutex::new(None),
                records_alarm: Mutex::new(None),
                countdown_pass: Mutex::new(None),
                edits: tokio::sync::Mutex::new(()),
                decisions: tokio::sync::Mutex::new(()),
                disk: Mutex::new(None),
                disk_alarm: Mutex::new(None),
                disk_waiting: std::sync::atomic::AtomicBool::new(false),
                verifying: Mutex::new(HashSet::new()),
                auto_verify: Mutex::new(Default::default()),
                verify_changed: tokio::sync::Notify::new(),
                verify_wait: self.verify_wait.unwrap_or(crate::autoverify::MAX_WAIT),
                prober: self.prober,
                detected: Mutex::new(HashMap::new()),
                kindex,
                indexing: Mutex::new(HashSet::new()),
                reindex_after: Mutex::new(HashSet::new()),
                refreshing: Mutex::new(HashSet::new()),
                knowledge_state_gate: tokio::sync::Mutex::new(()),
                live: std::sync::atomic::AtomicUsize::new(0),
                derived,
                deriving: Mutex::new(HashSet::new()),
                resolver,
                applications: self.applications,
                app_seen: Mutex::new(None),
                app_captures: Mutex::new(std::collections::VecDeque::new()),
                fixes: Mutex::new(Vec::new()),
                fix_asking: Mutex::new(HashSet::new()),
                changes: Mutex::new(Vec::new()),
                share_scan: Mutex::new(None),
                rules_told: Mutex::new(None),
                entity_maps: Mutex::new(HashMap::new()),
                friction_session: hangar_core::friction::Tag::fresh("engine"),
                friction_clock: clock.mono(),
                friction_pending: std::sync::atomic::AtomicUsize::new(0),
            }),
        };
        Ok(engine)
    }
}

impl Engine {
    pub fn builder(home: impl Into<PathBuf>) -> EngineBuilder {
        EngineBuilder {
            home: home.into(),
            store: None,
            clock: None,
            executors: Executors::default(),
            page_providers: crate::pages::PageProviders::default().with(std::sync::Arc::new(crate::notion_pages::NotionPages)),
            notifier: None,
            alert_sender: None,
            chat: None,
            auto_describe: false,
            analyse: false,
            evals_on_change: false,
            watch_disk: false,
            resolver: None,
            kindex: None,
            verify_wait: None,
            prober: None,
            applications: None,
        }
    }
}

impl<S: crate::Scope> Engine<S> {
    /// The owner's current permissions, read now (see [`OwnerPolicy`]): what every decision about what may
    /// leave reads, from a run's scope as from the live engine.
    pub(crate) fn policy_now(&self) -> CurrentPolicy {
        self.scope.owner_policy().now()
    }

    /// The definitions this handle works from (#64): as last loaded for the live engine; for a run's
    /// handle, the snapshot the run started with, never the live ones.
    pub fn registry(&self) -> Arc<Registry> {
        self.scope.registry()
    }
}

#[cfg(test)]
impl Engine {
    /// Put `edit`'s result in place of the loaded registry, as a definition the loader would refuse cannot be
    /// loaded (a test of what a run does when its start fails for a reason only the runtime sees).
    pub(crate) fn edit_registry_for_test(&self, edit: impl FnOnce(&mut Registry)) {
        let mut reg = (*self.registry()).clone();
        edit(&mut reg);
        if let Ok(mut r) = self.scope.registry.write() {
            *r = Arc::new(reg);
        }
    }
}

impl Engine {
    /// The first half of [`Engine::reload`]: a fresh registry (so any health check still under way is stale and not
    /// cached) and an empty health cache, without the re-check `reload` starts next. Tests that look at a cold cache call
    /// it on its own.
    pub(crate) fn cold_health_cache(&self) -> Arc<Registry> {
        let fresh = Arc::new(Registry::load(self.inner.layout.root()));
        if let Ok(mut r) = self.scope.registry.write() {
            *r = Arc::clone(&fresh);
        }
        if let Ok(mut h) = self.inner.health.write() {
            h.clear();
        }
        fresh
    }

    /// Re-read every definition from disk.
    pub fn reload(&self) -> Arc<Registry> {
        let fresh = self.cold_health_cache();
        self.end_gone_episodes(&fresh);
        self.inner.bus.publish("registry", None);
        self.refresh_health_in_background();
        self.describe_in_background();
        self.evals_in_background();
        fresh
    }

    /// `evals: on_change` (#3): without holding up the caller, run the evals
    /// of automations whose runs would now see something new. Only engines
    /// built with `evals_on_change(true)`; outside a runtime it does nothing.
    pub fn evals_in_background(&self) {
        if !self.inner.evals_on_change {
            return;
        }
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let engine = self.clone();
            rt.spawn(async move { engine.evals_on_change().await });
        }
    }

    /// Recompute every health report without holding up the caller, so pages
    /// show real health instead of "unchecked". Outside a Tokio runtime (some
    /// tests) it does nothing; health is then computed on demand.
    pub fn refresh_health_in_background(&self) {
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let engine = self.clone();
            rt.spawn(async move {
                engine.health_all().await;
            });
        }
    }

    /// Reload only when a definition file changed. Returns whether it did.
    pub fn reload_if_changed(&self) -> bool {
        let current = self.registry().fingerprint;
        if hangar_core::registry::fingerprint(self.inner.layout.root()) == current {
            return false;
        }
        self.reload();
        true
    }
}

impl<S: crate::Scope> Engine<S> {
    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    pub fn bus(&self) -> &Bus {
        &self.inner.bus
    }
}

impl Engine {
    /// Claim one of at most `max` live feeds on this engine, released when
    /// the guard drops; `None` when all are taken.
    pub fn claim_live(&self, max: usize) -> Option<LiveFeed> {
        use std::sync::atomic::Ordering;
        if self.inner.live.fetch_add(1, Ordering::SeqCst) >= max {
            self.inner.live.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(LiveFeed(self.clone()))
    }
}

impl<S: crate::Scope> Engine<S> {
    /// A fresh private folder for a one-off tool call (triage, descriptions)
    /// under `state/scratch/`, never the shared system temp folder, where
    /// another process could have planted settings or symlinks.
    pub(crate) fn scratch_dir(&self, name: &str) -> std::path::PathBuf {
        let dir = self.layout().root().join("state/scratch").join(format!("{name}-{}", hangar_core::model::new_id()));
        let _ = hangar_store::private_dir(&dir);
        dir
    }

    /// `g` with what every AI-tool run gets regardless of its job: the read
    /// denials (secret paths, Hangar's state, other runs) and the environment
    /// rules (`confinement::denials`, `EnvPlan`).
    pub(crate) fn confined(&self, mut g: crate::confinement::Grants) -> crate::confinement::Grants {
        let reg = self.registry();
        g.deny_read = crate::confinement::denials(self.layout().root(), &reg.settings, &[], None);
        g.env.pass = reg.settings.pass_env.clone();
        g
    }

    pub fn layout(&self) -> &Layout {
        &self.inner.layout
    }

    /// Record an audit entry that must exist before what it records goes out: an outward send is never started
    /// without its row, so the log's promise (every decision, with the exact text) holds when the disk does not.
    pub(crate) async fn audit_first(&self, actor: &str, action: &str, subject: String, detail: serde_json::Value) -> crate::Result<()> {
        self.inner.store.audit(AuditEntry::new(actor, action, subject, detail)).await.map_err(|e| {
            tracing::warn!("could not write the audit log: {e}");
            crate::drafts::unaudited()
        })
    }

    /// Record an audit entry. Auditing never fails the operation it records (an outward send uses [`Self::audit_first`]).
    pub(crate) async fn audit(&self, actor: &str, action: &str, subject: String, detail: serde_json::Value) {
        if let Err(e) = self.inner.store.audit(AuditEntry::new(actor, action, subject, detail)).await {
            tracing::warn!("could not write the audit log: {e}");
        }
    }

    /// Record every program this process starts from now on (#21), so a
    /// restart after a crash can stop what it left running. For a
    /// long-lived Hangar: `serve` (through `recover`) and a foreground run.
    pub fn record_children(&self) {
        if let Err(e) = crate::process::record_children_in(&self.inner.layout.children()) {
            tracing::warn!("cannot record the programs Hangar starts: {e}");
        }
    }

    /// A load is the authority on which definitions exist and which do not load (#50): the episodes of a problem that is
    /// no longer there and of an automation that was deleted are over, and their snoozes with them. What a load says
    /// nothing about (a check that has not run since the cache was emptied) is left alone.
    fn end_gone_episodes(&self, reg: &Registry) {
        let fix_keys: Vec<String> = reg.problems.iter().map(hangar_core::deffix::problem_key).collect();
        let problems = hangar_core::needs::problem_keys(&fix_keys);
        // An automation is gone only when nothing of it is left: not loaded, not named by a problem (a file that
        // does not load is still its definition, half-written or mid-edit), and no folder on disk.
        let named: std::collections::HashSet<&str> =
            reg.problems.iter().filter(|p| p.kind == Some("automation")).filter_map(|p| p.id.as_deref()).collect();
        let root = self.inner.layout.root().join("automations");
        let exists = |id: &str| reg.automations.contains_key(id) || named.contains(id) || root.join(id).exists();
        let store = &self.inner.store;
        let _ = store.end_episodes_outside("problem:", &|k| problems.iter().any(|p| p == k), "");
        let _ = store.end_episodes_outside(
            "health:",
            &|k| k == "health:app" || k.strip_prefix("health:").is_some_and(exists),
            "health:unreadable-",
        );
    }

    /// The cached health report for a subject, if one was computed.
    pub fn cached_health(&self, subject: &str) -> Option<HealthReport> {
        self.inner.health.read().ok().and_then(|h| h.get(subject).cloned())
    }

    /// Write a health report into the cache. A report is the authority on whether a check fails, so it is also where an
    /// episode of failing ends (#50): a report that passes ends the need's episode, and its snooze with it, at the moment
    /// it is written (never at a read, which may not happen between a pass and the next failure).
    pub(crate) async fn cache_health(&self, report: &HealthReport) {
        if let Ok(mut h) = self.inner.health.write() {
            h.insert(report.subject.clone(), report.clone());
        }
        self.end_passed_episodes(report).await;
        self.inner.bus.publish("health", Some(&report.subject));
    }

    /// The episodes a fresh report says are over.
    async fn end_passed_episodes(&self, report: &HealthReport) {
        use hangar_core::enums::CheckStatus;
        // Only a complete report is proof that a check passes (a cold-cache one is a stand-in).
        if report.partial {
            return;
        }
        let store = &self.inner.store;
        let fails = |keep: &dyn Fn(&hangar_core::model::CheckResult) -> bool| {
            report.checks.iter().any(|c| c.status == CheckStatus::Fail && keep(c))
        };
        if report.subject == "app" {
            if !fails(&|c| c.id != "disk") {
                let _ = store.end_episode("health:app").await;
            }
            if report.checks.iter().any(|c| c.id == "disk" && c.status == CheckStatus::Pass) {
                let _ = store.end_episode("disk").await;
            }
        } else if let Some(id) = report.subject.strip_prefix("automation:")
            && !fails(&|c| c.category != "definition")
        {
            let _ = store.end_episode(&format!("health:{id}")).await;
        }
    }

    /// Compute (and cache) one automation's health.
    pub async fn automation_health(&self, id: &str) -> HealthReport {
        self.automation_health_in(&self.registry(), id).await
    }

    /// [`Engine::automation_health`] against `reg`: a run's own snapshot. Only the live registry's
    /// reports are cached.
    pub(crate) async fn automation_health_in(&self, reg: &Arc<Registry>, id: &str) -> HealthReport {
        let report = self.full_automation_health(reg, id).await;
        self.cache_if_current(reg, &report).await;
        report
    }

    /// The inputs a shadow run was really given (its row keeps only a placeholder).
    pub(crate) fn shadow_inputs(&self, run_id: &str) -> Option<serde_json::Map<String, serde_json::Value>> {
        self.inner.shadow.lock().ok().and_then(|s| s.get(run_id).map(|r| r.inputs.clone()))
    }

    /// Cache a report only while the definitions it was computed from are
    /// still the loaded ones: a check started before a reload must never
    /// overwrite what the reload's own checks found (#28).
    async fn cache_if_current(&self, reg: &Arc<Registry>, report: &HealthReport) {
        if self.scope.is_current(reg) {
            self.cache_health(report).await;
        }
    }

    /// The derived checks plus whether its AI tool can run it right now.
    async fn full_automation_health(&self, reg: &Registry, id: &str) -> HealthReport {
        let report = crate::health::automation(reg, &self.inner.store, id, self.now()).await;
        let Some(r) = reg.resolve(id) else { return report };
        let Some(agent) = r.executor.agent() else { return report };
        let mut checks = report.checks;
        let blockers = self.agent_preflight(&r, &r.executor).await;
        if blockers.is_empty() {
            let version = match self.agent_verification(agent).await {
                Some(v) => format!("{} {} · verified {}", agent.name(), v.version, v.at.format("%Y-%m-%d")),
                None => format!("{} ready", agent.name()),
            };
            checks.insert(
                0,
                hangar_core::model::CheckResult {
                    id: "agent".into(),
                    category: "agent".into(),
                    label: agent.name().into(),
                    status: hangar_core::enums::CheckStatus::Pass,
                    detail: version,
                    remedy: None,
                },
            );
        } else {
            for (i, b) in blockers.into_iter().enumerate() {
                checks.insert(i, b);
            }
        }
        HealthReport::new(report.subject, checks)
    }

    /// Compute (and cache) the app's health and every automation's.
    pub async fn health_all(&self) -> Vec<HealthReport> {
        let reg = self.registry();
        let mut reports = vec![self.app_health(&reg).await];
        let ids: Vec<String> = reg.automations.keys().cloned().collect();
        let autos = futures::future::join_all(ids.iter().map(|id| self.full_automation_health(&reg, id))).await;
        reports.extend(autos);
        for r in &reports {
            self.cache_if_current(&reg, r).await;
        }
        reports
    }

    /// App-wide checks, with the default AI tool's readiness.
    pub(crate) async fn app_health(&self, reg: &Registry) -> HealthReport {
        self.app_health_with(reg, true).await
    }

    /// The app's report; `ask_tool` false leaves out the default AI tool's row, which starts the
    /// tool to read its version (a tool that hangs there stalls the caller).
    pub(crate) async fn app_health_with(&self, reg: &Registry, ask_tool: bool) -> HealthReport {
        let report = crate::health::app(reg, self.free_disk(true).await, &self.inner.notifier.desktop_status().await).await;
        let agent = reg.settings.default_agent;
        let blockers = if ask_tool { self.agent_ready_for_runs(agent).await } else { vec![] };
        let check = match blockers.first() {
            None => hangar_core::model::CheckResult {
                id: "agent".into(),
                category: "agent".into(),
                label: format!("Default AI tool: {}", agent.name()),
                status: hangar_core::enums::CheckStatus::Pass,
                detail: "ready".into(),
                remedy: None,
            },
            Some(b) => hangar_core::model::CheckResult {
                label: format!("Default AI tool: {}", agent.name()),
                status: if b.id == "agent:installed" {
                    hangar_core::enums::CheckStatus::Fail
                } else {
                    hangar_core::enums::CheckStatus::Warn
                },
                ..b.clone()
            },
        };
        let mut checks = report.checks;
        checks.insert(0, check);
        let env: Vec<(String, String)> = hangar_core::secrets::env_vars();
        checks.extend(crate::health::proxy_credentials_check(&env, &reg.settings.pass_env));
        checks.push(crate::health::audit_chain(self.inner.store.verify_audit().await.map_err(|e| e.to_string())));
        // A row only where the menu bar app is installed (#91).
        checks.extend(crate::health::menubar_check(&self.menubar_view()));
        // Without the default AI tool's real row it is not the whole report.
        HealthReport { partial: !ask_tool, ..HealthReport::new(report.subject, checks) }
    }
}

impl Engine {
    /// Fail runs interrupted by a restart and attach an investigate item to each.
    pub async fn recover(&self) -> crate::Result<usize> {
        // First: what a Hangar that died left running is stopped (#21), and
        // what this one starts is recorded from now on.
        let children = self.inner.layout.children();
        let reaped = crate::process::reap_orphans(&children);
        if reaped.stopped > 0 {
            tracing::warn!(
                "{} program(s) the last Hangar started were still running after it stopped; they are stopped now",
                reaped.stopped
            );
        }
        if reaped.unknown > 0 {
            tracing::warn!(
                "could not check {} program(s) the last Hangar started (neither `/proc` nor `ps` answered); they were left alone",
                reaped.unknown
            );
        }
        self.record_children();
        // What one-off calls left in `state/scratch` and `state/checks`: swept
        // before anything below starts a check of its own, which would work in
        // a folder this removes (#40 Y1-F04).
        sweep_leftovers(self.inner.layout.root(), self.now());
        // An event claimed but never recorded (a stop between the two) runs on
        // the next poll instead of reading back as remembered (#40 Y3-F07).
        let unrun = self.inner.store.forget_unrecorded_events().await.unwrap_or(0);
        if unrun > 0 {
            tracing::warn!("{unrun} event(s) were claimed but not handled when Hangar stopped; the next poll sees them as new");
        }
        let restored = self.restore_sending_drafts().await;
        if restored > 0 {
            tracing::warn!("{restored} draft(s) were in their undo window when Hangar stopped; they are back in the Inbox, unsent");
        }
        self.fail_interrupted_deliveries().await;
        let checks = self.resume_delivery_checks().await + self.resume_page_checks().await;
        if checks > 0 {
            tracing::info!("checking where {checks} draft(s) go again; a stop interrupted it");
        }
        let spend = self.inner.store.settle_interrupted_spend().await.unwrap_or(0);
        if spend > 0 {
            tracing::warn!(
                "{spend} AI-tool call(s) were going when Hangar stopped; their cost is unknown and counts at what they reserved"
            );
        }
        let settled = self.settle_applying_proposals().await;
        if settled > 0 {
            tracing::warn!("{settled} proposed change(s) were being written when Hangar stopped; settled from the files");
        }
        let changes = self.settle_applying_changes().await;
        if changes > 0 {
            tracing::warn!("{changes} change(s) from Change… were being written when Hangar stopped; settled from the files");
        }
        let skips = self.settle_applying_skips().await;
        if skips > 0 {
            tracing::warn!("{skips} skip(s) were being written when Hangar stopped; settled from the files");
        }
        // Before the suggestions: a level fix finished here takes its own suggestions from `applying` to `applied`.
        let fixed = self.settle_pending_batch_fixes().await;
        if fixed > 0 {
            tracing::warn!("{fixed} fix(es) of Fix all safe were being written when Hangar stopped; settled from the files");
        }
        let tuned = self.settle_applying_suggestions().await;
        if tuned > 0 {
            tracing::warn!("{tuned} suggested setting(s) were being written when Hangar stopped; settled from the files");
        }
        let triaging = self.settle_pending_triage().await;
        if triaging > 0 {
            tracing::warn!("{triaging} item(s) were being triaged when Hangar stopped; marked failed, Triage tries again");
        }
        let tidied = self.tidy_pending_drafts().await;
        if tidied > 0 {
            tracing::info!("{tidied} older duplicate draft(s) marked superseded");
        }
        // What a stop in the middle of a try of an example left (#48): its folders and the text in
        // its row go, before `live/` is settled into `runs/`.
        let swept = self.sweep_example_runs().await;
        if swept > 0 {
            tracing::info!("cleared what {swept} shadow run(s) of an example left");
        }
        // A setup left unfinished is told to the friction log, once, at the step where it stopped (#47).
        self.setup_note_abandoned().await;
        // Workspaces a stop left in `live/` move into their runs' records.
        // Each walks its files (`settle` looks for links), so off the workers.
        let mut set_aside = Vec::new();
        for (id, path) in self.inner.layout.live_runs() {
            set_aside.extend(self.settle_stopped_live(id, path).await);
        }
        // A record of what a run must put back that no workspace in `live/` goes with (the run was settled, but its
        // restore was not finished) is applied now, before any new run of this home starts (#88 review, wiring8-1/2).
        self.settle_pending_git().await;
        let runs = self.inner.store.fail_interrupted_runs().await?;
        // Config a stopped run left is reported like a finished run's (#40 Y5-F04 review).
        for (id, t) in &set_aside {
            if let Ok(run) = self.inner.store.get_run(id).await {
                self.scope_of(&run).report_quarantined(&run, &t.quarantine).await;
                self.scope_of(&run).report_refused(&run, &t.refused).await;
            }
        }
        // What a kill left on disk for them: the tool spec (named environment
        // values) and knowledge copies, and the scratch and check folders of
        // calls that were going (a webhook URL among them); the sweep of those
        // folders is above. Nothing uses any of it at startup (#40 X1-F10).
        for run in &runs {
            crate::tools::finish(self.inner.layout.root(), &run.id);
        }
        for run in runs.iter().filter(|r| !r.is_eval()) {
            self.scope_of(run).attach_failure_item(run, run.error.as_deref().unwrap_or("interrupted")).await;
            self.refresh_closure(&run.id).await;
        }
        // Searches that found nothing in runs a stop ended (#14 slice 9).
        self.settle_gap_files().await;
        // A trial's twin a stop caught is not counted (#14 slice 15).
        let pairs = self.inner.store.discard_unfinished_pairs().await.unwrap_or(0);
        if pairs > 0 {
            tracing::warn!("{pairs} trial twin(s) were interrupted; they are not counted");
        }
        // An eval set that was running is over; its runs leave no items (#3).
        let sets = self.inner.store.interrupt_eval_sets().await?;
        if sets > 0 {
            tracing::warn!("{sets} eval set(s) were interrupted by the last shutdown");
        }
        Ok(runs.iter().filter(|r| !r.is_eval()).count())
    }

    /// Settle the workspace a stopped run left in `live/` into its run's records: what it left running goes first, and the
    /// folder stays where it is while any remains (#40 Z3-F01). `None` when it could not be moved.
    async fn settle_stopped_live(&self, id: String, path: std::path::PathBuf) -> Option<(String, crate::workspace::Trimmed)> {
        let root = self.inner.layout.run_dir(&id);
        let run = self.inner.store.get_run(&id).await.ok();
        if let Err(err) = self.stop_survivors(&id, run.as_ref()).await {
            tracing::warn!("could not move live/{id} into its run's records: {err}");
            return None;
        }
        // Git folders settled while a process of the run could not be stopped are settled again now that none is left.
        // At startup, in the run's own workspace everything new is the run's; elsewhere only what was there when the
        // record was written, and what is left alone is named.
        let again = self.resettle_git_signals(&id, None).await;
        match (again.is_empty(), &run) {
            (false, Some(run)) => self.scope_of(run).trip(run, &again).await,
            (false, None) => {
                // The run's row is gone: nobody can be held, but the owner must be able to find out.
                tracing::warn!("run {id}: git folders were set aside at startup but the run no longer exists: {again:?}");
                let said: Vec<String> = again.iter().map(|t| format!("{}: {}", t.call, t.source)).collect();
                self.audit("hangar", "run.git_resettled_unattributed", format!("run:{id}"), serde_json::json!({ "said": said })).await;
            }
            (true, _) => {}
        }
        let moved = tokio::task::spawn_blocking(move || crate::workspace::RunDir::settle(&path, &root)).await;
        match moved.unwrap_or_else(|e| Err(std::io::Error::other(e))) {
            Ok(t) => Some((id, t)),
            Err(err) => {
                tracing::warn!("could not move live/{id} into its run's records: {err}");
                None
            }
        }
    }

    /// Settle the runs whose process is gone while Hangar keeps running (#88 T06-F002). `recover` does this at the start
    /// of `serve`; a foreground `hangar run` or `hangar eval` killed beside a running `serve` (kill -9, a crash, a
    /// closed terminal) would otherwise leave its run `running` and its AI tool working unsupervised until the next
    /// start. Called by every tick; returns how many runs it failed.
    ///
    /// A run is an orphan when it is queued or running, no task of this process works on it, and no foreground process is
    /// alive: the shared lock every foreground run holds for as long as it works (`authority::hold_foreground`) can be
    /// taken exclusively. (A second `serve` cannot be the owner: it refuses to start beside this one.) The lock is held
    /// to decide that and to stop the programs of a dead Hangar, and let go before the rest, which takes as long as the
    /// workspaces are big. What is settled is what `recover` settles for a run: what the run left running is stopped, its
    /// workspace is moved into its records, its row fails with an item, and the drafts it was carrying out fail loudly
    /// (except one this process is delivering now). An eval set that no task of this process runs is interrupted too,
    /// with or without an unfinished run: its `hangar eval` may have died between two cases.
    pub async fn sweep_orphaned_runs(&self) -> usize {
        use std::sync::atomic::Ordering::SeqCst;
        let unfinished = hangar_store::RunFilter {
            statuses: vec![hangar_core::enums::RunStatus::Queued, hangar_core::enums::RunStatus::Running],
            include_evals: true,
            uncapped: true,
            ..Default::default()
        };
        // Looked at before anything else: the common answer is that nothing is unfinished.
        let Ok(listed) = self.inner.store.list_runs(unfinished).await else { return 0 };
        if listed.is_empty() && self.inner.store.running_eval_sets().await.unwrap_or_default().is_empty() {
            return 0;
        }
        // Held only to decide who is an orphan and to stop the programs of a Hangar that is gone (a run that registers
        // meanwhile must not have its own programs counted among them): the settling below is of dead runs' files and
        // rows, which a new foreground run neither reads nor writes, and can take as long as it needs.
        let Ok(gate) = crate::authority::recovery_gate(self.inner.layout.root()) else { return 0 };
        // A run being queued right now is saved before it is in `active`: not looked at until it is.
        if self.inner.starting.load(SeqCst) > 0 {
            return 0;
        }
        let mine: std::collections::HashSet<String> = self.inner.active.lock().map(|a| a.keys().cloned().collect()).unwrap_or_default();
        let mut orphans = Vec::new();
        for run in listed.into_iter().filter(|r| !mine.contains(&r.id)) {
            // One that ended between the list and the look of `active` is not one (its claim goes after its last save).
            if let Ok(now) = self.inner.store.get_run(&run.id).await
                && !now.status.is_terminal()
            {
                orphans.push(now);
            }
        }
        // A set no task of this process runs belongs to an eval that is gone, whether or not one of its runs is left
        // unfinished (it may have died between two cases). Listed before the own sets are looked at: a set of this process
        // is registered before it is saved, so one in this list is in that one.
        let running_sets = self.inner.store.running_eval_sets().await.unwrap_or_default();
        let own_sets = self.inner.evaluating.lock().map(|s| s.clone()).unwrap_or_default();
        let dead_sets: Vec<String> = running_sets.into_iter().filter(|id| !own_sets.contains(id)).collect();
        if orphans.is_empty() {
            drop(gate);
            if !dead_sets.is_empty() {
                let _ = self.inner.store.interrupt_eval_sets_named(dead_sets).await;
            }
            return 0;
        }
        let reaped = crate::process::reap_orphans(&self.inner.layout.children());
        if reaped.stopped > 0 {
            tracing::warn!("{} program(s) of a Hangar that is gone were still running; they are stopped now", reaped.stopped);
        }
        let live = self.inner.layout.live_runs();
        drop(gate);
        let mut set_aside = Vec::new();
        for run in &orphans {
            if let Some((_, path)) = live.iter().find(|(id, _)| *id == run.id) {
                set_aside.extend(self.settle_stopped_live(run.id.clone(), path.clone()).await);
            }
        }
        let ids: Vec<String> = orphans.iter().map(|r| r.id.clone()).collect();
        let failed = self.inner.store.fail_interrupted_runs_of(ids).await.unwrap_or_default();
        for (id, t) in &set_aside {
            if let Ok(run) = self.inner.store.get_run(id).await {
                self.scope_of(&run).report_quarantined(&run, &t.quarantine).await;
                self.scope_of(&run).report_refused(&run, &t.refused).await;
            }
        }
        for run in &failed {
            crate::tools::finish(self.inner.layout.root(), &run.id);
            self.fail_interrupted_deliveries_of(&run.id).await;
            if !run.is_eval() {
                self.scope_of(run).attach_failure_item(run, run.error.as_deref().unwrap_or("interrupted")).await;
                self.refresh_closure(&run.id).await;
            }
            self.inner.bus.publish("run", Some(&run.id));
        }
        self.settle_gap_files().await;
        if !dead_sets.is_empty() {
            let _ = self.inner.store.interrupt_eval_sets_named(dead_sets).await;
        }
        if !failed.is_empty() {
            tracing::warn!("{} run(s) were left by a process that is gone and are marked failed", failed.len());
        }
        failed.len()
    }

    /// The handle a run's code works through (#64): the registry the run executes from (its own
    /// snapshot when it is a shadow run, else the live one as it is now: this is the one place a
    /// run's registry is taken from the live one, when its scope is made), the executor resolved
    /// from it, and the run's kind. Everything a run does afterwards reads those.
    pub(crate) fn scope_of(&self, run: &hangar_core::model::Run) -> Engine<crate::context::RunContext> {
        let own = self.inner.shadow.lock().ok().and_then(|s| s.get(&run.id).map(|r| Arc::clone(&r.reg)));
        let reg = own.unwrap_or_else(|| self.registry());
        Engine {
            inner: Arc::clone(&self.inner),
            scope: crate::context::RunContext::new(
                reg,
                run,
                self.scope.currency(),
                self.scope.owner_files(),
                self.scope.live_work(&self.inner),
                self.scope.owner_policy(),
            ),
        }
    }
}

/// Remove what one-off calls left under `state/scratch/` and `state/checks/`
/// (the folders themselves stay, `scratch/alerts` included), and the old
/// temporary files of a private write a stop cut short.
fn sweep_leftovers(root: &std::path::Path, now: chrono::DateTime<chrono::Utc>) {
    let state = root.join(hangar_core::layout::STATE_DIR);
    for dir in [state.join("scratch/alerts"), state.join("checks")] {
        remove_children(&dir, |_| true);
    }
    remove_children(&state.join("scratch"), |name| name != "alerts");
    crate::authority::sweep_private_temps(&state, now);
}

/// Remove each entry of `dir` whose name `which` accepts (a symlink goes as
/// the link, never what it points to).
fn remove_children(dir: &std::path::Path, which: impl Fn(&std::ffi::OsStr) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten().filter(|e| which(&e.file_name())) {
        let path = e.path();
        let gone = if e.file_type().is_ok_and(|t| t.is_dir()) { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        if let Err(err) = gone {
            tracing::warn!("could not remove {}: {err}", path.display());
        }
    }
}

/// A run's entry in `active`, removed when this is dropped: also when the
/// run's task panics (#40 X1-F12).
pub(crate) struct ActiveClaim(Engine, String);

impl ActiveClaim {
    pub(crate) fn new(engine: &Engine, run_id: &str) -> Self {
        Self(engine.clone(), run_id.to_string())
    }
}

impl Drop for ActiveClaim {
    fn drop(&mut self) {
        if let Ok(mut active) = self.0.inner.active.lock() {
            active.remove(&self.1);
        }
    }
}

/// A background task of this process (see `Inner::background`), counted until this is dropped.
struct Background(Arc<Inner>);

impl Background {
    fn new(inner: &Arc<Inner>) -> Self {
        inner.background.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(Arc::clone(inner))
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        if self.0.background.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) == 1 {
            self.0.background_idle.notify_waiters();
        }
    }
}

impl<S: Scope> Engine<S> {
    /// Run `work` on a task that [`Engine::drain_background`] waits for. False (and `work` dropped) outside a runtime.
    pub(crate) fn spawn_background<F>(&self, work: F) -> bool
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let Ok(h) = tokio::runtime::Handle::try_current() else { return false };
        let guard = Background::new(&self.inner);
        h.spawn(async move {
            work.await;
            drop(guard);
        });
        true
    }
}

impl Engine {
    /// What a foreground command (`hangar run`, `hangar eval`, `hangar verify`) does once its engine is built: record the
    /// programs it starts so a restart can stop what a crash left (#21), and load what a snooze says so its alerts
    /// honour it, as `serve` does at its start.
    pub async fn begin_foreground(&self) {
        self.record_children();
        self.load_snoozing().await;
    }

    /// Wait, at most `limit`, until the work a run's end started in the background is finished: the alerts it raised are
    /// delivered (their rows settled, not left claimed for a lease to lapse) and the drafts it made have their
    /// recipients checked. A foreground command calls this before it exits, since its process is all there is to finish
    /// them. True when everything finished.
    pub async fn drain_background(&self, limit: std::time::Duration) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        let idle = async {
            loop {
                let notified = self.inner.background_idle.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.inner.background.load(SeqCst) == 0 {
                    return;
                }
                notified.await;
            }
        };
        tokio::time::timeout(limit, idle).await.is_ok()
    }
}

/// A run being queued (see `Inner::starting`), counted until this is dropped.
pub(crate) struct Starting<'a>(&'a Inner);

impl<'a> Starting<'a> {
    pub(crate) fn new(inner: &'a Inner) -> Self {
        inner.starting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(inner)
    }
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        self.0.starting.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A draft this process is carrying out (see `Inner::delivering`), counted until this is dropped. Taken before the draft
/// is claimed (`approved`), so there is no moment at which it is in flight and unmarked.
pub(crate) struct Delivering(Arc<Inner>, String);

impl Delivering {
    pub(crate) fn new(inner: &Arc<Inner>, id: &str) -> Self {
        if let Ok(mut m) = inner.delivering.lock() {
            *m.entry(id.to_string()).or_default() += 1;
        }
        Self(Arc::clone(inner), id.to_string())
    }
}

impl Drop for Delivering {
    fn drop(&mut self) {
        if let Ok(mut m) = self.0.delivering.lock()
            && let Some(n) = m.get_mut(&self.1)
        {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.1);
            }
        }
    }
}

/// An eval set this process runs (see `Inner::evaluating`), registered until this is dropped: when its task ends, also by
/// a panic, and when it could not be saved.
pub(crate) struct OwnSet(Arc<Inner>, String);

impl OwnSet {
    pub(crate) fn new(inner: &Arc<Inner>, id: &str) -> Self {
        if let Ok(mut s) = inner.evaluating.lock() {
            s.insert(id.to_string());
        }
        Self(Arc::clone(inner), id.to_string())
    }
}

impl Drop for OwnSet {
    fn drop(&mut self) {
        if let Ok(mut s) = self.0.evaluating.lock() {
            s.remove(&self.1);
        }
    }
}

/// A page check this process runs (see `Inner::page_checks`), registered until this is dropped: when the check ends,
/// also by a panic or a store error.
pub(crate) struct PageCheck(Arc<Inner>, String);

impl PageCheck {
    /// Claim the check of one draft; `None` when this process is already reading its page. Atomic.
    pub(crate) fn claim(inner: &Arc<Inner>, id: &str) -> Option<Self> {
        let mut s = inner.page_checks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        s.insert(id.to_string()).then(|| Self(Arc::clone(inner), id.to_string()))
    }
}

impl Drop for PageCheck {
    fn drop(&mut self) {
        self.0.page_checks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&self.1);
    }
}

/// An event source's entry in `polling`, removed when this is dropped: also
/// when the poll panics (#40 X1-F12).
pub(crate) struct PollClaim(pub(crate) Engine, pub(crate) String);

impl Drop for PollClaim {
    fn drop(&mut self) {
        if let Ok(mut polling) = self.0.inner.polling.lock() {
            polling.remove(&self.1);
        }
    }
}

/// How often, and how many times, a locked slot is looked at again before it counts as held.
const SLOT_LOCK_EVERY: std::time::Duration = std::time::Duration::from_millis(25);
const SLOT_LOCK_TRIES: usize = 20;

/// One running run's place: a permit to execute and the slot (`live/slot-<n>`)
/// its working folder is in. The slot is free again when this is dropped, which
/// `finish` does once it has tried to move the run's folder out of `live/`.
///
/// The slot is also held across processes (#40 Y4-F01): an exclusive `flock` on
/// `state/slot-<n>.lock` lasts as long as this value (the operating system lets
/// it go if the process dies), so a foreground `hangar run` beside `serve` never
/// works in a slot `serve`'s run holds, and `max_concurrent_runs` counts both.
pub(crate) struct RunSlot {
    _permit: tokio::sync::OwnedSemaphorePermit,
    lock: Option<std::fs::File>,
    index: usize,
    free: Arc<Mutex<std::collections::BTreeSet<usize>>>,
}

/// Why no run slot could be taken.
#[derive(Debug)]
pub(crate) enum SlotError {
    /// Every slot this process thinks free is held by another process.
    Held,
    /// A slot's lock file could not be made or locked: the real reason.
    Io(String),
}

impl RunSlot {
    /// The lowest slot no run holds, in this process or another, for a run that holds
    /// `permit`. The free list is read, then let go before any file is touched: another
    /// task trying the same slot meanwhile is refused by the slot's own lock.
    ///
    /// A lock held by a process that is not running a run can still be on its way out: a process
    /// starting a program (another run's command, a tool) holds a copy of every open file between
    /// `fork` and `exec`, so a slot whose run just ended can stay locked for a moment. Held is
    /// said only when the slot is still locked after about half a second (found 2026-12-21: a
    /// full-disk test on a loaded machine saw "another process" for a slot its own earlier run
    /// had just released).
    pub(crate) async fn take(
        permit: tokio::sync::OwnedSemaphorePermit,
        free: &Arc<Mutex<std::collections::BTreeSet<usize>>>,
        layout: &hangar_core::layout::Layout,
        run_id: &str,
    ) -> Result<Self, SlotError> {
        let mut tries = 0;
        loop {
            match Self::lock_one(free, layout, run_id) {
                Ok((lock, n)) => return Ok(Self { _permit: permit, lock: Some(lock), index: n, free: Arc::clone(free) }),
                Err(SlotError::Held) if tries < SLOT_LOCK_TRIES => {
                    tries += 1;
                    tokio::time::sleep(SLOT_LOCK_EVERY).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// One look at the free slots: the lowest one whose lock is taken, and its number. The lock file then names `run_id`:
    /// a slot is reused as soon as it is free, so the number says nothing about which run holds it (#88 review, r10-1).
    fn lock_one(
        free: &Arc<Mutex<std::collections::BTreeSet<usize>>>,
        layout: &hangar_core::layout::Layout,
        run_id: &str,
    ) -> Result<(std::fs::File, usize), SlotError> {
        let candidates: Vec<usize> = free.lock().map(|set| set.iter().copied().collect()).unwrap_or_default();
        let mut failed = None;
        for n in candidates {
            match lock_slot(&layout.slot_lock(n)) {
                Ok(Some(lock)) => {
                    if let Err(e) = write_slot_owner(&lock, run_id) {
                        failed = Some(format!("{}: {e}", layout.slot_lock(n).display()));
                        continue;
                    }
                    if let Ok(mut set) = free.lock() {
                        set.remove(&n);
                    }
                    return Ok((lock, n));
                }
                Ok(None) => {}
                Err(e) => failed = Some(format!("{}: {e}", layout.slot_lock(n).display())),
            }
        }
        Err(failed.map_or(SlotError::Held, SlotError::Io))
    }

    /// The slot's number.
    pub fn index(&self) -> usize {
        self.index
    }
}

/// The slot's lock file, exclusively locked; `Ok(None)` when another process holds it. An
/// error (the file cannot be made or locked) is no slot either: no run starts in a slot
/// nothing proves is its own.
pub(crate) fn lock_slot(path: &std::path::Path) -> std::io::Result<Option<std::fs::File>> {
    if let Some(dir) = path.parent() {
        hangar_store::private_dir(dir)?;
    }
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(file)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Write the id of the run that holds a slot into its (locked) lock file, so another process can tell WHICH run holds it.
pub(crate) fn write_slot_owner(lock: &std::fs::File, run_id: &str) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt as _;
    lock.set_len(0)?;
    lock.write_all_at(run_id.as_bytes(), 0)
}

/// What a slot's lock file says about its holder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SlotOwner {
    /// The id of the run it names: what [`write_slot_owner`] wrote.
    Names(String),
    /// It names no run: empty (written by a process that does not name its runs, or not yet), or it cannot be read.
    Unnamed,
}

/// Who a slot's lock file names. An empty or unreadable file is [`SlotOwner::Unnamed`], never taken for another run's.
pub(crate) fn slot_owner(path: &std::path::Path) -> SlotOwner {
    match std::fs::read_to_string(path) {
        Ok(text) if !text.is_empty() => SlotOwner::Names(text),
        _ => SlotOwner::Unnamed,
    }
}

impl Drop for RunSlot {
    fn drop(&mut self) {
        // The cross-process lock goes first: a slot is never offered while still locked.
        drop(self.lock.take());
        if let Ok(mut free) = self.free.lock() {
            free.insert(self.index);
        }
    }
}

/// One open live feed; dropping it frees the slot ([`Engine::claim_live`]).
#[derive(Debug)]
pub struct LiveFeed(Engine);

impl Drop for LiveFeed {
    fn drop(&mut self) {
        self.0.inner.live.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl<S> Engine<S> {
    /// The clock this engine reads (#66).
    pub fn clock(&self) -> &crate::Clock {
        &self.inner.clock
    }

    /// Now, on the engine's clock.
    pub(crate) fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.inner.clock.now()
    }
}

#[cfg(test)]
mod background_tests {
    use super::*;
    use std::time::Duration;

    /// T06-F005, T02-F005: a foreground command waits for background work, and gives up at its limit.
    #[tokio::test(start_paused = true)]
    async fn draining_waits_for_background_work_and_gives_up_at_its_limit() {
        let home = tempfile::tempdir().expect("home");
        let e = Engine::builder(home.path()).store(Store::in_memory().expect("store")).build().expect("engine");
        assert!(e.drain_background(Duration::from_secs(1)).await, "nothing going: at once");
        let gate = Arc::new(tokio::sync::Notify::new());
        let g = Arc::clone(&gate);
        assert!(e.spawn_background(async move { g.notified().await }));
        assert!(!e.drain_background(Duration::from_secs(5)).await, "still going at the limit");
        gate.notify_one();
        assert!(e.drain_background(Duration::from_secs(5)).await, "finished once it is let go");
        assert_eq!(e.inner.background.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn background_work_outside_a_runtime_is_refused() {
        let home = tempfile::tempdir().expect("home");
        let e = Engine::builder(home.path()).store(Store::in_memory().expect("store")).build().expect("engine");
        assert!(!e.spawn_background(async {}));
    }
}
