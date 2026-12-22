//! A tighter action contract (#14 slice 10): the engine side.
//!
//! Evidence is the drafts table joined to the owner's own decision signals
//! (by draft id), from the last 90 days, without drafts from flagged cases,
//! from runs a tripwire tripped or flagged, or from evals. Every candidate is
//! computed by [`hangar_core::contract_tune::candidates`] (no model) and
//! must pass every draft the action kept. A suggestion's element is
//! `action:<id>` (automation ids are slugs, so the two never meet); it
//! changes one key inside the action's `contract:` in `actions.yaml`, as raw
//! text, so `{{profile.*}}` references stay as written.

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{Duration, Utc};
use hangar_core::analyse::SignalKind;
use hangar_core::contract_tune::{self as core, Candidate, Kept, Rejected, Removed};
use hangar_core::enums::DraftStatus;
use hangar_core::model::{Draft, new_id};
use hangar_core::tag_edit::{nested_value, remove_nested_key, set_nested_key};
use hangar_core::tune::{Suggestion, SuggestionStatus};
use serde::Serialize;
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// The element prefix of an action's suggestions.
pub const PREFIX: &str = "action:";
/// The facet prefix of contract rules.
pub const FACET: &str = "action.contract.";

/// The action a suggestion is about, if it is a contract rule.
pub fn action_of(s: &Suggestion) -> Option<&str> {
    s.automation_id.strip_prefix(PREFIX).filter(|_| s.facet.starts_with(FACET))
}

/// The contract key of a facet (`action.contract.links` → `links`).
pub fn key_of(facet: &str) -> Option<&str> {
    facet.strip_prefix(FACET)
}

/// A rule's value in words (`from` and `to` of a suggestion).
pub fn words(facet: &str, value: &str) -> String {
    let list = || serde_json::from_str::<Vec<String>>(value).unwrap_or_default().join(", ");
    match (key_of(facet), value) {
        (Some("must_not_contain"), "") => "no such rule".into(),
        (Some("must_not_contain"), p) => format!("never contains “{p}”"),
        (_, "") => "no rule".into(),
        (Some("links"), "[]") => "no links".into(),
        (Some("links"), _) => format!("links only to {}", list()),
        (Some("only_for"), _) => format!("only for {}", list()),
        (Some("max_chars"), n) => format!("at most {n} characters"),
        _ => value.to_string(),
    }
}

/// The quoted item a phrase is written as.
fn item(phrase: &str) -> String {
    serde_json::to_string(phrase).unwrap_or_default()
}

/// The value a key holds in `actions.yaml` for this suggestion: the raw
/// text (`""` when absent); for `must_not_contain`, the phrase when the list
/// holds it.
pub(crate) fn value_in(action: &str, facet: &str, text: &str, phrase: &str) -> Option<String> {
    let key = key_of(facet)?;
    let raw = nested_value(text, action, "contract", key);
    if key == "must_not_contain" {
        return Some(if raw.is_some_and(|r| r.contains(&item(phrase))) { phrase.to_string() } else { String::new() });
    }
    Some(raw.unwrap_or_default())
}

