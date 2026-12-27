//! `automations/<id>/automation.yaml`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{CheckSpec, check_regex, parse_cron};
use crate::enums::{AccessLevel, Agent, CatchUp, PathAccess, Policy};
use crate::slug;

/// The most days a day count in a definition may hold (ten years).
pub const MAX_DAYS: u32 = 3650;

/// The default time a run may take before it is stopped.
pub const DEFAULT_TIMEOUT_SECS: u64 = 2 * 60 * 60;
/// The shortest interval an event source may be polled at.
pub const MIN_POLL_SECS: u64 = 30;
/// The longest an event source may wait between polls (30 days): a typo with an
/// extra digit must not become a value that overflows the scheduler's clock
/// arithmetic (#40 Z2-F01).
pub const MAX_POLL_SECS: u64 = 30 * 24 * 3600;

/// One automation: when it runs, what it does, what it may touch and what it
/// may do on its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub trigger: TriggerSpec,
    /// Leave out to use the home's default AI tool (`default_agent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor: Option<ExecutorSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Parameters a manual run asks for.
    #[serde(default)]
    pub inputs: Vec<InputSpec>,
    /// The ordered steps the agent follows.
    #[serde(default)]
    pub steps: Vec<StepSpec>,
    /// A markdown file (relative to the automation folder) with the full runbook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runbook: Option<String>,
    #[serde(default)]
    pub capabilities: CapabilitiesSpec,
    /// Global skills by id. Local skills (in the automation's `skills/`) are
    /// always attached.
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub knowledge: Vec<String>,
    /// Global guidelines by id. Local guidelines are always attached.
    #[serde(default)]
    pub guidelines: Vec<String>,
    #[serde(default)]
    pub permissions: PermissionsSpec,
    /// Earned autopilot (#44), by action id: the undo window and the contract
    /// of an action whose `auto` policy the owner accepted. Without an entry an
    /// `auto` action goes as it always did.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub autopilot: BTreeMap<String, crate::autopilot::AutopilotSpec>,
    /// Send unless you stop it (#75), by action id: a waiting draft of an action with an entry goes out after its
    /// delay unless the owner stops it. The policy stays `approve`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub send_after: BTreeMap<String, crate::send_after::SendAfterSpec>,
    /// What to do for each kind of finding.
    #[serde(default)]
    pub on_finding: Vec<FindingRule>,
    /// Extra preflight checks beyond the ones derived from capabilities.
    #[serde(default)]
    pub health: Vec<CheckSpec>,
    /// What one case of work is, when it is done, and what happens in between.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<LifecycleSpec>,
    /// How long before a reported deadline an unfinished case or run gets a
    /// reminder (a notification and a required item). Default 6.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remind_before_hours: Option<u32>,
    /// What this automation may spend (#5); the home's caps apply too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<AutomationBudget>,
    /// Soft limits for a run's cost and time (#25): passing one only marks
    /// the run. The hard limits are `executor.max_budget_usd`,
    /// `budget.per_run_usd` and `timeout_secs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<LimitsSpec>,
    /// Shadow mode (#3): until this many of its runs had drafts the owner
    /// approved as written, an `auto` draft waits in the Inbox instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<u32>,
    /// What Hangar may suggest for it (#14 slice 13).
    #[serde(default, skip_serializing_if = "crate::analyse::AnalyseSpec::is_empty")]
    pub analyse: crate::analyse::AnalyseSpec,
    /// When its evals run (#3): only when asked (`manual`, the default), or
    /// once after each change to what its runs see (`on_change`).
    #[serde(default, skip_serializing_if = "EvalsMode::is_manual")]
    pub evals: EvalsMode,
}

crate::str_enum! {
    /// When an automation's evals run.
    #[derive(Default)]
    pub enum EvalsMode {
        #[default]
        Manual => "manual",
        OnChange => "on_change",
    }
}

impl EvalsMode {
    fn is_manual(&self) -> bool {
        *self == EvalsMode::Manual
    }
}

/// An automation's own spending cap, per calendar month, in USD.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationBudget {
    pub monthly_usd: f64,
}

/// The reminder lead time when an automation sets none.
pub const DEFAULT_REMIND_BEFORE_HOURS: u32 = 6;

fn enabled_default() -> bool {
    true
}

