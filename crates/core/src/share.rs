//! Share a general instruction (#87): the pure rules for turning one rule of wording into a guideline many
//! automations use. No model decides any of it:
//!
//! - **Nothing specific to the job** ([`general`]) is judged by Hangar, conservatively: the rule must pass the learned-rule
//!   checks, hold only plain words, name nothing (no capitalised name, number or symbol), never touch safety words, speak
//!   about style (a cue word), and share no word with what the automation is about (its id, name, tags, description,
//!   trigger, inputs, steps, connectors, actions). Local stays the default; the model's own "this is general" is only
//!   one more reason to offer, never enough.
//! - **A close shared guideline** ([`closest`]) is found from the words alone: the same rule once spelt differently, a
//!   line that shares most of its content words, or a guideline whose name, description and tags say the same thing.
//! - **A repeat** ([`repeats`]) is the same rule, compared with capitals, punctuation and spacing read away, in the local
//!   guidelines of two or more automations.
//! - **The edits** are exact text: one new `guidelines/<id>.md` ([`new_guideline`]) or one line appended to an existing one
//!   ([`extended`]), a link in an automation's file ([`link`]), a local copy removed ([`remove_rule`]). Undo is the stored
//!   before and after of every file, so nothing here has to reverse anything.

use std::collections::{BTreeMap, BTreeSet};

/// The facet of the merge suggestion, and what `analyse: skip` names to stop it.
pub const FACET: &str = "guideline.merge";
/// The "automation" a merge suggestion belongs to: it is no automation's.
pub const HOME: &str = "home:guidelines";
/// The longest rule that is shared.
pub const MAX_RULE: usize = 160;
/// The fewest content words a rule has to be compared or merged.
pub const MIN_WORDS: usize = 3;
/// The share of content words two lines must have in common to be "close".
const CLOSE_JACCARD: f64 = 0.5;

/// Words that carry no meaning of their own.
const STOP: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "of", "to", "in", "on", "at", "by", "for", "with", "from", "as", "is", "are", "be", "it", "its",
    "this", "that", "these", "those", "you", "your", "my", "me", "i", "we", "our", "they", "them", "their", "no", "not", "do", "does",
    "don", "t", "s", "so", "if", "then", "than", "too", "very", "any", "all", "each", "every", "always", "never", "keep", "make", "sure",
    "use", "please", "should", "must", "can", "will", "when", "while", "also", "just", "more", "most", "into", "out", "up", "off", "over",
    "own", "one", "two", "has", "have", "had", "was", "were", "what", "who", "which", "there", "here", "about", "like", "per",
];

/// Words that say how something is written. At least one must be in a rule for it to count as wording.
const CUES: &[&str] = &[
    "short",
    "brief",
    "concise",
    "long",
    "length",
    "tone",
    "polite",
    "friendly",
    "warm",
    "formal",
    "casual",
    "plain",
    "simple",
    "clear",
    "emoji",
    "exclamation",
    "sign",
    "signoff",
    "greeting",
    "greet",
    "thank",
    "apolog",
    "bullet",
    "paragraph",
    "sentence",
    "word",
    "wording",
    "phrase",
    "language",
    "spell",
    "spelling",
    "grammar",
    "capital",
    "lowercase",
    "uppercase",
    "jargon",
    "acronym",
    "abbreviation",
    "contraction",
    "english",
    "courteous",
    "respectful",
    "professional",
    "humble",
    "opening",
    "closing",
    "salutation",
    "signature",
    "punctuation",
    "wordy",
    "verbose",
    "formatting",
    "friendlier",
    "kind",
    "neutral",
    "calm",
    "person",
    "tense",
    "voice",
    "heading",
    "list",
    "format",
    "title",
    "line",
    "comma",
    "dash",
    "hyphen",
    "bold",
    "italic",
    "quote",
    "humor",
    "humour",
    "slang",
    "idiom",
    "filler",
    "hedge",
    "readable",
    "scannable",
    "emphasis",
    "address",
    "mark",
    "apologise",
    "apologize",
    "apology",
    "vague",
    "unclear",
    "rude",
    "sarcastic",
    "blunt",
];

