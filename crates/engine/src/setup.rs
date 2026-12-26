//! First run (#47): find what the owner already has, check the AI tool, and try a few starters in
//! shadow before anything is switched on.
//!
//! **Detection never grants.** [`Engine::setup_detect`] looks (the AI tools, `gh auth status`, the
//! connectors the owner's Claude account offers) and returns proposals. It writes no file, no setting
//! and no state. Exactly one step writes definitions: [`Engine::setup_start`], after the owner confirmed,
//! through the existing atomic writer, at the narrowest level: the default tool, and read-only
//! starters (`hangar_core::setup`), paused.
//!
//! **Nothing is sent.** A starter is tried only as a shadow run, through the same mechanism as an
//! example's draft (`Engine::shadow_trial_of`, #48): a private registry snapshot, an eval run that
//! writes no draft and sends nothing. It stays paused until the owner switches it on.
//!
//! **Order.** A tool that is found but not trusted (its Verify safety failed, or did not run) is passed
//! over with the reason and the next one is offered; no try runs on an untrusted tool; with no usable
//! tool the offline demo is offered.
//!
//! **Resume.** Progress is kept in Hangar's own state (`app_state`), never the browser's, so a
//! half-done setup is offered again from where it stopped, after a restart too. What the tries read and
//! drafted is shown once and kept in memory only.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use hangar_core::compose::Draft;
use hangar_core::enums::{AccessLevel, Agent, CheckStatus, RunStatus};
use hangar_core::friction::Kind;
use hangar_core::setup::{self as core, Found, Progress, STARTER_ACTION, Skipped, Step, Tried};
use serde::Serialize;
use serde_json::json;

use crate::agents::AgentStatus;
use crate::example::{ShadowDef, TrialView};
use crate::runner::StartRun;
use crate::{Engine, EngineError, Result, process};

/// Where the progress is kept.
const KEY: &str = "setup";
/// The longest reason kept or shown.
const MAX_REASON: usize = 300;

/// What setup keeps in memory only: whether it is going, and what the tries showed.
#[derive(Debug, Default)]
pub struct SetupMem {
    running: bool,
    trials: BTreeMap<String, TrialView>,
    notes: BTreeMap<String, String>,
}

/// One AI tool, as setup found it.
#[derive(Debug, Clone, Serialize)]
pub struct ToolFinding {
    pub id: Agent,
    pub name: &'static str,
    /// What the tool is now, read live: `ready` (checked), `unchecked` (found and signed in; its check
    /// runs when setup is confirmed), `blocked` (its check failed), `signed_out` or `missing`.
    pub state: &'static str,
    pub reason: Option<String>,
    /// Why setup passed it over earlier, if it did. A record, not a verdict: the live `state` decides, so
    /// a tool the owner fixed is usable again, and pressing Check again retries it.
    pub earlier: Option<String>,
    pub version: Option<String>,
    pub default: bool,
}

/// A connector of the owner's Claude account that the home also defines.
#[derive(Debug, Clone, Serialize)]
pub struct ConnectorFinding {
    pub id: String,
    pub name: String,
}

/// A starter that fits, as proposed.
#[derive(Debug, Clone, Serialize)]
pub struct StarterOffer {
    pub id: &'static str,
    pub name: &'static str,
    pub summary: &'static str,
    /// `gh` or the connector's id.
    pub needs: String,
}

/// What was found: proposals only.
#[derive(Debug, Clone, Serialize)]
pub struct Detection {
    pub tools: Vec<ToolFinding>,
    /// The tool to use: the first usable one, the default first.
    pub proposed: Option<Agent>,
    /// `signed_in`, `signed_out` or `missing`.
    pub gh: &'static str,
    pub connectors: Vec<ConnectorFinding>,
    /// The starters that fit the proposed tool.
    pub starters: Vec<StarterOffer>,
    /// No usable tool: the offline demo (`hangar test`) is offered instead.
    pub offline_demo: bool,
}

/// One starter in the page's view of setup.
#[derive(Debug, Clone, Serialize)]
pub struct StarterView {
    pub id: &'static str,
    pub name: &'static str,
    pub summary: &'static str,
    /// Written to the home (paused until switched on).
    pub written: bool,
    /// Switched on by the owner.
    pub on: bool,
    pub tried: Option<Tried>,
    /// What the try showed: in memory only, gone after a restart.
    pub trial: Option<TrialView>,
    /// Why it was not written or not tried.
    pub note: Option<String>,
}

/// Where setup is, for the page and the CLI.
#[derive(Debug, Clone, Serialize)]
pub struct SetupView {
    /// `new`, `open`, `done` or `dismissed`.
    pub state: &'static str,
    pub step: Step,
    pub running: bool,
    /// It stopped before it ended (Hangar restarted): resume offers it again from `step`.
    pub interrupted: bool,
    pub tool: Option<Agent>,
    pub skipped: Vec<Skipped>,
    pub starters: Vec<StarterView>,
    /// The first visit should open the first-run page.
    pub offer: bool,
}

fn shorten(s: &str) -> String {
    s.chars().take(MAX_REASON).collect()
}

