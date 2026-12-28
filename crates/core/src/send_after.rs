//! Send unless you stop it (#75): the pure rules of the step between approving every draft and autopilot.
//!
//! For an action the owner trusts, a draft is shown to them and goes out after a set delay unless they stop it.
//! The policy stays `approve`: a countdown is only ever an overlay on an ordinary waiting draft, so everything
//! that holds a draft back as it is (a hold, a flag, a contract, a new recipient) already applies, and a
//! countdown that cannot go on leaves a plain waiting draft behind. The file says which actions have one:
//!
//! ```yaml
//! permissions: { team-note: approve }
//! send_after:
//!   team-note:
//!     delay: 30m                 # the countdown, from when a notification reached you
//!     contract:                  # what may go this way at all; anything else waits for you
//!       to: ["team@example.org"]
//!       max_chars: 600
//! ```
//!
//! Nothing here decides anything about a draft: [`offer`] says whether the owner's record earns the step and builds
//! its contract from what was used, [`SendAfterSpec::outside`] says what a draft breaks of it, and the edit
//! functions write (or take back) exactly one thing in the automation's file: its `send_after:` entry.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::autopilot::{AutopilotSpec, Streak};
use crate::contract::{ContractSpec, DraftText};

/// The facet of a suggestion to turn it on: `send_after.<action id>`.
pub const FACET: &str = "send_after.";
/// Unchanged approvals in a row before it is offered: fewer than autopilot asks for, since the owner still sees every draft.
pub const DEFAULT_AFTER: usize = 5;
/// The record must span at least this many days.
pub const MIN_DAYS: i64 = 3;
/// The delay offered (30 minutes).
pub const DEFAULT_DELAY_SECS: u64 = 1800;
/// The shortest delay: a countdown the owner cannot react to is not one.
pub const MIN_DELAY_SECS: u64 = 60;
/// The longest delay.
pub const MAX_DELAY_SECS: u64 = 86_400;
/// How a suggestion's `reason` starts when Hangar switched the step back.
pub const REVERTED: &str = "Switched back to approve: ";
/// What a draft in its countdown carries as its outcome while it counts.
pub const NOTE: &str = "Send unless you stop it: it sends when its countdown ends.";

fn default_delay() -> u64 {
    DEFAULT_DELAY_SECS
}

fn read_delay<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let v = crate::yaml::Value::deserialize(d)?;
    crate::limits::parse_duration(&v).map_err(serde::de::Error::custom)
}

fn write_delay<S: serde::Serializer>(secs: &u64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&crate::limits::duration_text(*secs))
}

/// One action's delayed send in an automation's file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendAfterSpec {
    /// How long a draft waits, counted from when a notification reached the owner (`30m`, `1h`, or seconds).
    #[serde(default = "default_delay", rename = "delay", deserialize_with = "read_delay", serialize_with = "write_delay")]
    pub delay_secs: u64,
    /// What may go this way at all; a draft that breaks it waits for the owner.
    #[serde(default)]
    pub contract: ContractSpec,
    /// Whether a draft may reply in a thread or to a message the run named. Off unless every draft in the record did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replies: bool,
}

impl SendAfterSpec {
    /// Problems with the entry itself.
    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        if !(MIN_DELAY_SECS..=MAX_DELAY_SECS).contains(&self.delay_secs) {
            p.push(format!(
                "delay: {} must be between {} and {}",
                crate::limits::duration_text(self.delay_secs),
                crate::limits::duration_text(MIN_DELAY_SECS),
                crate::limits::duration_text(MAX_DELAY_SECS)
            ));
        }
        p.extend(self.contract.validate().into_iter().map(|m| format!("send_after {m}")));
        p
    }

    /// The same rules as an autopilot's (what the record used, and nothing wider).
    fn rules(&self) -> AutopilotSpec {
        AutopilotSpec { undo_secs: 60, contract: self.contract.clone(), replies: self.replies }
    }

    /// What `d` breaks of the contract: it then waits for the owner. `pinned`: the draft replies in a thread or to a
    /// message the run named.
    pub fn outside(&self, d: &DraftText<'_>, pinned: bool) -> Vec<String> {
        self.rules().outside(d, pinned)
    }

    /// The entry in words, one rule each.
    pub fn describe(&self) -> Vec<String> {
        self.rules().describe()
    }

    /// The delay in words (`30 min`).
    pub fn delay_words(&self) -> String {
        crate::limits::duration_words(self.delay_secs)
    }

    /// The entry as one line of JSON: a suggestion's `to`.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// An entry from a suggestion's `to`.
    pub fn from_json(s: &str) -> Option<Self> {
        serde_json::from_str(s).ok()
    }
}

