//! Talk it through (#86): the typed shape of one turn of the conversation, and what Hangar makes of it before the owner
//! sees it. A turn is the AI tool's answer to a no-tools call. Its text is outside text: it is cleaned and cut, checked for
//! plain words, and only ever shown. Hangar, not the model, decides:
//! - which of the seven parts of a job (the `hangar-design` lifecycle table) are clear, assumed or open: a part the model
//!   left out is open, and a conversation is ready only when none is, and nothing is asked;
//! - which questions the owner is asked: at most [`MAX_QUESTIONS`]; when the model asked none but a part is open, Hangar
//!   asks it itself, so updates, the finishing condition and stalls are never silently assumed;
//! - what exists in the home: "GitHub is connected" or "there is no Slack connection" is judged against the catalog,
//!   whatever the model said;
//! - whether the job extends an automation that exists.
//!
//! Nothing here widens anything: the draft the conversation ends in goes through [`crate::compose`], with its safest
//! defaults, exactly as a one-sentence Describe it does.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::compose::{Answer, Catalog, clean};

/// The most questions one turn asks.
pub const MAX_QUESTIONS: usize = 3;
/// The most calls one conversation makes for its turns; the draft has one more of its own.
pub const MAX_TURNS: u32 = 5;
/// What the turns of one conversation may cost on a tool that reports cost; the draft is capped apart, as Describe it's is.
pub const TURNS_CAP_USD: f64 = 0.30;
/// How long the turns of one conversation may take on a tool that reports no cost (the time the tool itself took).
pub const TURNS_CAP_SECS: u64 = 12 * 60;
/// The longest owner message (an answer or the first description).
pub const MAX_MESSAGE: usize = 1000;
/// How long a half-finished conversation is kept, untouched.
pub const KEEP_DAYS: i64 = 7;

/// The seven parts of a job, in the order the checklist shows them: key, plain label, the question Hangar asks itself when
/// the model did not, and the answer it suggests.
pub const PARTS: [(&str, &str, &str, &str); 7] = [
    (
        "starts",
        "What starts it",
        "What should start it: a schedule, something arriving, or you pressing Run?",
        "I press Run when I want it",
    ),
    ("case", "One piece of work", "What is one piece of work: one pull request, one thread, one week?", "One pull request"),
    ("first", "The first run", "What should the first run leave behind for you?", "A short summary for me to read"),
    (
        "updates",
        "New things arriving",
        "What should happen when something new arrives while a piece of work is open (a reply, a review comment, a test result)?",
        "Tell me about it, and draft a reply for me to approve",
    ),
    (
        "outward",
        "What it may say or do",
        "What may it say or do outside Hangar, and what should wait for you?",
        "Nothing goes out until I approve it",
    ),
    (
        "done",
        "When one is finished",
        "When is one piece of work finished, and who can tell?",
        "When it is closed or merged; Hangar can tell on its next look",
    ),
    ("stalls", "If nothing moves", "If nothing happens for days, after how long should it ask you to look?", "After 7 quiet days"),
];

/// Hangar's own field names: one token each, never a word of everyday talk.
const FIELD_NAMES: [&str; 22] = [
    "on_update",
    "done_when",
    "stale_after_days",
    "follow_up",
    "on_finding",
    "catch_up",
    "timeout_secs",
    "monthly_usd",
    "only_for",
    "min_signals",
    "first_poll",
    "max_drafts",
    "remind_before_hours",
    "undo_secs",
    "default_agent",
    "triage_model",
    "pass_env",
    "send_after",
    "approve_all",
    "event_source",
    "stale_after",
    "case_field",
];

/// The top-level keys of a definition: `capabilities.connectors` or `lifecycle:` is a field, but "the capabilities" in a
/// sentence is a word.
const TOP_KEYS: [&str; 12] = [
    "lifecycle",
    "capabilities",
    "permissions",
    "trigger",
    "budget",
    "analyse",
    "executor",
    "connectors",
    "inputs",
    "shadow",
    "limits",
    "health",
];

