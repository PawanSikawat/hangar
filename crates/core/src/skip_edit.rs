//! Adding and removing words in an `analyse: { skip: [...] }` list as text
//! (#14 slice 17), so the rest of the file stays as the owner wrote it.
//!
//! The `analyse` key is the automation file's own (top level), or one
//! action's in `actions.yaml` (`entry`). Handled forms:
//! - no `analyse` key: one line is added;
//! - `analyse: { … }` on one line, with or without `skip`;
//! - an `analyse:` block whose `skip` is a one-line `[ … ]` list, one word,
//!   or absent.
//!
//! Anything else (a block list under `skip:`, anchors or aliases, a flow
//! spread over lines, quoted words) is refused with the line to write by
//! hand. A trailing comment stays.

/// Where the `analyse` key sits.
#[derive(Debug, Clone, Copy)]
pub enum Owner<'a> {
    /// The automation file: `analyse` at the top level.
    Top,
    /// `actions.yaml`: `analyse` inside this action's entry.
    Entry(&'a str),
}

fn indent(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

/// `(value, comment)` of a line's value part, split at ` #`; the comment
/// keeps the spaces before it.
fn split_comment(v: &str) -> (&str, &str) {
    match v.find(" #") {
        Some(i) => {
            let start = v[..i].trim_end().len();
            (&v[..start], &v[start..])
        }
        None => (v.trim_end(), ""),
    }
}

/// The words of a one-line `[a, b]` list or a single word.
fn words_of(v: &str) -> Result<Vec<String>, String> {
    let inner = match v.strip_prefix('[') {
        Some(r) => r.strip_suffix(']').ok_or("a list that does not close on its line")?,
        None => v,
    };
    inner
        .split(',')
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(|w| {
            if w.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
                Ok(w.to_string())
            } else {
                Err(format!("`{w}` is not a plain word"))
            }
        })
        .collect()
}

fn list(words: &[String]) -> String {
    format!("[{}]", words.join(", "))
}