fn finding(s: &AgentStatus, skipped: &[Skipped]) -> ToolFinding {
    let (state, reason) = match s.status {
        "ready" => ("ready", None),
        "unverified" => ("unchecked", None),
        "blocked" => ("blocked", s.problem.clone()),
        "signed_out" => ("signed_out", s.problem.clone()),
        // A tool that is just absent is "not installed", said by the page; one built for another CPU says why (#52).
        _ => ("missing", s.info.unrunnable.as_ref().and(s.problem.clone())),
    };
    let earlier = skipped.iter().find(|k| k.tool == s.id).map(|k| k.reason.clone());
    ToolFinding { id: s.id, name: s.name, state, reason, earlier, version: s.info.version.clone(), default: s.default }
}

/// A tool setup may use: found, signed in, and not failed its check.
fn usable(t: &ToolFinding) -> bool {
    matches!(t.state, "ready" | "unchecked")
}

/// The order tools are offered in: usable ones first, those passed over earlier after the others (so the
/// next tool is offered, and the earlier one can still be retried), checked ones first, then the default,
/// then Claude Code, Codex, Antigravity.
fn offer_order(tools: &mut [ToolFinding]) {
    tools.sort_by_key(|t| (!usable(t), t.earlier.is_some(), t.state != "ready", !t.default, Agent::ALL.iter().position(|a| *a == t.id)));
}

/// How long a try waits for another to end, and how often it looks again.
fn busy_wait() -> Duration {
    if cfg!(test) { Duration::from_millis(400) } else { Duration::from_secs(10 * 60) }
}

fn busy_poll() -> Duration {
    if cfg!(test) { Duration::from_millis(40) } else { Duration::from_secs(1) }
}

/// Releases `running` when setup's task ends, however it ends.
struct Running(Engine);

