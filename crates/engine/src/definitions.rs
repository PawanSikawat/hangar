//! Edits to definition files made from the app: tags on automations, skills,
//! guidelines and knowledge packs; an automation's AI tool; and the AI tool
//! settings in `hangar.yaml`.
//!
//! Definitions are hand-written files and stay the source of truth, so an edit
//! changes only the part being edited (see `hangar_core::tag_edit`), is written
//! atomically, and is undone if the file would no longer load.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hangar_core::enums::Agent;
use hangar_core::layout;
use hangar_core::registry::{Automation, Registry};
use hangar_core::spec::Doc;
use hangar_core::spec::automation::ExecutorSpec;
use hangar_core::spec::settings::AgentSettings;
use hangar_core::tag_edit::{add_capability, clean_tags, line_diff, set_front_matter_tags, set_top_entry, set_yaml_tags};
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// A definition that carries tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagTarget {
    Automation(String),
    /// A skill: global, or local to `automation`.
    Skill {
        id: String,
        automation: Option<String>,
    },
    /// A guideline: global, or local to `automation`.
    Guideline {
        id: String,
        automation: Option<String>,
    },
    Knowledge(String),
}

impl TagTarget {
    /// Every definition that carries tags and a description.
    pub fn all(reg: &Registry) -> Vec<TagTarget> {
        let mut out: Vec<TagTarget> = reg.automations.keys().map(|id| TagTarget::Automation(id.clone())).collect();
        out.extend(reg.skills.keys().map(|id| TagTarget::Skill { id: id.clone(), automation: None }));
        out.extend(reg.guidelines.keys().map(|id| TagTarget::Guideline { id: id.clone(), automation: None }));
        for a in reg.automations.values() {
            out.extend(a.local_skills.keys().map(|id| TagTarget::Skill { id: id.clone(), automation: Some(a.id.clone()) }));
            out.extend(a.local_guidelines.keys().map(|id| TagTarget::Guideline { id: id.clone(), automation: Some(a.id.clone()) }));
        }
        out.extend(reg.knowledge.keys().map(|id| TagTarget::Knowledge(id.clone())));
        out
    }

    /// `automation`, `skill`, `guideline` or `knowledge`.
    pub fn kind(&self) -> &'static str {
        match self {
            TagTarget::Automation(_) => "automation",
            TagTarget::Skill { .. } => "skill",
            TagTarget::Guideline { .. } => "guideline",
            TagTarget::Knowledge(_) => "knowledge",
        }
    }

    /// A stable key: `kind:id`, or `kind:id@automation` for a local document.
    pub fn key(&self) -> String {
        match self {
            TagTarget::Skill { automation: Some(a), .. } | TagTarget::Guideline { automation: Some(a), .. } => {
                format!("{}@{a}", self.subject())
            }
            _ => self.subject(),
        }
    }

    /// The audit-log subject, `kind:id`.
    fn subject(&self) -> String {
        match self {
            TagTarget::Automation(id) => format!("automation:{id}"),
            TagTarget::Skill { id, .. } => format!("skill:{id}"),
            TagTarget::Guideline { id, .. } => format!("guideline:{id}"),
            TagTarget::Knowledge(id) => format!("knowledge:{id}"),
        }
    }

    /// The file holding the definition, and whether its tags live in front matter.
    pub(crate) fn file(&self, reg: &Registry) -> Result<(PathBuf, bool)> {
        let found = match self {
            TagTarget::Automation(id) => reg.automations.get(id).map(|a| (a.dir.join(layout::AUTOMATION_FILE), false)),
            TagTarget::Skill { id, automation } => {
                find_doc(reg, &reg.skills, |a| &a.local_skills, id, automation.as_deref()).map(|d| (d.path.clone(), true))
            }
            TagTarget::Guideline { id, automation } => {
                find_doc(reg, &reg.guidelines, |a| &a.local_guidelines, id, automation.as_deref()).map(|d| (d.path.clone(), true))
            }
            TagTarget::Knowledge(id) => reg.knowledge.get(id).map(|k| (k.dir.join(layout::KNOWLEDGE_FILE), false)),
        };
        found.ok_or_else(|| EngineError::NotFound(self.subject().replace(':', " ")))
    }
}

