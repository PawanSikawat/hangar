//! Earned autopilot (#44): the pure rules.
//!
//! When the owner has approved one action's drafts from one automation, with
//! no edit, again and again, Hangar offers to let that kind of draft go on
//! its own. Nothing here decides anything: [`streak`] counts what the owner
//! really decided, [`offer`] says whether the record is long enough and builds
//! the narrow contract from what was actually used, and the edit functions
//! write (or take back) exactly two things in the automation's file: the
//! action's policy and its `autopilot:` entry.
//!
//! ```yaml
//! permissions: { team-note: auto }
//! autopilot:
//!   team-note:
//!     undo_secs: 600            # each auto-sent draft waits this long, and Undo works
//!     contract:                 # what may go on its own; anything else waits for you
//!       to: ["team@example.org"]
//!       links: ["github.com"]
//!       max_chars: 600
//! ```

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::contract::{ContractSpec, DraftText, links};
use crate::enums::Policy;

/// The facet of an action's autopilot suggestion: `autopilot.<action id>`.
pub const FACET: &str = "autopilot.";
/// Consecutive unchanged approvals before it is offered, by default.
pub const DEFAULT_AFTER: usize = 10;
/// The range the owner may configure (`analyse: { autopilot_after }`).
pub const AFTER_RANGE: std::ops::RangeInclusive<u32> = 5..=100;
/// The record must span at least this many days.
pub const MIN_DAYS: i64 = 7;
/// The undo window offered, in seconds (10 minutes).
pub const DEFAULT_UNDO_SECS: u64 = 600;
/// The longest undo window (the same as an action's `undo_secs`).
pub const MAX_UNDO_SECS: u64 = 3600;
/// A length cap is the longest body seen, rounded up to this many characters.
pub const CHARS_STEP: usize = 50;
/// How far back the owner's decisions are read, in days.
pub const WINDOW_DAYS: i64 = 90;
/// The most drafts one record is built from.
pub const MAX_RECORD: usize = 200;
/// How a suggestion's `reason` starts when Hangar switched the autopilot back.
pub const REVERTED: &str = "Switched back to approve: ";

fn default_undo() -> u64 {
    DEFAULT_UNDO_SECS
}

/// One action's autopilot in an automation's file: how long a draft waits
/// before it goes (Undo works meanwhile), and what may go on its own at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutopilotSpec {
    #[serde(default = "default_undo")]
    pub undo_secs: u64,
    #[serde(default)]
    pub contract: ContractSpec,
    /// Whether a draft may reply in a thread or to a message the run named
    /// (its `delivery` pins one). Off unless every kind of draft in the record did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replies: bool,
}

impl AutopilotSpec {
    /// Problems with the entry itself.
    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        if self.undo_secs == 0 || self.undo_secs > MAX_UNDO_SECS {
            p.push(format!(
                "undo_secs: {} must be between 1 and {MAX_UNDO_SECS} seconds: an automatic send always has an undo window",
                self.undo_secs
            ));
        }
        p.extend(self.contract.validate().into_iter().map(|m| format!("autopilot {m}")));
        p
    }

    /// What `d` breaks of the autopilot's contract: it then waits for the owner.
    /// A contract's empty `to` or `targets` would mean "anyone"; here an empty
    /// list means none was ever used, so a draft that names one waits. `pinned`:
    /// the draft replies in a thread or to a message the run named.
    pub fn outside(&self, d: &DraftText<'_>, pinned: bool) -> Vec<String> {
        let mut out = self.contract.violations(d);
        if self.contract.to.is_empty() && !d.recipients.is_empty() {
            out.push("recipients (the approved drafts named none)".into());
        }
        if self.contract.targets.is_empty() && d.target.is_some_and(|t| !t.trim().is_empty()) {
            out.push("target (the approved drafts named none)".into());
        }
        if pinned && !self.replies {
            out.push("replying in a thread or to a message (the approved drafts did not)".into());
        }
        out
    }

    /// The autopilot in words, one rule each: the contract's, and what it
    /// leaves out, so the owner reads the whole of it.
    pub fn describe(&self) -> Vec<String> {
        let mut v = self.contract.describe();
        if self.contract.to.is_empty() {
            v.push("no recipients".into());
        }
        if self.contract.targets.is_empty() {
            v.push("no target".into());
        }
        v.push(if self.replies { "may reply in a thread".into() } else { "no replies in a thread".into() });
        v
    }

    /// The entry as one line of JSON: a suggestion's `to`.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// An entry from a suggestion's `to`.
    pub fn from_json(s: &str) -> Option<Self> {
        serde_json::from_str(s).ok()
    }

    /// The undo window in words (`10 minutes`).
    pub fn window_words(&self) -> String {
        let s = self.undo_secs;
        if s % 60 == 0 { format!("{} minute{}", s / 60, if s == 60 { "" } else { "s" }) } else { format!("{s} seconds") }
    }
}

