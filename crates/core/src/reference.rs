//! The definitions reference (`docs/definitions.md`), built into the binary
//! so it always matches the version installed: `hangar docs` prints it, and
//! a fix request (#14 slice 16) sends the section for the file's kind.

/// The whole reference.
pub const DEFINITIONS: &str = include_str!("../../../docs/definitions.md");

/// The intro (before the first `## `) for an empty heading, else the `## `
/// section with exactly that heading.
pub fn section(heading: &str) -> Option<String> {
    let mut parts = DEFINITIONS.split("\n## ");
    let intro = parts.next().unwrap_or_default();
    if heading.is_empty() {
        return Some(intro.trim_end().to_string());
    }
    parts.find(|p| p.lines().next().is_some_and(|h| h.trim() == heading)).map(|p| format!("## {}", p.trim_end()))
}

/// `text` cut to at most `max` bytes at a `### ` or blank-line boundary.
pub fn cut_at_heading(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = &text[..end];
    let at = head.rfind("\n### ").or_else(|| head.rfind("\n\n")).unwrap_or(end);
    &text[..at]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_are_found_by_heading_and_cut_at_a_boundary() {
        assert!(section("automation.yaml").is_some_and(|s| s.starts_with("## automation.yaml")));
        assert!(section("").is_some_and(|s| !s.contains("\n## ")));
        assert_eq!(section("no such heading"), None);
        let text = "## A\nintro\n\n### B\nmore text here\n\n### C\nlast";
        assert_eq!(cut_at_heading(text, 1000), text);
        assert_eq!(cut_at_heading(text, 30), "## A\nintro\n");
        assert_eq!(cut_at_heading("é".repeat(10).as_str(), 5), "éé", "never inside a character");
    }
}
