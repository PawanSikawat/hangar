//! `hangar.yaml`: app-wide settings. Every field has a default, so the file is
//! optional.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::enums::Agent;
use crate::spec::automation::ExecutorSpec;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// Address the app listens on. Keep it on loopback.
    pub listen: String,
    /// Runs executing at once, across all automations.
    pub max_concurrent_runs: usize,
    /// The AI tool for automations without an `executor:` and for triage.
    pub default_agent: Agent,
    /// Per-tool binary and default model and effort.
    pub agents: BTreeMap<Agent, AgentSettings>,
    /// Write missing descriptions (and refresh the ones Hangar wrote when a
    /// file changes) with the default AI tool.
    pub describe: crate::enums::DescribeMode,
    /// The Claude Code binary (older spelling of `agents.claude.binary`).
    pub claude_binary: String,
    /// The `curl` Hangar fetches `url` knowledge sources with (#15).
    pub curl_binary: String,
    /// The `gh` Hangar reads `github` knowledge sources with, as you (#15).
    pub gh_binary: String,
    /// Model for triaging action items (the default agent's model when unset).
    pub triage_model: Option<String>,
    /// macOS notifications for approvals and failed runs.
    pub notifications: bool,
    /// How often the scheduler wakes up.
    pub tick_secs: u64,
    /// Below this much free disk space in the home, health warns.
    pub min_free_disk_gb: u64,
    /// The most a finished run's workspace may hold, in GB (0: no cap). A run that leaves more has
    /// its largest files removed when it ends, and a re-run refuses to copy a larger one (#40 Y5-F05).
    pub max_workspace_gb: u64,
    /// Finished runs' workspaces older than this many days are removed (0: kept for good). The
    /// run's record, transcript and drafts stay.
    pub workspace_keep_days: u64,
    /// Shell programs every Claude Code run may use, on top of an
    /// automation's own `tools`: reading, plus basic file handling whose writes
    /// the sandbox keeps inside the run's folders. None of them can start
    /// another program.
    pub baseline_tools: Vec<String>,
    /// Variables from Hangar's environment an AI tool also gets, beyond the
    /// built-in list (`crate::secrets`): everything else is never passed on.
    pub pass_env: Vec<String>,
    /// Folders and files no run may read, on top of the built-in ones
    /// (`crate::secrets::SECRET_PATHS`), which cannot be removed.
    pub secret_paths_extra: Vec<String>,
    /// Spending caps for the whole home (#5).
    pub budget: HomeBudget,
    /// Record, on this machine only, how much effort Hangar asks of you (#41): kinds, ids,
    /// counts and durations, never text. Off records nothing new.
    pub friction_log: bool,
    /// The waits before each automatic retry of a run that failed for a passing reason (#73),
    /// in seconds: at most 2, so at most 2 retries. Empty turns automatic retries off.
    pub auto_retry_waits_secs: Vec<u64>,
    /// What Hangar may not suggest for the whole home (#76): `analyse: { skip: [alerts.digest, alerts.quiet] }`.
    #[serde(skip_serializing_if = "crate::analyse::AnalyseSpec::is_empty")]
    pub analyse: crate::analyse::AnalyseSpec,
    /// What a run may read (#69): `open` (anything not denied, the default) or `granted` (its workspace, its
    /// grants and what its tool needs). Left out of the file and of the print's settings hash while it is `open`,
    /// so a home that never sets it is byte-for-byte what it was.
    #[serde(skip_serializing_if = "crate::enums::Reads::is_open")]
    pub reads: crate::enums::Reads,
    /// The menu bar app's global capture shortcut (#91): modifiers and a key joined by `+` (`ctrl+option+h`), or `off`.
    /// Left out of the file while it is the default, and never part of the print's settings hash (it decides nothing a
    /// run does).
    #[serde(skip_serializing_if = "is_default_hotkey")]
    pub capture_hotkey: String,
}

/// The shortcut the menu bar app registers unless `capture_hotkey` says otherwise.
pub const DEFAULT_CAPTURE_HOTKEY: &str = "ctrl+option+h";

fn is_default_hotkey(h: &String) -> bool {
    h == DEFAULT_CAPTURE_HOTKEY
}

