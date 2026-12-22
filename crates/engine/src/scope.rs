//! Drafts only for its own actions (#23): which actions an automation's
//! default lets it draft for without naming them, what its runs used, and
//! Tighten, which sets the default to `never` and names what the owner keeps.
//!
//! Tighten only ever narrows, and never on its own: the owner ticks what to
//! keep, sees the exact change, and applies it with the file's hash as
//! previewed. The edit is checked to leave exactly the old names plus the
//! kept ones (`hangar_core::scope::tighten`), is written under the edits lock,
//! reloaded and undone if the file would not load, and audited.

use chrono::{DateTime, Duration, Utc};
use hangar_core::enums::Policy;
use hangar_core::layout;
use hangar_core::registry::{Automation, Registry};
use hangar_core::scope::{self, mentions};
use hangar_core::tag_edit::line_diff;
use serde::Serialize;
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// How far back its drafts count as what it uses.
pub const WINDOW_DAYS: i64 = 90;

/// One action its permissions do not name.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ScopeAction {
    pub id: String,
    /// Drafts its kept runs made for it in the window.
    pub used: u32,
    pub last_used: Option<DateTime<Utc>>,
    /// Where its definition names it, when it does: `steps`, `runbook`,
    /// `on_finding` or `skill <id>`. A path its runs may take.
    pub named_in: Option<String>,
    /// Ticked in the dialog to begin with: used or named.
    pub keep: bool,
}

