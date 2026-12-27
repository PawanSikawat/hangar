//! Rewrite only one top-level entry of a definition file (`tags:`,
//! `executor:`, `default_agent:` …), leaving every other line, comment and
//! blank line as it was.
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

/// The text of the top-level `key:` entry exactly as written (its lines, trailing blank lines left out),
/// or `None` when the file has none.
pub fn top_entry(src: &str, key: &str) -> Option<String> {
    let lines: Vec<&str> = src.lines().collect();
    let start = lines.iter().position(|l| is_top_key(l, key))?;
    let mut end = start + 1;
    while end < lines.len() && is_continuation(lines[end]) {
        end += 1;
    }
    while end > start + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    Some(lines[start..end].join("\n"))
}

/// Set (or, with `None`, remove) the top-level `key:` entry, replacing its
/// whole value whether written in flow or block form. `entry` is the full
/// replacement text (one or more lines, starting with `key:`). A new entry goes
/// after the first of `after` that exists (and its continuation lines), else at
/// the end of the document.
pub fn set_top_entry(src: &str, key: &str, entry: Option<&str>, after: &[&str]) -> String {
    let had_newline = src.ends_with('\n');
    let mut lines: Vec<String> = src.lines().map(String::from).collect();
    let new_lines: Vec<String> = entry.map(|e| e.lines().map(String::from).collect()).unwrap_or_default();
    if let Some(start) = lines.iter().position(|l| is_top_key(l, key)) {
        // The entry runs until the next line that is not part of its value;
        // trailing blank lines stay where they were.
        let mut end = start + 1;
        while end < lines.len() && is_continuation(&lines[end]) {
            end += 1;
        }
        while end > start + 1 && lines[end - 1].trim().is_empty() {
            end -= 1;
        }
        lines.splice(start..end, new_lines);
    } else if !new_lines.is_empty() {
        let anchor = after.iter().find_map(|k| lines.iter().position(|l| is_top_key(l, k)));
        let at = anchor.map_or(lines.len(), |i| {
            // After the whole entry: a blank line inside a block sequence does not end it, but blank lines at
            // its end are not part of it.
            let mut j = i + 1;
            while j < lines.len() && is_continuation(&lines[j]) {
                j += 1;
            }
            while j > i + 1 && lines[j - 1].trim().is_empty() {
                j -= 1;
            }
            j
        });
        // At the end, never after trailing blank lines.
        let at = if anchor.is_none() { lines.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |i| i + 1).min(at) } else { at };
        for (i, l) in new_lines.into_iter().enumerate() {
            lines.insert(at + i, l);
        }
    }
    let mut out = lines.join("\n");
    if had_newline || src.is_empty() {
        out.push('\n');
    }
    out
}

/// The tags a definition file holds right now, cleaned, read from its text (a YAML document's top-level
/// `tags:`, or a Markdown document's front matter). `None` when the entry cannot be read as a list of names.
pub fn current_tags(src: &str, front_matter: bool) -> Option<Vec<String>> {
    let body = if front_matter { split_front(src).ok()?.map_or("", |(front, _)| front) } else { src };
    let Some(entry) = top_entry(body, "tags") else { return Some(Vec::new()) };
    let map: std::collections::BTreeMap<String, Option<Vec<String>>> = crate::yaml::from_str(&entry).ok()?;
    Some(normalize_tags(map.get("tags").cloned().flatten().unwrap_or_default()))
}

/// Set the top-level `tags:` of a YAML document. `tags` must already be clean.
/// A file without tags gets them after its `name:` line (else at the top).
pub fn set_yaml_tags(src: &str, tags: &[String]) -> String {
    let line = (!tags.is_empty()).then(|| tags_line(tags));
    if line.is_some() && !src.lines().any(|l| is_top_key(l, "tags")) && !src.lines().any(|l| is_top_key(l, "name")) {
        let had_newline = src.ends_with('\n') || src.is_empty();
        let mut out = format!("{}\n{src}", line.unwrap_or_default());
        if !had_newline {
            out.truncate(out.trim_end_matches('\n').len());
        }
        return out;
    }
    set_top_entry(src, "tags", line.as_deref(), &["name"])
}

/// Set (or remove) a top-level entry in a Markdown document's front matter,
/// adding front matter if it has none (and there is something to write).
pub fn set_front_matter_entry(text: &str, key: &str, entry: Option<&str>, after: &[&str]) -> Result<String, String> {
    let Some((front, tail)) = split_front(text)? else {
        return Ok(match entry {
            Some(e) => format!("---\n{e}\n---\n{text}"),
            None => text.to_string(),
        });
    };
    if front.is_empty() && entry.is_none() {
        return Ok(text.to_string());
    }
    let front = set_top_entry(front, key, entry, after);
    Ok(format!("---\n{front}{tail}"))
}

/// A Markdown document split at its front matter, the way the loader splits
/// it (`spec/doc.rs`): `Some((front, tail))` where `front` is the front-matter
/// lines (empty for `---` straight followed by `---`, each line ending in its
/// newline) and `tail` starts at the closing `---`; `None` without front
/// matter; an error when it never closes (#40 EDIT-F02).
pub fn split_front(text: &str) -> Result<Option<(&str, &str)>, String> {
    let Some(after) = text.strip_prefix("---").filter(|r| r.starts_with('\n') || r.starts_with("\r\n")) else {
        return Ok(None);
    };
    let start = if after.starts_with("\r\n") { 2 } else { 1 };
    // Closes only at a line that is exactly `---` (the rule Change… enforces): a `---k` or `----` line or a mid-line `---`
    // is part of the front matter, so the splitter closes where a strict reader does.
    let mut at = start;
    let end = loop {
        let rest = &after[at..];
        let line = rest.split('\n').next().unwrap_or_default();
        if line == "---" || line == "---\r" {
            break at;
        }
        at += line.len() + 1;
        if at > after.len() {
            return Err("front matter starts with `---` but never closes".into());
        }
    };
    Ok(Some((&after[start..end], &after[end..])))
}