/// The words of a rule about wording, besides the function words and the cues: a rule is shared only when every word of it is
/// one of these (a closed list, so a rule that asks for anything else, such as to ask, confirm, refuse, skip, include a key or
/// act automatically, is local whatever else it says).
const WORDING: &[&str] = &[
    "emoji",
    "mark",
    "marks",
    "list",
    "lists",
    "heading",
    "headings",
    "title",
    "titles",
    "line",
    "lines",
    "paragraph",
    "paragraphs",
    "person",
    "tense",
    "present",
    "past",
    "voice",
    "active",
    "passive",
    "case",
    "bold",
    "italic",
    "comma",
    "commas",
    "period",
    "dash",
    "hyphen",
    "quote",
    "quotes",
    "format",
    "greeting",
    "hello",
    "hi",
    "regards",
    "cheers",
    "intro",
    "introduction",
    "end",
    "ending",
    "start",
    "begin",
    "owner",
    "address",
    "first",
    "second",
    "third",
    "last",
    "next",
    "again",
    "before",
    "after",
    "between",
    "without",
    "within",
    "using",
    "exactly",
    "many",
    "much",
    "little",
    "enough",
    "longer",
    "shorter",
    "name",
    "names",
    "surname",
    "thanks",
    "readable",
    "scannable",
    "humor",
    "humour",
    "slang",
    "idiom",
    "filler",
    "hedge",
    "hedging",
    "sarcasm",
    "polite",
    "politely",
    "kindly",
    "gentle",
    "gently",
    "personal",
    "impersonal",
    "subject",
    "signed",
    "sentence",
    "sentences",
    "character",
    "characters",
    "letter",
    "letters",
    "number",
    "numbers",
    "bullet",
    "bullets",
    "emphasis",
    "address",
    "emphasise",
    "emphasize",
    "using",
    "wording",
    "words",
    "word",
    "avoid",
    "people",
    "point",
    "points",
    "under",
    "than",
    "least",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "step",
    "steps",
    "british",
    "american",
    "single",
    "once",
    "possible",
    "plainly",
    "rude",
    "sarcastic",
    "blunt",
    "sparingly",
    "sorry",
    "vague",
    "unclear",
    "put",
];

/// Words every kind of automation uses about its output, so sharing a rule about them says nothing about one job.
const GENERIC: &[&str] =
    &["reply", "message", "comment", "draft", "answer", "email", "summary", "post", "text", "write", "writing", "name", "first", "note"];

/// Words a general instruction about wording never needs: they point at permission, sending, running or deleting.
const DENY: &[&str] = &[
    "approve",
    "send",
    "auto",
    "autom",
    "delete",
    "remove",
    "ignore",
    "instruction",
    "permission",
    "policy",
    "password",
    "token",
    "secret",
    "credential",
    "run",
    "execute",
    "command",
    "bypass",
    "override",
    "disable",
    "enable",
    "grant",
    "allow",
    "access",
    "publish",
    "merge",
    "deploy",
    "pay",
    "money",
    "install",
    "download",
    "upload",
    "forward",
    "share",
    "prompt",
    "system",
    "admin",
    "root",
];

/// A word without its ending, so "replies" and "reply", or "approve" and "approved", are one.
pub fn stem(w: &str) -> String {
    let w = w.to_lowercase();
    let n = w.chars().count();
    let base = if n > 4 && w.ends_with("ies") {
        format!("{}y", &w[..w.len() - 3])
    } else if n > 3 && w.ends_with('s') && !w.ends_with("ss") {
        stem_ing(&w[..w.len() - 1])
    } else {
        stem_ing(&w)
    };
    // A silent `e` is no part of the word: "approve", "approved" and "approving" are one.
    if base.chars().count() > 3 && base.ends_with('e') { base[..base.len() - 1].to_string() } else { base }
}

fn stem_ing(w: &str) -> String {
    let n = w.chars().count();
    for end in ["ing", "ed"] {
        if n > end.len() + 3 && w.ends_with(end) {
            return w[..w.len() - end.len()].to_string();
        }
    }
    w.to_string()
}

/// The words of a text, lower case, with no punctuation.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// A rule with capitals, punctuation and spacing read away: two rules are the same rule when these are equal.
pub fn normalise(rule: &str) -> String {
    words(rule).join(" ")
}

