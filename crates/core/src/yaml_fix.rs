//! Fixes Hangar can work out by itself for a definition that does not load
//! (#14 slice 16). Pure: a loader message and the file's text in, the fixed
//! text out, or nothing. Only two messages are handled, and only when the
//! line they name has exactly the shape the fix assumes:
//!
//! - `mapping values are not allowed … at line L column C`, where the colon at
//!   C is inside the value (not the key's own): the value is double-quoted;
//! - ``unknown field `X`, expected … at line L column C``, where exactly one
//!   expected name is within two edits: the key is renamed.
//!
//! Every other message gets no fix here.

/// One fix: where, what, and the line before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    /// 1-based line in the file.
    pub line: usize,
    /// What it does, in words ("quote the value on line 9").
    pub what: String,
    pub before: String,
    pub after: String,
}

/// The `line` and `column` a loader message names (`at line L column C`),
/// the first occurrence.
pub fn position(message: &str) -> Option<(usize, usize)> {
    let rest = &message[message.find(" at line ")? + " at line ".len()..];
    let (line, rest) = rest.split_once(' ')?;
    let col = rest.strip_prefix("column ")?;
    let col: String = col.chars().take_while(char::is_ascii_digit).collect();
    Some((line.parse().ok()?, col.parse().ok()?))
}

/// Every line a message names (`at line L`, also in "while parsing … at line M").
pub fn lines_named(message: &str) -> Vec<usize> {
    message
        .match_indices(" at line ")
        .filter_map(|(i, m)| message[i + m.len()..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .collect()
}

/// The fix for `message` on `text`, with the fixed text; `None` when Hangar
/// has none.
pub fn fix(message: &str, text: &str) -> Option<(String, Fix)> {
    let (line, col) = position(message)?;
    if crate::deffix::mixed_endings(text) {
        return None;
    }
    if message.contains("mapping values are not allowed") {
        quote_value(text, line, col)
    } else if message.contains("unknown field `") {
        rename_key(message, text, line, col)
    } else {
        None
    }
}

/// The file's lines, each without its line ending, and whether it used CRLF.
fn split(text: &str) -> (Vec<&str>, bool) {
    let crlf = text.contains("\r\n");
    (text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect(), crlf)
}

fn join(lines: &[String], crlf: bool) -> String {
    lines.join(if crlf { "\r\n" } else { "\n" })
}

fn indent(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

/// `indent [- ]key: value`: the byte index of the key, of its colon and of
/// the value's start, or `None` for any other shape.
fn key_line(l: &str) -> Option<(usize, usize, usize)> {
    let start = indent(l);
    let body_at = start + if l[start..].starts_with("- ") { 2 } else { 0 };
    let rest = &l[body_at..];
    let key_len = rest.find(": ")?;
    let key = &rest[..key_len];
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return None;
    }
    let colon = body_at + key_len;
    let value_at = colon + 2 + (rest[key_len + 2..].len() - rest[key_len + 2..].trim_start_matches(' ').len());
    (value_at < l.trim_end().len()).then_some((body_at, colon, value_at))
}

fn quote_value(text: &str, line: usize, col: usize) -> Option<(String, Fix)> {
    let (lines, crlf) = split(text);
    let l = *lines.get(line.checked_sub(1)?)?;
    let (key_at, colon, value_at) = key_line(l)?;
    // The offending colon must be inside the value: its column (1-based,
    // counted in characters, as the YAML parser counts) lies past the key's.
    if col <= l[..=colon].chars().count() {
        return None;
    }
    let value = l[value_at..].trim_end();
    if value.starts_with(['"', '\'', '|', '>', '[', '{', '&', '*', '!', '%', '@', '`', '#'])
        || value.contains(" #")
        || value.chars().any(crate::deffix::bad_char)
    {
        return None;
    }
    // A plain value that goes on to the next line (a continuation, indented
    // past the key) is not one line.
    if lines.get(line).is_some_and(|n| !n.trim().is_empty() && indent(n) > key_at) {
        return None;
    }
    let quoted = format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""));
    let after = format!("{}{quoted}", &l[..value_at]);
    let mut out: Vec<String> = lines.iter().map(|s| (*s).to_string()).collect();
    out[line - 1] = after.clone();
    Some((join(&out, crlf), Fix { line, what: format!("quote the value on line {line}"), before: l.to_string(), after }))
}

/// The names in backticks after "expected".
fn expected_names(message: &str) -> Vec<&str> {
    let Some(i) = message.find(", expected ") else { return vec![] };
    let tail = &message[i + ", expected ".len()..];
    let tail = tail.split(" at line ").next().unwrap_or(tail);
    tail.split('`').skip(1).step_by(2).collect()
}

/// Edit distance with adjacent swaps (optimal string alignment).
pub fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

fn rename_key(message: &str, text: &str, line: usize, col: usize) -> Option<(String, Fix)> {
    let bad = message.split("unknown field `").nth(1)?.split('`').next()?;
    let mut best: Vec<(&str, usize)> =
        expected_names(message).into_iter().map(|n| (n, distance(bad, n))).filter(|(_, d)| *d <= 2).collect();
    best.sort_by_key(|(_, d)| *d);
    let (name, dist) = *best.first()?;
    // Short names are close to many others: one edit only below 6 characters.
    let most = if name.chars().count() < 6 { 1 } else { 2 };
    if dist > most || best.iter().filter(|(_, d)| *d == dist).count() > 1 || bad.len() <= dist {
        return None;
    }
    let (lines, crlf) = split(text);
    let l = *lines.get(line.checked_sub(1)?)?;
    // The key must sit exactly at the column the message names.
    let at = l.char_indices().nth(col.checked_sub(1)?).map(|(i, _)| i)?;
    if !l[at..].starts_with(&format!("{bad}:")) || !l[..at].chars().all(|c| c == ' ' || c == '-') {
        return None;
    }
    // Refused when the mapping already has that key: lines at the key's
    // column in the same mapping. A list item's mapping starts at its `- `
    // line and ends at the next `- ` of the same list.
    let key_col = at;
    let item_start = |s: &str| key_col >= 2 && indent(s) == key_col - 2 && s[indent(s)..].starts_with("- ");
    let has_key = |s: &str| {
        let s_at = indent(s) + if s[indent(s)..].starts_with("- ") { 2 } else { 0 };
        s_at == key_col && s[s_at..].starts_with(&format!("{name}:"))
    };
    let in_block = |s: &str| s.trim().is_empty() || indent(s) >= key_col.saturating_sub(2);
    let mut taken = false;
    if !item_start(l) {
        for s in lines[..line - 1].iter().rev().copied().take_while(|s| in_block(s)) {
            taken |= has_key(s);
            if item_start(s) {
                break;
            }
        }
    }
    taken |= lines[line..].iter().copied().take_while(|s| in_block(s) && !item_start(s)).any(has_key);
    if taken {
        return None;
    }
    let fixed = format!("{}{name}{}", &l[..at], &l[at + bad.len()..]);
    let mut out: Vec<String> = lines.iter().map(|s| (*s).to_string()).collect();
    out[line - 1] = fixed.clone();
    Some((join(&out, crlf), Fix { line, what: format!("rename `{bad}` to `{name}` on line {line}"), before: l.to_string(), after: fixed }))
}

#[cfg(test)]
mod tests;
