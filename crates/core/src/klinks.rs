//! Links between documents of a pack (#15 slice 4): the pure parts.
//!
//! A link is a relative Markdown link from one document to another document
//! of the **same source** (the key's `<index>/` prefix). Hangar follows
//! nothing and keeps no URL: a link is two keys the pack already holds.
//! Everything else (a scheme, an absolute path, a backslash, a path that
//! climbs above the source's root, hidden characters, images) is dropped.
//! The scanner is linear and skips fenced and inline code.

/// The most links read from one document.
pub const MAX_PER_DOC: usize = 500;
/// The longest link target read, in bytes.
pub const MAX_TARGET: usize = 512;

/// A link to a document of the same source, with an optional anchor (a
/// heading slug, as GitHub writes it).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Link {
    pub doc: String,
    pub anchor: Option<String>,
}

/// The raw targets of the links in a Markdown text: inline links and
/// reference definitions, not images, not inside code (fenced, indented or
/// inline), not footnotes.
pub fn targets(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    // Whether the text above is a list item (its indented lines are its
    // content, not code), and whether the line above was blank.
    let (mut in_list, mut blank) = (false, true);
    for line in text.lines() {
        let t = line.trim_start();
        let indent = line.len() - t.len();
        let run = |c: char| t.chars().take_while(|x| *x == c).count();
        let fence_ok = indent < 4 || in_list;
        if let Some((c, n)) = fence {
            if fence_ok && run(c) >= n && t.trim_start_matches(c).trim().is_empty() {
                fence = None;
            }
            continue;
        }
        // A fence opens a code block; a backtick fence's info string has no backtick.
        let ticks = run('`');
        if fence_ok && (ticks >= 3 && !t[ticks..].contains('`') || run('~') >= 3) {
            let c = if ticks >= 3 { '`' } else { '~' };
            fence = Some((c, run(c)));
            continue;
        }
        if t.is_empty() {
            blank = true;
            continue;
        }
        // An indented code block: four spaces after a blank line, outside a list.
        if indent >= 4 && blank && !in_list {
            continue;
        }
        if indent < 4 {
            in_list = list_item(t);
        }
        blank = false;
        if indent < 4 {
            if let Some(dest) = definition(t) {
                out.push(dest.to_string());
                continue;
            }
        }
        inline(line, &mut out);
    }
    out
}

/// Whether a line starts a list item (`- `, `* `, `+ `, `1. `, `1) `).
fn list_item(t: &str) -> bool {
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    let rest = &t[digits..];
    if digits > 0 { rest.starts_with(". ") || rest.starts_with(") ") } else { ["- ", "* ", "+ "].iter().any(|m| t.starts_with(m)) }
}

/// A reference definition's target: `[label]: target`, where the label is
/// the line's first bracket pair (no `[`, `]` or `(` inside) and not a
/// footnote (`[^1]: …`).
fn definition(t: &str) -> Option<&str> {
    let rest = t.strip_prefix('[')?;
    let close = rest.find(']')?;
    let label = &rest[..close];
    if label.is_empty() || label.starts_with('^') || label.contains(['[', '(']) {
        return None;
    }
    let dest = rest[close + 1..].strip_prefix(':')?.trim_start();
    let dest = match dest.strip_prefix('<') {
        Some(d) => d.split_once('>')?.0,
        None => dest.split_whitespace().next()?,
    };
    (!dest.is_empty()).then_some(dest)
}

/// Inline links on one line: `[text](target "title")`, skipping code spans
/// and images; a link around an image (`[![alt](x.png)](page.md)`) counts.
fn inline(line: &str, out: &mut Vec<String>) {
    let b = line.as_bytes();
    let mut i = 0;
    let mut open: Vec<bool> = Vec::new(); // open `[`s, and whether each is an image's
    while i < b.len() {
        match b[i] {
            b'`' => {
                // A code span: skip to the same run of backticks, if any.
                let n = b[i..].iter().take_while(|c| **c == b'`').count();
                let ticks = &line[i..i + n];
                match line[i + n..].find(ticks) {
                    Some(end) => i += n + end + n,
                    None => i += n,
                }
                continue;
            }
            b'[' if open.len() < 32 => open.push(i > 0 && b[i - 1] == b'!'),
            b']' => match open.pop() {
                Some(image) if b.get(i + 1) == Some(&b'(') => {
                    let (dest, next) = destination(&line[i + 2..]);
                    if !image && !dest.is_empty() {
                        out.push(dest.to_string());
                    }
                    i += 2 + next;
                    continue;
                }
                _ => {}
            },
            _ => {}
        }
        i += 1;
    }
}

