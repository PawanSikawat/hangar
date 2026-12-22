//! The catalog: every automation, skill, guideline and knowledge pack with
//! what it is for (its description), so a person or an AI tool can decide what
//! to reuse without opening each file (`hangar catalog`, `GET /catalog`).

use hangar_core::spec::automation::LifecycleSpec;
use serde::Serialize;

use crate::Engine;
use crate::definitions::TagTarget;
use crate::describe::{DescState, written_description};

/// One definition in the catalog.
#[derive(Debug, Clone, Serialize)]
pub struct CatalogEntry {
    /// `automation`, `skill`, `guideline` or `knowledge`.
    pub kind: &'static str,
    pub id: String,
    /// The automation a local skill or guideline belongs to.
    pub automation: Option<String>,
    pub name: String,
    /// What it is for; empty when it has none yet.
    pub description: String,
    pub description_state: Option<DescState>,
    pub tags: Vec<String>,
    /// Automations that use it (skills, guidelines, knowledge).
    pub used_by: Vec<String>,
    /// The file, relative to the home.
    pub file: String,
    /// Automations: trigger kind, AI tool and lifecycle in a few words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<String>,
}

impl<S: crate::Scope> Engine<S> {
    /// Every definition, automations first.
    pub async fn catalog(&self) -> Vec<CatalogEntry> {
        let reg = self.registry();
        let states = self.description_statuses().await;
        let mut out = Vec::new();
        for t in TagTarget::all(&reg) {
            let Ok((path, fm)) = t.file(&reg) else { continue };
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let description = written_description(&text, fm).unwrap_or_default();
            let mut e = CatalogEntry {
                kind: t.kind(),
                id: String::new(),
                automation: None,
                name: String::new(),
                description,
                description_state: states.get(&t.key()).map(|s| s.state),
                tags: vec![],
                used_by: vec![],
                file: self.layout().relative(&path),
                trigger: None,
                agent: None,
                lifecycle: None,
            };
            match &t {
                TagTarget::Automation(id) => {
                    let Some(a) = reg.automations.get(id) else { continue };
                    e.id.clone_from(id);
                    e.name.clone_from(&a.spec.name);
                    e.tags.clone_from(&a.spec.tags);
                    e.trigger = Some(a.spec.trigger.kind());
                    e.agent = Some(reg.executor_of(&a.spec).kind().to_string());
                    e.lifecycle = Some(match &a.spec.lifecycle {
                        None => "not described".into(),
                        Some(LifecycleSpec::Single) => "single: each run is its own case".into(),
                        Some(LifecycleSpec::Case(l)) => format!("one case is {}; done when {}", l.case.trim(), l.done_when.trim()),
                    });
                }
                TagTarget::Skill { id, automation } | TagTarget::Guideline { id, automation } => {
                    let skill = matches!(t, TagTarget::Skill { .. });
                    let doc = match (automation, skill) {
                        (Some(a), true) => reg.automations.get(a).and_then(|a| a.local_skills.get(id)),
                        (Some(a), false) => reg.automations.get(a).and_then(|a| a.local_guidelines.get(id)),
                        (None, true) => reg.skills.get(id),
                        (None, false) => reg.guidelines.get(id),
                    };
                    let Some(d) = doc else { continue };
                    e.id.clone_from(id);
                    e.automation.clone_from(automation);
                    e.name.clone_from(&d.name);
                    e.tags.clone_from(&d.tags);
                    e.used_by = match automation {
                        Some(a) => vec![a.clone()],
                        None => reg.used_by(t.kind(), id).into_iter().map(String::from).collect(),
                    };
                }
                TagTarget::Knowledge(id) => {
                    let Some(k) = reg.knowledge.get(id) else { continue };
                    e.id.clone_from(id);
                    e.name.clone_from(&k.spec.name);
                    e.tags.clone_from(&k.spec.tags);
                    e.used_by = reg.used_by("knowledge", id).into_iter().map(String::from).collect();
                }
            }
            out.push(e);
        }
        out
    }
}
