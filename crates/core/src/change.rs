//! Change… (#83): the pure parts of changing an automation from one sentence.
//!
//! The default AI tool answers a typed list of changes ([`Answer`]); each change is exact text
//! edits to the automation's own files. Hangar decides what is shown, ticked and written, after
//! the model, so none of it rests on what the model claimed:
//!
//! - **Own files only**: `automation.yaml`, `skills/<id>/SKILL.md`, `guidelines/<id>.md` (which
//!   includes `guidelines/learned.md`), inside the automation's folder ([`file_ok`]).
//! - **Exact edits**: each `old` text must occur exactly once in the file as previewed, and the
//!   edits of different changes must not overlap, so any subset of the changes applies the same
//!   way ([`apply`]).
//! - **Widening is never silent**: what a change adds to the automation's reach is worked out from
//!   the parsed files before and after ([`widening`]): new hosts, programs, folders, secrets,
//!   connector levels, a looser contract, a policy moving towards `auto`. Each needs its own tick
//!   ([`select`]); the whole result is checked again against the ticks ([`verify`]).
//! - **Run text alone never becomes a change**: Hangar numbers the evidence it gives the model
//!   (`d…` the owner's decisions, `f…` failures, `r…` run summaries and event text), and a change
//!   whose cited evidence is run text only, or that adds a reach that comes only from the evidence text,
//!   becomes a suggestion marked as such ([`build`]).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::Digest as _;

use crate::spec::automation::AutomationSpec;

/// The most changes and suggestions one proposal holds.
pub const MAX_CHANGES: usize = 12;
pub const MAX_SUGGESTIONS: usize = 6;
/// The most edits in one change, and the largest `new` text of one edit.
pub const MAX_EDITS: usize = 6;
pub const MAX_EDIT_BYTES: usize = 32 * 1024;
/// The id the model cites for the owner's sentence.
pub const SENTENCE_ID: &str = "S";
/// A copied run of this many characters from run text, that the owner did not write, makes added prose run text.
const PROSE_RUN: usize = 30;
/// The longest tick label shown whole; a change whose label is longer is for the owner to make by hand.
const MAX_TICK: usize = 300;

mod widen;
pub use widen::{by_hand_only, widening};

/// Where a piece of evidence comes from, in the order the model is given it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// What the owner did: drafts edited or rejected, findings dropped, re-runs with a note.
    Decision,
    /// What went wrong: failures and refused commands.
    Failure,
    /// What a run or an event said: outside text.
    RunText,
}

impl Tier {
    /// The prefix of the ids of this tier.
    pub fn prefix(self) -> char {
        match self {
            Tier::Decision => 'd',
            Tier::Failure => 'f',
            Tier::RunText => 'r',
        }
    }
}

/// One piece of evidence given to the model, with the id it may cite.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Evidence {
    pub id: String,
    pub tier: Tier,
    /// What the model is shown.
    pub text: String,
    /// The part of it the owner wrote or Hangar recorded itself (a note, a reason, an edited text, a failure):
    /// what a reach in a change may come from. Run text and an agent's own words in a decision have none.
    #[serde(skip)]
    pub trusted: String,
}

/// One exact edit: `old` replaced by `new` in `file`. An empty `old` creates a file that does not exist yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub file: String,
    #[serde(default)]
    pub old: String,
    #[serde(default)]
    pub new: String,
}

/// What the model answers for one change.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AnswerChange {
    pub id: String,
    pub title: String,
    pub why: String,
    #[serde(default)]
    pub evidence: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub edits: Vec<Edit>,
    /// The model says this is how the owner wants things written everywhere, nothing about this job (#87). Only one
    /// more reason to offer sharing: Hangar judges the text itself.
    #[serde(default)]
    pub general: bool,
}

/// What the model answers for one suggestion.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AnswerSuggestion {
    pub text: String,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

