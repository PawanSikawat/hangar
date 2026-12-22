//! Why an automation does (not) run (#29): the facts for
//! `hangar_core::why::explain`, from reads Hangar already makes. No check is
//! run and nothing is written; the health checks are the cached ones (the
//! line says "as of the last check").

use chrono::{DateTime, Local, Utc};
use hangar_core::enums::RunStatus;
use hangar_core::spec::automation::TriggerSpec;
use hangar_core::why::{self as core, Facts, Trigger, Why};
use hangar_store::RunFilter;
use serde::Serialize;

use crate::{Engine, EngineError, Result};

/// The newest run, beside the line.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LastRun {
    pub id: String,
    pub status: RunStatus,
    pub at: DateTime<Utc>,
}

/// What `GET /automations/:id/why` returns.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WhyView {
    #[serde(flatten)]
    pub why: Why,
    /// The schedule's next tick.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run: Option<LastRun>,
}

impl<S: crate::Scope> Engine<S> {
    /// Why `id` does (not) run now, and when it runs next.
    pub async fn why(&self, id: &str) -> Result<WhyView> {
        let reg = self.registry();
        let Some(a) = reg.automations.get(id) else {
            if reg.problems.iter().any(|p| p.kind == Some("automation") && p.id.as_deref() == Some(id)) {
                let f = Facts {
                    loads: false,
                    enabled: true,
                    paused_all: false,
                    paused: false,
                    held_run: None,
                    disk: None,
                    budget: None,
                    blocking: vec![],
                    checked: true,
                    trigger: Trigger::Manual,
                };
                return Ok(WhyView { why: core::explain(&f), next: None, last_run: self.last_run(id).await? });
            }
            return Err(EngineError::NotFound(format!("automation {id}")));
        };
        let store = self.store();
        let state = store.trigger_state(id).await?;
        let now = Utc::now();
        let mut next = None;
        let trigger = match &a.spec.trigger {
            TriggerSpec::Manual => Trigger::Manual,
            TriggerSpec::Schedule { cron, catch_up } => {
                next = crate::triggers::next_fire(cron, now);
                Trigger::Schedule {
                    every: hangar_core::tune::describe_cron(cron),
                    catch_up: *catch_up,
                    next: next.map(|t| core::when_text(&t.with_timezone(&Local), &now.with_timezone(&Local))),
                }
            }
            TriggerSpec::Event { source, .. } => Trigger::Event {
                interval_secs: source.interval_secs(),
                failing_since: state.failing_since.map(|t| core::since_text(&t.with_timezone(&Local), &now.with_timezone(&Local))),
                last_event: store.list_events(id, 1).await?.first().map(|e| e.outcome),
            },
        };
        let report = self.cached_health(&format!("automation:{id}"));
        let checked = report.is_some();
        let blocking = report.map(|r| r.blocking().map(|c| hangar_core::needs::one_line(&c.label, 80)).collect()).unwrap_or_default();
        let f = Facts {
            loads: true,
            enabled: a.spec.enabled,
            paused_all: store.paused_all().await?,
            paused: state.paused,
            held_run: state.tripped_by.clone(),
            disk: self.disk_refusal_measured(false).await,
            budget: self.over_budget_read(Some(id)).await?.map(|r| r.message),
            blocking,
            checked,
            trigger,
        };
        Ok(WhyView { why: core::explain(&f), next, last_run: self.last_run(id).await? })
    }

    async fn last_run(&self, id: &str) -> Result<Option<LastRun>> {
        let runs = self.store().list_runs(RunFilter { automation_id: Some(id.into()), limit: Some(1), ..Default::default() }).await?;
        Ok(runs.into_iter().next().map(|r| LastRun { id: r.id, status: r.status, at: r.created_at }))
    }
}
