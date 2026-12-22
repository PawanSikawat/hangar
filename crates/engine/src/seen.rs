//! "Act on exactly what was seen" (#62): the engine's side of `hangar_core::seen`.
//!
//! One place computes the current fingerprint (`seen`) of every kind of decidable item
//! ([`Subject`]), and one place compares it with the one a decision sent back. A decision made on an
//! item that changed after it was drawn decides nothing and says so; one that sends no `seen` decides
//! nothing either. Drafts are compared inside their own claim (`drafts.rs`); every other kind goes
//! through [`Engine::guarded`], which compares and decides under one gate.
//!
//! Callers that do not go through a route (the demo's seeding, the engine's own autopilot clearing a
//! proposal, tests) call the engine's decision functions directly and carry no `seen`: nothing the
//! owner saw is being decided there.

use std::future::Future;

use hangar_core::contract::{DraftText, RuleCheck};
use hangar_core::enums::DraftStatus;
use hangar_core::model::Draft;
use hangar_core::seen as core;
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// One decidable item, named the way a decision names it.
#[derive(Debug, Clone, Copy)]
pub enum Subject<'a> {
    /// A draft, by id.
    Draft(&'a str),
    /// A need row, by its key.
    Need(&'a str),
    /// A proposed rule, by id.
    Proposal(&'a str),
    /// A suggested setting, by id.
    Suggestion(&'a str),
    /// A run that waits for the owner (a hold to look at, a block to retry), by id.
    Run(&'a str),
    /// An exact change to a file (a grant), by the file's owner: compared where it is written
    /// ([`Engine::add_grant_seen`]), not here.
    Change(&'a str),
}

impl Subject<'_> {
    fn parts(&self) -> (&'static str, &str) {
        match *self {
            Subject::Draft(id) => ("draft", id),
            Subject::Need(key) => ("need", key),
            Subject::Proposal(id) => ("proposal", id),
            Subject::Suggestion(id) => ("suggestion", id),
            Subject::Run(id) => ("run", id),
            Subject::Change(id) => ("change", id),
        }
    }
}

impl Engine {
    /// The action's contract against the draft's text now: what the Inbox shows beside it.
    pub fn contract_checks(&self, d: &Draft) -> Vec<RuleCheck> {
        let reg = self.registry();
        let named: Vec<String> = d.delivery.iter().flat_map(|x| x.to.iter().chain(&x.cc)).cloned().collect();
        reg.actions
            .get(&d.action)
            .and_then(|a| a.contract.as_ref())
            .map(|c| {
                c.evaluate(&DraftText {
                    automation: &d.automation_id,
                    target: d.target.as_deref(),
                    subject: d.subject.as_deref(),
                    body: &d.body,
                    recipients: &named,
                })
            })
            .unwrap_or_default()
    }

    /// Whether the draft's case is flagged for possible prompt injection (#2).
    pub async fn draft_flagged(&self, d: &Draft) -> bool {
        let run = self.inner.store.get_run(&d.run_id).await.ok();
        match run.as_ref().and_then(|r| r.case_id.as_deref()) {
            Some(c) => self.inner.store.get_case(c).await.is_ok_and(|c| c.flag.is_some()),
            None => false,
        }
    }

    /// The draft's `seen` as it is now.
    pub async fn draft_seen(&self, d: &Draft) -> String {
        self.draft_seen_as(d, d.status).await
    }

    /// The draft's `seen` as it would be in `status`: a draft the gate has just claimed is compared
    /// as the state it was claimed from.
    pub async fn draft_seen_as(&self, d: &Draft, status: DraftStatus) -> String {
        core::draft_as(d, status, &self.contract_checks(d), self.draft_flagged(d).await)
    }

    /// The current `seen` of an item. A need that is no longer there has changed.
    pub async fn seen_of(&self, s: Subject<'_>) -> Result<String> {
        match s {
            Subject::Draft(id) => Ok(self.draft_seen(&self.inner.store.get_draft(id).await?).await),
            Subject::Need(key) => match self.needs_all().await.iter().find(|n| n.key == key) {
                Some(n) => Ok(core::need(n)),
                None => Err(EngineError::Conflict(core::CHANGED.into())),
            },
            Subject::Proposal(id) => {
                // The page's own read first: a proposal that went stale is read as it is shown.
                self.stale_skipped_proposals().await;
                let p = self.inner.store.get_proposal(id).await?;
                Ok(core::proposal(&p, self.proposal_question(&p).await.as_ref()))
            }
            Subject::Suggestion(id) => Ok(self.suggestion(id).await?.seen),
            Subject::Change(_) => Err(EngineError::Invalid("a change is compared where it is written".into())),
            Subject::Run(id) => {
                let run = self.inner.store.get_run(id).await?;
                let trip = self.run_trip(&run).await?;
                let question = self.run_question(&run, trip.as_ref()).await;
                let trip_json = trip.as_ref().and_then(|t| serde_json::to_string(t).ok());
                Ok(core::run(&core::RunFacts {
                    id: &run.id,
                    automation: &run.automation_id,
                    status: run.status.as_str(),
                    error: run.error.as_deref(),
                    case: run.case_id.as_deref(),
                    trip: trip_json.as_deref(),
                    question: question.as_ref(),
                }))
            }
        }
    }

    /// Whether a draft decision that names what it was made on no longer matches the draft, which is
    /// compared as it would be in `status` (a draft the gate has claimed is compared as it was).
    pub(crate) async fn seen_differs(&self, origin: &crate::remote::Origin, d: &Draft, status: DraftStatus) -> bool {
        match &origin.expect {
            Some(h) => *h != self.draft_seen_as(d, status).await,
            None => false,
        }
    }

    /// The refusal for a draft decision that no longer matches what was seen, recorded.
    pub(crate) async fn seen_refusal(&self, id: &str, why: &str) -> EngineError {
        self.refused(Subject::Draft(id), why).await;
        EngineError::Conflict(core::CHANGED.into())
    }

    /// The refusal for a decision that sent no `seen`: recorded, and never a pass.
    pub async fn refuse_missing(&self, s: Subject<'_>) -> EngineError {
        self.refused(s, "missing").await;
        EngineError::Invalid(core::MISSING.into())
    }

    /// Record a refused decision: the audit log and a friction event with no text in it.
    async fn refused(&self, s: Subject<'_>, why: &str) {
        let (kind, id) = s.parts();
        self.friction(hangar_core::friction::Kind::ActionRefused, |e| e.element = hangar_core::friction::Tag::new("seen").ok());
        self.audit("me", "decision.refused", format!("{kind}:{id}"), json!({ "why": why })).await;
    }

    /// Refuse unless `seen` is the item's current fingerprint: a missing one is a refusal, never a
    /// pass.
    pub async fn require_seen(&self, s: Subject<'_>, seen: Option<&str>) -> Result<()> {
        // An item that is not there is not found, whatever was sent.
        let current = self.seen_of(s).await;
        let Some(seen) = seen.filter(|s| !s.is_empty()) else {
            current?;
            return Err(self.refuse_missing(s).await);
        };
        if current? != seen {
            self.refused(s, "changed").await;
            return Err(EngineError::Conflict(core::CHANGED.into()));
        }
        Ok(())
    }

    /// Decide only what was seen: compare `seen` with the item's current fingerprint and, when it
    /// matches, run `decide`, both under one gate, so two decisions cannot both pass on one
    /// fingerprint. On a refusal `decide` never runs.
    pub async fn guarded<T, F: Future<Output = Result<T>>>(&self, s: Subject<'_>, seen: Option<&str>, decide: F) -> Result<T> {
        let _one_at_a_time = self.inner.decisions.lock().await;
        self.require_seen(s, seen).await?;
        decide.await
    }
}

impl Engine {
    /// Answer a need row's question with one of its own choices (#62), on the row as it was drawn.
    /// Only the choices that act on the spot are here: a re-check, a test message, a safety check
    /// again. The others open a page or a dialog, which makes its own decision on what it shows
    /// (Fix… on the previewed change, a grant on its diff).
    pub async fn answer_need(&self, key: &str, choice: &str, seen: Option<&str>) -> Result<serde_json::Value> {
        use hangar_core::needs::NeedKind;
        self.guarded(Subject::Need(key), seen, async {
            let need =
                self.needs_all().await.into_iter().find(|n| n.key == key).ok_or_else(|| EngineError::Conflict(core::CHANGED.into()))?;
            let offered = need.question.as_ref().is_some_and(|q| q.choices.iter().any(|c| c.id == choice));
            if !offered {
                return Err(EngineError::Invalid(format!("this row does not offer “{choice}”")));
            }
            let subject = need.subject.as_deref().unwrap_or_default();
            match (need.kind, choice) {
                (NeedKind::Health, "recheck") => {
                    if subject == "app" {
                        self.health_all().await;
                    } else {
                        self.automation_health(subject).await;
                    }
                    Ok(json!({ "checked": true }))
                }
                (NeedKind::Channel, "test") => {
                    let channel = subject.parse().map_err(|e: hangar_core::enums::UnknownVariant| EngineError::Invalid(e.to_string()))?;
                    Ok(json!({ "code": self.test_alert_channel(channel).await? }))
                }
                (NeedKind::VerifyFailed, "reverify") => {
                    let agent = subject.parse().map_err(|e: hangar_core::enums::UnknownVariant| EngineError::Invalid(e.to_string()))?;
                    self.start_agent_verification(agent)?;
                    Ok(json!({ "started": true }))
                }
                _ => Err(EngineError::Invalid(format!("“{choice}” is answered on its own page, not here"))),
            }
        })
        .await
    }
}