/// What is wrong with a `capture_hotkey`, or `None` when it is `off` or valid: modifiers from `cmd`, `ctrl`, `option`
/// and `shift` (at least one of the first three, so a plain letter never becomes global), then one key: `a` to `z`,
/// `0` to `9`, `space` or `f1` to `f20`. Lower case, each part once.
pub fn hotkey_problem(h: &str) -> Option<String> {
    if h == "off" {
        return None;
    }
    let bad = |why: &str| Some(format!("`capture_hotkey` `{h}`: {why} (for example `ctrl+option+h`, or `off`)"));
    let parts: Vec<&str> = h.split('+').collect();
    let (key, mods) = parts.split_last().map_or(("", &[][..]), |(k, m)| (*k, m));
    let named_key = key == "space"
        || (key.len() == 1 && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
        || key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=20).contains(&n) && n.to_string() == key[1..]);
    if !named_key {
        return bad("the last part must be one key: a to z, 0 to 9, space or f1 to f20, in lower case");
    }
    if let Some(m) = mods.iter().find(|m| !matches!(**m, "cmd" | "ctrl" | "option" | "shift")) {
        return bad(&format!("`{m}` is not a modifier: use cmd, ctrl, option or shift"));
    }
    if (1..mods.len()).any(|i| mods[..i].contains(&mods[i])) {
        return bad("a modifier is named twice");
    }
    if !mods.iter().any(|m| matches!(*m, "cmd" | "ctrl" | "option")) {
        return bad("it needs cmd, ctrl or option too, or it would catch every press of that key");
    }
    None
}

/// What the whole home may spend. Caps are in USD: tokens are not
/// comparable across AI tools, so they are shown but never capped.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HomeBudget {
    /// Every AI-tool call Hangar makes, per calendar month (local time).
    pub monthly_usd: Option<f64>,
    /// The default per-run cap for Claude Code runs without their own `max_budget_usd`.
    pub per_run_usd: Option<f64>,
}

/// A positive, finite amount, or a problem naming the field.
pub fn check_usd(field: &str, v: Option<f64>) -> Option<String> {
    v.filter(|v| !(v.is_finite() && *v > 0.0)).map(|_| format!("`{field}` must be a positive amount in USD"))
}

/// The default read-only shell programs.
/// The default baseline programs. Never add one that can start another
/// program (`awk`, `sed`, `xargs`, `env`, a shell or an interpreter): that would
/// undo the automation's list of allowed programs.
/// The largest `max_workspace_gb` (100 TB): above that it is no cap at all.
pub const MAX_WORKSPACE_GB: u64 = 100_000;

/// The most automatic retries of one failed run (#73).
pub const MAX_AUTO_RETRIES: usize = 2;

pub const BASELINE_TOOLS: &[&str] = &[
    "ls", "cat", "head", "tail", "wc", "grep", "rg", "find", "diff", "sort", "uniq", "pwd", "echo", "date", "which", "file", "shasum",
    "cd", "mkdir", "cp", "mv", "touch", "tee", "printf", "test", "tr", "cut", "basename", "dirname", "realpath",
];

impl Default for Settings {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:7878".into(),
            max_concurrent_runs: 2,
            default_agent: Agent::Claude,
            agents: BTreeMap::new(),
            describe: crate::enums::DescribeMode::Auto,
            claude_binary: "claude".into(),
            curl_binary: "curl".into(),
            gh_binary: "gh".into(),
            triage_model: None,
            notifications: true,
            tick_secs: 15,
            min_free_disk_gb: 5,
            max_workspace_gb: 5,
            workspace_keep_days: 0,
            baseline_tools: BASELINE_TOOLS.iter().map(|t| (*t).to_string()).collect(),
            pass_env: vec![],
            secret_paths_extra: vec![],
            budget: HomeBudget::default(),
            friction_log: true,
            auto_retry_waits_secs: vec![5 * 60, 30 * 60],
            analyse: crate::analyse::AnalyseSpec::default(),
            reads: crate::enums::Reads::Open,
            capture_hotkey: DEFAULT_CAPTURE_HOTKEY.into(),
        }
    }
}

