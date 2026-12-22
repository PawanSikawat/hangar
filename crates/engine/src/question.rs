//! The engine's side of the one question type (#46): reading the store for
//! the facts each question rests on, and the context a recommendation is
//! judged in (held, tripwire). What to recommend is decided in
//! `hangar_core::question::ask` alone; nothing here, and no page, repeats it.

use std::collections::BTreeSet;

use hangar_core::analyse::{self, Proposal, ProposalStatus};
use hangar_core::model::Run;
use hangar_core::outside::{HostName, ProgramName};
use hangar_core::question::{Ctx, Facts, Grant, Question, Risk, Setting, ask};
use hangar_core::tune::SuggestionStatus;
use hangar_store::RunFilter;

use crate::definitions::GrantKind;
use crate::overview_run::{Cause, RefusedGroup};
use crate::tune::SuggestionView;
use crate::{Engine, health::INTERPRETERS};

/// How many earlier runs of an automation a refusal is counted over.
const EARLIER_RUNS: usize = 4;

impl Engine {
    /// The context a recommendation is judged in. A state Hangar cannot read counts as held: it fails closed.
    pub(crate) async fn question_ctx(&self, automation: Option<&str>, run: Option<&Run>) -> Ctx {
        let held = match automation {
            Some(a) => self.inner.store.trigger_state(a).await.map_or(true, |s| s.tripped_by.is_some()),
            None => false,
        };
        let tripwire = match run {
            Some(r) => self.held(r).await || self.tripped(&r.id).await,
            None => false,
        };
        Ctx { held, tripwire }
    }

    /// Questions for a run's refused groups that a one-click grant answers: the grant, or leaving it.
    pub async fn refused_questions(&self, run: &Run, groups: &mut [RefusedGroup]) {
        if groups.iter().all(|g| g.fix.is_none()) {
            return;
        }
        let ctx = self.question_ctx(Some(&run.automation_id), Some(run)).await;
        let earlier = self.earlier_causes(run).await;
        for g in groups.iter_mut() {
            let Some(fix) = &g.fix else { continue };
            // Outside text (a host from a transcript) is validated before it is named in a sentence.
            let (grant, value) = match fix.kind {
                GrantKind::Tool => (Grant::Program, ProgramName::parse(&fix.value).map(|p| p.as_str().to_string())),
                GrantKind::Host => (Grant::Host, HostName::parse(&fix.value).map(|h| h.as_str().to_string())),
            };
            let Ok(value) = value else { continue };
            let runs_with = 1 + earlier.iter().filter(|c| c.contains(&g.cause)).count();
            let facts = Facts::Refused {
                automation: run.automation_id.clone(),
                grant,
                risky: grant == Grant::Program && INTERPRETERS.contains(&value.as_str()),
                value,
                runs_with,
                runs_checked: 1 + earlier.len(),
            };
            g.question = Some(ask(&facts, ctx));
        }
    }

    /// The causes of refusal in the automation's runs before this one, newest first.
    async fn earlier_causes(&self, run: &Run) -> Vec<BTreeSet<Cause>> {
        let filter = RunFilter { automation_id: Some(run.automation_id.clone()), limit: Some(EARLIER_RUNS + 1), ..Default::default() };
        let runs = self.inner.store.list_runs(filter).await.unwrap_or_default();
        let granted = crate::overview_run::granted_programs(&self.registry(), &run.automation_id);
        runs.into_iter()
            .filter(|r| r.id != run.id && r.created_at <= run.created_at)
            .take(EARLIER_RUNS)
            .map(|r| {
                let transcript = std::fs::read_to_string(self.inner.layout.run_dir(&r.id).join("transcript.jsonl")).unwrap_or_default();
                crate::overview_run::scan(&transcript, &granted).3.into_keys().collect()
            })
            .collect()
    }

