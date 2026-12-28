//! Load a Hangar home into memory, validate it and resolve links.
//!
//! Loading never fails as a whole: a definition that cannot be read or parsed is
//! left out and reported as a [`Problem`], so one broken file never hides the
//! rest. A missing home directory loads as an empty registry.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::enums::{AccessLevel, PathAccess};
use crate::layout::{self, Layout};
use crate::slug;
use crate::spec::action::ActionsFile;
use crate::spec::automation::ExecutorSpec;
use crate::spec::connector::ConnectorsFile;
use crate::spec::doc::Scope;
use crate::spec::{ActionSpec, AutomationSpec, ConnectorSpec, Doc, DocKind, KnowledgeSpec, Settings};
use crate::yaml;

/// Something wrong with a definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    /// The file, relative to the home.
    pub file: String,
    /// The kind of definition (`automation`, `skill`, …), when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    /// Its id, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub message: String,
}

/// A loaded automation and the documents it owns.
#[derive(Debug, Clone)]
pub struct Automation {
    pub id: String,
    pub dir: PathBuf,
    pub spec: AutomationSpec,
    pub local_skills: BTreeMap<String, Doc>,
    pub local_guidelines: BTreeMap<String, Doc>,
    /// The runbook file's text, when `runbook:` names one that exists.
    pub runbook: Option<String>,
}

/// A loaded knowledge pack.
#[derive(Debug, Clone)]
pub struct Knowledge {
    pub id: String,
    pub dir: PathBuf,
    pub spec: KnowledgeSpec,
}

/// One connector as granted to an automation.
#[derive(Debug, Clone)]
pub struct ConnectorGrant<'a> {
    pub id: &'a str,
    pub level: AccessLevel,
    pub spec: Option<&'a ConnectorSpec>,
    pub tools: BTreeSet<String>,
}

/// An automation with every link followed.
#[derive(Debug)]
pub struct Resolved<'a> {
    pub automation: &'a Automation,
    /// What runs it: its own `executor:`, or the home's default AI tool.
    pub executor: ExecutorSpec,
    /// Local skills first, then the global ones it lists.
    pub skills: Vec<&'a Doc>,
    pub guidelines: Vec<&'a Doc>,
    pub knowledge: Vec<&'a Knowledge>,
    pub connectors: Vec<ConnectorGrant<'a>>,
    /// Links that point nowhere (`skill:x`, `knowledge:y`, …).
    pub missing: Vec<String>,
}

/// Every definition in one home.
#[derive(Debug, Clone)]
pub struct Registry {
    pub layout: Layout,
    pub settings: Settings,
    pub automations: BTreeMap<String, Automation>,
    pub skills: BTreeMap<String, Doc>,
    pub guidelines: BTreeMap<String, Doc>,
    pub knowledge: BTreeMap<String, Knowledge>,
    pub connectors: BTreeMap<String, ConnectorSpec>,
    pub actions: BTreeMap<String, ActionSpec>,
    pub problems: Vec<Problem>,
    /// The owner's named values (#17), already filled into the definitions above.
    pub profile: crate::profile::Profile,
    /// Where each profile key is used, by key.
    pub profile_uses: BTreeMap<String, Vec<crate::profile::Use>>,
    /// Changes whenever a definition file changes; see [`fingerprint`]. Taken before anything is read, so a file
    /// saved while the load runs differs from it and the next check loads it again.
    pub fingerprint: u64,
}

impl Registry {
    /// Load the home at `root`.
    pub fn load(root: impl Into<PathBuf>) -> Registry {
        Self::load_with(root, None)
    }

    /// Load the home at `root` as it would be with `overlay` written into it (#89): each key is a path relative
    /// to the home (`/`-separated), each value the text the file would hold (`None`: no such file). Nothing is
    /// written; the loader looks at the overlay before the disk, so the problems found are exactly those a real
    /// write of the same files would land with.
    pub fn load_overlay(root: impl Into<PathBuf>, overlay: &BTreeMap<String, Option<String>>) -> Registry {
        let layout = Layout::new(root);
        let abs = overlay.iter().map(|(rel, text)| (layout.root().join(rel), text.clone())).collect();
        Self::load_with(layout.root().to_path_buf(), Some(abs))
    }

    fn load_with(root: impl Into<PathBuf>, overlay: Option<BTreeMap<PathBuf, Option<String>>>) -> Registry {
        let layout = Layout::new(root);
        let fingerprint = fingerprint(layout.root());
        let mut l = Loader { layout: layout.clone(), problems: Vec::new(), overlay: overlay.unwrap_or_default() };
        let settings = l.settings();
        let connectors = l.map_file::<ConnectorsFile, _>(&layout.connectors(), "connector", |c: &ConnectorSpec| c.validate());
        let actions = l.map_file::<ActionsFile, _>(&layout.actions(), "action", |a: &ActionSpec| a.validate());
        let skills = l.skills(&layout.skills(), Scope::Global);
        let guidelines = l.guidelines(&layout.guidelines(), Scope::Global);
        let knowledge = l.knowledge();
        let automations = l.automations();
        #[cfg(test)]
        after_read_hook();
        let mut reg = Registry {
            fingerprint,
            layout,
            settings,
            automations,
            skills,
            guidelines,
            knowledge,
            connectors,
            actions,
            problems: l.problems,
            profile: Default::default(),
            profile_uses: BTreeMap::new(),
        };
        crate::profile::apply(&mut reg);
        reg.check_links();
        reg
    }

    /// Follow an automation's links.
    pub fn resolve(&self, id: &str) -> Option<Resolved<'_>> {
        let automation = self.automations.get(id)?;
        let spec = &automation.spec;
        let mut missing = Vec::new();

