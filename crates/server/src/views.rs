//! JSON shapes for definitions. Runtime records are served as they are
//! (`hangar_core::model`); definitions are flattened into views the UI can show
//! without following links itself.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use hangar_core::enums::Agent;
use hangar_core::enums::{AccessLevel, CheckStatus, Policy, Trust};
use hangar_core::model::{Case, HealthReport, Run};
use hangar_core::registry::{Automation, Knowledge, Registry};
use hangar_core::spec::automation::{EventSourceSpec, TriggerSpec};
use hangar_core::spec::doc::Scope;
use hangar_core::spec::{ActionKind, AutomationSpec, CheckSpec, Doc};
use hangar_engine::confinement::Network;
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
    /// Its own monthly cap in USD (#5), if it has one.
    pub budget_usd: Option<f64>,
    pub description: String,
    pub enabled: bool,
    pub tags: Vec<String>,
    pub trigger: TriggerView,
    /// `claude`, `codex`, `antigravity` or `command`.
    pub executor: &'static str,
    /// The AI tool, with the model and effort it runs with (its own, else the
    /// tool's default from `hangar.yaml`).
    pub agent: Option<Agent>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// No `executor:` in the file: it follows the home's default tool.
    pub executor_default: bool,
    pub state: TriggerState,
    pub health: Option<CheckStatus>,
    pub problems: usize,
    pub last_run: Option<RunBrief>,
    /// Present when the definition could not be loaded.
    pub broken: bool,
    /// Shadow mode (#3): runs confirmed so far, of how many.
    pub shadow: Option<(usize, usize)>,
}