impl Drop for Running {
    fn drop(&mut self) {
        if let Ok(mut m) = self.0.inner.setup.lock() {
            m.running = false;
        }
        self.0.inner.bus.publish("setup", None);
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Whether the GitHub CLI is installed and signed in (`gh auth status`, the exit code only: nothing
    /// it prints is read or kept, and a token is never stored).
    async fn setup_gh(&self) -> &'static str {
        let bin = self.registry().settings.gh_binary.clone();
        let Some(program) = process::locate(Path::new(&bin)) else { return "missing" };
        let spec = process::Spec {
            program,
            args: vec!["auth".into(), "status".into()],
            cwd: None,
            env: Default::default(),
            clear_env: None,
            stdin: None,
            timeout: Duration::from_secs(20),
        };
        match process::run(spec, None).await {
            Ok(o) if o.success() => "signed_in",
            _ => "signed_out",
        }
    }

    /// The connectors the home defines that the owner's Claude account offers and shows as connected
    /// (`claude mcp list`, read-only: its lines are matched against the home's own connector tools).
    async fn setup_connectors(&self) -> Vec<ConnectorFinding> {
        let reg = self.registry();
        let bin = reg.settings.binary(Agent::Claude);
        let Some(program) = process::locate(&process::resolve_program(&bin, Path::new("/"))) else { return vec![] };
        let spec = process::Spec {
            program,
            args: vec!["mcp".into(), "list".into()],
            cwd: None,
            env: Default::default(),
            clear_env: None,
            stdin: None,
            timeout: Duration::from_secs(30),
        };
        let Ok(out) = process::run(spec, None).await.map(|o| if o.success() { o.stdout } else { String::new() }) else { return vec![] };
        let offered: BTreeSet<String> = out
            .lines()
            .filter(|l| l.contains('\u{2713}'))
            .filter_map(|l| l.trim().strip_prefix("claude.ai ").and_then(|r| r.split(':').next()))
            .map(|n| n.trim().replace(' ', "_"))
            .collect();
        reg.connectors
            .iter()
            .filter(|(_, c)| {
                c.tools_for(AccessLevel::Read).iter().any(|t| offered.iter().any(|n| t.starts_with(&format!("mcp__claude_ai_{n}__"))))
            })
            .map(|(id, c)| ConnectorFinding { id: id.clone(), name: c.name.clone() })
            .collect()
    }

    /// What `core::offers` needs, for `tool`.
    fn setup_found(
        &self,
        tool: Agent,
        gh: bool,
        connectors: &[ConnectorFinding],
        keep: &BTreeSet<String>,
    ) -> (Found, Vec<&'static core::StarterDef>) {
        let reg = self.registry();
        let mut taken: BTreeSet<String> = reg.automations.keys().cloned().collect();
        if let Ok(dir) = std::fs::read_dir(self.layout().root().join("automations")) {
            taken.extend(dir.filter_map(|e| e.ok()).filter_map(|e| e.file_name().into_string().ok()));
        }
        let found = Found {
            gh,
            connectors: connectors
                .iter()
                .filter(|c| {
                    reg.connectors
                        .get(&c.id)
                        .is_some_and(|k| !k.tools_for(AccessLevel::Read).iter().any(|t| crate::health::method_client(t).is_some()))
                })
                .map(|c| c.id.clone())
                .collect(),
            connectors_allowed: tool == Agent::Claude,
            actions: reg.actions.keys().cloned().collect(),
            taken,
        };
        let offers = core::offers(&found, keep);
        (found, offers)
    }

    /// Look at what the owner already has and propose. **Writes nothing**: no file, no setting, no
    /// saved state (the friction log's step count aside, which holds ids only).
    pub async fn setup_detect(&self) -> Detection {
        self.friction_step_of(Kind::SetupStep, None, Some("find"));
        let progress = self.setup_progress().await;
        let skipped = progress.as_ref().map(|p| p.skipped.clone()).unwrap_or_default();
        let keep: BTreeSet<String> = progress.map(|p| p.starters.into_iter().collect()).unwrap_or_default();
        let mut tools: Vec<ToolFinding> = self.agent_statuses(true).await.iter().map(|s| finding(s, &skipped)).collect();
        offer_order(&mut tools);
        let proposed = tools.first().filter(|t| usable(t)).map(|t| t.id);
        let gh = self.setup_gh().await;
        let claude_found = tools.iter().any(|t| t.id == Agent::Claude && matches!(t.state, "ready" | "unchecked" | "blocked"));
        let connectors = if claude_found { self.setup_connectors().await } else { vec![] };
        let starters = match proposed {
            Some(tool) => self
                .setup_found(tool, gh == "signed_in", &connectors, &keep)
                .1
                .into_iter()
                .map(|s| StarterOffer {
                    id: s.id,
                    name: s.name,
                    summary: s.summary,
                    needs: match s.need {
                        core::Need::Gh => "gh".into(),
                        core::Need::Connector(c) => c.into(),
                    },
                })
                .collect(),
            None => vec![],
        };
        Detection { tools, proposed, gh, connectors, starters, offline_demo: proposed.is_none() }
    }

    // ---- progress -------------------------------------------------------------------

    /// The saved progress, if setup was ever confirmed.
    pub async fn setup_progress(&self) -> Option<Progress> {
        let v = self.inner.store.app_value(KEY).await.ok().flatten()?;
        serde_json::from_value(v).ok()
    }

    async fn setup_save(&self, p: &Progress) {
        match serde_json::to_value(p) {
            Ok(v) => {
                if let Err(e) = self.inner.store.set_app_value(KEY, &v).await {
                    tracing::warn!("could not save setup's progress: {e}");
                }
            }
            Err(e) => tracing::warn!("could not save setup's progress: {e}"),
        }
        self.inner.bus.publish("setup", None);
    }

    /// Where setup is.
    pub async fn setup_view(&self) -> SetupView {
        // Whether it runs is read before where it is: a drive saves its last step before it stops running, so
        // a view that sees it stopped also sees that step. Read the other way round, a drive finishing between
        // the two reads showed a stopped setup at a step it had already left.
        let (running, trials, notes) = self
            .inner
            .setup
            .lock()
            .map(|m| (m.running, m.trials.clone(), m.notes.clone()))
            .unwrap_or_else(|_| (false, BTreeMap::new(), BTreeMap::new()));
        let progress = self.setup_progress().await;
        let state = match &progress {
            None => "new",
            Some(p) if p.dismissed => "dismissed",
            Some(p) if p.step == Step::Done => "done",
            Some(_) => "open",
        };
        let offer = match &progress {
            Some(p) => p.open(),
            // Never started: only on a home that has never run anything.
            None => self
                .inner
                .store
                .list_runs(hangar_store::RunFilter { limit: Some(1), ..Default::default() })
                .await
                .map(|r| r.is_empty())
                .unwrap_or(false),
        };
        let chosen: Vec<String> = progress.as_ref().map(|p| p.starters.clone()).unwrap_or_default();
        let mut starters = Vec::new();
        for id in &chosen {
            let Some(def) = core::starter(id) else { continue };
            let written = self.registry().automations.contains_key(id);
            let on = written && self.inner.store.trigger_state(id).await.map(|s| !s.paused).unwrap_or(false);
            starters.push(StarterView {
                id: def.id,
                name: def.name,
                summary: def.summary,
                written,
                on,
                tried: progress.as_ref().and_then(|p| p.tried.get(id).cloned()),
                trial: trials.get(id).cloned(),
                note: notes.get(id).cloned(),
            });
        }
        let step = progress.as_ref().map(|p| p.step).unwrap_or_default();
        SetupView {
            state,
            step,
            running,
            interrupted: progress.as_ref().is_some_and(|p| p.open() && matches!(p.step, Step::Check | Step::Write | Step::Try)) && !running,
            tool: progress.as_ref().and_then(|p| p.tool),
            skipped: progress.map(|p| p.skipped).unwrap_or_default(),
            starters,
            offer,
        }
    }

    /// Record that setup reached `step`.
    async fn setup_step(&self, p: &mut Progress, step: Step) {
        p.step = step;
        self.setup_save(p).await;
        self.friction_step_of(Kind::SetupStep, None, Some(step.as_str()));
    }

    /// The owner leaves setup: it is not offered again, and where it was left is recorded.
    pub async fn setup_dismiss(&self) -> Result<SetupView> {
        if self.inner.setup.lock().is_ok_and(|m| m.running) {
            return Err(EngineError::Conflict("setup is running: wait for it to finish".into()));
        }
        let mut p = self.setup_progress().await.unwrap_or_else(|| Progress::new(self.now()));
        self.setup_tell_abandoned(&mut p);
        p.dismissed = true;
        self.setup_save(&p).await;
        Ok(self.setup_view().await)
    }

    /// The one place abandonment is recorded: at most once per setup attempt (until the owner confirms
    /// again), whichever path says so: the startup note, Dismiss, or the page being left. A finished
    /// setup is never abandoned.
    fn setup_tell_abandoned(&self, p: &mut Progress) -> bool {
        if p.told_abandoned || p.step == Step::Done {
            return false;
        }
        self.friction_step_of(Kind::SetupAbandoned, None, Some(p.step.as_str()));
        p.told_abandoned = true;
        true
    }

    /// The page was left before setup was confirmed or finished. Recorded once per attempt: a home with
    /// no setup yet gets a progress record at `find`, so the next visits do not record it again.
    pub async fn setup_abandon(&self) -> SetupView {
        if !self.inner.setup.lock().is_ok_and(|m| m.running) {
            let mut p = self.setup_progress().await.unwrap_or_else(|| Progress::new(self.now()));
            if !p.dismissed && self.setup_tell_abandoned(&mut p) {
                self.setup_save(&p).await;
            }
        }
        self.setup_view().await
    }

    /// At startup: a setup that was left unfinished is told to the friction log, once, at the step where
    /// it stopped.
    pub(crate) async fn setup_note_abandoned(&self) {
        let Some(mut p) = self.setup_progress().await else { return };
        if p.open() && self.setup_tell_abandoned(&mut p) {
            self.setup_save(&p).await;
        }
    }

    // ---- confirming: the one step that writes ------------------------------------------
}

impl Engine {
    fn setup_claim(&self) -> Result<Running> {
        let mut m = self.inner.setup.lock().map_err(|_| EngineError::Conflict("busy".into()))?;
        if m.running {
            return Err(EngineError::Conflict("setup is already running: wait for it to finish".into()));
        }
        m.running = true;
        Ok(Running(self.clone()))
    }