/// `actions.yaml` with one contract key of `action` going `from` → `to`
/// (`""`: absent). For `must_not_contain`, one phrase is added or removed.
pub(crate) fn rewrite(action: &str, facet: &str, text: &str, from: &str, to: &str, rel: &str) -> Result<String> {
    let key = key_of(facet).ok_or_else(|| EngineError::Invalid(format!("{facet} is not a contract rule")))?;
    let bad = |e: String| EngineError::Invalid(format!("{rel}: {e}"));
    let contract_line = text
        .lines()
        .skip_while(|l| !l.starts_with(&format!("{action}:")))
        .skip(1)
        .take_while(|l| l.starts_with(' ') || l.trim().is_empty())
        .find(|l| l.trim_start().starts_with("contract:"));
    if contract_line
        .is_some_and(|l| !l.trim_start().trim_start_matches("contract:").split(" #").next().unwrap_or_default().trim().is_empty())
    {
        return Err(bad(format!("`{action}`'s contract is written on one line, which Hangar does not edit")));
    }
    if key == "must_not_contain" {
        let phrase = if to.is_empty() { from } else { to };
        let raw = nested_value(text, action, "contract", key);
        let has = raw.as_deref().is_some_and(|r| r.contains(&item(phrase)));
        // Adding: the list must not hold it yet; removing: it must.
        if has != to.is_empty() {
            return Err(EngineError::Conflict(format!(
                "{rel}: `{action}`'s contract {} “{phrase}” already, so nothing was changed",
                if has { "has" } else { "no longer has" }
            )));
        }
        return match (raw, to.is_empty()) {
            (None, false) => set_nested_key(text, action, "contract", key, &format!("[{}]", item(phrase))).map_err(bad),
            (Some(r), false) => {
                let inner =
                    r.strip_prefix('[').and_then(|r| r.strip_suffix(']')).ok_or_else(|| bad(format!("`{key}:` is not a one-line list")))?;
                let list =
                    if inner.trim().is_empty() { format!("[{}]", item(phrase)) } else { format!("[{}, {}]", inner.trim(), item(phrase)) };
                set_nested_key(text, action, "contract", key, &list).map_err(bad)
            }
            (Some(r), true) => {
                let q = item(phrase);
                let list = r.replace(&format!(", {q}"), "").replacen(&format!("{q}, "), "", 1).replacen(&q, "", 1);
                if list.trim() == "[]" {
                    remove_nested_key(text, action, "contract", key).map_err(bad)
                } else {
                    set_nested_key(text, action, "contract", key, &list).map_err(bad)
                }
            }
            (None, true) => Err(EngineError::Conflict(format!("{rel}: `{action}` has no {key} now"))),
        };
    }
    let now = nested_value(text, action, "contract", key).unwrap_or_default();
    if now != from {
        return Err(EngineError::Conflict(format!(
            "{rel}: `{action}`'s {key} is {} now, not {}, so nothing was changed",
            if now.is_empty() { "not set" } else { &now },
            if from.is_empty() { "unset" } else { from }
        )));
    }
    if to.is_empty() { remove_nested_key(text, action, "contract", key) } else { set_nested_key(text, action, "contract", key, to) }
        .map_err(bad)
}

/// What a contract suggestion shows besides the change.
#[derive(Debug, Clone, Serialize)]
pub struct ContractView {
    pub action: String,
    pub action_name: String,
    pub caught: Vec<Caught>,
    /// Per allowed value (hosts, automations): kept drafts and runs.
    pub support: Vec<(String, usize, usize)>,
    pub kept: usize,
    pub approved: usize,
    /// Since it was applied: drafts proposed, and refused by this rule.
    pub since: Option<(usize, usize)>,
}

/// A draft the rule would have caught.
#[derive(Debug, Clone, Serialize)]
pub struct Caught {
    pub draft_id: String,
    pub subject: String,
    /// `rejected` or `removed`.
    pub how: String,
    pub at: chrono::DateTime<Utc>,
}

/// The evidence for one action.
#[derive(Debug, Default)]
pub(crate) struct Evidence {
    pub kept: Vec<Kept>,
    pub approved: usize,
    pub rejected: Vec<Rejected>,
    pub removed: Vec<Removed>,
    pub drafts: HashMap<String, Draft>,
}