        let mut skills: Vec<&Doc> = automation.local_skills.values().collect();
        for sid in &spec.skills {
            if automation.local_skills.contains_key(sid) {
                continue;
            }
            match self.skills.get(sid) {
                Some(d) => skills.push(d),
                None => missing.push(format!("skill:{sid}")),
            }
        }
        let mut guidelines: Vec<&Doc> = automation.local_guidelines.values().collect();
        for gid in &spec.guidelines {
            if automation.local_guidelines.contains_key(gid) {
                continue;
            }
            match self.guidelines.get(gid) {
                Some(d) => guidelines.push(d),
                None => missing.push(format!("guideline:{gid}")),
            }
        }
        let mut knowledge = Vec::new();
        for kid in &spec.knowledge {
            match self.knowledge.get(kid) {
                Some(k) => knowledge.push(k),
                None => missing.push(format!("knowledge:{kid}")),
            }
        }
        let connectors = spec
            .capabilities
            .connectors
            .iter()
            .map(|(cid, level)| {
                let c = self.connectors.get(cid);
                if c.is_none() {
                    missing.push(format!("connector:{cid}"));
                }
                ConnectorGrant { id: cid, level: *level, spec: c, tools: c.map(|c| c.tools_for(*level)).unwrap_or_default() }
            })
            .collect();
        Some(Resolved { automation, executor: self.executor_of(spec), skills, guidelines, knowledge, connectors, missing })
    }

    /// An automation's executor: its own, or the home's default AI tool.
    pub fn executor_of(&self, spec: &AutomationSpec) -> ExecutorSpec {
        spec.executor.clone().unwrap_or_else(|| self.settings.default_executor())
    }

    /// A run's hard cost limit from the definitions: the tighter of its own
    /// `max_budget_usd` and the home's `budget.per_run_usd`, on Claude Code
    /// only (the other tools report no dollar cost). What the month leaves and
    /// a re-run's own cap can lower it further when the run starts.
    pub fn run_cap_usd(&self, spec: &AutomationSpec) -> Option<f64> {
        let exec = self.executor_of(spec);
        (exec.agent() == Some(crate::enums::Agent::Claude))
            .then(|| [exec.max_budget_usd(), self.settings.budget.per_run_usd].into_iter().flatten().reduce(f64::min))
            .flatten()
    }

    /// The profile keys an automation's runs see (#17): its own, its linked
    /// skills' and guidelines', and every action's (runs are offered actions).
    pub fn profile_keys_for(&self, automation_id: &str) -> BTreeSet<&str> {
        let Some(a) = self.automations.get(automation_id) else { return BTreeSet::new() };
        let mut owners: BTreeSet<String> = BTreeSet::from([format!("automation:{automation_id}")]);
        owners.extend(a.spec.skills.iter().map(|s| format!("skill:{s}")));
        owners.extend(a.spec.guidelines.iter().map(|g| format!("guideline:{g}")));
        self.profile_uses
            .iter()
            .filter(|(_, uses)| uses.iter().any(|u| owners.contains(&u.owner) || u.owner.starts_with("action:")))
            .map(|(k, _)| k.as_str())
            .collect()
    }

    /// Problems that concern one definition.
    pub fn problems_for(&self, kind: &str, id: &str) -> Vec<&Problem> {
        self.problems.iter().filter(|p| p.kind == Some(kind) && p.id.as_deref() == Some(id)).collect()
    }

    /// Automations that link a global skill, guideline, knowledge pack, connector or action.
    pub fn used_by(&self, kind: &str, id: &str) -> Vec<&str> {
        self.automations
            .values()
            .filter(|a| {
                let s = &a.spec;
                match kind {
                    "skill" => s.skills.iter().any(|x| x == id) && !a.local_skills.contains_key(id),
                    "guideline" => s.guidelines.iter().any(|x| x == id) && !a.local_guidelines.contains_key(id),
                    "knowledge" => s.knowledge.iter().any(|x| x == id),
                    "connector" => s.capabilities.connectors.contains_key(id),
                    "action" => s.permissions.actions.contains_key(id),
                    _ => false,
                }
            })
            .map(|a| a.id.as_str())
            .collect()
    }

    fn check_links(&mut self) {
        let mut found = Vec::new();
        let programs = crate::exposed::programs(self);
        for a in self.automations.values() {
            let file = self.layout.relative(&a.dir.join(layout::AUTOMATION_FILE));
            let mut push = |message: String| {
                found.push(Problem { file: file.clone(), kind: Some("automation"), id: Some(a.id.clone()), message });
            };
            if let Some(r) = self.resolve(&a.id) {
                for m in &r.missing {
                    push(format!("links to `{m}`, which does not exist"));
                }
                if let Some(agent) = r.executor.agent() {
                    let how = if a.spec.executor.is_some() { "runs on" } else { "has no `executor:`, so it runs on the default," };
                    for why in crate::compat::incompatibilities(&r, agent) {
                        push(format!("{how} {}, which cannot run it: it {why}", agent.name()));
                    }
                }
                for g in &r.connectors {
                    if let Some(max) = g.spec.and_then(ConnectorSpec::max_level)
                        && g.level > max
                    {
                        push(format!("asks for `{}` on connector `{}`, which goes up to `{max}`", g.level, g.id));
                    }
                }
            }
            for action in a.spec.permissions.actions.keys() {
                if !self.actions.contains_key(action) {
                    push(format!("permissions name action `{action}`, which is not in actions.yaml"));
                }
            }
            for action in a.spec.autopilot.keys() {
                if !self.actions.contains_key(action) {
                    push(format!("autopilot names action `{action}`, which is not in actions.yaml"));
                }
            }
            for action in a.spec.send_after.keys() {
                match self.actions.get(action) {
                    None => push(format!("send_after names action `{action}`, which is not in actions.yaml")),
                    // A countdown sends what nobody pressed Stop on: only a send the owner can take back.
                    Some(x) if !crate::send_after::has_undo_window(x) => {
                        push(format!("send_after names action `{action}`, which has no undo window: its drafts never count down"));
                    }
                    Some(_) => {}
                }
            }
            if let Some(rb) = &a.spec.runbook {
                if !crate::paths::within(&a.dir.join(rb), &a.dir) {
                    push(format!("runbook `{rb}` must be a file inside the automation folder"));
                } else if a.runbook.is_none() {
                    push(format!("runbook `{rb}` was not found in the automation folder"));
                }
            }
            // `secrets` lifts a denial only for a secret path, named exactly.
            if !a.spec.capabilities.secrets.is_empty() {
                let home_dir = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
                let env: Vec<(String, String)> = crate::secrets::env_vars();
                // On WSL a Windows profile's secret folders can be lifted too (#81).
                let windows = crate::windrives::scan_real(crate::wsl::detect()).paths;
                let known: Vec<std::path::PathBuf> =
                    crate::secrets::liftable_paths(&home_dir, &env, &self.settings.secret_paths_extra, &windows)
                        .iter()
                        .map(|p| crate::paths::real(p))
                        .collect();
                for s in &a.spec.capabilities.secrets {
                    let p = crate::paths::real(&crate::paths::resolve(s, &home_dir));
                    if !known.contains(&p) {
                        push(format!(
                            "capabilities.secrets: `{s}` is not one of Hangar's secret paths (`hangar docs settings`); name one exactly"
                        ));
                    }
                }
            }
            // Agents never reach Hangar itself: a grant covering the home would
            // deny runs their own workspace (read) or let an agent rewrite its
            // own definition and permissions (write).
            let home = self.layout.root();
            let path_var = std::env::var_os("PATH").unwrap_or_default();
            for (raw, access) in &a.spec.capabilities.paths {
                // Compared on real paths: `..`, symlinks and letter case must
                // not walk a grant into the home.
                let path = crate::paths::resolve(raw, &a.dir);
                if crate::paths::within(home, &path) {
                    push(format!(
                        "capabilities.paths: `{raw}` contains this Hangar home, where runs keep their workspaces and Hangar its definitions; grant narrower folders (inside the home, read-only)"
                    ));
                } else if *access == PathAccess::Write && crate::paths::within(&path, home) {
                    push(format!(
                        "capabilities.paths: `{raw}` is inside this Hangar home, where an agent may only read; with `write` it could change definitions, including its own permissions"
                    ));
                }
                // Hangar starts its own programs outside any sandbox: a write
                // grant over one (or over a PATH folder searched before it)
                // would let a run replace it (#40 Y5-F06).
                if *access == PathAccess::Write {
                    for (program, base) in &programs {
                        if let Some(at) = crate::exposed::covered_by(&path, program, base, &path_var) {
                            push(format!(
                                "capabilities.paths: `{raw}` with `write` covers {}, where Hangar starts `{program}` outside any sandbox; a run could replace it. Grant a folder that does not hold programs, or read-only",
                                at.display()
                            ));
                        }
                    }
                }
            }
        }
        // A Drive or Confluence source's connector must exist and list its tools under `read`.
        for (id, k) in &self.knowledge {
            let file = self.layout.relative(&k.dir.join("knowledge.yaml"));
            for (i, s) in k.spec.sources.iter().enumerate() {
                let Some(c) = s.connector() else { continue };
                let message = match self.connectors.get(c) {
                    None => format!("sources[{i}]: connector `{c}` is not in connectors.yaml"),
                    Some(spec) => {
                        let read = spec.levels.get(&crate::enums::AccessLevel::Read).map(Vec::as_slice).unwrap_or_default();
                        let found = match s {
                            crate::spec::knowledge::SourceSpec::Confluence { tree, .. } => {
                                crate::kconfluence::confluence_tools(c, read, *tree).map(|_| ())
                            }
                            crate::spec::knowledge::SourceSpec::Notion { .. } => crate::knotion::notion_tools(c, read).map(|_| ()),
                            _ => crate::kdrive::drive_tools(c, read).map(|_| ()),
                        };
                        match found {
                            Ok(()) => continue,
                            Err(e) => format!("sources[{i}]: {e}"),
                        }
                    }
                };
                found.push(Problem { file: file.clone(), kind: Some("knowledge"), id: Some(id.clone()), message });
            }
        }
        // An agent action's connector must exist and own every tool it names.
        let actions_file = self.layout.relative(&self.layout.actions());
        for (id, a) in &self.actions {
            // A page action's connector must exist; which of its tools the provider needs is judged by the provider (#90).
            if let crate::spec::action::ActionKind::Page { connector, .. } = &a.kind
                && !self.connectors.contains_key(connector)
            {
                found.push(Problem {
                    file: actions_file.clone(),
                    kind: Some("action"),
                    id: Some(id.clone()),
                    message: format!("keeps pages through connector `{connector}`, which is not in connectors.yaml"),
                });
            }
            let crate::spec::action::ActionKind::Agent { connector, send, draft, find, verify, .. } = &a.kind else { continue };
            let mut push =
                |message: String| found.push(Problem { file: actions_file.clone(), kind: Some("action"), id: Some(id.clone()), message });
            let Some(c) = self.connectors.get(connector) else {
                push(format!("delivers through connector `{connector}`, which is not in connectors.yaml"));
                continue;
            };
            let known: BTreeSet<String> = c.levels.values().flatten().cloned().collect();
            for t in send.iter().chain(draft.iter()).chain(find.iter()).chain(verify.iter()) {
                if !known.contains(t) {
                    push(format!("names `{t}`, which is not one of the {connector} connector's tools"));
                }
            }
        }
        self.problems.extend(found);
    }
}

