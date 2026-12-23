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

use crate::enums::{AccessLevel, PathAccess, Policy};
use crate::spec::automation::{AutomationSpec, NetworkSpec, ToolSpec};

/// The most changes and suggestions one proposal holds.
pub const MAX_CHANGES: usize = 12;
pub const MAX_SUGGESTIONS: usize = 6;
/// The most edits in one change, and the largest `new` text of one edit.
pub const MAX_EDITS: usize = 6;
pub const MAX_EDIT_BYTES: usize = 32 * 1024;
/// The id the model cites for the owner's sentence.
pub const SENTENCE_ID: &str = "S";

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
    /// `host`, `program`, `path`, `secret`, `connector`, `policy`, `contract`, `autopilot` or `send_after`.
    pub kind: &'static str,
    /// What it concerns (a host, a program, an action…), for the taint check and the key.
    pub value: String,
    /// In words, for the tick.
    pub words: String,
}

impl Widen {
    fn new(kind: &'static str, value: impl Into<String>, words: impl Into<String>) -> Widen {
        Widen { kind, value: value.into(), words: words.into() }
    }

    /// A stable key: the same widening gets the same key in a change and in the whole result.
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.kind, self.value, self.words)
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
}

/// A thing noticed, not part of the diff.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Suggestion {
    pub text: String,
    pub why: String,
    pub evidence: Vec<String>,
    /// Backed only by run text: it can only ever be ticked into the sentence, never into the diff.
    pub run_text_only: bool,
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
    text.chars().any(|c| !matches!(c, '\n' | '\t') && (crate::deffix::bad_char(c) || crate::kindex::hidden_char(c)))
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

fn level(l: AccessLevel) -> u8 {
    match l {
        AccessLevel::Read => 0,
        AccessLevel::Draft => 1,
        AccessLevel::Write => 2,
        AccessLevel::Destructive => 3,
    }
}

fn tool_covered(old: &[ToolSpec], new: &ToolSpec) -> bool {
    let Some(o) = old.iter().find(|o| o.name() == new.name()) else { return false };
    match (o, new) {
        _ if o == new => true,
        (ToolSpec::Name(_), ToolSpec::Limited(_)) => true,
        (ToolSpec::Limited(a), ToolSpec::Limited(b)) => {
            b.allow.iter().all(|p| a.allow.iter().any(|q| p == q || p.starts_with(&format!("{q} "))))
        }
        _ => false,
    }
}

fn contract_looser(what: &str, old: &crate::contract::ContractSpec, new: &crate::contract::ContractSpec, out: &mut Vec<Widen>) {
    let more = |old: &[String], new: &[String]| new.iter().any(|x| !old.contains(x)) || (!old.is_empty() && new.is_empty());
    let fewer = |old: &[String], new: &[String]| old.iter().any(|x| !new.contains(x));
    let links = match (&old.links, &new.links) {
        (Some(o), Some(n)) => more(o, n),
        (Some(_), None) => true,
        _ => false,
    };
    let chars = match (old.max_chars, new.max_chars) {
        (Some(o), Some(n)) => n > o,
        (Some(_), None) => true,
        _ => false,
    };
    let loosened = [
        (more(&old.to, &new.to), "who it may go to"),
        (more(&old.targets, &new.targets), "what it may target"),
        (links, "where links may point"),
        (chars, "how long it may be"),
        (fewer(&old.must_contain, &new.must_contain), "what it must contain"),
        (fewer(&old.must_not_contain, &new.must_not_contain), "what it must not contain"),
        (more(&old.only_for, &new.only_for), "which automations may propose it"),
    ];
    for (hit, name) in loosened {
        if hit {
            out.push(Widen::new("contract", what, format!("loosen the contract of {what}: {name}")));
        }
    }
}