/// What the model answers.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Answer {
    #[serde(default)]
    pub changes: Vec<AnswerChange>,
    #[serde(default)]
    pub suggestions: Vec<AnswerSuggestion>,
}

/// One way a change reaches further than the automation did.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Widen {
    /// `host`, `program`, `path`, `secret`, `connector`, `policy`, `contract`, `autopilot`, `send_after` or `setting`.
    pub kind: &'static str,
    /// What it is about (a connector, an action, a setting's path): in the key, not in the taint check.
    pub ctx: String,
    /// The item it adds (a host, a level, a program): what must be in the owner's own words.
    pub value: String,
    /// In words, for the tick.
    pub words: String,
    /// Settings (dotted paths) the change takes away. Never parsed out of words: set only by Hangar's own comparison,
    /// and each needs the owner to ask for it by name.
    pub removed: Vec<String>,
}

impl Widen {
    pub(crate) fn new(kind: &'static str, ctx: impl Into<String>, value: impl Into<String>, words: impl Into<String>) -> Widen {
        Widen { kind, ctx: ctx.into(), value: value.into(), words: words.into(), removed: Vec::new() }
    }

    pub(crate) fn with_removed(mut self, removed: Vec<String>) -> Widen {
        self.removed = removed;
        self
    }

    /// A stable key: the same widening gets the same key in a change and in the whole result.
    pub fn key(&self) -> String {
        format!("{}:{}:{}:{}:{}", self.kind, self.ctx, self.value, self.words, self.removed.join(","))
    }
}

/// A change as offered: renumbered, cleaned, with what it widens.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Change {
    pub id: String,
    pub title: String,
    pub why: String,
    /// The evidence ids it cites that exist (and `S` for the sentence).
    pub evidence: Vec<String>,
    pub depends_on: Vec<String>,
    pub edits: Vec<Edit>,
    pub widening: Vec<Widen>,
    /// What the model said about it being general (#87).
    pub general: bool,
}

/// A thing noticed, not part of the diff.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Suggestion {
    pub text: String,
    pub why: String,
    pub evidence: Vec<String>,
    /// Backed only by run text: it can only ever be ticked into the sentence, never into the diff.
    pub run_text_only: bool,
    /// Something Change… never writes (a program Hangar runs): the owner edits the file themselves.
    pub by_hand: bool,
    /// What it is that is never written (`an executor`…), for a by-hand suggestion.
    pub by_hand_what: Option<&'static str>,
}

/// What a proposal holds after Hangar's checks.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proposal {
    pub changes: Vec<Change>,
    pub suggestions: Vec<Suggestion>,
    /// Ids of changes moved to suggestions or refused: a change that needs one is left out.
    pub gone: BTreeMap<String, String>,
    /// Changes the model proposed that Hangar did not offer, each with the reason.
    pub notes: Vec<String>,
}

/// The automation's own files as they are, by path inside its folder; `None` is a file that does not exist.
pub type Files = BTreeMap<String, Option<String>>;

/// Whether the model may name `file`: one of the automation's own definition files.
pub fn file_ok(file: &str) -> Result<(), String> {
    let parts: Vec<&str> = file.split('/').collect();
    let id_ok = |s: &str| crate::slug::validate(s).is_ok();
    let ok = match parts.as_slice() {
        ["automation.yaml"] => true,
        ["skills", id, "SKILL.md"] => id_ok(id),
        ["guidelines", name] => name.strip_suffix(".md").is_some_and(id_ok),
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("`{file}` is not one of this automation's own files (automation.yaml, skills/<id>/SKILL.md, guidelines/<id>.md)"))
    }
}

/// Whether text from the model has a hidden or control character (a newline and a tab are fine).
fn hidden(text: &str) -> bool {
    text.chars()
        .any(|c| !matches!(c, '\n' | '\t') && (crate::deffix::bad_char(c) || crate::kindex::hidden_char(c) || crate::compose::hidden(c)))
}