/// What one of the owner's decisions on a draft counts as, newest first.
#[derive(Debug, Clone)]
pub enum Step {
    /// Says nothing about the owner's trust: an eval, a shadow run, a re-run,
    /// a draft nobody decided, a send that failed, an automatic send.
    Skip,
    /// Ends the record: an edit, a rejection, an undo, a flagged or held case,
    /// a changed text.
    Break(String),
    /// Approved exactly as drafted, and sent.
    Clean(Box<Row>),
}

/// One approved-as-drafted decision.
#[derive(Debug, Clone)]
pub struct Row {
    pub draft_id: String,
    pub run_id: String,
    pub created_at: DateTime<Utc>,
    pub decided_at: DateTime<Utc>,
    /// What produced it (model, linked skills and guidelines); `None` when unknown.
    pub print: Option<String>,
    pub target: Option<String>,
    pub subject: Option<String>,
    pub body: String,
    pub recipients: Vec<String>,
    /// It replied in a thread or to a message the run named.
    pub pinned: bool,
}

impl Row {
    fn text(&self) -> DraftText<'_> {
        DraftText {
            automation: "",
            target: self.target.as_deref(),
            subject: self.subject.as_deref(),
            body: &self.body,
            recipients: &self.recipients,
            page: None,
        }
    }
}

/// The unbroken run of clean decisions that ends now, and what ended it.
#[derive(Debug, Clone, Default)]
pub struct Streak {
    /// Newest first.
    pub rows: Vec<Row>,
    pub ended_by: Option<String>,
}

/// Walk `steps` (newest first) while they are clean decisions made under
/// `print`. The first break ends the record, and so does a draft made under
/// another print (a changed model, skill or guideline: it no longer describes
/// what will send) or under an unknown one.
pub fn streak(steps: impl IntoIterator<Item = Step>, print: &str) -> Streak {
    let mut out = Streak::default();
    for s in steps {
        match s {
            Step::Skip => {}
            Step::Break(why) => {
                out.ended_by = Some(why);
                break;
            }
            Step::Clean(r) if r.print.as_deref() != Some(print) => {
                out.ended_by = Some("the model, a skill or a guideline changed since".into());
                break;
            }
            Step::Clean(r) => {
                out.rows.push(*r);
                if out.rows.len() >= MAX_RECORD {
                    break;
                }
            }
        }
    }
    out
}

/// What is offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub spec: AutopilotSpec,
    /// Drafts approved unchanged, newest first (ids).
    pub drafts: Vec<String>,
    pub count: usize,
    /// Whole days from the oldest draft to the newest decision.
    pub days: i64,
    pub first: DateTime<Utc>,
    pub last: DateTime<Utc>,
}

/// The offer a streak earns, or why not. `after`: drafts needed.
pub fn offer(s: &Streak, after: usize) -> Result<Offer, String> {
    offer_with(s, after, MIN_DAYS)
}