/// A global document, or the one local to `owner`.
fn find_doc<'a>(
    reg: &'a Registry,
    global: &'a BTreeMap<String, Doc>,
    local: fn(&Automation) -> &BTreeMap<String, Doc>,
    id: &str,
    owner: Option<&str>,
) -> Option<&'a Doc> {
    match owner {
        Some(a) => reg.automations.get(a).and_then(|a| local(a).get(id)),
        None => global.get(id),
    }
}

/// Write `text` to `path` through a new temporary file, so a crash never
/// leaves half a definition behind, but only if the file still holds
/// `expected` (the owner may have saved it in an editor meanwhile). A
/// symlinked definition is written where it points, with its permissions.
fn write_atomic(path: &Path, text: &str, expected: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let current = match std::fs::read_to_string(&target) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    if current != expected {
        return Err(std::io::Error::other("the file changed on disk meanwhile; nothing was written"));
    }
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("definition");
    let tmp = target.with_file_name(format!(".{name}.{}.hangar-tmp", hangar_core::model::new_id()));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = f.write_all(text.as_bytes()).and_then(|()| f.sync_all());
    if let Ok(meta) = std::fs::metadata(&target) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    match written.and_then(|()| std::fs::rename(&tmp, &target)) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// What a one-click fix adds to an automation's capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantKind {
    /// A program, to `capabilities.tools`.
    Tool,
    /// A host, to `capabilities.network`.
    Host,
}

/// A YAML scalar, quoted when it is not a plain word.
fn scalar(v: &str) -> String {
    if !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '~')) {
        v.to_string()
    } else {
        serde_json::to_string(v).unwrap_or_default()
    }
}

/// `{ a: x, b: y }` from the pairs that have a value.
fn flow(pairs: &[(&str, Option<String>)]) -> String {
    let parts: Vec<String> = pairs.iter().filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}: {v}"))).collect();
    format!("{{ {} }}", parts.join(", "))
}

/// The `executor:` line for an AI tool.
fn executor_entry(spec: &ExecutorSpec) -> String {
    let budget = match spec {
        ExecutorSpec::Claude { max_budget_usd, .. } => max_budget_usd.map(|b| b.to_string()),
        _ => None,
    };
    format!(
        "executor: {}",
        flow(&[
            ("type", Some(spec.kind().to_string())),
            ("model", spec.model().map(scalar)),
            ("effort", spec.effort().map(scalar)),
            ("max_budget_usd", budget),
        ])
    )
}

/// The `agents:` entry of `hangar.yaml`, or `None` when nothing is set.
fn agents_entry(agents: &BTreeMap<Agent, AgentSettings>) -> Option<String> {
    let lines: Vec<String> = agents
        .iter()
        .filter(|(_, a)| a.binary.is_some() || a.model.is_some() || a.effort.is_some())
        .map(|(id, a)| {
            format!(
                "  {id}: {}",
                flow(&[
                    ("binary", a.binary.as_deref().map(scalar)),
                    ("model", a.model.as_deref().map(scalar)),
                    ("effort", a.effort.as_deref().map(scalar)),
                ])
            )
        })
        .collect();
    (!lines.is_empty()).then(|| format!("agents:\n{}", lines.join("\n")))
}

