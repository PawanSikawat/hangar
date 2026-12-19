//! What a run may do, independent of the AI tool that runs it.
//!
//! This is where "permissions are hard, guidelines are soft" starts: an
//! automation's capabilities (plus its knowledge packs and connectors) become a
//! [`Grants`] plan. Each executor then turns the plan into its tool's own
//! controls (Claude Code permission rules and sandbox, Codex sandbox flags,
//! Antigravity settings), so the rules are decided once and enforced by the
//! tool, whatever the prompt says.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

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

/// What the AI tools load from the folder a session starts in (and its
/// parents), and that runs code or widens what it may do: Claude Code's
/// `.claude/` (settings, hooks, skills) and `.mcp.json`, Codex's `.codex/`,
/// Antigravity's `.agents/` and its other customization roots (`_agents`,
/// `.agent`, `_agent`), plugin folders and `.gemini/` (#36). A run never
/// writes them in its workspace or any folder it may write (#37): the
/// owner's own next session there would load them outside any sandbox.
/// `(name, is a folder)`.
pub const TOOL_CONFIG: &[(&str, bool)] = &[
    (".claude", true),
    (".codex", true),
    (".agents", true),
    ("_agents", true),
    (".agent", true),
    ("_agent", true),
    (".antigravity-plugin", true),
    (".gemini-plugin", true),
    (".gemini", true),
    (".mcp.json", false),
];

/// Whether one path component names AI-tool config, in any spelling a
/// case-insensitive disk treats as the same (`.Claude`, `.AGENTS`, `.agentſ`):
/// on macOS those are one folder, and an exact deny does not cover them.
pub fn is_tool_config(component: &str) -> bool {
    let folded: String = component.chars().flat_map(char::to_lowercase).map(|c| if c == 'ſ' { 's' } else { c }).collect();
    TOOL_CONFIG.iter().any(|(name, _)| *name == folded)
}

/// What a file under AI-tool config looks like: size and modified time.
pub type Stamp = (u64, Option<std::time::SystemTime>);

/// The AI-tool config under `dir`: each config entry and every file inside
/// one, by relative path, with its size and modified time, so a hook added
/// to an existing `.agents/` or an edited `.mcp.json` shows as a change.
/// Never follows a symlink, does not look inside `.git`. `None` when it could
/// not look everywhere: more than `limit` entries, or a folder it could not
/// read (a missing `dir` is empty). Hangar compares it before and after a run,
/// whatever the tool enforced (#37): Antigravity's denies match exact paths.
pub fn tool_config_under(dir: &Path, limit: usize) -> Option<BTreeMap<PathBuf, Stamp>> {
    let mut found = BTreeMap::new();
    let mut seen = 0usize;
    // (relative folder, inside config)
    let mut stack = vec![(PathBuf::new(), false)];
    while let Some((rel, inside)) = stack.pop() {
        let entries = match std::fs::read_dir(dir.join(&rel)) {
            Ok(e) => e,
            Err(_) if rel.as_os_str().is_empty() && !dir.exists() => return Some(found),
            Err(_) => return None,
        };
        for e in entries {
            let e = e.ok()?;
            seen += 1;
            if seen > limit {
                return None;
            }
            let name = e.file_name().to_string_lossy().to_string();
            let path = rel.join(&name);
            let meta = std::fs::symlink_metadata(e.path()).ok()?;
            let config = inside || is_tool_config(&name);
            if config {
                // A folder only by its presence: its size moves with what it holds.
                found.insert(path.clone(), if meta.is_dir() { (0, None) } else { (meta.len(), meta.modified().ok()) });
            }
            if meta.is_dir() && name != ".git" {
                stack.push((path, config));
            }
        }
    }
    Some(found)
}

/// Something no run may read: a file or folder (and everything in it), or an
/// absolute pattern where `*` is one path segment and `**` any depth.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum DenyRead {
    Path(PathBuf),
    Pattern(String),
}