    /// The question on a run's page: the hold waiting for a look, else a run blocked before it started.
    pub async fn run_question(&self, run: &Run, trip: Option<&crate::hold::RunTrip>) -> Option<Question> {
        if run.is_eval() {
            return None;
        }
        if let Some(t) = trip.filter(|t| t.waiting) {
            let facts = Facts::Held { automation: run.automation_id.clone(), signals: Some(t.signals.len()) };
            return Some(ask(&facts, Ctx { held: t.held, tripwire: true }));
        }
        if run.status != hangar_core::enums::RunStatus::Blocked {
            return None;
        }
        let ctx = self.question_ctx(Some(&run.automation_id), Some(run)).await;
        // A held automation refuses a retry: nothing is recommended for it here.
        let report = self.cached_health(&format!("automation:{}", run.automation_id)).filter(|_| !ctx.held);
        let failing = report.as_ref().map_or(0, |r| r.checks.iter().filter(|c| c.status == hangar_core::enums::CheckStatus::Fail).count());
        let passing = report.map(|_| failing == 0);
        Some(ask(&Facts::Blocked { automation: run.automation_id.clone(), passing, failing }, ctx))
    }

    /// The question a pending suggested setting asks. `None` once it is decided.
    pub(crate) async fn suggestion_question(&self, v: &SuggestionView) -> Option<Question> {
        use hangar_core::analyse::{EXECUTOR_MODEL, LIFECYCLE_STALE, TRIGGER_SCHEDULE};
        let s = &v.suggestion;
        if s.status != SuggestionStatus::Pending {
            return None;
        }
        let runs = s.runs as usize;
        let (setting, basis, days) = if let Some(a) = &v.autopilot {
            (Setting::Autopilot, a.count, a.days)
        } else if crate::autopilot::action_of(s).is_some() {
            // An autopilot whose record cannot be read: its basis is unknown.
            (Setting::Autopilot, 0, 0)
        } else if crate::contract_tune::action_of(s).is_some() {
            (Setting::Contract, runs, s.days)
        } else if crate::cap_tune::connector_of(s).is_some() {
            (Setting::Connector, runs, s.days)
        } else if hangar_core::limits::Kind::of_facet(&s.facet).is_some() {
            (Setting::Limit, runs, s.days)
        } else if s.facet == LIFECYCLE_STALE.id {
            (Setting::Reminder, s.evidence.len(), s.days)
        } else if s.facet == EXECUTOR_MODEL.id {
            let evals = match s.evidence.first() {
                Some(set) if !set.starts_with(hangar_core::trial::TRIAL_PREFIX) => match self.inner.store.get_eval_set(set).await {
                    Ok(set) if set.status == hangar_core::eval::SetStatus::Done => set.results.len(),
                    _ => 0,
                },
                _ => 0,
            };
            (Setting::Model, evals, s.days)
        } else if s.facet == TRIGGER_SCHEDULE.id {
            (Setting::Schedule, runs, s.days)
        } else {
            (Setting::Other, 0, 0)
        };
        let ctx = self.question_ctx(Some(&s.automation_id), None).await;
        let facts = Facts::Suggestion { setting, name: v.name.clone(), basis, days, from: v.from_words.clone(), to: v.to_words.clone() };
        Some(ask(&facts, ctx))
    }

    /// The question a pending proposed guideline asks, from its latest check.
    pub async fn proposal_question(&self, p: &Proposal) -> Option<Question> {
        if p.status != ProposalStatus::Pending {
            return None;
        }
        let automation = p.element.strip_prefix("automation:").unwrap_or(&p.element).to_string();
        let breaks = match self.inner.store.proposal_eval_sets(&p.id).await {
            Ok(sets) => sets
                .into_iter()
                .next()
                .filter(|s| s.status == hangar_core::eval::SetStatus::Done && s.rule.as_deref() == Some(p.rule.as_str()))
                .map(|s| s.results.iter().filter(|r| r.verdict == Some(hangar_core::eval::Verdict::Breaks)).count()),
            Err(_) => None,
        };
        let risk = match p.risk {
            analyse::Risk::Low => Risk::Low,
            analyse::Risk::Medium => Risk::Medium,
            analyse::Risk::Security => Risk::Security,
        };
        let ctx = self.question_ctx(Some(&automation), None).await;
        Some(ask(&Facts::Proposal { automation, risk, evidence: p.evidence.len(), breaks }, ctx))
    }
}