/// What is shown as one edit's place in its file: where `old` is, once.
fn locate(text: &str, old: &str) -> Result<usize, String> {
    if old.is_empty() {
        return Err("it has no text to replace in a file that exists".into());
    }
    let mut at = text.match_indices(old).map(|(i, _)| i);
    match (at.next(), at.next()) {
        (Some(i), None) => Ok(i),
        (None, _) => Err("the text it replaces is not in the file as it is now".into()),
        _ => Err("the text it replaces is in the file more than once".into()),
    }
}

/// `files` with `changes` applied: each edit exactly once, no two edits overlapping, a file made only when it
/// does not exist yet and only once. An error says which edit is the problem; nothing is partly applied.
pub fn apply(files: &Files, changes: &[&Change]) -> Result<Files, String> {
    let mut by_file: BTreeMap<&str, Vec<(usize, usize, &str)>> = BTreeMap::new();
    let mut created: BTreeMap<&str, &str> = BTreeMap::new();
    for c in changes {
        for e in &c.edits {
            file_ok(&e.file)?;
            match files.get(&e.file) {
                Some(Some(text)) => {
                    let at = locate(text, &e.old).map_err(|m| format!("change {} ({}): {m}", c.id, e.file))?;
                    by_file.entry(&e.file).or_default().push((at, at + e.old.len(), &e.new));
                }
                _ => {
                    if !e.old.is_empty() {
                        return Err(format!("change {} ({}): the file does not exist, so there is nothing to replace", c.id, e.file));
                    }
                    if created.insert(&e.file, &e.new).is_some() {
                        return Err(format!("change {}: {} would be created twice", c.id, e.file));
                    }
                }
            }
        }
    }
    let mut out = files.clone();
    for (file, mut spans) in by_file {
        spans.sort();
        if spans.windows(2).any(|w| w[0].1 > w[1].0) {
            return Err(format!("two changes edit the same lines of {file}"));
        }
        let Some(Some(mut text)) = out.get(file).cloned() else { continue };
        for (from, to, new) in spans.into_iter().rev() {
            text.replace_range(from..to, new);
        }
        out.insert(file.to_string(), Some(text));
    }
    for (file, new) in created {
        out.insert(file.to_string(), Some(new.to_string()));
    }
    Ok(out)
}

/// The file's problem, checked the way the loader checks it (links to other definitions are not).
pub fn file_problem(file: &str, text: &str) -> Option<String> {
    use crate::deffix::{FileKind, syntax_problem};
    let kind = if file == "automation.yaml" {
        FileKind::Automation
    } else if file.starts_with("skills/") {
        FileKind::Skill
    } else {
        FileKind::Guideline
    };
    syntax_problem(kind, text).map(|p| format!("{file}: {p}"))
}

fn spec_of(files: &Files) -> Result<AutomationSpec, String> {
    let text = files.get("automation.yaml").cloned().flatten().ok_or("automation.yaml is missing")?;
    crate::yaml::from_str::<AutomationSpec>(&text).map_err(|e| format!("automation.yaml: {e}"))
}

fn ids_of(evidence: &[Evidence], tiers: &[Tier]) -> BTreeSet<String> {
    evidence.iter().filter(|e| tiers.contains(&e.tier)).map(|e| e.id.clone()).collect()
}

/// What the owner wrote in their own words: their sentence, and the text they typed in their decisions (a rejection's
/// reason, a drop's reason, a re-run's note). Nothing else counts.
fn owner_words(sentence: &str, evidence: &[Evidence]) -> (BTreeSet<String>, String) {
    let mut text = sentence.to_string();
    for e in evidence {
        text.push('\n');
        text.push_str(&e.trusted);
    }
    (widen::tokens(&text), text)
}

/// The front matter keys a skill or guideline may carry; any other (`allowed-tools`, `hooks`…) can change what a run may do.
const FRONT_KEYS: &[&str] = &["name", "description", "tags"];

