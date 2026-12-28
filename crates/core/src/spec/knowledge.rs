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
    /// Values the default AI tool writes per document (#15 slice 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derive: Option<DeriveSpec>,
    /// Labels for finding and filtering packs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

impl KnowledgeSpec {
    /// The trust its text is served with: low when a Drive folder or a
    /// Confluence page tree feeds it (anyone who can add a file to the
    /// folder, or a page under the tree, adds a document).
    pub fn served_trust(&self) -> Trust {
        if self.sources.iter().any(SourceSpec::shared) { Trust::Low } else { self.trust }
    }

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
        if let Some(cron) = &self.refresh
            && let Err(e) = parse_cron(cron)
        {
            p.push(format!("refresh: {e}"));
        }
        if self.max_staleness_hours == Some(0) {
            p.push("`max_staleness_hours` must be above 0".into());
        }
        if let Some(d) = &self.derive {
            d.validate(&mut p);
        }
        if self.access == Access::Paths {
            for kind in ["github", "gdoc", "gdrive", "confluence", "notion"] {
                if self.sources.iter().any(|s| s.kind() == kind) {
                    p.push(format!("a `{kind}` source is read only through Hangar's index: set `access: lookup` or `both`"));
                }
            }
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
    /// A web page or API the agent may read (and, `https` only, that Hangar indexes).
    Url { url: String },
    /// A folder of a GitHub repository, indexed by Hangar with the owner's
    /// `gh` login, without a clone (#15). Runs never get GitHub access from it.
    Github {
        /// `owner/name`.
        repo: String,
        /// A folder in the repository (empty: all of it).
        #[serde(default)]
        path: String,
        /// A branch, tag or commit.
        #[serde(rename = "ref", default = "main_ref")]
        git_ref: String,
    },
    /// One Google Doc (or text or Markdown file) read through the owner's
    /// Drive connector, every call pinned by Hangar (#15 slice 3b).
    Gdoc {
        /// An entry of `connectors.yaml` whose `read` level lists the Drive tools.
        connector: String,
        file: String,
    },
    /// The documents directly in one Drive folder, through the same
    /// connector; served at trust low (anyone who can add a file adds one).
    Gdrive { connector: String, folder: String },
    /// One Confluence page, or with `tree` the page and the pages under it,
    /// read through the owner's Atlassian connector, every call pinned by
    /// Hangar (#15 slice 3c). A tree is served at trust low.
    Confluence {
        /// An entry of `connectors.yaml` whose `read` level lists the Confluence tools.
        connector: String,
        /// `<name>.atlassian.net`: every answer must come from it.
        site: String,
        /// The page id (digits).
        page: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tree: bool,
    },
    /// One Notion page, or with `tree` the page and the pages under it, read through the owner's Notion
    /// connector, every call pinned by Hangar (#90 slice 3). A tree is served at trust low.
    Notion {
        /// An entry of `connectors.yaml` whose `read` level lists `notion-fetch`.
        connector: String,
        /// The page's id (dashed or not) or its address (`app.notion.com/p/…`, `notion.so`, `*.notion.site`).
        page: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tree: bool,
        /// The workspace, when the connection covers several (passed on every call).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<String>,
    },
}

fn main_ref() -> String {
    "main".into()
}

/// `derive:` (#15 slice 2): one value per document, written by the default
/// AI tool with no tools, recomputed only when its inputs changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeriveSpec {
    /// What this pack's derivations may spend a month, beside the home's caps.
    pub max_usd_per_month: f64,
    /// Documents with a value, at most.
    #[serde(default = "max_values_default")]
    pub max_values: u32,
    pub each: Vec<Derivation>,
}

/// One derivation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Derivation {
    pub name: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

fn max_values_default() -> u32 {
    200
}

/// Derivations a pack may have.
pub const MAX_DERIVATIONS: usize = 2;
/// The longest derivation prompt.
pub const MAX_DERIVE_PROMPT: usize = 1000;