struct Loader {
    layout: Layout,
    problems: Vec<Problem>,
    /// Files that exist only in a preview (#89), by absolute path; `None` is a file that is not there.
    overlay: BTreeMap<PathBuf, Option<String>>,
}

/// The largest definition file Hangar reads (YAML aliases can also expand a
/// small file a lot; the parser's own limits cover that).
pub const MAX_DEFINITION_BYTES: u64 = 1024 * 1024;

impl Loader {
    fn problem(&mut self, path: &Path, kind: Option<&'static str>, id: Option<&str>, message: impl Into<String>) {
        self.problems.push(Problem { file: self.layout.relative(path), kind, id: id.map(String::from), message: message.into() });
    }

    fn read(&mut self, path: &Path, kind: Option<&'static str>, id: Option<&str>) -> Option<String> {
        if let Some(over) = self.overlay.get(path) {
            let text = over.clone()?;
            if text.len() as u64 > MAX_DEFINITION_BYTES {
                self.problem(
                    path,
                    kind,
                    id,
                    format!("is {} KB; definitions are at most {} KB", text.len() / 1024, MAX_DEFINITION_BYTES / 1024),
                );
                return None;
            }
            return Some(text);
        }
        if let Ok(m) = std::fs::metadata(path)
            && m.len() > MAX_DEFINITION_BYTES
        {
            self.problem(path, kind, id, format!("is {} KB; definitions are at most {} KB", m.len() / 1024, MAX_DEFINITION_BYTES / 1024));
            return None;
        }
        match std::fs::read_to_string(path) {
            Ok(t) => Some(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                self.problem(path, kind, id, format!("cannot read: {e}"));
                None
            }
        }
    }

