//! The pure side of fixing a definition that does not load (#14 slice 16):
//! which kind a file is, whether a text of it loads, a problem's stable key,
//! the window of lines a model may see and change, and whether a change is
//! plain wording or can change what an automation does or may do.
//!
//! The deterministic fixes themselves are in [`crate::yaml_fix`].

use crate::layout;
use crate::registry::Problem;
use crate::spec::action::ActionsFile;
use crate::spec::connector::ConnectorsFile;
use crate::spec::doc::Scope;
use crate::spec::{AutomationSpec, Doc, DocKind, KnowledgeSpec, Settings};
use crate::yaml;

/// The kinds of definition file, from a path relative to the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Settings,
    Connectors,
    Actions,
    Profile,
    Automation,
    Knowledge,
    Skill,
    Guideline,
}

impl FileKind {
    /// The kind of `rel` (a path relative to the home, `/`-separated), or
    /// `None` for anything that is not a definition file.
    pub fn of(rel: &str) -> Option<FileKind> {
        let parts: Vec<&str> = rel.split('/').collect();
        let md = |p: &str| p.len() > 3 && p.ends_with(".md");
        match parts.as_slice() {
            [layout::SETTINGS_FILE] => Some(FileKind::Settings),
            [layout::CONNECTORS_FILE] => Some(FileKind::Connectors),
            [layout::ACTIONS_FILE] => Some(FileKind::Actions),
            [crate::profile::PROFILE_FILE] => Some(FileKind::Profile),
            [layout::AUTOMATIONS_DIR, _, layout::AUTOMATION_FILE] => Some(FileKind::Automation),
            [layout::KNOWLEDGE_DIR, _, layout::KNOWLEDGE_FILE] => Some(FileKind::Knowledge),
            [layout::SKILLS_DIR, _, layout::SKILL_FILE] | [layout::AUTOMATIONS_DIR, _, layout::SKILLS_DIR, _, layout::SKILL_FILE] => {
                Some(FileKind::Skill)
            }
            [layout::GUIDELINES_DIR, g] | [layout::AUTOMATIONS_DIR, _, layout::GUIDELINES_DIR, g] if md(g) => Some(FileKind::Guideline),
            _ => None,
        }
    }

    /// The heading of this kind's section in the definitions reference.
    pub fn heading(self) -> &'static str {
        match self {
            FileKind::Settings => "hangar.yaml",
            FileKind::Connectors => "connectors.yaml",
            FileKind::Actions => "actions.yaml",
            FileKind::Profile => "profile.yaml",
            FileKind::Automation => "automation.yaml",
            FileKind::Knowledge => "knowledge.yaml",
            FileKind::Skill | FileKind::Guideline => "Skills and guidelines",
        }
    }

    /// Whether a model may be shown lines of this file. Never the profile
    /// (personal values) or `hangar.yaml` (when it does not load, the home
    /// falls back to defaults with no budget caps).
    pub fn may_ask(self) -> bool {
        !matches!(self, FileKind::Profile | FileKind::Settings)
    }
}

/// The first problem `text` would have as the file `rel`, checked the way the
/// loader checks it (its real type and its `validate()`), without other files:
/// links to skills or packs are not checked. `None` when it loads.
pub fn syntax_problem(kind: FileKind, text: &str) -> Option<String> {
    fn first(v: Vec<String>) -> Option<String> {
        v.into_iter().next()
    }
    let hint = |e: yaml::Error| crate::registry::yaml_hint(&e.to_string(), text);
    match kind {
        FileKind::Settings => match yaml::from_str::<Option<Settings>>(text) {
            Ok(s) => first(s.unwrap_or_default().validate()),
            Err(e) => Some(hint(e)),
        },
        FileKind::Connectors => match yaml::from_str::<Option<ConnectorsFile>>(text) {
            Ok(m) => m
                .into_iter()
                .flatten()
                .find_map(|(id, c)| crate::slug::validate(&id).err().or_else(|| first(c.validate())).map(|e| format!("{id}: {e}"))),
            Err(e) => Some(hint(e)),
        },
        FileKind::Actions => match yaml::from_str::<Option<ActionsFile>>(text) {
            Ok(m) => m
                .into_iter()
                .flatten()
                .find_map(|(id, a)| crate::slug::validate(&id).err().or_else(|| first(a.validate())).map(|e| format!("{id}: {e}"))),
            Err(e) => Some(hint(e)),
        },
        FileKind::Profile => first(crate::profile::Profile::parse(text).1),
        FileKind::Automation => match yaml::from_str::<AutomationSpec>(text) {
            Ok(s) => first(s.validate()),
            Err(e) => Some(hint(e)),
        },
        FileKind::Knowledge => match yaml::from_str::<KnowledgeSpec>(text) {
            Ok(s) => first(s.validate()),
            Err(e) => Some(hint(e)),
        },
        FileKind::Skill | FileKind::Guideline => {
            let dk = if kind == FileKind::Skill { DocKind::Skill } else { DocKind::Guideline };
            Doc::parse("x", dk, Scope::Global, std::path::PathBuf::new(), text).err()
        }
    }
}

