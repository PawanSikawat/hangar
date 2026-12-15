//! JSON shapes for definitions. Runtime records are served as they are
//! (`hangar_core::model`); definitions are flattened into views the UI can show
//! without following links itself.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use hangar_core::Problem;
use hangar_core::enums::{AccessLevel, CheckStatus, Policy, Trust};
use hangar_core::model::{Case, HealthReport, Run};
use hangar_core::registry::{Automation, Knowledge, Registry};
use hangar_core::spec::automation::{EventSourceSpec, TriggerSpec};
use hangar_core::spec::doc::Scope;
use hangar_core::spec::{ActionKind, AutomationSpec, CheckSpec, Doc};
use hangar_engine::confinement::confine;
use hangar_store::{KnowledgeState, TriggerState};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct TriggerView {
    pub kind: &'static str,
    /// Plain text for people: "cron 0 9 * * MON, missed ticks: latest".
    pub detail: String,
    /// When a schedule fires next (local time zone); `None` for other triggers.
    pub next: Option<DateTime<Utc>>,
}

pub fn trigger_view(t: &TriggerSpec) -> TriggerView {
    let next = match t {
        TriggerSpec::Schedule { cron, .. } => hangar_engine::triggers::next_fire(cron, Utc::now()),
        _ => None,
    };
    let detail = match t {
        TriggerSpec::Manual => "started by hand".to_string(),
        TriggerSpec::Schedule { cron, catch_up } => format!("cron {cron}, missed ticks: {catch_up}"),
        TriggerSpec::Event { source: EventSourceSpec::Command { command, interval_secs }, matches, .. } => {
            let every = if interval_secs % 60 == 0 { format!("{} min", interval_secs / 60) } else { format!("{interval_secs} s") };
            let filter = if matches.is_empty() {
                String::new()
            } else {
                format!(", matching {}", matches.iter().map(|(k, v)| format!("{k} ~ /{v}/")).collect::<Vec<_>>().join(", "))
            };
            format!("polls {} every {every}{filter}", command.join(" "))
        }
    };
    TriggerView { kind: t.kind(), detail, next }
}

#[derive(Debug, Serialize)]
pub struct RunBrief {
    pub id: String,
    pub title: String,
    pub status: hangar_core::enums::RunStatus,
    pub closure: hangar_core::enums::Closure,
    pub created_at: DateTime<Utc>,
}

impl From<&Run> for RunBrief {
    fn from(r: &Run) -> Self {
        Self { id: r.id.clone(), title: r.title.clone(), status: r.status, closure: r.closure, created_at: r.created_at }
    }
}

#[derive(Debug, Serialize)]
pub struct AutomationSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub tags: Vec<String>,
    pub trigger: TriggerView,
    pub executor: &'static str,
    pub state: TriggerState,
    pub health: Option<CheckStatus>,
    pub problems: usize,
    pub last_run: Option<RunBrief>,
    /// Present when the definition could not be loaded.
    pub broken: bool,
}

pub fn automation_summary(
    reg: &Registry,
    a: &Automation,
    state: TriggerState,
    health: Option<&HealthReport>,
    last_run: Option<&Run>,
) -> AutomationSummary {
    AutomationSummary {
        id: a.id.clone(),
        name: a.spec.name.clone(),
        description: a.spec.description.clone(),
        enabled: a.spec.enabled,
        tags: a.spec.tags.clone(),
        trigger: trigger_view(&a.spec.trigger),
        executor: a.spec.executor.kind(),
        state,
        health: health.map(|h| h.status),
        problems: reg.problems_for("automation", &a.id).len(),
        last_run: last_run.map(RunBrief::from),
        broken: false,
    }
}