    fn settings(&mut self) -> Settings {
        let path = self.layout.settings();
        let Some(text) = self.read(&path, Some("settings"), None) else { return Settings::default() };
        match yaml::from_str::<Option<Settings>>(&text) {
            Ok(s) => {
                let s = s.unwrap_or_default();
                for m in s.validate() {
                    self.problem(&path, Some("settings"), None, m);
                }
                s
            }
            Err(e) => {
                self.problem(&path, Some("settings"), None, yaml_hint(&e.to_string(), &text));
                Settings::default()
            }
        }
    }

    /// A file holding `id → spec`. Bad ids and invalid entries are dropped and reported.
    fn map_file<F, T>(&mut self, path: &Path, kind: &'static str, validate: impl Fn(&T) -> Vec<String>) -> BTreeMap<String, T>
    where
        F: serde::de::DeserializeOwned + IntoIterator<Item = (String, T)>,
    {
        let Some(text) = self.read(path, Some(kind), None) else { return BTreeMap::new() };
        let parsed = match yaml::from_str::<Option<F>>(&text) {
            Ok(m) => m,
            Err(e) => {
                self.problem(path, Some(kind), None, yaml_hint(&e.to_string(), &text));
                return BTreeMap::new();
            }
        };
        let mut out = BTreeMap::new();
        for (id, spec) in parsed.into_iter().flatten() {
            if let Err(e) = slug::validate(&id) {
                self.problem(path, Some(kind), Some(&id), e);
                continue;
            }
            let problems = validate(&spec);
            if problems.is_empty() {
                out.insert(id, spec);
            } else {
                for m in problems {
                    self.problem(path, Some(kind), Some(&id), m);
                }
            }
        }
        out
    }

    fn skills(&mut self, dir: &Path, scope: Scope) -> BTreeMap<String, Doc> {
        let mut out = BTreeMap::new();
        for (id, sub) in self.subdirs(dir, "skill") {
            let path = sub.join(layout::SKILL_FILE);
            let Some(text) = self.read(&path, Some("skill"), Some(&id)) else {
                self.problem(&sub, Some("skill"), Some(&id), format!("has no {}", layout::SKILL_FILE));
                continue;
            };
            match Doc::parse(&id, DocKind::Skill, scope.clone(), path.clone(), &text) {
                Ok(d) => {
                    out.insert(id, d);
                }
                Err(e) => self.problem(&path, Some("skill"), Some(&id), e),
            }
        }
        out
    }

    fn guidelines(&mut self, dir: &Path, scope: Scope) -> BTreeMap<String, Doc> {
        let mut out = BTreeMap::new();
        let files: Vec<PathBuf> =
            self.entries(dir).into_iter().filter(|p| self.is_file(p) && p.extension().is_some_and(|e| e == "md")).collect();
        for path in files {
            let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if let Err(e) = slug::validate(&id) {
                self.problem(&path, Some("guideline"), None, e);
                continue;
            }
            let Some(text) = self.read(&path, Some("guideline"), Some(&id)) else { continue };
            match Doc::parse(&id, DocKind::Guideline, scope.clone(), path.clone(), &text) {
                Ok(d) => {
                    out.insert(id, d);
                }
                Err(e) => self.problem(&path, Some("guideline"), Some(&id), e),
            }
        }
        out
    }

    fn knowledge(&mut self) -> BTreeMap<String, Knowledge> {
        let mut out = BTreeMap::new();
        for (id, dir) in self.subdirs(&self.layout.knowledge(), "knowledge") {
            let path = dir.join(layout::KNOWLEDGE_FILE);
            let Some(text) = self.read(&path, Some("knowledge"), Some(&id)) else {
                self.problem(&dir, Some("knowledge"), Some(&id), format!("has no {}", layout::KNOWLEDGE_FILE));
                continue;
            };
            match yaml::from_str::<KnowledgeSpec>(&text) {
                Ok(spec) => {
                    let problems = spec.validate();
                    if problems.is_empty() {
                        out.insert(id.clone(), Knowledge { id, dir, spec });
                    } else {
                        for m in problems {
                            self.problem(&path, Some("knowledge"), Some(&id), m);
                        }
                    }
                }
                Err(e) => self.problem(&path, Some("knowledge"), Some(&id), yaml_hint(&e.to_string(), &text)),
            }
        }
        out
    }

    fn automations(&mut self) -> BTreeMap<String, Automation> {
        let mut out = BTreeMap::new();
        for (id, dir) in self.subdirs(&self.layout.automations(), "automation") {
            let path = dir.join(layout::AUTOMATION_FILE);
            let Some(text) = self.read(&path, Some("automation"), Some(&id)) else {
                self.problem(&dir, Some("automation"), Some(&id), format!("has no {}", layout::AUTOMATION_FILE));
                continue;
            };
            let spec = match yaml::from_str::<AutomationSpec>(&text) {
                Ok(s) => s,
                Err(e) => {
                    self.problem(&path, Some("automation"), Some(&id), yaml_hint(&e.to_string(), &text));
                    continue;
                }
            };
            let problems = spec.validate();
            if !problems.is_empty() {
                for m in problems {
                    self.problem(&path, Some("automation"), Some(&id), m);
                }
                continue;
            }
            let local = Scope::Local { automation: id.clone() };
            let local_skills = self.skills(&dir.join(layout::SKILLS_DIR), local.clone());
            let local_guidelines = self.guidelines(&dir.join(layout::GUIDELINES_DIR), local);
            let runbook = spec.runbook.as_deref().filter(|rb| crate::paths::within(&dir.join(rb), &dir)).and_then(|rb| {
                let path = dir.join(rb);
                match self.overlay.get(&path) {
                    Some(over) => over.clone().filter(|t| t.len() as u64 <= MAX_DEFINITION_BYTES),
                    None => std::fs::metadata(&path)
                        .is_ok_and(|m| m.len() <= MAX_DEFINITION_BYTES)
                        .then(|| std::fs::read_to_string(&path).ok())
                        .flatten(),
                }
            });
            out.insert(id.clone(), Automation { id, dir, spec, local_skills, local_guidelines, runbook });
        }
        out
    }

    /// Whether `p` is a file, as the home would have it (the overlay first).
    fn is_file(&self, p: &Path) -> bool {
        match self.overlay.get(p) {
            Some(over) => over.is_some(),
            None => p.is_file(),
        }
    }

    /// Whether `p` is a folder, as the home would have it: a folder of the overlay holds a file of it.
    fn is_dir(&self, p: &Path) -> bool {
        self.overlay.iter().any(|(f, text)| text.is_some() && f.starts_with(p) && f != p) || (!self.overlay.contains_key(p) && p.is_dir())
    }

    /// Sorted directory entries; a missing directory is empty.
    fn entries(&mut self, dir: &Path) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = match std::fs::read_dir(dir) {
            Ok(rd) => rd.filter_map(Result::ok).map(|e| e.path()).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                self.problem(dir, None, None, format!("cannot list: {e}"));
                Vec::new()
            }
        };
        for (f, text) in &self.overlay {
            if let (Some(_), Ok(rest)) = (text, f.strip_prefix(dir))
                && let Some(first) = rest.components().next()
            {
                out.push(dir.join(first));
            }
        }
        out.dedup_by(|a, b| a == b);
        out.retain(|p| !p.file_name().is_some_and(ignored_as_definition));
        out.sort();
        out.dedup();
        out
    }

    /// Subdirectories named by valid ids.
    fn subdirs(&mut self, dir: &Path, kind: &'static str) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        let dirs: Vec<PathBuf> = self.entries(dir).into_iter().filter(|p| self.is_dir(p)).collect();
        for p in dirs {
            let id = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match slug::validate(&id) {
                Ok(()) => out.push((id, p)),
                Err(e) => self.problem(&p, Some(kind), None, e),
            }
        }
        out
    }
}