/// A problem's key: the file, kind and id, and the message without its
/// numbers, so the same mistake keeps its key when lines move above it.
pub fn problem_key(p: &Problem) -> String {
    let msg: String = p.message.chars().filter(|c| !c.is_ascii_digit()).collect();
    format!("{}|{}|{}|{}", p.file, p.kind.unwrap_or_default(), p.id.as_deref().unwrap_or_default(), msg)
}

/// At most this many lines go to a model.
pub const MAX_WINDOW: usize = 20;

/// The 1-based, inclusive range of lines a model may see and replace: every
/// line the message names, ±3, merged; `None` when the message names no line
/// or the range would be longer than [`MAX_WINDOW`].
pub fn window(message: &str, line_count: usize) -> Option<(usize, usize)> {
    let named = crate::yaml_fix::lines_named(message);
    let lo = named.iter().min()?.saturating_sub(3).max(1);
    let hi = (named.iter().max()? + 3).min(line_count.max(1));
    (lo <= hi && hi - lo < MAX_WINDOW).then_some((lo, hi))
}

/// Whether `text` has line endings a fix cannot keep (#24): CRLF and bare LF
/// both, or a carriage return that ends no line. A fix would have to pick
/// one form for every line, so none is offered.
pub fn mixed_endings(text: &str) -> bool {
    crate::endings::split(text).is_err()
}

/// The file's lines, without line endings.
pub fn lines(text: &str) -> Vec<&str> {
    let mut v: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    if text.ends_with('\n') {
        v.pop();
    }
    v
}

/// `text` with lines `lo..=hi` (1-based) replaced by `with`, keeping the
/// file's line ending and its final newline.
pub fn splice(text: &str, lo: usize, hi: usize, with: &[String]) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let old = lines(text);
    let mut out: Vec<&str> = old[..lo.saturating_sub(1).min(old.len())].to_vec();
    out.extend(with.iter().map(String::as_str));
    out.extend_from_slice(&old[hi.min(old.len())..]);
    let mut s = out.join(nl);
    if text.ends_with('\n') {
        s.push_str(nl);
    }
    s
}

/// A character a fix may never add: control characters (tabs included), and
/// the invisible ones (line and paragraph separators, BOM, zero-width, bidi).
pub fn bad_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{0085}' | '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The longest run of spaces, tabs or other blank characters inside a line of added text, and the deepest indent.
const MAX_GAP: usize = 8;
const MAX_INDENT: usize = 40;
/// The most blank lines in a row added text may hold.
const MAX_BLANKS: usize = 3;

/// The most consecutive blank (or blank-looking) lines in `text`.
fn blank_run(text: &str) -> usize {
    let (mut best, mut run) = (0, 0);
    for l in text.lines() {
        run = if l.trim().is_empty() { run + 1 } else { 0 };
        best = best.max(run);
    }
    best
}

