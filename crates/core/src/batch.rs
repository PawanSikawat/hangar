//! Deciding similar drafts as one batch (#45): the pure parts.
//!
//! A batch is many single decisions, never one wider one. Which drafts may be
//! in one is **computed**, never stored, by the one function [`alone`]: the
//! Inbox's list and the batch route both ask it, so a page that is out of date
//! can never batch a draft that must stay alone. The engine
//! (`hangar_engine::batch`) gathers the facts and runs each decision through
//! the same per-draft path the Inbox uses.

use std::collections::HashSet;

use crate::enums::AccessLevel;
use crate::enums::{DraftStatus, Policy};
use crate::model::Draft;
use crate::remote::names_tool;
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
        PageChange => "page_change",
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
            Alone::PageChange => "it changes a page that exists, which is decided on its own page with its diff",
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
    /// The action's policy for its automation as it is now (`None` when the automation is gone): a draft proposed
    /// under `approve` is not batched once the owner has switched the action to `never`.
    pub policy_now: Option<Policy>,
    /// It breaks its action's contract (or hides text from the Inbox).
    pub contract_broken: bool,
    /// Its action's definition is not the one it had when the draft was proposed (or was not recorded then).
    pub contract_edited: bool,
    /// Who this automation has already sent this action to, from drafts that went out ([`reaches`]).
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
    if d.policy != Policy::Approve || f.policy_now == Some(Policy::Never) {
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
    if d.page.as_ref().is_some_and(|p| p.mode.changes_existing()) {
        return Some(Alone::PageChange);
    }
    if a.never_auto {
        return Some(Alone::NeverAuto);
    }
    if send_is_irreversible(a, f.connector) {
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
    if d.page.as_ref().is_some_and(|p| !p.approvable() || p.unchecked.is_some()) {
        return Some(Alone::Unchecked);
    }
    let to = reaches(d);
    if to.is_empty() {
        return Some(Alone::NoRecipient);
    }
    if to.iter().any(|r| !f.known.contains(r)) {
        return Some(Alone::NewRecipient);
    }
    None
}

/// Who a send reaches, normalised: the people it is addressed to and copied to, as it will go; only
/// when it is addressed to nobody and replies to no message, its target. This one function says who a
/// draft reaches for the Inbox, for the new-recipient check and for the set of people already sent to,
/// so what the owner is shown is what is checked.
pub fn reaches(d: &Draft) -> Vec<String> {
    reaches_of(d.target.as_deref(), d.delivery.as_ref())
}

/// [`reaches`] from the two fields it reads, for a caller that read only those (the people already sent to).
pub fn reaches_of(target: Option<&str>, delivery: Option<&crate::model::DeliveryTarget>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    if let Some(x) = delivery {
        out.extend(x.to.iter().chain(&x.cc).cloned());
        if out.is_empty() && x.message_id.is_none() {
            out.extend(target.map(str::to_string));
        }
    } else {
        out.extend(target.map(str::to_string));
    }
    let mut out: Vec<String> = out.iter().map(|s| address(s)).filter(|s| !s.is_empty()).collect();
    out.sort();
    out.dedup();
    out
}

/// Whether the action's send (or draft) tool is one its connector files as destructive, or its connector is
/// not known so that cannot be told. Nothing else decides this: no other flag of the action can end it early.
pub fn send_is_irreversible(action: &ActionSpec, connector: Option<&ConnectorSpec>) -> bool {
    // A page that is published and cannot be deleted through the connector is not taken back (#90).
    if let ActionKind::Page { provider, publish, .. } = &action.kind {
        return connector.is_none()
            || (*provider == crate::page::Provider::Confluence && publish.unwrap_or_default() == crate::page::Publish::Current);
    }
    let ActionKind::Agent { send, draft, .. } = &action.kind else { return false };
    let Some(c) = connector else { return true };
    let destructive = c.levels.get(&AccessLevel::Destructive).map(Vec::as_slice).unwrap_or_default();
    [send, draft].into_iter().flatten().any(|tool| destructive.iter().any(|e| names_tool(e, tool)))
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
            page: None,
        }
    }

    #[test]
    fn addresses_are_compared_by_the_address() {
        assert_eq!(address(" Dev List <DEV@Example.org> "), "dev@example.org");
        assert_eq!(address("plain@x.org"), "plain@x.org");
        assert_eq!(address("a > b < c"), "a > b < c");
    }

    fn action(yaml: &str) -> ActionSpec {
        crate::yaml::from_str(yaml).expect("an action")
    }

    fn gmail(destructive: &str) -> ConnectorSpec {
        crate::yaml::from_str(&format!("name: Gmail\nlevels:\n  read: [mcp__g__search]\n  destructive: [{destructive}]\n"))
            .expect("a connector")
    }

    /// No other flag of an action can end the check early: `never_remote` once did, before destructive was looked at.
    #[test]
    fn an_irreversible_send_is_found_whatever_else_the_action_says() {
        let send = |extra: &str| action(&format!("name: A\ntype: agent\nconnector: gmail\nsend: mcp__g__delete\n{extra}"));
        let destructive = gmail("mcp__g__delete");
        let harmless = gmail("mcp__g__other");
        for extra in ["", "never_remote: true\n", "never_auto: true\nnever_remote: true\n", "review_alone: true\n"] {
            assert!(send_is_irreversible(&send(extra), Some(&destructive)), "destructive: {extra}");
            assert!(send_is_irreversible(&send(extra), None), "no known connector: {extra}");
            assert!(!send_is_irreversible(&send(extra), Some(&harmless)), "a harmless one: {extra}");
        }
        let draft_only = action("name: A\ntype: agent\nconnector: gmail\ndraft: mcp__g__delete\n");
        assert!(send_is_irreversible(&draft_only, Some(&destructive)), "a draft tool counts too");
        assert!(!send_is_irreversible(&action("name: A\ntype: manual\nnever_remote: true\n"), None), "an action with no connector");
    }

    #[test]
    fn who_a_send_reaches_is_to_and_cc_then_the_target_of_a_message_to_nobody() {
        let mut d = draft();
        assert_eq!(reaches(&d), ["example/lumen#7"]);
        d.delivery = Some(DeliveryTarget {
            to: vec!["B <b@x.org>".into()],
            cc: vec!["a@x.org".into(), "A@X.org".into()],
            resolved: Some(ResolvedMessage {
                subject: String::new(),
                sender: "S <s@x.org>".into(),
                to: vec!["z@x.org".into()],
                cc: vec![],
                date: None,
                thread_id: None,
                url: None,
            }),
            ..Default::default()
        });
        assert_eq!(reaches(&d), ["a@x.org", "b@x.org"], "to and cc as sent; the message replied to adds nobody");
        d.delivery = Some(DeliveryTarget { message_id: Some("m".into()), ..Default::default() });
        assert!(reaches(&d).is_empty(), "a reply addressed to nobody reaches nobody Hangar can name");
        d.delivery = Some(DeliveryTarget::default());
        assert_eq!(reaches(&d), ["example/lumen#7"]);
        d.delivery = None;
        d.target = Some("  ".into());
        assert!(reaches(&d).is_empty());
        assert_eq!(group_key(&d), "group:a:x");
        assert_eq!(Alone::NewRecipient.to_string(), "new_recipient");
    }

    #[test]
    fn a_change_to_a_page_is_alone_and_a_page_with_no_undo_is_irreversible() {
        use crate::page::{Mode, PageBase, PageWrite};
        let action = |yaml: &str| -> ActionSpec { crate::yaml::from_str(yaml).expect("action") };
        let notion =
            action("name: N\ntype: page\nprovider: notion\nconnector: n\ncontract: { parents: ['1f2e3d4c5b6a47989a0b1c2d3e4f5a6b'] }");
        let wiki = action(
            "name: W\ntype: page\nprovider: confluence\nconnector: a\nsite: x.atlassian.net\nspace: '1'\ncontract: { parents: ['1'] }",
        );
        let wiki_draft = action(
            "name: W\ntype: page\nprovider: confluence\nconnector: a\npublish: draft\nsite: x.atlassian.net\nspace: '1'\ncontract: { parents: ['1'] }",
        );
        let conn: ConnectorSpec = crate::yaml::from_str("name: C\nlevels:\n  read: [x]\n").expect("connector");
        assert!(!send_is_irreversible(&notion, Some(&conn)) && !send_is_irreversible(&wiki_draft, Some(&conn)));
        assert!(send_is_irreversible(&wiki, Some(&conn)), "published, and the connector cannot delete it");
        assert!(send_is_irreversible(&notion, None), "no connector to judge it by");
        let mut d = draft();
        let known = HashSet::from(["p".to_string()]);
        let write = |mode| PageWrite {
            mode,
            page: "P".into(),
            own: false,
            resolved: Some(Default::default()),
            base: Some(PageBase { hash: "h".into(), read_at: chrono::Utc::now(), title: "T".into(), text: None, raw: None }),
            unchecked: None,
            written: None,
        };
        d.page = Some(write(Mode::Replace));
        let facts = |d: &Draft| {
            alone(&Facts {
                draft: d,
                action: Some(&notion),
                connector: Some(&conn),
                held: false,
                flagged: false,
                policy_now: Some(Policy::Approve),
                contract_broken: false,
                contract_edited: false,
                known: &known,
            })
        };
        assert_eq!(facts(&d), Some(Alone::PageChange));
        d.page = Some(write(Mode::Create));
        d.target = Some("P".into());
        assert_eq!(facts(&d), None, "a new page under a parent sent before may be batched");
        d.page.as_mut().expect("page").unchecked = Some("not read".into());
        assert_eq!(facts(&d), Some(Alone::Unchecked));
        assert_eq!(Alone::PageChange.reason().contains("own page"), true);
    }
}