pub fn automation_summary(
    reg: &Registry,
    a: &Automation,
    state: TriggerState,
    health: Option<&HealthReport>,
    last_run: Option<&Run>,
) -> AutomationSummary {
    let exec = reg.settings.complete(&reg.executor_of(&a.spec));
    AutomationSummary {
        id: a.id.clone(),
        name: a.spec.name.clone(),
        budget_usd: a.spec.budget.as_ref().map(|b| b.monthly_usd),
        description: a.spec.description.clone(),
        enabled: a.spec.enabled,
        tags: a.spec.tags.clone(),
        trigger: trigger_view(&a.spec.trigger),
        executor: exec.kind(),
        agent: exec.agent(),
        model: exec.model().map(String::from),
        effort: exec.effort().map(String::from),
        executor_default: a.spec.executor.is_none(),
        state,
        health: health.map(|h| h.status),
        problems: reg.problems_for("automation", &a.id).len(),
        last_run: last_run.map(RunBrief::from),
        broken: false,
        shadow: None,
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
            budget_usd: None,
            description: String::new(),
            enabled: false,
            tags: vec![],
            trigger: TriggerView { kind: "manual", detail: "not loaded".into(), next: None },
            executor: "unknown",
            agent: None,
            model: None,
            effort: None,
            executor_default: false,
            state: TriggerState::default(),
            health: Some(CheckStatus::Fail),
            problems: reg.problems_for("automation", &id).len(),
            last_run: None,
            broken: true,
            id,
            shadow: None,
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
    /// The tool the controls are for (`None` for a command executor).
    pub agent: Option<Agent>,
    /// The tool's own allow and deny rules (Claude Code, Antigravity).
    pub allow: Vec<String>,
    pub deny: Vec<String>,
    /// Folders beyond the workspace.
    pub add_dirs: Vec<String>,
    /// Hosts the sandbox allows; `any_host` for `network: any`.
    pub hosts: Vec<String>,
    pub any_host: bool,
    /// Codex: the sandbox flags it is started with.
    pub flags: Vec<String>,
    /// What no run may read (secret folders, Hangar's state, other runs), as
    /// a person reads them.
    pub unreadable: Vec<String>,
    /// Secret paths this automation's runs may read anyway (`capabilities.secrets`).
    pub secrets: Vec<String>,
}

/// Each AI tool, for the automation's tool card and "Run with".
#[derive(Debug, Serialize)]
pub struct ToolChoice {
    pub id: Agent,
    pub name: &'static str,
    /// The tool it runs on now.
    pub current: bool,
    /// Whether the tool can confine this automation, and why not.
    pub compatible: bool,
    pub reasons: Vec<String>,
    /// Installed, safety-checked and not blocked; otherwise why.
    pub ready: bool,
    pub blockers: Vec<String>,
}

/// What the automation's AI tool is told to allow, in that tool's terms.
/// A denial as a person reads it: `~/…` for the user's files, and Hangar's
/// own records by name.
fn unreadable_label(d: &hangar_engine::confinement::DenyRead, home: &std::path::Path) -> String {
    use hangar_engine::confinement::DenyRead;
    let user = std::env::var_os("HOME").map(|h| hangar_core::paths::real(std::path::Path::new(&h))).unwrap_or_default();
    let hangar = hangar_core::paths::real(home);
    match d {
        DenyRead::Pattern(_) => "other runs' records and workspaces".into(),
        DenyRead::Path(p) if p.starts_with(hangar.join("live")) => "other runs' records and workspaces".into(),
        DenyRead::Path(p) if p.starts_with(&hangar) => format!("Hangar's {}/", p.strip_prefix(&hangar).unwrap_or(p).display()),
        DenyRead::Path(p) => match p.strip_prefix(&user) {
            Ok(rel) => format!("~/{}", rel.display()),
            Err(_) => p.display().to_string(),
        },
    }
}

pub fn confinement_view(
    r: &hangar_core::registry::Resolved<'_>,
    settings: &hangar_core::spec::Settings,
    home: &std::path::Path,
) -> ConfinementView {
    let g = hangar_engine::reads::preview_grants(home, r, settings);
    let spec = settings.complete(&r.executor);
    let strs =
        |v: &serde_json::Value| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    let (allow, deny, flags) = match spec.agent() {
        Some(Agent::Claude) => {
            let s = hangar_engine::executor::claude_settings(&g, std::path::Path::new("<workspace>"));
            (strs(&s["permissions"]["allow"]), strs(&s["permissions"]["deny"]), vec![])
        }
        Some(Agent::Antigravity) => {
            let s = hangar_engine::executor::antigravity_settings(&g, std::path::Path::new("<workspace>"), false);
            (strs(&s["permissions"]["allow"]), strs(&s["permissions"]["deny"]), vec!["--sandbox".into(), "--mode accept-edits".into()])
        }
        Some(Agent::Codex) => {
            let req = hangar_engine::executor::ExecRequest {
                run_id: String::new(),
                workdir: "<workspace>".into(),
                run_dir: "<run>".into(),
                prompt: String::new(),
                system_prompt: String::new(),
                grants: g.clone(),
                schema: serde_json::Value::Null,
                timeout: std::time::Duration::from_secs(1),
                spec: spec.clone(),
                binary: String::new(),
                env: Default::default(),
                no_tools: false,
                approver: None,
            };
            let args = hangar_engine::executor::codex_args(&req, std::path::Path::new("<schema>"), std::path::Path::new("<last>"));
            let flags = args
                .windows(2)
                .filter(|w| matches!(w[0].as_str(), "-c" | "--sandbox" | "--add-dir"))
                .map(|w| if w[0] == "-c" { w[1].clone() } else { format!("{} {}", w[0], w[1]) })
                .chain(args.iter().filter(|a| a.starts_with("--ignore")).cloned())
                .collect();
            (vec![], vec![], flags)
        }
        None => (vec![], vec![], vec![]),
    };
    let (hosts, any_host) = match &g.network {
        Network::Any => (vec![], true),
        Network::Hosts(h) => (h.iter().cloned().collect(), false),
    };
    let mut unreadable: Vec<String> = g.deny_read.iter().map(|d| unreadable_label(d, home)).collect();
    unreadable.dedup();
    ConfinementView {
        unreadable,
        secrets: r.automation.spec.capabilities.secrets.clone(),
        agent: spec.agent(),
        allow,
        deny,
        add_dirs: g.dirs.iter().map(|(p, _)| p.display().to_string()).collect(),
        hosts,
        any_host,
        flags,
    }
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
    /// Each AI tool: can it run this automation, and is it ready to.
    pub tools: Vec<ToolChoice>,
    pub problems: Vec<hangar_engine::fix::ProblemView>,
    pub missing: Vec<String>,
    /// The profile values (#17) its own file, its local and linked skills and
    /// guidelines use, with where; `value` is `None` for a key not in the profile.
    pub profile: Vec<ProfileUseView>,
    pub health_report: Option<HealthReport>,
    pub runs: Vec<Run>,
    pub cases: Vec<Case>,
}

#[derive(Debug, Serialize)]
pub struct ProfileUseView {
    pub key: String,
    pub value: Option<String>,
    /// Where: `description`, `steps[2]`, `skill sign · body`, …
    pub fields: Vec<String>,
}

/// The profile values one automation uses, by key.
fn profile_of(reg: &Registry, a: &hangar_core::registry::Automation) -> Vec<ProfileUseView> {
    let own = format!("automation:{}", a.id);
    let linked: Vec<String> =
        a.spec.skills.iter().map(|s| format!("skill:{s}")).chain(a.spec.guidelines.iter().map(|g| format!("guideline:{g}"))).collect();
    reg.profile_uses
        .iter()
        .filter_map(|(key, uses)| {
            let fields: Vec<String> = uses
                .iter()
                .filter_map(|u| {
                    if u.owner == own {
                        Some(u.field.clone())
                    } else if linked.contains(&u.owner) {
                        Some(format!("{} · {}", u.owner.replacen(':', " ", 1), u.field))
                    } else {
                        None
                    }
                })
                .collect();
            (!fields.is_empty()).then(|| ProfileUseView {
                key: key.clone(),
                value: reg.profile.values.get(key).map(|v| v.value.clone()),
                fields,
            })
        })
        .collect()
}

pub fn action_kind(k: &ActionKind) -> &'static str {
    match k {
        ActionKind::Manual => "manual",
        ActionKind::Command { .. } => "command",
        ActionKind::Agent { .. } => "agent",
        ActionKind::Page { .. } => "page",
    }
}

