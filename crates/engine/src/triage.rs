//! Triage you can steer (#14 slice 8): Settings → Triage.
//!
//! What the card shows (items you captured and the AI tool triaged in the last 30
//! days, how many you kept as triage set them, where you changed them) and
//! your rules in `triage.md`, saved only with the hash you previewed. No
//! model writes anything here: you write the rules.

use std::collections::BTreeMap;

use chrono::Duration;
use hangar_core::enums::TriageState;
use hangar_core::tag_edit::line_diff;
use hangar_core::triage::{RULES_FILE, check_rules, rules_version};
use serde::Serialize;
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// How far back the card looks.
const WINDOW_DAYS: i64 = 30;

/// Items where the owner made one kind of change.
#[derive(Debug, Clone, Serialize)]
pub struct CorrectionGroup {
    pub field: String,
    pub claude: String,
    pub yours: String,
    /// Item id and title (the owner's own capture).
    pub items: Vec<(String, String)>,
}

/// Settings → Triage.
#[derive(Debug, Clone, Serialize)]
pub struct TriageView {
    /// The tool and model triage uses.
    pub model: String,
    /// Items you captured that the AI tool triaged, in the last 30 days.
    pub triaged: usize,
    /// …of which you changed neither priority nor owner within 48 hours.
    pub kept: usize,
    pub corrections: Vec<CorrectionGroup>,
    /// Your rules as the file holds them (`None`: no file yet).
    pub rules: Option<String>,
    /// The file's hash, needed back to save.
    pub hash: String,
    pub version: Option<String>,
    /// Why the file cannot be used, when it cannot.
    pub problem: Option<String>,
}

/// What Save would write.
#[derive(Debug, Clone, Serialize)]
pub struct RulesPreview {
    pub diff: String,
    pub hash: String,
    pub version: Option<String>,
}

fn sha(text: &str) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

impl<S: crate::Scope> Engine<S> {
    fn rules_path(&self) -> std::path::PathBuf {
        self.layout().root().join(RULES_FILE)
    }

    pub async fn triage_view(&self) -> Result<TriageView> {
        let reg = self.registry();
        let agent = reg.settings.default_agent;
        let model = reg.settings.triage_model.clone().map_or_else(|| agent.name().to_string(), |m| format!("{} · {m}", agent.name()));
        let since = self.now() - Duration::days(WINDOW_DAYS);
        let items = self.inner.store.triaged_hand_items().await?;
        let triaged: Vec<_> = items
            .iter()
            .filter(|i| i.triage.state == TriageState::Done && i.triage.at.is_some_and(|at| at >= since))
            // triage set something (you may have decided first).
            .filter(|i| i.triage.set_priority.is_some() || i.triage.set_owner.is_some())
            .collect();
        let rows = self.inner.store.triage_corrections(since).await?;
        let corrected: std::collections::HashSet<&str> = rows.iter().map(|r| r.item_id.as_str()).collect();
        let kept = triaged.iter().filter(|i| !corrected.contains(i.id.as_str())).count();
        let ids: Vec<String> = rows.iter().map(|r| r.item_id.clone()).collect();
        let titles = self.inner.store.item_titles(&ids).await?;
        let title = |id: &str| titles.get(id).cloned().unwrap_or_else(|| "(deleted)".into());
        let mut groups: BTreeMap<(String, String, String), Vec<(String, String)>> = BTreeMap::new();
        for r in &rows {
            groups.entry((r.field.clone(), r.claude.clone(), r.yours.clone())).or_default().push((r.item_id.clone(), title(&r.item_id)));
        }
        let mut corrections: Vec<CorrectionGroup> =
            groups.into_iter().map(|((field, claude, yours), items)| CorrectionGroup { field, claude, yours, items }).collect();
        corrections.sort_by_key(|g| std::cmp::Reverse(g.items.len()));
        let (rules, problem) = match std::fs::read_to_string(self.rules_path()) {
            Ok(t) => {
                let t = hangar_core::endings::normalized(&t);
                let problem = check_rules(&t).err();
                (Some(t), problem)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, None),
            Err(e) => (None, Some(format!("it cannot be read: {e}"))),
        };
        let hash = sha(rules.as_deref().unwrap_or_default());
        let version = rules.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(rules_version);
        Ok(TriageView { model, triaged: triaged.len(), kept, corrections, rules, hash, version, problem })
    }

    /// Save your triage rules: `dry_run` shows the change and the file's hash;
    /// otherwise `hash` must be that hash (the file is what you saw).
    pub async fn set_triage_rules(&self, text: &str, hash: Option<&str>, dry_run: bool) -> Result<RulesPreview> {
        let text = format!("{}\n", crate::definitions::typed(text).trim_end());
        check_rules(&text).map_err(|why| EngineError::Invalid(format!("not saved: {why}")))?;
        let _one_at_a_time = self.inner.edits.lock().await;
        let path = self.rules_path();
        let current = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let version = Some(text.trim()).filter(|t| !t.is_empty()).map(rules_version);
        let preview = RulesPreview {
            diff: line_diff(&hangar_core::endings::normalized(&current), &text),
            hash: sha(&hangar_core::endings::normalized(&current)),
            version: version.clone(),
        };
        // A file no one shape would keep is refused before it is shown as savable (#24).
        let written = crate::definitions::keep_endings(RULES_FILE, &text, &current)?;
        if dry_run {
            return Ok(preview);
        }
        if hash != Some(preview.hash.as_str()) {
            return Err(EngineError::Conflict(format!("{RULES_FILE} changed since this was shown: look at the change again")));
        }
        crate::definitions::write_atomic(&path, &written, &current).map_err(|e| crate::definitions::file_error(RULES_FILE, e))?;
        self.audit("me", "triage.rules", RULES_FILE.to_string(), json!({ "version": version })).await;
        self.inner.bus.publish("triage", None);
        Ok(preview)
    }
}
