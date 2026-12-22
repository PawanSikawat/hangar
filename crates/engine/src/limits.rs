//! Soft limits for a run's cost and time (#25): which runs are measured, the
//! warning when a soft limit is passed again and again, telling the owner
//! once, and the suggestion of a new soft limit (Change, Keep as is, Undo
//! through `tune.rs`).
//!
//! Evidence is only Hangar's own run records: cost as reported by the tool,
//! time from start to finish. A measured run succeeded, was not stopped by a
//! limit, is no eval, twin, re-run or run with a note, did not trip and is not
//! on a flagged case, and ran on the automation's current tool. A suggestion
//! only ever writes `limits.<kind>.soft`, stays below the hard limit and moves
//! at most one bounded step: it can only move a warning.

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use std::collections::HashSet;

use chrono::Duration;
use hangar_core::enums::RunStatus;
use hangar_core::layout;
use hangar_core::limits::{self, Judgement, Kind, Measure};
use hangar_core::model::{CheckResult, Run, new_id};
use hangar_core::registry::Registry;
use hangar_core::spec::automation::AutomationSpec;
use hangar_core::tag_edit::set_nested_key;
use hangar_core::tune::{Suggestion, SuggestionStatus};
use hangar_store::{RunFilter, Store};
use serde::Serialize;
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// Runs read to find [`limits::WINDOW`] measured ones.
const SCAN: usize = 60;
/// Audit actions that remember the owner was told (subject `automation:<id>`).
pub const PASSED: &str = "limit.passed";
pub const CLEARED: &str = "limit.cleared";

/// One limit of an automation, as the card and Health show it.
#[derive(Debug, Clone, Serialize)]
pub struct LimitState {
    pub kind: Kind,
    /// Cents or seconds, as written.
    pub soft: u64,
    /// The hard limit from the definitions, when one is known.
    pub hard: Option<u64>,
    /// Whether its tool reports what this limit measures.
    pub applies: bool,
    /// Soft at or above hard: it would never warn first.
    pub never_first: bool,
    pub judgement: Judgement,
}

/// A run over a soft limit, against today's limit.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OverSoft {
    pub kind: Kind,
    pub value: u64,
    pub soft: u64,
}

/// A run's measure for `kind`: cents, or whole seconds from start to finish.
fn measure_of(kind: Kind, r: &Run) -> Option<u64> {
    match kind {
        Kind::Cost => r.cost_usd.filter(|c| c.is_finite() && *c >= 0.0).map(|c| (c * 100.0).round() as u64),
        Kind::Time => {
            let secs = (r.finished_at? - r.started_at?).num_seconds();
            u64::try_from(secs).ok()
        }
    }
}

/// The hard limit in cents or seconds, from the definitions.
fn hard_of(reg: &Registry, spec: &AutomationSpec, kind: Kind) -> Option<u64> {
    match kind {
        Kind::Cost => reg.run_cap_usd(spec).map(|c| (c * 100.0).round() as u64),
        Kind::Time => Some(spec.timeout_secs()),
    }
}

/// Whether the automation's tool reports `kind`: time always, cost only on Claude Code.
fn reports(reg: &Registry, spec: &AutomationSpec, kind: Kind) -> bool {
    kind == Kind::Time || reg.executor_of(spec).agent() == Some(hangar_core::enums::Agent::Claude)
}

/// The automation's measured runs, newest first, at most [`limits::WINDOW`].
async fn measured(store: &Store, reg: &Registry, id: &str, now: chrono::DateTime<chrono::Utc>) -> Result<Vec<Run>> {
    let Some(a) = reg.automations.get(id) else { return Ok(vec![]) };
    let agent = reg.executor_of(&a.spec).agent();
    let runs = store
        .list_runs(RunFilter {
            automation_id: Some(id.into()),
            statuses: vec![RunStatus::Succeeded],
            limit: Some(SCAN),
            ..Default::default()
        })
        .await?;
    let since = runs.last().map_or(now, |r| r.created_at) - Duration::seconds(1);
    let suspect = store.suspect_runs(since).await?;
    let flagged = store.flagged_case_ids(Some(id)).await?;
    Ok(runs
        .into_iter()
        .filter(|r| {
            r.stop.is_none()
                && !r.is_eval()
                && r.started_at.is_some()
                && r.finished_at.is_some()
                && r.context.rerun_of.is_none()
                && r.context.note.is_none()
                && r.context.history_before.is_none()
                && r.agent == agent
                && !suspect.contains(&r.id)
                && !r.case_id.as_ref().is_some_and(|c| flagged.contains(c))
        })
        .take(limits::WINDOW)
        .collect())
}

