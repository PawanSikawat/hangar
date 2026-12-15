//! Turn an automation's capabilities into what Claude Code may do.
//!
//! This is where "permissions are hard, guidelines are soft" is enforced:
//! anything not granted here is denied by Claude Code itself, whatever the
//! prompt says. The output is a Claude Code settings object (`permissions.allow`
//! / `permissions.deny`) plus the directories the run may access.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use hangar_core::enums::PathAccess;
use hangar_core::registry::Resolved;
use serde_json::{Value, json};

/// Claude Code tools every run may use: reading, searching, planning, skills.
/// File access is still limited to the run's directories.
pub const ALWAYS_ALLOWED: &[&str] = &["Read", "Glob", "Grep", "TodoWrite", "Skill"];

/// What a run may do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Confinement {
    pub allow: BTreeSet<String>,
    pub deny: BTreeSet<String>,
    /// Directories beyond the run's workspace.
    pub add_dirs: Vec<PathBuf>,
}

impl Confinement {
    /// The `--settings` JSON for Claude Code.
    pub fn settings_json(&self) -> Value {
        json!({ "permissions": { "allow": self.allow, "deny": self.deny } })
    }
}

/// A shell program's permission rules (`Bash(gpg)`, `Bash(gpg *)`, or one per
/// allowed subcommand prefix).
fn bash_rules(name: &str, allow: &[String]) -> Vec<String> {
    if allow.is_empty() {
        vec![format!("Bash({name})"), format!("Bash({name} *)")]
    } else {
        allow.iter().map(|sub| format!("Bash({name} {} *)", sub.trim())).collect()
    }
}

/// An absolute-path permission pattern (`//abs/path/**`).
fn path_pattern(path: &Path) -> String {
    format!("/{}/**", path.display())
}

/// Confinement for a resolved automation. `base` resolves relative paths;
/// `baseline` is the read-only shell programs every run gets.
pub fn confine(r: &Resolved<'_>, baseline: &[String]) -> Confinement {
    let caps = &r.automation.spec.capabilities;
    let mut c = Confinement::default();
    c.allow.extend(ALWAYS_ALLOWED.iter().map(|t| (*t).to_string()));
    // Writing is confined to the workspace and granted paths by Claude Code's
    // working-directory rules; read-only paths are denied explicitly below.
    c.allow.insert("Edit".into());
    c.allow.insert("Write".into());
    for t in baseline {
        c.allow.extend(bash_rules(t, &[]));
    }
    for tool in &caps.tools {
        c.allow.extend(bash_rules(tool.name(), tool.allow()));
    }
    for host in &caps.network {
        c.allow.insert(format!("WebFetch(domain:{host})"));
    }
    for grant in &r.connectors {
        c.allow.extend(grant.tools.iter().cloned());
    }
    let base = &r.automation.dir;
    for (raw, access) in &caps.paths {
        let p = hangar_core::paths::resolve(raw, base);
        if *access == PathAccess::Read {
            c.deny.insert(format!("Edit({})", path_pattern(&p)));
            c.deny.insert(format!("Write({})", path_pattern(&p)));
        }
        c.add_dirs.push(p);
    }
    for k in &r.knowledge {
        for src in &k.spec.sources {
            if let Some(path) = src.path() {
                let p = hangar_core::paths::resolve(path, &k.dir);
                c.deny.insert(format!("Edit({})", path_pattern(&p)));
                c.deny.insert(format!("Write({})", path_pattern(&p)));
                if !c.add_dirs.contains(&p) {
                    c.add_dirs.push(p);
                }
            } else if let hangar_core::spec::knowledge::SourceSpec::Url { url } = src {
                if let Some(host) = url.split("://").nth(1).and_then(|r| r.split('/').next()) {
                    c.allow.insert(format!("WebFetch(domain:{host})"));
                }
            }
        }
    }
    // An explicit deny always wins over an allow, so never deny what is granted.
    c.deny.retain(|d| !c.allow.contains(d));
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use hangar_core::Registry;
    use std::fs;

    fn registry(automation: &str) -> (tempfile::TempDir, Registry) {
        let t = tempfile::tempdir().expect("tempdir");
        let w = |rel: &str, text: &str| {
            let p = t.path().join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            fs::write(p, text).expect("write");
        };
        w("connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__gmail__search]\n    write: [mcp__gmail__send]\n");
        w(
            "knowledge/repo/knowledge.yaml",
            "name: Repo\nsources:\n  - { type: git, path: /src/repo }\n  - { type: url, url: https://docs.example.org/x }\n",
        );
        w("automations/a/automation.yaml", automation);
        let reg = Registry::load(t.path());
        assert!(reg.problems.is_empty(), "{:#?}", reg.problems);
        (t, reg)
    }

    #[test]
    fn capabilities_become_permission_rules() {
        let (_t, reg) = registry(
            "name: A\nknowledge: [repo]\ncapabilities:\n  connectors: { gmail: read }\n  tools: [gpg, { name: gh, allow: [pr view, api] }]\n  paths: { /work: write, /ref: read }\n  network: [pypi.org]\n",
        );
        let c = confine(&reg.resolve("a").expect("resolves"), &["ls".into()]);
        for rule in [
            "Read",
            "Skill",
            "Bash(ls *)",
            "Bash(gpg)",
            "Bash(gpg *)",
            "Bash(gh pr view *)",
            "Bash(gh api *)",
            "WebFetch(domain:pypi.org)",
            "WebFetch(domain:docs.example.org)",
            "mcp__gmail__search",
        ] {
            assert!(c.allow.contains(rule), "missing {rule}: {:?}", c.allow);
        }
        assert!(!c.allow.contains("mcp__gmail__send"), "write level was not granted");
        assert!(!c.allow.contains("Bash(gh *)"), "gh is limited to its subcommands");
        assert!(c.deny.contains("Edit(//ref/**)") && c.deny.contains("Write(//src/repo/**)"));
        assert!(!c.deny.iter().any(|d| d.contains("/work")));
        assert_eq!(c.add_dirs, [PathBuf::from("/ref"), PathBuf::from("/work"), PathBuf::from("/src/repo")]);
        let s = c.settings_json();
        assert!(s["permissions"]["allow"].as_array().is_some_and(|a| !a.is_empty()));
    }

    #[test]
    fn an_automation_with_no_capabilities_gets_only_the_basics() {
        let (_t, reg) = registry("name: A\n");
        let c = confine(&reg.resolve("a").expect("resolves"), &[]);
        let expected: BTreeSet<String> = ALWAYS_ALLOWED.iter().chain(&["Edit", "Write"]).map(|s| (*s).to_string()).collect();
        assert_eq!(c.allow, expected);
        assert!(c.deny.is_empty() && c.add_dirs.is_empty());
    }
}