/// Words with an underscore that are everyday names of things in the world (a GitHub event, a state), so they are not field names.
pub const KNOWN_VALUES: [&str; 14] = [
    "pull_request",
    "pull_request_review",
    "pull_request_review_comment",
    "issue_comment",
    "check_run",
    "check_suite",
    "workflow_run",
    "review_requested",
    "merge_group",
    "code_review",
    "release_candidate",
    "read_only",
    "work_in_progress",
    "good_first_issue",
];

/// The words of `text` that can be allowed as snake_case: lowercased tokens with an underscore.
pub fn snake_words(text: &str) -> BTreeSet<String> {
    tokens(text).into_iter().filter(|t| is_snake(t)).collect()
}

/// Whole tokens, lowercased, without the punctuation around them (`.`/`:` between letters stays: `trigger.type`).
fn tokens(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| w.trim_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).to_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

fn is_snake(t: &str) -> bool {
    t.contains('_')
        && t.split('_').filter(|p| !p.is_empty()).count() > 1
        && t.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The internal names in `text`, whole tokens only: a listed field name, a path into a definition (`capabilities.connectors`,
/// `lifecycle:`), a file name (`automation.yaml`), or a snake_case word that is neither in `allow` (what the owner wrote
/// themselves, the ids of their home, a known event name) nor everyday. "The capabilities" and "yaml" in a sentence pass.
pub fn internal_terms(text: &str, allow: &BTreeSet<String>) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for raw in text.split_whitespace() {
        let lower = raw.to_lowercase();
        let keep = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ':';
        let t = lower.trim_matches(|c: char| !keep(c)).to_string();
        let has_colon = t.ends_with(':');
        let t = t.trim_end_matches(['.', ':']).to_string();
        if t.is_empty() {
            continue;
        }
        let first = t.split('.').next().unwrap_or_default();
        let internal = FIELD_NAMES.contains(&t.as_str())
            || (t.contains('.') && t.split('.').all(|p| !p.is_empty()) && TOP_KEYS.contains(&first))
            || (has_colon && TOP_KEYS.contains(&t.as_str()))
            || t.ends_with(".yaml")
            || t.ends_with(".yml")
            || (is_snake(&t) && !allow.contains(&t) && !KNOWN_VALUES.contains(&t.as_str()));
        if internal && !found.contains(&t) {
            found.push(t);
        }
    }
    found
}

/// Reply text made plain: cleaned and cut like all model text, or `None` (and `held` counted) when it uses an internal name.
pub fn plain(text: &str, max: usize, allow: &BTreeSet<String>, held: &mut usize) -> Option<String> {
    let t = clean(text, max, false);
    if t.is_empty() {
        return None;
    }
    if internal_terms(&t, allow).is_empty() {
        return Some(t);
    }
    *held += 1;
    None
}

/// How sure a part of the job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Clear,
    Assumed,
    #[default]
    Open,
}

impl State {
    fn parse(s: &str) -> State {
        match s.trim().to_lowercase().as_str() {
            "clear" => State::Clear,
            "assumed" => State::Assumed,
            _ => State::Open,
        }
    }
}

/// What the model answers for one turn.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Turn {
    pub message: String,
    pub parts: Vec<TurnPart>,
    /// What the owner said, restated: the "clear from what you said" group.
    pub clear: Vec<String>,
    pub confirm: Vec<String>,
    pub questions: Vec<TurnQuestion>,
    pub needs: Vec<Need>,
    pub extends: Option<TurnExtends>,
    /// Only when nothing is open and nothing is asked: the draft, in Describe it's shape.
    pub draft: Option<Answer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TurnPart {
    pub key: String,
    pub state: String,
    pub note: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TurnQuestion {
    pub ask: String,
    pub suggested: String,
}

/// Something the job would use: `kind` is `connector`, `action`, `skill`, `knowledge` or `guideline`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Need {
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TurnExtends {
    pub id: String,
    pub change: String,
}

/// One part of the checklist, as the owner sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PartView {
    pub key: String,
    pub label: String,
    pub state: State,
    pub note: String,
}

/// One question, with the answer Hangar suggests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Question {
    pub ask: String,
    pub suggested: String,
}

/// What the home has (or lacks) for something the job needs. `state` is `ready`, `missing` or `unavailable`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Grounded {
    pub kind: String,
    pub id: String,
    pub state: String,
    pub note: String,
}