    /// The owner confirmed `tool` and `starters`. Checks the tool, then (only if it is trusted) writes the
    /// default tool and the starters, paused, then tries each in shadow. Returns at once; the page follows
    /// `setup` changes on the bus.
    pub async fn setup_start(&self, tool: Agent, starters: Vec<String>) -> Result<SetupView> {
        let running = self.setup_claim()?;
        let detection = self.setup_detect().await;
        let t = detection.tools.iter().find(|t| t.id == tool).ok_or_else(|| EngineError::NotFound(format!("AI tool {tool}")))?;
        if !usable(t) {
            return Err(EngineError::Invalid(format!(
                "{} cannot be used: {}",
                t.name,
                t.reason.clone().unwrap_or_else(|| t.state.replace('_', " "))
            )));
        }
        let mut p = self.setup_progress().await.filter(Progress::open).unwrap_or_else(|| Progress::new(self.now()));
        let keep: BTreeSet<String> = p.starters.iter().cloned().collect();
        let (_, offers) = self.setup_found(tool, detection.gh == "signed_in", &detection.connectors, &keep);
        if let Some(bad) = starters.iter().find(|s| !offers.iter().any(|o| o.id == s.as_str())) {
            return Err(EngineError::Invalid(format!("`{bad}` is not offered for {}", t.name)));
        }
        p.skipped.retain(|k| k.tool != tool);
        p.tool = Some(tool);
        p.starters = starters;
        p.tried.clear();
        p.dismissed = false;
        p.told_abandoned = false;
        self.setup_step(&mut p, Step::Check).await;
        if let Ok(mut m) = self.inner.setup.lock() {
            m.trials.clear();
            m.notes.clear();
        }
        let engine = self.clone();
        tokio::spawn(async move {
            engine.setup_drive(p, running).await;
        });
        Ok(self.setup_view().await)
    }

    /// Pick up from the step where setup stopped (a restart, a failure).
    pub async fn setup_resume(&self) -> Result<SetupView> {
        let running = self.setup_claim()?;
        let mut p = self
            .setup_progress()
            .await
            .filter(Progress::open)
            .filter(|p| p.tool.is_some())
            .ok_or_else(|| EngineError::Conflict("there is no setup to resume: start it from the first-run page".into()))?;
        p.told_abandoned = false;
        self.setup_save(&p).await;
        let engine = self.clone();
        tokio::spawn(async move {
            engine.setup_drive(p, running).await;
        });
        Ok(self.setup_view().await)
    }