/// [`offer`] for a record that must span `min_days` (the delayed send, #75, asks for less).
pub fn offer_with(s: &Streak, after: usize, min_days: i64) -> Result<Offer, String> {
    let (Some(newest), Some(oldest)) = (s.rows.first(), s.rows.last()) else { return Err("nothing approved yet".into()) };
    if s.rows.len() < after {
        return Err(format!("{} approved unchanged, {after} needed", s.rows.len()));
    }
    let days = (newest.decided_at - oldest.created_at).num_days();
    if days < min_days {
        return Err(format!("the record spans {days} days, {min_days} needed"));
    }
    let spec = AutopilotSpec { undo_secs: DEFAULT_UNDO_SECS, contract: contract_from(&s.rows)?, replies: s.rows.iter().all(|r| r.pinned) };
    if let Some(p) = spec.validate().into_iter().next() {
        return Err(p);
    }
    // The real check, on every draft of the record: it must let all of them through.
    if let Some(r) = s.rows.iter().find(|r| !spec.outside(&r.text(), r.pinned).is_empty()) {
        return Err(format!("its own contract would not let draft {} through", r.draft_id));
    }
    Ok(Offer {
        spec,
        drafts: s.rows.iter().map(|r| r.draft_id.clone()).collect(),
        count: s.rows.len(),
        days,
        first: oldest.created_at,
        last: newest.decided_at,
    })
}

/// A contract of exactly what the record used and nothing wider: the
/// recipients, the targets, the hosts linked (none at all when none were) and
/// a length cap at the longest body seen, rounded up to [`CHARS_STEP`].
pub fn contract_from(rows: &[Row]) -> Result<ContractSpec, String> {
    let to: BTreeSet<String> = rows.iter().flat_map(|r| r.recipients.iter().map(|a| a.trim().to_string())).collect();
    let targets: BTreeSet<String> =
        rows.iter().filter_map(|r| r.target.as_deref().map(|t| t.trim().to_string())).filter(|t| !t.is_empty()).collect();
    if targets.iter().chain(&to).any(|t| t.contains('*')) {
        return Err("a target or recipient holds `*`, which a contract would read as a wildcard".into());
    }
    let mut hosts = BTreeSet::new();
    for r in rows {
        for text in [r.target.as_deref().unwrap_or_default(), r.subject.as_deref().unwrap_or_default(), &r.body] {
            for l in links(text) {
                if !matches!(l.scheme.as_str(), "http" | "https" | "") || l.host.is_empty() {
                    return Err("a draft linked something other than a web page".into());
                }
                if l.host.contains('*') {
                    return Err("a link host holds `*`, which a contract would read as a wildcard".into());
                }
                hosts.insert(l.host.to_ascii_lowercase());
            }
        }
    }
    let longest = rows.iter().map(|r| r.body.chars().count()).max().unwrap_or(0);
    Ok(ContractSpec {
        to: to.into_iter().collect(),
        targets: targets.into_iter().collect(),
        links: Some(hosts.into_iter().collect()),
        max_chars: Some(longest.div_ceil(CHARS_STEP).max(1) * CHARS_STEP),
        ..Default::default()
    })
}

// ---- editing the automation's file -----------------------------------------------

/// The `autopilot:` entry of `action` in an automation file's text.
pub fn entry_in(src: &str, action: &str) -> Option<AutopilotSpec> {
    crate::yaml::from_str::<crate::spec::automation::AutomationSpec>(src).ok()?.autopilot.get(action).cloned()
}

/// The policy `permissions:` gives `action` in an automation file's text.
pub fn policy_in(src: &str, action: &str) -> Option<Policy> {
    crate::yaml::from_str::<crate::spec::automation::AutomationSpec>(src).ok().map(|s| s.permissions.policy_for(action))
}

/// `permissions:` with `action: <policy>`, nothing else changed.
pub fn set_policy(src: &str, action: &str, policy: Policy) -> Result<String, String> {
    if src.lines().any(|l| l.starts_with("permissions:")) {
        crate::tag_edit::set_entry_key(src, "permissions", action, policy.as_str())
    } else {
        let entry = format!("permissions:\n  {action}: {}", policy.as_str());
        Ok(crate::tag_edit::set_top_entry(src, "permissions", Some(&entry), &["name"]))
    }
}

fn list(items: &[String]) -> String {
    format!("[{}]", items.iter().map(|i| crate::yaml::quote(i)).collect::<Vec<_>>().join(", "))
}

