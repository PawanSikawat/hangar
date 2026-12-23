//! What a change adds to an automation's reach, worked out from the parsed files before and after (#83), and what Change…
//! never writes at all. Nothing here reads what the model said about its own change.
//!
//! - [`by_hand_only`]: a program Hangar runs outside the sandbox (an executor, an event source's command, a health
//!   check's command) is never written by Change… (as Describe it never writes one): such a change is not offered, so
//!   neither the try nor Apply can ever run it.
//! - [`widening`] is an allow-list: wording (name, description, tags, a step's words, the Markdown of a skill or
//!   guideline) is not widening; the specific reaches (hosts, programs, folders, secrets, connector levels, a looser
//!   contract, a policy moving up, an autopilot or send-after entry) each say what they add; and every other difference
//!   is a generic widening, shown as its path and `old → new`, with its own tick.
//! - [`owner_covers`]: whether the added item is in the owner's own words, by whole normalised tokens.

use std::collections::BTreeSet;

use serde_json::Value;

use super::Widen;
use crate::enums::{AccessLevel, PathAccess, Policy};
use crate::spec::automation::{AutomationSpec, NetworkSpec, ToolSpec, TriggerSpec};

/// Why Change… never writes this change, when it adds or alters a program Hangar runs outside the sandbox.
pub fn by_hand_only(old: &AutomationSpec, new: &AutomationSpec) -> Option<&'static str> {
    // A tool Hangar runs for it (its commands, its `env`, `reviewed`) runs outside the sandbox: any one that is not
    // byte for byte one the automation already had is the owner's to write.
    if new.capabilities.tools.iter().any(|t| matches!(t, ToolSpec::Hangar(_)) && !old.capabilities.tools.contains(t)) {
        return Some("a program Hangar runs for it");
    }
    if old.executor != new.executor {
        return Some("an executor");
    }
    if let TriggerSpec::Event { source, .. } = &new.trigger {
        let same = matches!(&old.trigger, TriggerSpec::Event { source: o, .. } if o == source);
        if !same {
            return Some("an event source's command");
        }
    }
    if new.health.iter().any(|h| !old.health.contains(h)) {
        return Some("a health check's command");
    }
    None
}

fn level(l: AccessLevel) -> u8 {
    match l {
        AccessLevel::Read => 0,
        AccessLevel::Draft => 1,
        AccessLevel::Write => 2,
        AccessLevel::Destructive => 3,
    }
}

fn rank(p: Policy) -> u8 {
    match p {
        Policy::Never => 0,
        Policy::Approve => 1,
        Policy::Auto => 2,
    }
}

/// Whether `new` is already allowed by an old entry for the same program. A new `allow: []` (any subcommand) is
/// never covered by a list.
fn tool_covered(old: &[ToolSpec], new: &ToolSpec) -> bool {
    let Some(o) = old.iter().find(|o| o.name() == new.name()) else { return false };
    match (o, new) {
        _ if o == new => true,
        (ToolSpec::Name(_), ToolSpec::Limited(_)) => true,
        (ToolSpec::Limited(a), ToolSpec::Limited(b)) => {
            a.allow.is_empty()
                || (!b.allow.is_empty() && b.allow.iter().all(|p| a.allow.iter().any(|q| p == q || p.starts_with(&format!("{q} ")))))
        }
        _ => false,
    }
}

