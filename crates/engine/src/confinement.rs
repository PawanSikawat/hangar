//! What a run may do, independent of the AI tool that runs it.
//!
//! This is where "permissions are hard, guidelines are soft" starts: an
//! automation's capabilities (plus its knowledge packs and connectors) become a
//! [`Grants`] plan. Each executor then turns the plan into its tool's own
//! controls (Claude Code permission rules and sandbox, Codex sandbox flags,
//! Antigravity settings), so the rules are decided once and enforced by the
//! tool, whatever the prompt says.

use std::collections::BTreeSet;
use std::path::PathBuf;

use hangar_core::enums::PathAccess;
use hangar_core::registry::Resolved;
use hangar_core::spec::knowledge::SourceSpec;

/// Hosts a run may reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Network {
    /// Only these (empty: no network at all).
    Hosts(BTreeSet<String>),
    /// Anywhere (`network: any`).
    Any,
}

impl Default for Network {
    fn default() -> Self {
        Network::Hosts(BTreeSet::new())
    }
}

/// A program the run may start: any subcommand when `allow` is empty.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Program {
    pub name: String,
    pub allow: Vec<String>,
}

/// What a run may do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grants {
    /// Programs, the read-only baseline first.
    pub programs: Vec<Program>,
    /// Folders beyond the run's workspace. Knowledge sources are `read` unless
    /// the automation grants the same folder `write` itself.
    pub dirs: Vec<(PathBuf, PathAccess)>,
    pub network: Network,
    /// Connector tool rules (Claude Code tool names or `Bash(…)` rules).
    pub connector_tools: BTreeSet<String>,
}

impl Grants {
    /// Folders the run may write, beyond its workspace.
    pub fn writable(&self) -> impl Iterator<Item = &PathBuf> {
        self.dirs.iter().filter(|(_, a)| *a == PathAccess::Write).map(|(p, _)| p)
    }

    /// Folders the run may only read.
    pub fn read_only(&self) -> impl Iterator<Item = &PathBuf> {
        self.dirs.iter().filter(|(_, a)| *a == PathAccess::Read).map(|(p, _)| p)
    }

    /// Add a folder. The automation's own `paths` grants come first and win:
    /// a knowledge source the same automation explicitly grants `write` (its
    /// verification notes, say) stays writable; any other knowledge source is
    /// read-only.
    fn add_dir(&mut self, path: PathBuf, access: PathAccess) {
        if !self.dirs.iter().any(|(p, _)| *p == path) {
            self.dirs.push((path, access));
        }
    }

    fn add_host(&mut self, host: &str) {
        if let Network::Hosts(h) = &mut self.network {
            h.insert(host.to_string());
        }
    }
}

/// The host part of a URL.
fn host_of(url: &str) -> Option<&str> {
    let rest = url.split("://").nth(1)?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then_some(host)
}

/// The plan for a resolved automation. `baseline` is the read-only shell
/// programs every run gets.
pub fn grants(r: &Resolved<'_>, baseline: &[String]) -> Grants {
    let caps = &r.automation.spec.capabilities;
    let mut g = Grants { network: if caps.network.is_any() { Network::Any } else { Network::default() }, ..Grants::default() };
    for t in baseline {
        g.programs.push(Program { name: t.clone(), allow: vec![] });
    }
    for tool in &caps.tools {
        g.programs.push(Program { name: tool.name().to_string(), allow: tool.allow().iter().map(|s| s.trim().to_string()).collect() });
    }
    for host in caps.network.hosts() {
        g.add_host(host);
    }
    for grant in &r.connectors {
        g.connector_tools.extend(grant.tools.iter().cloned());
    }
    // Real paths, so the tool is handed exactly the folder the registry
    // checked (not a `..` or a symlink it would resolve on its own).
    for (raw, access) in &caps.paths {
        g.add_dir(hangar_core::paths::real(&hangar_core::paths::resolve(raw, &r.automation.dir)), *access);
    }
    for k in &r.knowledge {
        for src in &k.spec.sources {
            if let Some(path) = src.path() {
                g.add_dir(hangar_core::paths::real(&hangar_core::paths::resolve(path, &k.dir)), PathAccess::Read);
            } else if let SourceSpec::Url { url } = src {
                if let Some(host) = host_of(url) {
                    g.add_host(host);
                }
            }
        }
    }
    g
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hangar_core::Registry;
    use std::fs;

    pub(crate) fn registry(automation: &str) -> (tempfile::TempDir, Registry) {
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
    fn capabilities_become_a_plan() {
        let (_t, reg) = registry(
            "name: A\nknowledge: [repo]\ncapabilities:\n  connectors: { gmail: read }\n  tools: [gpg, { name: gh, allow: [pr view, api] }]\n  paths: { /work: write, /ref: read, /src/repo: write }\n  network: [pypi.org]\n",
        );
        let g = grants(&reg.resolve("a").expect("resolves"), &["ls".into()]);
        assert_eq!(g.programs[0], Program { name: "ls".into(), allow: vec![] });
        assert!(g.programs.contains(&Program { name: "gh".into(), allow: vec!["pr view".into(), "api".into()] }));
        assert_eq!(g.network, Network::Hosts(["pypi.org".to_string(), "docs.example.org".to_string()].into()));
        assert_eq!(g.connector_tools, ["mcp__gmail__search".to_string()].into(), "the write level was not granted");
        assert_eq!(
            g.writable().collect::<Vec<_>>(),
            [&PathBuf::from("/src/repo"), &PathBuf::from("/work")],
            "the automation's own write grant wins over its knowledge source"
        );
        assert_eq!(g.read_only().collect::<Vec<_>>(), [&PathBuf::from("/ref")]);
    }

    #[test]
    fn knowledge_sources_are_read_only_unless_granted_write() {
        let (_t, reg) = registry("name: A\nknowledge: [repo]\n");
        let g = grants(&reg.resolve("a").expect("resolves"), &[]);
        assert_eq!(g.read_only().collect::<Vec<_>>(), [&PathBuf::from("/src/repo")]);
        assert_eq!(g.writable().count(), 0);
    }

    #[test]
    fn network_any_is_kept_and_hosts_parse_from_urls() {
        let (_t, reg) = registry("name: A\nknowledge: [repo]\ncapabilities: { network: any }\n");
        assert_eq!(grants(&reg.resolve("a").expect("resolves"), &[]).network, Network::Any);
        assert_eq!(host_of("https://user@h.org:8443/x?y"), Some("h.org"));
        assert_eq!(host_of("nope"), None);
    }

    #[test]
    fn an_automation_with_no_capabilities_gets_nothing() {
        let (_t, reg) = registry("name: A\n");
        let g = grants(&reg.resolve("a").expect("resolves"), &[]);
        assert_eq!(g, Grants::default());
    }
}