impl AutomationSpec {
    pub fn timeout_secs(&self) -> u64 {
        self.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS)
    }

    /// A soft limit as written and valid, in cents or seconds (#25).
    pub fn soft_limit(&self, kind: crate::limits::Kind) -> Option<u64> {
        self.limits.as_ref()?.of(kind)?.soft.as_ref().and_then(|v| kind.parse(v).ok())
    }

    /// Every problem in the spec itself (links to other definitions are checked
    /// by the registry).
    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        if self.name.trim().is_empty() {
            p.push("`name` is empty".into());
        }
        p.extend(crate::spec::settings::check_usd("budget.monthly_usd", self.budget.as_ref().map(|b| b.monthly_usd)));
        if let Some(n) = self.shadow
            && (n == 0 || n > 100)
        {
            p.push(format!("shadow: {n} must be between 1 and 100 runs"));
        }
        if self.timeout_secs == Some(0) {
            p.push("`timeout_secs` must be above 0".into());
        }
        if self.timeout_secs.is_some_and(|t| t > crate::limits::MAX_SECS) {
            p.push(format!("`timeout_secs` must be at most {}", crate::limits::MAX_SECS));
        }
        if let Some(l) = &self.limits {
            l.validate(&mut p);
        }
        for (action, a) in &self.autopilot {
            if let Err(e) = slug::validate(action) {
                p.push(format!("autopilot: {e}"));
            }
            p.extend(a.validate().into_iter().map(|m| format!("autopilot `{action}`: {m}")));
        }
        for (action, a) in &self.send_after {
            if let Err(e) = slug::validate(action) {
                p.push(format!("send_after: {e}"));
            }
            p.extend(a.validate().into_iter().map(|m| format!("send_after `{action}`: {m}")));
            if self.permissions.policy_for(action) != crate::enums::Policy::Approve {
                p.push(format!("send_after `{action}`: the action's policy must be approve (a delayed send is a step before auto)"));
            }
        }
        self.trigger.validate(&mut p);
        if let Some(e) = &self.executor {
            e.validate(&mut p);
        }
        let mut seen = std::collections::BTreeSet::new();
        for input in &self.inputs {
            if !seen.insert(input.name.as_str()) {
                p.push(format!("inputs: `{}` is declared twice", input.name));
            }
            if let Err(e) = slug::validate(&input.name) {
                p.push(format!("inputs: {e}"));
            }
            // A schedule or an event starts the run with no inputs (#88 R01-F004): one that must be given has nothing to give it.
            if input.required && input.default.is_none() && !matches!(self.trigger, TriggerSpec::Manual) {
                p.push(format!(
                    "inputs: `{}` is required but has no `default`, and a schedule or an event starts the run with no inputs",
                    input.name
                ));
            }
        }
        for (i, step) in self.steps.iter().enumerate() {
            if step.title.trim().is_empty() {
                p.push(format!("steps[{i}]: `title` is empty"));
            }
        }
        for (kind, ids) in [("skills", &self.skills), ("knowledge", &self.knowledge), ("guidelines", &self.guidelines)] {
            for id in ids {
                if let Err(e) = slug::validate(id) {
                    p.push(format!("{kind}: {e}"));
                }
            }
        }
        self.capabilities.validate(&mut p);
        for (i, check) in self.health.iter().enumerate() {
            check.validate(&format!("health[{i}]"), &mut p);
        }
        for (i, rule) in self.on_finding.iter().enumerate() {
            if rule.when.trim().is_empty() || rule.then.trim().is_empty() {
                p.push(format!("on_finding[{i}]: `when` and `then` are both required"));
            }
        }
        if let Some(l) = &self.lifecycle {
            l.validate(&self.trigger, &mut p);
        }
        if self.remind_before_hours == Some(0) {
            p.push("`remind_before_hours` must be above 0".into());
        }
        p
    }

    pub fn remind_before_hours(&self) -> u32 {
        self.remind_before_hours.unwrap_or(DEFAULT_REMIND_BEFORE_HOURS)
    }

    /// Field → regex rules whose matching event closes its case:
    /// `lifecycle.close`, or the older `trigger.closes_case`.
    pub fn close_rules(&self) -> &BTreeMap<String, String> {
        match (&self.lifecycle, &self.trigger) {
            (Some(LifecycleSpec::Case(c)), _) if !c.close.is_empty() => &c.close,
            (_, TriggerSpec::Event { closes_case, .. }) => closes_case,
            _ => &EMPTY_RULES,
        }
    }

    /// What a new event on an open case does.
    pub fn on_update(&self) -> OnUpdate {
        match &self.lifecycle {
            Some(LifecycleSpec::Case(c)) => c.on_update,
            Some(LifecycleSpec::Single) => OnUpdate::Ignore,
            None => OnUpdate::FollowUp,
        }
    }
}

static EMPTY_RULES: BTreeMap<String, String> = BTreeMap::new();

crate::str_enum! {
    /// What a new event on an open case does.
    #[derive(Default)]
    pub enum OnUpdate {
        /// Start a follow-up run that sees what earlier runs did.
        #[default]
        FollowUp => "follow_up",
        /// Nothing (the event is only recorded as seen).
        Ignore => "ignore",
    }
}

/// When one piece of work is done. `single`: each run is its own case, done
/// when the run ends. Otherwise a case opened by an event, followed across
/// runs until it is done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleSpec {
    Single,
    Case(CaseLifecycle),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseLifecycle {
    /// What one case is, in plain words ("a release vote thread on dev@").
    pub case: String,
    /// When it is done, in plain words. Every run is told this, and may close
    /// the case with a reason when it finds it done.
    pub done_when: String,
    /// Field → regex: a matching event closes the case (event triggers).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub close: BTreeMap<String, String>,
    #[serde(default)]
    pub on_update: OnUpdate,
    /// An active case untouched this long gets one "check on it" action item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_after_days: Option<u32>,
}

impl Serialize for LifecycleSpec {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            LifecycleSpec::Single => s.serialize_str("single"),
            LifecycleSpec::Case(c) => c.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for LifecycleSpec {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_norway::Value::deserialize(d)?;
        match &v {
            serde_norway::Value::String(w) if w == "single" => Ok(LifecycleSpec::Single),
            serde_norway::Value::String(w) => {
                Err(serde::de::Error::custom(format!("`lifecycle: {w}`: use `single`, or a block with case and done_when")))
            }
            _ => CaseLifecycle::deserialize(v).map(LifecycleSpec::Case).map_err(serde::de::Error::custom),
        }
    }
}

