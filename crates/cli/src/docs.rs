//! Reference text built into the binary, so it always matches the version
//! installed: `hangar docs` (the definition formats) and `hangar skills`
//! (the Claude Code skills for authoring definitions).

use std::path::Path;

use anyhow::{Context, Result, bail};

/// The definitions reference (`docs/definitions.md`).
const DEFINITIONS: &str = include_str!("../../../docs/definitions.md");

/// Topic → the `## ` heading of its section in the reference.
const TOPICS: &[(&str, &str, &str)] = &[
    ("home", "", "the layout of a Hangar home and the rules every file follows"),
    ("automation", "automation.yaml", "an automation: trigger, executor, steps, capabilities, permissions, health"),
    ("connectors", "connectors.yaml", "services and the tools each access level grants"),
    ("actions", "actions.yaml", "outward actions an approved draft can carry out"),
    ("knowledge", "knowledge.yaml", "knowledge packs: sources, trust, refresh"),
    ("skills", "Skills and guidelines", "skills and guidelines (Markdown with front matter)"),
    ("guidelines", "Skills and guidelines", "skills and guidelines (Markdown with front matter)"),
    ("tags", "Tags", "tags on automations, skills, guidelines and knowledge"),
    ("settings", "hangar.yaml", "the app's settings"),
];

/// One section of the reference, or all of it (`None`).
pub fn section(topic: Option<&str>) -> Result<String> {
    let Some(topic) = topic else { return Ok(DEFINITIONS.to_string()) };
    let Some((_, heading, _)) = TOPICS.iter().find(|(t, ..)| *t == topic) else {
        bail!("no topic `{topic}`; topics: {}", TOPICS.iter().map(|(t, ..)| *t).collect::<Vec<_>>().join(", "));
    };
    let mut parts = DEFINITIONS.split("\n## ");
    let intro = parts.next().unwrap_or_default();
    if heading.is_empty() {
        return Ok(intro.trim_end().to_string());
    }
    parts
        .find(|p| p.lines().next().is_some_and(|h| h.trim() == *heading))
        .map(|p| format!("## {}", p.trim_end()))
        .with_context(|| format!("the reference has no `## {heading}` section"))
}

/// `topic  what it covers`, one per line.
pub fn topics() -> String {
    let mut seen = Vec::new();
    TOPICS
        .iter()
        .filter(|(t, ..)| {
            let new = !seen.contains(t);
            seen.push(*t);
            new
        })
        .map(|(t, _, about)| format!("  {t:<12} {about}"))
        .collect::<Vec<_>>()
        .join("\n")
}

macro_rules! skills {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_str!(concat!("../../../skills/", $name, "/SKILL.md")))),+]
    };
}

/// `(name, SKILL.md)` of every skill this binary ships.
pub const SKILLS: &[(&str, &str)] = skills!["hangar-automation", "hangar-skill", "hangar-guideline", "hangar-knowledge"];

/// The one-line description from a skill's front matter.
pub fn skill_description(text: &str) -> String {
    let front = text.strip_prefix("---\n").and_then(|r| r.split("\n---").next()).unwrap_or_default();
    let mut lines = front.lines().skip_while(|l| !l.starts_with("description:"));
    let first = lines.next().unwrap_or_default().trim_start_matches("description:").trim();
    let mut out = if first == ">-" || first == ">" { String::new() } else { first.to_string() };
    for l in lines.take_while(|l| l.starts_with(' ')) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(l.trim());
    }
    out
}

/// Write the skills into `dir` (`<dir>/<name>/SKILL.md`). An existing skill is
/// replaced only with `force`. Returns `(name, written)` per skill.
pub fn install_skills(dir: &Path, force: bool) -> Result<Vec<(&'static str, bool)>> {
    let mut out = Vec::new();
    for (name, text) in SKILLS {
        let path = dir.join(name).join("SKILL.md");
        if path.exists() && !force && std::fs::read_to_string(&path).is_ok_and(|t| t != *text) {
            out.push((*name, false));
            continue;
        }
        std::fs::create_dir_all(path.parent().context("a skill has a folder")?)?;
        std::fs::write(&path, text).with_context(|| format!("cannot write {}", path.display()))?;
        out.push((*name, true));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_topic_has_its_section() {
        for (topic, heading, _) in TOPICS {
            let s = section(Some(topic)).expect("section");
            if heading.is_empty() {
                assert!(s.starts_with("# Writing definitions"));
            } else {
                assert!(s.starts_with(&format!("## {heading}")), "{topic}");
            }
        }
        assert!(section(Some("nope")).is_err());
    }

    #[test]
    fn skills_have_a_name_and_a_description() {
        for (name, text) in SKILLS {
            assert!(text.contains(&format!("name: {name}\n")), "{name}");
            assert!(skill_description(text).len() > 40, "{name}");
        }
    }

    #[test]
    fn installing_keeps_edited_skills_unless_forced() {
        let t = tempfile::tempdir().expect("tempdir");
        assert!(install_skills(t.path(), false).expect("installs").iter().all(|(_, w)| *w));
        let mine = t.path().join("hangar-skill/SKILL.md");
        std::fs::write(&mine, "my edits").expect("write");
        let again = install_skills(t.path(), false).expect("installs");
        assert!(again.contains(&("hangar-skill", false)));
        assert_eq!(std::fs::read_to_string(&mine).expect("read"), "my edits");
        install_skills(t.path(), true).expect("forced");
        assert_ne!(std::fs::read_to_string(&mine).expect("read"), "my edits");
    }
}