/// Every soft limit the automation sets, judged on its measured runs.
pub(crate) async fn states(store: &Store, reg: &Registry, id: &str, now: chrono::DateTime<chrono::Utc>) -> Result<Vec<LimitState>> {
    let Some(a) = reg.automations.get(id) else { return Ok(vec![]) };
    if a.spec.limits.is_none() {
        return Ok(vec![]);
    }
    let runs = measured(store, reg, id, now).await?;
    let mut out = Vec::new();
    for kind in Kind::ALL {
        let Some(soft) = a.spec.soft_limit(kind) else { continue };
        let hard = hard_of(reg, &a.spec, kind);
        let applies = reports(reg, &a.spec, kind);
        let measures: Vec<Measure> = if applies {
            runs.iter()
                .filter_map(|r| Some(Measure { value: measure_of(kind, r)?, day: r.started_at.unwrap_or(r.created_at).date_naive() }))
                .collect()
        } else {
            vec![]
        };
        out.push(LimitState {
            kind,
            soft,
            hard,
            applies,
            never_first: hard.is_some_and(|h| soft >= h),
            judgement: limits::judge(&measures, soft),
        });
    }
    Ok(out)
}

/// Health's checks for an automation's soft limits: warnings only, never a
/// failure (a soft limit must never stop runs).
pub async fn checks(store: &Store, reg: &Registry, id: &str, now: chrono::DateTime<chrono::Utc>) -> Vec<CheckResult> {
    let Ok(states) = states(store, reg, id, now).await else { return vec![] };
    states
        .iter()
        .map(|s| {
            let label = format!("Soft {} limit", s.kind.key());
            let (status, detail, remedy) = if !s.applies {
                (
                    hangar_core::enums::CheckStatus::Warn,
                    "its AI tool does not report a run's cost, so only a time limit applies".to_string(),
                    Some("Remove limits.cost, or run it on Claude Code".to_string()),
                )
            } else if s.never_first {
                (
                    hangar_core::enums::CheckStatus::Warn,
                    format!(
                        "{} is not below the hard limit ({}): the run stops before this warns",
                        s.kind.words(s.soft),
                        s.hard.map(|h| s.kind.words(h)).unwrap_or_default()
                    ),
                    Some(format!("Lower limits.{}.soft", s.kind.key())),
                )
            } else if s.judgement.repeated() {
                (hangar_core::enums::CheckStatus::Warn, passed_words(s), Some("See the automation's Limits card".to_string()))
            } else {
                (
                    hangar_core::enums::CheckStatus::Pass,
                    format!("{} of its last {} measured runs over {}", s.judgement.over, s.judgement.measured, s.kind.words(s.soft)),
                    None,
                )
            };
            CheckResult { id: format!("limits:{}", s.kind.key()), category: "limits".into(), label, status, detail, remedy }
        })
        .collect()
}

/// "Soft cost limit $1.50 passed in 4 of its last 10 measured runs (median of those $1.80)".
fn passed_words(s: &LimitState) -> String {
    let j = &s.judgement;
    format!(
        "soft {} limit {} passed in {} of its last {} measured runs, on {} days (median of those {})",
        s.kind.key(),
        s.kind.words(s.soft),
        j.over,
        j.measured,
        j.days,
        j.median_over.map(|m| s.kind.words(m)).unwrap_or_default()
    )
}

/// `limits.<kind>.soft` a file's text holds, canonical (cents or seconds).
pub(crate) fn value_in(kind: Kind, text: &str) -> Option<String> {
    let spec = hangar_core::yaml::from_str::<AutomationSpec>(text).ok()?;
    spec.soft_limit(kind).map(|v| v.to_string())
}

/// `limits.<kind>.soft` set to `to`, refused unless the file holds `from`
/// (compared as values: `20m` is `1200`). Values are canonical strings.
pub(crate) fn rewrite(kind: Kind, text: &str, from: &str, to: &str, rel: &str) -> Result<String> {
    match value_in(kind, text) {
        Some(v) if v == from => {}
        Some(v) => {
            let now = v.parse::<u64>().map(|n| kind.words(n)).unwrap_or(v);
            return Err(EngineError::Conflict(format!("{rel} has a soft {} limit of {now} now, so nothing was changed", kind.key())));
        }
        None => return Err(EngineError::Conflict(format!("{rel} no longer has a soft {} limit, so nothing was changed", kind.key()))),
    }
    let to = to.parse::<u64>().map_err(|_| EngineError::Invalid(format!("`{to}` is not a limit")))?;
    set_nested_key(text, "limits", kind.key(), "soft", &kind.text(to))
        .map_err(|e| EngineError::Invalid(format!("{rel}: {e}; write `limits:` with one line per limit to let Hangar change it")))
}