/// What is offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub spec: SendAfterSpec,
    /// Drafts approved unchanged, newest first (ids).
    pub drafts: Vec<String>,
    pub count: usize,
    pub days: i64,
    pub first: DateTime<Utc>,
    pub last: DateTime<Utc>,
}

/// The offer a streak earns, or why not. The contract is built exactly as an autopilot's is.
pub fn offer(s: &Streak, after: usize) -> Result<Offer, String> {
    let o = crate::autopilot::offer_with(s, after, MIN_DAYS)?;
    let spec = SendAfterSpec { delay_secs: DEFAULT_DELAY_SECS, contract: o.spec.contract, replies: o.spec.replies };
    if let Some(p) = spec.validate().into_iter().next() {
        return Err(p);
    }
    Ok(Offer { spec, drafts: o.drafts, count: o.count, days: o.days, first: o.first, last: o.last })
}

// ---- editing the automation's file -----------------------------------------------

/// The `send_after:` entry of `action` in an automation file's text.
pub fn entry_in(src: &str, action: &str) -> Option<SendAfterSpec> {
    crate::yaml::from_str::<crate::spec::automation::AutomationSpec>(src).ok()?.send_after.get(action).cloned()
}

fn entry_lines(action: &str, spec: &SendAfterSpec) -> Vec<String> {
    let mut v = vec![format!("  {action}:"), format!("    delay: {}", crate::limits::duration_text(spec.delay_secs))];
    if spec.replies {
        v.push("    replies: true".into());
    }
    v.extend(crate::autopilot::contract_lines(&spec.contract));
    v
}

/// Add `send_after: <action>:` (after `autopilot:` or `permissions:` when the file has no `send_after:` yet). Refused
/// when the action has an entry already or the block is not written in block form.
pub fn add_entry(src: &str, action: &str, spec: &SendAfterSpec) -> Result<String, String> {
    crate::autopilot::add_lines(src, "send_after", action, entry_lines(action, spec), &["autopilot", "permissions"])
}

/// The `delay` key of the flow map on `line` (`  action: { delay: 30m, ... }`): where its value starts and ends. Only a
/// key counts: after `{` or `,`, outside quotes and comments. A `delay:` in a comment, a quoted string or inside
/// another key's name (`x_delay:`) is not it. `None` when there is none, or the map does not close on this line.
fn flow_delay_value(line: &str) -> Option<(usize, usize)> {
    let b = line.as_bytes();
    let (mut quote, mut last, mut depth, mut i) = (None::<u8>, 0u8, 0i32, 0usize);
    let mut found = None;
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            if c == q {
                quote = None;
                last = c;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' | b'\'' => quote = Some(c),
            b'#' if i == 0 || b[i - 1] == b' ' => break,
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b'd' if found.is_none() && matches!(last, b'{' | b',') && line[i..].starts_with("delay") => {
                let after = i + "delay".len();
                let rest = line[after..].trim_start();
                if rest.starts_with(':') {
                    let colon = after + (line[after..].len() - rest.len());
                    let vs = colon + 1 + (line[colon + 1..].len() - line[colon + 1..].trim_start().len());
                    let value = &line[vs..];
                    let end = match value.as_bytes().first() {
                        Some(&q) if q == b'"' || q == b'\'' => value[1..].find(q as char).map_or(value.len(), |e| e + 2),
                        _ => value.find([',', '}']).unwrap_or(value.len()),
                    };
                    let token = value[..end].trim_end();
                    found = Some((vs, vs + token.len()));
                }
            }
            _ => {}
        }
        if c != b' ' {
            last = c;
        }
        i += 1;
    }
    if depth == 0 { found } else { None }
}

