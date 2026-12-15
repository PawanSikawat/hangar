//! Edits to definition files made from the app. Today: tags on automations,
//! skills, guidelines and knowledge packs.
//!
//! Definitions are hand-written files and stay the source of truth, so an edit
//! changes only the part being edited (see `hangar_core::tag_edit`), is written
//! atomically, and is undone if the file would no longer load.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hangar_core::layout;
use hangar_core::registry::{Automation, Registry};
use hangar_core::spec::Doc;
use hangar_core::tag_edit::{clean_tags, set_front_matter_tags, set_yaml_tags};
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
    fn file(&self, reg: &Registry) -> Result<(PathBuf, bool)> {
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

/// Write `text` to `path` through a temporary file, so a crash never leaves
/// half a definition behind.
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("{}.hangar-tmp", path.extension().and_then(|e| e.to_str()).unwrap_or("txt")));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

impl Engine {
    /// Replace a definition's tags. Returns the tags as saved (cleaned).
    pub async fn set_tags(&self, target: &TagTarget, tags: Vec<String>) -> Result<Vec<String>> {
        let tags = clean_tags(tags).map_err(EngineError::Invalid)?;
        let before = self.registry();
        let (path, front_matter) = target.file(&before)?;
        let rel = self.layout().relative(&path);
        let io = |e: std::io::Error| EngineError::Io(format!("{rel}: {e}"));
        let original = std::fs::read_to_string(&path).map_err(io)?;
        let edited = if front_matter {
            set_front_matter_tags(&original, &tags).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")))?
        } else {
            set_yaml_tags(&original, &tags)
        };
        if edited != original {
            write_atomic(&path, &edited).map_err(io)?;
            let after = self.reload();
            let broke = |reg: &Registry| reg.problems.iter().any(|p| p.file == rel);
            if broke(&after) && !broke(&before) {
                write_atomic(&path, &original).map_err(io)?;
                self.reload();
                return Err(EngineError::Invalid(format!("{rel} would not load with these tags, so nothing was changed")));
            }
        }
        self.audit("me", "definition.tagged", target.subject(), json!({ "tags": tags, "file": rel })).await;
        Ok(tags)
    }
}