/// A Markdown document's front matter as Hangar reads it, with the same rules the AI tools apply, failing closed:
/// `Ok(None)` when there is none, `Ok(Some(map))` for a string-keyed mapping, and an error for anything a tool might
/// read as front matter and Hangar cannot (a fence with something after `---`, a block after blank lines, a key that is
/// not a string, a block that does not parse).
fn front_matter(text: &str) -> Result<Option<serde_json::Map<String, serde_json::Value>>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first = text.trim_start();
    if !first.starts_with("---") {
        return Ok(None);
    }
    let strict = text.strip_prefix("---").is_some_and(|r| r.starts_with('\n') || r.starts_with("\r\n"));
    if !strict {
        return Err("its first fence is not a plain `---` line at the very start, which the AI tools read differently".into());
    }
    // Where does the block close? The loose reader the AI tools use closes at the earliest `---` after the opening one,
    // mid-line or not, while Hangar's splitter closes at the first line that starts with `---`. They agree only when
    // that first `---` is a line of its own: refuse the rest.
    let body = &text[3..];
    let body = body.strip_prefix("\r\n").or_else(|| body.strip_prefix('\n')).unwrap_or(body);
    let at = body.find("---").ok_or("its front matter never closes")?;
    // Exactly `---` and nothing after it: a strict reader (one that wants the fence alone on its line) and the loose
    // one then close at the same place.
    let own_line = (at == 0 || body.as_bytes()[at - 1] == b'\n') && body[at + 3..].split('\n').next() == Some("");
    if !own_line {
        return Err(
            "a `---` inside it, or a closing fence that is not a line of its own, would end it somewhere else for the AI tools".into()
        );
    }
    let (front, _) = crate::tag_edit::split_front(text)?.ok_or("its front matter cannot be read")?;
    let value: crate::yaml::Value = crate::yaml::from_str(front).map_err(|e| format!("its front matter does not parse: {e}"))?;
    let mapping = match value {
        crate::yaml::Value::Mapping(m) => m,
        crate::yaml::Value::Null => return Ok(Some(Default::default())),
        _ => return Err("its front matter is not a mapping".into()),
    };
    let mut out = serde_json::Map::new();
    for (k, v) in mapping {
        let crate::yaml::Value::String(k) = k else { return Err("its front matter has a key that is not a word".into()) };
        out.insert(k, serde_json::to_value(v).map_err(|e| format!("its front matter holds a value Hangar cannot read: {e}"))?);
    }
    Ok(Some(out))
}

/// The front matter keys of a whole skill or guideline beyond name, description and tags (`allowed-tools`, `hooks`…),
/// each with its value in one line, or why the front matter cannot be read the way the AI tools read it. Fix all safe
/// (#74) judges the whole file a fix would bring live with this, so it reads front matter exactly as Change… does.
pub fn front_extras(text: &str) -> Result<Vec<(String, String)>, String> {
    let Some(map) = front_matter(text)? else { return Ok(vec![]) };
    Ok(map
        .iter()
        .filter(|(k, _)| !FRONT_KEYS.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string).chars().take(60).collect()))
        .collect())
}

/// Why a changed skill or guideline is refused for its front matter: unreadable by Hangar's own rules, or a key
/// beyond [`FRONT_KEYS`] that the change adds or alters.
fn front_matter_extra(old: Option<&str>, new: &str) -> Option<String> {
    let n = match front_matter(new) {
        Ok(Some(n)) => n,
        Ok(None) => return None,
        Err(e) => return Some(format!("front matter: {e}")),
    };
    let o = old.and_then(|t| front_matter(t).ok().flatten()).unwrap_or_default();
    n.iter()
        .find(|(k, v)| !FRONT_KEYS.contains(&k.as_str()) && o.get(*k) != Some(*v))
        .map(|(k, _)| format!("a `{k}` entry in its front matter"))
}