impl<S: crate::Scope> Engine<S> {
    /// The owner's decisions on an action's drafts, as evidence.
    pub(crate) async fn contract_evidence(&self, action: &str) -> Result<Evidence> {
        let since = self.now() - Duration::days(core::WINDOW_DAYS);
        let drafts: Vec<Draft> = self.inner.store.action_drafts(action, since).await?;
        let suspect = self.inner.store.suspect_runs(since).await?;
        let flagged: HashSet<String> = self.inner.store.flagged_case_ids(None).await?;
        let mut signals: HashMap<String, Vec<hangar_core::analyse::Signal>> = HashMap::new();
        for a in drafts.iter().map(|d| d.automation_id.clone()).collect::<HashSet<_>>() {
            for s in self.inner.store.signals(&crate::analyse::element(&a), since).await? {
                if let Some(d) = s.draft_id.clone() {
                    signals.entry(d).or_default().push(s);
                }
            }
        }
        let mut ev = Evidence::default();
        let ids: HashSet<String> = drafts.iter().map(|d| d.run_id.clone()).collect();
        let runs = self.inner.store.runs_by_ids(ids.into_iter().collect()).await?;
        for d in drafts {
            let run = runs.get(&d.run_id).cloned();
            // A run no longer kept: its draft still went out, so it still
            // must pass; it is never a catch.
            let unknown = run.is_none();
            if run
                .as_ref()
                .is_some_and(|r| r.is_eval() || suspect.contains(&r.id) || r.case_id.as_ref().is_some_and(|c| flagged.contains(c)))
            {
                continue;
            }
            let mine = signals.get(&d.id).cloned().unwrap_or_default();
            let case = run.as_ref().and_then(|r| r.case_id.clone()).unwrap_or_else(|| d.run_id.clone());
            match d.status {
                DraftStatus::Sent | DraftStatus::Drafted | DraftStatus::Approved | DraftStatus::Sending => {
                    if mine.iter().any(|s| matches!(s.kind, SignalKind::DraftAsWritten | SignalKind::DraftEdited)) {
                        ev.approved += 1;
                    }
                    let recipients = d.delivery.as_ref().map(|t| t.to.iter().chain(&t.cc).cloned().collect()).unwrap_or_default();
                    ev.kept.push(Kept {
                        draft_id: d.id.clone(),
                        run_id: d.run_id.clone(),
                        automation: d.automation_id.clone(),
                        target: d.target.clone(),
                        subject: d.subject.clone(),
                        body: d.body.clone(),
                        recipients,
                    });
                }
                DraftStatus::Rejected if !unknown && mine.iter().any(|s| s.kind == SignalKind::DraftRejected) => {
                    ev.rejected.push(Rejected {
                        draft_id: d.id.clone(),
                        run_id: d.run_id.clone(),
                        target: d.target.clone(),
                        subject: d.subject.clone(),
                        body: d.body.clone(),
                    });
                }
                _ => {}
            }
            // Lines the owner took out (a line cut at the signal's limit is not whole).
            let lines: Vec<String> = mine
                .iter()
                .filter(|s| s.kind == SignalKind::DraftEdited)
                .filter_map(|s| s.before.clone())
                .flat_map(|b| b.lines().map(str::to_string).collect::<Vec<_>>())
                .filter(|l| !l.ends_with('…'))
                .collect();
            if !lines.is_empty() && !unknown {
                ev.removed.push(Removed { draft_id: d.id.clone(), run_id: d.run_id.clone(), case, lines });
            }
            ev.drafts.insert(d.id.clone(), d);
        }
        Ok(ev)
    }

    /// The rules Hangar can suggest for an action now.
    pub(crate) async fn contract_candidates(&self, action: &str) -> Result<(Vec<Candidate>, Evidence)> {
        let reg = self.registry();
        let a = reg.actions.get(action).ok_or_else(|| EngineError::NotFound(format!("action {action}")))?;
        let contract = a.contract.clone().unwrap_or_default();
        let ev = self.contract_evidence(action).await?;
        // Automations whose permissions name it are never left out of `only_for`.
        let named: Vec<String> = reg
            .automations
            .iter()
            .filter(|(_, x)| x.spec.permissions.actions.get(action).is_some_and(|p| *p != hangar_core::enums::Policy::Never))
            .map(|(id, _)| id.clone())
            .collect();
        let defined = |id: &str| reg.automations.contains_key(id);
        let c = core::candidates(&contract, &ev.kept, &ev.rejected, &ev.removed, &core::Users { defined: &defined, named: &named });
        Ok((c, ev))
    }

