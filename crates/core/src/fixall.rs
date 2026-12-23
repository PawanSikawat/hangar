//! Fix all safe (#74): the pure rules for which fixes may be applied together, on one confirm.
//!
//! A fix is safe when all three hold, each checked by Hangar from the files themselves, never from what anything said
//! about its own change:
//!
//! 1. **No AI tool is asked.** Only Hangar's own deterministic fixes and suggestions are considered.
//! 2. **It can never widen.** A definition fix that does not load before it cannot be compared with a before, so it must
//!    change wording lines only (`deffix::plain_change`, the rule Fix… marks an "access" change by); a connector level is
//!    compared on the parsed files before and after with the allow-list Change… (#83) uses (`change::widening`), and
//!    must also be a plain lowering Hangar runs nothing outside the sandbox for (`change::by_hand_only`).
//! 3. **The file then loads.**
//!
//! Anything a rule does not know to be harmless is left out, with a reason.

use crate::change::{by_hand_only, widening};
use crate::deffix::{self, FileKind};
use crate::spec::AutomationSpec;
use crate::yaml;

/// Why a fix is not part of Fix all safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Left {
    /// Hangar has no fix of its own: only an AI tool, on the owner's click, could suggest one.
    NeedsTool,
    /// It would widen what an automation may do.
    Widens,
    /// A remote pack: its Reindex stays the owner's own click.
    Remote,
    /// The automation is held after a possible prompt injection: nothing is changed on it.
    Held,
    /// It narrows, but has its own click and list (Tighten…).
    OwnClick,
    /// An automation whose file does not load has not been running: fixing it makes it run again, which is not a
    /// narrowing, so it is Fix…'s own click.
    WouldRun,
}

impl Left {
    /// The tag the page shows.
    pub fn tag(self) -> &'static str {
        match self {
            Left::NeedsTool => "Needs an AI tool",
            Left::Widens => "Widens",
            Left::Remote => "Remote pack",
            Left::Held => "Held",
            Left::OwnClick => "Its own click",
            Left::WouldRun => "Would start running",
        }
    }
}

/// The hash of a file's text, as Undo and the journal compare it.
pub fn text_hash(text: &str) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// What a fix changed, as one window of lines: the lines `removed` at `start` (0-based) became `added`. This is all Undo
/// keeps of a file (with the hash before and after), so the journal is as large as the change and never the file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Patch {
    pub start: usize,
    pub removed: Vec<String>,
    pub added: Vec<String>,
}

/// The window of lines in which `old` and `new` differ.
pub fn make_patch(old: &str, new: &str) -> Patch {
    let (a, b) = (deffix::lines(old), deffix::lines(new));
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    Patch {
        start: pre,
        removed: a[pre..a.len() - suf].iter().map(|l| (*l).to_string()).collect(),
        added: b[pre..b.len() - suf].iter().map(|l| (*l).to_string()).collect(),
    }
}

/// The text before a fix, rebuilt from the text it left: only when `current` hashes to `after_hash`, only when the
/// window still holds what the fix added, and only when the result hashes to `before_hash`: exact, or refused.
pub fn restore(current: &str, patch: &Patch, before_hash: &str, after_hash: &str) -> Result<String, String> {
    if text_hash(current) != after_hash {
        return Err("the file is not as the fix left it".into());
    }
    let lines = deffix::lines(current);
    let end = patch.start + patch.added.len();
    if end > lines.len() || lines[patch.start..end].iter().zip(&patch.added).any(|(a, b)| *a != b.as_str()) {
        return Err("the fixed lines are not where the fix put them".into());
    }
    let mut out: Vec<&str> = lines[..patch.start].to_vec();
    out.extend(patch.removed.iter().map(String::as_str));
    out.extend_from_slice(&lines[end..]);
    let nl = if current.contains("\r\n") { "\r\n" } else { "\n" };
    let mut text = out.join(nl);
    if current.ends_with('\n') {
        text.push_str(nl);
    }
    if text_hash(&text) != before_hash {
        return Err("the text before the fix cannot be rebuilt exactly".into());
    }
    Ok(text)
}

/// A fix that is not safe: which kind of "left out" it is, and why in words.
pub type Unsafe = (Left, String);

fn own(why: impl Into<String>) -> Unsafe {
    (Left::OwnClick, why.into())
}

/// Whether Hangar's own fix `old` → `new` of a definition file that did not load may be batched, or why not. The file
/// may not load before, so there are no grants to compare: the fix must touch wording lines only, on both sides, keep
/// the number of lines, add no hidden character, and the result must load.
pub fn definition_safe(kind: FileKind, old: &str, new: &str) -> Result<(), Unsafe> {
    if !matches!(kind, FileKind::Automation | FileKind::Knowledge | FileKind::Skill | FileKind::Guideline) {
        return Err(own("only an automation, a knowledge pack, a skill or a guideline can be fixed in a batch"));
    }
    if deffix::mixed_endings(old) || deffix::mixed_endings(new) {
        return Err(own("the file mixes line endings"));
    }
    if let Some(left) = deffix::syntax_problem(kind, new) {
        return Err(own(format!("it would still not load: {left}")));
    }
    let (a, b) = (deffix::lines(old), deffix::lines(new));
    if a.len() != b.len() {
        return Err(own("it would add or remove a line"));
    }
    let changed: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).map(|i| i + 1).collect();
    if changed.is_empty() {
        return Err(own("it changes nothing"));
    }
    if changed.iter().any(|&l| b[l - 1].chars().any(deffix::bad_char)) {
        return Err(own("it would add a hidden character"));
    }
    if !deffix::plain_change(kind, old, new, &changed, &changed) {
        return Err((
            Left::Widens,
            "it changes more than names, descriptions, tags and step text, so it could change what the automation may do".into(),
        ));
    }
    Ok(())
}

/// Whether lowering a connector level in `automation.yaml` (`old` → `new`) may be batched, or why not: both files must
/// load, `new` may reach nothing `old` did not (the Change… allow-list), no program Hangar runs outside the sandbox may
/// be added, and the files must differ.
pub fn level_safe(old: &str, new: &str) -> Result<(), Unsafe> {
    if old == new {
        return Err(own("it changes nothing"));
    }
    let load = |text: &str, which: &str| -> Result<AutomationSpec, Unsafe> {
        let spec = yaml::from_str::<AutomationSpec>(text).map_err(|e| own(format!("the file {which} does not parse: {e}")))?;
        match spec.validate().into_iter().next() {
            Some(p) => Err(own(format!("the file {which} does not load: {p}"))),
            None => Ok(spec),
        }
    };
    let (o, n) = (load(old, "before")?, load(new, "after")?);
    if let Some(what) = by_hand_only(&o, &n) {
        return Err((Left::Widens, format!("it adds {what}")));
    }
    if let Some(w) = widening(&o, &n).into_iter().next() {
        return Err((Left::Widens, format!("it would widen: {}", w.words)));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