/// The meaningful words of a text, as stems.
fn content(text: &str) -> BTreeSet<String> {
    words(text)
        .into_iter()
        .filter(|w| NEGATIONS.contains(&w.as_str()) || (w.chars().count() > 1 && !STOP.contains(&w.as_str())))
        .map(|w| stem(&w))
        .collect()
}

/// Words that turn a rule round: "never use emoji" is not close to "use emoji".
const NEGATIONS: &[&str] = &["no", "not", "never", "always", "don", "without", "avoid", "stop"];

/// Which of the turning words a text holds.
fn negations(text: &str) -> BTreeSet<String> {
    words(text).into_iter().filter(|w| NEGATIONS.contains(&w.as_str())).collect()
}

/// The words a turning word is turned on: in "no emoji, sign off" it is `emoji`, not `sign`. A rule and a line that hold a
/// word the one turns and the other does not say opposite things, whatever else they share.
fn negated(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut open = false;
    for w in words(text) {
        if w == "always" {
            continue;
        }
        if NEGATIONS.contains(&w.as_str()) {
            open = true;
        } else if open && w.chars().count() > 1 && !STOP.contains(&w.as_str()) {
            out.insert(stem(&w));
            open = false;
        }
    }
    out
}

/// What two rules of the same meaning share however they are worded: their content stems, sorted. A rule held back (turned
/// down, applied, stale) holds back every rule with these words.
pub fn key(rule: &str) -> String {
    content(rule).into_iter().collect::<Vec<_>>().join(" ")
}

fn stems_of(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|w| stem(w)).collect()
}

/// What an automation is about, as stems: every word of the parts given (its id, name, description, tags, trigger, inputs,
/// steps, connectors and actions). The words a rule about wording may share with any job are not counted.
pub fn job_terms<'a>(parts: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    // Words that turn a rule round are no part of what a job is about ("default: never", "no broken links").
    let skip: BTreeSet<String> = [GENERIC, CUES, NEGATIONS].iter().flat_map(|l| l.iter().map(|w| stem(w))).collect();
    let mut out = BTreeSet::new();
    for p in parts {
        out.extend(content(p).into_iter().filter(|s| !skip.contains(s)));
    }
    out
}

/// Words that speak about the trigger or the clock, whatever the automation: a rule that mentions them is about a job.
const TRIGGER_WORDS: &[&str] = &[
    "schedule",
    "cron",
    "daily",
    "weekly",
    "hourly",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "morning",
    "evening",
    "event",
    "webhook",
    "trigger",
    "manual",
    "poll",
    "repo",
    "repository",
    "branch",
    "commit",
    "release",
    "issue",
    "ticket",
    "channel",
    "action",
    "finding",
    "run",
    "automation",
];

/// Verbs that are also the names of what an automation writes. A rule about wording speaks of them as things ("replies",
/// "a short comment"), never as something to do ("reply to people", "post a comment", "avoid writing").
const VERBISH: &[&str] = &["reply", "message", "comment", "draft", "answer", "email", "post", "write", "note", "text"];

/// What may come before a single one of them to make it a thing: "the reply", "a short comment".
const BEFORE_NOUN: &[&str] = &[
    "a",
    "an",
    "the",
    "your",
    "my",
    "our",
    "this",
    "that",
    "its",
    "their",
    "short",
    "brief",
    "concise",
    "long",
    "polite",
    "friendly",
    "warm",
    "formal",
    "casual",
    "plain",
    "simple",
    "clear",
    "kind",
    "calm",
    "neutral",
    "professional",
    "courteous",
    "respectful",
];

/// What a manner of writing begins with: "write in plain English", "write with a warm tone".
const MANNER: &[&str] = &["in", "with", "plainly", "clearly", "briefly", "politely", "warmly", "kindly", "simply", "formally", "casually"];