fn contract_looser(id: &str, what: &str, old: &crate::contract::ContractSpec, new: &crate::contract::ContractSpec, out: &mut Vec<Widen>) {
    let added = |old: &[String], new: &[String]| new.iter().filter(|x| !old.contains(x)).cloned().collect::<Vec<_>>();
    let dropped = |old: &[String], new: &[String]| old.iter().filter(|x| !new.contains(x)).cloned().collect::<Vec<_>>();
    let mut push = |name: &str, payload: String| {
        out.push(Widen::new("contract", what, format!("{id} {payload}"), format!("loosen the contract of {what}: {name}")));
    };
    let mut more = |name: &str, old: &[String], new: &[String]| {
        let a = added(old, new);
        if !a.is_empty() {
            push(name, a.join(" "));
        } else if !old.is_empty() && new.is_empty() {
            push(name, "any".into());
        }
    };
    more("who it may go to", &old.to, &new.to);
    more("what it may target", &old.targets, &new.targets);
    more("which automations may propose it", &old.only_for, &new.only_for);
    match (&old.links, &new.links) {
        (Some(o), Some(n)) => more("where links may point", o, n),
        (Some(_), None) => more("where links may point", &["x".to_string()], &[]),
        _ => {}
    }
    match (old.max_chars, new.max_chars) {
        (Some(o), Some(n)) if n > o => push("how long it may be", n.to_string()),
        (Some(_), None) => push("how long it may be", "any".into()),
        _ => {}
    }
    for (name, o, n) in [
        ("what it must contain", &old.must_contain, &new.must_contain),
        ("what it must not contain", &old.must_not_contain, &new.must_not_contain),
    ] {
        let gone = dropped(o, n);
        if !gone.is_empty() {
            push(name, gone.join(" "));
        }
    }
}

/// The top-level keys that are wording, or that the specific rules below cover completely.
const WORDING: &[&str] = &["name", "description", "tags", "steps", "on_finding"];
const SPECIFIC: &[&str] = &["capabilities", "permissions", "autopilot", "send_after", "executor"];