impl LifecycleSpec {
    fn validate(&self, trigger: &TriggerSpec, p: &mut Vec<String>) {
        let LifecycleSpec::Case(c) = self else { return };
        if c.case.trim().is_empty() || c.done_when.trim().is_empty() {
            p.push("lifecycle: `case` and `done_when` are both required (or `lifecycle: single`)".into());
        }
        for (field, re) in &c.close {
            check_regex(&format!("lifecycle.close.{field}"), re, p);
        }
        if c.stale_after_days == Some(0) {
            p.push("lifecycle: `stale_after_days` must be above 0".into());
        }
        if c.stale_after_days.is_some_and(|d| d > MAX_DAYS) {
            p.push(format!("lifecycle: `stale_after_days` must be at most {MAX_DAYS} (ten years)"));
        }
        match trigger {
            TriggerSpec::Event { closes_case, .. } => {
                if !closes_case.is_empty() && !c.close.is_empty() {
                    p.push("lifecycle.close and trigger.closes_case both say when a case closes; keep lifecycle.close".into());
                }
            }
            _ => {
                if !c.close.is_empty() || c.on_update != OnUpdate::FollowUp || c.stale_after_days.is_some() {
                    p.push(format!(
                        "lifecycle: `close`, `on_update` and `stale_after_days` need an event trigger (cases are opened by events); a {} automation uses `lifecycle: single`",
                        trigger.kind()
                    ));
                }
            }
        }
    }
}

/// When an automation runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TriggerSpec {
    /// Only when started by hand.
    #[default]
    Manual,
    /// On a cron schedule (five fields, local time).
    Schedule {
        cron: String,
        #[serde(default)]
        catch_up: CatchUp,
    },
    /// When an event source reports a new event.
    Event {
        source: EventSourceSpec,
        /// Field → regex; every one must match for the event to start a run.
        #[serde(default, rename = "match")]
        matches: BTreeMap<String, String>,
        /// Field → regex; a matching event closes its case instead of running.
        #[serde(default)]
        closes_case: BTreeMap<String, String>,
        /// What the very first poll does with the events it finds.
        #[serde(default)]
        first_poll: FirstPoll,
    },
}

impl TriggerSpec {
    pub fn kind(&self) -> &'static str {
        match self {
            TriggerSpec::Manual => "manual",
            TriggerSpec::Schedule { .. } => "schedule",
            TriggerSpec::Event { .. } => "event",
        }
    }

    fn validate(&self, p: &mut Vec<String>) {
        match self {
            TriggerSpec::Manual => {}
            TriggerSpec::Schedule { cron, .. } => {
                if let Err(e) = parse_cron(cron) {
                    p.push(format!("trigger: {e}"));
                }
            }
            TriggerSpec::Event { source, matches, closes_case, .. } => {
                source.validate(p);
                for (field, re) in matches {
                    check_regex(&format!("trigger.match.{field}"), re, p);
                }
                for (field, re) in closes_case {
                    check_regex(&format!("trigger.closes_case.{field}"), re, p);
                }
            }
        }
    }
}

crate::str_enum! {
    /// What the first poll of a new event trigger does with existing events.
    #[derive(Default)]
    pub enum FirstPoll {
        /// Remember them without running, so only new events start runs.
        #[default]
        Seed => "seed",
        /// Run for every matching event found.
        Run => "run",
    }
}

/// Where events come from. Tagged so new kinds of source can be added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EventSourceSpec {
    /// A program that prints one JSON event per line on stdout. Each event needs
    /// an `id`; `case`, `title` and `url` are optional; other fields are kept for
    /// `match` rules and the prompt. Paths are relative to the automation folder.
    Command {
        command: Vec<String>,
        #[serde(default = "poll_default")]
        interval_secs: u64,
    },
}

fn poll_default() -> u64 {
    600
}

impl EventSourceSpec {
    pub fn interval_secs(&self) -> u64 {
        match self {
            EventSourceSpec::Command { interval_secs, .. } => *interval_secs,
        }
    }

    fn validate(&self, p: &mut Vec<String>) {
        match self {
            EventSourceSpec::Command { command, interval_secs } => {
                if command.first().is_none_or(|c| c.trim().is_empty()) {
                    p.push("trigger.source: `command` needs a program".into());
                }
                if *interval_secs < MIN_POLL_SECS {
                    p.push(format!("trigger.source: `interval_secs` must be at least {MIN_POLL_SECS}"));
                }
                if *interval_secs > MAX_POLL_SECS {
                    p.push(format!("trigger.source: `interval_secs` must be at most {MAX_POLL_SECS} (30 days)"));
                }
            }
        }
    }
}

/// What carries out a run: an AI tool, or a program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExecutorSpec {
    /// Claude Code, headless, confined to the automation's capabilities.
    Claude {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        /// Stop the run when its API cost passes this many dollars.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_budget_usd: Option<f64>,
    },
    /// OpenAI Codex (`codex exec`), in its workspace-write sandbox.
    Codex {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
    },
    /// Google Antigravity (`agy -p`), in its terminal sandbox.
    Antigravity {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
    },
    /// A program. It gets the prompt on stdin and `HANGAR_RUN_DIR` in its
    /// environment, and reports its result by writing `result.json` there.
    Command { command: Vec<String> },
}

impl Default for ExecutorSpec {
    fn default() -> Self {
        ExecutorSpec::for_agent(Agent::Claude, None, None)
    }
}