/// An automation the job would extend: Hangar's own validated name, and the one sentence for Change….
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Extends {
    pub id: String,
    pub name: String,
    pub change: String,
}

/// A turn as Hangar keeps and shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Checked {
    pub message: String,
    pub parts: Vec<PartView>,
    /// "Clear from what you said": what the owner said, restated.
    pub said: Vec<String>,
    /// "Obvious, so just confirm", and what was assumed, in one batch.
    pub confirm: Vec<String>,
    pub questions: Vec<Question>,
    pub grounded: Vec<Grounded>,
    pub extends: Option<Extends>,
    /// Lines of the reply left out for using internal names.
    pub held_back: usize,
    /// A question the model asked was left out (it used an internal name): the turn does not settle on its own.
    pub unresolved: bool,
}

impl Checked {
    /// No part is open and nothing is asked.
    pub fn settled(&self) -> bool {
        self.questions.is_empty() && !self.unresolved && self.parts.iter().all(|p| p.state != State::Open)
    }

    /// The parts still open, in the checklist's words.
    pub fn open_parts(&self) -> Vec<String> {
        self.parts.iter().filter(|p| p.state == State::Open).map(|p| p.label.clone()).collect()
    }

    /// What was assumed, not said: listed with the draft.
    pub fn assumptions(&self) -> Vec<String> {
        self.parts.iter().filter(|p| p.state == State::Assumed).map(|p| format!("{}: {}", p.label, p.note)).collect()
    }
}

/// What the home has, for judging a turn.
#[derive(Debug)]
pub struct Home<'a> {
    pub catalog: &'a Catalog,
    /// Automation id → name.
    pub automations: &'a BTreeMap<String, String>,
    /// snake_case words that are not field names here: what the owner wrote, the ids of the home.
    pub allow: &'a BTreeSet<String>,
}

/// A lowercase slug: letters and digits, the rest a dash.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// `id` as the home names it: as written, lowercased, or as a slug, whichever exists ("GitHub" finds `github`).
fn found(id: &str, have: impl Fn(&str) -> bool) -> Option<String> {
    [id.trim().to_string(), id.trim().to_lowercase(), slug(id)].into_iter().find(|c| !c.is_empty() && have(c))
}

fn grounded(n: &Need, home: &Home<'_>) -> Option<Grounded> {
    let said = clean(&n.id, 60, false);
    if said.is_empty() {
        return None;
    }
    let kind = n.kind.trim().to_lowercase();
    let cat = home.catalog;
    let (id, state, note) = match kind.as_str() {
        "connector" => match found(&said, |c| cat.connectors.contains_key(c)) {
            None => (said, "missing", String::new()),
            Some(id) if !cat.connectors_allowed => {
                (id, "unavailable", "only Claude Code can confine connectors, and it is not your default AI tool".to_string())
            }
            Some(id) if cat.connectors.get(&id) == Some(&true) => (id, "unavailable", "its read level is not read-only".to_string()),
            Some(id) => (id, "ready", String::new()),
        },
        "action" | "skill" | "knowledge" | "guideline" => {
            let hit = match kind.as_str() {
                "action" => found(&said, |c| cat.actions.contains_key(c)),
                "skill" => found(&said, |c| cat.skills.contains(c)),
                "knowledge" => found(&said, |c| cat.knowledge.contains(c)),
                _ => found(&said, |c| cat.guidelines.contains(c)),
            };
            match hit {
                Some(id) => (id, "ready", String::new()),
                None => (said, "missing", String::new()),
            }
        }
        _ => return None,
    };
    let note = match state {
        "ready" => format!("The {kind} {id} is set up."),
        "missing" => {
            format!("There is no {kind} called {id} in your Hangar yet. I will draft it anyway, and Health will say what is missing.")
        }
        _ => format!("The {kind} {id} cannot be used: {note}."),
    };
    Some(Grounded { kind, id, state: state.into(), note })
}