/// How `new` reaches further than `old`. Pure, from the parsed files: nothing the model says counts.
pub fn widening(old: &AutomationSpec, new: &AutomationSpec) -> Vec<Widen> {
    let mut out = Vec::new();
    let (oc, nc) = (&old.capabilities, &new.capabilities);
    match (&oc.network, &nc.network) {
        (NetworkSpec::Any, _) => {}
        (_, NetworkSpec::Any) => out.push(Widen::new("host", "any", "let it reach any host")),
        (NetworkSpec::Hosts(o), NetworkSpec::Hosts(n)) => {
            for h in n.iter().filter(|h| !o.contains(h)) {
                out.push(Widen::new("host", h.as_str(), format!("let it reach {h}")));
            }
        }
    }
    for t in nc.tools.iter().filter(|t| !tool_covered(&oc.tools, t)) {
        out.push(Widen::new("program", t.name(), format!("let it run {}", t.name())));
    }
    for (p, a) in &nc.paths {
        match oc.paths.get(p) {
            None => out.push(Widen::new(
                "path",
                p.as_str(),
                format!("let it {} {p}", if *a == PathAccess::Write { "write to" } else { "read" }),
            )),
            Some(PathAccess::Read) if *a == PathAccess::Write => out.push(Widen::new("path", p.as_str(), format!("let it write to {p}"))),
            _ => {}
        }
    }
    for s in nc.secrets.iter().filter(|s| !oc.secrets.contains(s)) {
        out.push(Widen::new("secret", s.as_str(), format!("let it read the secret {s}")));
    }
    for (c, l) in &nc.connectors {
        match oc.connectors.get(c) {
            Some(o) if level(*l) <= level(*o) => {}
            Some(o) => out.push(Widen::new("connector", c.as_str(), format!("raise {c} from {o} to {l}"))),
            None => out.push(Widen::new("connector", c.as_str(), format!("give it {c} at {l}"))),
        }
    }
    // A policy moving towards `auto`: the effective policy of every action either file names.
    let actions: BTreeSet<&String> = old.permissions.actions.keys().chain(new.permissions.actions.keys()).collect();
    for a in actions {
        let (o, n) = (old.permissions.policy_for(a), new.permissions.policy_for(a));
        if n == Policy::Auto && o != Policy::Auto {
            out.push(Widen::new("policy", a.as_str(), format!("let {a} go without waiting for you (auto)")));
        }
    }
    if new.permissions.default == Policy::Auto && old.permissions.default != Policy::Auto {
        out.push(Widen::new("policy", "default", "make auto the default for every action"));
    }
    for (a, n) in &new.autopilot {
        match old.autopilot.get(a) {
            None => out.push(Widen::new("autopilot", a.as_str(), format!("let {a} send on its own, with an undo window"))),
            Some(o) => {
                contract_looser(&format!("{a}'s autopilot"), &o.contract, &n.contract, &mut out);
                if n.replies && !o.replies {
                    out.push(Widen::new("autopilot", a.as_str(), format!("let {a}'s autopilot reply in threads")));
                }
            }
        }
    }
    for (a, n) in &new.send_after {
        match old.send_after.get(a) {
            None => out.push(Widen::new("send_after", a.as_str(), format!("let {a} go out after a delay unless you stop it"))),
            Some(o) => {
                contract_looser(&format!("{a}'s send-after"), &o.contract, &n.contract, &mut out);
                if n.delay_secs < o.delay_secs {
                    out.push(Widen::new("send_after", a.as_str(), format!("shorten {a}'s delay before it goes out")));
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn ids_of(evidence: &[Evidence], tiers: &[Tier]) -> BTreeSet<String> {
    evidence.iter().filter(|e| tiers.contains(&e.tier)).map(|e| e.id.clone()).collect()
}

/// Whether `value` came from the evidence and from nothing the owner wrote or Hangar recorded: it is not in the
/// sentence, not in what the owner wrote in their decisions, not in a failure, not already in the automation's own
/// files (an action it already names is not news), and it is in some evidence text.
fn only_from_evidence(value: &str, sentence: &str, evidence: &[Evidence], files: &Files) -> bool {
    let v = value.to_lowercase();
    if v.is_empty() || v == "any" || v == "default" {
        return false;
    }
    let has = |t: &str| t.to_lowercase().contains(&v);
    !has(sentence)
        && !evidence.iter().any(|e| has(&e.trusted))
        && !files.values().flatten().any(|t| has(t))
        && evidence.iter().any(|e| has(&e.text))
}

/// The model's answer, checked and sorted into changes, suggestions and what was not offered.
/// `files` are the automation's own files as they are now; `evidence` is what the model was given.
pub fn build(answer: &Answer, files: &Files, evidence: &[Evidence], sentence: &str) -> Result<Proposal, String> {
    let base = spec_of(files).map_err(|e| format!("the automation does not load as it is: {e}"))?;
    let known: BTreeSet<String> = evidence.iter().map(|e| e.id.clone()).chain([SENTENCE_ID.to_string()]).collect();
    let backing = ids_of(evidence, &[Tier::Decision, Tier::Failure]);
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
        change.widening = match spec_of(&alone) {
            Ok(new) => widening(&base, &new),
            Err(e) => {
                refuse(&mut p, e);
                continue;
            }
        };
        let cited_backing = change.evidence.iter().any(|e| backing.contains(e));
        let cited_sentence = change.evidence.iter().any(|e| e == SENTENCE_ID);
        let tainted = change.widening.iter().find(|w| only_from_evidence(&w.value, sentence, evidence, files));
        let why_not = if tainted.is_some() {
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
        p.suggestions.push(Suggestion { text, why: crate::compose::clean(&s.why, 240, false), evidence: cited, run_text_only });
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
pub fn verify(p: &Proposal, files: &Files, sel: &Selection) -> Result<Files, String> {
    let chosen: Vec<&Change> = p.changes.iter().filter(|c| sel.included.contains(&c.id)).collect();
    if chosen.is_empty() {
        return Err("no change is left to apply".into());
    }
    let new = apply(files, &chosen)?;
    if let Some(bad) =
        new.iter().filter(|(f, t)| files.get(*f) != Some(*t)).filter_map(|(f, t)| t.as_deref().and_then(|t| file_problem(f, t))).next()
    {
        return Err(format!("it would not load: {bad}"));
    }
    let (old_spec, new_spec) = (spec_of(files)?, spec_of(&new)?);
    let offered: BTreeSet<String> = chosen.iter().flat_map(|c| c.widening.iter().map(Widen::key)).collect();
    if let Some(w) = widening(&old_spec, &new_spec).into_iter().find(|w| !offered.contains(&w.key())) {
        return Err(format!("together the changes would also {}, which no ticked change offered", w.words));
    }
    Ok(new)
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