/// Add a fix to YAML errors whose cause is not obvious from the parser's
/// message. "Mapping values are not allowed" means an unquoted `: ` inside a
/// value, or a line indented wrongly: when Hangar's own fix applies, `text`
/// shows it is the first.
pub(crate) fn yaml_hint(message: &str, text: &str) -> String {
    if !message.contains("mapping values are not allowed") {
        return message.to_string();
    }
    if crate::yaml_fix::fix(message, text).is_some() {
        format!("{message} (a value containing \": \" must be quoted, or written as a `>` or `|` block)")
    } else {
        format!("{message} (an unquoted \": \" inside a value, or a line indented wrongly)")
    }
}

/// The suffix of the temporary file Hangar writes a definition through before renaming it into place
/// (`.{name}.{id}.hangar-tmp`). The writers and [`is_junk`] both use it, so they cannot drift.
pub const ATOMIC_TMP_SUFFIX: &str = ".hangar-tmp";

/// OS and editor noise that is no input of anything: `.DS_Store`, `._*` (AppleDouble), `Thumbs.db`,
/// editor swap and backup files (`*.swp`, `*.swo`, `*.swx`, `*~`, `.#*` locks), Hangar's own atomic-write
/// temporaries (`*.hangar-tmp`) and `.git`. This is the
/// one filter for "what the run sees": the copy of a skill into a run's workspace (and so the manifest
/// the autopilot's print is the hash of, #65), the eval fingerprints and [`fingerprint`] (the reload
/// trigger) all skip exactly these, so they can never disagree. A real hidden file (a skill's
/// `.config.json`) is not junk: the run reads it, so a change to it counts everywhere.
/// (Which *definition* files exist is another rule, `ignored_as_definition`, below.)
pub fn is_junk(name: &std::ffi::OsStr) -> bool {
    let n = name.to_string_lossy();
    matches!(n.as_ref(), ".DS_Store" | "Thumbs.db" | ".git")
        || n.starts_with("._")
        || n.starts_with(".#")
        || n.ends_with('~')
        || [".swp", ".swo", ".swx", ATOMIC_TMP_SUFFIX].iter().any(|e| n.ends_with(e))
}