impl DeriveSpec {
    fn validate(&self, p: &mut Vec<String>) {
        if !(self.max_usd_per_month > 0.0 && self.max_usd_per_month.is_finite()) {
            p.push("derive: `max_usd_per_month` must be above 0".into());
        }
        if self.max_values == 0 || self.max_values > 5000 {
            p.push("derive: `max_values` must be between 1 and 5000".into());
        }
        if self.each.is_empty() || self.each.len() > MAX_DERIVATIONS {
            p.push(format!("derive: `each` needs 1 to {MAX_DERIVATIONS} derivations"));
        }
        let mut seen = std::collections::HashSet::new();
        for d in &self.each {
            let ok = d.name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && d.name.len() <= 40
                && d.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !ok {
                p.push(format!("derive: `{}` is not a name (lowercase letters, digits and -)", d.name));
            }
            if !seen.insert(&d.name) {
                p.push(format!("derive: `{}` is named twice", d.name));
            }
            if d.prompt.trim().is_empty() || d.prompt.chars().count() > MAX_DERIVE_PROMPT {
                p.push(format!("derive: `{}`'s prompt must be 1 to {MAX_DERIVE_PROMPT} characters", d.name));
            }
            if let Some(m) = &d.model
                && crate::outside::model_problem(m).is_some()
            {
                p.push(format!("derive: `{}`'s model is not a model name", d.name));
            }
        }
    }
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
            SourceSpec::Url { .. }
            | SourceSpec::Github { .. }
            | SourceSpec::Gdoc { .. }
            | SourceSpec::Gdrive { .. }
            | SourceSpec::Confluence { .. }
            | SourceSpec::Notion { .. } => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            SourceSpec::Git { .. } => "git",
            SourceSpec::Dir { .. } => "dir",
            SourceSpec::Url { .. } => "url",
            SourceSpec::Github { .. } => "github",
            SourceSpec::Gdoc { .. } => "gdoc",
            SourceSpec::Gdrive { .. } => "gdrive",
            SourceSpec::Confluence { .. } => "confluence",
            SourceSpec::Notion { .. } => "notion",
        }
    }

    /// Whether Hangar fetches it over the network to index it (#15).
    pub fn remote(&self) -> bool {
        !matches!(self, SourceSpec::Git { .. } | SourceSpec::Dir { .. })
    }

    /// Whether anyone with write access to the place can add a document: a
    /// Drive folder, a Confluence page tree. Its documents are served at
    /// trust low, whatever the pack says.
    pub fn shared(&self) -> bool {
        matches!(self, SourceSpec::Gdrive { .. } | SourceSpec::Confluence { tree: true, .. } | SourceSpec::Notion { tree: true, .. })
    }

    /// The connector it is read through (#15 slice 3b).
    pub fn connector(&self) -> Option<&str> {
        match self {
            SourceSpec::Gdoc { connector, .. }
            | SourceSpec::Gdrive { connector, .. }
            | SourceSpec::Confluence { connector, .. }
            | SourceSpec::Notion { connector, .. } => Some(connector),
            _ => None,
        }
    }

    /// A short human description.
    pub fn label(&self) -> String {
        match self {
            SourceSpec::Git { path, .. } => format!("git clone at {path}"),
            SourceSpec::Dir { path } => format!("directory {path}"),
            SourceSpec::Url { url } => url.clone(),
            SourceSpec::Github { repo, path, git_ref } => {
                format!("{repo}{}{path} @ {git_ref}", if path.is_empty() { "" } else { " · " })
            }
            SourceSpec::Gdoc { file, .. } => format!("Google Doc {file}"),
            SourceSpec::Gdrive { folder, .. } => format!("Drive folder {folder}"),
            SourceSpec::Confluence { site, page, tree: false, .. } => format!("Confluence page {page} on {site}"),
            SourceSpec::Confluence { site, page, tree: true, .. } => format!("Confluence page {page} and the pages under it on {site}"),
            SourceSpec::Notion { page, tree: false, .. } => {
                format!("Notion page {}", crate::knotion::page_id(page).unwrap_or_else(|_| page.clone()))
            }
            SourceSpec::Notion { page, tree: true, .. } => {
                format!("Notion page {} and the pages under it", crate::knotion::page_id(page).unwrap_or_else(|_| page.clone()))
            }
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
            // A user part (`https://user:password@host/`) is shown to the model as the source's label (#88 R07-F005).
            SourceSpec::Url { url } if crate::kindex::url_has_userinfo(url) => {
                p.push(format!("{field}: `url` has a user name or password in it, which would reach every run; use a URL that needs none"));
            }
            // Said at load, not only skipped at fetch time: a query parameter named like a credential
            // would sit in the document's key and reach runs (#40 Z4-F03).
            SourceSpec::Url { url } if crate::kindex::credential_query_key(url).is_some() => {
                let key = crate::kindex::credential_query_key(url).unwrap_or_default();
                p.push(format!("{field}: `url` has `{key}` in its query, which can carry a credential; use a URL that needs none"));
            }
            SourceSpec::Github { repo, path, git_ref } => {
                for e in [crate::kindex::gh_repo(repo).err(), crate::kindex::gh_path(path).err(), crate::kindex::gh_ref(git_ref).err()]
                    .into_iter()
                    .flatten()
                {
                    p.push(format!("{field}: {e}"));
                }
            }
            SourceSpec::Gdoc { connector, file: id } | SourceSpec::Gdrive { connector, folder: id } => {
                if connector.trim().is_empty() {
                    p.push(format!("{field}: `connector` is empty; name the Drive connector in connectors.yaml"));
                }
                if let Err(e) = crate::kdrive::drive_id(id) {
                    p.push(format!("{field}: {e}"));
                }
            }
            SourceSpec::Confluence { connector, site, page, .. } => {
                if connector.trim().is_empty() {
                    p.push(format!("{field}: `connector` is empty; name the Atlassian connector in connectors.yaml"));
                }
                for e in [crate::kconfluence::site(site).err(), crate::kconfluence::page_id(page).err()].into_iter().flatten() {
                    p.push(format!("{field}: {e}"));
                }
            }
            SourceSpec::Notion { connector, page, workspace, .. } => {
                if connector.trim().is_empty() {
                    p.push(format!("{field}: `connector` is empty; name the Notion connector in connectors.yaml"));
                }
                if let Err(e) = crate::knotion::page_id(page) {
                    p.push(format!("{field}: {e}"));
                }
                if workspace.as_deref().is_some_and(|w| w.trim().is_empty() || w.chars().any(|c| c.is_whitespace() || c.is_control())) {
                    p.push(format!("{field}: `workspace` must be a workspace id, without spaces"));
                }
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
    fn confluence_sources_name_a_connector_a_site_and_a_page() {
        let k: KnowledgeSpec = yaml::from_str(
            "name: K\nsources:\n  - { type: confluence, connector: atlassian, site: example.atlassian.net, page: '12' }\n  - { type: confluence, connector: atlassian, site: example.atlassian.net, page: '34', tree: true }\naccess: lookup\ntrust: high\n",
        )
        .expect("parses");
        assert!(k.validate().is_empty(), "{:?}", k.validate());
        assert_eq!(k.served_trust(), Trust::Low, "a tree makes the pack low");
        assert_eq!((k.sources[0].kind(), k.sources[1].connector(), k.sources[0].path()), ("confluence", Some("atlassian"), None));
        assert!(k.sources[0].remote());
        assert_eq!(k.sources[0].label(), "Confluence page 12 on example.atlassian.net");
        assert_eq!(k.sources[1].label(), "Confluence page 34 and the pages under it on example.atlassian.net");
        let one: KnowledgeSpec = yaml::from_str(
            "name: K\nsources: [{ type: confluence, connector: atlassian, site: example.atlassian.net, page: '12' }]\naccess: lookup\ntrust: high\n",
        )
        .expect("parses");
        assert_eq!(one.served_trust(), Trust::High, "one page keeps the pack's trust");
        let bad: KnowledgeSpec =
            yaml::from_str("name: K\nsources: [{ type: confluence, connector: ' ', site: evil.io, page: TQFY }]\n").expect("parses");
        let v = bad.validate().join("\n");
        for needle in [
            "`connector` is empty",
            "is not a Confluence site",
            "is not a Confluence page id",
            "`confluence` source is read only through Hangar's index",
        ] {
            assert!(v.contains(needle), "{needle}: {v}");
        }
    }

    #[test]
    fn notion_sources_name_a_connector_and_a_page_by_id_or_address() {
        let k: KnowledgeSpec = yaml::from_str(
            "name: K\nsources:\n  - { type: notion, connector: notion, page: 44440290af6c815aa744c4ba7d8a3e5e }\n  - { type: notion, connector: notion, page: 'https://app.notion.com/p/44440290af6c818ab5fdf69dacf26563?pvs=204', tree: true, workspace: ws-1 }\naccess: lookup\ntrust: high\n",
        )
        .expect("parses");
        assert!(k.validate().is_empty(), "{:?}", k.validate());
        assert_eq!(k.served_trust(), Trust::Low, "a tree makes the pack low");
        assert_eq!((k.sources[0].kind(), k.sources[1].connector(), k.sources[0].path()), ("notion", Some("notion"), None));
        assert!(k.sources[0].remote() && !k.sources[0].shared() && k.sources[1].shared());
        assert_eq!(k.sources[0].label(), "Notion page 44440290-af6c-815a-a744-c4ba7d8a3e5e");
        assert_eq!(k.sources[1].label(), "Notion page 44440290-af6c-818a-b5fd-f69dacf26563 and the pages under it");
        let one: KnowledgeSpec = yaml::from_str(
            "name: K\nsources: [{ type: notion, connector: notion, page: 44440290af6c815aa744c4ba7d8a3e5e }]\naccess: lookup\ntrust: medium\n",
        )
        .expect("parses");
        assert_eq!(one.served_trust(), Trust::Medium, "one owner-chosen page keeps the pack's trust");
        let bad: KnowledgeSpec = yaml::from_str(
            "name: K\nsources: [{ type: notion, connector: ' ', page: 'https://example.com/x', workspace: 'a b' }, { type: notion, connector: n, page: TQFY }]\n",
        )
        .expect("parses");
        assert_eq!(bad.sources[1].label(), "Notion page TQFY");
        let v = bad.validate().join("\n");
        for needle in [
            "`connector` is empty",
            "is not a Notion page id",
            "`workspace` must be a workspace id",
            "`notion` source is read only through Hangar's index",
        ] {
            assert!(v.contains(needle), "{needle}: {v}");
        }
    }

    #[test]
    fn drive_sources_name_a_connector_and_a_plain_id() {
        let k: KnowledgeSpec = yaml::from_str(
            "name: K\nsources:\n  - { type: gdoc, connector: gdrive, file: 1AbC-x }\n  - { type: gdrive, connector: gdrive, folder: 0Bc }\naccess: lookup\n",
        )
        .expect("parses");
        assert!(k.validate().is_empty(), "{:?}", k.validate());
        assert!(k.sources.iter().all(SourceSpec::remote));
        assert_eq!((k.trust, k.served_trust()), (Trust::High, Trust::Low), "a Drive folder makes the pack low");
        let one: KnowledgeSpec =
            yaml::from_str("name: K\nsources: [{ type: gdoc, connector: gdrive, file: A }]\naccess: lookup\ntrust: medium\n")
                .expect("parses");
        assert_eq!(one.served_trust(), Trust::Medium, "one owner-chosen doc keeps the pack's trust");
        assert_eq!((k.sources[0].kind(), k.sources[1].connector()), ("gdoc", Some("gdrive")));
        assert_eq!((k.sources[0].label(), k.sources[1].label()), ("Google Doc 1AbC-x".into(), "Drive folder 0Bc".into()));
        assert_eq!(k.sources[0].path(), None);
        let bad: KnowledgeSpec =
            yaml::from_str("name: K\nsources: [{ type: gdrive, connector: ' ', folder: \"a' or 'x\" }]\n").expect("parses");
        let p = bad.validate().join("\n");
        for needle in ["`connector` is empty", "is not a Drive id", "`gdrive` source is read only through Hangar's index"] {
            assert!(p.contains(needle), "{needle} in {p}");
        }
    }

    #[test]
    fn problems_are_reported() {
        let k: KnowledgeSpec = yaml::from_str("name: x\nsources: [{ type: url, url: ftp://x }]\nrefresh: soon").expect("parses");
        let p = k.validate();
        assert!(p.iter().any(|m| m.contains("url")), "{p:?}");
        assert!(p.iter().any(|m| m.contains("refresh")), "{p:?}");
    }

    #[test]
    fn a_derive_spec_is_bounded() {
        let spec = |d: &str| {
            crate::yaml::from_str::<KnowledgeSpec>(&format!("name: K\nsources: [{{ type: dir, path: x }}]\nderive:\n{d}")).expect("parses")
        };
        let ok = spec("  max_usd_per_month: 1\n  each: [{ name: summary, prompt: Three lines. }]\n");
        assert!(ok.validate().is_empty(), "{:?}", ok.validate());
        assert_eq!(ok.derive.as_ref().map(|d| d.max_values), Some(200));
        let bad = spec(&format!(
            "  max_usd_per_month: 0\n  max_values: 0\n  each:\n    - {{ name: Summary, prompt: '' }}\n    - {{ name: x, prompt: {}, model: '-m' }}\n    - {{ name: x, prompt: y }}\n    - {{ name: z, prompt: y, model: a b }}\n",
            "p".repeat(1001)
        ));
        let p = bad.validate();
        for needle in [
            "max_usd_per_month",
            "max_values",
            "1 to 2 derivations",
            "`Summary` is not a name",
            "named twice",
            "prompt must be",
            "not a model name",
        ] {
            assert!(p.iter().any(|m| m.contains(needle)), "{needle}: {p:?}");
        }
        // #40 DATA-F03: a model with a space is no model name either.
        let spaced = spec("  max_usd_per_month: 1\n  each: [{ name: summary, prompt: x, model: 'a b' }]\n");
        assert!(spaced.validate().iter().any(|m| m.contains("not a model name")), "{:?}", spaced.validate());
        let gh = |extra: &str| {
            crate::yaml::from_str::<KnowledgeSpec>(&format!(
                "name: K\nsources: [{{ type: github, repo: 'example/lumen', path: docs }}]\n{extra}"
            ))
            .expect("parses")
        };
        assert!(gh("").validate().iter().any(|m| m.contains("read only through Hangar's index")), "paths cannot reach GitHub");
        assert!(gh("access: lookup\n").validate().is_empty());
        assert_eq!(gh("access: both\n").sources[0].label(), "example/lumen · docs @ main");
        let bad = crate::yaml::from_str::<KnowledgeSpec>(
            "name: K\nsources: [{ type: github, repo: 'a/..', path: '../x', ref: '-x' }]\naccess: lookup\n",
        )
        .expect("parses");
        assert_eq!(bad.validate().len(), 3, "{:?}", bad.validate());
    }

    #[test]
    fn a_url_source_with_a_user_part_is_refused_at_load() {
        let k = |url: &str| -> KnowledgeSpec {
            yaml::from_str(&format!("name: K\nsources:\n  - {{ type: url, url: '{url}' }}\ntrust: high\n")).expect("parses")
        };
        for bad in ["https://bot:ghp_xxx@git.example.com/wiki", "http://user@example.org/x", "https://example.org@evil.example/"] {
            assert!(k(bad).validate().iter().any(|p| p.contains("user name or password")), "{bad}");
        }
        assert!(k("https://example.org/wiki?a=b@c").validate().is_empty(), "an @ in the query is not a user part");
        assert!(k("https://example.org/docs").validate().is_empty());
    }
}
