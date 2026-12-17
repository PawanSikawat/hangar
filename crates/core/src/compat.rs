//! Which AI tools can run an automation.
//!
//! Each tool enforces a different part of an automation's grants (see
//! `docs/definitions.md`, "AI tools"). Codex and Antigravity confine writes and
//! network in an OS sandbox but cannot limit which programs run, so anything
//! that relies on a program or tool limit is Claude-only:
//!
//! - **connectors**: their grants are Claude Code tool rules (MCP tools, or
//!   `Bash(gh pr view *)`-style limits);
//! - **limited tool grants** (`{ name: gh, allow: [pr view] }`): elsewhere `gh`
//!   could run any subcommand.
//!
//! A run is refused on a tool that cannot enforce its automation; it never
//! runs with less confinement than the definition asks for.

use crate::enums::Agent;
use crate::registry::Resolved;

/// Why `agent` cannot run the automation; empty when it can.
pub fn incompatibilities(r: &Resolved<'_>, agent: Agent) -> Vec<String> {
    if agent == Agent::Claude {
        return Vec::new();
    }
    let name = agent.name();
    let mut out = Vec::new();
    let connectors: Vec<&str> = r.connectors.iter().map(|g| g.id).collect();
    if !connectors.is_empty() {
        out.push(format!(
            "needs the {} connector{}, which only Claude Code can confine",
            connectors.join(", "),
            if connectors.len() == 1 { "" } else { "s" }
        ));
    }
    let run_by_hangar: Vec<&str> = r.automation.spec.capabilities.tools.iter().filter(|t| t.hangar().is_some()).map(|t| t.name()).collect();
    if agent == Agent::Antigravity && !run_by_hangar.is_empty() {
        out.push(format!("has Hangar-run tools ({}); only Claude Code and Codex can call them (checked)", run_by_hangar.join(", ")));
    }
    let lookup: Vec<&str> = r.knowledge.iter().filter(|k| k.spec.access.lookup()).map(|k| k.id.as_str()).collect();
    if agent == Agent::Antigravity && !lookup.is_empty() {
        out.push(format!(
            "looks up the knowledge pack{} {} through Hangar's tool; only Claude Code and Codex can call it",
            if lookup.len() == 1 { "" } else { "s" },
            lookup.join(", ")
        ));
    }
    let limited: Vec<&str> = r.automation.spec.capabilities.tools.iter().filter(|t| !t.allow().is_empty()).map(|t| t.name()).collect();
    if !limited.is_empty() {
        out.push(format!("limits {} to some subcommands; {name} cannot limit programs, so they could run anything", limited.join(", ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Registry;
    use std::fs;

    fn reg(automation: &str) -> (tempfile::TempDir, Registry) {
        let t = tempfile::tempdir().expect("tempdir");
        let w = |rel: &str, text: &str| {
            let p = t.path().join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            fs::write(p, text).expect("write");
        };
        w("connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__gmail__search]\n");
        w("automations/a/automation.yaml", automation);
        let r = Registry::load(t.path());
        (t, r)
    }

    #[test]
    fn claude_runs_everything_and_others_refuse_tool_limits() {
        let (_t, r) = reg("name: A\ncapabilities:\n  connectors: { gmail: read }\n  tools: [git, { name: gh, allow: [pr view] }]\n");
        let a = r.resolve("a").expect("resolves");
        assert!(incompatibilities(&a, Agent::Claude).is_empty());
        let codex = incompatibilities(&a, Agent::Codex);
        assert_eq!(codex.len(), 2, "{codex:?}");
        assert!(codex[0].contains("gmail") && codex[1].contains("gh") && !codex[1].contains("git,"));
    }

    #[test]
    fn plain_programs_paths_and_hosts_run_anywhere() {
        let (_t, r) = reg("name: A\ncapabilities:\n  tools: [git]\n  network: [pypi.org]\n");
        let a = r.resolve("a").expect("resolves");
        for agent in Agent::ALL {
            assert!(incompatibilities(&a, *agent).is_empty());
        }
    }
}