impl ExecutorSpec {
    /// An AI tool with an optional model and effort.
    pub fn for_agent(agent: Agent, model: Option<String>, effort: Option<String>) -> Self {
        match agent {
            Agent::Claude => ExecutorSpec::Claude { model, effort, max_budget_usd: None },
            Agent::Codex => ExecutorSpec::Codex { model, effort },
            Agent::Antigravity => ExecutorSpec::Antigravity { model, effort },
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            ExecutorSpec::Command { .. } => "command",
            other => other.agent().map(Agent::as_str).unwrap_or("command"),
        }
    }

    /// The AI tool, or `None` for a command.
    pub fn agent(&self) -> Option<Agent> {
        match self {
            ExecutorSpec::Claude { .. } => Some(Agent::Claude),
            ExecutorSpec::Codex { .. } => Some(Agent::Codex),
            ExecutorSpec::Antigravity { .. } => Some(Agent::Antigravity),
            ExecutorSpec::Command { .. } => None,
        }
    }

    pub fn model(&self) -> Option<&str> {
        match self {
            ExecutorSpec::Claude { model, .. } | ExecutorSpec::Codex { model, .. } | ExecutorSpec::Antigravity { model, .. } => {
                model.as_deref()
            }
            ExecutorSpec::Command { .. } => None,
        }
    }

    pub fn effort(&self) -> Option<&str> {
        match self {
            ExecutorSpec::Claude { effort, .. } | ExecutorSpec::Codex { effort, .. } | ExecutorSpec::Antigravity { effort, .. } => {
                effort.as_deref()
            }
            ExecutorSpec::Command { .. } => None,
        }
    }

    /// A Claude Code run's own cost cap, if it has one.
    pub fn max_budget_usd(&self) -> Option<f64> {
        match self {
            ExecutorSpec::Claude { max_budget_usd, .. } => *max_budget_usd,
            _ => None,
        }
    }

    /// The same tool with `model` and `effort` filled from `defaults` where the
    /// definition leaves them out.
    pub fn with_defaults(&self, model: Option<&str>, effort: Option<&str>) -> Self {
        let Some(agent) = self.agent() else { return self.clone() };
        let budget = self.max_budget_usd();
        let mut out = ExecutorSpec::for_agent(agent, self.model().or(model).map(String::from), self.effort().or(effort).map(String::from));
        if let ExecutorSpec::Claude { max_budget_usd, .. } = &mut out {
            *max_budget_usd = budget;
        }
        out
    }

    /// The same executor with another model (the budget and effort kept).
    pub fn with_model(&self, model: Option<String>) -> Self {
        let mut out = self.clone();
        match &mut out {
            ExecutorSpec::Claude { model: m, .. } | ExecutorSpec::Codex { model: m, .. } | ExecutorSpec::Antigravity { model: m, .. } => {
                *m = model
            }
            ExecutorSpec::Command { .. } => {}
        }
        out
    }

    fn validate(&self, p: &mut Vec<String>) {
        if let ExecutorSpec::Claude { max_budget_usd: Some(b), .. } = self
            && (*b <= 0.0 || !b.is_finite())
        {
            p.push("executor: `max_budget_usd` must be a positive number".into());
        }
        if let (Some(agent), Some(e)) = (self.agent(), self.effort())
            && !agent.efforts().contains(&e)
        {
            p.push(format!("executor: {} has no effort `{e}` ({})", agent.name(), agent.efforts().join(", ")));
        }
        if let Some(m) = self.model()
            && let Some(why) = crate::outside::model_problem(m)
        {
            p.push(format!("executor: {why}"));
        }
        if let ExecutorSpec::Command { command } = self
            && command.first().is_none_or(|c| c.trim().is_empty())
        {
            p.push("executor: `command` needs a program".into());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepSpec {
    pub title: String,
    #[serde(default)]
    pub instructions: String,
}

/// What an automation may touch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct CapabilitiesSpec {
    /// Connector id → access level.
    #[serde(default)]
    pub connectors: BTreeMap<String, AccessLevel>,
    /// Local programs the agent may run.
    #[serde(default)]
    pub tools: Vec<ToolSpec>,
    /// Local path → access.
    #[serde(default)]
    pub paths: BTreeMap<String, PathAccess>,
    /// Hosts the agent may reach, or `any`.
    #[serde(default)]
    pub network: NetworkSpec,
    /// Secret paths (`hangar_core::secrets`) this automation's runs may read
    /// anyway, each named exactly. Always shown with a warning: a run that can
    /// read a credential can send it to any host it may reach.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<String>,
}

/// Network access: a list of hosts (each AI tool's sandbox allows only those),
/// or `any`, written out so unrestricted access is always a visible choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkSpec {
    Hosts(Vec<String>),
    Any,
}

impl Default for NetworkSpec {
    fn default() -> Self {
        NetworkSpec::Hosts(Vec::new())
    }
}

impl NetworkSpec {
    /// The listed hosts (empty for `any`).
    pub fn hosts(&self) -> &[String] {
        match self {
            NetworkSpec::Hosts(h) => h,
            NetworkSpec::Any => &[],
        }
    }

    pub fn is_any(&self) -> bool {
        matches!(self, NetworkSpec::Any)
    }
}

impl Serialize for NetworkSpec {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            NetworkSpec::Hosts(h) => h.serialize(s),
            NetworkSpec::Any => s.serialize_str("any"),
        }
    }
}

impl<'de> Deserialize<'de> for NetworkSpec {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Hosts(Vec<String>),
            Word(String),
        }
        match Raw::deserialize(d) {
            Ok(Raw::Hosts(h)) => Ok(NetworkSpec::Hosts(h)),
            Ok(Raw::Word(w)) if w == "any" => Ok(NetworkSpec::Any),
            _ => Err(serde::de::Error::custom("`network` is a list of hosts, or `any`")),
        }
    }
}