/// Set `tags:` in a Markdown document's front matter, adding front matter if
/// it has none (and there are tags to write).
pub fn set_front_matter_tags(text: &str, tags: &[String]) -> Result<String, String> {
    let line = (!tags.is_empty()).then(|| tags_line(tags));
    set_front_matter_entry(text, "tags", line.as_deref(), &["name"])
}

/// Add `value` to the list `capabilities.<key>` (`tools` or `network`),
/// keeping the rest of the file as it is. A list written inline (`[a, b]`) gets
/// `, value`; a block list gets a new `- value` line; a missing list or
/// `capabilities:` block is added. Fails when `capabilities` is written inline
/// (`capabilities: { … }`), when the value is already there, or for
/// `network: any`.
pub fn add_capability(src: &str, key: &str, value: &str) -> Result<String, String> {
    let had_newline = src.ends_with('\n');
    let mut lines: Vec<String> = src.lines().map(String::from).collect();
    let indent_of = |l: &str| l.len() - l.trim_start().len();
    let finish = |lines: Vec<String>| {
        let mut out = lines.join("\n");
        if had_newline || src.is_empty() {
            out.push('\n');
        }
        out
    };
    let Some(start) = lines.iter().position(|l| is_top_key(l, "capabilities")) else {
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        lines.push("capabilities:".into());
        lines.push(format!("  {key}: [{value}]"));
        return Ok(finish(lines));
    };
    let rest = lines[start]["capabilities:".len()..].split('#').next().unwrap_or_default().trim().to_string();
    if !rest.is_empty() {
        return Err("capabilities is written inline (`capabilities: { … }`); add it there by hand".into());
    }
    let mut end = start + 1;
    while end < lines.len() && is_continuation(&lines[end]) {
        end += 1;
    }
    while end > start + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    let child_indent =
        lines[start + 1..end].iter().find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).map_or(2, |l| indent_of(l));
    let pad = " ".repeat(child_indent);
    let found = (start + 1..end).find(|&i| indent_of(&lines[i]) == child_indent && is_top_key(lines[i].trim_start(), key));
    let Some(at) = found else {
        lines.insert(end, format!("{pad}{key}: [{value}]"));
        return Ok(finish(lines));
    };
    let line = lines[at].clone();
    let after = line.trim_start()[key.len() + 1..].split(" #").next().unwrap_or_default().trim().to_string();
    if after == "any" {
        return Err(format!("{key} is already `any`"));
    }
    if let Some(inner) = after.strip_prefix('[').and_then(|a| a.strip_suffix(']')) {
        let items: Vec<String> =
            inner.split(',').map(|x| x.trim().trim_matches(|c| c == '"' || c == '\'').to_string()).filter(|x| !x.is_empty()).collect();
        if items.iter().any(|x| x == value) {
            return Err(format!("`{value}` is already in {key}"));
        }
        // The closing bracket of the list, never one inside a trailing comment (#40 EDIT-F03).
        let code_end = line.find(" #").unwrap_or(line.len());
        let close = line[..code_end].rfind(']').ok_or("the list has no closing `]`")?;
        let sep = if items.is_empty() { "" } else { ", " };
        lines[at] = format!("{}{sep}{value}{}", &line[..close], &line[close..]);
        return Ok(finish(lines));
    }
    if !after.is_empty() {
        return Err(format!("{key} is not a list"));
    }
    // A block list: `- item` lines indented deeper than the key.
    // The first `- ` line sets the items' indent; deeper ones belong to an
    // item (a Hangar-run tool's `commands`).
    let mut last = at;
    let mut item_indent = None;
    for (i, l) in lines.iter().enumerate().take(end).skip(at + 1) {
        if l.trim().is_empty() {
            continue;
        }
        if indent_of(l) <= child_indent {
            break;
        }
        if l.trim_start().starts_with("- ") && *item_indent.get_or_insert(indent_of(l)) == indent_of(l) {
            let item = l.trim_start()[2..].split(" #").next().unwrap_or_default().trim().trim_matches(|c| c == '"' || c == '\'');
            if item == value {
                return Err(format!("`{value}` is already in {key}"));
            }
        }
        last = i;
    }
    lines.insert(last + 1, format!("{}- {value}", " ".repeat(item_indent.unwrap_or(child_indent + 2))));
    Ok(finish(lines))
}

/// The lines that differ between two texts, as `-`/`+` lines (for showing a
/// one-line edit before it is made).
pub fn line_diff(old: &str, new: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let mut out = Vec::new();
    out.extend(a[pre..a.len() - suf].iter().map(|l| format!("- {l}")));
    out.extend(b[pre..b.len() - suf].iter().map(|l| format!("+ {l}")));
    out.join("\n")
}

/// A one-line YAML entry `key: value`, quoted when the value needs it.
pub fn scalar_entry(key: &str, value: &str) -> String {
    let v = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let plain = !v.is_empty()
        && !v.starts_with(|c: char| "!&*-?[]{}|>'\"%@`#,".contains(c))
        && !v.contains(": ")
        && !v.contains(" #")
        && !v.ends_with(':')
        && !matches!(v.to_ascii_lowercase().as_str(), "true" | "false" | "null" | "yes" | "no" | "~");
    if plain { format!("{key}: {v}") } else { format!("{key}: {}", crate::yaml::quote(&v)) }
}

