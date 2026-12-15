//! `automations/<id>/automation.yaml`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{CheckSpec, check_regex, parse_cron};
use crate::enums::{AccessLevel, CatchUp, PathAccess, Policy};
use crate::slug;

/// The default time a run may take before it is stopped.
pub const DEFAULT_TIMEOUT_SECS: u64 = 2 * 60 * 60;
/// The shortest interval an event source may be polled at.
pub const MIN_POLL_SECS: u64 = 30;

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
    #[serde(default)]
    pub executor: ExecutorSpec,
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
    /// What to do for each kind of finding.
    #[serde(default)]
    pub on_finding: Vec<FindingRule>,
    /// Extra preflight checks beyond the ones derived from capabilities.
    #[serde(default)]
    pub health: Vec<CheckSpec>,
}

fn enabled_default() -> bool {
    true
}

impl AutomationSpec {
    pub fn timeout_secs(&self) -> u64 {
        self.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS)
    }

    /// Every problem in the spec itself (links to other definitions are checked
    /// by the registry).
    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        if self.name.trim().is_empty() {
            p.push("`name` is empty".into());
        }
        if self.timeout_secs == Some(0) {
            p.push("`timeout_secs` must be above 0".into());
        }
        self.trigger.validate(&mut p);
        self.executor.validate(&mut p);
        let mut seen = std::collections::BTreeSet::new();
        for input in &self.inputs {
            if !seen.insert(input.name.as_str()) {
                p.push(format!("inputs: `{}` is declared twice", input.name));
            }
            if let Err(e) = slug::validate(&input.name) {
                p.push(format!("inputs: {e}"));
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
        p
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
            }
        }
    }
}

/// What carries out a run.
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
    /// A program. It gets the prompt on stdin and `HANGAR_RUN_DIR` in its
    /// environment, and reports its result by writing `result.json` there.
    Command { command: Vec<String> },
}

impl Default for ExecutorSpec {
    fn default() -> Self {
        ExecutorSpec::Claude { model: None, effort: None, max_budget_usd: None }
    }
}

impl ExecutorSpec {
    pub fn kind(&self) -> &'static str {
        match self {
            ExecutorSpec::Claude { .. } => "claude",
            ExecutorSpec::Command { .. } => "command",
        }
    }

    fn validate(&self, p: &mut Vec<String>) {
        match self {
            ExecutorSpec::Claude { max_budget_usd, effort, .. } => {
                if max_budget_usd.is_some_and(|b| b <= 0.0 || !b.is_finite()) {
                    p.push("executor: `max_budget_usd` must be a positive number".into());
                }
                if let Some(e) = effort {
                    if !["low", "medium", "high", "xhigh", "max"].contains(&e.as_str()) {
                        p.push(format!("executor: unknown effort `{e}` (low, medium, high, xhigh, max)"));
                    }
                }
            }
            ExecutorSpec::Command { command } => {
                if command.first().is_none_or(|c| c.trim().is_empty()) {
                    p.push("executor: `command` needs a program".into());
                }
            }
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
    /// Hosts the agent may fetch from.
    #[serde(default)]
    pub network: Vec<String>,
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
            if name.is_empty() || name.contains(char::is_whitespace) || name.contains('/') {
                p.push(format!("capabilities.tools: `{name}` is not a program name"));
            }
        }
        for path in self.paths.keys() {
            if path.trim().is_empty() {
                p.push("capabilities.paths: empty path".into());
            }
        }
        for host in &self.network {
            if host.is_empty() || host.contains("://") || host.contains('/') {
                p.push(format!("capabilities.network: `{host}` should be a host name like `example.org`"));
            }
        }
    }
}

/// A program the agent may run: a bare name allows every subcommand; the long
/// form limits it to listed subcommand prefixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ToolSpec {
    Name(String),
    Limited {
        name: String,
        #[serde(default)]
        allow: Vec<String>,
    },
}

impl ToolSpec {
    pub fn name(&self) -> &str {
        match self {
            ToolSpec::Name(n) | ToolSpec::Limited { name: n, .. } => n,
        }
    }
    /// Subcommand prefixes, or empty for "anything".
    pub fn allow(&self) -> &[String] {
        match self {
            ToolSpec::Name(_) => &[],
            ToolSpec::Limited { allow, .. } => allow,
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
  - { name: rc, required: true, description: RC version }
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
        assert_eq!(spec.permissions.policy_for("write-report"), Policy::Auto);
        assert_eq!(spec.permissions.policy_for("vote-minus-one"), Policy::Never);
        assert_eq!(spec.permissions.policy_for("anything-else"), Policy::Approve);
    }

    #[test]
    fn a_minimal_spec_defaults_to_a_manual_claude_run() {
        let spec: AutomationSpec = yaml::from_str("name: Tiny").expect("parses");
        assert_eq!(spec.trigger, TriggerSpec::Manual);
        assert_eq!(spec.executor.kind(), "claude");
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
    fn event_sources_must_not_poll_too_often() {
        let spec: AutomationSpec =
            yaml::from_str("name: x\ntrigger: { type: event, source: { type: command, command: [a], interval_secs: 5 } }").expect("parses");
        assert!(spec.validate().iter().any(|p| p.contains("interval_secs")));
    }
}