    /// Suggest one more contract rule per key for an action, where the
    /// owner's decisions show it. Each must be writable to the file as it is.
    pub async fn suggest_contract(&self, action: &str) -> Result<Vec<Suggestion>> {
        let (cands, ev) = self.contract_candidates(action).await?;
        if cands.is_empty() {
            return Ok(vec![]);
        }
        let element = format!("{PREFIX}{action}");
        let past = self.inner.store.suggestions(Some(&element), &[]).await?;
        let path = self.layout().actions();
        let rel = self.layout().relative(&path);
        let text = std::fs::read_to_string(&path)?;
        let name = self.registry().actions.get(action).map(|a| a.name.clone()).unwrap_or_else(|| action.to_string());
        let mut made = Vec::new();
        for c in cands {
            let facet = format!("{FACET}{}", c.key);
            if self.skipped(&element, &facet) {
                continue;
            }
            let open = |s: &Suggestion| s.facet == facet && matches!(s.status, SuggestionStatus::Pending | SuggestionStatus::Applying);
            let from = if c.key == "must_not_contain" {
                String::new()
            } else {
                nested_value(&text, action, "contract", c.key).unwrap_or_default()
            };
            // Keep as is and Undo are remembered: a phrase or list by its value;
            // a length cap whatever its value, while the contract's own cap is the same.
            let refused = |s: &Suggestion| {
                s.facet == facet
                    && matches!(s.status, SuggestionStatus::Dismissed | SuggestionStatus::Undone)
                    && if c.key == "max_chars" { s.from == from } else { s.to == c.value }
            };
            if past.iter().any(|s| open(s) || refused(s)) {
                continue;
            }
            if rewrite(action, &facet, &text, &from, &c.value, &rel).is_err() {
                continue;
            }
            let s = Suggestion {
                id: new_id(),
                automation_id: element.clone(),
                facet: facet.clone(),
                from: from.clone(),
                to: c.value.clone(),
                // For a contract rule: drafts caught, drafts kept, and the caught ones' ids.
                runs: u32::try_from(c.caught.len()).unwrap_or(u32::MAX),
                evidence: c.caught.iter().take(hangar_core::tune::MAX_EVIDENCE).cloned().collect(),
                days: u32::try_from(ev.kept.len()).unwrap_or(u32::MAX),
                cost_usd: None,
                status: SuggestionStatus::Pending,
                reason: None,
                created_at: self.now(),
                decided_at: None,
            };
            if !self.inner.store.add_suggestion(s.clone()).await? {
                continue;
            }
            self.audit(
                "hangar",
                "suggestion.made",
                format!("suggestion:{}", s.id),
                json!({ "action": action, "facet": facet, "from": from, "to": c.value, "caught": c.caught, "support": c.support }),
            )
            .await;
            let why = match c.key {
                "only_for" => format!("only they used it, in {} drafts it kept", ev.kept.len()),
                "must_not_contain" => format!("you took that line out of {} drafts", c.caught.len()),
                _ => format!("it would have refused {} drafts you refused", c.caught.len()),
            };
            self.alert(
                Alert::new(AlertKind::Learning, Rules::learning_suggestion(&s.id)).at(format!("inbox/{}", s.id)),
                &format!("Tighten {name}?"),
                &format!("{}: {why}.", c.words),
            );
            self.inner.bus.publish("suggestion", Some(&s.id));
            made.push(s);
        }
        Ok(made)
    }

