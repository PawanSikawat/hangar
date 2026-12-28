//! Reference text built into the binary, so it always matches the version
//! installed: `hangar docs` (the definition formats) and `hangar skills`
//! (the Claude Code skills for authoring definitions).

use std::path::Path;

use anyhow::{Context, Result, bail};

use hangar_core::reference::DEFINITIONS;

/// Topic → the `## ` heading of its section in the reference.
const TOPICS: &[(&str, &str, &str)] = &[
    ("home", "", "the layout of a Hangar home and the rules every file follows"),
    ("automation", "automation.yaml", "an automation: trigger, AI tool, steps, capabilities, permissions, lifecycle, health"),
    ("connectors", "connectors.yaml", "services and the tools each access level grants"),
    ("actions", "actions.yaml", "outward actions an approved draft can carry out"),
    ("knowledge", "knowledge.yaml", "knowledge packs: sources, trust, refresh"),
    ("skills", "Skills and guidelines", "skills and guidelines (Markdown with front matter)"),
    ("guidelines", "Skills and guidelines", "skills and guidelines (Markdown with front matter)"),
    ("descriptions", "Descriptions", "what every definition is for, and who writes it"),
    ("tags", "Tags", "tags on automations, skills, guidelines and knowledge"),
    ("profile", "profile.yaml", "your named values (address, name, handles), used as {{profile.key}}"),
    (
        "bundle",
        "Moving an automation to another home (#89)",
        "export and import an automation as one file: what it holds, the secret check, the review and its ticks",
    ),
    ("settings", "hangar.yaml", "the app's settings"),
];

/// One section of the reference, or all of it (`None`).
pub fn section(topic: Option<&str>) -> Result<String> {
    let Some(topic) = topic else { return Ok(DEFINITIONS.to_string()) };
    let Some((_, heading, _)) = TOPICS.iter().find(|(t, ..)| *t == topic) else {
        bail!("no topic `{topic}`; topics: {}", TOPICS.iter().map(|(t, ..)| *t).collect::<Vec<_>>().join(", "));
    };
    hangar_core::reference::section(heading).with_context(|| format!("the reference has no `## {heading}` section"))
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
pub const SKILLS: &[(&str, &str)] = skills!["hangar-design", "hangar-automation", "hangar-skill", "hangar-guideline", "hangar-knowledge"];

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
/// The file beside an installed `SKILL.md` that records what was installed, so
/// an untouched copy can be updated while an edited one is kept.
const INSTALLED_MARK: &str = ".hangar-installed";

/// FNV-1a of a skill's text (stable across Rust versions; it is stored).
fn text_hash(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

pub fn install_skills(dir: &Path, force: bool) -> Result<Vec<(&'static str, bool)>> {
    let mut out = Vec::new();
    for (name, text) in SKILLS {
        let folder = dir.join(name);
        let path = folder.join("SKILL.md");
        if let (Ok(now), false) = (std::fs::read_to_string(&path), force) {
            let installed = std::fs::read_to_string(folder.join(INSTALLED_MARK)).ok();
            let untouched = now == *text || installed.is_some_and(|h| h.trim() == text_hash(&now));
            if !untouched {
                out.push((*name, false));
                continue;
            }
        }
        std::fs::create_dir_all(&folder)?;
        std::fs::write(&path, text).with_context(|| format!("cannot write {}", path.display()))?;
        std::fs::write(folder.join(INSTALLED_MARK), format!("{}\n", text_hash(text)))?;
        out.push((*name, true));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `hangar docs --help` names every topic the command knows (R12-F006).
    #[test]
    fn docs_help_names_every_topic() {
        use clap::CommandFactory;
        let mut cmd = crate::Cli::command();
        let help = cmd.find_subcommand_mut("docs").expect("docs").render_long_help().to_string();
        for (topic, ..) in TOPICS {
            assert!(help.contains(topic), "`hangar docs --help` omits `{topic}`:\n{help}");
        }
    }

    /// A skill that tells an agent to try what it wrote never says to run it for real unasked, and
    /// the knowledge skill never sends a `url` source through a network grant (R13-F002, R13-F005).
    #[test]
    fn skills_never_start_a_real_trial_unasked_or_grant_a_host_for_a_url_source() {
        let skill = |name: &str| SKILLS.iter().find(|(n, _)| *n == name).expect("skill").1.replace('\n', " ").replace("  ", " ");
        for name in ["hangar-automation", "hangar-skill", "hangar-guideline", "hangar-design"] {
            let text = skill(name);
            assert!(text.contains("hangar eval"), "{name} points at the eval for a trial");
            assert!(
                text.contains("owner") && (text.contains("agrees") || text.contains("go-ahead") || text.contains("has said")),
                "{name} asks first"
            );
        }
        assert!(!skill("hangar-automation").contains("gets `shadow: 5`"));
        let knowledge = skill("hangar-knowledge");
        assert!(knowledge.contains("needs no `network` grant"), "{knowledge}");
        assert!(!knowledge.contains("a site the agent may read"));
    }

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
    fn untouched_installs_are_updated_and_edited_ones_kept() {
        let t = tempfile::tempdir().expect("tempdir");
        let first = install_skills(t.path(), false).expect("installs");
        assert!(first.iter().all(|(_, w)| *w));
        let (name, text) = SKILLS[0];
        let path = t.path().join(name).join("SKILL.md");
        // An older version that Hangar installed (recorded): updated.
        std::fs::write(&path, "old text").expect("write");
        std::fs::write(t.path().join(name).join(INSTALLED_MARK), text_hash("old text")).expect("mark");
        assert!(install_skills(t.path(), false).expect("installs").iter().all(|(_, w)| *w));
        assert_eq!(std::fs::read_to_string(&path).expect("read"), text);
        // Edited by the user: kept unless forced.
        std::fs::write(&path, "my edits").expect("write");
        let again = install_skills(t.path(), false).expect("installs");
        assert!(again.iter().any(|(n, w)| *n == name && !*w));
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "my edits");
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