/// Judge a turn: its text made plain and short, its checklist completed, its questions bounded, its claims about the home
/// replaced by the home's own answer. Returns the turn as shown, and the draft only when the conversation may skip ahead
/// (settled, and the owner did not ask for the conversation).
pub fn check_turn(t: Turn, home: &Home<'_>, force_talk: bool) -> (Checked, Option<Answer>) {
    let mut held = 0;
    let allow = home.allow;
    let message = plain(&t.message, 600, allow, &mut held).unwrap_or_default();
    let parts: Vec<PartView> = PARTS
        .iter()
        .map(|(key, label, _, _)| {
            let said = t.parts.iter().find(|p| p.key.trim().eq_ignore_ascii_case(key));
            let mut state = said.map_or(State::Open, |p| State::parse(&p.state));
            let before = held;
            let note = said.and_then(|p| plain(&p.note, 160, allow, &mut held)).unwrap_or_default();
            // A note that was left out for internal names takes the part's claim with it: it is open, not clear and empty.
            if held > before {
                state = State::Open;
            }
            // Assumed with nothing to confirm is not an assumption anyone can check: it is open.
            if state == State::Assumed && note.is_empty() {
                state = State::Open;
            }
            PartView { key: (*key).into(), label: (*label).into(), state, note }
        })
        .collect();
    let said_lines: Vec<String> = t.clear.iter().filter_map(|c| plain(c, 200, allow, &mut held)).take(5).collect();
    let mut confirm: Vec<String> = t.confirm.iter().filter_map(|c| plain(c, 200, allow, &mut held)).take(5).collect();
    for p in parts.iter().filter(|p| p.state == State::Assumed) {
        let line = format!("{}: {}", p.label, p.note);
        if confirm.len() < 8 && !confirm.contains(&line) {
            confirm.push(line);
        }
    }
    // Questions are counted as the model sent them: one left out for its wording is still a question it asked.
    let raw_asked = t.questions.iter().filter(|q| !clean(&q.ask, 200, false).is_empty()).count();
    let (mut held_ask, mut held_other) = (0, 0);
    let mut questions: Vec<Question> = t
        .questions
        .iter()
        .filter_map(|q| {
            let ask = plain(&q.ask, 200, allow, &mut held_ask)?;
            Some(Question { ask, suggested: plain(&q.suggested, 200, allow, &mut held_other).unwrap_or_default() })
        })
        .take(MAX_QUESTIONS)
        .collect();
    held += held_ask + held_other;
    let model_asked = raw_asked > 0;
    // The model asked something and some of it cannot be shown: the turn is not settled, whatever else it says.
    let unresolved = held_ask > 0;
    let open: Vec<&PartView> = parts.iter().filter(|p| p.state == State::Open).collect();
    if questions.len() < MAX_QUESTIONS {
        // The parts people forget are asked about by Hangar when the model did not (or when what it asked was left out):
        // updates, done and stalls first.
        let order = ["updates", "done", "stalls", "outward", "starts", "case", "first"];
        let mut wanted: Vec<&PartView> = open.clone();
        wanted.sort_by_key(|p| order.iter().position(|k| *k == p.key).unwrap_or(order.len()));
        let own = !model_asked || unresolved;
        for p in wanted.into_iter().take(if own { MAX_QUESTIONS - questions.len() } else { 0 }) {
            if let Some((_, _, ask, suggested)) = PARTS.iter().find(|(k, ..)| *k == p.key) {
                questions.push(Question { ask: (*ask).into(), suggested: (*suggested).into() });
            }
        }
    }
    let mut seen = BTreeSet::new();
    let grounded: Vec<Grounded> =
        t.needs.iter().filter_map(|n| grounded(n, home)).filter(|g| seen.insert((g.kind.clone(), g.id.clone()))).take(8).collect();
    let extends = t.extends.as_ref().and_then(|e| {
        let id = e.id.trim();
        let name = home.automations.get(id)?;
        let change = plain(&e.change, 300, allow, &mut held)?;
        Some(Extends { id: id.into(), name: clean(name, 60, false), change })
    });
    let checked = Checked { message, parts, said: said_lines, confirm, questions, grounded, extends, held_back: held, unresolved };
    // The model's own claim that it is ready is not trusted: Hangar's checklist decides.
    let skip = checked.settled() && !model_asked && !force_talk && checked.extends.is_none();
    let draft = if skip { t.draft } else { None };
    (checked, draft)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> BTreeSet<String> {
        BTreeSet::new()
    }

    fn home<'a>(cat: &'a Catalog, autos: &'a BTreeMap<String, String>, allow: &'a BTreeSet<String>) -> Home<'a> {
        Home { catalog: cat, automations: autos, allow }
    }

    fn catalog() -> Catalog {
        Catalog {
            ids: BTreeSet::new(),
            skills: ["pr-review".to_string()].into(),
            guidelines: BTreeSet::new(),
            knowledge: BTreeSet::new(),
            actions: [("team-note".to_string(), ("Team note".to_string(), false, None))].into(),
            connectors: [("github".to_string(), false), ("shell".to_string(), true)].into(),
            connectors_allowed: true,
        }
    }

    fn all_parts(state: &str) -> Vec<TurnPart> {
        PARTS.iter().map(|(k, ..)| TurnPart { key: (*k).into(), state: state.into(), note: "said so".into() }).collect()
    }

    #[test]
    fn only_whole_field_names_are_internal_and_plain_words_pass() {
        let a = none();
        let found = internal_terms("Set the on_update and done_when, then stale_after_days", &a);
        assert_eq!(found, ["on_update", "done_when", "stale_after_days"]);
        assert_eq!(internal_terms("It uses capabilities.connectors.github, and permissions.default.", &a).len(), 2);
        assert_eq!(internal_terms("Edit automation.yaml or hangar.yaml", &a).len(), 2);
        assert_eq!(internal_terms("Write lifecycle: single", &a), ["lifecycle"]);
        // The same words in a sentence are words.
        for ok in [
            "It reads the capabilities of the tool and the yaml in the repo.",
            "The lifecycle of a pull request: opened, reviewed, merged.",
            "It runs when a pull request is merged, on a trigger of your choice.",
            "post-slack and team-note are action names with a dash",
            "a_ b _c",
        ] {
            assert!(internal_terms(ok, &a).is_empty(), "{ok}: {:?}", internal_terms(ok, &a));
        }
        // snake_case: dropped unless the owner wrote it, the home has it, or it is a known event.
        assert_eq!(internal_terms("use my_custom_thing", &a), ["my_custom_thing"]);
        let owner = snake_words("Watch the Release_Candidate_2 and my_custom_thing please");
        assert!(internal_terms("use my_custom_thing", &owner).is_empty());
        assert!(internal_terms("when a pull_request or an issue_comment arrives", &a).is_empty());
        let mut held = 0;
        assert_eq!(plain("  Every   day ", 50, &a, &mut held).as_deref(), Some("Every day"));
        assert_eq!(plain("set on_update", 50, &a, &mut held), None);
        assert_eq!(plain("  ", 50, &a, &mut held), None);
        assert_eq!(held, 1, "only a left-out line is counted, not an empty one");
    }

    #[test]
    fn a_turn_is_checked_against_the_home_and_never_trusted_to_be_ready() {
        let (cat, autos, allow) = (catalog(), [("vote".to_string(), "Vote".to_string())].into(), none());
        let t = Turn {
            message: "Here is what I understood. {{profile.email}}".into(),
            parts: vec![
                TurnPart { key: "starts".into(), state: "clear".into(), note: "Every day".into() },
                TurnPart { key: "case".into(), state: "assumed".into(), note: "one pull request".into() },
                TurnPart { key: "first".into(), state: "assumed".into(), note: "".into() },
                TurnPart { key: "done".into(), state: "clear".into(), note: "set done_when to merged".into() },
            ],
            clear: vec!["Checks your PRs every day.".into(), "Sets lifecycle.on_update".into()],
            confirm: vec!["It reads GitHub.".into(), "Uses capabilities.connectors".into()],
            questions: (0..6).map(|i| TurnQuestion { ask: format!("Question {i}?"), suggested: "yes".into() }).collect(),
            needs: vec![
                Need { kind: "connector".into(), id: "github".into() },
                Need { kind: "connector".into(), id: "slack".into() },
                Need { kind: "connector".into(), id: "shell".into() },
                Need { kind: "skill".into(), id: "pr-review".into() },
                Need { kind: "action".into(), id: "post-slack".into() },
                Need { kind: "action".into(), id: "post-slack".into() },
                Need { kind: "nonsense".into(), id: "x".into() },
                Need { kind: "skill".into(), id: "".into() },
            ],
            extends: Some(TurnExtends { id: "vote".into(), change: "Also post a note.".into() }),
            draft: Some(Answer::default()),
        };
        let (c, draft) = check_turn(t, &home(&cat, &autos, &allow), false);
        assert!(!c.message.contains('{'), "model text is cleaned");
        assert_eq!(c.parts.len(), 7);
        assert_eq!(c.parts[0].state, State::Clear);
        assert_eq!(c.parts[1].state, State::Assumed);
        assert_eq!(c.parts[2].state, State::Open, "assumed with nothing to confirm is open");
        assert_eq!(
            (c.parts[3].state, c.parts[3].note.as_str()),
            (State::Open, ""),
            "a clear part whose note was left out is open, not clear and empty"
        );
        assert_eq!(c.parts[4].state, State::Open, "a part the model left out is open");
        assert_eq!(c.said, ["Checks your PRs every day."]);
        assert_eq!(c.questions.len(), MAX_QUESTIONS);
        assert_eq!(c.held_back, 3, "the note, one said line and one confirm line");
        assert!(c.confirm.iter().any(|l| l.starts_with("One piece of work: one pull request")), "an assumption is confirmed");
        assert_eq!(c.confirm.iter().filter(|l| l.contains("capabilities")).count(), 0);
        assert!(draft.is_none(), "questions are open: no draft, whatever the model sent");
        let states: Vec<(&str, &str)> = c.grounded.iter().map(|g| (g.id.as_str(), g.state.as_str())).collect();
        assert_eq!(
            states,
            [("github", "ready"), ("slack", "missing"), ("shell", "unavailable"), ("pr-review", "ready"), ("post-slack", "missing")]
        );
        assert!(c.grounded[1].note.contains("There is no connector called slack"));
        assert_eq!(c.extends.as_ref().map(|e| e.name.as_str()), Some("Vote"));
        let codex = Catalog { connectors_allowed: false, ..catalog() };
        let one = Turn { needs: vec![Need { kind: "connector".into(), id: "github".into() }], ..Turn::default() };
        let (c, _) = check_turn(one, &home(&codex, &autos, &allow), false);
        assert_eq!(c.grounded[0].state, "unavailable");
        assert!(c.grounded[0].note.contains("only Claude Code"));
        let more = Turn {
            needs: vec![Need { kind: "knowledge".into(), id: "n".into() }, Need { kind: "guideline".into(), id: "g".into() }],
            ..Turn::default()
        };
        let (c, _) = check_turn(more, &home(&cat, &autos, &allow), false);
        assert!(c.grounded.iter().all(|g| g.state == "missing"));
    }

    #[test]
    fn ids_are_found_as_the_home_spells_them() {
        let (cat, autos, allow) = (catalog(), BTreeMap::new(), none());
        let needs = vec![
            Need { kind: "connector".into(), id: " GitHub ".into() },
            Need { kind: "skill".into(), id: "PR Review".into() },
            Need { kind: "action".into(), id: "Team Note".into() },
            Need { kind: "connector".into(), id: "Slack".into() },
        ];
        let (c, _) = check_turn(Turn { needs, ..Turn::default() }, &home(&cat, &autos, &allow), false);
        let got: Vec<(&str, &str)> = c.grounded.iter().map(|g| (g.id.as_str(), g.state.as_str())).collect();
        assert_eq!(got, [("github", "ready"), ("pr-review", "ready"), ("team-note", "ready"), ("Slack", "missing")]);
        assert_eq!(slug("  A  B_c! "), "a-b-c");
    }

    #[test]
    fn a_question_left_out_for_its_wording_is_unresolved_and_never_skips_to_a_draft() {
        let (cat, autos, allow) = (catalog(), BTreeMap::new(), none());
        let answer = Answer { name: "Digest".into(), ..Answer::default() };
        // Everything is clear, and the only question the model asked is left out: not settled, no draft.
        let t = Turn {
            parts: all_parts("clear"),
            questions: vec![TurnQuestion { ask: "Should on_update be follow_up?".into(), suggested: "yes".into() }],
            draft: Some(answer.clone()),
            ..Turn::default()
        };
        let (c, d) = check_turn(t, &home(&cat, &autos, &allow), false);
        assert!(c.unresolved && !c.settled() && d.is_none(), "{c:?}");
        assert!(c.questions.is_empty() && c.held_back >= 1);
        // With a part open, Hangar asks its own question for it in the place of the one that was left out.
        let t = Turn {
            parts: all_parts("clear")[..6].to_vec(),
            questions: vec![TurnQuestion { ask: "Should on_update be follow_up?".into(), suggested: "yes".into() }],
            ..Turn::default()
        };
        let (c, _) = check_turn(t, &home(&cat, &autos, &allow), false);
        assert!(
            c.unresolved && c.questions.len() == 1 && c.questions[0].ask.contains("quiet") || c.questions[0].ask.contains("days"),
            "{:?}",
            c.questions
        );
        // A question that is shown stays the model's: Hangar adds none of its own beside it.
        let t = Turn {
            parts: all_parts("clear")[..6].to_vec(),
            questions: vec![TurnQuestion { ask: "Which channel?".into(), suggested: "me".into() }],
            ..Turn::default()
        };
        let (c, _) = check_turn(t, &home(&cat, &autos, &allow), false);
        assert!(!c.unresolved && c.questions.len() == 1 && c.questions[0].ask == "Which channel?");
    }

    #[test]
    fn extends_needs_an_automation_that_exists_and_a_plain_sentence() {
        let (cat, autos, allow) = (catalog(), [("vote".to_string(), "Vote".to_string())].into(), none());
        let ext = |id: &str, change: &str| Turn { extends: Some(TurnExtends { id: id.into(), change: change.into() }), ..Turn::default() };
        assert!(check_turn(ext("nope", "Do more."), &home(&cat, &autos, &allow), false).0.extends.is_none());
        assert!(check_turn(ext("vote", "Set lifecycle.on_update"), &home(&cat, &autos, &allow), false).0.extends.is_none());
        assert!(check_turn(ext("vote", "Also post a note."), &home(&cat, &autos, &allow), false).0.extends.is_some());
    }

    #[test]
    fn open_parts_are_asked_by_hangar_when_the_model_did_not_and_a_settled_turn_may_skip() {
        let (cat, autos, allow) = (catalog(), BTreeMap::new(), none());
        let (c, _) = check_turn(Turn { parts: all_parts("clear")[..3].to_vec(), ..Turn::default() }, &home(&cat, &autos, &allow), false);
        let keys: Vec<&str> = c.questions.iter().map(|q| q.ask.as_str()).collect();
        assert_eq!(keys.len(), 3);
        assert!(keys[0].contains("something new arrives"), "updates first: {keys:?}");
        assert!(keys[1].contains("finished") && keys[2].contains("days"), "{keys:?}");
        assert!(c.questions.iter().all(|q| !q.suggested.is_empty()));
        assert_eq!(c.open_parts().len(), 4);

        let answer = Answer { name: "Digest".into(), ..Answer::default() };
        let settled = || Turn { parts: all_parts("clear"), draft: Some(answer.clone()), ..Turn::default() };
        let (c, d) = check_turn(settled(), &home(&cat, &autos, &allow), false);
        assert!(c.settled() && d.is_some(), "nothing open, nothing asked: draft at once");
        let (c, d) = check_turn(settled(), &home(&cat, &autos, &allow), true);
        assert!(c.settled() && d.is_none(), "Talk it through starts the conversation either way");
        let mut asked = settled();
        asked.questions = vec![TurnQuestion { ask: "Which channel?".into(), suggested: "me".into() }];
        let (c, d) = check_turn(asked, &home(&cat, &autos, &allow), false);
        assert!(!c.settled() && d.is_none());
        let mut assumed = settled();
        assumed.parts[1].state = "assumed".into();
        let (c, d) = check_turn(assumed, &home(&cat, &autos, &allow), false);
        assert!(c.settled() && d.is_some(), "an assumption is listed with the draft, not asked");
        assert_eq!(c.assumptions(), ["One piece of work: said so"]);
        assert_eq!(State::parse(" Clear "), State::Clear);
        assert_eq!(State::parse("who knows"), State::Open);
    }
}