/// A changed file Change… refuses to write: a skill or guideline whose front matter has a key beyond [`FRONT_KEYS`].
fn file_refusal(files: &Files, new: &Files) -> Option<String> {
    new.iter().filter(|(f, t)| f.as_str() != "automation.yaml" && files.get(*f) != Some(*t)).find_map(|(f, t)| {
        let key = front_matter_extra(files.get(f).and_then(|o| o.as_deref()), t.as_deref()?)?;
        Some(format!("{f} would have {key}, which Change… never writes"))
    })
}

/// The text a change adds, across its edits, for the prose check.
fn added_text(c: &Change) -> String {
    c.edits.iter().map(|e| e.new.as_str()).collect::<Vec<_>>().join("\n")
}

/// The model's answer, checked and sorted into changes, suggestions and what was not offered.
/// `files` are the automation's own files as they are now; `evidence` is what the model was given; `sentence` is the
/// owner's own sentence (never a suggestion they ticked: that came from the runs).
pub fn build(answer: &Answer, files: &Files, evidence: &[Evidence], sentence: &str) -> Result<Proposal, String> {
    let base = spec_of(files).map_err(|e| format!("the automation does not load as it is: {e}"))?;
    let base_problems = base.validate();
    let mut seen = BTreeSet::new();
    if let Some(d) = answer.changes.iter().map(|c| c.id.as_str()).find(|id| !seen.insert(*id)) {
        return Err(format!("the tool used the change id `{d}` twice"));
    }
    let known: BTreeSet<String> = evidence.iter().map(|e| e.id.clone()).chain([SENTENCE_ID.to_string()]).collect();
    let backing = ids_of(evidence, &[Tier::Decision, Tier::Failure]);
    let (owner_tokens, owner_text) = owner_words(sentence, evidence);
    let from_runs: String = evidence.iter().map(|e| e.text.as_str()).collect::<Vec<_>>().join("\n");
    // The model's ids, renumbered in the order it gave them: "1", "2", …
    let renumber: BTreeMap<&str, String> =
        answer.changes.iter().take(MAX_CHANGES).enumerate().map(|(i, c)| (c.id.as_str(), (i + 1).to_string())).collect();
    let mut p = Proposal { changes: vec![], suggestions: vec![], gone: BTreeMap::new(), notes: vec![] };
    for (i, c) in answer.changes.iter().take(MAX_CHANGES).enumerate() {
        let id = (i + 1).to_string();
        let title = crate::compose::clean(&c.title, 120, false);
        let name = if title.is_empty() { format!("change {id}") } else { title.clone() };
        let refuse = |p: &mut Proposal, why: String| {
            p.notes.push(format!("“{name}” was not offered: {why}"));
            p.gone.insert(id.clone(), "Hangar did not offer it".into());
        };
        if c.edits.is_empty() || c.edits.len() > MAX_EDITS {
            refuse(&mut p, format!("it must hold between 1 and {MAX_EDITS} edits"));
            continue;
        }
        if let Some(e) = c.edits.iter().find(|e| e.new.len() > MAX_EDIT_BYTES || hidden(&e.new) || hidden(&e.old)) {
            refuse(&mut p, format!("an edit to {} is too large or holds a hidden character", e.file));
            continue;
        }
        // What the owner reads in the diff is all of what is written: no run of blank space moves text out of view.
        if let Some(e) = c.edits.iter().find(|e| crate::deffix::padded(&e.new, &e.old)) {
            refuse(&mut p, format!("an edit to {} holds a long run of blank space or blank lines", e.file));
            continue;
        }
        let Some(depends_on) =
            c.depends_on.iter().map(|d| renumber.get(d.as_str()).filter(|n| **n != id).cloned()).collect::<Option<Vec<_>>>()
        else {
            refuse(&mut p, "it depends on a change that does not exist".into());
            continue;
        };
        let evidence_ids: Vec<String> =
            c.evidence.iter().filter(|e| known.contains(*e)).cloned().collect::<BTreeSet<_>>().into_iter().collect();
        let mut change = Change {
            id: id.clone(),
            title: name.clone(),
            why: crate::compose::clean(&c.why, 300, false),
            evidence: evidence_ids,
            depends_on,
            edits: c.edits.clone(),
            widening: vec![],
            general: c.general,
        };
        // Alone on the files as they are: it must apply, and what it writes must load.
        let alone = match apply(files, &[&change]) {
            Ok(a) => a,
            Err(e) => {
                refuse(&mut p, e);
                continue;
            }
        };
        if alone == *files {
            refuse(&mut p, "it changes nothing".into());
            continue;
        }
        if let Some(bad) = alone
            .iter()
            .filter(|(f, t)| files.get(*f) != Some(*t))
            .filter_map(|(f, t)| t.as_deref().and_then(|t| file_problem(f, t)))
            .next()
        {
            refuse(&mut p, format!("it would not load: {bad}"));
            continue;
        }
        if let Some(why) = file_refusal(files, &alone) {
            refuse(&mut p, why);
            continue;
        }
        let new = match spec_of(&alone) {
            Ok(n) => n,
            Err(e) => {
                refuse(&mut p, e);
                continue;
            }
        };
        // The definition must hold up as the files are read at a run: a problem it adds (an empty `allow: []`, say) is
        // refused here, before any try runs it and before anything is written.
        if let Some(bad) = new.validate().into_iter().find(|m| !base_problems.contains(m)) {
            refuse(&mut p, format!("it would leave a problem in the definition: {bad}"));
            continue;
        }
        // A program Hangar runs outside the sandbox is never written here: it is a suggestion, to do by hand.
        if let Some(what) = widen::by_hand_only(&base, &new) {
            p.gone.insert(id.clone(), format!("it writes {what}"));
            if p.suggestions.len() < MAX_SUGGESTIONS {
                p.suggestions.push(Suggestion {
                    text: change.title,
                    why: change.why,
                    evidence: change.evidence,
                    run_text_only: false,
                    by_hand: true,
                    by_hand_what: Some(what),
                });
            }
            continue;
        }
        change.widening = widening(&base, &new);
        // Every tick is shown whole, never cut: a changed value too long to show is for the owner to change by hand.
        if change.widening.iter().any(|w| w.words.chars().count() > MAX_TICK) {
            refuse(&mut p, "a changed value is too long to show; change it by hand".into());
            continue;
        }
        // What a change adds must be in the owner's own words; so must prose it copies from the runs. The model's
        // citations are a hint, never a gate.
        let tainted = change.widening.iter().any(|w| !widen::widen_covered(w, &owner_tokens, &owner_text))
            || widen::copies_run(&added_text(&change), &from_runs, &owner_text, PROSE_RUN);
        let cited_backing = change.evidence.iter().any(|e| backing.contains(e));
        let cited_sentence = change.evidence.iter().any(|e| e == SENTENCE_ID);
        let why_not = if tainted {
            Some(true)
        } else if !(cited_backing || cited_sentence) {
            Some(change.evidence.iter().any(|e| e != SENTENCE_ID))
        } else {
            None
        };
        match why_not {
            None => p.changes.push(change),
            Some(run_text) => {
                p.gone.insert(
                    id.clone(),
                    if run_text { "it rests on run text only".into() } else { "no reason tied to your sentence or your runs".into() },
                );
                if p.suggestions.len() < MAX_SUGGESTIONS {
                    p.suggestions.push(Suggestion {
                        text: change.title,
                        why: change.why,
                        evidence: change.evidence,
                        run_text_only: run_text,
                        by_hand: false,
                        by_hand_what: None,
                    });
                }
            }
        }
    }
    for s in &answer.suggestions {
        if p.suggestions.len() >= MAX_SUGGESTIONS {
            break;
        }
        let text = crate::compose::clean(&s.text, 240, false);
        if text.is_empty() {
            continue;
        }
        let cited: Vec<String> = s.evidence.iter().filter(|e| known.contains(*e)).cloned().collect();
        let run_text_only = !cited.is_empty() && cited.iter().all(|e| !backing.contains(e) && e != SENTENCE_ID);
        p.suggestions.push(Suggestion {
            text,
            why: crate::compose::clean(&s.why, 240, false),
            evidence: cited,
            run_text_only,
            by_hand: false,
            by_hand_what: None,
        });
    }
    // A change that needs one that was not offered is left out with it, however the owner ticks.
    let present: BTreeSet<String> = p.changes.iter().map(|c| c.id.clone()).collect();
    for c in &p.changes {
        if let Some(missing) = c.depends_on.iter().find(|d| !present.contains(*d)) {
            p.gone.entry(c.id.clone()).or_insert_with(|| format!("it needs change {missing}, which is not offered"));
        }
    }
    Ok(p)
}