/// A canonical value in words.
pub(crate) fn words(kind: Kind, value: &str) -> String {
    value.parse::<u64>().map(|v| kind.words(v)).unwrap_or_else(|_| value.to_string())
}

/// What the run page shows: the run over today's soft limits.
pub fn over_soft(reg: &Registry, run: &Run) -> Vec<OverSoft> {
    let Some(a) = reg.automations.get(&run.automation_id) else { return vec![] };
    Kind::ALL
        .into_iter()
        .filter(|k| reports(reg, &a.spec, *k))
        .filter_map(|kind| {
            let soft = a.spec.soft_limit(kind)?;
            let value = measure_of(kind, run).filter(|v| *v > soft)?;
            Some(OverSoft { kind, value, soft })
        })
        .collect()
}

impl<S: crate::Scope> Engine<S> {
    /// The Limits card: every soft limit with its hard one and its window.
    pub async fn limit_states(&self, id: &str) -> Result<Vec<LimitState>> {
        let reg = self.registry();
        if !reg.automations.contains_key(id) {
            return Err(EngineError::NotFound(format!("automation {id}")));
        }
        states(&self.inner.store, &reg, id, self.now()).await
    }

    /// After a run ends (#25): tell the owner once when a soft limit is now
    /// passed again and again, remember when it clears, and suggest a new
    /// soft limit where one fits. Eval runs never count.
    pub(crate) async fn after_run_limits(&self, run: &Run) {
        if !run.is_eval() {
            self.check_limits(&run.automation_id).await;
        }
    }

    /// Judge one automation's soft limits now: tell the owner once, remember
    /// when a warning clears, suggest a new soft limit where one fits.
    pub async fn check_limits(&self, id: &str) {
        let reg = self.registry();
        let Ok(states) = states(&self.inner.store, &reg, id, self.now()).await else { return };
        let name = reg.automations.get(id).map(|a| a.spec.name.clone()).unwrap_or_else(|| id.to_string());
        let subject = format!("automation:{id}");
        for kind in Kind::ALL {
            let s = states.iter().find(|s| s.kind == kind);
            let repeated = s.is_some_and(|s| s.applies && !s.never_first && s.judgement.repeated());
            {
                // One decision at a time, so two runs ending together tell once.
                let _one = self.inner.edits.lock().await;
                let told = self.limit_told(id, kind).await;
                match s {
                    Some(s) if repeated && !told => {
                        let detail = json!({ "facet": kind.facet(), "over": s.judgement.over, "measured": s.judgement.measured });
                        self.audit("hangar", PASSED, subject.clone(), detail).await;
                        self.alert(
                            Alert::new(AlertKind::Limits, Rules::low()).of(id).at(format!("automations/{id}")),
                            &format!("{name}: soft {} limit passed again and again", kind.key()),
                            &passed_words(s),
                        );
                    }
                    // Back under it, or the limit is gone: a later warning is told again.
                    _ if !repeated && told => self.audit("hangar", CLEARED, subject.clone(), json!({ "facet": kind.facet() })).await,
                    _ => {}
                }
            }
            if let (Some(s), true) = (s, repeated) {
                if let Err(e) = self.suggest_limit(id, s).await {
                    tracing::warn!("could not judge {id}'s soft limits: {e}");
                }
            }
        }
    }

    /// Whether the owner was told about this limit and it has not cleared since.
    async fn limit_told(&self, id: &str, kind: Kind) -> bool {
        let filter = hangar_store::AuditFilter {
            subject: Some(format!("automation:{id}")),
            action_prefix: Some("limit.".into()),
            ..Default::default()
        };
        let rows = self.inner.store.list_audit(filter).await.unwrap_or_default();
        rows.iter().filter(|e| e.detail["facet"] == kind.facet()).max_by_key(|e| e.at).is_some_and(|e| e.action == PASSED)
    }