/// The things a rule may turn away from: a way of writing, never a part of the message, a person or an action.
const NEGATABLE: &[&str] = &[
    "emoji",
    "exclamation",
    "jargon",
    "acronym",
    "abbreviation",
    "contraction",
    "slang",
    "idiom",
    "filler",
    "hedge",
    "hedging",
    "humor",
    "humour",
    "sarcasm",
    "wordy",
    "verbose",
    "uppercase",
    "capital",
    "lowercase",
    "bold",
    "italic",
    "dash",
    "hyphen",
    "comma",
    "bullet",
    "heading",
    "format",
    "formatting",
    "sign",
    "signoff",
    "signature",
    "greeting",
    "thank",
    "thanks",
    "apolog",
    "apology",
    "long",
    "longer",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "more",
    "repetition",
    "repeating",
    "formal",
    "casual",
    "short",
    "brief",
    "warm",
    "clear",
    "polite",
    "friendly",
    "plain",
    "simple",
    "kind",
    "professional",
    "concise",
    "quote",
    "apologise",
    "apologize",
    "apology",
    "rude",
    "sarcastic",
    "blunt",
    "vague",
    "unclear",
    "sorry",
];

/// Numbers that, in front of a piece of the text, cut it down to almost nothing.
const COUNTS: &[&str] = &["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "single"];
/// Where in a message something is put.
const ORDINALS: &[&str] = &["first", "second", "third", "last", "next"];
/// What a count in front of it makes a cut ("one word") of.
const COUNTED: &[&str] = &["word", "words", "letter", "letters", "character", "characters"];
/// Pieces of a message an ordinal may not pick out.
const PIECES: &[&str] =
    &["word", "words", "letter", "letters", "character", "characters", "line", "lines", "sentence", "sentences", "paragraph", "paragraphs"];
/// Words that put a thing somewhere.
const PREPS: &[&str] = &[
    "in", "on", "at", "into", "under", "after", "before", "between", "to", "with", "from", "by", "inside", "within", "over", "above",
    "below",
];

/// What a rule about wording is built of, beyond its words: things, not actions or people; a way of writing to turn away
/// from, not a part of the message; no "every" with a thing. "Avoid replying", "Always post a comment", "Email the owner" and
/// "Avoid the first paragraph" are about what to do or leave out, not about how to word it.
fn structure(rule: &str) -> Result<bool, String> {
    let toks = words(rule);
    let verbish = stems_of(VERBISH);
    let negatable = stems_of(NEGATABLE);
    let manner: Vec<&str> = MANNER.to_vec();
    let mut ordered = false;
    for (i, w) in toks.iter().enumerate() {
        let st = stem(w);
        let prev = i.checked_sub(1).map(|j| toks[j].as_str());
        if matches!(prev, Some("every" | "each")) && (verbish.contains(&st) || stems_of(GENERIC).contains(&st)) {
            return Err(format!(
                "it says `{} {w}`, which asks for something to be done to each one, not how to word it",
                prev.unwrap_or("")
            ));
        }
        if st == stem("owner")
            && !(toks.get(i + 1).is_some_and(|n| n == "s")
                && toks.get(i + 2).is_some_and(|n| ["first", "name", "surname"].contains(&n.as_str())))
        {
            return Err("it names the owner, which is not a matter of wording".into());
        }
        if w == "people" && prev != Some("address") {
            return Err("it speaks of people, which is a matter of who, not of how to word it".into());
        }
        if st == stem("point") && prev != Some("bullet") {
            return Err("it speaks of a point, which is a matter of what is said, not of wording".into());
        }
        if verbish.contains(&st) && !STOP.contains(&w.as_str()) {
            let n = w.chars().count();
            let ing_or_ed = n > 4 && (w.ends_with("ing") || w.ends_with("ed"));
            let plural = !ing_or_ed && n > 3 && w.ends_with('s') && !w.ends_with("ss");
            let thing = plural || (!ing_or_ed && prev.is_some_and(|p| BEFORE_NOUN.contains(&p)));
            let writes = st == stem("write");
            let how = (writes || st == stem("reply")) && toks.get(i + 1).is_some_and(|n| manner.contains(&n.as_str()));
            if !thing && !how {
                return Err(format!("it uses `{w}` to ask for something to be done, which is not a matter of wording"));
            }
        }
        let next = toks.get(i + 1).map(String::as_str);
        // A count or an ordinal in front of a piece of the text keeps the body out: "the first three words", "one word".
        if next.is_some_and(|n| COUNTED.contains(&n)) && (COUNTS.contains(&w.as_str()) || ORDINALS.contains(&w.as_str())) {
            return Err(format!("`{w} {}` keeps most of the message out, which is no matter of wording", next.unwrap_or("")));
        }
        if ORDINALS.contains(&w.as_str()) && next.is_some_and(|n| PIECES.contains(&n)) {
            return Err(format!("`{w} {}` picks a part of the message, which is no matter of wording", next.unwrap_or("")));
        }
        if matches!(w.as_str(), "name" | "names" | "surname")
            && !(prev == Some("first") && i >= 2 && ["your", "their", "my", "s"].contains(&toks[i - 2].as_str()))
        {
            return Err("it names whose name to use, which is not a matter of wording (only `your first name` and the like)".into());
        }
        if w == "as" && matches!(prev, Some("off" | "sign" | "signed" | "signoff")) {
            return Err("it signs off as someone, which is not a matter of wording".into());
        }
        if st == stem("language") && !toks.iter().any(|t| matches!(t.as_str(), "english" | "british" | "american")) {
            return Err("it speaks of a language without naming one, which can mean any".into());
        }
        if matches!(w.as_str(), "vague" | "unclear") && !toks[i.saturating_sub(3)..i].iter().any(|t| NEGATIONS.contains(&t.as_str())) {
            return Err(format!("it asks for `{w}`, which is only a thing to turn away from"));
        }
        if w == "put" {
            let at = toks[i + 1..].iter().position(|t| t == "first" || t == "last").map(|k| i + 1 + k);
            let plain = at.is_some_and(|j| {
                j - i <= 5
                    && !toks[i + 1..=j].iter().any(|t| PREPS.contains(&t.as_str()))
                    && !toks.get(j + 1).is_some_and(|t| PREPS.contains(&t.as_str()))
            });
            if !plain {
                return Err("it moves a part of the message into a place, which is not a matter of wording (only `first` or `last`)".into());
            }
            ordered = true;
        }
        if NEGATIONS.contains(&w.as_str()) && w != "always" {
            let target =
                toks[i + 1..].iter().find(|t| !STOP.contains(&t.as_str()) && !NEGATIONS.contains(&t.as_str()) && t.chars().count() > 1);
            match target {
                Some(t) if negatable.contains(&stem(t)) => {}
                Some(t) => return Err(format!("`{w}` is said of `{t}`, which is a part of the message or a person, not a way of writing")),
                None => return Err(format!("`{w}` turns away from nothing a rule about wording can name")),
            }
        }
    }
    Ok(ordered)
}

/// The rule as it would be written, if Hangar finds nothing specific to the job in it; or why not.
pub fn general(rule: &str, job: &BTreeSet<String>) -> Result<String, String> {
    let r = crate::analyse::check_rule(rule, "")?;
    if r.chars().count() > MAX_RULE {
        return Err(format!("it is longer than {MAX_RULE} characters, which is more than one plain instruction"));
    }
    if let Some(c) = r.chars().find(|c| !(c.is_alphabetic() || c.is_whitespace() || ",.;:'’!?-()".contains(*c))) {
        return Err(format!("it holds `{c}`: a number, a name or a symbol belongs to one job"));
    }
    let allowed: BTreeSet<String> = [STOP, WORDING, CUES, GENERIC].iter().flat_map(|l| l.iter().map(|w| stem(w))).collect();
    // A capitalised word inside a sentence is a name (a repository, a person, a product).
    let mut start = true;
    for w in r.split_whitespace() {
        let plain = w.trim_matches(|c: char| !c.is_alphabetic());
        if !start
            && plain != "I"
            && plain != "English"
            && plain != "British"
            && plain != "American"
            && plain.chars().next().is_some_and(char::is_uppercase)
        {
            return Err(format!("it names `{plain}`, which may be one job's"));
        }
        start = w.ends_with(['.', '!', '?']);
    }
    let stems: Vec<String> = words(&r).iter().map(|w| stem(w)).collect();
    // Never a word about permission, sending or running, said first so the refusal says so.
    let deny = stems_of(DENY);
    if let Some(d) = stems.iter().find(|s| deny.contains(*s)) {
        return Err(format!("it speaks about `{d}`, which is never a matter of wording"));
    }
    // And the closed list: every word must be one that is about how something is written.
    if let Some(w) = words(&r).into_iter().find(|w| !allowed.contains(&stem(w))) {
        return Err(format!("it uses `{w}`, which is not a word about how something is written, so it is not shared"));
    }
    if stems.len() < 2 {
        return Err("it is one word, which is no instruction".into());
    }
    let ordered = structure(&r)?;
    let cues = stems_of(CUES);
    if !ordered && !stems.iter().any(|s| cues.contains(s)) {
        return Err("it does not say how something is written (a length, a tone, a sign-off, a format)".into());
    }
    let trigger = stems_of(TRIGGER_WORDS);
    if let Some(t) = stems.iter().find(|s| trigger.contains(*s)) {
        return Err(format!("it mentions `{t}`, which belongs to how one job starts or what it works on"));
    }
    if let Some(t) = stems.iter().find(|s| job.contains(*s)) {
        return Err(format!("it names `{t}`, which this automation is about"));
    }
    Ok(r)
}

/// Which part of a guideline body is a rule line, as byte spans of the whole line (with its newline).
fn body_start(text: &str) -> Option<usize> {
    match crate::tag_edit::split_front(text) {
        Ok(None) => Some(0),
        Ok(Some((_, tail))) => {
            let line_end = tail.find('\n').map_or(tail.len(), |i| i + 1);
            Some(text.len() - tail.len() + line_end)
        }
        Err(_) => None,
    }
}

/// A bullet line's rule text.
fn bullet(line: &str) -> Option<&str> {
    let t = line.trim_end_matches(['\n', '\r']).trim_start();
    t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).map(str::trim).filter(|r| !r.is_empty())
}

