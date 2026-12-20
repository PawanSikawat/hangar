//! Entities (#15 slice 6): names declared at the top level of a pack's code
//! files, as the splitter reads them, and where a pack's text mentions them.
//! Pure. Not a parser: a line that looks like a declaration (inside a
//! docstring, say) can add a false definition, and nothing depends on it.

use crate::ksplit::{Lang, is_decl, starts_word, strip_words};

/// The shortest and longest name an entity may have.
pub const NAME_LEN: std::ops::RangeInclusive<usize> = 3..=100;
/// Mentions answered for one name, and per document.
pub const MAX_MENTIONS: usize = 50;
pub const MENTIONS_PER_DOC: usize = 3;
/// Search hits read to find mentions (a common name is cut here).
pub const CANDIDATES: usize = 2000;
/// Live code nodes read to build a pack's name map.
pub const MAP_BUDGET: usize = 200_000;
/// Names listed for one prefix.
pub const MAX_LISTED: usize = 100;
/// The longest mention line, in characters.
const LINE: usize = 120;

fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The identifier `s` starts with, if it is a name an entity may have.
fn ident(s: &str) -> Option<String> {
    let s = s.trim_start();
    if !s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        return None;
    }
    let end = s.find(|c: char| !ident_char(c)).unwrap_or(s.len());
    let name = &s[..end];
    // A name followed by a non-ASCII letter is part of a longer, non-ASCII one.
    if s[end..].starts_with(|c: char| c.is_alphanumeric()) {
        return None;
    }
    NAME_LEN.contains(&name.len()).then(|| name.to_string())
}

/// What follows keyword `k` at the start of `s`, when `s` starts with it as a word.
fn after<'a>(s: &'a str, k: &str) -> Option<&'a str> {
    starts_word(s, k).then(|| s[k.len()..].trim_start())
}

/// The name a column-0 declaration line declares, as the splitter reads it.
pub fn declared_name(lang: Lang, line: &str) -> Option<String> {
    if !is_decl(lang, line) {
        return None;
    }
    match lang {
        Lang::Rust => {
            let s = strip_words(line, &["pub", "async", "unsafe", "default"]);
            let s = after(s, "const").filter(|r| starts_word(r, "fn")).unwrap_or(s);
            if let Some(r) = s.strip_prefix("macro_rules!") {
                return ident(r);
            }
            if let Some(r) = after(s, "static") {
                return ident(after(r, "mut").unwrap_or(r));
            }
            ["fn", "struct", "enum", "trait", "type", "const", "mod", "union"].iter().find_map(|k| after(s, k)).and_then(ident)
        }
        Lang::Python => after(line, "def").or_else(|| line.strip_prefix("async def ")).or_else(|| after(line, "class")).and_then(ident),
        Lang::Go => {
            if let Some(r) = after(line, "func") {
                // A method: `func (r *T) Name(`.
                let r = match r.strip_prefix('(') {
                    Some(inner) => inner.split_once(')').map(|(_, rest)| rest)?,
                    None => r,
                };
                return ident(r);
            }
            ["type", "var", "const"].iter().find_map(|k| after(line, k)).filter(|r| !r.starts_with('(')).and_then(ident)
        }
        Lang::Js => {
            let s = strip_words(line, &["export", "default", "declare", "abstract", "async"]);
            let s =
                s.strip_prefix("function*").map(str::trim_start).or_else(|| after(s, "function")).map(|r| r.strip_prefix('*').unwrap_or(r));
            match s {
                Some(r) => ident(r),
                None => {
                    let s = strip_words(line, &["export", "default", "declare", "abstract", "async"]);
                    // An anonymous class names nothing (`export default class extends Base`).
                    ["class", "interface", "enum", "type", "const", "let", "var"]
                        .iter()
                        .find_map(|k| after(s, k))
                        .and_then(ident)
                        .filter(|n| n != "extends" && n != "implements")
                }
            }
        }
    }
}

/// The names a code file's text declares at the top level (column 0), each once.
pub fn declared_in(lang: Lang, text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in text.lines().filter(|l| !l.starts_with([' ', '\t'])) {
        if let Some(n) = declared_name(lang, l)
            && !out.contains(&n)
        {
            out.push(n);
        }
    }
    out
}

/// Whether `s` is a name a run may ask about: an identifier of 3–100 ASCII characters.
pub fn valid_name(s: &str) -> bool {
    ident(s).is_some_and(|n| n == s)
}

/// Whether `s` is a prefix a run may list by: 1–100 identifier characters.
pub fn valid_prefix(s: &str) -> bool {
    (1..=100).contains(&s.len()) && s.chars().all(ident_char)
}

/// Byte offsets where `name` occurs as a whole identifier in `line`.
fn whole(line: &str, name: &str) -> Vec<usize> {
    line.match_indices(name)
        .map(|(i, _)| i)
        .filter(|&i| {
            let before = line[..i].chars().next_back();
            let after = line[i + name.len()..].chars().next();
            !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
        .collect()
}

/// Whether byte `i` is inside an inline code span, given the byte offsets of every backtick on
/// its line (one pass per line, then a binary search per hit: linear, never quadratic in a long
/// line, #40 Z2-F04): an odd number of backticks before it and at least one after.
fn in_span(ticks: &[usize], i: usize) -> bool {
    let before = ticks.partition_point(|&t| t < i);
    before % 2 == 1 && before < ticks.len()
}

/// The first line of `text` that mentions `name` as a whole identifier, cut
/// to a short line around it; `None` when it does not. In Markdown only code
/// counts: an inline code span on one line, or a fenced block (``` or ~~~).
/// A ranking filter, not a trust boundary.
pub fn mention(text: &str, name: &str, markdown: bool) -> Option<String> {
    let mut fenced = false;
    for line in text.lines() {
        let t = line.trim_start();
        if markdown && (t.starts_with("```") || t.starts_with("~~~")) {
            fenced = !fenced;
            continue;
        }
        let ticks: Vec<usize> = if markdown && !fenced { line.match_indices('`').map(|(i, _)| i).collect() } else { Vec::new() };
        let hit = whole(line, name).into_iter().find(|&i| !markdown || fenced || in_span(&ticks, i));
        if let Some(i) = hit {
            return Some(snippet(line, i, name.len()));
        }
    }
    None
}

/// About [`LINE`] characters of `line` around byte `i`, on a character
/// boundary, without backtick runs or repeated spaces.
fn snippet(line: &str, i: usize, len: usize) -> String {
    let at = line[..i].chars().count();
    let total = line.chars().count();
    let from = at.saturating_sub(LINE / 2);
    let to = (at + line[i..i + len].chars().count() + LINE / 2).min(total);
    let window: String = line.chars().skip(from).take(to - from).collect();
    let mut words: Vec<&str> = window.split_whitespace().collect();
    // A cut end is mid-word: drop that partial word (never the name's).
    if from > 0 && words.len() > 2 && !words[0].contains(&line[i..i + len]) {
        words.remove(0);
    }
    if to < total && words.len() > 2 && !words[words.len() - 1].contains(&line[i..i + len]) {
        words.pop();
    }
    let clean = words.join(" ").replace('`', "");
    format!("{}{clean}{}", if from > 0 { "… " } else { "" }, if to < total { " …" } else { "" })
}

#[cfg(test)]
mod tests;