impl CapabilitiesSpec {
    fn validate(&self, p: &mut Vec<String>) {
        for id in self.connectors.keys() {
            if let Err(e) = slug::validate(id) {
                p.push(format!("capabilities.connectors: {e}"));
            }
        }
        for tool in &self.tools {
            let name = tool.name();
            // `*` is not a program: unrestricted access is never a wildcard.
            if !crate::names::is_program_name(name) {
                p.push(format!("capabilities.tools: `{name}` is not a program name"));
            }
            if matches!(tool, ToolSpec::Limited(l) if l.allow.is_empty()) {
                p.push(format!(
                    "capabilities.tools: `{name}` has an empty allow list, which allows everything; leave `allow` out or list the commands"
                ));
            }
            for a in tool.allow() {
                if a.trim().is_empty() || a.contains(['*', '(', ')', '\n', '\r']) {
                    p.push(format!("capabilities.tools: `{name}` allows `{a}`, which is not a subcommand"));
                }
            }
            if let Some(h) = tool.hangar() {
                p.extend(h.validate().into_iter().map(|m| format!("capabilities.{m}")));
            }
        }
        for path in self.paths.keys() {
            if path.trim().is_empty() {
                p.push("capabilities.paths: empty path".into());
            }
        }
        for host in self.network.hosts() {
            // `*`, `*.com` or `a.org,b.org` would widen it past what it reads:
            // all hosts are written `network: any`.
            if !crate::names::is_grantable_host(host) {
                p.push(format!(
                    "capabilities.network: `{host}` should be a host name like `example.org` (or `*.example.org`), not an address or `localhost`; for every host write `network: any`"
                ));
            }
        }
    }
}

/// A program the agent may run: a bare name allows every subcommand; the long
/// form limits it to listed subcommand prefixes; `run_by: hangar` makes it a
/// Hangar-run tool (`crate::hangar_tool`) the agent never runs itself. Every
/// form refuses unknown fields, so a typo is a load error and never falls back
/// to a grant of the whole program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ToolSpec {
    Hangar(crate::hangar_tool::HangarTool),
    Name(String),
    Limited(LimitedTool),
}

/// A program limited to listed subcommand prefixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitedTool {
    pub name: String,
    #[serde(default)]
    pub allow: Vec<String>,
}

impl ToolSpec {
    pub fn name(&self) -> &str {
        match self {
            ToolSpec::Name(n) | ToolSpec::Limited(LimitedTool { name: n, .. }) => n,
            ToolSpec::Hangar(h) => &h.name,
        }
    }
    /// Subcommand prefixes, or empty for "anything".
    pub fn allow(&self) -> &[String] {
        match self {
            ToolSpec::Name(_) | ToolSpec::Hangar(_) => &[],
            ToolSpec::Limited(l) => &l.allow,
        }
    }
    /// A Hangar-run tool: the run gets its commands, never the program.
    pub fn hangar(&self) -> Option<&crate::hangar_tool::HangarTool> {
        match self {
            ToolSpec::Hangar(h) => Some(h),
            _ => None,
        }
    }
}

/// Outward action id → policy, with a default for actions not listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PermissionsSpec {
    #[serde(default)]
    pub default: Policy,
    #[serde(flatten)]
    pub actions: BTreeMap<String, Policy>,
}

impl PermissionsSpec {
    /// The policy for an outward action.
    pub fn policy_for(&self, action: &str) -> Policy {
        self.actions.get(action).copied().unwrap_or(self.default)
    }
}

/// `limits:` (#25): soft limits for a run's cost and time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct LimitsSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<LimitSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<LimitSpec>,
}

/// One limit. `hard` is read only to say where the hard limit is set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct LimitSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soft: Option<crate::yaml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hard: Option<crate::yaml::Value>,
}

impl LimitsSpec {
    pub fn of(&self, kind: crate::limits::Kind) -> Option<&LimitSpec> {
        match kind {
            crate::limits::Kind::Cost => self.cost.as_ref(),
            crate::limits::Kind::Time => self.time.as_ref(),
        }
    }

    /// Only what the block says by itself: whether a soft limit sits below
    /// its hard one depends on the home and is a health warning, never a
    /// load problem (a soft limit must never stop runs).
    fn validate(&self, p: &mut Vec<String>) {
        for kind in crate::limits::Kind::ALL {
            let Some(l) = self.of(kind) else { continue };
            let at = format!("limits.{}", kind.key());
            if l.hard.is_some() {
                p.push(format!("{at}.hard: the hard limit is {}; `limits:` holds soft limits only", kind.hard_keys()));
            }
            match &l.soft {
                None => p.push(format!("{at} needs `soft`")),
                Some(v) => {
                    if let Err(e) = kind.parse(v) {
                        p.push(format!("{at}.soft {e}"));
                    }
                }
            }
        }
    }
}