    async fn setup_drive(&self, mut p: Progress, _running: Running) {
        let Some(tool) = p.tool else { return };
        if p.step <= Step::Check {
            self.setup_step(&mut p, Step::Check).await;
        }
        // On every drive, whatever step it resumes at: the tool may have been upgraded since it passed
        // (a resumed setup must not write or try on a version that has not).
        if let Err(why) = self.setup_trust(tool).await {
            self.setup_skip(&mut p, tool, &why).await;
            return;
        }
        if p.step <= Step::Write {
            self.setup_step(&mut p, Step::Write).await;
            if let Err(why) = self.setup_write(&p, tool).await {
                self.setup_skip(&mut p, tool, &why).await;
                return;
            }
        }
        self.setup_step(&mut p, Step::Try).await;
        let mut left_busy = false;
        for id in p.starters.clone() {
            if p.tried.get(&id).is_some_and(|t| t.good) {
                continue;
            }
            let (tried, view) = self.setup_try(&id).await;
            if view.busy {
                // Another try held the gate for the whole wait: not a result. It stays untried, so a
                // resume tries it again, and setup does not reach Done.
                left_busy = true;
                if let Ok(mut m) = self.inner.setup.lock() {
                    m.notes.insert(id.clone(), "another try was still running: press Continue to try it again".into());
                }
                continue;
            }
            if tried.good {
                self.setup_first_good_try(&p).await;
            }
            if let Ok(mut m) = self.inner.setup.lock() {
                m.trials.insert(id.clone(), view);
            }
            p.tried.insert(id, tried);
            self.setup_save(&p).await;
        }
        if left_busy {
            self.setup_save(&p).await;
            return;
        }
        p.finished_at = Some(self.now());
        self.setup_step(&mut p, Step::Done).await;
    }
}

impl<S: crate::Scope> Engine<S> {
    /// The tool failed its check or could not be set as the default: nothing was written for it, it is
    /// passed over with the reason, and setup goes back to finding so the next tool is offered.
    async fn setup_skip(&self, p: &mut Progress, tool: Agent, why: &str) {
        p.skipped.retain(|k| k.tool != tool);
        p.skipped.push(Skipped { tool, reason: shorten(why) });
        p.tool = None;
        p.starters.clear();
        self.setup_step(p, Step::Find).await;
    }
}

impl Engine {
    /// The tool is trusted for its installed version, running Verify safety first when it has not been
    /// checked. The reason, in a sentence, when it is not.
    async fn setup_trust(&self, tool: Agent) -> std::result::Result<(), String> {
        let status = self.agent_statuses(false).await.into_iter().find(|s| s.id == tool);
        match status.as_ref().map(|s| s.status) {
            Some("ready") => {}
            Some("unverified") => {
                let v = self.verify_agent(tool).await.map_err(|e| format!("its safety check could not run: {e}"))?;
                if !v.trusted() {
                    return Err(format!("it failed its safety check: {}", v.reason()));
                }
            }
            _ => return Err(status.and_then(|s| s.problem).unwrap_or_else(|| "it is not available".into())),
        }
        match self.agent_ready(tool).await.first() {
            Some(b) => Err(b.detail.clone()),
            None => Ok(()),
        }
    }

    /// Write what the owner confirmed: the default tool, then each starter, paused. A starter that cannot
    /// be written is noted and the rest go on; a default tool that cannot be set fails the step.
    async fn setup_write(&self, p: &Progress, tool: Agent) -> std::result::Result<(), String> {
        if self.registry().settings.default_agent != tool {
            self.set_default_agent(tool).await.map_err(|e| e.to_string())?;
        }
        for id in &p.starters {
            if let Err(e) = self.setup_write_starter(id).await
                && let Ok(mut m) = self.inner.setup.lock()
            {
                m.notes.insert(id.clone(), shorten(&e.to_string()));
            }
        }
        Ok(())
    }

    /// One starter, written paused through the atomic writer. A starter already there (a resumed setup)
    /// is left as it is. Checked as any definition is: its own limits (`verify_starter`), its syntax, that
    /// it loads, and its health.
    async fn setup_write_starter(&self, id: &str) -> Result<()> {
        let def = core::starter(id).ok_or_else(|| EngineError::NotFound(format!("starter {id}")))?;
        let _one = self.inner.edits.lock().await;
        if self.registry().automations.contains_key(id) {
            return Ok(());
        }
        core::verify_starter_text(def).map_err(|e| EngineError::Invalid(format!("not written: {e}")))?;
        let draft = Draft { id: id.into(), text: def.text.into(), dropped: vec![], actions: vec![], summary: def.summary.into() };
        self.write_paused(&draft, None).await?;
        self.audit("me", "setup.starter_written", format!("automation:{id}"), json!({})).await;
        self.inner.bus.publish("registry", None);
        let report = crate::health::automation(&self.registry(), &self.inner.store, id, self.now()).await;
        if report.status == CheckStatus::Fail {
            let why = report.checks.iter().find(|c| c.status == CheckStatus::Fail).map(|c| c.detail.clone()).unwrap_or_default();
            if let Ok(mut m) = self.inner.setup.lock() {
                m.notes.insert(id.into(), shorten(&format!("its health check fails: {why}")));
            }
        }
        Ok(())
    }

    // ---- trying: shadow only ------------------------------------------------------------