/// Rewrite a top-level one-line flow mapping (`entry: { a: x, b: y }  # note`)
/// as a block, one key per line in the order written, the comment kept on the
/// entry's line (#23). An entry already in block form comes back unchanged.
/// Refused for a missing entry, a flow over several lines, nested values or
/// a quoted value with a comma, as [`set_entry_key`] refuses them.
pub fn flow_to_block(src: &str, entry: &str) -> Result<String, String> {
    let had_newline = src.ends_with('\n');
    let mut lines: Vec<String> = src.lines().map(String::from).collect();
    let start = lines.iter().position(|l| is_top_key(l, entry)).ok_or_else(|| format!("there is no `{entry}:` entry"))?;
    let head = lines[start][entry.len() + 1..].to_string();
    let (code, comment) = match head.find(" #") {
        Some(c) => {
            let code = head[..c].trim_end();
            (code.to_string(), head[code.len()..].to_string())
        }
        None => (head.clone(), String::new()),
    };
    let code = code.trim();
    if code.is_empty() {
        return Ok(src.to_string());
    }
    let inner = code.strip_prefix('{').ok_or_else(|| format!("`{entry}:` is not a mapping"))?;
    let inner = inner.strip_suffix('}').ok_or_else(|| format!("`{entry}:` spans several lines"))?;
    if inner.contains(['\'', '"']) && quoted_comma(inner) {
        return Err(format!("`{entry}:` has a quoted value with a comma, which Hangar does not edit"));
    }
    let parts: Vec<&str> = inner.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.iter().any(|p| p.contains('{') || p.contains('[') || !p.contains(':')) {
        return Err(format!("`{entry}:` has values Hangar does not edit"));
    }
    let block: Vec<String> = std::iter::once(format!("{entry}:{comment}")).chain(parts.iter().map(|p| format!("  {p}"))).collect();
    lines.splice(start..=start, block);
    let mut out = lines.join("\n");
    if had_newline {
        out.push('\n');
    }
    Ok(out)
}

/// Set one key inside a top-level mapping entry, leaving everything else in
/// it as written (#14): `executor: { type: claude, max_budget_usd: 5 }` or the
/// same in block form. Refused when the entry is missing, or written in a form
/// this edit does not understand (a flow mapping over several lines).
pub fn set_entry_key(src: &str, entry: &str, key: &str, value: &str) -> Result<String, String> {
    let had_newline = src.ends_with('\n');
    let mut lines: Vec<String> = src.lines().map(String::from).collect();
    let start = lines.iter().position(|l| is_top_key(l, entry)).ok_or_else(|| format!("there is no `{entry}:` entry"))?;
    let head = lines[start][entry.len() + 1..].to_string();
    let (code, comment) = match head.find(" #") {
        Some(c) => {
            let code = head[..c].trim_end();
            (code.to_string(), head[code.len()..].to_string())
        }
        None => (head.clone(), String::new()),
    };
    let code = code.trim();
    if code.starts_with('{') {
        let inner = code.strip_prefix('{').and_then(|c| c.strip_suffix('}')).ok_or_else(|| format!("`{entry}:` spans several lines"))?;
        if inner.contains(['\'', '"']) && quoted_comma(inner) {
            return Err(format!("`{entry}:` has a quoted value with a comma, which Hangar does not edit"));
        }
        let mut parts: Vec<String> = inner.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
        if parts.iter().any(|p| p.contains('{') || p.contains('[')) {
            return Err(format!("`{entry}:` has nested values Hangar does not edit"));
        }
        match parts.iter_mut().find(|p| p.split(':').next().is_some_and(|k| k.trim() == key)) {
            Some(p) => *p = format!("{key}: {value}"),
            None => parts.push(format!("{key}: {value}")),
        }
        lines[start] = format!("{entry}: {{ {} }}{comment}", parts.join(", "));
    } else if code.is_empty() {
        let mut end = start + 1;
        while end < lines.len() && is_continuation(&lines[end]) {
            end += 1;
        }
        let children: Vec<usize> =
            (start + 1..end).filter(|&i| !lines[i].trim().is_empty() && !lines[i].trim_start().starts_with('#')).collect();
        let indent = children.first().map(|&i| lines[i].len() - lines[i].trim_start().len()).unwrap_or(2);
        let own = children.iter().copied().find(|&i| {
            let l = &lines[i];
            l.len() - l.trim_start().len() == indent && l.trim_start().split(':').next().is_some_and(|k| k.trim() == key)
        });
        match own {
            Some(i) => {
                let tail = lines[i].find(" #").map(|c| lines[i][lines[i][..c].trim_end().len()..].to_string()).unwrap_or_default();
                lines[i] = format!("{}{key}: {value}{tail}", " ".repeat(indent));
            }
            None => {
                let at = children.last().map_or(start + 1, |&i| i + 1);
                lines.insert(at, format!("{}{key}: {value}", " ".repeat(indent)));
            }
        }
    } else {
        return Err(format!("`{entry}:` is not a mapping"));
    }
    let mut out = lines.join("\n");
    if had_newline {
        out.push('\n');
    }
    Ok(out)
}

