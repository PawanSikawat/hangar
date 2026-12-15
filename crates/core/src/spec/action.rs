//! `actions.yaml`: outward actions a draft can carry out once approved.
//!
//! Automations never send anything themselves. They propose drafts naming an
//! action; the automation's `permissions` decide whether the draft runs at once,
//! waits for approval, or is refused. The action itself is deterministic: either
//! you do it by hand (`manual`), or a program runs with the approved text.
//!
//! ```yaml
//! github-comment:
//!   name: Comment on a GitHub PR
//!   type: command
//!   command: [gh, pr, comment, "{target}", --body-file, "-"]
//!   stdin: body
//! dev-list-email:
//!   name: Email to the dev list
//!   type: manual
//! ```
//!
//! Command arguments may use `{target}`, `{subject}`, `{body}`, `{run_id}` and
//! `{draft_id}`; each placeholder becomes exactly one argument value (no shell).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The whole `actions.yaml` file.
pub type ActionsFile = BTreeMap<String, ActionSpec>;

/// Placeholders a command action may use.
pub const PLACEHOLDERS: &[&str] = &["target", "subject", "body", "run_id", "draft_id"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(flatten)]
    pub kind: ActionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ActionKind {
    /// You carry it out yourself; approving marks the draft as sent.
    Manual,
    /// A program carries it out.
    Command {
        command: Vec<String>,
        /// A draft field written to the program's stdin.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdin: Option<DraftField>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u64>,
    },
}

crate::str_enum! {
    pub enum DraftField {
        Body => "body",
        Subject => "subject",
        Target => "target",
    }
}

impl ActionSpec {
    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        if self.name.trim().is_empty() {
            p.push("`name` is empty".into());
        }
        if let ActionKind::Command { command, .. } = &self.kind {
            if command.first().is_none_or(|c| c.trim().is_empty()) {
                p.push("`command` needs a program".into());
            }
            for arg in command {
                for name in placeholders(arg) {
                    if !PLACEHOLDERS.contains(&name) {
                        p.push(format!("`{{{name}}}` is not a placeholder ({})", PLACEHOLDERS.join(", ")));
                    }
                }
            }
        }
        p
    }
}

/// The `{name}` placeholders in an argument.
pub fn placeholders(arg: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = arg;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) if after[..end].chars().all(|c| c.is_ascii_lowercase() || c == '_') && end > 0 => {
                out.push(&after[..end]);
                rest = &after[end + 1..];
            }
            _ => rest = after,
        }
    }
    out
}

/// Substitute placeholders in one argument. Unknown placeholders are left as is.
pub fn render_arg(arg: &str, values: &BTreeMap<&str, String>) -> String {
    let mut out = arg.to_string();
    for (k, v) in values {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yaml;

    #[test]
    fn both_kinds_parse() {
        let file: ActionsFile = yaml::from_str(
            "comment:\n  name: Comment\n  type: command\n  command: [gh, pr, comment, '{target}', --body-file, '-']\n  stdin: body\nmail:\n  name: Mail\n  type: manual\n",
        )
        .expect("parses");
        assert!(file.values().all(|a| a.validate().is_empty()));
        assert_eq!(file["mail"].kind, ActionKind::Manual);
        assert!(matches!(file["comment"].kind, ActionKind::Command { stdin: Some(DraftField::Body), .. }));
    }

    #[test]
    fn unknown_placeholders_are_reported() {
        let a: ActionSpec = yaml::from_str("name: x\ntype: command\ncommand: [x, '{token}']").expect("parses");
        assert!(a.validate().iter().any(|p| p.contains("{token}")));
    }

    #[test]
    fn placeholders_render_to_single_values() {
        let values = BTreeMap::from([("target", "#12".to_string()), ("subject", "a b; rm -rf /".to_string())]);
        assert_eq!(render_arg("pr-{target}", &values), "pr-#12");
        assert_eq!(render_arg("{subject}", &values), "a b; rm -rf /");
        assert_eq!(placeholders("{a}-{b_c} {X} {}"), vec!["a", "b_c"]);
    }
}