/// Why a change is left out of what is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum Left {
    /// A widening change that was not ticked.
    NotTicked,
    /// It needs change `id`, which is left out.
    Needs { id: String },
}

/// The changes that will be written for the owner's ticks, and the ones left out with their reasons.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Selection {
    pub included: Vec<String>,
    pub left_out: Vec<(String, Left)>,
}

/// Which changes are written when the owner ticked `ticked` (change ids): a widening change only when
/// ticked, and a change only when everything it depends on is too.
pub fn select(p: &Proposal, ticked: &BTreeSet<String>) -> Selection {
    let mut left: BTreeMap<String, Left> =
        p.changes.iter().filter(|c| !c.widening.is_empty() && !ticked.contains(&c.id)).map(|c| (c.id.clone(), Left::NotTicked)).collect();
    loop {
        let before = left.len();
        for c in &p.changes {
            if left.contains_key(&c.id) {
                continue;
            }
            if let Some(d) = c.depends_on.iter().find(|d| left.contains_key(*d) || !p.changes.iter().any(|x| &x.id == *d)) {
                left.insert(c.id.clone(), Left::Needs { id: d.clone() });
            }
        }
        if left.len() == before {
            break;
        }
    }
    Selection {
        included: p.changes.iter().filter(|c| !left.contains_key(&c.id)).map(|c| c.id.clone()).collect(),
        left_out: p.changes.iter().filter_map(|c| left.get(&c.id).map(|l| (c.id.clone(), l.clone()))).collect(),
    }
}

