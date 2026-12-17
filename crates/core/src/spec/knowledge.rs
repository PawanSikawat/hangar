//! `knowledge/<id>/knowledge.yaml`: a knowledge pack.
//!
//! Knowledge is deep, changing context (a codebase, a project's principles,
//! decisions in a mailing list). A pack names its sources; automations that link
//! it get read access to the source paths and a description of what is where.
//! Hangar keeps git sources fresh; distilling notes from them is an automation's
//! job, not the engine's.

use serde::{Deserialize, Serialize};

use super::parse_cron;
use crate::enums::Trust;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnowledgeSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// What the pack is for, so an agent knows when to use it.
    #[serde(default)]
    pub purpose: String,
    pub sources: Vec<SourceSpec>,
    /// When to refresh the sources (cron, five fields).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<String>,
    /// Older than this, health checks warn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_staleness_hours: Option<u64>,
    #[serde(default)]
    pub trust: Trust,
    /// How runs reach it (#15): `paths` (read grants on its folders, the
    /// default), `lookup` (only Hangar's knowledge tool) or `both`.
    #[serde(default, skip_serializing_if = "is_paths")]
    pub access: Access,
    /// Labels for finding and filtering packs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

impl KnowledgeSpec {
    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        if self.name.trim().is_empty() {
            p.push("`name` is empty".into());
        }
        if self.sources.is_empty() {
            p.push("`sources` is empty".into());
        }
        for (i, s) in self.sources.iter().enumerate() {
            s.validate(&format!("sources[{i}]"), &mut p);
        }
        if let Some(cron) = &self.refresh {
            if let Err(e) = parse_cron(cron) {
                p.push(format!("refresh: {e}"));
            }
        }
        if self.max_staleness_hours == Some(0) {
            p.push("`max_staleness_hours` must be above 0".into());
        }
        p
    }
}

/// One source of knowledge. Tagged so new kinds can be added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceSpec {
    /// A local git clone; refreshed with `git pull --ff-only` when `pull` is set.
    Git {
        path: String,
        #[serde(default = "pull_default")]
        pull: bool,
    },
    /// A local directory of notes or documents.
    Dir { path: String },
    /// A web page or API the agent may read.
    Url { url: String },
}

crate::str_enum! {
    /// How runs reach a pack.
    #[derive(Default)]
    pub enum Access {
        /// Read grants on its folders.
        #[default]
        Paths => "paths",
        /// Only Hangar's knowledge tool, over its index (no folder grant).
        Lookup => "lookup",
        /// Both.
        Both => "both",
    }
}

impl Access {
    /// Runs get the folders.
    pub fn paths(self) -> bool {
        self != Access::Lookup
    }
    /// Runs get the knowledge tool.
    pub fn lookup(self) -> bool {
        self != Access::Paths
    }
}

fn is_paths(a: &Access) -> bool {
    *a == Access::Paths
}

fn pull_default() -> bool {
    true
}

impl SourceSpec {
    /// The local path, for sources that have one.
    pub fn path(&self) -> Option<&str> {
        match self {
            SourceSpec::Git { path, .. } | SourceSpec::Dir { path } => Some(path),
            SourceSpec::Url { .. } => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            SourceSpec::Git { .. } => "git",
            SourceSpec::Dir { .. } => "dir",
            SourceSpec::Url { .. } => "url",
        }
    }

    /// A short human description.
    pub fn label(&self) -> String {
        match self {
            SourceSpec::Git { path, .. } => format!("git clone at {path}"),
            SourceSpec::Dir { path } => format!("directory {path}"),
            SourceSpec::Url { url } => url.clone(),
        }
    }

    fn validate(&self, field: &str, p: &mut Vec<String>) {
        match self {
            SourceSpec::Git { path, .. } | SourceSpec::Dir { path } if path.trim().is_empty() => {
                p.push(format!("{field}: `path` is empty"));
            }
            SourceSpec::Url { url } if !(url.starts_with("https://") || url.starts_with("http://")) => {
                p.push(format!("{field}: `url` must start with http:// or https://"));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yaml;

    #[test]
    fn a_pack_parses_and_validates() {
        let k: KnowledgeSpec = yaml::from_str(
            r#"
name: Project repo
purpose: Source of truth for how the code works.
sources:
  - { type: git, path: ~/src/project }
  - { type: dir, path: ~/notes/project }
  - { type: url, url: https://example.org/docs }
refresh: "0 2 * * *"
max_staleness_hours: 24
trust: high
"#,
        )
        .expect("parses");
        assert!(k.validate().is_empty(), "{:?}", k.validate());
        assert_eq!(k.sources[0], SourceSpec::Git { path: "~/src/project".into(), pull: true });
        assert_eq!(k.sources[2].path(), None);
    }

    #[test]
    fn problems_are_reported() {
        let k: KnowledgeSpec = yaml::from_str("name: x\nsources: [{ type: url, url: ftp://x }]\nrefresh: soon").expect("parses");
        let p = k.validate();
        assert!(p.iter().any(|m| m.contains("url")), "{p:?}");
        assert!(p.iter().any(|m| m.contains("refresh")), "{p:?}");
    }
}