/// A link destination after `(`: `<…>` or up to whitespace or the `)` that
/// balances; and how many bytes were read.
fn destination(s: &str) -> (&str, usize) {
    if let Some(rest) = s.strip_prefix('<') {
        return match rest.find('>') {
            Some(end) => (&rest[..end], end + 2),
            None => ("", 1),
        };
    }
    let mut depth = 0usize;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return (&s[..i], i + 1),
            ')' => depth -= 1,
            c if c.is_whitespace() => return (&s[..i], i),
            _ => {}
        }
    }
    ("", s.len())
}

/// Percent-decode once; `None` when the result is not UTF-8 or a `%` is
/// not followed by two hex digits.
fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Resolve a raw target written in document `from` (`<index>/<path>`) to a
/// document of the same source; `None` for anything else.
pub fn resolve(from: &str, raw: &str) -> Option<Link> {
    if raw.len() > MAX_TARGET || raw.contains('\\') || raw.starts_with('/') {
        return None;
    }
    // A scheme (`http:`, `mailto:`, `file:` …) is never a link inside a pack.
    if let Some(colon) = raw.find(':') {
        if raw[..colon].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
            return None;
        }
    }
    // Split at the first raw `#`, before decoding: `%23` is part of a name.
    let (path, anchor) = match raw.split_once('#') {
        Some((p, a)) => (p, Some(a)),
        None => (raw, None),
    };
    let path = path.split('?').next().unwrap_or("");
    let path = decode(path)?;
    let anchor = match anchor {
        Some(a) => Some(decode(a)?.to_lowercase()).filter(|a| !a.is_empty()),
        None => None,
    };
    let bad = |s: &str| s.chars().any(|c| c == '\\' || c == '\0' || crate::kindex::hidden_char(c) || c == '\n' || c == '\t');
    if bad(&path) || anchor.as_deref().is_some_and(bad) {
        return None;
    }
    let (source, from_path) = from.split_once('/')?;
    let mut parts: Vec<&str> = from_path.split('/').collect();
    parts.pop(); // the file itself
    if path.is_empty() {
        // `#anchor` alone: the same document.
        return anchor.map(|a| Link { doc: from.to_string(), anchor: Some(a) });
    }
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                // Above the source's root: dropped.
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() || path.ends_with('/') {
        return None;
    }
    Some(Link { doc: format!("{source}/{}", parts.join("/")), anchor })
}

/// The links of a document's texts (its nodes), resolved, without repeats,
/// at most [`MAX_PER_DOC`] read.
pub fn links<'a>(doc: &str, texts: impl IntoIterator<Item = &'a str>) -> Vec<Link> {
    let mut out: Vec<Link> = Vec::new();
    let mut read = 0;
    for t in texts {
        for raw in targets(t) {
            read += 1;
            if read > MAX_PER_DOC {
                return out;
            }
            if let Some(l) = resolve(doc, &raw) {
                if !out.contains(&l) {
                    out.push(l);
                }
            }
        }
    }
    out
}

