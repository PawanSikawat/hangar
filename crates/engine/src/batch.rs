//! Deciding similar drafts as one batch (#45).
//!
//! **A batch is many single decisions.** [`Engine::decide_batch`] takes the
//! exact list of (draft id, text hash) the owner saw and runs each draft through
//! the same per-draft path the Inbox uses (`decide_draft_in`,
//! `reject_draft_in`), one after another, with the hash as the "exactly what was
//! shown" check of #43. A draft that changed, was decided meanwhile, or must
//! stay alone is skipped and reported, never sent.
//!
//! **Grouping is computed, not stored.** [`Engine::batch_alone`] is the one
//! function that says whether a draft may be in a batch; [`Engine::draft_groups`]
//! (the Inbox's rows) and `decide_batch` (the route) both call it, and the route
//! asks again for every id at decide time, so a stale page cannot batch what
//! must stay alone.
//!
//! **The autopilot streak (#44).** Each batched approval is its own unchanged
//! approval in the owner's record: the owner saw every full text, and the same
//! `record_decision` runs for each. An undo of one batched draft is the single
//! `undo_send`, with everything that brings (the streak breaks, the friction
//! event, the autopilot stop for an automatic send).

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use hangar_core::batch::{self, Alone, Facts, MAX_BATCH, MIN_GROUP};
use hangar_core::enums::DraftStatus;
use hangar_core::model::Draft;
use hangar_core::remote::Via;
use hangar_core::spec::action::ActionKind;
use serde::{Deserialize, Serialize};

use crate::deliver::Deliver;
use crate::drafts::{DraftEdit, Origin, Together};
use crate::{Engine, EngineError, Result};

/// What the owner does with the drafts shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verb {
    Approve,
    Reject,
}

/// One draft as the owner saw it: its id and its `seen` ([`hangar_core::seen::draft`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Shown {
    pub id: String,
    pub seen: String,
}

/// Drafts the Inbox may decide together: one automation, one action.
#[derive(Debug, Clone)]
pub struct Group {
    pub key: String,
    pub automation_id: String,
    pub action: String,
    /// In the order the Inbox lists drafts, each with its `seen`: the fingerprint of exactly what the Inbox shows for it.
    pub drafts: Vec<(Draft, String)>,
}

/// A draft that was decided: where it stands after the decision.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Decided {
    pub id: String,
    pub status: DraftStatus,
    pub outcome: Option<String>,
}

/// A draft that was not decided, and why. Nothing was sent for it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Skipped {
    pub id: String,
    pub why: String,
}

/// What a batch came to: both lists, so a partial failure is never hidden.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct BatchResult {
    pub decided: Vec<Decided>,
    pub skipped: Vec<Skipped>,
    /// When the last undo window ends, for the drafts that wait in one.
    pub send_at: Option<chrono::DateTime<Utc>>,
}

/// Recipients each (automation, action) has already sent to: from drafts that went out.
pub(crate) type Known = HashMap<(String, String), HashSet<String>>;

impl<S: crate::Scope> Engine<S> {
    pub(crate) async fn known_recipients(&self) -> Result<Known> {
        let sent = self.inner.store.sent_reach().await?;
        let mut out: Known = HashMap::new();
        for r in &sent {
            out.entry((r.automation_id.clone(), r.action.clone()))
                .or_default()
                .extend(batch::reaches_of(r.target.as_deref(), r.delivery.as_ref()));
        }
        Ok(out)
    }

    /// Why `d` must stay alone, or `None` when it may be in a batch. The one
    /// function behind both the Inbox's groups and the batch route; anything it
    /// cannot read counts against the draft.
    pub(crate) async fn batch_alone(&self, reg: &crate::engine::CurrentPolicy, d: &Draft, known: &Known) -> Option<Alone> {
        let action = reg.action(&d.action);
        let connector = action.and_then(|a| match &a.kind {
            ActionKind::Agent { connector, .. } | ActionKind::Page { connector, .. } => reg.connector(connector),
            _ => None,
        });
        let run = self.inner.store.get_run(&d.run_id).await.ok();
        let held = match self.inner.store.trigger_state(&d.automation_id).await {
            Ok(t) => t.tripped_by.is_some(),
            Err(_) => true,
        };
        // A run that is gone, or an eval's, is not something a person approved in bulk: it stays alone.
        let flagged = match &run {
            None => true,
            Some(r) if r.is_eval() => true,
            Some(r) => match &r.case_id {
                Some(c) => self.inner.store.get_case(c).await.map_or(true, |c| c.flag.is_some()),
                None => false,
            },
        };
        // The action is not the one the draft was proposed against (a draft from before that was kept has no
        // record, and an unreadable one counts too): what it was checked against is not what is there now.
        let edited = match (self.inner.store.draft_action_hash(&d.id).await, action) {
            (Ok(Some(then)), Some(a)) => then != a.fingerprint(),
            _ => true,
        };
        let none = HashSet::new();
        let known = known.get(&(d.automation_id.clone(), d.action.clone())).unwrap_or(&none);
        batch::alone(&Facts {
            draft: d,
            action,
            connector,
            held,
            flagged,
            policy_now: reg.policy_now_of(&d.automation_id, &d.action),
            contract_broken: !crate::drafts::contract_violations(reg, d).is_empty(),
            contract_edited: edited,
            known,
        })
    }