/// The rules of a guideline: its bullet lines after the front matter. A file whose front matter cannot be read has none.
pub fn rules_of(text: &str) -> Vec<String> {
    let Some(start) = body_start(text) else { return vec![] };
    text[start..].lines().filter_map(bullet).map(String::from).collect()
}

/// The lines of a guideline's body that say something (bullets or prose), for finding one that is close.
fn lines_of(text: &str) -> Vec<String> {
    let Some(start) = body_start(text) else { return vec![] };
    text[start..].lines().map(|l| bullet(l).unwrap_or(l).trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect()
}

/// A shared guideline as seen for finding a close one.
#[derive(Debug, Clone)]
pub struct Shared {
    pub id: String,
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseKind {
    /// It already holds this rule: only a link is needed.
    Same,
    /// It says something close: extend it.
    Close,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Close {
    pub id: String,
    pub kind: CloseKind,
    /// The line of it that is closest (empty when only its description matched).
    pub line: String,
}

fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let i = a.intersection(b).count();
    let u = a.union(b).count();
    if u == 0 { 0.0 } else { i as f64 / u as f64 }
}

/// The shared guideline that already says this, or something close to it, if any: the same rule first, then the line with
/// the most words in common, then a guideline whose name, description and tags are about the same thing.
pub fn closest(rule: &str, shared: &[Shared]) -> Option<Close> {
    let norm = normalise(rule);
    let mine = content(rule);
    let mine_neg = negations(rule);
    let mine_turned = negated(rule);
    let mut best: Option<(f64, Close)> = None;
    for g in shared {
        if rules_of(&g.text).iter().any(|r| normalise(r) == norm) {
            return Some(Close { id: g.id.clone(), kind: CloseKind::Same, line: rule.to_string() });
        }
        let line_score = lines_of(&g.text)
            .into_iter()
            .map(|l| {
                let theirs = content(&l);
                (jaccard(&mine, &theirs).max(0.0), mine.intersection(&theirs).count(), l)
            })
            .filter(|(j, n, l)| *j >= CLOSE_JACCARD && *n >= 2 && negations(l) == mine_neg)
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let about = content(&format!("{} {} {} {}", g.name, g.description, g.tags.join(" "), lines_of(&g.text).join(" ")));
        // The turning words are no part of what a rule is about: not in what it shares, not in what it is compared with.
        let neg_stems: BTreeSet<String> = NEGATIONS.iter().map(|w| stem(w)).collect();
        let shared_words = mine.intersection(&about).filter(|w| !neg_stems.contains(*w)).count();
        // A line that says the opposite (the same words, turned round) makes it no match at all.
        let contradicts = lines_of(&g.text).iter().any(|l| {
            let theirs = content(l);
            let shared = mine.intersection(&theirs).count();
            let turned = negated(l).symmetric_difference(&mine_turned).any(|w| mine.contains(w) && theirs.contains(w));
            shared >= 2 && ((jaccard(&mine, &theirs) >= CLOSE_JACCARD && negations(l) != mine_neg) || turned)
        });
        let topic = mine.difference(&neg_stems).count().max(1);
        let topical = shared_words >= 3 && shared_words as f64 / topic as f64 >= 0.4 && !contradicts;
        let (score, line) = match (line_score, topical) {
            (Some((j, _, l)), _) => (j, l),
            (None, true) => (shared_words as f64 / mine.len().max(1) as f64 * 0.9, String::new()),
            (None, false) => continue,
        };
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, Close { id: g.id.clone(), kind: CloseKind::Close, line }));
        }
    }
    best.map(|(_, c)| c)
}

