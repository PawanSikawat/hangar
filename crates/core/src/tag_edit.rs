//! Rewrite only the `tags:` entry of a definition file, leaving every other
//! line, comment and blank line as it was.
//!
//! Definitions are hand-written files, so the UI must not round-trip them
//! through a YAML serializer (which would drop comments and reorder keys).
//! Instead the top-level `tags:` entry, in flow form (`tags: [a, b]`) or block
//! form (`tags:` followed by `- a` lines), is replaced by `tags: [a, b]`, or
//! removed when there are no tags. A file without one gets it after its `name:`
//! line. Markdown documents carry it in their front matter, which is created if
//! missing.

use crate::model::normalize_tags;

/// Clean up user-typed tags: trim, drop a leading `#`, lowercase, de-duplicate.
/// Fails for a tag that is not made of letters, digits, `-`, `_`, `.` or `/`.
pub fn clean_tags(tags: Vec<String>) -> Result<Vec<String>, String> {
    let tags = normalize_tags(tags);
    for t in &tags {
        if t.len() > 40 || !t.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/')) {
            return Err(format!("`{t}` is not a tag: use letters, digits, `-`, `_`, `.` or `/` (at most 40 characters)"));
        }
    }
    Ok(tags)
}

fn tags_line(tags: &[String]) -> String {
    format!("tags: [{}]", tags.join(", "))
}

/// Whether `line` starts a top-level `key:` entry.
fn is_top_key(line: &str, key: &str) -> bool {
    line.strip_prefix(key).is_some_and(|rest| rest.starts_with(':'))
}

/// A line that belongs to the value of the entry above it: indented, a block
/// sequence item, or blank.
fn is_continuation(line: &str) -> bool {
    line.starts_with(' ') || line.starts_with('\t') || line.starts_with('-') || line.trim().is_empty()
}

/// Set the top-level `tags:` of a YAML document. `tags` must already be clean.
pub fn set_yaml_tags(src: &str, tags: &[String]) -> String {
    let had_newline = src.ends_with('\n');
    let mut lines: Vec<String> = src.lines().map(String::from).collect();
    if let Some(start) = lines.iter().position(|l| is_top_key(l, "tags")) {
        // The entry runs until the next line that is not part of its value;
        // trailing blank lines stay where they were.
        let mut end = start + 1;
        while end < lines.len() && is_continuation(&lines[end]) {
            end += 1;
        }
        while end > start + 1 && lines[end - 1].trim().is_empty() {
            end -= 1;
        }
        if tags.is_empty() {
            lines.drain(start..end);
        } else {
            lines.splice(start..end, [tags_line(tags)]);
        }
    } else if !tags.is_empty() {
        // After `name:` (and any continuation of it), else at the top.
        let at = lines.iter().position(|l| is_top_key(l, "name")).map_or(0, |i| {
            let mut j = i + 1;
            while j < lines.len() && (lines[j].starts_with(' ') || lines[j].starts_with('\t')) {
                j += 1;
            }
            j
        });
        lines.insert(at, tags_line(tags));
    }
    let mut out = lines.join("\n");
    if had_newline || src.is_empty() {
        out.push('\n');
    }
    out
}

/// Set `tags:` in a Markdown document's front matter, adding front matter if
/// it has none (and there are tags to write).
pub fn set_front_matter_tags(text: &str, tags: &[String]) -> Result<String, String> {
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else {
        if tags.is_empty() {
            return Ok(text.to_string());
        }
        return Ok(format!("---\n{}\n---\n{text}", tags_line(tags)));
    };
    let end = rest.find("\n---").ok_or("front matter starts with `---` but never closes")?;
    let front = &rest[..=end]; // keep the newline that ends the last front-matter line
    let after = &rest[end + 1..];
    let front = set_yaml_tags(front, tags);
    Ok(format!("---\n{front}{after}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn clean_tags_normalizes_and_rejects_odd_characters() {
        assert_eq!(clean_tags(t(&[" #Lumen", "lumen", "rc-2"])).expect("valid"), t(&["lumen", "rc-2"]));
        assert!(clean_tags(t(&["two words"])).is_err());
        assert!(clean_tags(t(&["a:b"])).is_err());
    }

    #[test]
    fn a_flow_entry_is_replaced_in_place() {
        let src = "name: Vote\n# who it is for\ntags: [lumen, team]\ntrigger: { type: manual }\n";
        assert_eq!(
            set_yaml_tags(src, &t(&["lumen", "rc"])),
            "name: Vote\n# who it is for\ntags: [lumen, rc]\ntrigger: { type: manual }\n"
        );
    }

    #[test]
    fn a_block_entry_is_replaced_and_blank_lines_kept() {
        let src = "name: Vote\ntags:\n  - lumen\n  - team\n\nsteps:\n  - title: Read\n";
        assert_eq!(set_yaml_tags(src, &t(&["release"])), "name: Vote\ntags: [release]\n\nsteps:\n  - title: Read\n");
    }

    #[test]
    fn no_tags_removes_the_entry() {
        assert_eq!(set_yaml_tags("name: Vote\ntags: [a]\nx: 1\n", &[]), "name: Vote\nx: 1\n");
        assert_eq!(set_yaml_tags("name: Vote\nx: 1\n", &[]), "name: Vote\nx: 1\n");
    }

    #[test]
    fn a_missing_entry_goes_after_the_name() {
        let src = "name: >\n  A long\n  name\ndescription: d\n";
        assert_eq!(set_yaml_tags(src, &t(&["a"])), "name: >\n  A long\n  name\ntags: [a]\ndescription: d\n");
        assert_eq!(set_yaml_tags("x: 1", &t(&["a"])), "tags: [a]\nx: 1");
    }

    #[test]
    fn nested_tags_keys_are_left_alone() {
        let src = "name: N\nexecutor:\n  tags: [inner]\n";
        assert_eq!(set_yaml_tags(src, &t(&["a"])), "name: N\ntags: [a]\nexecutor:\n  tags: [inner]\n");
    }

    #[test]
    fn front_matter_is_edited_or_created() {
        let doc = "---\nname: Vote format\ndescription: d\n---\n# Body\n\ntext\n";
        assert_eq!(
            set_front_matter_tags(doc, &t(&["writing"])).expect("ok"),
            "---\nname: Vote format\ntags: [writing]\ndescription: d\n---\n# Body\n\ntext\n"
        );
        assert_eq!(set_front_matter_tags("# Body\n", &t(&["a"])).expect("ok"), "---\ntags: [a]\n---\n# Body\n");
        assert_eq!(set_front_matter_tags("# Body\n", &[]).expect("ok"), "# Body\n");
        assert!(set_front_matter_tags("---\nname: x\n", &t(&["a"])).is_err());
    }
}
