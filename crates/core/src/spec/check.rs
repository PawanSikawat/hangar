//! A health check expressed as a command.

use serde::{Deserialize, Serialize};

/// The default time a check command may take.
pub const DEFAULT_CHECK_TIMEOUT_SECS: u64 = 20;

/// A command whose exit status says whether something is healthy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckSpec {
    /// What is being checked, shown in the health view.
    pub name: String,
    /// Program and arguments; run without a shell. Exit 0 = healthy.
    pub command: Vec<String>,
    /// How to fix it when it fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// A failure only warns instead of blocking runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warn_only: bool,
}

impl CheckSpec {
    pub fn timeout_secs(&self) -> u64 {
        self.timeout_secs.unwrap_or(DEFAULT_CHECK_TIMEOUT_SECS)
    }

    pub(crate) fn validate(&self, field: &str, problems: &mut Vec<String>) {
        if self.name.trim().is_empty() {
            problems.push(format!("{field}: `name` is empty"));
        }
        if self.command.first().is_none_or(|p| p.trim().is_empty()) {
            problems.push(format!("{field}: `command` needs a program"));
        }
    }
}
