//! The engine's side of the one question type (#46): reading the store for
//! the facts each question rests on, and the context a recommendation is
//! judged in (held, tripwire). What to recommend is decided in
//! `hangar_core::question::ask` alone; nothing here, and no page, repeats it.

use std::collections::{BTreeSet, HashSet};

use hangar_core::analyse::{self, Proposal, ProposalStatus};
use hangar_core::model::Run;
use hangar_core::outside::{HostName, ProgramName};
use hangar_core::question::{BlockCause, Checks, Ctx, Facts, Grant, Question, Risk, Setting, ask};
use hangar_core::tune::SuggestionStatus;
use hangar_store::RunFilter;

use crate::definitions::GrantKind;
use crate::overview_run::{Cause, RefusedGroup};
use crate::tune::SuggestionView;
use crate::{Engine, health::INTERPRETERS};

/// How many earlier runs of an automation a refusal is counted over.
const EARLIER_RUNS: usize = 4;
/// How far back to look for them: runs that do not count (tripped, flagged, a repeat of one input) are skipped over.
const SCAN_RUNS: usize = 60;

impl<S: crate::Scope> Engine<S> {
    /// The context a recommendation is judged in. `held` is the automation's hold; `tripwire` is about the
    /// run itself: it tripped, its case is flagged or it reported an injection. A state Hangar cannot read
    /// counts as held and as tripped: it fails closed.
    pub async fn question_ctx(&self, automation: Option<&str>, run: Option<&Run>) -> Ctx {
        let held = match automation {
            Some(a) => self.inner.store.trigger_state(a).await.map_or(true, |s| s.tripped_by.is_some()),
            None => false,
        };
        let tripwire = match run {
            Some(r) => self.suspect(r).await,
            None => false,
        };
        Ctx { held, tripwire }
    }