/// What the "Actions it may draft" card shows.
#[derive(Debug, Clone, Serialize)]
pub struct ScopeView {
    pub default: Policy,
    /// The policy each kept action gets: the default's, `approve` for `auto`.
    pub kept_policy: Policy,
    /// The actions its permissions name, with their policies.
    pub named: Vec<Named>,
    /// The actions in `actions.yaml` its default lets it draft for unnamed.
    pub actions: Vec<ScopeAction>,
    /// Whether Tighten… is offered; when not, `why_not` says why.
    pub offered: bool,
    pub why_not: Option<String>,
    /// The `permissions:` block to write by hand (everything used or named kept).
    pub write: String,
    /// Drafts its policy refused in the window, and the latest one's run.
    pub refused: u32,
    pub last_refused_run: Option<String>,
    pub file: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Named {
    pub id: String,
    pub policy: Policy,
}

/// The change Tighten makes, as shown before it is applied.
#[derive(Debug, Clone, Serialize)]
pub struct TightenPreview {
    pub file: String,
    pub diff: String,
    /// The SHA-256 of the file as previewed and the actions kept: apply needs
    /// it back, so neither can change between the preview and the write.
    pub hash: String,
    pub keep: Vec<String>,
}

/// Where the automation's own definition names `id`: its steps, runbook,
/// finding rules or a skill it uses.
fn named_in(reg: &Registry, a: &Automation, id: &str) -> Option<String> {
    let spec = &a.spec;
    if spec.steps.iter().any(|s| mentions(&s.title, id) || mentions(&s.instructions, id)) {
        return Some("steps".into());
    }
    if a.runbook.as_deref().is_some_and(|r| mentions(r, id)) {
        return Some("runbook".into());
    }
    if spec.on_finding.iter().any(|f| mentions(&f.when, id) || mentions(&f.then, id)) {
        return Some("on_finding".into());
    }
    let global = spec.skills.iter().filter_map(|s| reg.skills.get(s));
    a.local_skills.values().chain(global).find(|d| mentions(&d.body, id)).map(|d| format!("skill {}", d.id))
}

/// What apply must match: the file's text and the sorted list kept.
fn sha(text: &str, keep: &[String]) -> String {
    crate::evals::sha256(format!("{text}\0{}", keep.join("\0")).as_bytes())
}

impl<S: crate::Scope> Engine<S> {
    /// The card's view of `id`: what its default lets it draft for unnamed,
    /// what its runs used, and whether Tighten… is offered.
    pub async fn action_scope(&self, id: &str) -> Result<ScopeView> {
        let reg = self.registry();
        let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let since = self.now() - Duration::days(WINDOW_DAYS);
        let counts = self.inner.store.automation_action_counts(id, since).await?;
        let count = |action: &str| counts.iter().find(|c| c.action == action);
        let actions: Vec<ScopeAction> = scope::unnamed(&a.spec.permissions, reg.actions.keys())
            .into_iter()
            .map(|action| {
                let (used, last_used) = count(&action).map_or((0, None), |c| (c.used, c.last_used));
                let named_in = named_in(&reg, a, &action);
                let keep = used > 0 || named_in.is_some();
                ScopeAction { id: action, used, last_used, named_in, keep }
            })
            .collect();
        let named: Vec<Named> = a.spec.permissions.actions.iter().map(|(id, p)| Named { id: id.clone(), policy: *p }).collect();
        let default = a.spec.permissions.default;
        let kept_policy = scope::kept_policy(default);
        let kept: Vec<(String, Policy)> = actions.iter().filter(|x| x.keep).map(|x| (x.id.clone(), kept_policy)).collect();
        let pairs: Vec<(String, Policy)> = named.iter().map(|n| (n.id.clone(), n.policy)).collect();
        let runs = self
            .inner
            .store
            .list_runs(hangar_store::RunFilter { automation_id: Some(id.into()), limit: Some(1), ..Default::default() })
            .await?;
        let why_not = if actions.is_empty() {
            Some("its permissions name every action it may draft".to_string())
        } else if !runs.iter().any(|r| r.created_at >= since) {
            Some(format!("it has no runs in the last {WINDOW_DAYS} days to show which actions it uses"))
        } else {
            None
        };
        let refused = counts.iter().map(|c| c.refused).sum();
        // The newest refusal across actions, not the last action's.
        let last_refused_run =
            counts.iter().filter(|c| c.refused > 0).max_by_key(|c| c.last_refused).and_then(|c| c.last_refused_run.clone());
        Ok(ScopeView {
            default,
            kept_policy,
            named,
            offered: why_not.is_none(),
            why_not,
            write: scope::block(&kept, &pairs),
            actions,
            refused,
            last_refused_run,
            file: self.layout().relative(&a.dir.join(layout::AUTOMATION_FILE)),
        })
    }
}

impl Engine {
    /// Tighten `id`: its default becomes `never` and each of `keep` is named
    /// with [`scope::kept_policy`] of the file's default. `dry_run`: only the change
    /// and the file's hash; otherwise `hash` must be that hash and `keep`
    /// the list previewed. Refused when it is not offered, when an id is not
    /// an unnamed action, or when the file changed since the preview.
    pub async fn tighten(&self, id: &str, keep: &[String], hash: Option<&str>, dry_run: bool) -> Result<TightenPreview> {
        let view = self.action_scope(id).await?;
        if let Some(why) = view.why_not {
            return Err(EngineError::Conflict(format!("Tighten is not offered: {why}")));
        }
        let mut keep: Vec<String> = keep.to_vec();
        keep.sort();
        keep.dedup();
        if let Some(bad) = keep.iter().find(|k| !view.actions.iter().any(|a| &a.id == *k)) {
            return Err(EngineError::Invalid(format!("`{bad}` is not an action this automation may draft for unnamed")));
        }
        let reg = self.registry();
        let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let path = a.dir.join(layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&path);
        let original = crate::definitions::read_lf(&path, &rel)?;
        let edit = |t: &str| scope::tighten(t, &keep).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")));
        let edited = edit(&original)?;
        let preview =
            TightenPreview { file: rel.clone(), diff: line_diff(&original, &edited), hash: sha(&original, &keep), keep: keep.clone() };
        if dry_run {
            return Ok(preview);
        }
        let hash = hash.ok_or_else(|| EngineError::Invalid("the preview's hash is needed".into()))?.to_string();
        // Compare-and-set under the edits lock: the text edited is the text previewed.
        let stale = format!("{rel} or the actions kept changed since this was shown: look at the change again");
        self.edit_definition(
            &path,
            |t| if sha(t, &keep) == hash { edit(t) } else { Err(EngineError::Conflict(stale)) },
            "this change to its permissions",
        )
        .await?;
        self.audit(
            "me",
            "definition.tightened",
            format!("automation:{id}"),
            json!({ "file": rel, "from": view.default, "kept": keep, "dropped": view.actions.iter().filter(|x| !keep.contains(&x.id)).map(|x| &x.id).collect::<Vec<_>>() }),
        )
        .await;
        Ok(preview)
    }
}