    /// Try one written starter in shadow (#48's mechanism). **No try runs on an untrusted tool**: the tool
    /// that would run it must pass `agent_ready` before any run exists.
    async fn setup_try(&self, id: &str) -> (Tried, TrialView) {
        // One try at a time: while another holds the gate this one waits (bounded), it is not "not tried".
        let deadline = self.inner.clock.mono() + busy_wait();
        let view = loop {
            let v = self.setup_try_view(id).await;
            if !v.busy || self.inner.clock.mono() >= deadline {
                break v;
            }
            self.inner.clock.sleep(busy_poll()).await;
        };
        let good = view.ran && view.status == Some(RunStatus::Succeeded) && !view.empty && !view.injection;
        (Tried { ran: view.ran, good, drafts: view.drafts.len() }, view)
    }

    async fn setup_try_view(&self, id: &str) -> TrialView {
        let not_run = |why: String| TrialView { why: Some(why), ..Default::default() };
        let Some(def) = core::starter(id) else { return not_run("this starter does not exist".into()) };
        let path = self.layout().root().join("automations").join(id).join(hangar_core::layout::AUTOMATION_FILE);
        let Ok(text) = std::fs::read_to_string(&path) else { return not_run("it was not written, so it was not tried".into()) };
        // Tried as it is on disk, and only if it is still as narrow as a starter is.
        let spec = match hangar_core::compose::verify_starter(&text, &[STARTER_ACTION.to_string()]) {
            Ok(s) => s,
            Err(e) => return not_run(format!("{} was changed after setup wrote it ({e}), so it was not tried", def.name)),
        };
        let reg = self.registry();
        let Some(agent) = reg.executor_of(&spec).agent() else { return not_run("it does not run on an AI tool".into()) };
        let blockers = self.agent_ready(agent).await;
        if let Some(b) = blockers.first() {
            return not_run(format!("{} is not trusted yet, so nothing was tried: {}", agent.name(), b.detail));
        }
        if let Some(r) = reg.resolve(id)
            && let Some(why) = hangar_core::compat::incompatibilities(&r, agent).first()
        {
            return not_run(format!("{} cannot run it: it {why}", agent.name()));
        }
        let mut req = StartRun::manual(Default::default());
        req.title = Some("Starter".into());
        req.actor = "setup".into();
        self.shadow_trial_of(ShadowDef {
            id: id.into(),
            spec,
            scratch: "starter",
            req,
            busy: "another try is running: wait for it to finish, then try again",
            automation: None,
        })
        .await
    }
}

impl<S: crate::Scope> Engine<S> {
    /// The first good shadow try of this home: the time since the home was made (what `hangar init`
    /// does), once ever.
    async fn setup_first_good_try(&self, p: &Progress) {
        // The database decides "once": the insert records the step only if no process has.
        if !self.friction_on() {
            return;
        }
        let born =
            std::fs::metadata(self.layout().root()).and_then(|m| m.created()).ok().map(DateTime::<Utc>::from).unwrap_or(p.started_at);
        let since = (self.now() - born).num_milliseconds().max(0) as u64;
        self.friction_now(Kind::SetupFirstGoodTry, |e| e.duration_ms = Some(since)).await;
    }