/// The files with the selected changes applied, after the last checks: they apply together, every file
/// loads, and nothing is widened that no included change was offered as widening (so a tick covers what it
/// says and nothing else). Returns the new files.
pub fn verify(p: &Proposal, files: &Files, sel: &Selection) -> Result<Files, Refusal> {
    let chosen: Vec<&Change> = p.changes.iter().filter(|c| sel.included.contains(&c.id)).collect();
    if chosen.is_empty() {
        return Err("no change is left to apply".to_string().into());
    }
    let new = apply(files, &chosen)?;
    if let Some(bad) =
        new.iter().filter(|(f, t)| files.get(*f) != Some(*t)).filter_map(|(f, t)| t.as_deref().and_then(|t| file_problem(f, t))).next()
    {
        return Err(Refusal { load: true, message: format!("it would not load: {bad}") });
    }
    if let Some(why) = file_refusal(files, &new) {
        return Err(why.into());
    }
    let (old_spec, new_spec) = (spec_of(files)?, spec_of(&new)?);
    if let Some(what) = widen::by_hand_only(&old_spec, &new_spec) {
        return Err(format!("it would write {what}, which Change… never writes").into());
    }
    let offered: BTreeSet<String> = chosen.iter().flat_map(|c| c.widening.iter().map(Widen::key)).collect();
    if let Some(w) = widening(&old_spec, &new_spec).into_iter().find(|w| !offered.contains(&w.key())) {
        return Err(format!("together the changes would also {}, which no ticked change offered", w.words).into());
    }
    Ok(new)
}