/// A dot-named file or folder is never loaded as a definition (a `.hidden.yaml` in `automations/`).
/// This is about which definitions exist, not about what a run sees: see [`is_junk`].
fn ignored_as_definition(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

// A test's hand on the moment every definition has been read, to save a file there.
#[cfg(test)]
thread_local! {
    static AFTER_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
}

#[cfg(test)]
fn after_read_hook() {
    if let Some(f) = AFTER_READ.with(|h| h.borrow_mut().take()) {
        f();
    }
}

/// A fingerprint of every definition file (path, size, modification time): the
/// root YAML files, everything under `automations/`, `skills/` and
/// `guidelines/`, and each pack's `knowledge.yaml`. Nothing else in the home
/// (runtime data, knowledge sources, helper scripts, event files) can trigger a
/// reload.
pub fn fingerprint(root: &Path) -> u64 {
    fn stat(path: PathBuf, files: &mut Vec<(PathBuf, u64, Option<std::time::Duration>)>) {
        if let Ok(meta) = std::fs::metadata(&path)
            && meta.is_file()
        {
            let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            files.push((path, meta.len(), mtime));
        }
    }
    let mut files = Vec::new();
    for f in [layout::SETTINGS_FILE, layout::CONNECTORS_FILE, layout::ACTIONS_FILE, crate::profile::PROFILE_FILE] {
        stat(root.join(f), &mut files);
    }
    let mut stack: Vec<PathBuf> =
        [layout::AUTOMATIONS_DIR, layout::SKILLS_DIR, layout::GUIDELINES_DIR].iter().map(|d| root.join(d)).collect();
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.filter_map(Result::ok) {
            if is_junk(&e.file_name()) {
                continue;
            }
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(e.path());
            } else {
                stat(e.path(), &mut files);
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(root.join(layout::KNOWLEDGE_DIR)) {
        for e in rd.filter_map(Result::ok) {
            stat(e.path().join(layout::KNOWLEDGE_FILE), &mut files);
        }
    }
    files.sort();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    files.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().expect("has parent")).expect("mkdir");
        fs::write(p, text).expect("write");
    }

    fn home() -> tempfile::TempDir {
        let t = tempfile::tempdir().expect("tempdir");
        let r = t.path();
        write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [search]\n    draft: [draft]\n");
        write(r, "actions.yaml", "reply:\n  name: Reply\n  type: manual\n");
        write(r, "skills/verify/SKILL.md", "---\nname: Verify\ndescription: Check sigs.\n---\nSteps.");
        write(r, "guidelines/voice.md", "# Voice\n\nBe direct.");
        write(r, "knowledge/repo/knowledge.yaml", "name: Repo\nsources: [{ type: dir, path: /tmp }]\n");
        write(
            r,
            "automations/vote/automation.yaml",
            "name: Vote\nskills: [verify]\nguidelines: [voice]\nknowledge: [repo]\ncapabilities: { connectors: { gmail: draft } }\npermissions: { reply: approve }\nrunbook: runbook.md\n",
        );
        write(r, "automations/vote/runbook.md", "Do the thing.");
        write(r, "automations/vote/skills/local-one/SKILL.md", "# Local\n\nOnly here.");
        write(r, "automations/vote/guidelines/vote-format.md", "# Format\n\n+1 (non-binding).");
        t
    }

    #[test]
    fn a_definition_saved_while_the_registry_loads_makes_the_next_check_reload() {
        // R04-F004: the fingerprint is the files as they were before anything was read, so a file saved
        // after it was read is not "unchanged" afterwards.
        let t = home();
        let root = t.path().to_path_buf();
        AFTER_READ.with(|h| {
            let root = root.clone();
            *h.borrow_mut() =
                Some(Box::new(move || write(&root, "actions.yaml", "reply:\n  name: Reply, saved while loading\n  type: manual\n")));
        });
        let reg = Registry::load(&root);
        assert_eq!(reg.actions["reply"].name, "Reply", "the load read the file before the save");
        assert_ne!(fingerprint(&root), reg.fingerprint, "the save is seen as a change, so the next tick reloads it");
        let again = Registry::load(&root);
        assert_eq!(again.actions["reply"].name, "Reply, saved while loading");
        assert_eq!(fingerprint(&root), again.fingerprint);
    }

    #[test]
    fn a_clean_home_loads_without_problems() {
        let t = home();
        let reg = Registry::load(t.path());
        assert!(reg.problems.is_empty(), "{:#?}", reg.problems);
        let a = &reg.automations["vote"];
        assert_eq!(a.runbook.as_deref(), Some("Do the thing."));
        let r = reg.resolve("vote").expect("resolves");
        assert_eq!(r.skills.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["local-one", "verify"]);
        assert!(r.skills[0].is_local() && !r.skills[1].is_local());
        assert_eq!(r.guidelines.len(), 2);
        assert_eq!(r.knowledge[0].id, "repo");
        assert_eq!(r.connectors[0].tools, BTreeSet::from(["search".into(), "draft".into()]));
        assert!(r.missing.is_empty());
        assert_eq!(reg.used_by("skill", "verify"), ["vote"]);
        assert_eq!(reg.used_by("connector", "gmail"), ["vote"]);
    }

    #[test]
    fn an_overlay_is_the_home_as_a_write_would_leave_it_and_writes_nothing() {
        let t = home();
        let r = t.path();
        let before = fingerprint(r);
        let overlay: BTreeMap<String, Option<String>> = BTreeMap::from([
            ("automations/fresh/automation.yaml".into(), Some("name: Fresh\nrunbook: how.md\nskills: [extra]\n".into())),
            ("automations/fresh/how.md".into(), Some("Steps.".into())),
            ("automations/fresh/skills/own/SKILL.md".into(), Some("# Own\n\nHere.".into())),
            ("automations/fresh/guidelines/tone.md".into(), Some("# Tone\n\nKind.".into())),
            ("skills/extra/SKILL.md".into(), Some("# Extra\n\nMore.".into())),
            ("knowledge/docs/knowledge.yaml".into(), Some("name: Docs\nsources: [{ type: dir, path: /tmp }]\n".into())),
            ("actions.yaml".into(), Some("reply:\n  name: Reply, changed\n  type: manual\n".into())),
            // A file the overlay says is not there, and one too large.
            ("guidelines/voice.md".into(), None),
            ("automations/vote/runbook.md".into(), None),
            ("automations/big/automation.yaml".into(), Some("x".repeat(MAX_DEFINITION_BYTES as usize + 1))),
        ]);
        let reg = Registry::load_overlay(r, &overlay);
        let fresh = &reg.automations["fresh"];
        assert_eq!(fresh.runbook.as_deref(), Some("Steps."));
        assert!(fresh.local_skills.contains_key("own") && fresh.local_guidelines.contains_key("tone"));
        assert!(reg.skills.contains_key("extra") && reg.skills.contains_key("verify") && reg.knowledge.contains_key("docs"));
        assert_eq!(reg.actions["reply"].name, "Reply, changed");
        assert!(!reg.guidelines.contains_key("voice"), "an overlay can hide a file");
        assert!(reg.automations["vote"].runbook.is_none() && !reg.problems_for("automation", "vote").is_empty());
        assert!(reg.problems.iter().any(|p| p.file.contains("big") && p.message.contains("definitions are at most")));
        assert!(reg.automations.contains_key("vote"), "what the overlay leaves alone is as it was");
        // Nothing reached the disk.
        assert_eq!(fingerprint(r), before);
        assert!(!r.join("automations/fresh").exists());
        let plain = Registry::load(r);
        assert!(!plain.automations.contains_key("fresh") && plain.guidelines.contains_key("voice"));
    }

    #[test]
    fn a_missing_home_is_empty_not_an_error() {
        let reg = Registry::load("/nonexistent/hangar-home");
        assert!(reg.automations.is_empty() && reg.problems.is_empty());
        assert_eq!(reg.settings, Settings::default());
    }

    #[test]
    fn broken_definitions_are_reported_and_the_rest_still_loads() {
        let t = home();
        let r = t.path();
        write(r, "automations/broken/automation.yaml", "name: [oops");
        write(r, "automations/colon/automation.yaml", "name: x\ndescription: see: this\n");
        write(r, "automations/invalid/automation.yaml", "name: x\ntrigger: { type: schedule, cron: never }");
        write(r, "automations/Bad Name/automation.yaml", "name: x");
        fs::create_dir_all(r.join("automations/empty")).expect("mkdir");
        write(r, "skills/nofile/README.md", "x");
        let reg = Registry::load(r);
        assert!(reg.automations.contains_key("vote"));
        assert_eq!(reg.automations.len(), 1);
        assert!(reg.problems_for("automation", "colon")[0].message.contains("must be quoted"));
        for id in ["broken", "invalid", "empty", "colon"] {
            assert!(!reg.problems_for("automation", id).is_empty(), "{id}: {:#?}", reg.problems);
        }
        assert!(reg.problems.iter().any(|p| p.file.contains("Bad Name")));
        assert!(!reg.problems_for("skill", "nofile").is_empty());
    }

    #[test]
    fn dangling_links_and_excess_levels_are_reported() {
        let t = home();
        write(
            t.path(),
            "automations/vote/automation.yaml",
            "name: Vote\nskills: [ghost]\nknowledge: [nope]\ncapabilities: { connectors: { gmail: write, slack: read } }\npermissions: { tweet: auto }\nrunbook: missing.md\n",
        );
        let reg = Registry::load(t.path());
        let msgs: Vec<_> = reg.problems_for("automation", "vote").iter().map(|p| p.message.clone()).collect();
        for needle in ["skill:ghost", "knowledge:nope", "connector:slack", "goes up to `draft`", "tweet", "missing.md"] {
            assert!(msgs.iter().any(|m| m.contains(needle)), "missing {needle}: {msgs:#?}");
        }
        // Still loaded: links are reported, not fatal.
        assert!(reg.automations.contains_key("vote"));
    }

    #[test]
    fn path_grants_never_reach_hangar_itself() {
        let t = home();
        let r = t.path();
        let root = r.display();
        let parent = r.parent().expect("parent").display().to_string();
        write(
            r,
            "automations/tour/automation.yaml",
            &format!(
                "name: Tour\ncapabilities:\n  paths:\n    {root}: read\n    {parent}: read\n    {root}/automations: write\n    {root}/skills: read\n"
            ),
        );
        let reg = Registry::load(r);
        let messages: Vec<&str> = reg.problems_for("automation", "tour").iter().map(|p| p.message.as_str()).collect();
        assert_eq!(messages.len(), 3, "{messages:#?}");
        assert!(messages.iter().filter(|m| m.contains("contains this Hangar home")).count() == 2);
        assert!(messages.iter().any(|m| m.contains("/automations` is inside this Hangar home")));
        // Reading a definition folder is fine.
        assert!(!messages.iter().any(|m| m.contains("/skills`")));
    }

    fn msgs_of(reg: &Registry, id: &str) -> Vec<String> {
        reg.problems_for("automation", id).iter().map(|p| p.message.clone()).collect()
    }

    /// #40 Y5-F06: a write grant over a program Hangar starts outside a sandbox is a load problem.
    #[test]
    fn a_write_grant_over_a_program_hangar_runs_is_a_load_problem() {
        let t = home();
        let r = t.path();
        let work = tempfile::tempdir().expect("work");
        let w = work.path().display();
        write(r, "hangar.yaml", &format!("claude_binary: {w}/ai/claude\ncurl_binary: my-curl\n"));
        write(r, "actions.yaml", &format!("tell:\n  name: Tell\n  type: command\n  command: ['{w}/tools/bin/notify']\n"));
        write(
            r,
            "automations/grant/automation.yaml",
            &format!(
                "name: Grant\ncapabilities:\n  paths:\n    {w}/tools: write\n    {w}/ai: write\n    {w}/notes: write\n    {w}: read\n"
            ),
        );
        write(r, "automations/read/automation.yaml", &format!("name: Read\ncapabilities:\n  paths:\n    {w}/tools: read\n"));
        // A Hangar-run tool by path, an event source, a check, and a git knowledge source (`git` on PATH).
        write(
            r,
            "automations/more/automation.yaml",
            &format!(
                "name: More\ntrigger:\n  type: event\n  source: {{ type: command, command: ['{w}/src/poll'] }}\nhealth: [{{ name: c, command: ['{w}/chk/check'] }}]\nexecutor: {{ type: command, command: ['{w}/exe/run'] }}\ncapabilities:\n  tools:\n    - name: gh\n      run_by: hangar\n      commands: [{{ id: v, args: [pr, view] }}]\n  paths:\n    {w}/src: write\n    {w}/chk: write\n    {w}/exe: write\n"
            ),
        );
        let reg = Registry::load(r);
        let more = msgs_of(&reg, "more");
        write(
            r,
            "knowledge/repo/knowledge.yaml",
            "name: Repo\naccess: lookup\nsources: [{ type: git, path: /nowhere/clone }, { type: github, repo: a/b }, { type: url, url: 'https://example.org/docs' }]\n",
        );
        let again = Registry::load(r);
        assert!(again.knowledge.contains_key("repo"), "{:?}", again.problems);
        let programs: Vec<String> = crate::exposed::programs(&again).into_iter().map(|p| p.0).collect();
        for want in ["gh", "git", "codex", "agy", "my-curl"] {
            assert!(programs.iter().any(|p| p == want), "{want}: {programs:?}");
        }
        for dir in ["src", "chk", "exe"] {
            assert!(more.iter().any(|m| m.contains(&format!("/{dir}`"))), "{dir}: {more:#?}");
        }
        let msgs = |id: &str| msgs_of(&reg, id);
        let grant = msgs("grant");
        assert_eq!(grant.len(), 2, "{grant:#?}");
        assert!(grant.iter().any(|m| m.contains("tools") && m.contains("`") && m.contains("notify")), "{grant:#?}");
        assert!(grant.iter().any(|m| m.contains("/ai") && m.contains("outside any sandbox")), "{grant:#?}");
        assert!(msgs("read").is_empty(), "read-only is fine");
    }

    /// #40 Z3-F04: Hangar's own binary and the helpers it starts by name are covered too.
    #[test]
    fn a_write_grant_over_hangars_own_binary_is_a_load_problem() {
        let t = home();
        let r = t.path();
        let me = std::env::current_exe().expect("exe");
        let dir = me.parent().expect("folder").display();
        write(r, "automations/own/automation.yaml", &format!("name: Own\ncapabilities:\n  paths:\n    {dir}: write\n"));
        write(r, "automations/look/automation.yaml", &format!("name: Look\ncapabilities:\n  paths:\n    {dir}: read\n"));
        let reg = Registry::load(r);
        let own = msgs_of(&reg, "own");
        let name = me.display().to_string();
        assert!(own.iter().any(|m| m.contains(&format!("starts `{name}` outside any sandbox"))), "{own:#?}");
        assert!(msgs_of(&reg, "look").is_empty(), "read-only is fine");
        let programs: Vec<String> = crate::exposed::programs(&reg).into_iter().map(|p| p.0).collect();
        // The browser opener is started by name too (#88 T13-F006).
        for want in if cfg!(target_os = "macos") { &["ps", "lsof", "osascript", "open"][..] } else { &["ps", "lsof", "xdg-open"][..] } {
            assert!(programs.iter().any(|p| p == want), "{want}: {programs:?}");
        }
    }

    #[test]
    fn secrets_lift_only_named_secret_paths_and_settings_are_checked() {
        let t = home();
        let r = t.path();
        write(r, "hangar.yaml", "pass_env: [GOOD_NAME, 'bad name']\nsecret_paths_extra: [~/notes/private]\n");
        write(r, "automations/tour/automation.yaml", "name: Tour\ncapabilities:\n  secrets: [~/.ssh, ~/notes/private, ~/Documents]\n");
        let reg = Registry::load(r);
        let messages: Vec<&str> = reg.problems_for("automation", "tour").iter().map(|p| p.message.as_str()).collect();
        assert_eq!(
            messages,
            ["capabilities.secrets: `~/Documents` is not one of Hangar's secret paths (`hangar docs settings`); name one exactly"]
        );
        assert!(reg.problems.iter().any(|p| p.message.contains("`pass_env`: `bad name` is not a variable name")), "{:#?}", reg.problems);
    }

    #[test]
    fn fingerprint_changes_with_definitions_but_not_runtime_data() {
        let t = home();
        let before = fingerprint(t.path());
        write(t.path(), "runs/r1/transcript.jsonl", "{}");
        write(t.path(), "state/hangar.db", "x");
        assert_eq!(before, fingerprint(t.path()));
        // Knowledge sources, event files and helper scripts are not definitions.
        write(t.path(), "knowledge/notes/src/a.md", "content");
        write(t.path(), "events/vote.jsonl", "{}");
        write(t.path(), "bin/tool.py", "print()");
        assert_eq!(before, fingerprint(t.path()));
        write(t.path(), "guidelines/new.md", "# New");
        let after_guideline = fingerprint(t.path());
        assert_ne!(before, after_guideline);
        write(t.path(), "knowledge/notes/knowledge.yaml", "name: Notes");
        assert_ne!(after_guideline, fingerprint(t.path()));
    }
}