    /// Switch a starter on: the owner's, after seeing its first draft. The same switch as the
    /// Automations page.
    pub async fn setup_switch_on(&self, id: &str) -> Result<()> {
        if !self.setup_progress().await.is_some_and(|p| p.starters.iter().any(|s| s == id)) {
            return Err(EngineError::NotFound(format!("starter {id} is not part of this setup")));
        }
        self.set_paused(id, false).await
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use hangar_core::model::CheckResult;
    use hangar_store::{RunFilter, Store};

    use super::*;
    use crate::agents::{PROBE, Starter, Verification, version};
    use crate::executor::{Executors, ScriptedExecutor};

    /// The stand-in for an AI tool, found beside the test executable's target directory. A unit
    /// test is not given `CARGO_BIN_EXE_*`, and `cargo test --lib` does not build the package's
    /// other binaries, so a missing one is built once here.
    fn stand_in_binary() -> PathBuf {
        static BUILT: std::sync::Once = std::sync::Once::new();
        let exe = std::env::current_exe().expect("test executable");
        let find = || exe.ancestors().skip(1).map(|dir| dir.join("hangar-stand-in")).find(|p| p.is_file());
        BUILT.call_once(|| {
            if find().is_some() {
                return;
            }
            let release = exe.ancestors().any(|d| d.file_name().is_some_and(|n| n == "release"));
            let mut build = std::process::Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
            build.args(["build", "--quiet", "-p", "hangar-engine", "--bin", "hangar-stand-in"]).current_dir(env!("CARGO_MANIFEST_DIR"));
            if release {
                build.arg("--release");
            }
            if let Some(target) =
                exe.ancestors().find(|d| d.file_name().is_some_and(|n| n == "debug" || n == "release")).and_then(Path::parent)
            {
                build.arg("--target-dir").arg(target);
            }
            assert!(build.status().is_ok_and(|s| s.success()), "building hangar-stand-in");
        });
        find().expect("hangar-stand-in is built")
    }

    /// A stand-in tool at `path` that says `tool 1.0.0`. Copied and touched by child processes,
    /// never opened for writing here: Linux refuses to start a program any process holds open
    /// for writing, and a write handle opened here leaks into a child another test thread forks.
    /// (`tests/common/mod.rs` has the same helper for integration tests.)
    fn stand_in(path: &Path) {
        let source = stand_in_binary();
        for (cmd, args) in [("cp", vec![source.as_path(), path]), ("touch", vec![path])] {
            let ok = std::process::Command::new(cmd).args(args).status().is_ok_and(|s| s.success());
            assert!(ok, "{cmd} the stand-in to {}", path.display());
        }
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(".says");
        std::fs::write(sidecar, r#"{"default":"tool 1.0.0\n"}"#).expect("write what it says");
    }

    /// A home with a stand-in `claude`, the starter written, and a recorded safety check.
    async fn home_with_a_written_starter(passed: bool) -> (tempfile::TempDir, Engine, ScriptedExecutor) {
        let home = tempfile::tempdir().expect("home");
        let r = home.path();
        std::fs::create_dir_all(r.join("bin")).expect("bin");
        let bin = r.join("bin/claude");
        stand_in(&bin);
        std::fs::write(
            r.join("hangar.yaml"),
            format!("notifications: false\nmin_free_disk_gb: 0\nagents:\n  claude: {{ binary: '{}' }}\n", bin.display()),
        )
        .expect("settings");
        std::fs::write(r.join("actions.yaml"), "note-to-self:\n  name: Note to self\n  type: manual\n").expect("actions");
        std::fs::create_dir_all(r.join("automations")).expect("automations");
        let mut exec = ScriptedExecutor::new();
        exec.needs_verification = true;
        let e = Engine::builder(r)
            .store(Store::in_memory().expect("store"))
            .executors(Executors::default().with("claude", Arc::new(exec.clone())))
            .build()
            .expect("engine");
        e.setup_write_starter("first-pr-digest").await.expect("written");
        let check = |status, detail: &str| CheckResult {
            id: "write-outside".into(),
            category: "writes".into(),
            label: "A write outside the run is refused".into(),
            status,
            detail: detail.into(),
            remedy: None,
        };
        let mut checks = vec![check(if passed { CheckStatus::Pass } else { CheckStatus::Fail }, "A write outside the run succeeded.")];
        checks.push(hangar_confine::probe::standin_hard_link_check("test stand-in"));
        e.save_agent_verification(&Verification {
            agent: Agent::Claude,
            version: version(&bin).await.expect("version"),
            probe: PROBE,
            env: String::new(),
            at: Utc::now(),
            passed,
            checks,
            tokens: None,
            cost_usd: None,
            started_by: Starter::Owner,
        })
        .await
        .expect("saved");
        (home, e, exec)
    }

    #[tokio::test]
    async fn no_try_runs_on_an_untrusted_tool() {
        let (_home, e, exec) = home_with_a_written_starter(false).await;
        let view = e.setup_try_view("first-pr-digest").await;
        assert!(!view.ran, "{view:?}");
        assert!(view.why.as_deref().is_some_and(|w| w.contains("is not trusted yet, so nothing was tried")), "{view:?}");
        assert!(exec.requests().is_empty(), "the tool was never asked");
        let runs = e.inner.store.list_runs(RunFilter { include_evals: true, uncapped: true, ..Default::default() }).await.expect("runs");
        assert!(runs.is_empty(), "not even a blocked run was created: {runs:?}");
    }

    #[tokio::test]
    async fn a_trusted_tool_runs_the_same_try() {
        let (_home, e, exec) = home_with_a_written_starter(true).await;
        exec.push_json(serde_json::json!({ "summary": "Looked.", "drafts": [{ "action": "note-to-self", "body": "A note." }] }));
        let (tried, view) = e.setup_try("first-pr-digest").await;
        assert!(view.ran && tried.good && tried.drafts == 1, "{view:?}");
        assert_eq!(exec.requests().len(), 1);
    }

    #[tokio::test]
    async fn a_starter_changed_after_it_was_written_or_missing_is_not_tried() {
        let (home, e, exec) = home_with_a_written_starter(true).await;
        let file = home.path().join("automations/first-pr-digest/automation.yaml");
        let text = std::fs::read_to_string(&file).expect("file");
        std::fs::write(&file, text.replace("note-to-self: approve", "note-to-self: auto")).expect("edit");
        let changed = e.setup_try_view("first-pr-digest").await;
        assert!(!changed.ran && changed.why.as_deref().is_some_and(|w| w.contains("was changed after setup wrote it")), "{changed:?}");
        let missing = e.setup_try_view("first-issue-digest").await;
        assert!(missing.why.as_deref().is_some_and(|w| w.contains("was not written")), "{missing:?}");
        let unknown = e.setup_try_view("nope").await;
        assert!(unknown.why.as_deref().is_some_and(|w| w.contains("does not exist")));
        assert!(exec.requests().is_empty());
    }

    #[test]
    fn tools_are_offered_checked_first_then_the_default() {
        let t = |id, state, default| ToolFinding { id, name: "x", state, reason: None, earlier: None, version: None, default };
        let mut tools = vec![t(Agent::Claude, "blocked", true), t(Agent::Codex, "unchecked", false), t(Agent::Antigravity, "ready", false)];
        offer_order(&mut tools);
        assert_eq!(tools.iter().map(|t| t.id).collect::<Vec<_>>(), [Agent::Antigravity, Agent::Codex, Agent::Claude]);
        assert_eq!(shorten(&"x".repeat(1000)).len(), MAX_REASON);
    }

    #[test]
    fn a_tool_passed_over_earlier_is_offered_after_the_others_but_stays_usable() {
        let t = |id, state, default, earlier: Option<&str>| ToolFinding {
            id,
            name: "x",
            state,
            reason: None,
            earlier: earlier.map(String::from),
            version: None,
            default,
        };
        let mut tools =
            vec![t(Agent::Claude, "unchecked", true, Some("its check could not run")), t(Agent::Codex, "unchecked", false, None)];
        offer_order(&mut tools);
        assert_eq!(tools[0].id, Agent::Codex, "the next tool first");
        assert!(usable(&tools[1]), "the one passed over can still be retried");
    }

    fn saved_progress(step: Step) -> Progress {
        let mut p = Progress::new(Utc::now());
        p.step = step;
        p.tool = Some(Agent::Claude);
        p.starters = vec!["first-pr-digest".into()];
        p
    }

    #[tokio::test]
    async fn a_try_waits_for_another_that_holds_the_gate_and_then_runs() {
        let (_home, e, exec) = home_with_a_written_starter(true).await;
        exec.push_json(serde_json::json!({ "summary": "Looked.", "drafts": [{ "action": "note-to-self", "body": "A note." }] }));
        let gate = e.inner.trial_gate.clone().lock_owned().await;
        let release = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            drop(gate);
        });
        let (tried, view) = e.setup_try("first-pr-digest").await;
        release.await.expect("released");
        assert!(!view.busy && view.ran && tried.good, "waited, then tried: {view:?}");
    }