/// "When <kind of finding>, then <what to do>". Given to the agent verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindingRule {
    pub when: String,
    pub then: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absurd_intervals_and_timeouts_are_problems() {
        // #40 Z2-F01: values that overflow clock arithmetic never load.
        for secs in [MAX_POLL_SECS + 1, i64::MAX as u64, u64::MAX] {
            let y = format!("name: A\ntrigger:\n  type: event\n  source: {{ type: command, command: [x], interval_secs: {secs} }}\n");
            let a: AutomationSpec = crate::yaml::from_str(&y).expect("parses");
            assert!(a.validate().iter().any(|p| p.contains("`interval_secs` must be at most")), "{secs}");
        }
        let ok = format!("name: A\ntrigger:\n  type: event\n  source: {{ type: command, command: [x], interval_secs: {MAX_POLL_SECS} }}\n");
        assert!(crate::yaml::from_str::<AutomationSpec>(&ok).expect("parses").validate().is_empty());
        for t in [crate::limits::MAX_SECS + 1, u64::MAX] {
            let a: AutomationSpec = crate::yaml::from_str(&format!("name: A\ntimeout_secs: {t}\n")).expect("parses");
            assert!(a.validate().iter().any(|p| p.contains("`timeout_secs` must be at most")), "{t}");
        }
    }

    #[test]
    fn shadow_and_evals_are_checked() {
        let a: AutomationSpec = crate::yaml::from_str("name: A\nshadow: 0\nevals: on_change\n").expect("parses");
        assert_eq!(a.evals, EvalsMode::OnChange);
        assert!(a.validate().iter().any(|p| p.contains("shadow: 0 must be between 1 and 100")));
        let b: AutomationSpec = crate::yaml::from_str("name: B\nshadow: 5\n").expect("parses");
        assert!(b.validate().is_empty() && b.evals == EvalsMode::Manual);
        assert!(crate::yaml::from_str::<AutomationSpec>("name: C\nevals: always\n").is_err());
    }
    use crate::yaml;

    const FULL: &str = r#"
name: Release vote
description: Test each release candidate.
tags: [release]
trigger:
  type: event
  source: { type: command, command: ["./poll.sh"], interval_secs: 300 }
  match: { title: '^\[VOTE\]' }
  closes_case: { title: '^\[RESULT\]' }
executor: { type: claude, effort: high, max_budget_usd: 5 }
inputs:
  - { name: rc, required: true, default: rc1, description: RC version }
steps:
  - title: Verify signatures
    instructions: Check every .asc file.
capabilities:
  connectors: { gmail: read }
  tools: [gpg, { name: gh, allow: ["pr view"] }]
  paths: { "~/work": write }
  network: [dist.example.org]
skills: [gpg-verify]
knowledge: [project-repo]
guidelines: [public-voice]
permissions: { default: approve, write-report: auto, vote-minus-one: never }
on_finding:
  - { when: no issues, then: Draft a +1 }
health:
  - { name: Keys imported, command: [gpg, --list-keys], remedy: Import KEYS }