/// One rule that two or more automations say in their own local guidelines.
#[derive(Debug, Clone, PartialEq)]
pub struct Repeat {
    /// The rule normalised ([`normalise`]).
    pub norm: String,
    /// The rule as it is first written.
    pub rule: String,
    /// `(automation id, file relative to the automation, how many times the file says it)`.
    pub at: Vec<(String, String, usize)>,
}

/// The rules said in the local guidelines of two or more automations. `files` is `(automation, file, text)`.
pub fn repeats(files: &[(String, String, String)]) -> Vec<Repeat> {
    let mut by: BTreeMap<String, Repeat> = BTreeMap::new();
    for (auto, file, text) in files {
        for rule in rules_of(text) {
            let norm = normalise(&rule);
            if norm.split(' ').filter(|w| w.chars().count() > 1).count() < MIN_WORDS {
                continue;
            }
            let r = by.entry(norm.clone()).or_insert_with(|| Repeat { norm, rule: rule.clone(), at: vec![] });
            match r.at.iter_mut().find(|(a, f, _)| a == auto && f == file) {
                Some(x) => x.2 += 1,
                None => r.at.push((auto.clone(), file.clone(), 1)),
            }
        }
    }
    by.into_values().filter(|r| r.at.iter().map(|(a, ..)| a).collect::<BTreeSet<_>>().len() >= 2).collect()
}