/// Set one key inside a mapping nested in a top-level entry (`entry:` →
/// `block:` → `key: value`), leaving everything else as written (#14 slice
/// 10: one rule of an action's `contract:`). `block:` is added at the end of
/// the entry when it has none. The entry must be in block form; `block` may
/// be in block or one-line flow form, as [`set_entry_key`] edits it.
pub fn set_nested_key(src: &str, entry: &str, block: &str, key: &str, value: &str) -> Result<String, String> {
    let e = Entry::of(src, entry)?;
    // A bare `entry:` has no lines of its own (or only blank ones): nothing to keep, so no blank line is left
    // above the new block.
    let inner_src = if e.inner.iter().all(|l| l.trim().is_empty()) { String::new() } else { e.inner.join("\n") + "\n" };
    let edited = match set_entry_key(&inner_src, block, key, value) {
        Ok(e) => e,
        Err(_) if !e.inner.iter().any(|l| is_top_key(l, block)) => format!("{inner_src}{block}:\n  {key}: {value}\n"),
        Err(err) => return Err(err),
    };
    Ok(e.replace(&edited))
}

/// The raw text of `key` inside `entry:` → `block:` (block form only), as
/// written, without a trailing comment; `None` when it is not there.
pub fn nested_value(src: &str, entry: &str, block: &str, key: &str) -> Option<String> {
    let e = Entry::of(src, entry).ok()?;
    // A one-line flow mapping of plain values: `block: { a: x, b: y }`.
    if let Some(line) = e.inner.iter().find(|l| is_top_key(l, block)) {
        let rest = line[block.len() + 1..].split(" #").next().unwrap_or_default().trim();
        if let Some(inner) = rest.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
            if inner.contains(['{', '[']) {
                return None;
            }
            return inner.split(',').find_map(|p| p.split_once(':').filter(|(k, _)| k.trim() == key).map(|(_, v)| unquote(v.trim())));
        }
    }
    let (start, end, indent) = e.block(block)?;
    e.inner[start + 1..end].iter().find_map(|l| {
        let rest = l.get(indent..)?.strip_prefix(key)?.strip_prefix(':')?;
        (l.len() - l.trim_start().len() == indent).then(|| unquote(rest.split(" #").next().unwrap_or_default().trim()))
    })
}

/// A scalar without the quotes around it (`"write"` → `write`); lists and
/// other values as written.
fn unquote(v: &str) -> String {
    for q in ['"', '\''] {
        if let Some(inner) = v.strip_prefix(q).and_then(|r| r.strip_suffix(q))
            && !inner.contains(q)
        {
            return inner.to_string();
        }
    }
    v.to_string()
}

/// Remove `key` from `entry:` → `block:` (block form), and `block:` itself
/// when nothing is left in it.
pub fn remove_nested_key(src: &str, entry: &str, block: &str, key: &str) -> Result<String, String> {
    let e = Entry::of(src, entry)?;
    let (start, end, indent) = e.block(block).ok_or_else(|| format!("`{entry}:` has no `{block}:` written in block form"))?;
    let mut inner = e.inner.clone();
    let at = (start + 1..end)
        .find(|&i| inner[i].len() - inner[i].trim_start().len() == indent && inner[i].trim_start().split(':').next() == Some(key))
        .ok_or_else(|| format!("`{block}:` has no `{key}:`"))?;
    let mut stop = at + 1;
    while stop < end && (inner[stop].len() - inner[stop].trim_start().len() > indent || inner[stop].trim().is_empty()) {
        stop += 1;
    }
    inner.drain(at..stop);
    let left = inner[start + 1..end - (stop - at)].iter().any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
    if !left {
        inner.drain(start..end - (stop - at));
    }
    Ok(e.replace(&(inner.join("\n") + "\n")))
}

/// [`remove_nested_key`] that also takes `block:` written as one line (`block: { a: x, b: y }`), and that leaves the
/// text as it is when the key (or the block) is not there: the key is "unset", not required to exist. A flow block
/// left without keys is removed.
pub fn unset_nested_key(src: &str, entry: &str, block: &str, key: &str) -> Result<String, String> {
    let e = Entry::of(src, entry)?;
    let Some(at) = e.inner.iter().position(|l| is_top_key(l, block)) else { return Ok(src.to_string()) };
    let rest = e.inner[at][block.len() + 1..].to_string();
    let (code, comment) = match rest.find(" #") {
        Some(c) => (rest[..c].trim().to_string(), rest[rest[..c].trim_end().len()..].to_string()),
        None => (rest.trim().to_string(), String::new()),
    };
    if code.is_empty() {
        return if nested_value(src, entry, block, key).is_some() {
            remove_nested_key(src, entry, block, key)
        } else {
            Ok(src.to_string())
        };
    }
    let inner =
        code.strip_prefix('{').and_then(|c| c.strip_suffix('}')).ok_or_else(|| format!("`{block}:` is not a mapping Hangar edits"))?;
    if inner.contains(['\'', '"']) && quoted_comma(inner) {
        return Err(format!("`{block}:` has a quoted value with a comma, which Hangar does not edit"));
    }
    if inner.contains(['{', '[']) {
        return Err(format!("`{block}:` has nested values Hangar does not edit"));
    }
    let parts: Vec<&str> = inner.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    let kept: Vec<&str> = parts.iter().copied().filter(|p| p.split(':').next().is_none_or(|k| k.trim() != key)).collect();
    if kept.len() == parts.len() {
        return Ok(src.to_string());
    }
    let mut lines = e.inner.clone();
    if kept.is_empty() {
        lines.remove(at);
    } else {
        lines[at] = format!("{block}: {{ {} }}{comment}", kept.join(", "));
    }
    Ok(e.replace(&(lines.join("\n") + "\n")))
}

/// A top-level entry in block form, its lines dedented.
struct Entry<'a> {
    lines: Vec<&'a str>,
    start: usize,
    end: usize,
    pad: String,
    inner: Vec<String>,
    had_newline: bool,
}