/// The entry's lines, indented as a child of `autopilot:`.
fn entry_lines(action: &str, spec: &AutopilotSpec) -> Vec<String> {
    let mut v = vec![format!("  {action}:"), format!("    undo_secs: {}", spec.undo_secs)];
    if spec.replies {
        v.push("    replies: true".into());
    }
    v.extend(contract_lines(&spec.contract));
    v
}

/// A contract as the lines of a `contract:` block, indented as a child of an entry (none when it has no rule).
pub(crate) fn contract_lines(c: &ContractSpec) -> Vec<String> {
    let mut rules = Vec::new();
    if !c.to.is_empty() {
        rules.push(format!("      to: {}", list(&c.to)));
    }
    if !c.targets.is_empty() {
        rules.push(format!("      targets: {}", list(&c.targets)));
    }
    if let Some(l) = &c.links {
        rules.push(format!("      links: {}", list(l)));
    }
    if let Some(m) = c.max_chars {
        rules.push(format!("      max_chars: {m}"));
    }
    if !c.must_contain.is_empty() {
        rules.push(format!("      must_contain: {}", list(&c.must_contain)));
    }
    if !c.must_not_contain.is_empty() {
        rules.push(format!("      must_not_contain: {}", list(&c.must_not_contain)));
    }
    if !c.only_for.is_empty() {
        rules.push(format!("      only_for: {}", list(&c.only_for)));
    }
    let mut v = Vec::new();
    if !rules.is_empty() {
        v.push("    contract:".to_string());
        v.extend(rules);
    }
    v
}

/// Whether a line belongs to the value of the entry above it.
fn continues(line: &str) -> bool {
    line.starts_with(' ') || line.starts_with('\t') || line.starts_with('-') || line.trim().is_empty()
}

/// Where the `autopilot:` block runs: its first line and the line after its last.
fn block(lines: &[String], key: &str) -> Option<(usize, usize)> {
    let start = lines.iter().position(|l| l.strip_prefix(key).is_some_and(|r| r.starts_with(':')))?;
    let mut end = start + 1;
    while end < lines.len() && continues(&lines[end]) {
        end += 1;
    }
    while end > start + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    Some((start, end))
}

/// Why the entries of the block at `start..end` cannot be edited: its first key is not indented by two spaces, which is
/// where Hangar writes and looks for an entry (a block written deeper, with a tab or flush left would get a line at the
/// wrong depth, and no longer read). The owner writes those by hand (#88 T04-F003).
pub(crate) fn indent_problem(lines: &[String], start: usize, end: usize, key: &str) -> Option<String> {
    let first = lines[start + 1..end].iter().find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))?;
    let spaces = first.len() - first.trim_start_matches(' ').len();
    (spaces != 2 || first[spaces..].starts_with('\t'))
        .then(|| format!("`{key}:` is indented in a way Hangar does not edit (its entries start two spaces in): write the entry by hand"))
}

fn join(lines: &[String], had_newline: bool) -> String {
    let mut out = lines.join("\n");
    if had_newline {
        out.push('\n');
    }
    out
}

/// Add `autopilot: <action>:` (after `permissions:` when the file has no
/// `autopilot:` yet). Refused when the action has an entry already or the
/// block is not written in block form.
pub fn add_entry(src: &str, action: &str, spec: &AutopilotSpec) -> Result<String, String> {
    add_lines(src, "autopilot", action, entry_lines(action, spec), &["permissions"])
}

/// Add `<key>: <action>:` with the entry's `lines` (placed after the first of `after` the file has). Refused when
/// the action has an entry already or the block is not written in block form.
pub(crate) fn add_lines(src: &str, key: &str, action: &str, new: Vec<String>, after: &[&str]) -> Result<String, String> {
    let mut lines: Vec<String> = src.lines().map(String::from).collect();
    let Some((start, end)) = block(&lines, key) else {
        let text = std::iter::once(format!("{key}:")).chain(new).collect::<Vec<_>>().join("\n");
        return Ok(crate::tag_edit::set_top_entry(src, key, Some(&text), after));
    };
    if !lines[start][key.len() + 1..].split(" #").next().unwrap_or_default().trim().is_empty() {
        return Err(format!("`{key}:` is not written in block form, which Hangar does not edit"));
    }
    if let Some(why) = indent_problem(&lines, start, end, key) {
        return Err(why);
    }
    if lines[start + 1..end].iter().any(|l| l.starts_with(&format!("  {action}:"))) {
        return Err(format!("`{key}:` has an entry for `{action}` already"));
    }
    lines.splice(end..end, new);
    Ok(join(&lines, src.ends_with('\n')))
}