    /// Whether the run itself shows signs of steering: it tripped, its case is flagged, or it reported an injection.
    async fn suspect(&self, run: &Run) -> bool {
        if run.findings.iter().any(|f| f.injection == Some(true)) || self.tripped(&run.id).await {
            return true;
        }
        match &run.case_id {
            Some(c) => self.inner.store.get_case(c).await.map_or(true, |c| c.flag.is_some()),
            None => false,
        }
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
            // A host that is only an offer (a tail after command output the call's input does not name) is
            // never repeat evidence, so it cannot build a recommendation.
            let runs_with = if g.offer_only { 1 } else { 1 + earlier.iter().filter(|c| c.contains(&g.cause)).count() };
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

    /// The causes of refusal in the automation's runs up to this one, newest first, counting a run only when
    /// it can be taken as evidence: it did not trip, was not flagged and reported no injection, is no eval
    /// or trial, and is a different input from every other run counted (a re-run or a retry of one event or
    /// case is the same input). A hostile message repeated in several runs cannot build the signal.
    async fn earlier_causes(&self, run: &Run) -> Vec<BTreeSet<Cause>> {
        let filter = RunFilter {
            automation_id: Some(run.automation_id.clone()),
            created_until: Some(run.created_at),
            limit: Some(SCAN_RUNS),
            ..Default::default()
        };
        let runs = self.inner.store.list_runs(filter).await.unwrap_or_default();
        let granted = crate::overview_run::granted_programs(&self.registry(), &run.automation_id);
        let mut inputs: HashSet<String> = HashSet::from([input_of(run)]);
        let mut out = Vec::new();
        for r in runs {
            if out.len() == EARLIER_RUNS {
                break;
            }
            if r.id == run.id || r.is_eval() || self.suspect(&r).await || !inputs.insert(input_of(&r)) {
                continue;
            }
            let transcript = std::fs::read_to_string(self.inner.layout.run_dir(&r.id).join("transcript.jsonl")).unwrap_or_default();
            let (.., refused, offers) = crate::overview_run::scan_offers(&transcript, &granted);
            out.push(refused.into_keys().filter(|c| !matches!(c, Cause::Host(h) if offers.contains(h))).collect());
        }
        out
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
        // Only a block by the automation's own checks is answered by them; a held automation refuses a retry, so
        // it is given no report to retry on.
        let cause = if run.error.as_deref().is_some_and(|e| e.starts_with("Preflight checks failed:")) {
            BlockCause::Preflight
        } else {
            BlockCause::Other
        };
        let blocked_at = run.finished_at.unwrap_or(run.created_at);
        let checks = self.cached_health(&format!("automation:{}", run.automation_id)).filter(|_| !ctx.held).map(|r| Checks {
            newer: r.checked_at > blocked_at,
            failing: r.checks.iter().filter(|c| c.status == hangar_core::enums::CheckStatus::Fail).count(),
        });
        Some(ask(&Facts::Blocked { automation: run.automation_id.clone(), cause, checks }, ctx))
    }

    /// The question a pending suggested setting asks. `None` once it is decided.
    pub(crate) async fn suggestion_question(&self, v: &SuggestionView) -> Option<Question> {
        use hangar_core::analyse::{EXECUTOR_MODEL, LIFECYCLE_STALE, TRIGGER_ROUTINE, TRIGGER_SCHEDULE};
        let s = &v.suggestion;
        if s.status != SuggestionStatus::Pending {
            return None;
        }
        let runs = s.runs as usize;
        let (setting, basis, days) = if let Some(a) = &v.send_after {
            (Setting::SendAfter, a.count, a.days)
        } else if crate::send_after::action_of(s).is_some() {
            (Setting::SendAfter, 0, 0)
        } else if let Some(a) = &v.autopilot {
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
        } else if s.facet == TRIGGER_ROUTINE.id {
            (Setting::Routine, runs, s.days)
        } else if crate::share::is_home(s) {
            (Setting::Share, runs, 0)
        } else if s.facet == hangar_core::rhythm::DIGEST_FACET {
            (Setting::Digest, runs, s.days)
        } else if s.facet.starts_with(hangar_core::rhythm::QUIET_FACET) {
            (Setting::Quiet, runs, s.days)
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
        // The latest finished check of exactly this rule: how many evals judged it, and how many it breaks.
        let check = match self.inner.store.proposal_eval_sets(&p.id).await {
            Ok(sets) => sets
                .into_iter()
                .next()
                .filter(|s| s.status == hangar_core::eval::SetStatus::Done && s.rule.as_deref() == Some(p.rule.as_str())),
            Err(_) => None,
        };
        let breaks = check.as_ref().map(|s| s.results.iter().filter(|r| r.verdict == Some(hangar_core::eval::Verdict::Breaks)).count());
        let judged = check.as_ref().map_or(0, |s| s.results.iter().filter(|r| r.verdict.is_some()).count());
        let risk = match p.risk {
            analyse::Risk::Low => Risk::Low,
            analyse::Risk::Medium => Risk::Medium,
            analyse::Risk::Security => Risk::Security,
        };
        let ctx = self.question_ctx(Some(&automation), None).await;
        Some(ask(&Facts::Proposal { automation, risk, evidence: p.evidence.len(), breaks, judged }, ctx))
    }
}

/// What counts as one input for a refusal's history: the case, else the event, else the run it re-runs, else
/// the inputs it was given, else the run itself. Re-runs and retries of one input share a key.
fn input_of(run: &Run) -> String {
    if let Some(c) = &run.case_id {
        return format!("case:{c}");
    }
    if let Some(id) = run.event.as_ref().and_then(|e| e.get("id")).and_then(|v| v.as_str()) {
        return format!("event:{id}");
    }
    if let Some(of) = &run.context.rerun_of {
        return format!("run:{of}");
    }
    match &run.inputs {
        serde_json::Value::Object(m) if !m.is_empty() => format!("inputs:{}", run.inputs),
        _ => format!("run:{}", run.id),
    }
}
