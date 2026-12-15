//! `connectors.yaml`: the services automations may use, and what each access
//! level grants.
//!
//! ```yaml
//! gmail:
//!   name: Gmail
//!   levels:
//!     read:  [mcp__gmail__search_threads, mcp__gmail__get_thread]
//!     draft: [mcp__gmail__create_draft]
//!     write: [mcp__gmail__send_message]
//!   check: { name: Gmail reachable, command: [...], remedy: ... }
//! ```
//!
//! Level entries are Claude Code tool names or permission rules
//! (`Bash(gh pr view *)`). Levels are cumulative: an automation granted `write`
//! gets every tool listed under `read`, `draft` and `write`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::CheckSpec;
use crate::enums::AccessLevel;

/// The whole `connectors.yaml` file.
pub type ConnectorsFile = BTreeMap<String, ConnectorSpec>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub levels: BTreeMap<AccessLevel, Vec<String>>,
    /// How to tell the connector works. Without one, health reports "unverified".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<CheckSpec>,
    /// Hosts its tools reach (`api.github.com` for gh). An automation that
    /// grants the connector without them gets a health warning.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
}

impl ConnectorSpec {
    /// Every tool an automation granted `level` may use.
    pub fn tools_for(&self, level: AccessLevel) -> BTreeSet<String> {
        self.levels.iter().filter(|(l, _)| **l <= level).flat_map(|(_, tools)| tools.iter().cloned()).collect()
    }

    /// The highest level this connector defines.
    pub fn max_level(&self) -> Option<AccessLevel> {
        self.levels.keys().max().copied()
    }

    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        if self.name.trim().is_empty() {
            p.push("`name` is empty".into());
        }
        if self.levels.is_empty() {
            p.push("`levels` is empty; list the tools each access level grants".into());
        }
        for (level, tools) in &self.levels {
            if tools.iter().any(|t| t.trim().is_empty()) {
                p.push(format!("levels.{level}: empty tool name"));
            }
        }
        if let Some(c) = &self.check {
            c.validate("check", &mut p);
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yaml;

    #[test]
    fn levels_are_cumulative() {
        let file: ConnectorsFile =
            yaml::from_str("gmail:\n  name: Gmail\n  levels:\n    read: [search, get]\n    draft: [create_draft]\n    write: [send]\n")
                .expect("parses");
        let gmail = &file["gmail"];
        assert!(gmail.validate().is_empty());
        assert_eq!(gmail.tools_for(AccessLevel::Read), BTreeSet::from(["search".into(), "get".into()]));
        assert_eq!(gmail.tools_for(AccessLevel::Draft).len(), 3);
        assert!(gmail.tools_for(AccessLevel::Destructive).contains("send"));
        assert_eq!(gmail.max_level(), Some(AccessLevel::Write));
    }

    #[test]
    fn unknown_levels_are_refused() {
        assert!(yaml::from_str::<ConnectorsFile>("x:\n  name: X\n  levels:\n    admin: [a]\n").is_err());
    }
}