/// Remove `action`'s entry, and `autopilot:` itself when nothing is left in it.
pub fn remove_entry(src: &str, action: &str) -> Result<String, String> {
    remove_lines(src, "autopilot", action)
}

/// Remove `action`'s entry from `<key>:`, and the key itself when nothing is left in it.
pub(crate) fn remove_lines(src: &str, key: &str, action: &str) -> Result<String, String> {
    let mut lines: Vec<String> = src.lines().map(String::from).collect();
    let (start, end) = block(&lines, key).ok_or_else(|| format!("there is no `{key}:` entry"))?;
    if let Some(why) = indent_problem(&lines, start, end, key) {
        return Err(why);
    }
    let at = (start + 1..end)
        .find(|&i| lines[i].starts_with(&format!("  {action}:")))
        .ok_or_else(|| format!("`{key}:` has no entry for `{action}`"))?;
    let mut stop = at + 1;
    while stop < end && (lines[stop].starts_with("    ") || lines[stop].trim().is_empty()) {
        stop += 1;
    }
    lines.drain(at..stop);
    let left = lines[start + 1..end - (stop - at)].iter().any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
    let text = join(&lines, src.ends_with('\n'));
    Ok(if left { text } else { crate::tag_edit::set_top_entry(&text, key, None, &[]) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(d: i64) -> DateTime<Utc> {
        "2026-12-01T00:00:00Z".parse::<DateTime<Utc>>().expect("time") + chrono::Duration::days(d)
    }

    fn row(i: i64, body: &str, to: &[&str]) -> Row {
        Row {
            draft_id: format!("d{i}"),
            run_id: format!("r{i}"),
            created_at: at(i),
            decided_at: at(i) + chrono::Duration::hours(1),
            print: Some("p".into()),
            target: Some("example/lumen#1".into()),
            subject: None,
            body: body.into(),
            recipients: to.iter().map(|s| s.to_string()).collect(),
            pinned: false,
        }
    }

    fn clean(i: i64, body: &str) -> Step {
        Step::Clean(Box::new(row(i, body, &["team@example.org"])))
    }

    #[test]
    fn a_streak_ends_at_the_first_break_or_other_print_and_skips_what_is_no_decision() {
        let steps = vec![clean(5, "a"), Step::Skip, clean(4, "b"), Step::Break("you edited a draft".into()), clean(3, "c")];
        let s = streak(steps, "p");
        assert_eq!(s.rows.len(), 2);
        assert_eq!(s.ended_by.as_deref(), Some("you edited a draft"));
        let mut other = row(2, "x", &[]);
        other.print = Some("old".into());
        let s = streak(vec![clean(5, "a"), Step::Clean(Box::new(other))], "p");
        assert_eq!((s.rows.len(), s.ended_by.is_some()), (1, true));
        let mut unknown = row(2, "x", &[]);
        unknown.print = None;
        assert_eq!(streak(vec![Step::Clean(Box::new(unknown))], "p").rows.len(), 0);
        let many = (0..MAX_RECORD as i64 + 5).map(|i| clean(i, "a"));
        assert_eq!(streak(many, "p").rows.len(), MAX_RECORD);
    }

    #[test]
    fn an_offer_needs_enough_drafts_over_enough_days_and_is_built_from_what_was_used() {
        let body = "+1 see https://github.com/example/lumen/pull/1";
        let steps = |n: i64, spread: i64| (0..n).rev().map(move |i| clean(i * spread / n.max(1), body)).collect::<Vec<_>>();
        assert!(offer(&streak(steps(0, 10), "p"), 10).is_err());
        assert!(offer(&streak(steps(9, 20), "p"), 10).expect_err("few").contains("9 approved"));
        assert!(offer(&streak(steps(10, 3), "p"), 10).expect_err("short").contains("days"));
        let o = offer(&streak(steps(10, 20), "p"), 10).expect("offered");
        assert_eq!((o.count, o.spec.undo_secs), (10, 600));
        assert_eq!(o.spec.contract.to, ["team@example.org"]);
        assert_eq!(o.spec.contract.targets, ["example/lumen#1"]);
        assert_eq!(o.spec.contract.links, Some(vec!["github.com".to_string()]));
        assert_eq!(o.spec.contract.max_chars, Some(50));
        assert!(o.days >= MIN_DAYS && o.drafts.len() == 10 && o.last > o.first);
    }

    #[test]
    fn a_contract_is_never_wider_than_the_record_and_refuses_what_it_cannot_say() {
        let rows = vec![row(1, "plain", &["a@example.org"]), row(2, &"x".repeat(120), &["b@example.org", "a@example.org"])];
        let c = contract_from(&rows).expect("contract");
        assert_eq!(c.to, ["a@example.org", "b@example.org"]);
        assert_eq!((c.links.clone(), c.max_chars), (Some(vec![]), Some(150)));
        let mut star = row(3, "x", &[]);
        star.target = Some("example/*".into());
        assert!(contract_from(&[star]).is_err(), "a wildcard target would widen it");
        assert!(contract_from(&[row(4, "write to mailto:a@b.org", &[])]).is_err(), "not a web page");
        let mut bad = row(5, "x", &["not an address"]);
        bad.target = None;
        let rows = (0..10)
            .map(|i| {
                let mut r = bad.clone();
                r.created_at = at(i * 2);
                r.decided_at = at(i * 2);
                r
            })
            .collect();
        assert!(offer(&Streak { rows, ended_by: None }, 10).is_err(), "a recipient that is no address cannot be in a contract");
    }

    const FILE: &str = "name: Digest\npermissions: { default: approve }\nsteps: []\n";

    fn spec() -> AutopilotSpec {
        AutopilotSpec {
            undo_secs: 600,
            contract: ContractSpec { to: vec!["team@example.org".into()], links: Some(vec![]), max_chars: Some(100), ..Default::default() },
            replies: false,
        }
    }

    #[test]
    fn the_file_gains_exactly_the_policy_and_the_entry_and_loses_them_again() {
        let a = set_policy(FILE, "team-note", Policy::Auto).expect("policy");
        assert_eq!(a, "name: Digest\npermissions: { default: approve, team-note: auto }\nsteps: []\n");
        let b = add_entry(&a, "team-note", &spec()).expect("entry");
        assert_eq!(entry_in(&b, "team-note"), Some(spec()));
        assert_eq!(policy_in(&b, "team-note"), Some(Policy::Auto));
        assert!(
            b.starts_with("name: Digest\npermissions: { default: approve, team-note: auto }\nautopilot:\n  team-note:\n    undo_secs: 600\n    contract:\n"),
            "{b}"
        );
        assert!(add_entry(&b, "team-note", &spec()).is_err(), "no second entry");
        // A second action joins the block; removing one leaves the other.
        let c = add_entry(&b, "other", &spec()).expect("second");
        assert!(entry_in(&c, "other").is_some() && entry_in(&c, "team-note").is_some());
        let d = remove_entry(&c, "team-note").expect("removed");
        assert!(entry_in(&d, "team-note").is_none() && entry_in(&d, "other").is_some());
        let back = set_policy(&remove_entry(&b, "team-note").expect("removed"), "team-note", Policy::Approve).expect("policy");
        assert_eq!(back, "name: Digest\npermissions: { default: approve, team-note: approve }\nsteps: []\n");
        assert!(remove_entry(&back, "team-note").is_err());
        assert!(remove_entry(&d, "team-note").is_err());
        // No permissions entry yet, a block-form one, and a flow `autopilot:` that is not edited.
        let e = set_policy("name: Digest\nsteps: []\n", "team-note", Policy::Auto).expect("created");
        assert_eq!(policy_in(&e, "team-note"), Some(Policy::Auto));
        let blocky = "name: D\npermissions:\n  default: approve\nsteps: []\n";
        assert!(set_policy(blocky, "x", Policy::Auto).expect("block").contains("  default: approve\n  x: auto\n"));
        assert!(add_entry("name: D\nautopilot: {}\n", "x", &spec()).is_err());
        let with_comment = format!("{b}# end\n");
        assert!(remove_entry(&with_comment, "team-note").expect("removed").ends_with("# end\n"));
    }

    #[test]
    fn an_entry_is_checked_and_worded() {
        assert!(spec().validate().is_empty());
        let mut s = spec();
        s.undo_secs = 0;
        assert!(s.validate()[0].contains("undo window"));
        s.undo_secs = 4000;
        assert!(!s.validate().is_empty());
        s.undo_secs = 600;
        s.contract.max_chars = Some(0);
        assert!(s.validate()[0].starts_with("autopilot contract.max_chars"));
        assert_eq!(spec().window_words(), "10 minutes");
        assert_eq!(AutopilotSpec { undo_secs: 60, ..spec() }.window_words(), "1 minute");
        assert_eq!(AutopilotSpec { undo_secs: 90, ..spec() }.window_words(), "90 seconds");
        assert_eq!(AutopilotSpec::from_json(&spec().to_json()), Some(spec()));
        assert_eq!(AutopilotSpec::from_json("nope"), None);
        let d = DraftText { automation: "x", target: None, subject: None, body: &"y".repeat(200), recipients: &[], page: None };
        assert_eq!(spec().outside(&d, false).len(), 1);
    }

    #[test]
    fn an_entry_written_by_hand_has_a_default_window_and_every_rule_is_written_back() {
        let s: AutopilotSpec = serde_json::from_str("{}").expect("empty");
        assert_eq!(s.undo_secs, DEFAULT_UNDO_SECS);
        let full = AutopilotSpec {
            undo_secs: 60,
            contract: ContractSpec {
                to: vec!["a@example.org".into()],
                targets: vec!["x/y#1".into()],
                links: Some(vec![]),
                max_chars: Some(10),
                must_contain: vec!["ok".into()],
                must_not_contain: vec!["no".into()],
                ..Default::default()
            },
            replies: false,
        };
        let text = add_entry("name: D\n", "note", &full).expect("added");
        assert_eq!(entry_in(&text, "note"), Some(full));
        // Blank lines inside and after the block are kept where they were.
        let spaced = "name: D\nautopilot:\n  a:\n    undo_secs: 60\n\n  b:\n    undo_secs: 60\n\nsteps: []\n";
        let gone = remove_entry(spaced, "a").expect("removed");
        assert_eq!(gone, "name: D\nautopilot:\n  b:\n    undo_secs: 60\n\nsteps: []\n");
        assert_eq!(remove_entry(&gone, "b").expect("last"), "name: D\n\nsteps: []\n");
    }

    #[test]
    fn a_target_with_a_stray_space_still_passes_its_own_contract_and_a_bad_cap_is_a_problem() {
        let mut r = row(1, "x", &[]);
        r.target = Some("example/lumen#1 ".into());
        let rows = (0..10)
            .map(|i| {
                let mut r = r.clone();
                r.created_at = at((9 - i) * 2);
                r.decided_at = at((9 - i) * 2);
                r
            })
            .collect();
        assert!(offer(&Streak { rows, ended_by: None }, 10).is_ok());
        let mut bad = AutopilotSpec { undo_secs: 600, contract: ContractSpec::default(), replies: false };
        bad.contract.max_chars = Some(0);
        assert!(!bad.validate().is_empty());
    }

    fn dt<'a>(recipients: &'a [String], target: Option<&'a str>) -> DraftText<'a> {
        DraftText { automation: "a", target, subject: None, body: "hi", recipients, page: None }
    }

    #[test]
    fn nothing_the_record_never_used_goes_on_its_own() {
        // Empty `to` and `targets` in a contract mean anyone; in an autopilot they mean none.
        let spec = AutopilotSpec { undo_secs: 60, contract: ContractSpec { links: Some(vec![]), ..Default::default() }, replies: false };
        let to = vec!["x@example.org".to_string()];
        assert!(spec.outside(&dt(&[], None), false).is_empty());
        assert!(spec.outside(&dt(&to, None), false).iter().any(|r| r.contains("recipients")));
        assert!(spec.outside(&dt(&[], Some("example/lumen#1")), false).iter().any(|r| r.contains("target")));
        assert!(spec.outside(&dt(&[], None), true).iter().any(|r| r.contains("replying in a thread")));
        assert!(AutopilotSpec { replies: true, ..spec.clone() }.outside(&dt(&[], None), true).is_empty());
        let words = spec.describe();
        assert!(
            words.contains(&"no recipients".to_string())
                && words.contains(&"no target".to_string())
                && words.contains(&"no replies in a thread".to_string()),
            "{words:?}"
        );
        // A record of replies earns `replies: true`, and the file says so.
        let mut r = row(1, "x", &[]);
        r.target = None;
        r.pinned = true;
        let rows = (0..10)
            .map(|i| {
                let mut r = r.clone();
                r.created_at = at((9 - i) * 2);
                r.decided_at = at((9 - i) * 2);
                r
            })
            .collect();
        let o = offer(&Streak { rows, ended_by: None }, 10).expect("offered");
        assert!(o.spec.replies);
        assert!(add_entry("name: D\n", "note", &o.spec).expect("added").contains("replies: true"));
    }

    #[test]
    fn a_wildcard_in_a_host_a_recipient_or_a_target_is_never_offered() {
        let mut r = row(1, "see https://*.evil.example/x", &[]);
        assert!(contract_from(&[r.clone()]).is_err(), "a wildcard host");
        r.body = "x".into();
        r.recipients = vec!["*@example.org".into()];
        assert!(contract_from(&[r]).is_err(), "a wildcard recipient");
    }

    #[test]
    fn a_mixed_record_of_replies_and_new_messages_does_not_allow_replies() {
        let mk = |pinned: bool| {
            let mut r = row(1, "x", &[]);
            r.target = None;
            r.pinned = pinned;
            r
        };
        let rows: Vec<Row> = (0..10)
            .map(|i| {
                let mut r = mk(i % 2 == 0);
                r.created_at = at((9 - i) * 2);
                r.decided_at = at((9 - i) * 2);
                r
            })
            .collect();
        // `replies` stays off, so the drafts that replied would not pass: no offer at all.
        let why = offer(&Streak { rows, ended_by: None }, 10).expect_err("a mixed record is not offered");
        assert!(why.contains("would not let draft"), "{why}");
    }

    #[test]
    fn a_block_indented_other_than_two_spaces_is_refused_not_broken() {
        // A new entry written at two spaces inside a four-space block would not parse (#88 T04-F003).
        let wide = "name: D\nautopilot:\n    other:\n        undo_secs: 60\n";
        for r in [add_entry(wide, "reply", &spec()), remove_entry(wide, "other")] {
            assert!(r.is_err_and(|e| e.contains("indented") && e.contains("by hand")));
        }
        let tab = "name: D\nautopilot:\n\tother:\n\t\tundo_secs: 60\n";
        assert!(add_entry(tab, "reply", &spec()).is_err());
        let one = "name: D\nautopilot:\n other:\n  undo_secs: 60\n";
        assert!(add_entry(one, "reply", &spec()).is_err());
        // Two spaces, comments and an empty block are edited as before.
        let two = "name: D\nautopilot:\n  # mine\n  other:\n    undo_secs: 60\n";
        let added = add_entry(two, "reply", &spec()).expect("added");
        assert!(crate::yaml::from_str::<crate::spec::automation::AutomationSpec>(&added).is_ok(), "{added}");
        assert!(add_entry("name: D\nautopilot:\n", "reply", &spec()).is_ok());
    }
}