fn show(v: &Value) -> String {
    let s = match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    // What the owner sees is what is there: no control, bidi or zero-width character can reorder or hide it.
    crate::kindex::strip_hidden(&s).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The items of an array that are in `a` and not in `b`, as one string, when they are plain strings.
fn string_items(a: &Value, b: &Value) -> Option<String> {
    let (Value::Array(a), Value::Array(b)) = (a, b) else { return None };
    let diff: Option<Vec<&str>> = a.iter().filter(|x| !b.contains(x)).map(Value::as_str).collect();
    diff.map(|d| d.join(" "))
}

/// Leaf keys that only name a kind and carry no choice of the owner's.
const STRUCTURAL: &[&str] = &["type"];
/// Leaf keys that are structure when a trigger is new and hold their default (it comes with the trigger); any other
/// value, or a flip of one that was there, is the owner's choice.
fn is_default(key: &str, v: &Value) -> bool {
    let default = match key {
        "catch_up" => crate::enums::CatchUp::default().to_string(),
        "first_poll" => crate::spec::automation::FirstPoll::default().to_string(),
        _ => return false,
    };
    v.as_str() == Some(default.as_str())
}

/// What a scalar leaf adds, as words the owner could have written: a cron schedule is its non-zero, non-wildcard fields.
fn scalar_words(key: &str, v: &Value) -> String {
    match v {
        Value::String(s) if key == "cron" => s.split_whitespace().filter(|f| *f != "*" && *f != "0").collect::<Vec<_>>().join(" "),
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(|i| scalar_words(key, i)).collect::<Vec<_>>().join(" "),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// One scalar leaf that differs: its dotted path, what it was and what it is.
struct Leaf {
    path: String,
    old: Value,
    new: Value,
}

impl Leaf {
    /// What the owner must have said: the new value. A leaf taken away has none: it is carried apart (`Widen::removed`).
    fn payload(&self) -> String {
        if self.new.is_null() {
            return String::new();
        }
        scalar_words(self.path.rsplit('.').next().unwrap_or(&self.path), &self.new)
    }
}

/// The scalar leaves that differ, each with its path.
fn changed_leaves(path: &str, a: &Value, b: &Value, out: &mut Vec<Leaf>) {
    let object = |v: &Value| v.as_object().cloned().unwrap_or_default();
    match (a, b) {
        (Value::Object(_), _) | (_, Value::Object(_)) => {
            let (x, y) = (object(a), object(b));
            let keys: BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for k in keys.into_iter().filter(|k| !STRUCTURAL.contains(&k.as_str())) {
                let (old, new) = (x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null));
                // A default that arrives with a new trigger is structure; any other value is the owner's choice.
                if old.is_null() && is_default(k, new) {
                    continue;
                }
                changed_leaves(&format!("{path}.{k}"), old, new, out);
            }
        }
        _ if a != b => out.push(Leaf { path: path.to_string(), old: a.clone(), new: b.clone() }),
        _ => {}
    }
}

/// Every difference that is not wording and not covered by a specific rule: a generic widening, with its own tick.
fn settings(old: &AutomationSpec, new: &AutomationSpec, out: &mut Vec<Widen>) {
    let (Ok(Value::Object(o)), Ok(Value::Object(n))) = (serde_json::to_value(old), serde_json::to_value(new)) else {
        // Never silence: what cannot be compared is a widening nothing the owner wrote can cover.
        out.push(Widen::new("setting", "settings", "", "change settings Hangar could not compare"));
        return;
    };
    let keys: BTreeSet<&String> = o.keys().chain(n.keys()).collect();
    for path in keys {
        let (a, b) = (o.get(path).cloned().unwrap_or(Value::Null), n.get(path).cloned().unwrap_or(Value::Null));
        if a == b || WORDING.contains(&path.as_str()) || SPECIFIC.contains(&path.as_str()) {
            continue;
        }
        // A list of names (skills, guidelines, knowledge): the payload is what was added, or what was taken away.
        let mut leaves = Vec::new();
        changed_leaves(path, &a, &b, &mut leaves);
        let payload = string_items(&b, &a)
            .filter(|s| !s.is_empty())
            .or_else(|| string_items(&a, &b))
            .unwrap_or_else(|| leaves.iter().map(Leaf::payload).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" "));
        // Leaves taken away are carried as such, never as words of the payload: no value can pass for one.
        let removed: Vec<String> = leaves.iter().filter(|l| l.new.is_null()).map(|l| l.path.clone()).collect();
        // The tick names every changed leaf, whole: the owner sees what they are agreeing to, not a cut.
        let what = match leaves.as_slice() {
            [one] if one.path == *path => format!("{} → {}", show(&one.old), show(&one.new)),
            [] => format!("{} → {}", show(&a), show(&b)),
            _ => leaves
                .iter()
                .map(|l| format!("{}: {} → {}", show(&Value::String(l.path.clone())), show(&l.old), show(&l.new)))
                .collect::<Vec<_>>()
                .join("; "),
        };
        out.push(Widen::new("setting", path.as_str(), payload, format!("change {path}: {what}")).with_removed(removed));
    }
}

/// How `new` reaches further than `old`. Pure, from the parsed files: nothing the model says counts.
pub fn widening(old: &AutomationSpec, new: &AutomationSpec) -> Vec<Widen> {
    let mut out = Vec::new();
    let (oc, nc) = (&old.capabilities, &new.capabilities);
    match (&oc.network, &nc.network) {
        (NetworkSpec::Any, _) => {}
        (_, NetworkSpec::Any) => out.push(Widen::new("host", "network", "any", "let it reach any host")),
        (NetworkSpec::Hosts(o), NetworkSpec::Hosts(n)) => {
            for h in n.iter().filter(|h| !o.contains(h)) {
                out.push(Widen::new("host", "network", h.as_str(), format!("let it reach {h}")));
            }
        }
    }
    for t in nc.tools.iter().filter(|t| !tool_covered(&oc.tools, t)) {
        let subs = t.allow().join(" ");
        out.push(Widen::new("program", t.name(), format!("{} {subs}", t.name()).trim().to_string(), format!("let it run {}", t.name())));
    }
    for (p, a) in &nc.paths {
        let words = |w: &str| format!("let it {w} {p}");
        match oc.paths.get(p) {
            None => out.push(Widen::new("path", "paths", p.as_str(), words(if *a == PathAccess::Write { "write to" } else { "read" }))),
            Some(PathAccess::Read) if *a == PathAccess::Write => out.push(Widen::new("path", "paths", p.as_str(), words("write to"))),
            _ => {}
        }
    }
    for s in nc.secrets.iter().filter(|s| !oc.secrets.contains(s)) {
        out.push(Widen::new("secret", "secrets", s.as_str(), format!("let it read the secret {s}")));
    }
    for (c, l) in &nc.connectors {
        match oc.connectors.get(c) {
            Some(o) if level(*l) <= level(*o) => {}
            Some(o) => out.push(Widen::new("connector", c.as_str(), format!("{c} {l}"), format!("raise {c} from {o} to {l}"))),
            None => out.push(Widen::new("connector", c.as_str(), format!("{c} {l}"), format!("give it {c} at {l}"))),
        }
    }
    // A policy moving up: to `auto`, or from `never` to `approve`, for every action either file names.
    let actions: BTreeSet<&String> = old.permissions.actions.keys().chain(new.permissions.actions.keys()).collect();
    for a in actions {
        let (o, n) = (old.permissions.policy_for(a), new.permissions.policy_for(a));
        if n == Policy::Auto && o != Policy::Auto {
            out.push(Widen::new("policy", a.as_str(), format!("{a} auto"), format!("let {a} go without waiting for you (auto)")));
        } else if rank(n) > rank(o) {
            out.push(Widen::new("policy", a.as_str(), format!("{a} approve"), format!("allow a new action {a}, at approve")));
        }
    }
    if rank(new.permissions.default) > rank(old.permissions.default) {
        let to = new.permissions.default.to_string();
        out.push(Widen::new("policy", "default", format!("default {to}"), format!("raise the default for every action to {to}")));
    }
    for (a, n) in &new.autopilot {
        match old.autopilot.get(a) {
            None => out.push(Widen::new(
                "autopilot",
                a.as_str(),
                format!("{a} autopilot"),
                format!("let {a} send on its own, with an undo window"),
            )),
            Some(o) => {
                contract_looser(a, &format!("{a}'s autopilot"), &o.contract, &n.contract, &mut out);
                if n.replies && !o.replies {
                    out.push(Widen::new("autopilot", a.as_str(), format!("{a} replies"), format!("let {a}'s autopilot reply in threads")));
                }
                if n.undo_secs != o.undo_secs {
                    out.push(Widen::new(
                        "autopilot",
                        a.as_str(),
                        format!("{a} {}", n.undo_secs),
                        format!("change {a}'s undo window: {} s → {} s", o.undo_secs, n.undo_secs),
                    ));
                }
            }
        }
    }
    for (a, n) in &new.send_after {
        match old.send_after.get(a) {
            None => out.push(Widen::new(
                "send_after",
                a.as_str(),
                format!("{a} send"),
                format!("let {a} go out after a delay unless you stop it"),
            )),
            Some(o) => {
                contract_looser(a, &format!("{a}'s send-after"), &o.contract, &n.contract, &mut out);
                if n.delay_secs < o.delay_secs {
                    out.push(Widen::new(
                        "send_after",
                        a.as_str(),
                        format!("{a} {}", n.delay_secs),
                        format!("shorten {a}'s delay before it goes out"),
                    ));
                }
                if n.replies && !o.replies {
                    out.push(Widen::new(
                        "send_after",
                        a.as_str(),
                        format!("{a} replies"),
                        format!("let {a}'s send-after reply in threads"),
                    ));
                }
            }
        }
    }
    settings(old, new, &mut out);
    out.sort();
    out.dedup();
    out
}

/// A token as it is compared: lowercase, no quote, bracket or sentence punctuation around it. A leading `.`, `~`, `/` or
/// `*.` stays: `~/.ssh` is not `ssh`, `.env` is not `env`, and `*.example.org` is not `example.org`.
fn norm(t: &str) -> String {
    let t = t.to_lowercase();
    let t = t.trim_start_matches(['"', '\'', '(', '[', '{', '<']);
    t.trim_end_matches(['.', ':', '/', ',', ';', '"', '\'', ')', ']', '}', '>', '*']).to_string()
}

/// The whole normalised tokens of `text`; an address or a link also gives its host, so `https://hooks.example.org/x`
/// holds `hooks.example.org`. No substring matches.
pub fn tokens(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for raw in text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | '/' | '*' | ':' | '~'))) {
        let t = norm(raw);
        if t.is_empty() {
            continue;
        }
        for piece in t.split(['/', ':', '@']) {
            let p = norm(piece);
            // A piece that is only a path mark (`~` of `~/notes`) is no word of the owner's: it would cover the whole home.
            if !p.is_empty() && !p.chars().all(|c| matches!(c, '~' | '.' | '/' | '*')) {
                out.insert(p);
            }
        }
        out.insert(t);
    }
    out
}