/// The entries of a one-line flow mapping `{ k: v, … }`, split at top-level commas.
fn flow_entries(v: &str) -> Result<Vec<(String, String)>, String> {
    let inner = v.strip_prefix('{').and_then(|r| r.strip_suffix('}')).ok_or("a mapping that does not close on its line")?;
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in inner.chars() {
        match c {
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            _ => {}
        }
        if c == ',' && depth == 0 {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out.into_iter()
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty())
        .map(|e| {
            let (k, v) = e.split_once(':').ok_or_else(|| format!("`{e}` is not `key: value`"))?;
            Ok((k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

fn flow(entries: &[(String, String)]) -> String {
    format!("{{ {} }}", entries.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join(", "))
}

/// The block the `analyse` key lives in: `(first line, end line exclusive,
/// indent of its keys)`, or `None` when the owner entry does not exist.
fn scope(lines: &[&str], owner: Owner) -> Option<(usize, usize, usize)> {
    match owner {
        Owner::Top => Some((0, lines.len(), 0)),
        Owner::Entry(id) => {
            let at = lines.iter().position(|l| indent(l) == 0 && (l.starts_with(&format!("{id}:"))))?;
            let end = lines[at + 1..]
                .iter()
                .position(|l| !l.trim().is_empty() && indent(l) == 0 && !l.trim_start().starts_with('#'))
                .map_or(lines.len(), |p| at + 1 + p);
            let ind = lines[at + 1..end].iter().find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).map_or(2, |l| indent(l));
            Some((at + 1, end, ind))
        }
    }
}

fn refuse(owner: Owner, words: &[String], why: &str) -> String {
    let line = format!("analyse: {{ skip: {} }}", list(words));
    match owner {
        Owner::Top => format!("{why}: write this yourself: `{line}`"),
        Owner::Entry(id) => format!("{why}: write this yourself under `{id}:`: `{line}`"),
    }
}

/// The edit: `f` gets the current words (empty when absent) and returns the
/// new ones; the file is rewritten around them.
fn edit(text: &str, owner: Owner, shown: &[String], f: impl Fn(Vec<String>) -> Result<Vec<String>, String>) -> Result<String, String> {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect();
    let trailing = text.ends_with('\n');
    if trailing {
        lines.pop();
    }
    let view: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (from, to, ind) = scope(&view, owner).ok_or_else(|| refuse(owner, shown, "that entry is not in the file"))?;
    let key = format!("{}analyse:", " ".repeat(ind));
    let at = (from..to).find(|&i| lines[i].starts_with(&key) && indent(&lines[i]) == ind);
    let pad = " ".repeat(ind);
    match at {
        None => {
            let words = f(vec![])?;
            if words.is_empty() {
                return Ok(text.to_string());
            }
            let line = format!("{pad}analyse: {{ skip: {} }}", list(&words));
            // At the end of the scope, before trailing blank lines.
            let mut at = to;
            // Before trailing blank lines and the next entry's own comments.
            while at > from && (lines[at - 1].trim().is_empty() || (indent(&lines[at - 1]) == 0 && lines[at - 1].starts_with('#'))) {
                at -= 1;
            }
            lines.insert(at, line);
        }
        Some(i) => {
            let value = lines[i][key.len()..].trim_start().to_string();
            let (v, comment) = split_comment(&value);
            let (v, comment) = (v.to_string(), comment.to_string());
            if v.contains(['&', '*', '!']) {
                return Err(refuse(owner, shown, "the analyse block uses an anchor, alias or tag"));
            }
            if v.starts_with('{') {
                let mut entries = flow_entries(&v).map_err(|e| refuse(owner, shown, &e))?;
                let cur = match entries.iter().find(|(k, _)| k == "skip") {
                    Some((_, s)) => words_of(s).map_err(|e| refuse(owner, shown, &e))?,
                    None => vec![],
                };
                let words = f(cur)?;
                entries.retain(|(k, _)| k != "skip");
                if !words.is_empty() {
                    entries.insert(0, ("skip".into(), list(&words)));
                }
                if entries.is_empty() {
                    lines.remove(i);
                } else {
                    lines[i] = format!("{pad}analyse: {}{comment}", flow(&entries));
                }
            } else if v.is_empty() {
                // A block: its children are the more-indented lines below.
                let end = (i + 1..to).find(|&j| !lines[j].trim().is_empty() && indent(&lines[j]) <= ind).unwrap_or(to);
                let children: Vec<usize> =
                    (i + 1..end).filter(|&j| !lines[j].trim().is_empty() && !lines[j].trim_start().starts_with('#')).collect();
                let cind = children.first().map_or(ind + 2, |&j| indent(&lines[j]));
                let skip = children.iter().copied().find(|&j| indent(&lines[j]) == cind && lines[j].trim_start().starts_with("skip:"));
                let cur = match skip {
                    Some(j) => {
                        let (sv, _) = split_comment(lines[j].trim_start()["skip:".len()..].trim());
                        if sv.is_empty() {
                            return Err(refuse(owner, shown, "its skip list is written one item per line"));
                        }
                        if sv.contains(['&', '*', '!', '{']) {
                            return Err(refuse(owner, shown, "its skip list is not a plain list"));
                        }
                        words_of(sv).map_err(|e| refuse(owner, shown, &e))?
                    }
                    None => vec![],
                };
                let words = f(cur)?;
                let cpad = " ".repeat(cind);
                match (skip, words.is_empty()) {
                    (Some(j), false) => {
                        let (_, c) = split_comment(lines[j].trim_start()["skip:".len()..].trim());
                        lines[j] = format!("{cpad}skip: {}{c}", list(&words));
                    }
                    (Some(j), true) => {
                        lines.remove(j);
                        if children.len() == 1 {
                            lines.remove(i);
                        }
                    }
                    (None, false) => lines.insert(i + 1, format!("{cpad}skip: {}", list(&words))),
                    (None, true) => {}
                }
            } else {
                return Err(refuse(owner, shown, "its analyse value is not a block or a one-line mapping"));
            }
        }
    }
    let mut out = lines.join(nl);
    if trailing {
        out.push_str(nl);
    }
    Ok(out)
}

/// Add `words` to the skip list (each once; ones already there are kept).
pub fn add_skip(text: &str, owner: Owner, words: &[String]) -> Result<String, String> {
    edit(text, owner, words, |mut cur| {
        for w in words {
            if !cur.contains(w) {
                cur.push(w.clone());
            }
        }
        Ok(cur)
    })
}

/// Remove `words` from the skip list; refused unless each is there exactly
/// once (the owner changed the list since). An empty list and an empty
/// `analyse` are removed.
pub fn remove_skip(text: &str, owner: Owner, words: &[String]) -> Result<String, String> {
    edit(text, owner, words, |cur| {
        for w in words {
            if cur.iter().filter(|c| *c == w).count() != 1 {
                return Err(format!("`{w}` is no longer in the skip list exactly once: it was changed since"));
            }
        }
        Ok(cur.into_iter().filter(|c| !words.contains(c)).collect())
    })
}

#[cfg(test)]
mod tests;