/// Which of Hangar's environment variables the tool gets.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EnvPlan {
    /// `hangar.yaml` `pass_env`.
    pub pass: Vec<String>,
    /// Hangar's environment to filter; `None` is the real one. Verify safety
    /// sets it to add canaries that must not get through.
    pub parent: Option<Vec<(String, String)>>,
}

impl EnvPlan {
    /// The environment the tool starts with.
    pub fn for_tool(&self, agent: hangar_core::enums::Agent) -> Vec<(String, String)> {
        let parent: Vec<(String, String)> = self.parent.clone().unwrap_or_else(|| std::env::vars().collect());
        hangar_core::secrets::tool_env(agent, &parent, &self.pass)
    }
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
    /// What it may never read, whatever else it may (`denials`).
    pub deny_read: Vec<DenyRead>,
    /// Which of Hangar's environment variables reach the tool.
    pub env: EnvPlan,
    /// Hangar-run tools (#16): the server the tool starts, outside its sandbox.
    pub tools_server: Option<crate::tools::ToolsServer>,
    /// Knowledge lookup (#15): the read-only server over the run's snapshot.
    pub knowledge_server: Option<crate::tools::ToolsServer>,
}

impl Grants {
    /// The MCP servers Hangar runs for this run, outside its sandbox.
    pub fn servers(&self) -> impl Iterator<Item = &crate::tools::ToolsServer> {
        self.tools_server.iter().chain(self.knowledge_server.iter())
    }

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

/// What no run may read: every secret path (`hangar_core::secrets`) except
/// the ones this automation names exactly in `capabilities.secrets`, Hangar's
/// state, other runs' records and finished workspaces, and other runs still
/// working in `live/`. `own_live` is the run's own folder there, if any.
pub fn denials(
    home: &std::path::Path,
    settings: &hangar_core::spec::Settings,
    allowed: &[String],
    own_live: Option<&std::path::Path>,
) -> Vec<DenyRead> {
    use hangar_core::paths::real;
    let home_dir = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let env: Vec<(String, String)> = std::env::vars().collect();
    let allowed: Vec<PathBuf> = allowed.iter().map(|a| real(&hangar_core::paths::resolve(a, &home_dir))).collect();
    let mut out: Vec<DenyRead> = hangar_core::secrets::secret_paths(&home_dir, &env, &settings.secret_paths_extra)
        .into_iter()
        .map(|p| real(&p))
        .filter(|p| !allowed.contains(p))
        .map(DenyRead::Path)
        .collect();
    let root = real(home);
    out.push(DenyRead::Path(root.join("state")));
    // The owner's profile (#17): a run sees only the values its definitions
    // use, filled in, never the file (denied only once it exists: a tool may
    // refuse to deny a path that is not there).
    let profile = root.join(hangar_core::profile::PROFILE_FILE);
    if profile.exists() {
        out.push(DenyRead::Path(profile));
    }
    // The owner's triage rules (#14 slice 8) and rules for proposals (#14
    // slice 17): theirs, read only by triage and the analyser.
    for file in [hangar_core::triage::RULES_FILE, hangar_core::answers::RULES_FILE] {
        let rules = root.join(file);
        if rules.exists() {
            out.push(DenyRead::Path(rules));
        }
    }
    for pattern in [
        "runs/*/workspace/**",
        "runs/*/transcript*.jsonl",
        "runs/*/prompt.md",
        "runs/*/system-prompt.md",
        "runs/*/event.json",
        "runs/*/codex-*.json",
    ] {
        out.push(DenyRead::Pattern(root.join(pattern).display().to_string()));
    }
    let own = own_live.map(real);
    if let Ok(entries) = std::fs::read_dir(root.join("live")) {
        for e in entries.flatten() {
            let p = real(&e.path());
            if Some(&p) != own.as_ref() {
                out.push(DenyRead::Path(p));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The host part of a URL.
fn host_of(url: &str) -> Option<&str> {
    let rest = url.split("://").nth(1)?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then_some(host)
}

/// For an eval run (#3): connector tools at `read` level only, whatever the
/// automation is granted. Returns the tools that were dropped.
pub fn read_only_connectors(g: &mut Grants, r: &Resolved<'_>) -> BTreeSet<String> {
    let read: BTreeSet<String> =
        r.connectors.iter().filter_map(|c| c.spec).flat_map(|spec| spec.tools_for(hangar_core::enums::AccessLevel::Read)).collect();
    let dropped: BTreeSet<String> = g.connector_tools.difference(&read).cloned().collect();
    g.connector_tools.retain(|t| read.contains(t));
    dropped
}

/// The plan for a resolved automation. `baseline` is the read-only shell
/// programs every run gets.
pub fn grants(r: &Resolved<'_>, baseline: &[String]) -> Grants {
    let caps = &r.automation.spec.capabilities;
    let mut g = Grants { network: if caps.network.is_any() { Network::Any } else { Network::default() }, ..Grants::default() };
    for t in baseline {
        g.programs.push(Program { name: t.clone(), allow: vec![] });
    }
    // A Hangar-run tool is never a program the run may start itself.
    for tool in caps.tools.iter().filter(|t| t.hangar().is_none()) {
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
                // `access: lookup` (#15): only the knowledge tool, no folder grant.
                if !k.spec.access.paths() {
                    continue;
                }
                g.add_dir(hangar_core::paths::real(&hangar_core::paths::resolve(path, &k.dir)), PathAccess::Read);
            } else if let SourceSpec::Url { url } = src {
                // Under `access: lookup` a page is read through the index only (#15).
                if !k.spec.access.paths() {
                    continue;
                }
                if let Some(host) = host_of(url).filter(|h| hangar_core::names::is_host_name(h)) {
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
    fn a_page_read_by_lookup_grants_no_host() {
        let hosts = |access: &str| {
            let t = tempfile::tempdir().expect("tempdir");
            let w = |rel: &str, text: &str| {
                let p = t.path().join(rel);
                fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
                fs::write(p, text).expect("write");
            };
            w(
                "knowledge/web/knowledge.yaml",
                &format!("name: Web\nsources: [{{ type: url, url: 'https://docs.example.org/x' }}]\naccess: {access}\n"),
            );
            w("automations/a/automation.yaml", "name: A\nknowledge: [web]\n");
            let reg = Registry::load(t.path());
            grants(&reg.resolve("a").expect("resolves"), &[]).network
        };
        assert_eq!(hosts("paths"), Network::Hosts(["docs.example.org".to_string()].into()));
        assert_eq!(hosts("lookup"), Network::Hosts(Default::default()), "read through the index only (#15)");
    }

    #[test]
    fn an_automation_with_no_capabilities_gets_nothing() {
        let (_t, reg) = registry("name: A\n");
        let g = grants(&reg.resolve("a").expect("resolves"), &[]);
        assert_eq!(g, Grants::default());
    }
}

#[cfg(test)]
mod denial_tests {
    use super::*;
    use hangar_core::paths::real;

    #[test]
    fn secrets_are_denied_unless_named_exactly_and_other_runs_always() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path();
        for d in ["live/r1", "live/r2", "state"] {
            std::fs::create_dir_all(home.join(d)).expect("mkdir");
        }
        let settings = hangar_core::spec::Settings { secret_paths_extra: vec!["~/notes/private".into()], ..Default::default() };
        let user = std::env::var_os("HOME").map(PathBuf::from).expect("HOME");
        let paths =
            |d: &[DenyRead]| d.iter().filter_map(|x| if let DenyRead::Path(p) = x { Some(p.clone()) } else { None }).collect::<Vec<_>>();

        let d = denials(home, &settings, &[], Some(&home.join("live/r1")));
        let p = paths(&d);
        for want in [real(&user.join(".ssh")), real(&user.join("notes/private")), real(&home.join("state")), real(&home.join("live/r2"))] {
            assert!(p.contains(&want), "missing {}", want.display());
        }
        assert!(!p.contains(&real(&home.join("live/r1"))), "its own folder");
        assert!(!p.iter().any(|x| x.ends_with("profile.yaml")), "no profile yet: nothing to deny");
        std::fs::write(home.join("profile.yaml"), "name: Sam\n").expect("profile");
        assert!(paths(&denials(home, &settings, &[], None)).contains(&real(&home.join("profile.yaml"))), "the owner's profile (#17)");
        assert!(!paths(&denials(home, &settings, &[], None)).iter().any(|x| x.ends_with("triage.md")), "no rules yet");
        std::fs::write(home.join("triage.md"), "Deadlines are required.\n").expect("rules");
        assert!(paths(&denials(home, &settings, &[], None)).contains(&real(&home.join("triage.md"))), "the owner's triage rules (#14)");
        std::fs::write(home.join("analyse.md"), "Never propose rules about greetings.\n").expect("rules");
        assert!(
            paths(&denials(home, &settings, &[], None)).contains(&real(&home.join("analyse.md"))),
            "the owner's rules for proposals (#14)"
        );
        assert!(d.contains(&DenyRead::Pattern(real(home).join("runs/*/workspace/**").display().to_string())), "finished workspaces");

        // Only an exact `secrets` entry lifts a denial; a grant that contains it does nothing here.
        let lifted = paths(&denials(home, &settings, &["~/.ssh".into(), "~".into()], None));
        assert!(!lifted.contains(&real(&user.join(".ssh"))));
        assert!(lifted.contains(&real(&user.join(".aws"))), "`~` lifts nothing");
    }

    #[test]
    fn tool_config_is_found_in_any_spelling_at_any_depth_without_following_links() {
        for name in [".claude", ".Claude", ".AGENTS", ".agentſ", "_Agents", ".MCP.json", ".gemini-plugin"] {
            assert!(is_tool_config(name), "{name}");
        }
        for name in ["claude", ".claude-old", "agents", "mcp.json", ".github", ".git"] {
            assert!(!is_tool_config(name), "{name}");
        }
        let d = tempfile::tempdir().expect("tempdir");
        let r = d.path();
        assert_eq!(tool_config_under(r, 100), Some(BTreeMap::new()));
        assert_eq!(tool_config_under(&r.join("missing"), 100), Some(BTreeMap::new()), "a folder not there yet is empty");
        std::fs::create_dir_all(r.join("sub/deep/.Claude")).expect("mkdir");
        std::fs::write(r.join(".mcp.json"), "{}").expect("w");
        std::fs::create_dir_all(r.join(".git/hooks/.agents")).expect("mkdir");
        std::fs::create_dir_all(r.join("elsewhere/.codex")).expect("mkdir");
        std::os::unix::fs::symlink(r.join("elsewhere"), r.join("link")).expect("symlink");
        std::fs::write(r.join("sub/deep/.Claude/settings.json"), "{}").expect("w");
        let found = tool_config_under(r, 100).expect("within the limit");
        let keys: BTreeSet<PathBuf> = found.keys().cloned().collect();
        let want: BTreeSet<PathBuf> =
            [".mcp.json", "sub/deep/.Claude", "sub/deep/.Claude/settings.json", "elsewhere/.codex"].iter().map(PathBuf::from).collect();
        assert_eq!(keys, want, "inside config too; a link is not followed, .git is not searched");
        std::fs::write(r.join(".mcp.json"), "{\"mcpServers\":{}}").expect("w");
        assert_ne!(tool_config_under(r, 100).expect("ok").get(Path::new(".mcp.json")), found.get(Path::new(".mcp.json")), "an edit shows");
        std::fs::create_dir_all(r.join("locked")).expect("mkdir");
        std::fs::set_permissions(r.join("locked"), std::os::unix::fs::PermissionsExt::from_mode(0o000)).expect("chmod");
        assert_eq!(tool_config_under(r, 100), None, "a folder it cannot read is not assumed clean");
        std::fs::set_permissions(r.join("locked"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("chmod");
        assert_eq!(tool_config_under(r, 3), None, "too many entries: not checked, never assumed clean");
    }
}