impl Settings {
    /// `max_workspace_gb` in bytes, or `None` when it is 0 (no cap).
    pub fn workspace_cap_bytes(&self) -> Option<u64> {
        (self.max_workspace_gb > 0).then(|| self.max_workspace_gb.saturating_mul(1 << 30))
    }

    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        p.extend(check_usd("budget.monthly_usd", self.budget.monthly_usd));
        p.extend(check_usd("budget.per_run_usd", self.budget.per_run_usd));
        if self.max_concurrent_runs == 0 {
            p.push("`max_concurrent_runs` must be at least 1".into());
        }
        if self.workspace_keep_days > u64::from(super::automation::MAX_DAYS) {
            p.push(format!("`workspace_keep_days` must be at most {} (ten years), or 0 to keep workspaces", super::automation::MAX_DAYS));
        }
        if self.max_workspace_gb > MAX_WORKSPACE_GB {
            p.push(format!("`max_workspace_gb` must be at most {MAX_WORKSPACE_GB}, or 0 for no cap"));
        }
        p.extend(hotkey_problem(&self.capture_hotkey));
        for v in &self.pass_env {
            if v.is_empty() || !v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                p.push(format!("`pass_env`: `{v}` is not a variable name"));
            }
        }
        if self.auto_retry_waits_secs.len() > MAX_AUTO_RETRIES || self.auto_retry_waits_secs.iter().any(|w| !(1..=86_400).contains(w)) {
            p.push(format!(
                "`auto_retry_waits_secs` must hold at most {MAX_AUTO_RETRIES} waits of 1 to 86400 seconds (empty: no automatic retries)"
            ));
        }
        if !(1..=3600).contains(&self.tick_secs) {
            p.push("`tick_secs` must be between 1 and 3600".into());
        }
        if self.listen.parse::<std::net::SocketAddr>().is_err() {
            p.push(format!("`listen` is not an address like 127.0.0.1:7878: `{}`", self.listen));
        }
        if let Some(bad) = self.baseline_tools.iter().find(|t| t.is_empty() || t.contains(char::is_whitespace)) {
            p.push(format!("`baseline_tools`: `{bad}` is not a program name"));
        }
        if let Some(why) = self.triage_model.as_deref().and_then(crate::outside::model_problem) {
            p.push(format!("`triage_model`: {why}"));
        }
        if self.claude_binary.trim().is_empty() {
            p.push("`claude_binary` is empty".into());
        }
        for (agent, a) in &self.agents {
            if a.binary.as_deref().is_some_and(|b| b.trim().is_empty()) {
                p.push(format!("`agents.{agent}.binary` is empty"));
            }
            if let Some(why) = a.model.as_deref().and_then(crate::outside::model_problem) {
                p.push(format!("`agents.{agent}.model`: {why}"));
            }
            if let Some(e) = &a.effort
                && !agent.efforts().contains(&e.as_str())
            {
                p.push(format!("`agents.{agent}.effort`: unknown effort `{e}` ({})", agent.efforts().join(", ")));
            }
        }
        p
    }

    /// The program an AI tool is started with.
    pub fn binary(&self, agent: Agent) -> String {
        if let Some(b) = self.agents.get(&agent).and_then(|a| a.binary.clone()) {
            return b;
        }
        match agent {
            Agent::Claude => self.claude_binary.clone(),
            other => other.default_binary().into(),
        }
    }

    /// Whether Hangar verifies a new version of the tool by itself (`agents.<tool>.auto_verify`, on by default).
    pub fn auto_verify(&self, agent: Agent) -> bool {
        self.agents.get(&agent).and_then(|a| a.auto_verify).unwrap_or(true)
    }

    /// The tool's default model and effort from `agents:`.
    pub fn agent(&self, agent: Agent) -> AgentSettings {
        self.agents.get(&agent).cloned().unwrap_or_default()
    }

    /// The executor for an automation that names none: the default agent.
    pub fn default_executor(&self) -> ExecutorSpec {
        ExecutorSpec::for_agent(self.default_agent, None, None)
    }

    /// `spec` with the tool's default model and effort filled in.
    pub fn complete(&self, spec: &ExecutorSpec) -> ExecutorSpec {
        match spec.agent() {
            Some(a) => {
                let d = self.agent(a);
                spec.with_defaults(d.model.as_deref(), d.effort.as_deref())
            }
            None => spec.clone(),
        }
    }
}