    /// Suggest a new soft limit, when one fits below the hard limit.
    async fn suggest_limit(&self, id: &str, s: &LimitState) -> Result<Option<Suggestion>> {
        let facet = s.kind.facet();
        if self.skipped(id, facet) || self.inner.store.trigger_state(id).await?.tripped_by.is_some() {
            return Ok(None);
        }
        let Some(to) = limits::suggest(s.kind, &s.judgement, s.soft, s.hard) else { return Ok(None) };
        let (from, to) = (s.soft.to_string(), to.to_string());
        let past = self.inner.store.suggestions(Some(id), &[]).await?;
        let refused = |x: &Suggestion| matches!(x.status, SuggestionStatus::Dismissed | SuggestionStatus::Undone) && x.to == to;
        let open = |x: &Suggestion| matches!(x.status, SuggestionStatus::Pending | SuggestionStatus::Applying);
        if past.iter().any(|x| x.facet == facet && (open(x) || refused(x))) {
            return Ok(None);
        }
        let reg = self.registry();
        let Some(a) = reg.automations.get(id) else { return Ok(None) };
        let path = a.dir.join(layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&path);
        // Only what Change can write.
        if crate::definitions::read_lf(&path, &rel).and_then(|t| rewrite(s.kind, &t, &from, &to, &rel)).is_err() {
            return Ok(None);
        }
        let runs = measured(&self.inner.store, &reg, id, self.now()).await?;
        let over: Vec<&Run> = runs.iter().filter(|r| measure_of(s.kind, r).is_some_and(|v| v > s.soft)).collect();
        let now = self.now();
        let x = Suggestion {
            id: new_id(),
            automation_id: id.to_string(),
            facet: facet.into(),
            from: from.clone(),
            to: to.clone(),
            runs: u32::try_from(over.len()).unwrap_or(u32::MAX),
            evidence: over.iter().map(|r| r.id.clone()).collect(),
            days: u32::try_from(s.judgement.days).unwrap_or(u32::MAX),
            cost_usd: None,
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: now,
            decided_at: None,
        };
        if !self.inner.store.add_suggestion(x.clone()).await? {
            return Ok(None);
        }
        self.audit(
            "hangar",
            "suggestion.made",
            format!("suggestion:{}", x.id),
            json!({ "automation": id, "facet": facet, "from": from, "to": to, "runs": over.len() }),
        )
        .await;
        self.inner.bus.publish("suggestion", Some(&x.id));
        Ok(Some(x))
    }

    /// Why a pending soft-limit suggestion no longer holds, if it does not.
    pub(crate) async fn limit_no_longer(&self, s: &Suggestion, kind: Kind) -> Option<String> {
        let reg = self.registry();
        let Some(a) = reg.automations.get(&s.automation_id) else { return Some("the automation is gone".into()) };
        let Some(now) = a.spec.soft_limit(kind) else { return Some(format!("it has no soft {} limit now", kind.key())) };
        if now.to_string() != s.from {
            return Some(format!("its soft {} limit is {} now", kind.key(), kind.words(now)));
        }
        if !reports(&reg, &a.spec, kind) {
            return Some("its AI tool does not report a run's cost now".into());
        }
        let to = s.to.parse::<u64>().unwrap_or(u64::MAX);
        if hard_of(&reg, &a.spec, kind).is_some_and(|h| to as f64 >= h as f64 * limits::HARD_SHARE) {
            return Some("it would no longer stay below the hard limit".into());
        }
        if self.inner.store.trigger_state(&s.automation_id).await.ok()?.tripped_by.is_some() {
            return Some("the automation is held".into());
        }
        let suspect: HashSet<String> = self.inner.store.suspect_runs(s.created_at - Duration::days(365)).await.ok()?;
        if s.evidence.iter().any(|r| suspect.contains(r)) {
            return Some("a run it was based on showed signs of prompt injection".into());
        }
        None
    }

    /// The check before Change writes: still below the hard limit now.
    pub(crate) fn limit_apply_check(&self, s: &Suggestion, kind: Kind) -> Result<()> {
        let reg = self.registry();
        let a = reg.automations.get(&s.automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {}", s.automation_id)))?;
        let to = s.to.parse::<u64>().map_err(|_| EngineError::Invalid(format!("`{}` is not a limit", s.to)))?;
        if hard_of(&reg, &a.spec, kind).is_some_and(|h| to as f64 >= h as f64 * limits::HARD_SHARE) {
            return Err(EngineError::Conflict(
                "the hard limit is lower now: this soft limit would warn too late, so nothing was changed".into(),
            ));
        }
        Ok(())
    }
}