    /// Why a pending contract suggestion no longer holds, if it does not.
    pub(crate) async fn contract_no_longer(&self, s: &Suggestion) -> Option<String> {
        let action = action_of(s)?;
        if !self.registry().actions.contains_key(action) {
            return Some("the action is gone, or actions.yaml no longer loads".into());
        }
        let text = std::fs::read_to_string(self.layout().actions()).ok()?;
        let now = value_in(action, &s.facet, &text, &s.to).unwrap_or_default();
        let expected = if key_of(&s.facet) == Some("must_not_contain") { String::new() } else { s.from.clone() };
        if now != expected {
            return Some(format!("its contract changed: {} now", words(&s.facet, &now)));
        }
        match self.contract_candidates(action).await {
            Ok((c, _)) if c.iter().any(|c| format!("{FACET}{}", c.key) == s.facet && c.value == s.to) => None,
            Ok(_) => Some("what it was based on changed: it would no longer pass every kept draft, or catch enough".into()),
            Err(e) => Some(format!("it could not be checked again ({e})")),
        }
    }

    /// What a contract suggestion shows: the catches, the support, and since it was applied.
    pub(crate) async fn contract_view(&self, s: &Suggestion) -> Option<ContractView> {
        let action = action_of(s)?.to_string();
        let action_name = self.registry().actions.get(&action).map_or_else(|| action.clone(), |a| a.name.clone());
        let ev = self.contract_evidence(&action).await.ok()?;
        let removed: HashSet<&str> = ev.removed.iter().map(|r| r.draft_id.as_str()).collect();
        let caught = s
            .evidence
            .iter()
            .filter_map(|id| ev.drafts.get(id))
            .map(|d| Caught {
                draft_id: d.id.clone(),
                subject: d.subject.clone().unwrap_or_else(|| {
                    let line = d.body.lines().next().unwrap_or_default();
                    if line.chars().count() > 60 { format!("{}…", line.chars().take(60).collect::<String>()) } else { line.to_string() }
                }),
                how: if removed.contains(d.id.as_str()) { "removed" } else { "rejected" }.into(),
                at: d.decided_at.unwrap_or(d.created_at),
            })
            .collect();
        let support = match key_of(&s.facet) {
            Some("links") | Some("only_for") => {
                let mut m: BTreeMap<String, (HashSet<&str>, HashSet<&str>)> = BTreeMap::new();
                for v in serde_json::from_str::<Vec<String>>(&s.to).unwrap_or_default() {
                    m.entry(v).or_default();
                }
                for k in &ev.kept {
                    for (v, e) in m.iter_mut() {
                        let uses = if key_of(&s.facet) == Some("only_for") {
                            k.automation == *v
                        } else {
                            [k.target.as_deref().unwrap_or_default(), k.subject.as_deref().unwrap_or_default(), &k.body]
                                .iter()
                                .flat_map(|t| hangar_core::contract::links(t))
                                .any(|l| l.host.eq_ignore_ascii_case(v))
                        };
                        if uses {
                            e.0.insert(&k.draft_id);
                            e.1.insert(&k.run_id);
                        }
                    }
                }
                m.into_iter().map(|(v, (d, r))| (v, d.len(), r.len())).collect()
            }
            _ => vec![],
        };
        let since = match (s.status, s.decided_at) {
            (SuggestionStatus::Applied, Some(at)) => {
                let rule = words(&s.facet, &s.to);
                let rule = rule.trim_start_matches("never contains ").to_string();
                let after: Vec<&Draft> = ev.drafts.values().filter(|d| d.created_at >= at).collect();
                let refused = after
                    .iter()
                    .filter(|d| {
                        d.status == DraftStatus::Rejected
                            && d.outcome.as_deref().is_some_and(|o| o.starts_with("Refused") && o.contains(&rule))
                    })
                    .count();
                Some((after.len(), refused))
            }
            _ => None,
        };
        Some(ContractView { action, action_name, caught, support, kept: ev.kept.len(), approved: ev.approved, since })
    }

