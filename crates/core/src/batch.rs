//! Deciding similar drafts as one batch (#45): the pure parts.
//!
//! A batch is many single decisions, never one wider one. Which drafts may be
//! in one is **computed**, never stored, by the one function [`alone`]: the
//! Inbox's list and the batch route both ask it, so a page that is out of date
//! can never batch a draft that must stay alone. The engine
//! (`hangar_engine::batch`) gathers the facts and runs each decision through
//! the same per-draft path the Inbox uses.

use std::collections::HashSet;

use crate::enums::{DraftStatus, Policy};
use crate::model::Draft;
use crate::remote::{Refusal, action_refusal};
use crate::spec::action::{ActionKind, ActionSpec};
use crate::spec::connector::ConnectorSpec;
use crate::str_enum;

/// The most drafts one batch request may name.
pub const MAX_BATCH: usize = 50;

/// The fewest drafts the Inbox shows as one group row.
pub const MIN_GROUP: usize = 2;

str_enum! {
    /// Why a draft must be decided on its own. The first that holds, in this order.
    pub enum Alone {
        Unknown => "unknown",
        NotPending => "not_pending",
        Shadow => "shadow",
        Held => "held",
        Flagged => "flagged",
        Policy => "policy",
        Contract => "contract",
        ContractEdited => "contract_edited",
        ReviewAlone => "review_alone",
        NeverAuto => "never_auto",
        Destructive => "destructive",
        Manual => "manual",
        DraftOnly => "draft_only",
        Unchecked => "unchecked",
        NoRecipient => "no_recipient",
        NewRecipient => "new_recipient",
    }
}

impl Alone {
    /// In words, for a skipped draft in a batch's result.
    pub fn reason(self) -> &'static str {
        match self {
            Alone::Unknown => "its action is not in actions.yaml, or its connector is not in connectors.yaml",
            Alone::NotPending => "it is not waiting for a decision any more",
            Alone::Shadow => "its automation is in shadow mode",
            Alone::Held => "its automation is held after a possible prompt injection",
            Alone::Flagged => "its case is flagged for possible prompt injection",
            Alone::Policy => "its policy is not approve: Hangar held it for you",
            Alone::Contract => "it breaks its action's contract",
            Alone::ContractEdited => "its action's definition changed after it was proposed",
            Alone::ReviewAlone => "its action says review_alone: true",
            Alone::NeverAuto => "its action says never_auto: true",
            Alone::Destructive => "its action sends with a destructive tool of its connector",
            Alone::Manual => "its action is carried out by hand",
            Alone::DraftOnly => "its action can only create a draft in an outbox",
            Alone::Unchecked => "Hangar has not checked where it goes",
            Alone::NoRecipient => "it names nobody and nowhere to check",
            Alone::NewRecipient => "it goes to somebody this automation has not sent this action to before",
        }
    }
}

/// What the engine read about one draft.
#[derive(Debug)]
pub struct Facts<'a> {
    pub draft: &'a Draft,
    pub action: Option<&'a ActionSpec>,
    pub connector: Option<&'a ConnectorSpec>,
    /// Its automation is held, or Hangar could not read whether it is (fails closed).
    pub held: bool,
    /// Its case is flagged, or its run cannot be read (fails closed).
    pub flagged: bool,
    /// It breaks its action's contract (or hides text from the Inbox).
    pub contract_broken: bool,
    /// Its action's definition changed after the draft was proposed.
    pub contract_edited: bool,
    /// Recipients this automation has already sent this action to, from drafts that went out ([`recipients`]).
    pub known: &'a HashSet<String>,
}