/// Whether text a model wrote is padded with blank space (a long run inside a line, an indent far deeper than any
/// definition needs, a block of blank lines), so that what follows would sit past the edge of the diff the owner
/// reviews. What `old` already holds is not the model's padding: a line or a run it keeps is fine.
pub fn padded(new: &str, old: &str) -> bool {
    let known: std::collections::BTreeSet<&str> = old.lines().collect();
    let line = |l: &str| {
        let body = l.trim_start();
        if body.is_empty() {
            return false;
        }
        let (mut run, mut longest) = (0, 0);
        for c in body.chars() {
            run = if c.is_whitespace() { run + 1 } else { 0 };
            longest = longest.max(run);
        }
        l.chars().count() - body.chars().count() > MAX_INDENT || longest > MAX_GAP
    };
    new.lines().any(|l| !known.contains(l) && line(l)) || (blank_run(new) > MAX_BLANKS && blank_run(new) > blank_run(old))
}

/// `indent [- ]…key:` → the column of the key and the key.
fn key_of(l: &str) -> Option<(usize, String)> {
    let mut at = l.len() - l.trim_start_matches(' ').len();
    while l[at..].starts_with("- ") {
        at += 2;
    }
    let rest = &l[at..];
    let end = rest.find(':')?;
    let key = &rest[..end];
    let ok = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    let after = &rest[end + 1..];
    (ok && (after.is_empty() || after.starts_with(' '))).then(|| (at, key.to_string()))
}

/// The chain of keys line `idx` (0-based) sits under, outermost first, read
/// from indentation: a key line names its own key; any other line (a block
/// value, a list entry, a flow continuation, a blank line) belongs to the
/// nearest key above it that is less indented.
pub fn path_at(lines: &[&str], idx: usize) -> Vec<String> {
    let mut path = Vec::new();
    let Some(line) = lines.get(idx) else { return path };
    let mut limit = match key_of(line) {
        Some((at, key)) => {
            path.push(key);
            at
        }
        None if line.trim().is_empty() => usize::MAX,
        None => line.len() - line.trim_start_matches(' ').len(),
    };
    for l in lines[..idx].iter().rev() {
        if limit == 0 {
            break;
        }
        if let Some((at, key)) = key_of(l).filter(|(at, _)| *at < limit) {
            path.push(key);
            limit = at;
        }
    }
    path.reverse();
    path
}

/// Whether line `idx` of a file of `kind` holds only wording: a name, a
/// description, tags, or a step's title or instructions; for a skill or a
/// guideline, its body or those front-matter fields. Everything else can
/// change what an automation does or may do.
pub fn plain_line(kind: FileKind, lines: &[&str], idx: usize) -> bool {
    let wording = |p: &[String]| {
        let p: Vec<&str> = p.iter().map(String::as_str).collect();
        match kind {
            // A step's wording, also as a broken indent reads it (a step's
            // `instructions` under its `title`).
            FileKind::Automation => {
                matches!(p.as_slice(), ["name"] | ["description"] | ["tags"])
                    || (p.len() >= 2 && p[0] == "steps" && p[1..].iter().all(|k| matches!(*k, "title" | "instructions")))
            }
            FileKind::Knowledge | FileKind::Skill | FileKind::Guideline => matches!(p.as_slice(), ["name"] | ["description"] | ["tags"]),
            _ => false,
        }
    };
    if !matches!(kind, FileKind::Skill | FileKind::Guideline) {
        return wording(&path_at(lines, idx));
    }
    if lines.first().is_none_or(|l| l.trim_end() != "---") {
        return true;
    }
    match lines[1..].iter().position(|l| l.trim_end() == "---").map(|p| p + 1) {
        // The front matter's own fences are structure; past them is the body.
        Some(end) if idx > end => true,
        Some(end) if idx > 0 && idx < end => wording(&path_at(&lines[1..end], idx - 1)),
        _ => false,
    }
}

/// Whether replacing `old_lines` (1-based `lo..=hi` of `old`) with what is at
/// `lo..lo+new_len` in `new` keeps to plain wording on both sides.
pub fn plain_change(kind: FileKind, old: &str, new: &str, changed_old: &[usize], changed_new: &[usize]) -> bool {
    let (a, b) = (lines(old), lines(new));
    changed_old.iter().all(|&l| l >= 1 && plain_line(kind, &a, l - 1)) && changed_new.iter().all(|&l| l >= 1 && plain_line(kind, &b, l - 1))
}

#[cfg(test)]
mod tests;