/// Automations that failed to load, so the list can still show them.
pub fn broken_automations(reg: &Registry) -> Vec<AutomationSummary> {
    let mut ids: Vec<String> = reg
        .problems
        .iter()
        .filter(|p| p.kind == Some("automation"))
        .filter_map(|p| p.id.clone())
        .filter(|id| !reg.automations.contains_key(id))
        .collect();
    ids.dedup();
    ids.into_iter()
        .map(|id| AutomationSummary {
            name: id.clone(),
            description: String::new(),
            enabled: false,
            tags: vec![],
            trigger: TriggerView { kind: "manual", detail: "not loaded".into(), next: None },
            executor: "claude",
            state: TriggerState::default(),
            health: Some(CheckStatus::Fail),
            problems: reg.problems_for("automation", &id).len(),
            last_run: None,
            broken: true,
            id,
        })
        .collect()
}

#[derive(Debug, Serialize)]
pub struct DocBrief {
    pub id: String,
    pub name: String,
    pub description: String,
    pub local: bool,
    pub automation: Option<String>,
    pub tags: Vec<String>,
}

impl From<&Doc> for DocBrief {
    fn from(d: &Doc) -> Self {
        let automation = match &d.scope {
            Scope::Local { automation } => Some(automation.clone()),
            Scope::Global => None,
        };
        Self {
            id: d.id.clone(),
            name: d.name.clone(),
            description: d.description.clone(),
            local: d.is_local(),
            automation,
            tags: d.tags.clone(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DocDetail {
    #[serde(flatten)]
    pub brief: DocBrief,
    pub body: String,
    pub path: String,
    pub used_by: Vec<String>,
}

pub fn doc_detail(reg: &Registry, d: &Doc) -> DocDetail {
    let used_by = match &d.scope {
        Scope::Local { automation } => vec![automation.clone()],
        Scope::Global => reg.used_by(d.kind.as_str(), &d.id).into_iter().map(String::from).collect(),
    };
    DocDetail { brief: d.into(), body: d.body.clone(), path: reg.layout.relative(&d.path), used_by }
}

#[derive(Debug, Serialize)]
pub struct ConnectorGrantView {
    pub id: String,
    pub name: String,
    pub level: AccessLevel,
    pub tools: Vec<String>,
    pub defined: bool,
}

#[derive(Debug, Serialize)]
pub struct ActionGrantView {
    pub id: String,
    pub name: String,
    pub kind: &'static str,
    pub policy: Policy,
}

#[derive(Debug, Serialize)]
pub struct KnowledgeBrief {
    pub id: String,
    pub name: String,
    pub purpose: String,
    pub trust: Trust,
}

#[derive(Debug, Serialize)]
pub struct ConfinementView {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
    pub add_dirs: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct AutomationDetail {
    #[serde(flatten)]
    pub summary: AutomationSummary,
    pub dir: String,
    pub spec: AutomationSpec,
    pub runbook: Option<String>,
    pub skills: Vec<DocBrief>,
    pub guidelines: Vec<DocBrief>,
    pub knowledge: Vec<KnowledgeBrief>,
    pub connectors: Vec<ConnectorGrantView>,
    pub actions: Vec<ActionGrantView>,
    pub confinement: ConfinementView,
    pub problems: Vec<Problem>,
    pub missing: Vec<String>,
    pub health_report: Option<HealthReport>,
    pub runs: Vec<Run>,
    pub cases: Vec<Case>,
}

pub fn action_kind(k: &ActionKind) -> &'static str {
    match k {
        ActionKind::Manual => "manual",
        ActionKind::Command { .. } => "command",
    }
}

pub fn automation_detail(
    reg: &Registry,
    summary: AutomationSummary,
    health: Option<HealthReport>,
    runs: Vec<Run>,
    cases: Vec<Case>,
) -> Option<AutomationDetail> {
    let r = reg.resolve(&summary.id)?;
    let a = r.automation;
    let c = confine(&r, &reg.settings.baseline_tools);
    Some(AutomationDetail {
        dir: reg.layout.relative(&a.dir),
        spec: a.spec.clone(),
        runbook: a.runbook.clone(),
        skills: r.skills.iter().map(|d| DocBrief::from(*d)).collect(),
        guidelines: r.guidelines.iter().map(|d| DocBrief::from(*d)).collect(),
        knowledge: r
            .knowledge
            .iter()
            .map(|k| KnowledgeBrief { id: k.id.clone(), name: k.spec.name.clone(), purpose: k.spec.purpose.clone(), trust: k.spec.trust })
            .collect(),
        connectors: r
            .connectors
            .iter()
            .map(|g| ConnectorGrantView {
                id: g.id.to_string(),
                name: g.spec.map_or_else(|| g.id.to_string(), |s| s.name.clone()),
                level: g.level,
                tools: g.tools.iter().cloned().collect(),
                defined: g.spec.is_some(),
            })
            .collect(),
        actions: reg
            .actions
            .iter()
            .map(|(id, s)| ActionGrantView {
                id: id.clone(),
                name: s.name.clone(),
                kind: action_kind(&s.kind),
                policy: a.spec.permissions.policy_for(id),
            })
            .collect(),
        confinement: ConfinementView {
            allow: c.allow.into_iter().collect(),
            deny: c.deny.into_iter().collect(),
            add_dirs: c.add_dirs.iter().map(|p| p.display().to_string()).collect(),
        },
        problems: reg.problems_for("automation", &a.id).into_iter().cloned().collect(),
        missing: r.missing.clone(),
        health_report: health,
        runs,
        cases,
        summary,
    })
}

#[derive(Debug, Serialize)]
pub struct SourceView {
    pub kind: &'static str,
    pub label: String,
    pub path: Option<String>,
    pub exists: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct KnowledgeView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub purpose: String,
    pub trust: Trust,
    pub sources: Vec<SourceView>,
    pub refresh: Option<String>,
    pub max_staleness_hours: Option<u64>,
    pub state: KnowledgeState,
    pub last_fresh: Option<DateTime<Utc>>,
    pub stale: bool,
    pub used_by: Vec<String>,
    pub tags: Vec<String>,
}

pub fn knowledge_view(reg: &Registry, k: &Knowledge, state: KnowledgeState) -> KnowledgeView {
    let last_fresh = hangar_engine::knowledge::last_fresh(k, &state);
    let stale = match (k.spec.max_staleness_hours, last_fresh) {
        (Some(max), Some(at)) => Utc::now() - at > chrono::Duration::hours(max as i64),
        (Some(_), None) => true,
        _ => false,
    };
    KnowledgeView {
        id: k.id.clone(),
        name: k.spec.name.clone(),
        description: k.spec.description.clone(),
        purpose: k.spec.purpose.clone(),
        trust: k.spec.trust,
        sources: k
            .spec
            .sources
            .iter()
            .map(|s| {
                let path = s.path().map(|p| hangar_core::paths::resolve(p, &k.dir));
                SourceView {
                    kind: s.kind(),
                    label: s.label(),
                    exists: path.as_ref().map(|p| p.exists()),
                    path: path.map(|p| p.display().to_string()),
                }
            })
            .collect(),
        refresh: k.spec.refresh.clone(),
        max_staleness_hours: k.spec.max_staleness_hours,
        state,
        last_fresh,
        stale,
        used_by: reg.used_by("knowledge", &k.id).into_iter().map(String::from).collect(),
        tags: k.spec.tags.clone(),
    }
}

#[derive(Debug, Serialize)]
pub struct ConnectorView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub levels: BTreeMap<AccessLevel, Vec<String>>,
    pub check: Option<CheckSpec>,
    pub used_by: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ActionView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub kind: &'static str,
    pub command: Option<Vec<String>>,
    /// Automations whose permissions name this action, with their policy.
    pub policies: BTreeMap<String, Policy>,
}

pub fn action_view(reg: &Registry, id: &str, s: &hangar_core::spec::ActionSpec) -> ActionView {
    ActionView {
        id: id.to_string(),
        name: s.name.clone(),
        description: s.description.clone(),
        kind: action_kind(&s.kind),
        command: match &s.kind {
            ActionKind::Command { command, .. } => Some(command.clone()),
            ActionKind::Manual => None,
        },
        policies: reg.automations.values().map(|a| (a.id.clone(), a.spec.permissions.policy_for(id))).collect(),
    }
}
