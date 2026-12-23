//! Markdown documents with optional YAML front matter: skills and guidelines.
//!
//! A skill is a `SKILL.md` in its own folder (the Claude Code layout, so a Hangar
//! skill is also a Claude Code skill). A guideline is a single `<id>.md` file.
//! Both may start with front matter:
//!
//! ```markdown
//! ---
//! name: Verify release signatures
//! description: How to check .asc signatures against the KEYS file.
//! ---
//! Body…
//! ```

use std::path::PathBuf;

use serde::Serialize;

use crate::yaml;

crate::str_enum! {
    pub enum DocKind {
        Skill => "skill",
        Guideline => "guideline",
    }
}

/// Where a document lives: shared by every automation, or owned by one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum Scope {
    Global,
    Local { automation: String },
}

/// A loaded skill or guideline.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Doc {
    pub id: String,
    pub kind: DocKind,
    #[serde(flatten)]
    pub scope: Scope,
    pub name: String,
    pub description: String,
    /// Labels for finding and filtering, from the front matter's `tags`.
    pub tags: Vec<String>,
    pub body: String,
    /// The file (for a skill, `SKILL.md`).
    pub path: PathBuf,
}

impl Doc {
    /// Parse a document. `id` names it when the front matter has no `name`.
    pub fn parse(id: &str, kind: DocKind, scope: Scope, path: PathBuf, text: &str) -> Result<Doc, String> {
        let (front, body) = split_front_matter(text)?;
        let field = |key: &str| front.as_ref().and_then(|f| f.get(key)).and_then(|v| v.as_str()).map(str::trim).map(String::from);
        let body = body.trim().to_string();
        let name = field("name").filter(|n| !n.is_empty()).or_else(|| first_heading(&body)).unwrap_or_else(|| id.to_string());
        let description = field("description").unwrap_or_else(|| first_paragraph(&body));
        let tags = match front.as_ref().and_then(|f| f.get("tags")) {
            None => Vec::new(),
            Some(v) => crate::model::normalize_tags(
                yaml::from_value::<Vec<String>>(v.clone()).map_err(|_| "front matter: `tags` must be a list of words".to_string())?,
            ),
        };
        Ok(Doc { id: id.to_string(), kind, scope, name, description, tags, body, path })
    }

    pub fn is_local(&self) -> bool {
        matches!(self.scope, Scope::Local { .. })
    }
}

/// Split `---` front matter from the body. Text without front matter is all
/// body. A leading byte-order mark is not part of the text (#24).
fn split_front_matter(text: &str) -> Result<(Option<yaml::Value>, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // The one splitter (`tag_edit::split_front`): front matter closes only at a line that is exactly `---`, where every
    // other reader (Hangar's editors, Change…, the AI tools) closes it too.
    let Some((front, tail)) = crate::tag_edit::split_front(text)? else {
        return Ok((None, text));
    };
    // The opening fence is line 1: a leading line break keeps every reported line a line of the file.
    let front: yaml::Value = yaml::from_str(&format!("\n{front}")).map_err(|e| format!("front matter: {e}"))?;
    let body = tail.split_once('\n').map_or("", |(_, b)| b);
    Ok((Some(front), body))
}

fn first_heading(body: &str) -> Option<String> {
    body.lines().find_map(|l| l.strip_prefix("# ")).map(|h| h.trim().to_string())
}

fn first_paragraph(body: &str) -> String {
    body.split("\n\n")
        .map(str::trim)
        .find(|p| !p.is_empty() && !p.starts_with('#'))
        .map(|p| p.lines().collect::<Vec<_>>().join(" "))
        .map(|p| if p.chars().count() > 200 { format!("{}…", p.chars().take(199).collect::<String>()) } else { p })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Doc, String> {
        Doc::parse("my-doc", DocKind::Skill, Scope::Global, PathBuf::from("x"), text)
    }

    #[test]
    fn front_matter_tags_are_normalized() {
        let d = parse("---\nname: X\ntags: [\"#Writing\", writing, release]\n---\nBody").expect("parses");
        assert_eq!(d.tags, ["writing", "release"]);
        assert!(parse("---\ntags: {a: 1}\n---\nBody").is_err());
        assert!(parse("Body").expect("parses").tags.is_empty());
    }

    #[test]
    fn front_matter_names_the_document() {
        let d = parse("---\nname: Verify\ndescription: Checks sigs.\nallowed-tools: Bash\n---\n# Title\n\nBody.").expect("parses");
        assert_eq!(d.name, "Verify");
        assert_eq!(d.description, "Checks sigs.");
        assert_eq!(d.body, "# Title\n\nBody.");
    }

    #[test]
    fn without_front_matter_the_heading_and_first_paragraph_are_used() {
        let d = parse("# Public voice\n\nWrite like an engineer.\nNo filler.\n\nMore.").expect("parses");
        assert_eq!(d.name, "Public voice");
        assert_eq!(d.description, "Write like an engineer. No filler.");
    }

    #[test]
    fn without_any_title_the_id_is_the_name() {
        assert_eq!(parse("just text").expect("parses").name, "my-doc");
    }

    #[test]
    fn unclosed_front_matter_is_an_error() {
        assert!(parse("---\nname: x\nbody").is_err());
    }

    /// The loader closes front matter where every other reader does: at a line that is exactly `---` (#85).
    #[test]
    fn front_matter_closes_only_at_a_bare_fence() {
        for text in ["---\nname: x\n----\nbody", "---\nname: x\ndescription: a --- b\n"] {
            assert!(parse(text).is_err(), "{text:?} closed early");
        }
        // `---k: 1` is a line of the front matter (a key), and the next bare fence closes it.
        assert_eq!(parse("---\nname: x\n---k: 1\n---\nbody").expect("parses").body, "body");
        let d = parse("---\nname: x\n---\n---k\nbody").expect("parses");
        assert_eq!(d.body, "---k\nbody");
        let d = parse("---\r\nname: x\r\n---\r\nbody").expect("parses");
        assert_eq!(d.body, "body");
    }

    #[test]
    fn a_horizontal_rule_is_not_front_matter() {
        let d = parse("---x\nbody").expect("parses");
        assert_eq!(d.body, "---x\nbody");
    }
}