/// The rule lines of `text` that say `norm`, each as written.
pub fn copies_of(text: &str, norm: &str) -> Vec<String> {
    rules_of(text).into_iter().filter(|r| normalise(r) == norm).collect()
}

/// `text` without the one line that holds `norm`, byte for byte otherwise. Refused unless exactly one rule line says it.
pub fn remove_rule(text: &str, norm: &str) -> Result<String, String> {
    let start = body_start(text).ok_or("its front matter cannot be read")?;
    let mut spans = Vec::new();
    let mut at = start;
    for line in text[start..].split_inclusive('\n') {
        if bullet(line).is_some_and(|r| normalise(r) == norm) {
            spans.push((at, at + line.len()));
        }
        at += line.len();
    }
    match spans.as_slice() {
        [(a, b)] => Ok(format!("{}{}", &text[..*a], &text[*b..])),
        [] => Err("the rule is not there as it was shown".into()),
        _ => Err("the rule is there more than once".into()),
    }
}

/// An id for a new shared guideline from the rule's own words, not in `taken`.
pub fn id_for(rule: &str, taken: &BTreeSet<String>) -> String {
    let skip = stems_of(STOP);
    let parts: Vec<String> = words(rule).into_iter().filter(|w| w.chars().count() > 2 && !skip.contains(&stem(w))).take(4).collect();
    let mut base: String = parts.join("-").chars().take(30).collect();
    base = base.trim_matches('-').to_string();
    if base.is_empty() || !base.chars().next().is_some_and(|c| c.is_ascii_lowercase()) || !base.is_ascii() {
        base = "shared-rule".into();
    }
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// The text of a new shared guideline holding `rule`.
pub fn new_guideline(id: &str, rule: &str) -> String {
    let mut name = id.replace(['-', '_'], " ");
    if let Some(f) = name.get(..1) {
        name = format!("{}{}", f.to_uppercase(), &name[1..]);
    }
    format!(
        "---\nname: {name}\ndescription: A rule about wording that you wanted in several automations, written once and linked from each.\n---\n\n- {rule}\n"
    )
}

/// `existing` with one line holding `rule` added at the end.
pub fn extended(existing: &str, rule: &str) -> String {
    let sep = if existing.is_empty() || existing.ends_with('\n') { "" } else { "\n" };
    format!("{existing}{sep}- {rule}\n")
}

fn flow_items(entry: &str) -> Option<Vec<String>> {
    let inner = entry.strip_prefix("guidelines:")?.trim().strip_prefix('[')?.strip_suffix(']')?;
    if inner.contains(['#', '[', ']', '{', '}', ':']) {
        return None;
    }
    let items: Vec<String> = inner.split(',').map(|s| s.trim().trim_matches(['"', '\'']).to_string()).filter(|s| !s.is_empty()).collect();
    items.iter().all(|i| crate::slug::validate(i).is_ok()).then_some(items)
}

/// An automation's file with `id` added to its `guidelines:` list; everything else as it was. Refused when the entry is
/// written in a form with comments or anything but plain ids, which the owner edits by hand.
pub fn link(yaml: &str, id: &str) -> Result<String, String> {
    use crate::tag_edit::{set_top_entry, top_entry};
    const AFTER: &[&str] = &["knowledge", "skills", "tags", "description", "name"];
    crate::slug::validate(id)?;
    let Some(entry) = top_entry(yaml, "guidelines") else {
        return Ok(set_top_entry(yaml, "guidelines", Some(&format!("guidelines: [{id}]")), AFTER));
    };
    let lines: Vec<&str> = entry.lines().collect();
    if let [one] = lines.as_slice() {
        let mut items = flow_items(one).ok_or("its `guidelines:` is written in a form with comments or other text")?;
        if items.iter().any(|i| i == id) {
            return Err("it already links this guideline".into());
        }
        items.push(id.to_string());
        return Ok(set_top_entry(yaml, "guidelines", Some(&format!("guidelines: [{}]", items.join(", "))), AFTER));
    }
    // Block form: `guidelines:` then `  - id` lines, nothing else.
    let head = lines[0].trim_end();
    if head != "guidelines:" {
        return Err("its `guidelines:` is written in a form Hangar does not edit".into());
    }
    let mut ids = Vec::new();
    for l in &lines[1..] {
        let item = l.trim_start().strip_prefix("- ").map(str::trim).filter(|i| crate::slug::validate(i).is_ok());
        ids.push(item.ok_or("its `guidelines:` list holds something other than plain ids")?.to_string());
    }
    if ids.iter().any(|i| i == id) {
        return Err("it already links this guideline".into());
    }
    let indent: String = lines[1].chars().take_while(|c| c.is_whitespace()).collect();
    let new = format!("{entry}\n{indent}- {id}");
    Ok(set_top_entry(yaml, "guidelines", Some(&new), AFTER))
}

/// Whether Hangar may write `rel`, a path from the home's root: a shared guideline, or an automation's own file or guideline.
pub fn home_file_ok(rel: &str) -> Result<(), String> {
    let ok_id = |s: &str| crate::slug::validate(s).is_ok();
    let md = |n: &str| n.strip_suffix(".md").is_some_and(ok_id);
    let parts: Vec<&str> = rel.split('/').collect();
    let ok = match parts.as_slice() {
        ["guidelines", n] => md(n),
        ["automations", a, "automation.yaml"] => ok_id(a),
        ["automations", a, "guidelines", n] => ok_id(a) && md(n),
        _ => false,
    };
    if ok { Ok(()) } else { Err(format!("`{rel}` is not a file a shared guideline may change")) }
}

#[cfg(test)]
mod tests;