/// Whether every token of the added `payload` is in the owner's own words (`owner`: their sentence and what they typed
/// in their decisions). An empty payload is never covered: Hangar cannot tell what it adds.
pub fn owner_covers(payload: &str, owner: &BTreeSet<String>) -> bool {
    let want: Vec<String> = payload.split_whitespace().map(norm).filter(|t| !t.is_empty()).collect();
    !want.is_empty() && want.iter().all(|t| owner.contains(t))
}

/// Words that name what a removed leaf is: the parts of its own key and of the key that holds it (never a key further
/// up: `capabilities` names every capability, not this one), and plain names for it (a budget's `monthly_usd` is also
/// "budget", "cap", "limit"). Units and words too short to name anything are left out.
pub(super) fn leaf_names(path: &str) -> BTreeSet<String> {
    const NOT_NAMES: &[&str] = &["secs", "usd", "days", "hours", "mins", "after", "max", "min"];
    let mut keys = path.rsplit('.');
    let last = keys.next().unwrap_or(path);
    let mut names: BTreeSet<String> = std::iter::once(last)
        .chain(keys.next())
        .flat_map(|k| k.split('_'))
        .map(str::to_lowercase)
        .filter(|p| p.chars().count() >= 3 && !NOT_NAMES.contains(&p.as_str()))
        .collect();
    let aliases: &[&str] = match last {
        "monthly_usd" | "max_budget_usd" | "max_usd" => &["budget", "cap", "limit"],
        "timeout_secs" => &["timeout"],
        "stale_after_days" => &["reminder"],
        _ => &[],
    };
    names.extend(aliases.iter().map(|a| (*a).to_string()));
    names
}