    /// Look at every action, and suggest where its drafts show a tighter rule.
    pub async fn check_contracts(&self) -> usize {
        let ids: Vec<String> = self.registry().actions.keys().cloned().collect();
        let mut made = 0;
        for id in ids {
            match self.suggest_contract(&id).await {
                Ok(s) => made += s.len(),
                Err(e) => tracing::warn!("could not judge {id}'s contract: {e}"),
            }
        }
        made
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "a:\n  name: A\n  contract:\n    must_not_contain: [\"(binding)\"]\n    max_chars: 900\nb:\n  name: B\n";

    #[test]
    fn words_say_each_rule() {
        let w = |k: &str, v: &str| words(&format!("{FACET}{k}"), v);
        assert_eq!(w("links", "[]"), "no links");
        assert_eq!(w("links", "[\"github.com\", \"x.org\"]"), "links only to github.com, x.org");
        assert_eq!(w("only_for", "[\"vote\"]"), "only for vote");
        assert_eq!(w("max_chars", "800"), "at most 800 characters");
        assert_eq!(w("max_chars", ""), "no rule");
        assert_eq!(w("must_not_contain", ""), "no such rule");
        assert_eq!(w("must_not_contain", "Thanks"), "never contains “Thanks”");
        assert_eq!(w("targets", "x"), "x");
        assert_eq!(key_of("trigger.schedule"), None);
    }

    #[test]
    fn a_phrase_is_added_to_and_taken_from_the_list_as_written() {
        let f = format!("{FACET}must_not_contain");
        let added = rewrite("a", &f, SRC, "", "Thanks", "actions.yaml").expect("added");
        assert!(added.contains("    must_not_contain: [\"(binding)\", \"Thanks\"]\n"), "{added}");
        assert_eq!(value_in("a", &f, &added, "Thanks").as_deref(), Some("Thanks"));
        assert!(matches!(rewrite("a", &f, &added, "", "Thanks", "x"), Err(EngineError::Conflict(_))), "already there");
        assert_eq!(rewrite("a", &f, &added, "Thanks", "", "x").expect("removed"), SRC, "only that item goes");
        assert!(matches!(rewrite("a", &f, SRC, "Thanks", "", "x"), Err(EngineError::Conflict(_))), "not there");
        assert!(matches!(rewrite("b", &f, SRC, "Thanks", "", "x"), Err(EngineError::Conflict(_))), "no list");
        let only = rewrite("b", &f, SRC, "", "Thanks", "x").expect("a new list");
        assert!(only.ends_with("b:\n  name: B\n  contract:\n    must_not_contain: [\"Thanks\"]\n"), "{only}");
        assert_eq!(rewrite("b", &f, &only, "Thanks", "", "x").expect("back"), SRC, "the list and the contract Hangar added go");
        let empty = SRC.replace("[\"(binding)\"]", "[]");
        assert!(rewrite("a", &f, &empty, "", "Thanks", "x").expect("into an empty list").contains("must_not_contain: [\"Thanks\"]"));
        let block = SRC.replace("[\"(binding)\"]", "\n      - x");
        assert!(rewrite("a", &f, &block, "", "Thanks", "x").is_err(), "a block list is not edited");
    }

    #[test]
    fn a_key_changes_only_from_what_the_suggestion_saw() {
        let f = format!("{FACET}max_chars");
        assert!(rewrite("a", &f, SRC, "900", "600", "x").expect("lower").contains("    max_chars: 600\n"));
        assert!(matches!(rewrite("a", &f, SRC, "1200", "600", "x"), Err(EngineError::Conflict(m)) if m.contains("is 900 now")));
        assert!(matches!(rewrite("b", &f, SRC, "900", "600", "x"), Err(EngineError::Conflict(m)) if m.contains("is not set now")));
        let one_line = "a:\n  contract: { max_chars: 900 }\n";
        assert!(matches!(rewrite("a", &f, one_line, "900", "600", "x"), Err(EngineError::Invalid(m)) if m.contains("one line")));
        assert!(rewrite("a", "trigger.schedule", SRC, "", "x", "x").is_err());
        assert_eq!(value_in("a", "trigger.schedule", SRC, ""), None);
    }
}