/// The one rule: why `f.draft` must stay alone, or `None` when it may be in a batch.
pub fn alone(f: &Facts) -> Option<Alone> {
    let d = f.draft;
    let Some(a) = f.action else { return Some(Alone::Unknown) };
    if d.status != DraftStatus::Pending {
        return Some(Alone::NotPending);
    }
    if d.shadow {
        return Some(Alone::Shadow);
    }
    if f.held {
        return Some(Alone::Held);
    }
    if f.flagged {
        return Some(Alone::Flagged);
    }
    if d.policy != Policy::Approve {
        return Some(Alone::Policy);
    }
    if f.contract_broken {
        return Some(Alone::Contract);
    }
    if f.contract_edited {
        return Some(Alone::ContractEdited);
    }
    if a.review_alone {
        return Some(Alone::ReviewAlone);
    }
    if a.never_auto {
        return Some(Alone::NeverAuto);
    }
    // `never_remote` is about chats, not batches: only what could make a send irreversible counts here.
    if matches!(action_refusal(Some(a), f.connector), Some(Refusal::Destructive | Refusal::UnknownConnector)) {
        return Some(Alone::Destructive);
    }
    match &a.kind {
        ActionKind::Manual => return Some(Alone::Manual),
        ActionKind::Agent { send: None, .. } => return Some(Alone::DraftOnly),
        _ => {}
    }
    if d.delivery.as_ref().is_some_and(|x| x.checking() || x.unchecked.is_some()) {
        return Some(Alone::Unchecked);
    }
    let to = recipients(d);
    if to.is_empty() {
        return Some(Alone::NoRecipient);
    }
    if to.iter().any(|r| !f.known.contains(r)) {
        return Some(Alone::NewRecipient);
    }
    None
}

/// Who a draft goes to, normalised: the people the run named and the people on the
/// message it replies to (as Hangar read it); only when there are none, its target.
pub fn recipients(d: &Draft) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    if let Some(x) = &d.delivery {
        out.extend(x.to.iter().chain(&x.cc).cloned());
        if let Some(r) = &x.resolved {
            out.push(r.sender.clone());
            out.extend(r.to.iter().chain(&r.cc).cloned());
        }
    }
    if out.is_empty() {
        out.extend(d.target.iter().cloned());
    }
    let mut out: Vec<String> = out.iter().map(|s| address(s)).filter(|s| !s.is_empty()).collect();
    out.sort();
    out.dedup();
    out
}

/// `Name <a@b.c>` is `a@b.c`; everything is lower case and trimmed.
fn address(s: &str) -> String {
    let inner = match (s.find('<'), s.rfind('>')) {
        (Some(a), Some(b)) if a < b => &s[a + 1..b],
        _ => s,
    };
    inner.trim().to_lowercase()
}

/// The group a draft belongs to when it may be batched: one automation, one action.
pub fn group_key(d: &Draft) -> String {
    format!("group:{}:{}", d.automation_id, d.action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DeliveryTarget, ResolvedMessage};

    fn draft() -> Draft {
        Draft {
            id: "d".into(),
            run_id: "r".into(),
            automation_id: "a".into(),
            action: "x".into(),
            target: Some("example/lumen#7".into()),
            subject: None,
            body: "b".into(),
            rationale: None,
            policy: Policy::Approve,
            status: DraftStatus::Pending,
            outcome: None,
            created_at: chrono::Utc::now(),
            decided_at: None,
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: None,
            shadow: false,
        }
    }

    #[test]
    fn addresses_are_compared_by_the_address() {
        assert_eq!(address(" Dev List <DEV@Example.org> "), "dev@example.org");
        assert_eq!(address("plain@x.org"), "plain@x.org");
        assert_eq!(address("a > b < c"), "a > b < c");
    }

    #[test]
    fn recipients_come_from_the_delivery_then_the_target() {
        let mut d = draft();
        assert_eq!(recipients(&d), ["example/lumen#7"]);
        d.delivery = Some(DeliveryTarget {
            to: vec!["B <b@x.org>".into()],
            cc: vec!["a@x.org".into(), "A@X.org".into()],
            resolved: Some(ResolvedMessage {
                subject: String::new(),
                sender: "S <s@x.org>".into(),
                to: vec!["b@x.org".into()],
                cc: vec![],
                date: None,
                thread_id: None,
                url: None,
            }),
            ..Default::default()
        });
        assert_eq!(recipients(&d), ["a@x.org", "b@x.org", "s@x.org"], "sorted, de-duplicated, target ignored once people are named");
        d.delivery = None;
        d.target = Some("  ".into());
        assert!(recipients(&d).is_empty());
        assert_eq!(group_key(&d), "group:a:x");
        assert_eq!(Alone::NewRecipient.to_string(), "new_recipient");
    }
}