pub fn automation_detail(
    reg: &Registry,
    problems: Vec<hangar_engine::fix::ProblemView>,
    summary: AutomationSummary,
    health: Option<HealthReport>,
    runs: Vec<Run>,
    cases: Vec<Case>,
    tools: Vec<ToolChoice>,
) -> Option<AutomationDetail> {
    let r = reg.resolve(&summary.id)?;
    let a = r.automation;
    let confinement = confinement_view(&r, &reg.settings, reg.layout.root());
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
        confinement,
        tools,
        problems,
        missing: r.missing.clone(),
        profile: profile_of(reg, a),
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
    /// The connector a Drive, Confluence or Notion source is read through (#15 slice 3b, 3c, #90).
    pub connector: Option<String>,
    /// Anyone who can write the place adds a document: served at trust low.
    pub shared: bool,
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
    /// Recent runs that read each remembered version (detail view only).
    pub read_by: BTreeMap<String, usize>,
    pub last_fresh: Option<DateTime<Utc>>,
    pub stale: bool,
    pub used_by: Vec<String>,
    pub tags: Vec<String>,
    /// Values derived per document (#15), when the pack has `derive:`.
    pub derive: Option<hangar_core::spec::knowledge::DeriveSpec>,
}

pub fn knowledge_view(reg: &Registry, k: &Knowledge, state: KnowledgeState) -> KnowledgeView {
    let last_fresh = hangar_engine::knowledge::last_fresh(k, &state);
    let stale = match (k.spec.max_staleness_hours, last_fresh) {
        (Some(max), Some(at)) => Utc::now() - at > chrono::Duration::hours(max as i64),
        (Some(_), None) => true,
        _ => false,
    };
    KnowledgeView {
        read_by: BTreeMap::new(),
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
                    connector: s.connector().map(String::from),
                    shared: s.shared(),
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
        derive: k.spec.derive.clone(),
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
    /// Agent actions: how it is delivered, in words.
    pub delivery: Option<String>,
    /// Automations whose permissions name this action, with their policy.
    pub policies: BTreeMap<String, Policy>,
    /// The action's contract, rule by rule in words (empty: none).
    pub contract: Vec<String>,
    /// A page action (#90): its provider, tools, pages it made and grants that would let a run write without a draft.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<hangar_engine::pages::PageActionView>,
}

pub fn action_view(reg: &Registry, id: &str, s: &hangar_core::spec::ActionSpec) -> ActionView {
    ActionView {
        id: id.to_string(),
        name: s.name.clone(),
        description: s.description.clone(),
        kind: action_kind(&s.kind),
        contract: s.contract.as_ref().map(|c| c.describe()).unwrap_or_default(),
        command: match &s.kind {
            ActionKind::Command { command, .. } => Some(command.clone()),
            ActionKind::Manual | ActionKind::Agent { .. } | ActionKind::Page { .. } => None,
        },
        delivery: match &s.kind {
            ActionKind::Agent { connector, send, draft, verify, html, undo_secs, .. } => {
                let via = reg.connectors.get(connector).map_or(connector.as_str(), |c| c.name.as_str());
                let check = verify.as_ref().map(|v| format!("; read back with {v} and compared")).unwrap_or_default()
                    + &html.as_ref().map(|f| format!("; sent as HTML ({f}) so links show as written")).unwrap_or_default();
                Some(
                    match (send, draft) {
                        (Some(s), Some(d)) => {
                            format!("Claude Code sends it through {via} with {s}, or a draft with {d}; {undo_secs} s to undo")
                        }
                        (Some(s), None) => format!("Claude Code sends it through {via} with {s}; {undo_secs} s to undo"),
                        (None, Some(d)) => format!("Claude Code creates a draft in {via} with {d}; you send it from {via}"),
                        (None, None) => format!("through {via}"),
                    } + &check,
                )
            }
            ActionKind::Page { provider, connector, undo_secs, .. } => {
                let via = reg.connectors.get(connector).map_or(connector.as_str(), |c| c.name.as_str());
                Some(format!(
                    "Claude Code writes the page in {provider} through {via} once you approve it; {undo_secs} s to undo before, and an Undo for {} days after where {provider} allows it",
                    hangar_core::page::UNDO_DAYS
                ))
            }
            _ => None,
        },
        policies: reg.automations.values().map(|a| (a.id.clone(), a.spec.permissions.policy_for(id))).collect(),
        page: None,
    }
}