impl<'a> Entry<'a> {
    fn of(src: &'a str, entry: &str) -> Result<Self, String> {
        let lines: Vec<&str> = src.lines().collect();
        let start = lines.iter().position(|l| is_top_key(l, entry)).ok_or_else(|| format!("there is no `{entry}:` entry"))?;
        if !lines[start][entry.len() + 1..].split(" #").next().unwrap_or_default().trim().is_empty() {
            return Err(format!("`{entry}:` is not written in block form"));
        }
        let mut end = start + 1;
        while end < lines.len() && is_continuation(lines[end]) {
            end += 1;
        }
        // Trailing blank lines belong to what follows.
        while end > start + 1 && lines[end - 1].trim().is_empty() {
            end -= 1;
        }
        let body = &lines[start + 1..end];
        // Anchors, aliases and merge keys share values with other entries: never edited.
        if body.iter().any(|l| {
            let t = l.trim_start();
            t.starts_with("<<") || t.contains(": &") || t.contains(": *") || t.starts_with('&') || t.starts_with('*')
        }) {
            return Err(format!("`{entry}:` uses YAML anchors or aliases, which Hangar does not edit"));
        }
        let indent =
            body.iter().find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).map_or(2, |l| l.len() - l.trim_start().len());
        let pad = " ".repeat(indent);
        if body.iter().any(|l| !l.trim().is_empty() && !l.starts_with(&pad)) {
            return Err(format!("`{entry}:` is indented in a way Hangar does not edit"));
        }
        let inner = body.iter().map(|l| l.get(indent..).unwrap_or("").to_string()).collect();
        Ok(Entry { lines, start, end, pad, inner, had_newline: src.ends_with('\n') })
    }

    /// `block:` in block form: its line, the end of its children, their indent.
    fn block(&self, block: &str) -> Option<(usize, usize, usize)> {
        let start = self.inner.iter().position(|l| is_top_key(l, block))?;
        if !self.inner[start][block.len() + 1..].split(" #").next().unwrap_or_default().trim().is_empty() {
            return None;
        }
        let mut end = start + 1;
        while end < self.inner.len() && is_continuation(&self.inner[end]) {
            end += 1;
        }
        while end > start + 1 && self.inner[end - 1].trim().is_empty() {
            end -= 1;
        }
        let indent = self.inner[start + 1..end].iter().find(|l| !l.trim().is_empty()).map_or(2, |l| l.len() - l.trim_start().len());
        Some((start, end, indent))
    }

    /// The source with this entry's body replaced by `inner` (dedented).
    fn replace(&self, inner: &str) -> String {
        let mut out: Vec<String> = self.lines[..=self.start].iter().map(|l| (*l).to_string()).collect();
        // A body with nothing left adds no blank line.
        if !inner.trim().is_empty() {
            out.extend(inner.lines().map(|l| if l.is_empty() { String::new() } else { format!("{}{l}", self.pad) }));
        }
        out.extend(self.lines[self.end..].iter().map(|l| (*l).to_string()));
        let mut text = out.join("\n");
        if self.had_newline {
            text.push('\n');
        }
        text
    }
}