"#;

    #[test]
    fn a_full_spec_parses_and_validates() {
        let spec: AutomationSpec = yaml::from_str(FULL).expect("parses");
        assert!(spec.validate().is_empty(), "{:?}", spec.validate());
        assert!(spec.enabled);
        assert_eq!(spec.trigger.kind(), "event");
        assert_eq!(spec.capabilities.tools[1].allow(), ["pr view"]);
        // A typo in the Hangar-run form is a load error, never a grant of the whole program.
        let typo =
            crate::yaml::from_str::<AutomationSpec>("name: X\ncapabilities:\n  tools:\n    - { name: gh, run_by: hangar, comands: [] }\n");
        assert!(typo.is_err(), "{typo:?}");
        let hangar: AutomationSpec = crate::yaml::from_str(
            "name: X\ncapabilities:\n  tools:\n    - { name: gh, run_by: hangar, commands: [{ id: pr_view, args: [pr, view, '{n}'], params: { n: int } }] }\n",
        )
        .expect("parses");
        assert!(hangar.capabilities.tools[0].hangar().is_some() && hangar.capabilities.tools[0].allow().is_empty());
        assert!(hangar.validate().is_empty(), "{:?}", hangar.validate());
        assert_eq!(spec.permissions.policy_for("write-report"), Policy::Auto);
        assert_eq!(spec.permissions.policy_for("vote-minus-one"), Policy::Never);
        assert_eq!(spec.permissions.policy_for("anything-else"), Policy::Approve);
    }

    #[test]
    fn a_minimal_spec_defaults_to_a_manual_claude_run() {
        let spec: AutomationSpec = yaml::from_str("name: Tiny").expect("parses");
        assert_eq!(spec.trigger, TriggerSpec::Manual);
        assert_eq!(spec.executor, None, "the home's default AI tool runs it");
        assert_eq!(spec.timeout_secs(), DEFAULT_TIMEOUT_SECS);
    }

    #[test]
    fn typos_are_refused_not_ignored() {
        let err = yaml::from_str::<AutomationSpec>("name: x\nskils: [a]").expect_err("unknown field");
        assert!(err.to_string().contains("skils"), "{err}");
        let err = yaml::from_str::<AutomationSpec>("name: x\ntrigger: { type: schedule, cronn: '* * * * *' }")
            .expect_err("unknown trigger field");
        assert!(err.to_string().contains("cronn"), "{err}");
    }

    #[test]
    fn validation_reports_every_problem() {
        let spec: AutomationSpec = yaml::from_str(
            r#"
name: " "
trigger: { type: schedule, cron: "nope" }
executor: { type: command, command: [] }
skills: [Bad/Id]
capabilities: { network: ["https://x.org"], tools: ["rm -rf"] }
inputs: [{ name: a }, { name: a }]
"#,
        )
        .expect("parses");
        let problems = spec.validate();
        for needle in ["name", "cron", "executor", "skills", "network", "tools", "twice"] {
            assert!(problems.iter().any(|p| p.contains(needle)), "missing {needle}: {problems:?}");
        }
    }

    #[test]
    fn executors_name_a_tool_with_its_own_options() {
        let spec: AutomationSpec = yaml::from_str("name: x\nexecutor: { type: codex, model: gpt-x, effort: high }").expect("parses");
        let e = spec.executor.expect("set");
        assert_eq!((e.kind(), e.agent(), e.model(), e.effort()), ("codex", Some(Agent::Codex), Some("gpt-x"), Some("high")));
        let err = yaml::from_str::<AutomationSpec>("name: x\nexecutor: { type: codex, max_budget_usd: 3 }").expect_err("Claude only");
        assert!(err.to_string().contains("max_budget_usd"), "{err}");
        let spec: AutomationSpec = yaml::from_str("name: x\nexecutor: { type: antigravity, effort: huge }").expect("parses");
        assert!(spec.validate().iter().any(|p| p.contains("huge")));
    }

    #[test]
    fn an_executor_model_cannot_be_taken_for_an_option() {
        // #40 DATA-F03
        let long = "a".repeat(81);
        for agent in ["claude", "codex", "antigravity"] {
            for bad in ["--settings=/tmp/x", "a b", long.as_str()] {
                let spec: AutomationSpec =
                    yaml::from_str(&format!("name: x\nexecutor: {{ type: {agent}, model: '{bad}' }}")).expect("parses");
                assert!(spec.validate().iter().any(|p| p.contains("is not a model name")), "{agent} {bad}");
            }
            let ok: AutomationSpec =
                yaml::from_str(&format!("name: x\nexecutor: {{ type: {agent}, model: claude-sonnet-4-5 }}")).expect("parses");
            assert!(ok.validate().is_empty(), "{:?}", ok.validate());
        }
    }

    #[test]
    fn network_is_hosts_or_any() {
        let spec: AutomationSpec = yaml::from_str("name: x\ncapabilities: { network: any }").expect("parses");
        assert!(spec.capabilities.network.is_any());
        let spec: AutomationSpec = yaml::from_str("name: x\ncapabilities: { network: [a.org] }").expect("parses");
        assert_eq!(spec.capabilities.network.hosts(), ["a.org"]);
        assert!(yaml::from_str::<AutomationSpec>("name: x\ncapabilities: { network: everything }").is_err());
        assert_eq!(serde_json::to_value(NetworkSpec::Any).expect("json"), serde_json::json!("any"));
        // #40 DATA-F02: a wildcard is never a way around writing `any`.
        for (caps, why) in [
            ("{ network: ['*'] }", "network"),
            ("{ network: ['*.com'] }", "network"),
            ("{ network: ['a.org,b.org'] }", "network"),
            // #88 R06-F002: an address is never a host to grant: loopback and the metadata address stay closed.
            ("{ network: ['127.0.0.1'] }", "network"),
            ("{ network: ['169.254.169.254'] }", "network"),
            ("{ network: ['*.127.0.0.1'] }", "network"),
            ("{ network: ['127.1'] }", "network"),
            ("{ network: ['localhost.localdomain'] }", "network"),
            ("{ network: ['*.localhost'] }", "network"),
            ("{ tools: ['*'] }", "tools"),
            ("{ tools: [{ name: gh, allow: ['*'] }] }", "subcommand"),
            ("{ tools: [{ name: gh, allow: [''] }] }", "subcommand"),
            ("{ tools: [{ name: gh, allow: [] }] }", "empty allow list"),
            ("{ tools: [{ name: gh }] }", "empty allow list"),
        ] {
            let spec: AutomationSpec = yaml::from_str(&format!("name: x\ncapabilities: {caps}")).expect("parses");
            assert!(spec.validate().iter().any(|p| p.contains(why)), "{caps}: {:?}", spec.validate());
        }
        let ok: AutomationSpec = yaml::from_str(
            "name: x\ncapabilities: { network: ['*.githubusercontent.com', pypi.org], tools: [git, { name: gh, allow: [pr view] }] }",
        )
        .expect("parses");
        assert!(ok.validate().is_empty(), "{:?}", ok.validate());
    }

    #[test]
    fn a_lifecycle_is_single_or_a_case_with_its_rules() {
        let spec: AutomationSpec = yaml::from_str("name: x\nlifecycle: single").expect("parses");
        assert_eq!(spec.lifecycle, Some(LifecycleSpec::Single));
        assert_eq!(spec.on_update(), OnUpdate::Ignore);
        let spec: AutomationSpec = yaml::from_str(
            "name: x\ntrigger: { type: event, source: { type: command, command: [a] } }\nlifecycle:\n  case: a thread\n  done_when: the result\n  close: { title: '^\\[RESULT' }\n  stale_after_days: 14\n",
        )
        .expect("parses");
        assert!(spec.validate().is_empty(), "{:?}", spec.validate());
        assert_eq!(spec.close_rules().get("title").map(String::as_str), Some("^\\[RESULT"));
        assert_eq!(spec.on_update(), OnUpdate::FollowUp);
        assert!(yaml::from_str::<AutomationSpec>("name: x\nlifecycle: forever").is_err());
        assert!(yaml::from_str::<AutomationSpec>("name: x\nlifecycle: { case: a, done_when: b, typo: 1 }").is_err());
    }

    #[test]
    fn lifecycle_rules_that_need_events_are_refused_elsewhere() {
        let spec: AutomationSpec =
            yaml::from_str("name: x\nlifecycle: { case: a PR, done_when: merged, close: { title: x }, stale_after_days: 0 }")
                .expect("parses");
        let p = spec.validate();
        assert!(p.iter().any(|m| m.contains("need an event trigger")), "{p:?}");
        assert!(p.iter().any(|m| m.contains("stale_after_days")), "{p:?}");
        let far: AutomationSpec =
            yaml::from_str("name: x\nlifecycle: { case: a PR, done_when: merged, stale_after_days: 4000000000 }").expect("parses");
        assert!(far.validate().iter().any(|m| m.contains("at most 3650")), "a count past the calendar is refused");
        let spec: AutomationSpec = yaml::from_str(
            "name: x\ntrigger: { type: event, source: { type: command, command: [a] }, closes_case: { title: a } }\nlifecycle: { case: c, done_when: d, close: { title: b } }",
        )
        .expect("parses");
        assert!(spec.validate().iter().any(|m| m.contains("both say")));
        let spec: AutomationSpec =
            yaml::from_str("name: x\ntrigger: { type: event, source: { type: command, command: [a] }, closes_case: { title: a } }")
                .expect("parses");
        assert_eq!(spec.close_rules().len(), 1, "closes_case still works");
    }

    #[test]
    fn event_sources_must_not_poll_too_often() {
        let spec: AutomationSpec =
            yaml::from_str("name: x\ntrigger: { type: event, source: { type: command, command: [a], interval_secs: 5 } }").expect("parses");
        assert!(spec.validate().iter().any(|p| p.contains("interval_secs")));
    }

    #[test]
    fn soft_limits_load_and_say_where_hard_ones_are() {
        let spec: AutomationSpec =
            crate::yaml::from_str("name: x\nlimits:\n  cost: { soft: 1.5 }\n  time: { soft: 20m }\n").expect("parses");
        assert!(spec.validate().is_empty(), "{:?}", spec.validate());
        assert_eq!(spec.soft_limit(crate::limits::Kind::Cost), Some(150));
        assert_eq!(spec.soft_limit(crate::limits::Kind::Time), Some(1200));
        let none: AutomationSpec = crate::yaml::from_str("name: x\n").expect("parses");
        assert_eq!(none.soft_limit(crate::limits::Kind::Cost), None);
        let bad: AutomationSpec = crate::yaml::from_str("name: x\nlimits:\n  cost: { soft: 0, hard: 3 }\n  time: {}\n").expect("parses");
        let p = bad.validate();
        assert!(p.iter().any(|m| m.starts_with("limits.cost.hard") && m.contains("executor.max_budget_usd")), "{p:?}");
        assert!(p.iter().any(|m| m == "limits.cost.soft must be above 0"), "{p:?}");
        assert!(p.iter().any(|m| m == "limits.time needs `soft`"), "{p:?}");
        assert!(crate::yaml::from_str::<AutomationSpec>("name: x\nlimits: { memory: { soft: 1 } }\n").is_err());
    }

    #[test]
    fn a_send_after_entry_needs_a_plain_action_a_delay_in_range_and_an_approve_policy() {
        let ok: AutomationSpec = crate::yaml::from_str("name: A\nsend_after: { note: { delay: 30m } }\n").expect("spec");
        assert!(ok.validate().is_empty(), "{:?}", ok.validate());
        let bad: AutomationSpec =
            crate::yaml::from_str("name: A\nsend_after: { 'No Good': { delay: 10s } }\npermissions: { 'No Good': auto }\n").expect("spec");
        let p = bad.validate();
        assert!(p.iter().any(|m| m.starts_with("send_after:")), "{p:?}");
        assert!(p.iter().any(|m| m.contains("delay: 10s must be between")), "{p:?}");
        assert!(p.iter().any(|m| m.contains("policy must be approve")), "{p:?}");
    }

    #[test]
    fn an_autopilot_entry_must_name_a_plain_action_and_have_a_window() {
        let ok: AutomationSpec = crate::yaml::from_str("name: A\nautopilot: { note: { undo_secs: 60 } }\n").expect("spec");
        assert!(ok.validate().is_empty());
        let bad: AutomationSpec = crate::yaml::from_str("name: A\nautopilot: { 'No Good': { undo_secs: 0 } }\n").expect("spec");
        let p = bad.validate();
        assert!(p.iter().any(|m| m.starts_with("autopilot:")) && p.iter().any(|m| m.contains("undo window")), "{p:?}");
    }

    /// #88 R01-F004: a schedule or an event starts a run with no inputs, so an input it must be given and that has no default
    /// is a definition problem, while a manual automation (the owner types it) is fine.
    #[test]
    fn a_required_input_without_a_default_needs_a_manual_trigger() {
        let inputs = "inputs: [{ name: rc, required: true }]";
        let manual: AutomationSpec = yaml::from_str(&format!("name: x\n{inputs}")).expect("parses");
        assert!(manual.validate().is_empty());
        for trigger in
            ["trigger: { type: schedule, cron: '0 * * * *' }", "trigger: { type: event, source: { type: command, command: [a] } }"]
        {
            let spec: AutomationSpec = yaml::from_str(&format!("name: x\n{inputs}\n{trigger}")).expect("parses");
            assert!(spec.validate().iter().any(|p| p.contains("`rc` is required but has no `default`")), "{trigger}");
            let with_default: AutomationSpec =
                yaml::from_str(&format!("name: x\ninputs: [{{ name: rc, required: true, default: main }}]\n{trigger}")).expect("parses");
            assert!(with_default.validate().is_empty(), "{trigger}");
        }
    }
}