/// A heading's anchor as GitHub writes it: lowercase, letters, digits, `-`
/// and `_` kept, spaces to `-`, everything else dropped.
pub fn slug(title: &str) -> String {
    title
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

/// The section of a document an anchor names: `sections` are its
/// `(key, title)` in order (the document node first); a repeated heading's
/// anchors get `-1`, `-2`, as GitHub numbers them.
pub fn anchor_key<'a>(sections: &'a [(String, String)], anchor: &str) -> Option<&'a str> {
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (key, title) in sections.iter().skip(1) {
        let base = slug(title);
        let n = seen.entry(base.clone()).or_insert(0);
        let name = if *n == 0 { base } else { format!("{base}-{n}") };
        *n += 1;
        if name == anchor {
            return Some(key);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(doc: &str, anchor: Option<&str>) -> Option<Link> {
        Some(Link { doc: doc.into(), anchor: anchor.map(str::to_string) })
    }

    #[test]
    fn relative_links_resolve_within_the_source() {
        let from = "0/docs/guide/intro.md";
        assert_eq!(resolve(from, "scheduler.md"), l("0/docs/guide/scheduler.md", None));
        assert_eq!(resolve(from, "./a/../b.md"), l("0/docs/guide/b.md", None));
        assert_eq!(resolve(from, "../scheduler.md#Fine-Tuning"), l("0/docs/scheduler.md", Some("fine-tuning")));
        assert_eq!(resolve(from, "#setup"), l("0/docs/guide/intro.md", Some("setup")));
        assert_eq!(resolve(from, "my%20notes.md?plain=1"), l("0/docs/guide/my notes.md", None));
        assert_eq!(resolve(from, "a%23b.md"), l("0/docs/guide/a#b.md", None), "an encoded # is part of the name");
        assert_eq!(resolve(from, "../../README.md"), l("0/README.md", None));
    }

    #[test]
    fn nothing_outside_the_source_and_no_url() {
        let from = "0/docs/intro.md";
        for raw in [
            "../../x.md",
            "%2e%2e/%2e%2e/x.md",
            "..%2f..%2fx.md",
            "/etc/passwd",
            "//host/x.md",
            "https://example.org/x.md",
            "file:///etc/passwd",
            "mailto:a@b.c",
            "C:x.md",
            "a\\b.md",
            "a%5cb.md",
            "a%00b.md",
            "a\u{202e}b.md",
            "dir/",
            "#",
            "x%zz.md",
        ] {
            assert_eq!(resolve(from, raw), None, "{raw}");
        }
        assert_eq!(resolve(from, &format!("{}.md", "a".repeat(MAX_TARGET))), None);
    }

    #[test]
    fn targets_skip_code_images_and_read_references() {
        let text = "See [the guide](guide.md \"title\") and ![logo](logo.png).\n\
                    `[not](code.md)` and [paren](a_(b).md) and [angle](<my file.md>).\n\
                    ```\n[fenced](no.md)\n```\n\
                    [ref]: ref.md \"t\"\n\
                    [also]: <spaced name.md>\n";
        assert_eq!(targets(text), ["guide.md", "a_(b).md", "my file.md", "ref.md", "spaced name.md"]);
        assert!(targets("[unclosed](x.md").is_empty() && targets("[a] (b.md)").is_empty());
        // Footnotes are not links; a link around an image is; a definition is the line's first pair.
        assert!(targets("[^1]: See the scheduler notes").is_empty());
        assert_eq!(targets("[![arch](arch.png)](docs/arch.md)"), ["docs/arch.md"]);
        assert_eq!(targets("[a](real.md) and [b]: c"), ["real.md"]);
        // Indented code, and an inline triple-backtick span that is no fence.
        assert!(targets("Text.\n\n    [sample](nowhere.md)\n").is_empty());
        assert_eq!(targets("```inline``` then [x](after.md)"), ["after.md"]);
        assert_eq!(targets("- item\n    [nested](in-list.md)\n    ```\n    [code](no.md)\n    ```\n"), ["in-list.md"]);
        let many: String = (0..MAX_PER_DOC + 10).map(|i| format!("[x](d{i}.md)\n")).collect();
        assert_eq!(links("0/a.md", [many.as_str()]).len(), MAX_PER_DOC);
        assert_eq!(links("0/a.md", ["[x](b.md) [y](b.md) [z](http://e.org)"]), vec![Link { doc: "0/b.md".into(), anchor: None }]);
    }

    #[test]
    fn anchors_match_github_slugs_with_numbered_repeats() {
        let s = |v: &[(&str, &str)]| v.iter().map(|(k, t)| (k.to_string(), t.to_string())).collect::<Vec<_>>();
        let sections = s(&[
            ("0/a.md", "A"),
            ("0/a.md#Setup", "Setup"),
            ("0/a.md#Fine-tuning: the scheduler", "Fine-tuning: the scheduler"),
            ("0/a.md#Setup~2", "Setup"),
        ]);
        assert_eq!(slug("Fine-tuning: the Scheduler!"), "fine-tuning-the-scheduler");
        assert_eq!(anchor_key(&sections, "setup"), Some("0/a.md#Setup"));
        assert_eq!(anchor_key(&sections, "setup-1"), Some("0/a.md#Setup~2"));
        assert_eq!(anchor_key(&sections, "fine-tuning-the-scheduler"), Some("0/a.md#Fine-tuning: the scheduler"));
        assert_eq!(anchor_key(&sections, "a"), None, "the document node is not an anchor");
    }
}
