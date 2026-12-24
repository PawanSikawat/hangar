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

/// Words that belong to Hangar's files, never to the chat. A reply that uses one is held back.
const INTERNAL: [&str; 22] = [
    "lifecycle",
    "capabilities",
    "on_update",
    "done_when",
    "stale_after_days",
    "follow_up",
    "on_finding",
    "catch_up",
    "timeout_secs",
    "monthly_usd",
    "only_for",
    "permissions.default",
    "automation.yaml",
    "yaml",
    "trigger.type",
    "trigger.cron",
    "executor",
    "runbook",
    "shadow:",
    "analyse:",
    "hangar.yaml",
    "actions.yaml",
];

/// The internal words in `text`: the listed field names, and any snake_case name (two lowercase words joined by `_`).
pub fn internal_terms(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut found: Vec<String> = INTERNAL.iter().filter(|w| lower.contains(*w)).map(|w| (*w).to_string()).collect();
    for word in lower.split(|c: char| !(c.is_ascii_lowercase() || c == '_')) {
        let snake = word.split('_').filter(|p| !p.is_empty()).count() > 1 && !word.starts_with('_') && !word.ends_with('_');
        if snake && !found.iter().any(|f| f == word) {
            found.push(word.to_string());
        }
    }
    found
}

/// Reply text made plain: cleaned and cut like all model text, or `None` (and `held` counted) when it uses an internal word.
pub fn plain(text: &str, max: usize, held: &mut usize) -> Option<String> {
    let t = clean(text, max, false);
    if t.is_empty() {
        return None;
    }
    if internal_terms(&t).is_empty() {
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartView {
    pub key: String,
    pub label: String,
    pub state: State,
    pub note: String,
}

/// One question, with the answer Hangar suggests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub ask: String,
    pub suggested: String,
}

/// What the home has (or lacks) for something the job needs. `state` is `ready`, `missing` or `unavailable`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grounded {
    pub kind: String,
    pub id: String,
    pub state: String,
    pub note: String,
}

/// An automation the job would extend: Hangar's own validated name, and the one sentence for Change….
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Extends {
    pub id: String,
    pub name: String,
    pub change: String,
}

/// A turn as Hangar keeps and shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Checked {
    pub message: String,
    pub parts: Vec<PartView>,
    pub confirm: Vec<String>,
    pub questions: Vec<Question>,
    pub grounded: Vec<Grounded>,
    pub extends: Option<Extends>,
    /// Lines of the reply left out for using internal words.
    pub held_back: usize,
}