/// `src` with the `delay:` of `action`'s entry set to `secs`, and nothing else touched: the entry keeps its place, its
/// comments and every other key (a regenerated entry could drop what Hangar does not write). Works on an entry written
/// as lines or as one inline map on one line; any other shape, or one with no `delay` key, is refused (the caller edits it
/// by hand). The caller checks the result by parsing it again.
pub fn set_delay(src: &str, action: &str, secs: u64) -> Result<String, String> {
    let value = crate::limits::duration_text(secs);
    let mut lines: Vec<String> = src.lines().map(String::from).collect();
    let start = lines
        .iter()
        .position(|l| l.strip_prefix("send_after").is_some_and(|r| r.starts_with(':')))
        .ok_or("there is no `send_after:` entry")?;
    let mut end = start + 1;
    while end < lines.len() && (lines[end].starts_with(' ') || lines[end].starts_with('\t') || lines[end].trim().is_empty()) {
        end += 1;
    }
    if let Some(why) = crate::autopilot::indent_problem(&lines, start, end, "send_after") {
        return Err(why);
    }
    let head = format!("  {action}:");
    let at = (start + 1..end).find(|&i| lines[i].starts_with(&head)).ok_or_else(|| format!("`send_after:` has no entry for `{action}`"))?;
    let rest = lines[at][head.len()..].trim_start();
    if rest.starts_with('{') {
        let (vs, ve) = flow_delay_value(&lines[at]).ok_or("the entry is a map that is not on one line, or has no `delay:` key")?;
        lines[at] = format!("{}{value}{}", &lines[at][..vs], &lines[at][ve..]);
    } else if rest.is_empty() || rest.starts_with('#') {
        // Written as lines: the children share one indentation, which is where `delay:` is looked for and added.
        let child = (at + 1..end).find(|&i| !lines[i].trim().is_empty() && !lines[i].trim_start().starts_with('#'));
        let Some(first) = child else { return Err("the entry has no keys".into()) };
        let indent = lines[first].len() - lines[first].trim_start().len();
        if indent <= 2 {
            return Err("the entry's keys are not indented under it".into());
        }
        let pad = " ".repeat(indent);
        let mut stop = first;
        while stop < end && (lines[stop].trim().is_empty() || lines[stop].len() - lines[stop].trim_start().len() >= indent) {
            stop += 1;
        }
        match (first..stop).find(|&i| lines[i].starts_with(&format!("{pad}delay:"))) {
            Some(i) => {
                let comment = lines[i].find(" #").map(|c| lines[i][c..].to_string()).unwrap_or_default();
                lines[i] = format!("{pad}delay: {value}{comment}");
            }
            None => lines.insert(first, format!("{pad}delay: {value}")),
        }
    } else {
        return Err("the entry is written in a form Hangar does not edit".into());
    }
    let mut out = lines.join("\n");
    if src.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// Whether an action's send can be taken back: an agent action that sends and waits out an undo window.
pub fn has_undo_window(a: &crate::spec::action::ActionSpec) -> bool {
    matches!(&a.kind, crate::spec::action::ActionKind::Agent { send: Some(_), undo_secs, .. } if *undo_secs > 0)
}

/// Why an action may never be sent by a countdown, from its definition alone (and not from whether an entry exists):
/// it must be a send an owner can take back, and one the owner's own rules allow to go unattended.
pub fn action_barred(a: &crate::spec::action::ActionSpec, connector: Option<&crate::spec::connector::ConnectorSpec>) -> Option<String> {
    use crate::spec::action::ActionKind;
    if a.never_auto {
        return Some("its action says never_auto: true".into());
    }
    if a.review_alone {
        return Some("its action says review_alone: true".into());
    }
    if crate::batch::send_is_irreversible(a, connector) {
        return Some("its action sends with a destructive tool of its connector".into());
    }
    match &a.kind {
        ActionKind::Manual => Some("its action is carried out by hand".into()),
        ActionKind::Agent { send: None, .. } => Some("its action can only create a draft in an outbox".into()),
        ActionKind::Agent { undo_secs, .. } if *undo_secs > 0 => None,
        // A page write is decided and written by Hangar, one at a time (#90): never after a countdown nobody stopped.
        ActionKind::Page { .. } => Some("its action keeps a page, which is only ever written once you approve it".into()),
        // A send nobody can take back is never sent after a countdown nobody pressed Stop on.
        _ => Some("its action has no undo window".into()),
    }
}

/// Remove `action`'s entry, and `send_after:` itself when nothing is left in it.
pub fn remove_entry(src: &str, action: &str) -> Result<String, String> {
    crate::autopilot::remove_lines(src, "send_after", action)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "name: D\npermissions: { default: approve }\n";

    fn spec() -> SendAfterSpec {
        SendAfterSpec {
            delay_secs: 1800,
            contract: ContractSpec { to: vec!["team@example.org".into()], max_chars: Some(600), ..Default::default() },
            replies: true,
        }
    }

    #[test]
    fn the_delay_reads_as_a_duration_or_seconds_and_writes_as_a_duration() {
        let a: SendAfterSpec = crate::yaml::from_str("delay: 1h30m").expect("spec");
        assert_eq!(a.delay_secs, 5400);
        let b: SendAfterSpec = crate::yaml::from_str("delay: 600").expect("spec");
        assert_eq!(b.delay_secs, 600);
        assert_eq!(crate::yaml::from_str::<SendAfterSpec>("{}").expect("spec").delay_secs, DEFAULT_DELAY_SECS);
        assert!(crate::yaml::from_str::<SendAfterSpec>("delay: soon").is_err());
        assert!(spec().to_json().contains("\"delay\":\"30m\""));
        assert_eq!(SendAfterSpec::from_json(&spec().to_json()), Some(spec()));
        assert_eq!(SendAfterSpec::from_json("nope"), None);
        assert_eq!(spec().delay_words(), "30 min");
    }

    #[test]
    fn a_delay_outside_its_range_is_a_problem() {
        assert!(spec().validate().is_empty());
        let short = SendAfterSpec { delay_secs: 30, ..spec() };
        assert!(short.validate().iter().any(|m| m.starts_with("delay: 30s")), "{:?}", short.validate());
        let long = SendAfterSpec { delay_secs: MAX_DELAY_SECS + 1, ..spec() };
        assert_eq!(long.validate().len(), 1);
        let bad = SendAfterSpec { contract: ContractSpec { max_chars: Some(0), ..Default::default() }, ..spec() };
        assert!(bad.validate().iter().any(|m| m.starts_with("send_after ")), "{:?}", bad.validate());
    }

    #[test]
    fn what_goes_this_way_is_only_what_the_record_used() {
        let s = spec();
        let ok = DraftText {
            automation: "a",
            target: None,
            subject: None,
            body: "hi",
            recipients: &["team@example.org".to_string()],
            page: None,
        };
        assert!(s.outside(&ok, true).is_empty());
        let new = DraftText { recipients: &["other@example.org".to_string()], ..ok };
        assert!(!s.outside(&new, false).is_empty());
        let reply = SendAfterSpec { replies: false, ..spec() };
        assert!(reply.outside(&ok, true).iter().any(|m| m.contains("replying")));
        assert!(s.describe().iter().any(|l| l.contains("thread")));
    }

    #[test]
    fn the_file_is_edited_in_place_and_back() {
        let on = add_entry(FILE, "note", &spec()).expect("added");
        assert_eq!(entry_in(&on, "note"), Some(spec()));
        assert!(on.contains("send_after:\n  note:\n    delay: 30m\n    replies: true\n    contract:\n"), "{on}");
        assert!(add_entry(&on, "note", &spec()).is_err(), "one entry per action");
        let two = add_entry(&on, "other", &SendAfterSpec { replies: false, ..spec() }).expect("second");
        assert!(entry_in(&two, "other").is_some() && entry_in(&two, "note").is_some());
        let one = remove_entry(&two, "other").expect("removed");
        assert!(entry_in(&one, "other").is_none() && entry_in(&one, "note").is_some());
        let off = remove_entry(&one, "note").expect("removed");
        assert_eq!(off, FILE);
        assert!(remove_entry(&off, "note").is_err());
        // After an autopilot block when the file has one.
        let both = add_entry("name: D\nautopilot:\n  x:\n    undo_secs: 60\npermissions: { x: auto }\n", "note", &spec()).expect("added");
        assert!(both.find("send_after:").expect("there") > both.find("autopilot:").expect("there"));
        assert!(add_entry("name: D\nsend_after: { note: {} }\n", "x", &spec()).is_err(), "flow form is not edited");
    }

    #[test]
    fn an_entry_keeps_its_only_for_when_written() {
        let s = SendAfterSpec { contract: ContractSpec { only_for: vec!["digest".into()], ..spec().contract }, ..spec() };
        let on = add_entry(FILE, "note", &s).expect("added");
        assert!(on.contains("only_for: [digest]") || on.contains("only_for:"), "{on}");
        assert_eq!(entry_in(&on, "note"), Some(s), "what limits the entry to an automation is not dropped by writing it");
    }

    #[test]
    fn a_delay_is_changed_on_its_own_line_and_nothing_else_moves() {
        let block = "name: D\nsend_after:\n  # kept since March\n  note:\n    contract:\n      max_chars: 100 # short\n    delay: 30m # half an hour\n    replies: true\npermissions: { default: approve }\n";
        let out = set_delay(block, "note", 3600).expect("changed");
        assert_eq!(out, block.replace("delay: 30m", "delay: 1h"), "one line changed, its comment kept");
        assert_eq!(entry_in(&out, "note").map(|e| e.delay_secs), Some(3600));
        // A key the entry did not write is added where the entry starts.
        let none = "name: D\nsend_after:\n  note:\n    replies: true\n";
        assert_eq!(set_delay(none, "note", 600).expect("added"), "name: D\nsend_after:\n  note:\n    delay: 10m\n    replies: true\n");
        // An entry written as one inline map keeps its other keys.
        let inline = "name: D\nsend_after:\n  a: { delay: 30m, contract: { max_chars: 9 } }\n  note: { replies: true, delay: 30m }\n";
        let out = set_delay(inline, "note", 7200).expect("changed");
        assert_eq!(out, inline.replace("replies: true, delay: 30m }", "replies: true, delay: 2h }"));
        assert!(set_delay(inline, "other", 600).is_err() && set_delay("name: D\n", "note", 600).is_err());
    }

    #[test]
    fn only_a_send_that_can_be_taken_back_may_count_down() {
        let agent = |extra: &str| -> crate::spec::action::ActionSpec {
            crate::yaml::from_str(&format!("name: R\ntype: agent\nconnector: g\nsend: mcp__g__reply\ninstructions: x\n{extra}"))
                .expect("action")
        };
        let g: crate::spec::connector::ConnectorSpec =
            crate::yaml::from_str("name: G\nlevels:\n  write: [mcp__g__reply]\n").expect("connector");
        let (none, some) = (None, Some(&g));
        assert!(action_barred(&agent("undo_secs: 30\n"), none).is_some(), "an unknown connector cannot be told to be safe");
        assert!(action_barred(&agent("undo_secs: 30\n"), some).is_none());
        assert!(has_undo_window(&agent("undo_secs: 30\n")) && !has_undo_window(&agent("undo_secs: 0\n")));
        assert!(action_barred(&agent("undo_secs: 0\n"), some).is_some_and(|w| w.contains("no undo window")));
        assert!(action_barred(&agent("undo_secs: 30\nnever_auto: true\n"), some).is_some());
        assert!(action_barred(&agent("undo_secs: 30\nreview_alone: true\n"), some).is_some());
        let command: crate::spec::action::ActionSpec =
            crate::yaml::from_str("name: C\ntype: command\ncommand: [\"echo\"]\n").expect("action");
        assert!(action_barred(&command, None).is_some_and(|w| w.contains("no undo window")), "a command cannot be taken back");
        let manual: crate::spec::action::ActionSpec = crate::yaml::from_str("name: M\ntype: manual\n").expect("action");
        assert!(action_barred(&manual, None).is_some());
    }

    #[test]
    fn only_the_delay_key_is_edited_whatever_else_says_delay() {
        let head = |entry: &str| format!("name: D\nsend_after:\n  note: {entry}\n");
        // A comment, a quoted string and another key's name that contain `delay:` are not the key.
        let commented = head("{ replies: true, delay: 30m } # was delay: 10m");
        assert_eq!(set_delay(&commented, "note", 3600).expect("edited"), commented.replace("delay: 30m }", "delay: 1h }"));
        let quoted = head(r#"{ contract: { to: ["delay: x"] }, delay: 30m }"#);
        let out = set_delay(&quoted, "note", 3600).expect("edited");
        assert_eq!(out, quoted.replace("delay: 30m }", "delay: 1h }"));
        assert_eq!(entry_in(&out, "note").map(|e| e.delay_secs), Some(3600));
        let other_key = head("{ replies: true, x_delay: 5, delay: 30m }");
        assert_eq!(set_delay(&other_key, "note", 600).expect("edited"), other_key.replace("delay: 30m }", "delay: 10m }"));
        // No `delay` key at all (only in a comment, or none): refused, not edited somewhere else.
        assert!(set_delay(&head("{ replies: true } # delay: 30m"), "note", 600).is_err());
        assert!(set_delay(&head("{ replies: true }"), "note", 600).is_err());
        // A map over several lines is not edited.
        assert!(set_delay("name: D\nsend_after:\n  note: {\n    delay: 30m }\n", "note", 600).is_err());
        // A block entry whose keys are not at four spaces is edited where they are, or the new key goes there.
        let deep = "name: D\nsend_after:\n  note:\n      delay: 30m\n      replies: true\n";
        assert_eq!(set_delay(deep, "note", 600).expect("edited"), deep.replace("delay: 30m", "delay: 10m"));
        let none = "name: D\nsend_after:\n  note:\n      replies: true\n";
        assert_eq!(set_delay(none, "note", 600).expect("added"), "name: D\nsend_after:\n  note:\n      delay: 10m\n      replies: true\n");
        // A `delay:` deeper than the entry's own keys is not the entry's.
        let nested = "name: D\nsend_after:\n  note:\n    contract:\n      max_chars: 9\n    replies: true\n";
        assert!(set_delay(nested, "note", 600).expect("added").contains("\n    delay: 10m\n"));
        // Shapes that are not an entry written as lines or one inline map are refused rather than guessed at.
        assert!(set_delay("name: D\nsend_after:\n  note:\n  other: {}\n", "note", 600).is_err(), "keys not under the entry");
        assert!(set_delay("name: D\nsend_after:\n  note:\n", "note", 600).is_err(), "an entry with no keys");
        assert!(set_delay("name: D\nsend_after:\n  note: 5\n", "note", 600).is_err(), "a scalar");
    }

    #[test]
    fn a_send_after_block_indented_other_than_two_spaces_is_refused_not_broken() {
        let wide = "name: D\nsend_after:\n    other:\n        delay: 30m\n";
        assert!(add_entry(wide, "note", &spec()).is_err_and(|e| e.contains("indented") && e.contains("by hand")));
        assert!(remove_entry(wide, "other").is_err_and(|e| e.contains("indented")));
        assert!(set_delay(wide, "other", 600).is_err_and(|e| e.contains("indented")));
    }

    #[test]
    fn a_page_action_is_never_sent_after_a_countdown() {
        let a: crate::spec::action::ActionSpec = crate::yaml::from_str(
            "name: N\ntype: page\nprovider: notion\nconnector: n\ncontract: { parents: ['1f2e3d4c5b6a47989a0b1c2d3e4f5a6b'] }",
        )
        .expect("action");
        let c: crate::spec::connector::ConnectorSpec = crate::yaml::from_str("name: C\nlevels:\n  read: [x]\n").expect("connector");
        assert!(action_barred(&a, Some(&c)).is_some_and(|w| w.contains("only ever written once you approve it")));
    }
}
