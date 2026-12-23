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

/// A countdown's life, as one value the engine and the pages read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// No notification has reached the owner yet.
    Awaiting,
    /// Counting.
    Running,
    /// Not counting: quiet hours, away time or everything paused. The time left is kept.
    Paused,
    /// The time is up and the send is being made.
    Firing,
    /// Over: sent, stopped, approved or rejected by hand, ended for a reason, or undone.
    Over,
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
        let ok = DraftText { automation: "a", target: None, subject: None, body: "hi", recipients: &["team@example.org".to_string()] };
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
}