impl Checked {
    /// No part is open and nothing is asked.
    pub fn settled(&self) -> bool {
        self.questions.is_empty() && self.parts.iter().all(|p| p.state != State::Open)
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
}

fn grounded(n: &Need, home: &Home<'_>) -> Option<Grounded> {
    let id = clean(&n.id, 60, false);
    if id.is_empty() {
        return None;
    }
    let kind = n.kind.trim().to_lowercase();
    let cat = home.catalog;
    let (state, note) = match kind.as_str() {
        "connector" => match cat.connectors.get(&id) {
            None => ("missing", String::new()),
            Some(_) if !cat.connectors_allowed => {
                ("unavailable", "only Claude Code can confine connectors, and it is not your default AI tool".to_string())
            }
            Some(true) => ("unavailable", "its read level is not read-only".to_string()),
            Some(false) => ("ready", String::new()),
        },
        "action" | "skill" | "knowledge" | "guideline" => {
            let have: bool = match kind.as_str() {
                "action" => cat.actions.contains_key(&id),
                "skill" => cat.skills.contains(&id),
                "knowledge" => cat.knowledge.contains(&id),
                _ => cat.guidelines.contains(&id),
            };
            (if have { "ready" } else { "missing" }, String::new())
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
    let message = plain(&t.message, 600, &mut held).unwrap_or_default();
    let parts: Vec<PartView> = PARTS
        .iter()
        .map(|(key, label, _, _)| {
            let said = t.parts.iter().find(|p| p.key.trim().eq_ignore_ascii_case(key));
            let state = said.map_or(State::Open, |p| State::parse(&p.state));
            let note = said.and_then(|p| plain(&p.note, 160, &mut held)).unwrap_or_default();
            // Assumed with nothing to confirm is not an assumption anyone can check: it is open.
            let state = if state == State::Assumed && note.is_empty() { State::Open } else { state };
            PartView { key: (*key).into(), label: (*label).into(), state, note }
        })
        .collect();
    let mut confirm: Vec<String> = t.confirm.iter().filter_map(|c| plain(c, 200, &mut held)).take(5).collect();
    for p in parts.iter().filter(|p| p.state == State::Assumed) {
        let line = format!("{}: {}", p.label, p.note);
        if confirm.len() < 8 && !confirm.contains(&line) {
            confirm.push(line);
        }
    }
    let mut questions: Vec<Question> = t
        .questions
        .iter()
        .filter_map(|q| {
            let ask = plain(&q.ask, 200, &mut held)?;
            Some(Question { ask, suggested: plain(&q.suggested, 200, &mut held).unwrap_or_default() })
        })
        .take(MAX_QUESTIONS)
        .collect();
    let model_asked = !questions.is_empty();
    let open: Vec<&PartView> = parts.iter().filter(|p| p.state == State::Open).collect();
    if !model_asked {
        // The parts people forget are asked about by Hangar when the model did not: updates, done and stalls first.
        let order = ["updates", "done", "stalls", "outward", "starts", "case", "first"];
        let mut wanted: Vec<&PartView> = open.clone();
        wanted.sort_by_key(|p| order.iter().position(|k| *k == p.key).unwrap_or(order.len()));
        for p in wanted.into_iter().take(MAX_QUESTIONS) {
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
        let change = plain(&e.change, 300, &mut held)?;
        Some(Extends { id: id.into(), name: clean(name, 60, false), change })
    });
    let checked = Checked { message, parts, confirm, questions, grounded, extends, held_back: held };
    // The model's own claim that it is ready is not trusted: Hangar's checklist decides.
    let skip = checked.settled() && !model_asked && !force_talk && checked.extends.is_none();
    let draft = if skip { t.draft } else { None };
    (checked, draft)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home<'a>(cat: &'a Catalog, autos: &'a BTreeMap<String, String>) -> Home<'a> {
        Home { catalog: cat, automations: autos }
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
    fn internal_words_are_found_and_plain_text_is_not() {
        assert!(internal_terms("Set the lifecycle and on_update to follow_up").len() >= 3);
        assert_eq!(internal_terms("It runs when a pull request is merged."), Vec::<String>::new());
        assert!(internal_terms("write automation.yaml").contains(&"automation.yaml".to_string()));
        assert!(internal_terms("use my_custom_thing").contains(&"my_custom_thing".to_string()));
        assert!(internal_terms("a_ b _c").is_empty(), "stray underscores are not names");
        let mut held = 0;
        assert_eq!(plain("  Every   day ", 50, &mut held).as_deref(), Some("Every day"));
        assert_eq!(plain("`capabilities` read", 50, &mut held), None);
        assert_eq!(plain("  ", 50, &mut held), None);
        assert_eq!(held, 1, "only a held-back line is counted, not an empty one");
    }

    #[test]
    fn a_turn_is_checked_against_the_home_and_never_trusted_to_be_ready() {
        let (cat, autos) = (catalog(), [("vote".to_string(), "Vote".to_string())].into());
        let t = Turn {
            message: "Here is what I understood. {{profile.email}}".into(),
            parts: vec![
                TurnPart { key: "starts".into(), state: "clear".into(), note: "Every day".into() },
                TurnPart { key: "case".into(), state: "assumed".into(), note: "one pull request".into() },
                TurnPart { key: "first".into(), state: "assumed".into(), note: "".into() },
                TurnPart { key: "done".into(), state: "clear".into(), note: "set the lifecycle to done_when".into() },
            ],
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
        let (c, draft) = check_turn(t, &home(&cat, &autos), false);
        assert!(!c.message.contains('{'), "model text is cleaned");
        assert_eq!(c.parts.len(), 7);
        assert_eq!(c.parts[0].state, State::Clear);
        assert_eq!(c.parts[1].state, State::Assumed);
        assert_eq!(c.parts[2].state, State::Open, "assumed with nothing to confirm is open");
        assert_eq!(c.parts[3].note, "", "a note with internal words is held back");
        assert_eq!(c.parts[4].state, State::Open, "a part the model left out is open");
        assert_eq!(c.questions.len(), MAX_QUESTIONS);
        assert_eq!(c.held_back, 2);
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
        let (c, _) = check_turn(
            Turn { needs: vec![Need { kind: "connector".into(), id: "github".into() }], ..Turn::default() },
            &home(&codex, &autos),
            false,
        );
        assert_eq!(c.grounded[0].state, "unavailable");
        assert!(c.grounded[0].note.contains("only Claude Code"));
        let guidelines = Turn {
            needs: vec![Need { kind: "knowledge".into(), id: "n".into() }, Need { kind: "guideline".into(), id: "g".into() }],
            ..Turn::default()
        };
        let (c, _) = check_turn(guidelines, &home(&cat, &autos), false);
        assert!(c.grounded.iter().all(|g| g.state == "missing"));
    }

    #[test]
    fn extends_needs_an_automation_that_exists_and_a_plain_sentence() {
        let (cat, autos) = (catalog(), [("vote".to_string(), "Vote".to_string())].into());
        let ext = |id: &str, change: &str| Turn { extends: Some(TurnExtends { id: id.into(), change: change.into() }), ..Turn::default() };
        assert!(check_turn(ext("nope", "Do more."), &home(&cat, &autos), false).0.extends.is_none());
        assert!(check_turn(ext("vote", "Set lifecycle.on_update"), &home(&cat, &autos), false).0.extends.is_none());
        assert!(check_turn(ext("vote", "Also post a note."), &home(&cat, &autos), false).0.extends.is_some());
    }

    #[test]
    fn open_parts_are_asked_by_hangar_when_the_model_did_not_and_a_settled_turn_may_skip() {
        let (cat, autos) = (catalog(), BTreeMap::new());
        let (c, _) = check_turn(Turn { parts: all_parts("clear")[..3].to_vec(), ..Turn::default() }, &home(&cat, &autos), false);
        let keys: Vec<&str> = c.questions.iter().map(|q| q.ask.as_str()).collect();
        assert_eq!(keys.len(), 3);
        assert!(keys[0].contains("something new arrives"), "updates first: {keys:?}");
        assert!(keys[1].contains("finished") && keys[2].contains("days"), "{keys:?}");
        assert!(c.questions.iter().all(|q| !q.suggested.is_empty()));
        assert_eq!(c.open_parts().len(), 4);

        let answer = Answer { name: "Digest".into(), ..Answer::default() };
        let settled = || Turn { parts: all_parts("clear"), draft: Some(answer.clone()), ..Turn::default() };
        let (c, d) = check_turn(settled(), &home(&cat, &autos), false);
        assert!(c.settled() && d.is_some(), "nothing open, nothing asked: draft at once");
        let (c, d) = check_turn(settled(), &home(&cat, &autos), true);
        assert!(c.settled() && d.is_none(), "Talk it through starts the conversation either way");
        let mut asked = settled();
        asked.questions = vec![TurnQuestion { ask: "Which channel?".into(), suggested: "me".into() }];
        let (c, d) = check_turn(asked, &home(&cat, &autos), false);
        assert!(!c.settled() && d.is_none());
        let mut assumed = settled();
        assumed.parts[1].state = "assumed".into();
        let (c, d) = check_turn(assumed, &home(&cat, &autos), false);
        assert!(c.settled() && d.is_some(), "an assumption is listed with the draft, not asked");
        assert_eq!(c.assumptions(), ["One piece of work: said so"]);
        assert_eq!(State::parse(" Clear "), State::Clear);
        assert_eq!(State::parse("who knows"), State::Open);
    }
}