    /// The groups the Inbox shows as one row each: waiting drafts of one
    /// automation and action that may all be decided together, at least
    /// [`MIN_GROUP`] of them. Computed on every call; nothing is stored.
    pub async fn draft_groups(&self) -> Result<Vec<Group>> {
        let reg = self.policy_now();
        let pending = self
            .inner
            .store
            .list_drafts(hangar_store::DraftFilter { statuses: vec![DraftStatus::Pending], uncapped: true, ..Default::default() })
            .await?;
        // A snoozed draft is not in a group while it is away (#50); it still waits, undecided.
        let pending = self.awake_drafts(pending).await;
        let known = self.known_recipients().await?;
        let mut groups: Vec<Group> = vec![];
        for d in pending {
            if self.batch_alone(&reg, &d, &known).await.is_some() {
                continue;
            }
            let key = batch::group_key(&d);
            let hash = self.draft_seen(&d).await;
            match groups.iter_mut().find(|g| g.key == key) {
                Some(g) => g.drafts.push((d, hash)),
                None => {
                    groups.push(Group { key, automation_id: d.automation_id.clone(), action: d.action.clone(), drafts: vec![(d, hash)] })
                }
            }
        }
        groups.retain(|g| g.drafts.len() >= MIN_GROUP);
        Ok(groups)
    }
}

impl Engine {
    /// Decide the drafts the owner saw, one by one, through the per-draft gate.
    /// `reason` is the rejection's reason, for [`Verb::Reject`].
    pub async fn decide_batch(&self, verb: Verb, shown: Vec<Shown>, reason: Option<String>) -> Result<BatchResult> {
        if shown.is_empty() {
            return Err(EngineError::Invalid("a batch names at least one draft".into()));
        }
        if shown.len() > MAX_BATCH {
            return Err(EngineError::Invalid(format!("a batch decides at most {MAX_BATCH} drafts at once")));
        }
        let mut seen = HashSet::new();
        if let Some(dup) = shown.iter().find(|s| !seen.insert(s.id.as_str())) {
            return Err(EngineError::Invalid(format!("draft {} is named twice", dup.id)));
        }
        let reg = self.policy_now();
        let known = self.known_recipients().await?;
        let mut out = BatchResult::default();
        // Read every draft first: all must be one automation's one action, and what is read now is
        // what is decided; each draft is read again, and its hash with it, at its own decision.
        let mut found: Vec<(&Shown, Draft)> = vec![];
        for s in &shown {
            match self.inner.store.get_draft(&s.id).await {
                Ok(d) => found.push((s, d)),
                Err(_) => out.skipped.push(Skipped { id: s.id.clone(), why: "it is not there any more".into() }),
            }
        }
        if let Some(first) = found.first().map(|(_, d)| batch::group_key(d))
            && found.iter().any(|(_, d)| batch::group_key(d) != first)
        {
            return Err(EngineError::Invalid("a batch is one automation's one action".into()));
        }
        // Each draft's undo window starts at its own claim and is the action's whole length, as for a single
        // approval: a batch never gives a draft less time to undo than approving it alone would.
        let together = Together { size: shown.len() as u32 };
        for (s, d) in found {
            // Asked again now, for this id, whatever the page showed.
            if let Some(why) = self.batch_alone(&reg, &d, &known).await {
                out.skipped.push(Skipped { id: d.id, why: format!("it must be decided on its own: {}", why.reason()) });
                continue;
            }
            let origin = Origin { via: Via::Inbox, expect: Some(s.seen.clone()) };
            let done = match verb {
                Verb::Approve => self.decide_draft_in(&d.id, DraftEdit::default(), Deliver::Send, origin, Some(&together)).await,
                Verb::Reject => self.reject_draft_in(&d.id, reason.clone(), origin, Some(&together), None).await,
            };
            match done {
                Ok(done) => {
                    if done.status == DraftStatus::Sending {
                        // The latest end: by then every draft that waits in a window has gone or been undone.
                        out.send_at = out.send_at.max(done.send_at);
                    }
                    out.decided.push(Decided { id: done.id, status: done.status, outcome: done.outcome });
                }
                Err(e) => out.skipped.push(Skipped { id: d.id, why: e.to_string() }),
            }
        }
        self.audit(
            "me",
            "draft.batch",
            "drafts".to_string(),
            serde_json::json!({ "verb": verb, "shown": shown.len(), "decided": out.decided.len(), "skipped": out.skipped.len() }),
        )
        .await;
        Ok(out)
    }
}
