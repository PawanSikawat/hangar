//! `hangar.yaml`: app-wide settings. Every field has a default, so the file is
//! optional.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// Address the app listens on. Keep it on loopback.
    pub listen: String,
    /// Runs executing at once, across all automations.
    pub max_concurrent_runs: usize,
    /// The Claude Code binary.
    pub claude_binary: String,
    /// Model for triaging action items (Claude's default when unset).
    pub triage_model: Option<String>,
    /// macOS notifications for approvals and failed runs.
    pub notifications: bool,
    /// How often the scheduler wakes up.
    pub tick_secs: u64,
    /// Below this much free disk space in the home, health warns.
    pub min_free_disk_gb: u64,
    /// Read-only shell programs every Claude run may use, on top of an
    /// automation's own `tools`.
    pub baseline_tools: Vec<String>,
}

/// The default read-only shell programs.
pub const BASELINE_TOOLS: &[&str] =
    &["ls", "cat", "head", "tail", "wc", "grep", "rg", "find", "diff", "sort", "uniq", "pwd", "echo", "date", "which", "file", "shasum"];

impl Default for Settings {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:7878".into(),
            max_concurrent_runs: 2,
            claude_binary: "claude".into(),
            triage_model: None,
            notifications: true,
            tick_secs: 15,
            min_free_disk_gb: 5,
            baseline_tools: BASELINE_TOOLS.iter().map(|t| (*t).to_string()).collect(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        if self.max_concurrent_runs == 0 {
            p.push("`max_concurrent_runs` must be at least 1".into());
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
        if self.claude_binary.trim().is_empty() {
            p.push("`claude_binary` is empty".into());
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yaml;

    #[test]
    fn an_empty_file_is_all_defaults() {
        let s: Settings = yaml::from_str("{}").expect("parses");
        assert_eq!(s, Settings::default());
        assert!(s.validate().is_empty());
    }

    #[test]
    fn bad_values_are_reported() {
        let s: Settings = yaml::from_str("listen: nowhere\nmax_concurrent_runs: 0").expect("parses");
        assert_eq!(s.validate().len(), 2);
    }
}