/// A model name as typed: trimmed, `None` when empty.
/// A program name: letters, digits, `.`, `_`, `+`, `-`; not an option.
fn is_program_name(v: &str) -> bool {
    !v.is_empty() && v.len() <= 64 && !v.starts_with(['-', '.']) && v.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

/// A host name (`pypi.org`, `files.pythonhosted.org`), optionally with one
/// leading `*.` for its subdomains; never `*` alone or a bare word.
fn is_host_name(v: &str) -> bool {
    let name = v.strip_prefix("*.").unwrap_or(v);
    let labels: Vec<&str> = name.split('.').collect();
    labels.len() >= 2
        && name.len() <= 253
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// A model name: one word that cannot be taken for an option.
pub(crate) fn clean_model(model: Option<String>) -> Result<Option<String>> {
    let Some(m) = model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()) else { return Ok(None) };
    if m.contains(char::is_whitespace) || m.len() > 80 || m.starts_with('-') {
        return Err(EngineError::Invalid(format!("`{m}` is not a model name")));
    }
    Ok(Some(m))
}

fn clean_effort(agent: Agent, effort: Option<String>) -> Result<Option<String>> {
    let Some(e) = effort.map(|e| e.trim().to_string()).filter(|e| !e.is_empty()) else { return Ok(None) };
    if !agent.efforts().contains(&e.as_str()) {
        return Err(EngineError::Invalid(format!("{} has no effort `{e}` ({})", agent.name(), agent.efforts().join(", "))));
    }
    Ok(Some(e))
}

impl Engine {
    /// Rewrite one definition file: `edit` gets the text and returns the new
    /// text. Written atomically; undone if the file then has new problems.
    pub(crate) async fn edit_definition(&self, path: &Path, edit: impl FnOnce(&str) -> Result<String>, what: &str) -> Result<String> {
        let before = self.registry();
        let rel = self.layout().relative(path);
        let io = |e: std::io::Error| EngineError::Io(format!("{rel}: {e}"));
        let original = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && rel == layout::SETTINGS_FILE => String::new(),
            Err(e) => return Err(io(e)),
        };
        let edited = edit(&original)?;
        if edited != original {
            write_atomic(path, &edited, &original).map_err(io)?;
            let after = self.reload();
            // Undone if the file has any problem it did not have before (not
            // just more of them: one new problem can replace an old one).
            let problems = |reg: &Registry| reg.problems.iter().filter(|p| p.file == rel).map(|p| p.message.clone()).collect::<Vec<_>>();
            let old = problems(&before);
            if problems(&after).iter().any(|p| !old.contains(p)) {
                write_atomic(path, &original, &edited).map_err(io)?;
                self.reload();
                let why = after.problems.iter().find(|p| p.file == rel).map(|p| format!(": {}", p.message)).unwrap_or_default();
                return Err(EngineError::Invalid(format!("{rel} would not load with {what}{why}, so nothing was changed")));
            }
        }
        Ok(rel)
    }

    /// Run an automation on another AI tool from now on: rewrites its
    /// `executor:` entry. Refused for a tool that cannot confine it.
    pub async fn set_automation_agent(
        &self,
        id: &str,
        agent: Agent,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<ExecutorSpec> {
        let reg = self.registry();
        let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let current = reg.executor_of(&a.spec);
        if current.agent().is_none() {
            return Err(EngineError::Invalid("this automation runs a command, not an AI tool".into()));
        }
        if let Some(r) = reg.resolve(id) {
            if let Some(why) = hangar_core::compat::incompatibilities(&r, agent).first() {
                return Err(EngineError::Invalid(format!("{} cannot run this automation: it {why}", agent.name())));
            }
        }
        let mut spec = ExecutorSpec::for_agent(agent, clean_model(model)?, clean_effort(agent, effort)?);
        if let (ExecutorSpec::Claude { max_budget_usd: keep, .. }, ExecutorSpec::Claude { max_budget_usd, .. }) = (&current, &mut spec) {
            *max_budget_usd = *keep;
        }
        let entry = executor_entry(&spec);
        let path = a.dir.join(layout::AUTOMATION_FILE);
        let rel = self
            .edit_definition(
                &path,
                |t| Ok(set_top_entry(t, "executor", Some(&entry), &["trigger", "tags", "description", "name"])),
                "this AI tool",
            )
            .await?;
        self.audit(
            "me",
            "definition.agent_changed",
            format!("automation:{id}"),
            json!({ "agent": agent, "model": spec.model(), "effort": spec.effort(), "file": rel }),
        )
        .await;
        Ok(spec)
    }

    /// The AI tool for automations without an `executor:` and for triage.
    /// Refused while an automation that relies on the default could not run on it.
    pub async fn set_default_agent(&self, agent: Agent) -> Result<()> {
        let reg = self.registry();
        let stuck: Vec<String> = reg
            .automations
            .values()
            .filter(|a| a.spec.executor.is_none())
            .filter_map(|a| reg.resolve(&a.id))
            .filter(|r| !hangar_core::compat::incompatibilities(r, agent).is_empty())
            .map(|r| r.automation.id.clone())
            .collect();
        if !stuck.is_empty() {
            return Err(EngineError::Invalid(format!(
                "{} has no `executor:` and needs Claude Code ({}); give {} `executor: {{ type: claude }}` first",
                stuck.join(", "),
                "connectors or limited tools",
                if stuck.len() == 1 { "it" } else { "them" }
            )));
        }
        let line = format!("default_agent: {agent}");
        let rel = self
            .edit_definition(&self.layout().settings(), |t| Ok(set_top_entry(t, "default_agent", Some(&line), &[])), "this default")
            .await?;
        self.audit("me", "settings.default_agent", "settings".into(), json!({ "agent": agent, "file": rel })).await;
        Ok(())
    }

    /// A tool's default model and effort (used where an automation sets none).
    pub async fn set_agent_defaults(&self, agent: Agent, model: Option<String>, effort: Option<String>) -> Result<AgentSettings> {
        let mut agents = self.registry().settings.agents.clone();
        let entry = agents.entry(agent).or_default();
        entry.model = clean_model(model)?;
        entry.effort = clean_effort(agent, effort)?;
        let saved = entry.clone();
        let text = agents_entry(&agents);
        let rel = self
            .edit_definition(&self.layout().settings(), |t| Ok(set_top_entry(t, "agents", text.as_deref(), &[])), "these defaults")
            .await?;
        self.audit(
            "me",
            "settings.agent_defaults",
            format!("agent:{agent}"),
            json!({ "model": saved.model, "effort": saved.effort, "file": rel }),
        )
        .await;
        Ok(saved)
    }

    /// Grant an automation one more program (`tools`) or host (`network`): a
    /// one-click fix for a refused command. `dry_run` only returns the change.
    /// Returns the changed lines and the file.
    pub async fn add_grant(&self, id: &str, kind: GrantKind, value: &str, dry_run: bool) -> Result<(String, String)> {
        let value = value.trim();
        // Exactly one plain name: no wildcard, list or YAML syntax can make one
        // click grant more than the one program or host the owner saw.
        let ok = match kind {
            GrantKind::Tool => is_program_name(value),
            GrantKind::Host => is_host_name(value),
        };
        if !ok {
            return Err(EngineError::Invalid(format!(
                "`{value}` is not a {}",
                if kind == GrantKind::Tool { "program name" } else { "host name" }
            )));
        }
        let reg = self.registry();
        let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let path = a.dir.join(layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&path);
        let original = std::fs::read_to_string(&path)?;
        let key = if kind == GrantKind::Tool { "tools" } else { "network" };
        let edited = add_capability(&original, key, value).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")))?;
        let diff = line_diff(&original, &edited);
        if dry_run {
            return Ok((diff, rel));
        }
        self.edit_definition(&path, |t| add_capability(t, key, value).map_err(EngineError::Invalid), &format!("{key} {value}")).await?;
        self.audit("me", "definition.granted", format!("automation:{id}"), json!({ "kind": key, "value": value, "file": rel })).await;
        Ok((diff, rel))
    }

    /// Replace a definition's tags. Returns the tags as saved (cleaned). Returns the tags as saved (cleaned).
    pub async fn set_tags(&self, target: &TagTarget, tags: Vec<String>) -> Result<Vec<String>> {
        let tags = clean_tags(tags).map_err(EngineError::Invalid)?;
        let (path, front_matter) = target.file(&self.registry())?;
        let rel = self
            .edit_definition(
                &path,
                |t| {
                    if front_matter { set_front_matter_tags(t, &tags).map_err(EngineError::Invalid) } else { Ok(set_yaml_tags(t, &tags)) }
                },
                "these tags",
            )
            .await?;
        self.audit("me", "definition.tagged", target.subject(), json!({ "tags": tags, "file": rel })).await;
        Ok(tags)
    }
}