/// Why the selected changes cannot be written: the result would not load (`load`), or something else the checks refuse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub load: bool,
    pub message: String,
}

impl From<String> for Refusal {
    fn from(message: String) -> Refusal {
        Refusal { load: false, message }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl Refusal {
    pub fn contains(&self, what: &str) -> bool {
        self.message.contains(what)
    }
}

/// The hash of the files a proposal was made on: what a preview checks again, inside the edit lock.
pub fn files_hash(files: &Files) -> String {
    let mut h = sha2::Sha256::new();
    for (f, t) in files {
        h.update(f.as_bytes());
        h.update([0]);
        match t {
            Some(t) => {
                h.update(b"1");
                h.update(t.as_bytes());
            }
            None => h.update(b"0"),
        }
        h.update([0]);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The lines that differ between two texts of one file, as diff lines (`@` the file, `-` removed, `+` added, context
/// kept to two lines each side): what View the diff shows for a change that was written.
pub fn file_diff(file: &str, before: Option<&str>, after: &str) -> Vec<[String; 2]> {
    let (o, n): (Vec<&str>, Vec<&str>) = (before.unwrap_or_default().lines().collect(), after.lines().collect());
    let pre = o.iter().zip(&n).take_while(|(a, b)| a == b).count();
    let suf = o[pre..].iter().rev().zip(n[pre..].iter().rev()).take_while(|(a, b)| a == b).count();
    let mut out = vec![["@".to_string(), file.to_string()]];
    out.extend(o[pre.saturating_sub(2)..pre].iter().map(|l| [String::new(), (*l).to_string()]));
    out.extend(o[pre..o.len() - suf].iter().map(|l| ["-".to_string(), (*l).to_string()]));
    out.extend(n[pre..n.len() - suf].iter().map(|l| ["+".to_string(), (*l).to_string()]));
    out.extend(o[o.len() - suf..].iter().take(2).map(|l| [String::new(), (*l).to_string()]));
    out
}

/// A change's edits as diff lines: `[op, text]`, `@` a file, `-` removed, `+` added, `` context.
pub fn diff(files: &Files, c: &Change) -> Vec<[String; 2]> {
    let mut out = Vec::new();
    for e in &c.edits {
        out.push(["@".to_string(), e.file.clone()]);
        let text = files.get(&e.file).cloned().flatten().unwrap_or_default();
        let at = text.find(&e.old).unwrap_or(0);
        let before: Vec<&str> = text[..at].lines().collect();
        let after: Vec<&str> =
            text[at + e.old.len()..].lines().skip(usize::from(!text[..at + e.old.len()].ends_with('\n') && !e.old.is_empty())).collect();
        out.extend(before.iter().rev().take(2).rev().map(|l| [String::new(), (*l).to_string()]));
        let (o, n): (Vec<&str>, Vec<&str>) = (e.old.lines().collect(), e.new.lines().collect());
        let pre = o.iter().zip(&n).take_while(|(a, b)| a == b).count();
        let suf = o[pre..].iter().rev().zip(n[pre..].iter().rev()).take_while(|(a, b)| a == b).count();
        out.extend(o[..pre].iter().map(|l| [String::new(), (*l).to_string()]));
        out.extend(o[pre..o.len() - suf].iter().map(|l| ["-".to_string(), (*l).to_string()]));
        out.extend(n[pre..n.len() - suf].iter().map(|l| ["+".to_string(), (*l).to_string()]));
        out.extend(o[o.len() - suf..].iter().map(|l| [String::new(), (*l).to_string()]));
        out.extend(after.iter().take(2).map(|l| [String::new(), (*l).to_string()]));
    }
    out
}

#[cfg(test)]
mod tests;