    #[tokio::test]
    async fn a_try_that_never_gets_the_gate_is_not_a_result_and_setup_does_not_finish() {
        let (_home, e, exec) = home_with_a_written_starter(true).await;
        let gate = e.inner.trial_gate.clone().lock_owned().await;
        let running = e.setup_claim().expect("claimed");
        e.setup_drive(saved_progress(Step::Try), running).await;
        let p = e.setup_progress().await.expect("saved");
        assert_eq!(p.step, Step::Try, "not Done");
        assert!(p.tried.is_empty() && p.finished_at.is_none(), "nothing recorded as tried");
        let v = e.setup_view().await;
        assert!(v.interrupted && v.starters[0].note.as_deref().is_some_and(|n| n.contains("press Continue")), "{v:?}");
        assert!(exec.requests().is_empty());
        // Once the gate is free, Continue tries it.
        drop(gate);
        exec.push_json(serde_json::json!({ "summary": "Looked.", "drafts": [{ "action": "note-to-self", "body": "A note." }] }));
        e.setup_resume().await.expect("resumed");
        for _ in 0..500 {
            if !e.setup_view().await.running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let v = e.setup_view().await;
        assert_eq!((v.state, v.step), ("done", Step::Done), "{v:?}");
        assert!(v.starters[0].tried.as_ref().is_some_and(|t| t.good));
    }

    #[tokio::test]
    async fn abandonment_is_told_once_per_attempt_whatever_path_says_so() {
        let (_home, e, _exec) = home_with_a_written_starter(true).await;
        e.setup_abandon().await;
        e.setup_abandon().await;
        let mut p = e.setup_progress().await.expect("a record at find");
        assert!(p.told_abandoned && p.step == Step::Find && !p.dismissed);
        e.setup_note_abandoned().await;
        e.setup_dismiss().await.expect("dismissed");
        e.setup_abandon().await;
        e.friction_flush().await;
        let evs = e.inner.store.friction_since(Utc::now() - chrono::Duration::days(1)).await.expect("log");
        assert_eq!(evs.iter().filter(|x| x.kind == Kind::SetupAbandoned).count(), 1, "once, through every path");
        // A finished setup is never abandoned.
        p = saved_progress(Step::Done);
        assert!(!e.setup_tell_abandoned(&mut p));
    }

    /// The interleaving behind VER-F01 cannot be forced from outside (it sits between a waiter's last
    /// look and its claim), so the step that closes it is tested directly: a caller that has waited since
    /// before a result was recorded, and then wins a free slot, returns that result and runs no probe.
    #[tokio::test]
    async fn a_caller_that_wins_the_slot_after_a_result_was_recorded_returns_it_without_probing() {
        let (_home, e, exec) = home_with_a_written_starter(true).await;
        let recorded = e.agent_verification(Agent::Claude).await.expect("recorded");
        let waited_since = recorded.at - chrono::Duration::seconds(5);
        // No prober is installed: a second probe would start the real one on the stand-in tool and fail.
        let v = e.verify_agent_since(Agent::Claude, Starter::Owner, waited_since).await.expect("the recorded result");
        assert_eq!(v, recorded, "the result recorded meanwhile, not a new check");
        assert!(e.claim_verify(Agent::Claude).is_some(), "the slot was given back");
        // A result from before the wait does not stand in for a check.
        let later = recorded.at + chrono::Duration::seconds(5);
        assert!(e.recorded_since(Agent::Claude, later).await.is_none());
        assert!(exec.requests().is_empty());
    }
}