/// One AI tool's settings in `hangar.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Run Verify safety by itself when the tool's version changes (#42). On unless `false`:
    /// off keeps the button as the only way to verify.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_verify: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_counts_and_the_workspace_cap_are_bounded() {
        // #40 Y5-F05 review: an unbounded count panicked the scheduler's date arithmetic.
        let s = Settings { workspace_keep_days: 3651, max_workspace_gb: 100_001, ..Settings::default() };
        let p = s.validate().join("\n");
        assert!(p.contains("`workspace_keep_days` must be at most 3650") && p.contains("`max_workspace_gb` must be at most 100000"), "{p}");
        assert!(Settings { workspace_keep_days: 3650, max_workspace_gb: 0, ..Settings::default() }.validate().is_empty());
    }
    use crate::yaml;

    #[test]
    fn an_empty_file_is_all_defaults() {
        let s: Settings = yaml::from_str("{}").expect("parses");
        assert_eq!(s, Settings::default());
        assert!(s.validate().is_empty());
    }

    #[test]
    fn agents_have_binaries_defaults_and_a_default_tool() {
        let s: Settings = yaml::from_str(
            "default_agent: codex\nclaude_binary: /opt/claude\nagents:\n  codex: { model: gpt-x, effort: high }\n  antigravity: { binary: /bin/agy2 }\n",
        )
        .expect("parses");
        assert!(s.validate().is_empty(), "{:?}", s.validate());
        assert_eq!(s.binary(Agent::Claude), "/opt/claude");
        assert_eq!(s.binary(Agent::Codex), "codex");
        assert_eq!(s.binary(Agent::Antigravity), "/bin/agy2");
        assert_eq!(s.default_executor(), ExecutorSpec::Codex { model: None, effort: None });
        let done = s.complete(&ExecutorSpec::Codex { model: None, effort: Some("low".into()) });
        assert_eq!(done, ExecutorSpec::Codex { model: Some("gpt-x".into()), effort: Some("low".into()) });
        let bad: Settings = yaml::from_str("agents:\n  codex: { effort: huge }\n").expect("parses");
        assert_eq!(bad.validate().len(), 1);
        assert!(yaml::from_str::<Settings>("agents:\n  cursor: {}\n").is_err(), "unknown tools are refused");
        // #42: Verify safety runs itself for a new version unless a tool says otherwise.
        assert!(s.auto_verify(Agent::Claude) && s.auto_verify(Agent::Codex));
        let off: Settings = yaml::from_str("agents:\n  codex: { auto_verify: false }\n").expect("parses");
        assert!(!off.auto_verify(Agent::Codex) && off.auto_verify(Agent::Antigravity));
        assert!(yaml::from_str::<Settings>("agents:\n  codex: { auto_verify: sometimes }\n").is_err(), "a yes or no");
    }

    #[test]
    fn a_model_in_settings_cannot_be_taken_for_an_option() {
        // #40 DATA-F03
        let long = "a".repeat(81);
        for bad in ["--permission-mode=bypassPermissions", "a b", long.as_str()] {
            let s: Settings =
                yaml::from_str(&format!("triage_model: '{bad}'\nagents:\n  claude: {{ model: '{bad}' }}\n  codex: {{ model: '{bad}' }}\n"))
                    .expect("parses");
            let p = s.validate();
            assert_eq!(p.len(), 3, "{bad}: {p:?}");
            assert!(p.iter().any(|m| m.starts_with("`triage_model`")) && p.iter().any(|m| m.starts_with("`agents.codex.model`")), "{p:?}");
        }
        let ok: Settings = yaml::from_str("triage_model: sonnet\nagents:\n  claude: { model: claude-sonnet-4-5 }\n").expect("parses");
        assert!(ok.validate().is_empty(), "{:?}", ok.validate());
    }

    #[test]
    fn automatic_retries_are_two_at_most_and_can_be_switched_off() {
        // #73
        let s = Settings::default();
        assert_eq!(s.auto_retry_waits_secs, [300, 1800]);
        assert!(s.validate().is_empty());
        for ok in ["[]", "[1]", "[60, 86400]"] {
            let s: Settings = yaml::from_str(&format!("auto_retry_waits_secs: {ok}")).expect("parses");
            assert!(s.validate().is_empty(), "{ok}: {:?}", s.validate());
        }
        for bad in ["[1, 2, 3]", "[0]", "[86401]"] {
            let s: Settings = yaml::from_str(&format!("auto_retry_waits_secs: {bad}")).expect("parses");
            assert_eq!(s.validate().len(), 1, "{bad}");
        }
    }

    #[test]
    fn the_capture_hotkey_is_modifiers_and_a_key_or_off_and_is_left_out_of_the_file_until_set() {
        // #91
        let s = Settings::default();
        assert_eq!(s.capture_hotkey, "ctrl+option+h");
        assert!(s.validate().is_empty());
        assert!(!serde_json::to_string(&s).expect("json").contains("capture_hotkey"), "the default is not written");
        let set: Settings = yaml::from_str("capture_hotkey: cmd+shift+f12").expect("parses");
        assert!(set.validate().is_empty() && serde_json::to_string(&set).expect("json").contains("cmd+shift+f12"));
        for ok in ["off", "ctrl+option+h", "cmd+space", "ctrl+shift+0", "option+f1", "cmd+option+ctrl+shift+f20", "cmd+z", "ctrl+f"] {
            assert_eq!(hotkey_problem(ok), None, "{ok}");
        }
        for bad in [
            "",
            "h",
            "shift+h",
            "ctrl+",
            "+h",
            "ctrl+ctrl+h",
            "ctrl+hh",
            "ctrl+H",
            "Ctrl+h",
            "alt+h",
            "ctrl+f21",
            "ctrl+f0",
            "ctrl+f01",
            "ctrl + h",
            "ctrl+option",
            "ctrl+;",
            "OFF",
            "ctrl+é",
            "cmd+shift+cmd+a",
        ] {
            let why = hotkey_problem(bad).unwrap_or_else(|| panic!("`{bad}` should be refused"));
            assert!(why.starts_with("`capture_hotkey`") && why.contains("ctrl+option+h"), "{why}");
        }
        let bad: Settings = yaml::from_str("capture_hotkey: h").expect("parses");
        assert_eq!(bad.validate().len(), 1);
    }

    #[test]
    fn bad_values_are_reported() {
        let s: Settings = yaml::from_str("listen: nowhere\nmax_concurrent_runs: 0").expect("parses");
        assert_eq!(s.validate().len(), 2);
    }
}