/// Whether a comma sits inside a quoted string (a split on commas would cut it).
fn quoted_comma(s: &str) -> bool {
    let mut quote: Option<char> = None;
    for c in s.chars() {
        match (quote, c) {
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (Some(_), ',') => return true,
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tags_a_file_holds_are_read_from_its_text() {
        assert_eq!(current_tags("name: x\ntags: [B, a, b]\n", false), Some(vec!["b".into(), "a".into()]));
        assert_eq!(current_tags("name: x\ntags:\n  - one\n  - two # note\nother: 1\n", false), Some(vec!["one".into(), "two".into()]));
        assert_eq!(current_tags("name: x\n", false), Some(vec![]));
        assert_eq!(current_tags("name: x\ntags:\n", false), Some(vec![]));
        assert_eq!(current_tags("name: x\ntags: {a: 1}\n", false), None);
        assert_eq!(current_tags("---\nname: x\ntags: [p]\n---\nbody\n", true), Some(vec!["p".into()]));
        assert_eq!(current_tags("no front matter\n", true), Some(vec![]));
        assert_eq!(current_tags("---\nnever closes\n", true), None);
    }

    #[test]
    fn a_top_entry_is_read_as_written_and_put_back_exactly() {
        use super::{set_top_entry, top_entry};
        let flow = "name: a\ntrigger: { type: manual }  # by hand\ntags: [x]\n";
        assert_eq!(top_entry(flow, "trigger").as_deref(), Some("trigger: { type: manual }  # by hand"));
        let block = "name: a\ntrigger:\n  type: manual\n  # why\n\n\ntags: [x]\n";
        assert_eq!(top_entry(block, "trigger").as_deref(), Some("trigger:\n  type: manual\n  # why"));
        assert_eq!(top_entry("name: a\n", "trigger"), None);
        assert_eq!(top_entry("trigger: x", "trigger").as_deref(), Some("trigger: x"));
        // A new entry goes after the whole of the entry it follows, a blank line inside its sequence included.
        let seq = "name: a\ntags:\n  - a\n\n  - b\n\nother: 1\n";
        assert_eq!(
            set_top_entry(seq, "trigger", Some("trigger: { type: manual }"), &["tags"]),
            "name: a\ntags:\n  - a\n\n  - b\ntrigger: { type: manual }\n\nother: 1\n"
        );
        assert_eq!(
            set_top_entry("tags:\n  - a\n\n  - b", "trigger", Some("trigger: { type: manual }"), &["tags"]),
            "tags:\n  - a\n\n  - b\ntrigger: { type: manual }"
        );
        // A replaced entry goes back byte for byte, present or absent.
        for src in [flow, block, "name: a\ndescription: d\ntags: [x]\n"] {
            let old = top_entry(src, "trigger");
            let written = set_top_entry(src, "trigger", Some("trigger: { type: schedule, cron: \"0 9 * * 1-5\" }"), &["name"]);
            assert_ne!(written, src);
            assert_eq!(set_top_entry(&written, "trigger", old.as_deref(), &["name"]), src, "{src}");
        }
    }

    #[test]
    fn empty_front_matter_gets_the_entry_inside_it() {
        let text = "---\n---\nbody\n\n---\nrule\n";
        let out = set_front_matter_tags(text, &["a".to_string()]).expect("ok");
        assert_eq!(out, "---\ntags: [a]\n---\nbody\n\n---\nrule\n");
        let no_rule = set_front_matter_tags("---\n---\nbody\n", &["a".to_string()]).expect("ok");
        assert_eq!(no_rule, "---\ntags: [a]\n---\nbody\n");
        assert_eq!(set_front_matter_tags("---\n---\nbody\n", &[]).expect("ok"), "---\n---\nbody\n");
        assert_eq!(split_front("---\r\n---\r\nb").expect("ok"), Some(("", "---\r\nb")));
        assert_eq!(split_front("no front").expect("ok"), None);
        assert!(split_front("---\nname: x\n").is_err());
        // Only a bare `---` line closes: `---k`, `----` and a mid-line `---` are part of the front matter.
        assert!(split_front("---\nname: x\n---k\n").is_err());
        assert!(split_front("---\nname: x\n----\n").is_err());
        assert!(split_front("---\nname: x\ndescription: a --- b\n").is_err());
        assert!(split_front("---\nname: x\n---  \n").is_err());
        assert_eq!(split_front("---\nname: x\n----\nk: 1\n---\nb").expect("ok"), Some(("name: x\n----\nk: 1\n", "---\nb")));
        assert_eq!(split_front("---\nname: x\n---").expect("ok"), Some(("name: x\n", "---")));
    }

    #[test]
    fn grant_to_an_inline_list_ignores_a_bracket_in_the_comment() {
        let out = add_capability("name: x\ncapabilities:\n  tools: [gh] # see [docs]\n", "tools", "jq").expect("ok");
        assert_eq!(out, "name: x\ncapabilities:\n  tools: [gh, jq] # see [docs]\n");
    }

    use super::flow_to_block;

    #[test]
    fn a_one_line_flow_mapping_becomes_a_block() {
        assert_eq!(flow_to_block("a: { b: 1, c: x }  # n\nd: 2\n", "a"), Ok("a:  # n\n  b: 1\n  c: x\nd: 2\n".to_string()));
        assert_eq!(flow_to_block("a: { b: 1 }", "a"), Ok("a:\n  b: 1".to_string()), "no newline added");
        assert_eq!(flow_to_block("a:\n  b: 1\n", "a"), Ok("a:\n  b: 1\n".to_string()), "a block stays as it is");
        assert!(flow_to_block("b: 1\n", "a").is_err(), "no entry");
        assert!(flow_to_block("a: [x]\n", "a").is_err(), "not a mapping");
        assert!(flow_to_block("a: { b: 1,\n  c: 2 }\n", "a").is_err(), "several lines");
        assert!(flow_to_block("a: { b: 'x, y' }\n", "a").is_err(), "a quoted comma");
        assert!(flow_to_block("a: { b: { c: 1 } }\n", "a").is_err(), "nested");
        assert!(flow_to_block("a: { b }\n", "a").is_err(), "a key without a value");
    }

    #[test]
    fn a_nested_key_is_unset_in_block_or_flow_form_and_left_alone_when_absent() {
        let flow = "agents:\n  # c\n  claude: { binary: x, model: m }  # why\n  codex: { model: only }\n";
        assert_eq!(
            unset_nested_key(flow, "agents", "claude", "model").expect("flow"),
            "agents:\n  # c\n  claude: { binary: x }  # why\n  codex: { model: only }\n"
        );
        assert_eq!(
            unset_nested_key(flow, "agents", "codex", "model").expect("last key"),
            "agents:\n  # c\n  claude: { binary: x, model: m }  # why\n"
        );
        assert_eq!(unset_nested_key(flow, "agents", "claude", "effort").expect("absent key"), flow);
        assert_eq!(unset_nested_key(flow, "agents", "nope", "model").expect("absent block"), flow);
        let block = "agents:\n  claude:\n    binary: x\n    model: m\n";
        assert_eq!(unset_nested_key(block, "agents", "claude", "model").expect("block"), "agents:\n  claude:\n    binary: x\n");
        assert_eq!(unset_nested_key(block, "agents", "claude", "effort").expect("absent in block"), block);
        assert_eq!(unset_nested_key("agents:\n  claude:\n    model: m\n", "agents", "claude", "model").expect("empty"), "agents:\n");
        assert!(unset_nested_key("agents: {}\n", "agents", "claude", "model").is_err(), "not block form");
        assert!(unset_nested_key("agents:\n  claude: m\n", "agents", "claude", "model").is_err(), "not a mapping");
        assert!(unset_nested_key("agents:\n  claude: { a: \"x, y\", model: m }\n", "agents", "claude", "model").is_err(), "quoted comma");
        assert!(unset_nested_key("agents:\n  claude: { a: [1], model: m }\n", "agents", "claude", "model").is_err(), "nested");
    }

    #[test]
    fn a_nested_key_changes_alone() {
        let src = "a:\n  name: A\n  contract:\n    to: [\"{{profile.x}}\"]  # mine\n    links: [github.com]\nb:\n  name: B\n\nc:\n  name: C\n  contract: { max_chars: 10 }\n";
        let out = set_nested_key(src, "a", "contract", "max_chars", "1200").expect("set");
        assert_eq!(
            out,
            "a:\n  name: A\n  contract:\n    to: [\"{{profile.x}}\"]  # mine\n    links: [github.com]\n    max_chars: 1200\nb:\n  name: B\n\nc:\n  name: C\n  contract: { max_chars: 10 }\n"
        );
        let out = set_nested_key(src, "a", "contract", "links", "[]").expect("replace");
        assert!(out.contains("    links: []\nb:"), "{out}");
        // No contract yet: added at the end of the entry, before the blank line.
        let out = set_nested_key(src, "b", "contract", "links", "[github.com]").expect("add");
        assert!(out.contains("b:\n  name: B\n  contract:\n    links: [github.com]\n\nc:"), "{out}");
        // A one-line flow contract.
        let out = set_nested_key(src, "c", "contract", "only_for", "[release-vote]").expect("flow");
        assert!(out.ends_with("  contract: { max_chars: 10, only_for: [release-vote] }\n"), "{out}");
        assert!(set_nested_key(src, "nope", "contract", "links", "[]").is_err());
        assert!(set_nested_key("a: { contract: {} }\n", "a", "contract", "links", "[]").is_err());
        assert!(set_nested_key("a:\n    name: A\n  contract: {}\n", "a", "contract", "links", "[]").is_err(), "uneven indent");
        assert!(set_nested_key("a:\n  contract: *strict\n", "a", "contract", "links", "[]").is_err(), "an alias");
        assert!(set_nested_key("a:\n  <<: *base\n  name: A\n", "a", "contract", "links", "[]").is_err(), "a merge key");
        // Read a raw value; remove a key, and the block once it is empty.
        assert_eq!(nested_value(src, "a", "contract", "to").as_deref(), Some("[\"{{profile.x}}\"]"));
        assert_eq!(nested_value(src, "a", "contract", "max_chars"), None);
        assert_eq!(nested_value(src, "c", "contract", "max_chars").as_deref(), Some("10"), "a one-line flow map is read");
        assert_eq!(
            nested_value("c:\n  contract: { links: [a], max_chars: 10 }\n", "c", "contract", "max_chars"),
            None,
            "nested values are not"
        );
        assert_eq!(
            nested_value("c:\n  connectors: { github: \"write\" }\n", "c", "connectors", "github").as_deref(),
            Some("write"),
            "quotes go"
        );
        assert_eq!(nested_value("c:\n  connectors:\n    github: 'read'\n", "c", "connectors", "github").as_deref(), Some("read"));
        let out = remove_nested_key(src, "a", "contract", "links").expect("remove");
        assert!(out.starts_with("a:\n  name: A\n  contract:\n    to: [\"{{profile.x}}\"]  # mine\nb:"), "{out}");
        let added = set_nested_key(src, "b", "contract", "links", "[github.com]").expect("add");
        assert_eq!(remove_nested_key(&added, "b", "contract", "links").expect("back"), src, "undo leaves the file as it was");
        assert!(remove_nested_key(src, "b", "contract", "links").is_err());
        assert!(remove_nested_key(src, "a", "contract", "nope").is_err());
        // A key with lines of its own goes whole; trailing blank lines stay put.
        let listed = "a:\n  contract:\n    must_not_contain:\n      - x\n      - y\n    max_chars: 10\n\n\nb: 1\n";
        assert_eq!(
            remove_nested_key(listed, "a", "contract", "must_not_contain").expect("whole"),
            "a:\n  contract:\n    max_chars: 10\n\n\nb: 1\n"
        );
        assert!(set_nested_key("a:\n  contract: [x]\n", "a", "contract", "links", "[]").is_err(), "not a mapping");
    }
    use super::*;

    #[test]
    fn a_quoted_value_with_a_comma_is_refused_in_a_flow_entry() {
        let src = "trigger: { type: schedule, cron: '0 9,17 * * *' }\n";
        assert!(set_entry_key(src, "trigger", "cron", "'0 9 * * *'").expect_err("refused").contains("comma"));
        assert_eq!(
            set_entry_key("trigger: { type: schedule, cron: '*/5 * * * *' }\n", "trigger", "cron", "'*/10 * * * *'").expect("set"),
            "trigger: { type: schedule, cron: '*/10 * * * *' }\n"
        );
        assert_eq!(
            set_entry_key("trigger:\n  type: schedule\n  cron: \"0 * * * *\"  # hourly\n", "trigger", "cron", "'0 */2 * * *'")
                .expect("set"),
            "trigger:\n  type: schedule\n  cron: '0 */2 * * *'  # hourly\n"
        );
        assert!(!quoted_comma("a: 'x', b: \"y\""));
    }

    #[test]
    fn one_key_in_an_entry_changes_and_nothing_else() {
        let flow = "name: A\nexecutor: { type: claude, effort: high, max_budget_usd: 5 }   # the vote's tool\nsteps: []\n";
        assert_eq!(
            set_entry_key(flow, "executor", "max_budget_usd", "7.5").expect("set"),
            "name: A\nexecutor: { type: claude, effort: high, max_budget_usd: 7.5 }   # the vote's tool\nsteps: []\n"
        );
        assert_eq!(
            set_entry_key("executor: { type: claude }\n", "executor", "max_budget_usd", "2").expect("added"),
            "executor: { type: claude, max_budget_usd: 2 }\n"
        );
        let block = "executor:\n  type: claude\n  # spend\n  max_budget_usd: 5 # per run\n  model: opus\nsteps: []";
        assert_eq!(
            set_entry_key(block, "executor", "max_budget_usd", "7.5").expect("set"),
            "executor:\n  type: claude\n  # spend\n  max_budget_usd: 7.5 # per run\n  model: opus\nsteps: []"
        );
        assert_eq!(
            set_entry_key("executor:\n    type: claude\nsteps: []\n", "executor", "max_budget_usd", "3").expect("added"),
            "executor:\n    type: claude\n    max_budget_usd: 3\nsteps: []\n"
        );
        assert!(set_entry_key("name: A\n", "executor", "max_budget_usd", "1").is_err());
        assert!(set_entry_key("executor: { type: claude,\n  model: opus }\n", "executor", "max_budget_usd", "1").is_err());
        assert!(set_entry_key("executor: { type: claude, env: { A: b } }\n", "executor", "max_budget_usd", "1").is_err());
        assert!(set_entry_key("executor: claude\n", "executor", "max_budget_usd", "1").is_err());
    }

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
        assert_eq!(set_yaml_tags(src, &t(&["lumen", "rc"])), "name: Vote\n# who it is for\ntags: [lumen, rc]\ntrigger: { type: manual }\n");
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

    #[test]
    fn any_top_entry_can_be_replaced_added_or_removed() {
        let src = "name: A\n# the tool\nexecutor:\n  type: claude\n  effort: high\nsteps: []\n";
        assert_eq!(
            set_top_entry(src, "executor", Some("executor: { type: codex }"), &[]),
            "name: A\n# the tool\nexecutor: { type: codex }\nsteps: []\n"
        );
        assert_eq!(set_top_entry(src, "executor", None, &[]), "name: A\n# the tool\nsteps: []\n");
        let src = "name: A\ntrigger:\n  type: manual\nsteps: []\n";
        assert_eq!(
            set_top_entry(src, "executor", Some("executor: { type: codex }"), &["trigger", "name"]),
            "name: A\ntrigger:\n  type: manual\nexecutor: { type: codex }\nsteps: []\n"
        );
        assert_eq!(
            set_top_entry("listen: x\n\n", "default_agent", Some("default_agent: codex"), &[]),
            "listen: x\ndefault_agent: codex\n\n"
        );
        assert_eq!(set_top_entry("", "default_agent", Some("default_agent: codex"), &[]), "default_agent: codex\n");
        let multi = "agents:\n  codex: { model: m }\n";
        assert_eq!(
            set_top_entry("listen: x\nagents:\n  claude: {}\n# end\n", "agents", Some(multi.trim_end()), &[]),
            "listen: x\nagents:\n  codex: { model: m }\n# end\n"
        );
    }

    #[test]
    fn front_matter_entries_and_scalars() {
        let doc = "---\nname: A\ndescription: old\n---\nBody\n";
        assert_eq!(
            set_front_matter_entry(doc, "description", Some("description: new"), &["name"]).expect("ok"),
            "---\nname: A\ndescription: new\n---\nBody\n"
        );
        assert_eq!(set_front_matter_entry(doc, "description", None, &[]).expect("ok"), "---\nname: A\n---\nBody\n");
        assert_eq!(
            set_front_matter_entry("Body\n", "description", Some("description: x"), &[]).expect("ok"),
            "---\ndescription: x\n---\nBody\n"
        );
        assert_eq!(scalar_entry("description", "Use it  to vote."), "description: Use it to vote.");
        assert_eq!(scalar_entry("description", "Votes: on RCs"), "description: \"Votes: on RCs\"");
        assert_eq!(scalar_entry("description", "[VOTE] threads"), "description: \"[VOTE] threads\"");
    }

    #[test]
    fn capabilities_grow_one_entry_at_a_time() {
        let flow = "name: A\ncapabilities:\n  tools: [git, gpg]  # programs\n  network: [pypi.org]\nsteps: []\n";
        assert_eq!(
            add_capability(flow, "tools", "bash").expect("adds"),
            "name: A\ncapabilities:\n  tools: [git, gpg, bash]  # programs\n  network: [pypi.org]\nsteps: []\n"
        );
        assert!(add_capability(flow, "tools", "git").is_err(), "already there");
        let block = "capabilities:\n    tools:\n      - git\n    paths: { /w: write }\n";
        assert_eq!(
            add_capability(block, "tools", "bash").expect("adds"),
            "capabilities:\n    tools:\n      - git\n      - bash\n    paths: { /w: write }\n"
        );
        assert_eq!(
            add_capability(block, "network", "api.github.com").expect("adds"),
            "capabilities:\n    tools:\n      - git\n    paths: { /w: write }\n    network: [api.github.com]\n"
        );
        assert_eq!(add_capability("name: A\n\n", "network", "x.org").expect("adds"), "name: A\ncapabilities:\n  network: [x.org]\n");
        assert!(add_capability("capabilities: { tools: [a] }\n", "tools", "b").is_err(), "inline is left to the owner");
        // A Hangar-run tool's own list is not the tools list.
        let served = "capabilities:\n  tools:\n    - git\n    - name: gh\n      run_by: hangar\n      commands:\n        - { id: v, args: [pr] }\n  network: [x.org]\n";
        assert_eq!(
            add_capability(served, "tools", "bash").expect("adds"),
            "capabilities:\n  tools:\n    - git\n    - name: gh\n      run_by: hangar\n      commands:\n        - { id: v, args: [pr] }\n    - bash\n  network: [x.org]\n"
        );
        assert!(add_capability("capabilities:\n  network: any\n", "network", "x.org").is_err());
        assert_eq!(add_capability("capabilities:\n  tools: []\n", "tools", "git").expect("adds"), "capabilities:\n  tools: [git]\n");
        assert_eq!(line_diff("a\nb\nc\n", "a\nB\nc\n"), "- b\n+ B");
    }
}