/// Words that ask for something to be taken away, when they come just before its name.
const REMOVAL: &[&str] = &["remove", "removed", "removing", "delete", "deleted", "drop", "unlimited", "disable", "without"];
/// How many words before a leaf's name a removal word may stand ("remove the monthly budget cap").
const REMOVAL_REACH: usize = 3;

/// Whether the owner's words ask for this leaf to be taken away: a removal word just before the leaf's own name (or a
/// plain name for it), `no` directly before it, or "<name> … unlimited". The two must be together: "drop the greeting
/// and keep the budget" asks for no removal of the budget, "no rush" for none at all, and one removal word never covers
/// every leaf.
pub(super) fn removal_covered(path: &str, text: &str) -> bool {
    let names = leaf_names(path);
    let lower = text.to_lowercase();
    let flat: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).collect();
    flat.iter().enumerate().filter(|(_, t)| names.contains(**t)).any(|(i, _)| {
        let before = &flat[i.saturating_sub(REMOVAL_REACH)..i];
        let after = &flat[i + 1..(i + 1 + REMOVAL_REACH).min(flat.len())];
        before.iter().any(|w| REMOVAL.contains(w)) || before.last() == Some(&"no") || after.contains(&"unlimited")
    })
}

/// Whether everything a widening adds is in the owner's own words: its value, and each leaf it takes away.
pub fn widen_covered(w: &super::Widen, owner: &BTreeSet<String>, text: &str) -> bool {
    let value_ok = if w.value.is_empty() { !w.removed.is_empty() } else { owner_covers(&w.value, owner) };
    value_ok && w.removed.iter().all(|p| removal_covered(p, text))
}

/// Windows of `n` characters of `text` read as words in lowercase.
fn windows(text: &str, n: usize) -> BTreeSet<String> {
    // Everything that is not a letter or a digit is dropped, not spaced out: a changed space, a quote or a hidden
    // character cannot break a copied run.
    let flat: Vec<char> = text.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    if flat.len() < n {
        return BTreeSet::new();
    }
    (0..=flat.len() - n).map(|i| flat[i..i + n].iter().collect()).collect()
}

/// Whether added prose copies a long run (`n` characters) out of `from` that the owner's own words do not hold.
pub fn copies_run(added: &str, from: &str, owner: &str, n: usize) -> bool {
    let (a, f) = (windows(added, n), windows(from, n));
    if a.is_empty() || f.is_empty() {
        return false;
    }
    let o = windows(owner, n);
    a.iter().any(|w| f.contains(w) && !o.contains(w))
}
