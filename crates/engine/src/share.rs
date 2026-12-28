//! Share a general instruction (#87): one guideline for many automations.
//!
//! Two doors lead here, and both end in the same exact edit:
//!
//! - **Change… (and so Talk it through)** may offer, for a change that only adds one line of wording to a guideline of the
//!   automation, "make it a shared guideline". It is offered only when the model said the line is general *and* Hangar's
//!   own check agrees ([`hangar_core::share::general`]); the owner ticks the automations, and a shared guideline that
//!   already says something close is offered for extending instead.
//! - **A repeat** (the same rule in the local guidelines of two or more automations, found from the words alone, no model)
//!   is a suggestion in the Inbox, through the one-click flow: Change… with the exact edits, Keep as is, Undo, a History
//!   row, Stop suggesting.
//!
//! What keeps it safe:
//! - a shared guideline changes other automations, so it is a widening: the preview names every automation and file, a
//!   held automation can never be ticked, a paused or disabled one is unticked until the owner ticks it, and nothing is
//!   written without the owner's click on a preview whose hash is checked again inside the edit lock;
//! - the text is the rule as Hangar checked it (the learned-rule checks, plus the conservative judgement that it names
//!   nothing about the job); the model's text is outside text and only ever reaches a file as that one checked line;
//! - the write is journalled first (the `changes` row, files named from the home's root), applied file by file, loaded
//!   again, and put back whole if anything stops loading; a stop in the middle is settled from the files at startup;
//! - Undo is the stored before and after of every file, byte for byte, and is refused when any file is not as the share
//!   left it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::change::{self as change_core, Files};
use hangar_core::endings::Shape;
use hangar_core::friction::Kind;
use hangar_core::model::AuditEntry;
use hangar_core::registry::{Automation, Registry};
use hangar_core::share::{self as core, CloseKind, Shared};
use hangar_core::spec::automation::AutomationSpec;
use hangar_core::tune::{Suggestion, SuggestionStatus};
use hangar_store::{ChangeFile, ChangeRecord};
use serde::Serialize;
use serde_json::{Value, json};

use crate::definitions::{file_error, in_shape, lf_text, write_atomic, write_new_atomic};
use crate::{Engine, EngineError, Result};

pub use core::HOME;

/// A turned-down offer keeps the same rule quiet for good; a stale one for this many days (the rule stopped being a repeat, which does not come back by itself).
const STALE_HOLD_DAYS: i64 = 7;

/// A file the change touches: before and after as the disk holds them, and the same without the file's line endings.
#[derive(Debug, Clone)]
struct PlanEdit {
    rel: String,
    /// What the file holds now (`None`: it does not exist), as bytes on disk.
    before: Option<String>,
    after: String,
    /// `link`, `new`, `line`, `removed`.
    what: &'static str,
    /// The automation it belongs to, if it is one's own file.
    automation: Option<String>,
    /// For a local copy removed: the line exactly as written there.
    line: Option<String>,
    /// What the preview compares: `before` with `\n` endings.
    before_lf: Option<String>,
    after_lf: String,
}

/// One automation the rule could be shared with, as the owner sees it.
#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub id: String,
    pub name: String,
    /// `ok`, `paused`, `disabled` or `held`.
    pub state: &'static str,
    /// Why it cannot be ticked, or why it is not ticked by default.
    pub why: Option<String>,
    /// Whether the owner may tick it.
    pub tickable: bool,
    /// Ticked by default.
    pub ticked: bool,
    /// The automation the instruction was given on: always in.
    pub origin: bool,
    /// How many guidelines it uses now.
    pub uses: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Named {
    pub id: String,
    pub name: String,
}

/// A shared guideline that already says this, or something close.
#[derive(Debug, Clone, Serialize)]
pub struct ExtendOffer {
    pub id: String,
    pub name: String,
    pub file: String,
    /// It already holds this very rule: only a link is needed.
    pub same: bool,
    /// Its closest line.
    pub line: String,
    /// The automations that use it now: they read the added line too.
    pub users: Vec<Named>,
}

/// What Change… shows beside a change that is one line of wording.
#[derive(Debug, Clone, Serialize)]
pub struct ShareOffer {
    pub rule: String,
    pub extend: Option<ExtendOffer>,
    /// Why a close guideline is not offered for extending, when one exists.
    pub extend_note: Option<String>,
    pub automations: Vec<Candidate>,
    /// The id a new guideline would get.
    pub new_id: String,
}

/// What the owner chose: who gets the link, and whether to extend the close guideline Hangar named.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    #[serde(default)]
    pub automations: Vec<String>,
    /// The id of the offered close guideline, to extend it; none for a new one.
    #[serde(default)]
    pub extend: Option<String>,
    /// Each file of the preview and the short hash it had then (`FileView::was`): a refusal after a change names the files.
    #[serde(default)]
    pub seen: BTreeMap<String, String>,
}

/// One file of a preview.
#[derive(Debug, Clone, Serialize)]
pub struct FileView {
    pub file: String,
    /// A short hash of the file as previewed, sent back with Apply so a refusal can name what changed.
    pub was: String,
    /// For a local copy removed: the line exactly as it is written there.
    pub line: Option<String>,
    /// `new`, `link`, `line` (added to a shared guideline) or `removed` (a local copy).
    pub what: &'static str,
    pub automation: Option<String>,
    pub diff: Vec<[String; 2]>,
}

/// The exact change, before anything is written.
#[derive(Debug, Clone, Serialize)]
pub struct SharePreview {
    pub rule: String,
    pub guideline: String,
    pub extending: bool,
    /// The guideline already says it: only links are written.
    pub same: bool,
    /// The files as previewed; Apply must send it back.
    pub hash: String,
    pub files: Vec<FileView>,
    pub automations: Vec<Candidate>,
    /// The automations that already use the guideline and read the added line too.
    pub users: Vec<Named>,
}

/// A share that was written.
#[derive(Debug, Clone, Serialize)]
pub struct SharedView {
    pub change_id: String,
    pub guideline: String,
    pub extended: bool,
    pub files: Vec<String>,
    pub automations: Vec<Named>,
    pub removed: usize,
}

/// A share, for the automation's card and the suggestion's page.
#[derive(Debug, Clone, Serialize)]
pub struct ShareCard {
    pub change_id: String,
    /// `applied` or `reverted`.
    pub state: String,
    pub applied_at: chrono::DateTime<Utc>,
    pub reverted_at: Option<chrono::DateTime<Utc>>,
    pub rule: String,
    pub guideline: String,
    pub extended: bool,
    /// `change` or `suggestion`.
    pub via: &'static str,
    pub automations: Vec<Named>,
    pub removed: usize,
    pub files: Vec<String>,
    pub diff: Vec<[String; 2]>,
    /// Undo would write: every file is as the share left it, or already back as it was (a half-done Undo is finished).
    pub can_undo: bool,
    /// What stops Undo, in words: the file edited since, or the automation outside the share that links what it made.
    pub blocker: Option<String>,
}

/// What a merge suggestion's card shows beyond the suggestion.
#[derive(Debug, Clone, Serialize)]
pub struct Facts {
    pub rule: String,
    pub guideline: String,
    /// It adds the rule to a shared guideline that already says something close.
    pub extending: bool,
    pub automations: Vec<Candidate>,
    /// For each automation, where the rule is now: its id, its name and the file.
    pub copies: Vec<(String, String, String)>,
    /// The share, once it was applied.
    pub share: Option<ShareCard>,
}

/// A short hash of a file as it was previewed.
fn was_of(rel: &str, before_lf: Option<&String>) -> String {
    let one: Files = [(rel.to_string(), before_lf.cloned())].into();
    change_core::files_hash(&one)[..8].to_string()
}

/// Why a hash no longer matches, in words: the files that are not as they were previewed, each with its two short hashes.
fn stale_message(plan: &Plan, seen: &BTreeMap<String, String>) -> String {
    let changed: Vec<String> = plan
        .edits
        .iter()
        .filter_map(|e| {
            let now = was_of(&e.rel, e.before_lf.as_ref());
            seen.get(&e.rel).filter(|w| **w != now).map(|w| format!("{} (previewed {w}, now {now})", e.rel))
        })
        .collect();
    if changed.is_empty() {
        "the files changed after this preview, so nothing was written. Preview again".into()
    } else {
        format!("{} changed after this preview, so nothing was written. Preview again", changed.join(", "))
    }
}

/// A pass over the home with the two fingerprints it was made under (the files on disk, the registry loaded).
pub(crate) type KeptScan = ((u64, u64), Arc<Scan>);

/// What one pass over the home reads, once (see `Engine::scan`).
#[derive(Debug, Default)]
pub(crate) struct Scan {
    /// What each automation is about.
    about: BTreeMap<String, BTreeSet<String>>,
    /// The shared guidelines that may be extended.
    shared: Vec<Shared>,
    /// Why a link cannot be added to an automation's file, if so.
    link: BTreeMap<String, Option<String>>,
    /// Every local guideline: `(automation, file relative to the home, text)`.
    texts: Vec<(String, String, String)>,
    /// The ids no new shared guideline may take.
    taken: BTreeSet<String>,
}

/// Whether a suggestion is one of these.
pub(crate) fn is_home(s: &Suggestion) -> bool {
    s.automation_id == HOME
}

fn tag_key(id: &str) -> String {
    format!("suggestion:{id}")
}

/// The words of what an automation is about: every text in its definition, and the ids of what it uses.
fn about(a: &Automation) -> BTreeSet<String> {
    fn leaves(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.push(s.clone()),
            Value::Array(l) => l.iter().for_each(|x| leaves(x, out)),
            Value::Object(m) => m.values().for_each(|x| leaves(x, out)),
            _ => {}
        }
    }
    let mut parts = vec![a.id.clone()];
    if let Ok(v) = serde_json::to_value(&a.spec) {
        leaves(&v, &mut parts);
        // The ids that are keys: its connectors, its actions.
        for path in [["capabilities", "connectors"], ["permissions", "actions"]] {
            if let Some(m) = v.get(path[0]).and_then(|c| c.get(path[1])).and_then(Value::as_object) {
                parts.extend(m.keys().cloned());
            }
        }
        if let Some(m) = v.get("permissions").and_then(Value::as_object) {
            parts.extend(m.keys().cloned());
        }
    }
    core::job_terms(parts.iter().map(String::as_str))
}

impl<S: crate::Scope> Engine<S> {
    fn home_path(&self, rel: &str) -> Result<PathBuf> {
        core::home_file_ok(rel).map_err(EngineError::Invalid)?;
        let root = self.layout().root().to_path_buf();
        let mut at = root.clone();
        let parts: Vec<&str> = rel.split('/').collect();
        for (i, p) in parts.iter().enumerate() {
            at.push(p);
            match at.symlink_metadata() {
                Ok(m) if m.file_type().is_symlink() => {
                    return Err(EngineError::Invalid(format!("{rel} goes through a symlink, so Hangar does not change it")));
                }
                Ok(m) if i + 1 == parts.len() && !m.is_file() => {
                    return Err(EngineError::Invalid(format!("{rel} is not a plain file, so Hangar does not change it")));
                }
                _ => {}
            }
        }
        Ok(root.join(rel))
    }

    /// A file as the disk holds it, and with `\n` endings and the shape to put back. `None` when it does not exist.
    fn read_home(&self, rel: &str) -> Result<Option<(String, String, Shape)>> {
        let path = self.home_path(rel)?;
        match std::fs::read_to_string(&path) {
            Ok(raw) => {
                let (lf, shape) = lf_text(rel, &raw)?;
                Ok(Some((raw, lf, shape)))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(file_error(rel, e)),
        }
    }

    /// Whether an automation is held, paused or disabled, as the owner sees it.
    async fn state_of(&self, a: &Automation) -> Result<(&'static str, Option<String>)> {
        let t = self.inner.store.trigger_state(&a.id).await?;
        Ok(if t.tripped_by.is_some() {
            ("held", Some("held after a possible prompt injection: release it first".to_string()))
        } else if t.paused {
            ("paused", Some("paused: it does not run, so nothing would change for now".to_string()))
        } else if !a.spec.enabled {
            ("disabled", Some("disabled: it does not run, so nothing would change for now".to_string()))
        } else {
            ("ok", None)
        })
    }

    /// The shared guidelines Hangar may extend: plain files it can edit, whose front matter holds words only.
    fn shared_docs_sync(&self, reg: &Registry) -> Vec<Shared> {
        reg.guidelines
            .values()
            .filter(|g| g.id != crate::analyse::LEARNED_ID)
            .filter_map(|g| {
                let rel = format!("{}/{}.md", hangar_core::layout::GUIDELINES_DIR, g.id);
                let (_, text, _) = self.read_home(&rel).ok().flatten()?;
                change_core::front_extras(&text).ok().filter(Vec::is_empty)?;
                Some(Shared { id: g.id.clone(), name: g.name.clone(), description: g.description.clone(), tags: g.tags.clone(), text })
            })
            .collect()
    }

    fn users_of(reg: &Registry, guideline: &str) -> Vec<Named> {
        reg.automations
            .values()
            .filter(|a| a.spec.guidelines.iter().any(|g| g == guideline))
            .map(|a| Named { id: a.id.clone(), name: a.spec.name.clone() })
            .collect()
    }

    /// Run file work off the async threads (#87): every read and write of definition files goes through here.
    pub(crate) async fn blocking<T: Send + 'static>(&self, f: impl FnOnce(&Self) -> T + Send + 'static) -> Result<T> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || f(&me)).await.map_err(|e| EngineError::Io(format!("a file task stopped: {e}")))
    }

    /// Everything one pass over the home reads, once: what each automation is about, the shared guidelines, whether a link
    /// can be added to each file, every local guideline's text and the ids that are taken. Kept while no definition file
    /// changes (a fingerprint of their sizes and times), so looking at a page again costs a stat of the files, not a read.
    async fn scan(&self) -> Result<Arc<Scan>> {
        let root = self.layout().root().to_path_buf();
        let print = self.blocking(move |_| hangar_core::registry::fingerprint(&root)).await?;
        let reg = self.registry();
        let key = (print, reg.fingerprint);
        if let Some((k, s)) = self.inner.share_scan.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
            && k == key
        {
            return Ok(s);
        }
        let scan = Arc::new(self.blocking(move |e| e.scan_sync(&reg)).await?);
        *self.inner.share_scan.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((key, scan.clone()));
        Ok(scan)
    }

    fn scan_sync(&self, reg: &Registry) -> Scan {
        let mut taken: BTreeSet<String> = reg.guidelines.keys().cloned().collect();
        if let Ok(rd) = std::fs::read_dir(self.layout().guidelines()) {
            taken.extend(rd.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".md")).map(String::from)));
        }
        let mut s = Scan { shared: self.shared_docs_sync(reg), ..Scan::default() };
        for a in reg.automations.values() {
            s.about.insert(a.id.clone(), about(a));
            taken.extend(a.local_guidelines.keys().cloned());
            let rel = format!("{}/{}/automation.yaml", hangar_core::layout::AUTOMATIONS_DIR, a.id);
            let problem = match self.read_home(&rel) {
                Ok(Some((_, lf, _))) => core::link(&lf, "probe-link").err().map(|e| format!("{e}: link it by hand")),
                Ok(None) => Some("its file is gone".into()),
                Err(e) => Some(e.to_string()),
            };
            s.link.insert(a.id.clone(), problem);
            for d in a.local_guidelines.values() {
                let Ok(rel) = d.path.strip_prefix(self.layout().root()) else { continue };
                if let Ok(text) = std::fs::read_to_string(&d.path) {
                    s.texts.push((a.id.clone(), rel.to_string_lossy().replace('\\', "/"), hangar_core::endings::normalized(&text)));
                }
            }
        }
        s.taken = taken;
        s
    }

    /// Where an automation's local guidelines say `norm`: `(file relative to the home, the lines as written)`.
    fn copies_in(scan: &Scan, automation: &str, norm: &str) -> Vec<(String, Vec<String>)> {
        scan.texts
            .iter()
            .filter(|(a, ..)| a == automation)
            .filter_map(|(_, rel, text)| {
                let lines = core::copies_of(text, norm);
                (!lines.is_empty()).then(|| (rel.clone(), lines))
            })
            .collect()
    }

    /// The automations a rule could be shared with. `merge`: the normalised rule they must hold exactly once in their own
    /// local guidelines (a merge removes that copy, which must itself be a plain general rule as written). One that already
    /// uses `target` is left out.
    async fn candidates(
        &self,
        scan: &Scan,
        reg: &Registry,
        rule: &str,
        origin: Option<&str>,
        target: Option<&str>,
        merge: Option<&str>,
    ) -> Result<Vec<Candidate>> {
        let no_words = BTreeSet::new();
        let mut out = Vec::new();
        for a in reg.automations.values() {
            if target.is_some_and(|t| a.spec.guidelines.iter().any(|g| g == t)) {
                continue;
            }
            let about = scan.about.get(&a.id).unwrap_or(&no_words);
            let copies = merge.map(|n| Self::copies_in(scan, &a.id, n));
            if merge.is_some() && copies.as_ref().is_some_and(Vec::is_empty) {
                continue;
            }
            let (state, why) = self.state_of(a).await?;
            let is_origin = origin == Some(a.id.as_str());
            let mut problem = if state == "held" { why.clone() } else { None };
            if problem.is_none() {
                problem = core::general(rule, about).err().map(|e| format!("{e}, so it stays local there"));
            }
            if problem.is_none() {
                problem = scan.link.get(&a.id).cloned().flatten();
            }
            if problem.is_none() && merge.is_some() && copies.as_ref().is_some_and(|c| c.len() != 1 || c[0].1.len() != 1) {
                problem = Some("it says the rule more than once, or in more than one file: remove the extra copies by hand".into());
            }
            // The line that would be removed is the one written there: it must be a plain rule on its own, not only the same words.
            if problem.is_none()
                && let Some(c) = copies.as_ref().and_then(|c| c.first())
                && let Some(line) = c.1.first()
                && let Err(e) = core::general(line, about)
            {
                problem = Some(format!("its own copy, “{line}”, is not a plain rule about wording ({e}), so it stays as it is"));
            }
            let tickable = problem.is_none();
            out.push(Candidate {
                id: a.id.clone(),
                name: a.spec.name.clone(),
                state,
                why: problem.or(why),
                tickable,
                ticked: tickable && (state == "ok" || is_origin),
                origin: is_origin,
                uses: a.spec.guidelines.len() + a.local_guidelines.len(),
            });
        }
        out.sort_by(|x, y| y.origin.cmp(&x.origin).then_with(|| x.name.cmp(&y.name)));
        Ok(out)
    }

    /// Why extending `guideline` with `rule` would reach an automation that already uses it: one that is held, or that the
    /// rule is about (an automation reads what is added whether or not it was ticked).
    async fn users_problem(&self, scan: &Scan, reg: &Registry, rule: &str, guideline: &str) -> Result<Option<String>> {
        let no_words = BTreeSet::new();
        for a in reg.automations.values().filter(|a| a.spec.guidelines.iter().any(|g| g == guideline)) {
            if self.state_of(a).await?.0 == "held" {
                return Ok(Some(format!("{} already uses it and is held after a possible prompt injection", a.spec.name)));
            }
            if let Err(e) = core::general(rule, scan.about.get(&a.id).unwrap_or(&no_words)) {
                return Ok(Some(format!("{} already uses it, and the rule {e}", a.spec.name)));
            }
        }
        Ok(None)
    }

    /// Read these files (each as the disk holds it, with `\n` endings and the shape to put back), off the async threads.
    async fn read_many(&self, rels: Vec<String>) -> Result<BTreeMap<String, Option<(String, String, Shape)>>> {
        self.blocking(move |e| rels.into_iter().map(|r| e.read_home(&r).map(|v| (r, v))).collect::<Result<BTreeMap<_, _>>>()).await?
    }

    /// What Change… offers for a proposal, if anything: the offer, and the rule it is about.
    pub(crate) async fn share_offer(
        &self,
        origin: &Automation,
        proposal: &change_core::Proposal,
        files: &Files,
    ) -> (Option<(String, ShareOffer)>, Option<String>) {
        let none = (None, None);
        let [c] = proposal.changes.as_slice() else { return none };
        if !c.widening.is_empty() || !c.depends_on.is_empty() {
            return none;
        }
        let touched: BTreeSet<&str> = c.edits.iter().map(|e| e.file.as_str()).collect();
        let [file] = touched.iter().copied().collect::<Vec<_>>()[..] else { return none };
        if !file.starts_with("guidelines/") {
            return none;
        }
        let Some(new) = change_core::apply(files, &[c]).ok().and_then(|f| f.get(file).cloned().flatten()) else { return none };
        let old = files.get(file).cloned().flatten().unwrap_or_default();
        let Some(rule) = added_rule(&old, &new) else { return none };
        // The tool did not call it general: nothing is offered, and nothing is said (it was never claimed).
        if !c.general {
            return none;
        }
        match self.offer_for(origin, &rule).await {
            Ok(Some(o)) => (Some(o), None),
            Ok(None) => (None, Some(self.not_offered_why(origin, &rule).await)),
            Err(_) => none,
        }
    }

    /// Why a line of wording that Change… adds is kept local, in one sentence: the offer area says it instead of staying empty.
    async fn not_offered_why(&self, origin: &Automation, rule: &str) -> String {
        let why = match self.scan().await {
            Err(e) => e.to_string(),
            Ok(scan) => match core::general(rule, scan.about.get(&origin.id).unwrap_or(&BTreeSet::new())) {
                Err(e) => format!("it is kept for this automation only: the line {e}"),
                Ok(_) if self.state_of(origin).await.is_ok_and(|s| s.0 == "held") => {
                    "this automation is held, so nothing new is shared from it".into()
                }
                Ok(_) => scan.link.get(&origin.id).cloned().flatten().unwrap_or_else(|| "it cannot be offered now".into()),
            },
        };
        format!("Not offered as a shared guideline: {why}.")
    }

    async fn offer_for(&self, origin: &Automation, rule: &str) -> Result<Option<(String, ShareOffer)>> {
        let reg = self.registry();
        let scan = self.scan().await?;
        let no_words = BTreeSet::new();
        let Ok(rule) = core::general(rule, scan.about.get(&origin.id).unwrap_or(&no_words)) else { return Ok(None) };
        if self.state_of(origin).await?.0 == "held" || scan.link.get(&origin.id).is_some_and(Option::is_some) {
            return Ok(None);
        }
        let close = core::closest(&rule, &scan.shared);
        // Extending reaches every automation that already uses the guideline, ticked or not: when one of them is held or the
        // rule is about it, a new guideline is offered instead, and the offer says why.
        let mut extend_note = None;
        let close = match close {
            Some(c) if c.kind == CloseKind::Close => match self.users_problem(&scan, &reg, &rule, &c.id).await? {
                Some(why) => {
                    extend_note = Some(format!("A shared guideline already says something close, but it is not extended: {why}."));
                    None
                }
                None => Some(c),
            },
            other => other,
        };
        let extend = close.map(|c| {
            let g = reg.guidelines.get(&c.id);
            ExtendOffer {
                name: g.map_or_else(|| c.id.clone(), |g| g.name.clone()),
                file: format!("{}/{}.md", hangar_core::layout::GUIDELINES_DIR, c.id),
                same: c.kind == CloseKind::Same,
                line: c.line,
                users: Self::users_of(&reg, &c.id),
                id: c.id,
            }
        });
        let automations = self.candidates(&scan, &reg, &rule, Some(&origin.id), extend.as_ref().map(|e| e.id.as_str()), None).await?;
        // The origin may already use the guideline it would extend: then nothing is left to link there, and the offer is moot.
        if !automations.iter().any(|c| c.origin) && extend.as_ref().is_none_or(|e| e.same) {
            return Ok(None);
        }
        let new_id = Self::new_id(&scan, &reg, &rule);
        Ok(Some((rule.clone(), ShareOffer { rule, extend, extend_note, automations, new_id })))
    }

    /// An id for a new shared guideline that no guideline, local or shared, loaded or not, has.
    fn new_id(scan: &Scan, reg: &Registry, rule: &str) -> String {
        let mut taken = scan.taken.clone();
        taken.extend(reg.guidelines.keys().cloned());
        core::id_for(rule, &taken)
    }

    /// The exact edits for one choice. Pure over the files as they are now: the preview and the write both build it, so
    /// what was previewed is what is written, or the hash differs and nothing is.
    async fn plan(&self, p: &Input) -> Result<Plan> {
        let reg = self.registry();
        let scan = self.scan().await?;
        let rule =
            core::general(&p.rule, &BTreeSet::new()).map_err(|e| EngineError::Invalid(format!("this rule cannot be shared: {e}")))?;
        let norm = core::normalise(&rule);
        // The guideline it goes into.
        let (guideline, extending) = match &p.extend {
            Some(gid) => {
                let g = reg.guidelines.get(gid).filter(|g| g.id != crate::analyse::LEARNED_ID);
                let g = g.ok_or_else(|| EngineError::Conflict(format!("the shared guideline {gid} is gone, so nothing was changed")))?;
                (g.id.clone(), true)
            }
            None => (p.new_id.clone().unwrap_or_else(|| Self::new_id(&scan, &reg, &rule)), false),
        };
        let target = guideline.as_str();
        let candidates = self.candidates(&scan, &reg, &rule, p.origin.as_deref(), extending.then_some(target), p.norm.as_deref()).await?;
        let mut chosen: Vec<&Candidate> = Vec::new();
        let mut want: Vec<&String> = p.ticked.iter().chain(p.origin.iter()).collect();
        want.sort();
        want.dedup();
        for id in want {
            let c = candidates
                .iter()
                .find(|c| &c.id == id)
                .ok_or_else(|| EngineError::Conflict(format!("{id} cannot take this rule now, so nothing was changed: preview again")))?;
            if !c.tickable {
                return Err(EngineError::Conflict(format!(
                    "{} cannot be ticked: {}",
                    c.name,
                    c.why.clone().unwrap_or_else(|| "it cannot take the link".into())
                )));
            }
            chosen.push(c);
        }
        if chosen.is_empty() {
            return Err(EngineError::Invalid("tick at least one automation".into()));
        }
        // Everything this plan reads, once, off the async threads.
        let gfile = format!("{}/{guideline}.md", hangar_core::layout::GUIDELINES_DIR);
        let mut rels = vec![gfile.clone()];
        for c in &chosen {
            rels.push(format!("{}/{}/automation.yaml", hangar_core::layout::AUTOMATIONS_DIR, c.id));
            if let Some(n) = &p.norm {
                rels.extend(Self::copies_in(&scan, &c.id, n).into_iter().map(|(f, _)| f));
            }
        }
        let files = self.read_many(rels).await?;
        let file = |rel: &str| files.get(rel).cloned().flatten();
        let (same, shared_before) = if extending {
            let (raw, lf, shape) = file(&gfile).ok_or_else(|| EngineError::Conflict(format!("{gfile} is gone, so nothing was changed")))?;
            change_core::front_extras(&lf)
                .ok()
                .filter(Vec::is_empty)
                .ok_or_else(|| EngineError::Invalid(format!("{gfile} has more than words in its front matter, so extend it by hand")))?;
            let same = core::rules_of(&lf).iter().any(|r| core::normalise(r) == norm);
            // Adding a line reaches the automations that already use it: none held, the rule about none of them. A guideline
            // that already says it gets only links, so nobody who uses it reads anything new.
            if !same && let Some(why) = self.users_problem(&scan, &reg, &rule, target).await? {
                return Err(EngineError::Conflict(format!("it cannot be added to {guideline}: {why}. Share it as a new guideline")));
            }
            (same, Some((gfile.clone(), raw, lf, shape)))
        } else {
            if reg.guidelines.contains_key(&guideline) || file(&gfile).is_some() {
                return Err(EngineError::Conflict(format!("a guideline {guideline} exists now, so nothing was changed: preview again")));
            }
            (false, None)
        };
        let mut edits: Vec<PlanEdit> = Vec::new();
        // The shared file first.
        match shared_before {
            None => {
                let text = core::new_guideline(&guideline, &rule);
                edits.push(PlanEdit {
                    rel: gfile.clone(),
                    before: None,
                    before_lf: None,
                    after: text.clone(),
                    after_lf: text,
                    what: "new",
                    automation: None,
                    line: None,
                });
            }
            Some((rel, raw, lf, shape)) if !same => {
                let after_lf = core::extended(&lf, &rule);
                edits.push(PlanEdit {
                    after: in_shape(&rel, &after_lf, shape)?,
                    after_lf,
                    rel,
                    before: Some(raw),
                    before_lf: Some(lf),
                    what: "line",
                    automation: None,
                    line: None,
                });
            }
            Some(_) => {}
        }
        for c in chosen {
            let a = reg.automations.get(&c.id).ok_or_else(|| EngineError::NotFound(format!("automation {}", c.id)))?;
            let rel = format!("{}/{}/automation.yaml", hangar_core::layout::AUTOMATIONS_DIR, a.id);
            let (raw, lf, shape) = file(&rel).ok_or_else(|| EngineError::Conflict(format!("{rel} is gone")))?;
            let after_lf = core::link(&lf, target).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")))?;
            // Exactly one change: the link. Checked on the parsed files, as Change… and routines check theirs.
            let parse = |t: &str| hangar_core::yaml::from_str::<AutomationSpec>(t).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")));
            let (old_spec, new_spec) = (parse(&lf)?, parse(&after_lf)?);
            let mut want_spec = old_spec.clone();
            want_spec.guidelines.push(target.to_string());
            if want_spec != new_spec {
                return Err(EngineError::Invalid(format!(
                    "the link would change more than the guidelines of {rel}, so nothing was changed"
                )));
            }
            edits.push(PlanEdit {
                after: in_shape(&rel, &after_lf, shape)?,
                after_lf,
                rel: rel.clone(),
                before: Some(raw),
                before_lf: Some(lf),
                what: "link",
                automation: Some(a.id.clone()),
                line: None,
            });
            if let Some(n) = &p.norm {
                for (file_rel, _) in Self::copies_in(&scan, &a.id, n) {
                    let (raw, lf, shape) = file(&file_rel).ok_or_else(|| EngineError::Conflict(format!("{file_rel} is gone")))?;
                    // The line is judged as it is written there, and shown as it is.
                    let line = core::copies_of(&lf, n).into_iter().next().unwrap_or_default();
                    let about = scan.about.get(&a.id).cloned().unwrap_or_default();
                    core::general(&line, &about)
                        .map_err(|e| EngineError::Conflict(format!("{file_rel}: its line, “{line}”, is not a plain rule ({e})")))?;
                    let after_lf = core::remove_rule(&lf, n).map_err(|e| EngineError::Conflict(format!("{file_rel}: {e}")))?;
                    edits.push(PlanEdit {
                        after: in_shape(&file_rel, &after_lf, shape)?,
                        after_lf,
                        rel: file_rel,
                        before: Some(raw),
                        before_lf: Some(lf),
                        what: "removed",
                        automation: Some(a.id.clone()),
                        line: Some(line),
                    });
                }
            }
        }
        for e in &edits {
            core::home_file_ok(&e.rel).map_err(EngineError::Invalid)?;
        }
        let mut seen: Files = edits.iter().map(|e| (e.rel.clone(), e.before_lf.clone())).collect();
        seen.insert("~plan".into(), Some(format!("{rule}|{guideline}|{extending}")));
        let hash = change_core::files_hash(&seen);
        let affected: Vec<Candidate> =
            candidates.iter().filter(|c| edits.iter().any(|e| e.automation.as_deref() == Some(c.id.as_str()))).cloned().collect();
        let users = if extending { Self::users_of(&reg, target) } else { vec![] };
        Ok(Plan { rule, guideline, extending, same, edits, hash, affected, users, candidates })
    }

    fn preview_of(plan: &Plan) -> SharePreview {
        SharePreview {
            rule: plan.rule.clone(),
            guideline: plan.guideline.clone(),
            extending: plan.extending,
            same: plan.same,
            hash: plan.hash.clone(),
            files: plan
                .edits
                .iter()
                .map(|e| FileView {
                    file: e.rel.clone(),
                    was: was_of(&e.rel, e.before_lf.as_ref()),
                    line: e.line.clone(),
                    what: e.what,
                    automation: e.automation.clone(),
                    diff: change_core::file_diff(&e.rel, e.before_lf.as_deref(), &e.after_lf),
                })
                .collect(),
            // Every candidate, ticked as the plan has them, so the page can show the ones left out too.
            automations: plan
                .candidates
                .iter()
                .map(|c| Candidate { ticked: plan.affected.iter().any(|a| a.id == c.id), ..c.clone() })
                .collect(),
            users: plan.users.clone(),
        }
    }

    /// The rule of a change Change… proposed, when it is still offered for sharing.
    fn kept_share(&self, pid: &str) -> Result<(String, String, String)> {
        let k = self.kept_for_share(pid)?;
        k.ok_or_else(|| EngineError::Invalid("this change is not offered for sharing".into()))
    }
}

/// What a choice is about.
struct Input {
    rule: String,
    /// The normalised rule a merge removes from each automation's local guidelines.
    norm: Option<String>,
    origin: Option<String>,
    ticked: Vec<String>,
    extend: Option<String>,
    new_id: Option<String>,
}

struct Plan {
    rule: String,
    guideline: String,
    extending: bool,
    same: bool,
    edits: Vec<PlanEdit>,
    hash: String,
    affected: Vec<Candidate>,
    users: Vec<Named>,
    candidates: Vec<Candidate>,
}

/// The one rule a change added to a guideline file: the old lines are all still there, in place, and the only new lines
/// are blank ones and one bullet. `None` otherwise.
pub(crate) fn added_rule(old: &str, new: &str) -> Option<String> {
    let (o, n): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    if n.len() <= o.len() || n[..o.len()] != o[..] {
        return None;
    }
    // A new file: its own front matter and header may come with the rule.
    let extra = &n[o.len()..];
    let bullets: Vec<&&str> = extra.iter().filter(|l| l.trim_start().starts_with("- ") || l.trim_start().starts_with("* ")).collect();
    let [one] = bullets.as_slice() else { return None };
    if !old.is_empty() && extra.iter().any(|l| !l.trim().is_empty() && !std::ptr::eq(*l, **one)) {
        return None;
    }
    let rules = core::rules_of(new);
    let before = core::rules_of(old);
    let ok = rules.len() == before.len() + 1 && before.iter().all(|r| rules.contains(r));
    ok.then(|| one.trim_start()[2..].trim().to_string())
}

impl<S: crate::Scope> Engine<S> {
    /// The exact change for a choice made in Change…, before anything is written.
    pub async fn share_preview(&self, pid: &str, choice: &Choice) -> Result<SharePreview> {
        let input = self.input_of(pid, choice).await?;
        Ok(Self::preview_of(&self.plan(&input).await?))
    }

    async fn input_of(&self, pid: &str, choice: &Choice) -> Result<Input> {
        let (origin, rule, _) = self.kept_share(pid)?;
        let a = self.registry().automations.get(&origin).cloned().ok_or_else(|| EngineError::NotFound(format!("automation {origin}")))?;
        // Only the guideline Hangar named may be extended, and only if it is still the close one.
        let extend = match &choice.extend {
            None => None,
            Some(id) => {
                let (_, offer) =
                    self.offer_for(&a, &rule).await?.ok_or_else(|| EngineError::Conflict("it is no longer offered for sharing".into()))?;
                if offer.extend.as_ref().map(|e| &e.id) != Some(id) {
                    return Err(EngineError::Conflict("that guideline is not the close one Hangar named: preview again".into()));
                }
                Some(id.clone())
            }
        };
        Ok(Input { rule, norm: None, origin: Some(origin), ticked: choice.automations.clone(), extend, new_id: None })
    }
}

impl Engine {
    /// Write what Change… previewed as a shared guideline, instead of the local line. The hash of the previewed files is
    /// checked again inside the edit lock; the kept proposal is dropped afterwards (its other edits, if any, were never made).
    pub async fn share_apply(&self, pid: &str, choice: &Choice, hash: &str) -> Result<SharedView> {
        let _one_at_a_time = self.inner.edits.lock().await;
        let (origin, _, _) = self.kept_share(pid)?;
        let input = self.input_of(pid, choice).await?;
        let plan = self.plan(&input).await?;
        if plan.hash != hash {
            return Err(EngineError::Refused { kind: "stale", conflict: true, message: stale_message(&plan, &choice.seen) });
        }
        let done = self.write_plan(&plan, "change", Some(&origin)).await?;
        self.drop_kept(pid);
        self.friction(Kind::ChangeApplied, |e| {
            e.count = Some(u32::try_from(done.automations.len()).unwrap_or(u32::MAX));
            e.flag = Some(true);
        });
        Ok(done)
    }

    /// The journal, the files, the reload and the audit rows of one plan. Everything it touched is put back if anything
    /// stops loading. Called with the edits lock held.
    async fn write_plan(&self, plan: &Plan, via: &str, origin: Option<&str>) -> Result<SharedView> {
        let id = hangar_core::model::new_id();
        let dir_made = plan.edits.iter().any(|e| e.what == "new") && !self.blocking(|e| e.layout().guidelines().exists()).await?;
        let mut files: Vec<ChangeFile> =
            plan.edits.iter().map(|e| ChangeFile { file: e.rel.clone(), before: e.before.clone(), after: e.after.clone() }).collect();
        if dir_made {
            files.push(ChangeFile { file: format!("{}/", hangar_core::layout::GUIDELINES_DIR), before: None, after: String::new() });
        }
        let n = u32::try_from(plan.affected.len()).unwrap_or(u32::MAX);
        let rec = ChangeRecord {
            id: id.clone(),
            automation_id: HOME.into(),
            applied_at: self.now(),
            reverted_at: None,
            state: "applying".into(),
            sentence: hangar_core::analyse::cut(&plan.rule, 200),
            files,
            included: n,
            total: n,
            widening_offered: n,
            widening_ticked: n,
            checked: via.into(),
            cost_usd: None,
        };
        let before_reg = self.registry();
        self.inner.store.add_change(rec.clone()).await?;
        // A held automation never gets new text: its state is read again here, after the journal row and before the first
        // file, as close to the write as the edits lock allows. The window that remains is the few milliseconds between this
        // read and the last file written: a tripwire in that time still holds the automation, which then runs nothing, and
        // the share is words only.
        for c in &plan.affected {
            let held = match self.inner.store.trigger_state(&c.id).await {
                Ok(t) => t.tripped_by.is_some(),
                Err(e) => {
                    let _ = self.inner.store.roll_back_change(&id, None).await;
                    return Err(e.into());
                }
            };
            if held {
                let _ = self.inner.store.roll_back_change(&id, None).await;
                return Err(EngineError::Conflict(format!(
                    "{} was held after a possible prompt injection while this was being prepared, so nothing was written",
                    c.name
                )));
            }
        }
        // The same for the automations that already use a guideline this adds a line to: they read it too.
        if plan.extending && !plan.same {
            let (reg, scan) = (self.registry(), self.scan().await);
            let problem = match scan {
                Ok(scan) => self.users_problem(&scan, &reg, &plan.rule, &plan.guideline).await,
                Err(e) => Err(e),
            };
            match problem {
                Ok(None) => {}
                Ok(Some(why)) => {
                    let _ = self.inner.store.roll_back_change(&id, None).await;
                    return Err(EngineError::Conflict(format!(
                        "it cannot be added to {} any more: {why}, so nothing was written",
                        plan.guideline
                    )));
                }
                Err(e) => {
                    let _ = self.inner.store.roll_back_change(&id, None).await;
                    return Err(e);
                }
            }
        }
        let edits = plan.edits.clone();
        let (written, made_dir, write_failure) = self.blocking(move |e| e.write_edits(&edits)).await?;
        let mut failure = write_failure;
        if failure.is_none() {
            let after = self.reload();
            failure = load_problem(&before_reg, &after, plan);
        }
        if let Some(e) = failure {
            let stuck = self.blocking(move |_| put_back_all(&written, made_dir.as_deref())).await?;
            self.reload();
            if stuck.is_empty() {
                let _ = self.inner.store.roll_back_change(&id, None).await;
                return Err(e);
            }
            return Err(EngineError::Refused {
                kind: "stuck",
                conflict: false,
                message: format!(
                    "{e}. These files still have the change: put them back by hand, or restart Hangar to retry: {}",
                    stuck.join("; ")
                ),
            });
        }
        let audits = audit_rows("change.shared", &rec, &plan.guideline, plan.extending, via, false, origin);
        let store = &self.inner.store;
        let moved = self.settle_with_audits(audits, |a| store.move_change_audits(&id, "applying", "applied", a)).await?;
        if !moved {
            return Err(EngineError::Conflict("this change was settled by another process while it was written".into()));
        }
        self.inner.bus.publish("registry", None);
        self.inner.bus.publish("change", None);
        Ok(shared_view(&rec, &plan.guideline, plan.extending, &self.registry()))
    }

    /// Write the files of a plan, one by one, each only over the text it was planned from. Returns what was written (to be
    /// put back), the folder it made, and why it stopped, if it did.
    #[allow(clippy::type_complexity)]
    fn write_edits(&self, edits: &[PlanEdit]) -> (Vec<(PathBuf, Option<String>, String)>, Option<PathBuf>, Option<EngineError>) {
        let mut written = Vec::new();
        let mut made_dir: Option<PathBuf> = None;
        for e in edits {
            let r = (|| -> Result<()> {
                let path = self.home_path(&e.rel)?;
                match &e.before {
                    Some(b) => write_atomic(&path, &e.after, b).map_err(|x| file_error(&e.rel, x)),
                    None => {
                        if let Some(parent) = path.parent().filter(|p| !p.exists()) {
                            std::fs::create_dir_all(parent).map_err(|x| file_error(&e.rel, x))?;
                            made_dir = Some(parent.to_path_buf());
                        }
                        write_new_atomic(&path, &e.after).map_err(|x| file_error(&e.rel, x))
                    }
                }
            })();
            match r {
                Ok(()) => written.push((self.layout().root().join(&e.rel), e.before.clone(), e.after.clone())),
                Err(x) => return (written, made_dir, Some(x)),
            }
        }
        (written, made_dir, None)
    }

    /// [`Engine::settle_with_audit`] for several rows at once: the state moves with all of them; if that write fails, the
    /// state moves alone and the rows are tried again later.
    pub(crate) async fn settle_with_audits<F, Fut>(&self, audits: Vec<AuditEntry>, write: F) -> Result<bool>
    where
        F: Fn(Vec<AuditEntry>) -> Fut,
        Fut: std::future::Future<Output = hangar_store::Result<bool>>,
    {
        match write(audits.clone()).await {
            Ok(did) => Ok(did),
            Err(e) => {
                tracing::warn!("a shared change was settled without its audit rows, which are tried again: {e}");
                let did = write(vec![]).await?;
                if did {
                    let engine = self.clone();
                    tokio::spawn(async move {
                        for wait in [5u64, 30, 120, 600] {
                            engine.inner.clock.sleep(std::time::Duration::from_secs(wait)).await;
                            let mut left = Vec::new();
                            for a in audits.iter().cloned() {
                                if engine.inner.store.audit(a.clone()).await.is_err() {
                                    left.push(a);
                                }
                            }
                            if left.is_empty() {
                                return;
                            }
                        }
                    });
                }
                Ok(did)
            }
        }
    }

    /// Undo a share: every file goes back to its exact bytes, and only while each is as the share left it. A file that is
    /// neither as the share left it nor as it was before refuses the whole undo before a byte is written; a stop partway is
    /// finished by running it again.
    pub async fn share_undo(&self, change_id: &str) -> Result<ShareCard> {
        let _one_at_a_time = self.inner.edits.lock().await;
        let rec = self.share_row(change_id).await?;
        if rec.state != "applied" {
            return Err(EngineError::Conflict(if rec.state == "reverted" {
                "this share is already undone".into()
            } else {
                format!("this share is {}, not applied", rec.state)
            }));
        }
        // What the share made must not have been linked since by an automation outside it.
        if let Some(m) = outside_links(&self.registry(), &rec) {
            return Err(EngineError::Conflict(format!("{m}, so nothing was undone")));
        }
        let r2 = rec.clone();
        self.blocking(move |e| e.undo_files(&r2)).await??;
        self.reload();
        let reg = self.registry();
        let guideline = guideline_of(&rec).unwrap_or_default();
        let extended = rec.files.iter().any(|f| f.before.is_some() && f.file == format!("guidelines/{guideline}.md"));
        let audits = audit_rows("change.unshared", &rec, &guideline, extended, &rec.checked, true, None);
        let (store, at) = (&self.inner.store, self.now());
        if self.settle_with_audits(audits, |a| store.revert_change_audits(change_id, at, a)).await? {
            self.inner.bus.publish("registry", None);
            self.inner.bus.publish("change", None);
        }
        let done = self.share_row(change_id).await?;
        Ok(self.card_of(&done, &reg).await)
    }

    /// Put every file of a share back to its bytes: each only while it is as the share left it. A file already as it was
    /// before is left (so a half-done Undo is finished); anything else refuses the whole undo before a byte is written.
    fn undo_files(&self, rec: &ChangeRecord) -> Result<()> {
        let mut todo: Vec<&ChangeFile> = Vec::new();
        for f in rec.files.iter().filter(|f| !f.file.ends_with('/')) {
            let path = self.home_path(&f.file)?;
            let current = match std::fs::read_to_string(&path) {
                Ok(t) => Some(t),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(file_error(&f.file, e)),
            };
            if current.as_deref() == Some(f.after.as_str()) {
                todo.push(f);
            } else if current != f.before {
                return Err(EngineError::Conflict(format!("{} changed since this share, so nothing was undone", f.file)));
            }
        }
        for f in todo.iter().rev() {
            let path = self.home_path(&f.file)?;
            let r = match &f.before {
                Some(b) => write_atomic(&path, b, &f.after),
                None => std::fs::remove_file(&path),
            };
            r.map_err(|e| file_error(&f.file, e))?;
        }
        for d in rec.files.iter().filter(|f| f.file.ends_with('/')) {
            let _ = std::fs::remove_dir(self.layout().root().join(d.file.trim_end_matches('/')));
        }
        Ok(())
    }

    async fn share_row(&self, change_id: &str) -> Result<ChangeRecord> {
        let rec = self.inner.store.change(change_id).await?.ok_or_else(|| EngineError::NotFound(format!("change {change_id}")))?;
        if rec.automation_id != HOME {
            return Err(EngineError::Invalid("this is not a shared guideline change".into()));
        }
        Ok(rec)
    }

    /// At startup: a share a stop caught between its first write and its end. Every file at its new text: it took effect.
    /// Every file at its old text: it never did. A mix: what is at its new text is put back; a file that is neither is
    /// kept and named. Returns whether the row was settled.
    pub(crate) async fn settle_share_row(&self, rec: &ChangeRecord) -> bool {
        let mut state: Vec<(&ChangeFile, PathBuf, Option<String>)> = Vec::new();
        for f in rec.files.iter().filter(|f| !f.file.ends_with('/')) {
            let Ok(path) = self.home_path(&f.file) else {
                state.push((f, self.layout().root().join(&f.file), None));
                continue;
            };
            match std::fs::read_to_string(&path) {
                Ok(t) => state.push((f, path, Some(t))),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => state.push((f, path, None)),
                Err(e) => {
                    tracing::warn!("a shared change from before a stop was left alone: {} cannot be read ({e})", f.file);
                    return false;
                }
            }
        }
        let guideline = guideline_of(rec).unwrap_or_default();
        let extended = rec.files.iter().any(|f| f.before.is_some() && f.file == format!("guidelines/{guideline}.md"));
        if state.iter().all(|(f, _, now)| now.as_deref() == Some(f.after.as_str())) {
            let audits = audit_rows("change.shared", rec, &guideline, extended, &rec.checked, false, None)
                .into_iter()
                .map(|mut a| {
                    a.detail["after_stop"] = json!(true);
                    a
                })
                .collect();
            let store = &self.inner.store;
            let did = self.settle_with_audits(audits, |a| store.move_change_audits(&rec.id, "applying", "applied", a)).await;
            return did.unwrap_or(false);
        }
        let (mut kept, mut stuck) = (Vec::new(), Vec::new());
        for (f, p, now) in &state {
            if now.as_deref() == Some(f.after.as_str()) {
                let r = match &f.before {
                    Some(b) => write_atomic(p, b, &f.after),
                    None => std::fs::remove_file(p),
                };
                if let Err(e) = r {
                    stuck.push(format!("{}: {e}", f.file));
                }
            } else if now.as_deref() != f.before.as_deref() {
                kept.push(f.file.clone());
            }
        }
        if !stuck.is_empty() {
            tracing::warn!("a shared change from before a stop could not be put back, the next start tries again: {}", stuck.join("; "));
            return false;
        }
        for d in rec.files.iter().filter(|f| f.file.ends_with('/')) {
            let _ = std::fs::remove_dir(self.layout().root().join(d.file.trim_end_matches('/')));
        }
        let audits = if kept.is_empty() {
            vec![]
        } else {
            vec![AuditEntry::new("hangar", "change.rolled_back", format!("change:{}", rec.id), json!({ "change": rec.id, "kept": kept }))]
        };
        let store = &self.inner.store;
        self.settle_with_audits(audits, |a| store.roll_back_change_audits(&rec.id, a)).await.unwrap_or(false)
    }
}

/// Put every file written back, newest first, guarded by the text it was given. What could not be put back is named.
fn put_back_all(written: &[(PathBuf, Option<String>, String)], made_dir: Option<&Path>) -> Vec<String> {
    let mut stuck = Vec::new();
    for (path, before, after) in written.iter().rev() {
        let r = match before {
            Some(b) => write_atomic(path, b, after),
            None => std::fs::remove_file(path),
        };
        if let Err(e) = r {
            stuck.push(format!("{}: {e}", path.display()));
        }
    }
    if let Some(d) = made_dir {
        let _ = std::fs::remove_dir(d);
    }
    stuck
}

/// Why the home, as loaded after a write, is worse than it was: a problem under an affected automation, the shared guideline
/// missing, or an automation that does not use it.
fn load_problem(before: &Registry, after: &Registry, plan: &Plan) -> Option<EngineError> {
    let problems = |r: &Registry, id: &str| -> BTreeSet<String> {
        let prefix = format!("{}/{id}/", hangar_core::layout::AUTOMATIONS_DIR);
        r.problems.iter().filter(|p| p.file.starts_with(&prefix)).map(|p| format!("{}: {}", p.file, p.message)).collect()
    };
    let bad = |why: String| Some(EngineError::Invalid(format!("With this change the home would not load ({why}), so nothing was written")));
    let g = format!("{}/{}.md", hangar_core::layout::GUIDELINES_DIR, plan.guideline);
    if !after.guidelines.contains_key(&plan.guideline) {
        let why = after
            .problems
            .iter()
            .find(|p| p.file == g)
            .map_or_else(|| format!("{g} does not load"), |p| format!("{}: {}", p.file, p.message));
        return bad(why);
    }
    for c in &plan.affected {
        let old = problems(before, &c.id);
        if let Some(fresh) = problems(after, &c.id).into_iter().find(|p| !old.contains(p)) {
            return bad(fresh);
        }
        match after.automations.get(&c.id) {
            None => return bad(format!("{} no longer loads", c.name)),
            Some(a) if !a.spec.guidelines.iter().any(|x| x == &plan.guideline) => return bad(format!("{} does not link it", c.name)),
            Some(_) => {}
        }
    }
    None
}

/// An automation outside a share that links the guideline the share made: undoing the share would leave it with a link to
/// nothing.
fn outside_links(reg: &Registry, rec: &ChangeRecord) -> Option<String> {
    let inside = automations_of(rec);
    rec.files.iter().filter(|f| f.before.is_none()).find_map(|f| {
        let g = f.file.strip_prefix("guidelines/").and_then(|n| n.strip_suffix(".md"))?;
        reg.automations
            .values()
            .find(|a| !inside.contains(&a.id) && a.spec.guidelines.iter().any(|x| x == g))
            .map(|a| format!("{} links {g}, which this share made", a.spec.name))
    })
}

/// The automations a record touched, from its files' paths.
fn automations_of(rec: &ChangeRecord) -> Vec<String> {
    let mut out: Vec<String> =
        rec.files.iter().filter_map(|f| f.file.strip_prefix("automations/").and_then(|r| r.split('/').next()).map(String::from)).collect();
    out.sort();
    out.dedup();
    out
}

fn guideline_of(rec: &ChangeRecord) -> Option<String> {
    rec.files.iter().find_map(|f| f.file.strip_prefix("guidelines/").and_then(|n| n.strip_suffix(".md")).map(String::from)).or_else(|| {
        // A link only (the guideline already said it): the id is in the link.
        rec.files.iter().find_map(|f| {
            let (b, a) = (f.before.as_deref().unwrap_or_default(), f.after.as_str());
            f.file.ends_with("automation.yaml").then(|| link_added(b, a)).flatten()
        })
    })
}

/// The id a link edit added to a file's `guidelines:`, if it added one.
fn link_added(before: &str, after: &str) -> Option<String> {
    let ids = |t: &str| -> Vec<String> { hangar_core::yaml::from_str::<AutomationSpec>(t).map(|s| s.guidelines).unwrap_or_default() };
    let old = ids(before);
    ids(after).into_iter().find(|i| !old.contains(i))
}

/// One audit row per automation the change touched, in the History of each.
fn audit_rows(
    action: &str,
    rec: &ChangeRecord,
    guideline: &str,
    extended: bool,
    via: &str,
    undo: bool,
    origin: Option<&str>,
) -> Vec<AuditEntry> {
    let autos = automations_of(rec);
    autos
        .iter()
        .map(|a| {
            AuditEntry::new(
                "me",
                action,
                format!("automation:{a}"),
                json!({ "change": rec.id, "automation": a, "guideline": guideline, "extended": extended, "via": via, "origin": origin == Some(a.as_str()),
                    "automations": autos.len(), "files": rec.files.iter().filter(|f| !f.file.ends_with('/')).count(), "undo": undo,
                    "suggestion": via.strip_prefix("suggestion:") }),
            )
        })
        .collect()
}

fn shared_view(rec: &ChangeRecord, guideline: &str, extended: bool, reg: &Registry) -> SharedView {
    SharedView {
        change_id: rec.id.clone(),
        guideline: guideline.to_string(),
        extended,
        files: rec.files.iter().filter(|f| !f.file.ends_with('/')).map(|f| f.file.clone()).collect(),
        automations: automations_of(rec)
            .into_iter()
            .map(|id| Named { name: reg.automations.get(&id).map_or_else(|| id.clone(), |a| a.spec.name.clone()), id })
            .collect(),
        removed: rec.files.iter().filter(|f| f.file.contains("/guidelines/")).count(),
    }
}

impl<S: crate::Scope> Engine<S> {
    /// How each file of a share stands now, read off the async threads: `Some(true)` as the share left it, `Some(false)` as
    /// it was before, `None` neither (edited since, or unreadable).
    fn file_states(&self, rec: &ChangeRecord) -> Vec<(String, Option<bool>)> {
        rec.files
            .iter()
            .filter(|f| !f.file.ends_with('/'))
            .map(|f| {
                let current = self.home_path(&f.file).ok().map(|p| match std::fs::read_to_string(p) {
                    Ok(t) => Some(t),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                    Err(_) => Some("\u{0}unreadable".to_string()),
                });
                let state = match current {
                    Some(c) if c.as_deref() == Some(f.after.as_str()) => Some(true),
                    Some(c) if c == f.before => Some(false),
                    _ => None,
                };
                (f.file.clone(), state)
            })
            .collect()
    }

    /// Whether Undo would write, and what stops it when it would not: a file edited since, or an automation outside the
    /// share that links the guideline the share made. A half-done Undo (some files back, some not) can be finished.
    async fn undo_state(&self, rec: &ChangeRecord, reg: &Registry) -> (bool, Option<String>) {
        if rec.state != "applied" {
            return (false, None);
        }
        let r = rec.clone();
        let states = self.blocking(move |e| e.file_states(&r)).await.unwrap_or_default();
        if let Some((file, _)) = states.iter().find(|(_, s)| s.is_none()) {
            return (false, Some(format!("{file} was edited since this share")));
        }
        if let Some(m) = outside_links(reg, rec) {
            return (false, Some(m));
        }
        (states.iter().any(|(_, s)| *s == Some(true)), None)
    }

    async fn card_of(&self, rec: &ChangeRecord, reg: &Registry) -> ShareCard {
        let guideline = guideline_of(rec).unwrap_or_default();
        let extended = rec.files.iter().any(|f| f.before.is_some() && f.file == format!("guidelines/{guideline}.md"));
        let (can_undo, blocker) = self.undo_state(rec, reg).await;
        let v = shared_view(rec, &guideline, extended, reg);
        ShareCard {
            change_id: rec.id.clone(),
            state: rec.state.clone(),
            applied_at: rec.applied_at,
            reverted_at: rec.reverted_at,
            rule: rec.sentence.clone(),
            guideline,
            extended,
            via: if rec.checked.starts_with("suggestion:") { "suggestion" } else { "change" },
            automations: v.automations,
            removed: v.removed,
            files: v.files,
            diff: rec
                .files
                .iter()
                .filter(|f| !f.file.ends_with('/'))
                .flat_map(|f| change_core::file_diff(&f.file, f.before.as_deref(), &f.after))
                .collect(),
            can_undo,
            blocker,
        }
    }

    /// The automation's latest share, for its card: one it was part of, whichever door it came through.
    pub async fn last_share(&self, automation_id: &str) -> Result<Option<ShareCard>> {
        let prefix = format!("{}/{automation_id}/", hangar_core::layout::AUTOMATIONS_DIR);
        let rows = self.inner.store.changes_touching(HOME, &prefix, 20).await?;
        let reg = self.registry();
        match rows.iter().find(|r| automations_of(r).iter().any(|a| a == automation_id)) {
            Some(r) => Ok(Some(self.card_of(r, &reg).await)),
            None => Ok(None),
        }
    }
}

// ---- the merge suggestion --------------------------------------------------------------------------------------------------

/// A rule that two or more automations say, as the scan found it.
struct Found {
    rule: String,
    norm: String,
}

/// What a merge suggestion's `to` says: whether it adds to a guideline that existed (`Some(true)`) or makes a new one
/// (`Some(false)`), and its id. A value without either word is from before the choice was kept.
fn split_to(to: &str) -> (Option<bool>, &str) {
    if let Some(id) = to.strip_prefix("extend:") {
        (Some(true), id)
    } else if let Some(id) = to.strip_prefix("new:") {
        (Some(false), id)
    } else {
        (None, to)
    }
}

impl<S: crate::Scope> Engine<S> {
    /// The guideline a repeat is merged into: a close one that may be extended (nobody who uses it is held or what the rule
    /// is about), else none (a new one).
    async fn merge_target(&self, scan: &Scan, reg: &Registry, rule: &str) -> Result<Option<String>> {
        match core::closest(rule, &scan.shared) {
            Some(c) if c.kind == CloseKind::Same => Ok(Some(c.id)),
            Some(c) => Ok(self.users_problem(scan, reg, rule, &c.id).await?.is_none().then_some(c.id)),
            None => Ok(None),
        }
    }

    /// The repeats that are worth an offer: general for every automation that says them, and with at least two automations
    /// that could be ticked. `past`: the suggestions already made, so a repeat that is held back is left out before anything
    /// is worked out for it.
    async fn merge_candidates(&self, scan: &Scan, past: Option<&[Suggestion]>) -> Result<Vec<(Found, Vec<Candidate>)>> {
        let reg = self.registry();
        let no_words = BTreeSet::new();
        let mut out = Vec::new();
        for r in core::repeats(&scan.texts) {
            if past.is_some_and(|p| self.held_back(p, &r.norm)) {
                continue;
            }
            let autos: BTreeSet<&str> = r.at.iter().map(|(a, ..)| a.as_str()).collect();
            // General for every automation that says it: a rule one job's words appear in is that job's.
            let general = autos.iter().all(|id| core::general(&r.rule, scan.about.get(*id).unwrap_or(&no_words)).is_ok());
            let Ok(rule) = core::general(&r.rule, &BTreeSet::new()) else { continue };
            if !general {
                continue;
            }
            let target = self.merge_target(scan, &reg, &rule).await?;
            let cands: Vec<Candidate> = self
                .candidates(scan, &reg, &rule, None, target.as_deref(), Some(&r.norm))
                .await?
                .into_iter()
                .filter(|c| autos.contains(c.id.as_str()))
                .collect();
            if cands.iter().filter(|c| c.ticked).count() >= 2 {
                out.push((Found { rule, norm: r.norm.clone() }, cands));
            }
        }
        Ok(out)
    }

    /// The input a merge suggestion's plan is built from: the rule as the file says it now, its target, the ticks. What the
    /// offer chose (add to a guideline that existed, or make a new one) must still hold, or it is stale.
    async fn merge_input(&self, s: &Suggestion, ticked: Option<&[String]>) -> Result<(Input, Vec<Candidate>)> {
        let scan = self.scan().await?;
        let found = self.merge_candidates(&scan, None).await?;
        let (f, cands) = found.into_iter().find(|(f, _)| f.norm == s.from).ok_or_else(|| {
            EngineError::Conflict("the rule is no longer said the same way in two automations, so nothing was changed".into())
        })?;
        let reg = self.registry();
        let (kind, id) = split_to(&s.to);
        let exists = reg.guidelines.contains_key(id);
        let stale = |why: String| EngineError::Refused {
            kind: "stale",
            conflict: true,
            message: format!("{why}, so nothing was changed. Preview again"),
        };
        match kind {
            Some(true) if !exists => return Err(stale(format!("the shared guideline {id} it would add to is gone"))),
            Some(false) if exists => return Err(stale(format!("a guideline {id} exists now, where a new one was offered"))),
            _ => {}
        }
        let extend = exists.then(|| id.to_string());
        let ticked: Vec<String> = match ticked {
            Some(t) => t.to_vec(),
            None => cands.iter().filter(|c| c.ticked).map(|c| c.id.clone()).collect(),
        };
        Ok((
            Input {
                rule: f.rule,
                norm: Some(f.norm),
                origin: None,
                ticked,
                extend: extend.clone(),
                new_id: extend.is_none().then(|| id.to_string()),
            },
            cands,
        ))
    }

    /// The exact merge, for the ticks given (the defaults when none).
    pub async fn merge_preview(&self, id: &str, ticked: Option<&[String]>) -> Result<SharePreview> {
        let s = self.inner.store.get_suggestion(id).await?;
        if !is_home(&s) || s.status != SuggestionStatus::Pending {
            return Err(EngineError::Conflict(format!("this suggestion is {}", s.status)));
        }
        let (input, _) = self.merge_input(&s, ticked).await?;
        Ok(Self::preview_of(&self.plan(&input).await?))
    }

    /// Why a pending merge no longer holds, if it does not.
    pub(crate) async fn share_no_longer(&self, s: &Suggestion) -> Option<String> {
        if self.skipped(HOME, core::FACET) {
            return Some("analyse: skip names it".into());
        }
        match self.merge_input(s, None).await {
            Err(EngineError::Conflict(m) | EngineError::Refused { message: m, .. }) => Some(m),
            Err(e) => Some(format!("it could not be checked again ({e})")),
            Ok((input, _)) => match self.plan(&input).await {
                Ok(_) => None,
                Err(EngineError::Conflict(m) | EngineError::Invalid(m)) => Some(m),
                Err(e) => Some(format!("it could not be checked again ({e})")),
            },
        }
    }

    /// Whether a rule with these words was offered before and is not to be offered again now: one waiting or being applied,
    /// turned down, undone, applied (what is left is what the owner chose not to tick), or stale a short while ago. The
    /// words are compared, not the line, so a rule spelt another way is the same rule.
    fn held_back(&self, past: &[Suggestion], norm: &str) -> bool {
        let now = self.now();
        let key = core::key(norm);
        past.iter().filter(|s| s.facet == core::FACET && core::key(&s.from) == key).any(|s| match s.status {
            SuggestionStatus::Pending
            | SuggestionStatus::Applying
            | SuggestionStatus::Dismissed
            | SuggestionStatus::Undone
            | SuggestionStatus::Applied => true,
            SuggestionStatus::Stale => s.decided_at.is_none_or(|d| now - d < chrono::Duration::days(STALE_HOLD_DAYS)),
        })
    }

    /// The card's facts.
    pub(crate) async fn share_facts(&self, s: &Suggestion) -> Option<Facts> {
        let (_, guideline) = split_to(&s.to);
        let share = if s.status == SuggestionStatus::Applied || s.status == SuggestionStatus::Undone {
            let rows = self.inner.store.changes_checked(HOME, &tag_key(&s.id)).await.ok()?;
            match rows.first() {
                Some(r) => Some(self.card_of(r, &self.registry()).await),
                None => None,
            }
        } else {
            None
        };
        if s.status == SuggestionStatus::Pending {
            let (input, cands) = self.merge_input(s, None).await.ok()?;
            let scan = self.scan().await.ok()?;
            let reg = self.registry();
            let copies = cands
                .iter()
                .filter_map(|c| {
                    reg.automations.get(&c.id).and_then(|a| {
                        Self::copies_in(&scan, &a.id, &s.from).first().map(|(f, _)| (c.id.clone(), c.name.clone(), f.clone()))
                    })
                })
                .collect();
            return Some(Facts {
                rule: input.rule,
                guideline: guideline.to_string(),
                extending: input.extend.is_some(),
                automations: cands,
                copies,
                share,
            });
        }
        Some(Facts { rule: s.from.clone(), guideline: guideline.to_string(), extending: false, automations: vec![], copies: vec![], share })
    }
}

impl Engine {
    /// Apply a merge through the generic flow (the default ticks); the owner's own ticks come through [`Engine::merge_apply`].
    pub(crate) async fn apply_share_suggestion(
        &self,
        s: Suggestion,
        hash: Option<&str>,
        dry_run: bool,
    ) -> Result<crate::tune::TunePreview> {
        if dry_run {
            let (input, _) = self.merge_input(&s, None).await?;
            let preview = Self::preview_of(&self.plan(&input).await?);
            return Ok(tune_preview(&preview, s));
        }
        let (s, preview) = self.merge_apply_plan(s, hash, None, &BTreeMap::new()).await?;
        Ok(tune_preview(&preview, s))
    }

    /// Apply a merge with the owner's own ticks, against the hash of the preview they saw.
    pub async fn merge_apply(&self, id: &str, ticked: &[String], hash: &str) -> Result<SharedView> {
        self.merge_apply_seen(id, ticked, hash, &BTreeMap::new()).await
    }

    /// [`Engine::merge_apply`], with the short hashes the preview showed, so a refusal can name the files that changed.
    pub async fn merge_apply_seen(&self, id: &str, ticked: &[String], hash: &str, seen: &BTreeMap<String, String>) -> Result<SharedView> {
        let s = self.inner.store.get_suggestion(id).await?;
        if !is_home(&s) || s.status != SuggestionStatus::Pending {
            return Err(EngineError::Conflict(format!("this suggestion is {}", s.status)));
        }
        let (s, preview) = self.merge_apply_plan(s, Some(hash), Some(ticked.to_vec()), seen).await?;
        let rows = self.inner.store.changes_checked(HOME, &tag_key(&s.id)).await?;
        let rec = rows.first().ok_or_else(|| EngineError::NotFound("the change".into()))?;
        Ok(shared_view(rec, &preview.guideline, preview.extending, &self.registry()))
    }

    async fn merge_apply_plan(
        &self,
        s: Suggestion,
        hash: Option<&str>,
        ticked: Option<Vec<String>>,
        seen: &BTreeMap<String, String>,
    ) -> Result<(Suggestion, SharePreview)> {
        let _one_at_a_time = self.inner.edits.lock().await;
        // Built inside the lock: what was previewed is what is written, or the hash differs and nothing is.
        let (input, _) = self.merge_input(&s, ticked.as_deref()).await?;
        let plan = self.plan(&input).await?;
        if hash != Some(plan.hash.as_str()) {
            return Err(EngineError::Refused { kind: "stale", conflict: true, message: stale_message(&plan, seen) });
        }
        if !self.inner.store.transition_suggestion(&s.id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await? {
            return Err(EngineError::Conflict("this suggestion was just decided".into()));
        }
        if let Err(e) = self.write_plan(&plan, &tag_key(&s.id), None).await {
            self.inner
                .store
                .transition_suggestion(&s.id, SuggestionStatus::Applying, SuggestionStatus::Pending, Some(e.to_string()))
                .await?;
            self.inner.bus.publish("suggestion", Some(&s.id));
            return Err(e);
        }
        // The files are written and the change is journalled: a failure here is not a failed merge. The row is
        // settled from the journal at the next start.
        if let Err(e) = self.inner.store.transition_suggestion(&s.id, SuggestionStatus::Applying, SuggestionStatus::Applied, None).await {
            tracing::warn!("merge {} was written, but its suggestion could not be marked applied: {e}", s.id);
        }
        self.friction_suggestion(Kind::SuggestionAccepted, &s.facet);
        self.inner.bus.publish("suggestion", Some(&s.id));
        Ok((self.inner.store.get_suggestion(&s.id).await?, Self::preview_of(&plan)))
    }

    /// Undo an applied merge: every file back to its bytes.
    pub(crate) async fn undo_share_suggestion(&self, s: Suggestion) -> Result<Suggestion> {
        let rows = self.inner.store.changes_checked(HOME, &tag_key(&s.id)).await?;
        let rec = rows
            .iter()
            .find(|r| r.state == "applied")
            .ok_or_else(|| EngineError::Conflict("there is nothing to undo: the share is not applied".into()))?;
        self.share_undo(&rec.id).await?;
        if !self
            .inner
            .store
            .transition_suggestion(&s.id, SuggestionStatus::Applied, SuggestionStatus::Undone, Some("Undone by you.".into()))
            .await?
        {
            return Err(EngineError::Conflict("this change was just undone".into()));
        }
        self.friction_suggestion(Kind::SuggestionReverted, &s.facet);
        self.inner.bus.publish("suggestion", Some(&s.id));
        self.inner.store.get_suggestion(&s.id).await.map_err(Into::into)
    }
}

/// What the generic Change flow shows of a preview: the changed lines of every file.
fn tune_preview(p: &SharePreview, s: Suggestion) -> crate::tune::TunePreview {
    let diff = p
        .files
        .iter()
        .flat_map(|f| f.diff.iter())
        .map(|[op, t]| match op.as_str() {
            "@" => format!("@ {t}"),
            "" => format!("  {t}"),
            _ => format!("{op} {t}"),
        })
        .collect::<Vec<_>>()
        .join("\n");
    crate::tune::TunePreview {
        file: format!("{}/{}.md", hangar_core::layout::GUIDELINES_DIR, p.guideline),
        diff,
        hash: p.hash.clone(),
        suggestion: s,
        widening: p.automations.iter().filter(|c| c.ticked).map(|c| format!("{} will use this guideline", c.name)).collect(),
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Look at every automation's local guidelines, and suggest sharing the rules two or more of them repeat.
    pub async fn check_merges(&self) -> usize {
        if self.skipped(HOME, core::FACET) {
            return 0;
        }
        let Ok(past) = self.inner.store.suggestions(Some(HOME), &[]).await else { return 0 };
        let scan = match self.scan().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("could not read the guidelines to judge repeats: {e}");
                return 0;
            }
        };
        // What was offered before is left out first, so nothing is worked out for a repeat that is not to be offered.
        let found = match self.merge_candidates(&scan, Some(&past)).await {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!("could not judge repeated guidelines: {e}");
                return 0;
            }
        };
        let mut made = 0;
        for (f, cands) in found {
            let reg = self.registry();
            let Ok(target) = self.merge_target(&scan, &reg, &f.rule).await else { continue };
            let to = match target {
                Some(id) => format!("extend:{id}"),
                None => format!("new:{}", Self::new_id(&scan, &reg, &f.rule)),
            };
            let ids: Vec<String> = cands.iter().map(|c| c.id.clone()).collect();
            let s = Suggestion {
                id: hangar_core::model::new_id(),
                automation_id: HOME.into(),
                facet: core::FACET.into(),
                from: f.norm.clone(),
                to,
                runs: u32::try_from(ids.len()).unwrap_or(u32::MAX),
                evidence: ids,
                days: 0,
                cost_usd: None,
                status: SuggestionStatus::Pending,
                reason: None,
                created_at: self.now(),
                decided_at: None,
            };
            match self.inner.store.add_suggestion(s.clone()).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    tracing::warn!("could not keep a suggestion to share a rule: {e}");
                    continue;
                }
            }
            self.audit(
                "hangar",
                "suggestion.made",
                format!("suggestion:{}", s.id),
                json!({ "automation": HOME, "facet": s.facet, "to": s.to, "runs": s.runs }),
            )
            .await;
            self.friction_suggestion(Kind::SuggestionOffered, &s.facet);
            self.alert(
                Alert::new(AlertKind::Learning, Rules::learning_suggestion(&s.id)).at(format!("inbox/{}", s.id)),
                "Share one rule across your automations?",
                &format!(
                    "{} of your automations say the same thing in their own guidelines. Hangar suggests writing it once: {}",
                    s.runs, f.rule
                ),
            );
            self.inner.bus.publish("suggestion", Some(&s.id));
            made += 1;
        }
        made
    }

    /// At startup: a merge a stop caught while it was applied or undone is settled from the change it journalled.
    pub(crate) async fn settle_share_suggestions(&self, cutoff: chrono::DateTime<Utc>) -> usize {
        let mut n = 0;
        let all =
            self.inner.store.suggestions(Some(HOME), &[SuggestionStatus::Applying, SuggestionStatus::Applied]).await.unwrap_or_default();
        for s in all.into_iter().filter(|s| s.decided_at.is_none_or(|d| d <= cutoff)) {
            let rows = self.inner.store.changes_checked(HOME, &tag_key(&s.id)).await.unwrap_or_default();
            let state = rows.first().map(|r| r.state.as_str());
            let to = match (s.status, state) {
                (SuggestionStatus::Applying, Some("applied")) => Some(SuggestionStatus::Applied),
                (SuggestionStatus::Applying, _) => Some(SuggestionStatus::Pending),
                (SuggestionStatus::Applied, Some("reverted")) => Some(SuggestionStatus::Undone),
                _ => None,
            };
            if let Some(to) = to
                && self.inner.store.transition_suggestion(&s.id, s.status, to, None).await.unwrap_or(false)
            {
                self.inner.bus.publish("suggestion", Some(&s.id));
                n += 1;
            }
        }
        n
    }

    /// A merge suggestion as the Inbox and the automation's Learning card show it.
    pub(crate) async fn share_card(&self, s: Suggestion) -> crate::tune::SuggestionView {
        let share = self.share_facts(&s).await;
        let rule = share.as_ref().map_or_else(|| s.from.clone(), |f| f.rule.clone());
        crate::tune::SuggestionView {
            name: "Share one rule".into(),
            file: format!("{}/{}.md", hangar_core::layout::GUIDELINES_DIR, split_to(&s.to).1),
            from_words: rule,
            to_words: format!("the shared guideline {}", split_to(&s.to).1),
            per_day: [0.0, 0.0],
            measure: None,
            model_measure: None,
            contract: None,
            grant_measure: None,
            autopilot: None,
            send_after: None,
            routine: None,
            rhythm: None,
            share,
            question: None,
            seen: String::new(),
            suggestion: s,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &std::path::Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn plan_for(guideline: &str, affected: &[&str]) -> Plan {
        let cand = |id: &str| Candidate {
            id: id.into(),
            name: id.to_uppercase(),
            state: "ok",
            why: None,
            tickable: true,
            ticked: true,
            origin: false,
            uses: 0,
        };
        Plan {
            rule: "Keep it short.".into(),
            guideline: guideline.into(),
            extending: false,
            same: false,
            edits: vec![],
            hash: String::new(),
            affected: affected.iter().map(|a| cand(a)).collect(),
            users: vec![],
            candidates: vec![],
        }
    }

    /// What the home is after a write is judged against what it was: a guideline that does not load, an automation that is gone,
    /// one that does not link it, or one with a problem it did not have, is a reason to put every file back.
    #[test]
    fn a_home_that_is_worse_after_a_write_is_named_before_it_is_kept() {
        let dir = tempfile::tempdir().expect("dir");
        let r = dir.path();
        put(r, "automations/a/automation.yaml", "name: A\nsteps: []\n");
        put(r, "automations/b/automation.yaml", "name: B\nsteps: []\n");
        let before = Registry::load(r);
        let plan = plan_for("keep-short", &["a", "b"]);
        // The guideline does not load (and says why), then it loads but a is gone, b does not link it, then all is well.
        put(r, "guidelines/keep-short.md", "---\nname: [broken\n---\n");
        let after = Registry::load(r);
        let EngineError::Invalid(m) = load_problem(&before, &after, &plan).expect("worse") else { panic!("invalid") };
        assert!(m.contains("keep-short.md"), "{m}");
        let gone = Registry::load(dir.path().join("elsewhere"));
        assert!(load_problem(&before, &gone, &plan).is_some_and(|e| e.to_string().contains("does not load")));
        put(r, "guidelines/keep-short.md", "---\nname: Keep short\ndescription: d\n---\n\n- Keep it short.\n");
        std::fs::remove_file(r.join("automations/a/automation.yaml")).expect("removes");
        let after = Registry::load(r);
        assert!(load_problem(&before, &after, &plan).expect("gone").to_string().contains("A no longer loads"));
        put(r, "automations/a/automation.yaml", "name: A\nguidelines: [keep-short]\nsteps: []\n");
        let after = Registry::load(r);
        assert!(load_problem(&before, &after, &plan).expect("no link").to_string().contains("B does not link it"));
        put(r, "automations/b/automation.yaml", "name: B\nguidelines: [keep-short]\nsteps: []\n");
        assert!(load_problem(&before, &Registry::load(r), &plan).is_none());
        // A problem under an affected automation that it did not have before.
        put(r, "automations/b/automation.yaml", "name: B\nguidelines: [keep-short]\nsteps: []\nsurprise: [1\n");
        assert!(load_problem(&before, &Registry::load(r), &plan).is_some());
    }

    #[test]
    fn what_a_change_did_is_read_back_from_its_files() {
        let rec = |files: Vec<ChangeFile>| ChangeRecord {
            id: "c".into(),
            automation_id: HOME.into(),
            applied_at: Utc::now(),
            reverted_at: None,
            state: "applied".into(),
            sentence: "s".into(),
            files,
            included: 1,
            total: 1,
            widening_offered: 1,
            widening_ticked: 1,
            checked: "change".into(),
            cost_usd: None,
        };
        let link = ChangeFile {
            file: "automations/a/automation.yaml".into(),
            before: Some("name: A\nsteps: []\n".into()),
            after: "name: A\nguidelines: [tone]\nsteps: []\n".into(),
        };
        // A share that wrote only a link (the guideline already held the rule): the id is in the link.
        let only_link = rec(vec![link.clone()]);
        assert_eq!(guideline_of(&only_link).as_deref(), Some("tone"));
        assert_eq!(link_added("name: A\n", "name: A\nguidelines: [x, y]\n").as_deref(), Some("x"));
        assert_eq!(link_added("name: A\n", "name: A\n"), None);
        let none =
            rec(vec![ChangeFile { file: "automations/a/guidelines/learned.md".into(), before: Some("a".into()), after: String::new() }]);
        assert_eq!(guideline_of(&none), None);
        assert_eq!(automations_of(&only_link), ["a"]);
    }

    /// A state that cannot be written together with its audit rows is written alone, and the rows are tried again.
    #[tokio::test]
    async fn the_state_moves_alone_when_its_audit_rows_cannot_be_written() {
        let clock = crate::Clock::manual();
        let dir = tempfile::tempdir().expect("dir");
        put(dir.path(), "hangar.yaml", "notifications: false\n");
        let e = Engine::builder(dir.path())
            .store(hangar_store::Store::in_memory().expect("store"))
            .executors(crate::executor::Executors::default())
            .notifier(std::sync::Arc::new(crate::notify::RecordingNotifier::default()))
            .clock(clock.clone())
            .build()
            .expect("engine");
        let calls = std::sync::Mutex::new(Vec::<usize>::new());
        let moved = e
            .settle_with_audits(vec![AuditEntry::new("me", "change.shared", "automation:a", json!({}))], |rows| {
                calls.lock().expect("lock").push(rows.len());
                let fail = !rows.is_empty();
                async move { if fail { Err(hangar_store::StoreError::NotFound("audit".into())) } else { Ok(true) } }
            })
            .await
            .expect("settled");
        assert!(moved);
        assert_eq!(*calls.lock().expect("lock"), [1, 0], "with its rows first, then alone");
        // The rows come at the first retry, on the engine's clock: none yet, then written.
        let rows = || async { e.inner.store.list_audit(hangar_store::AuditFilter::default()).await.expect("audit").len() };
        assert_eq!(rows().await, 0);
        for _ in 0..50 {
            clock.advance(std::time::Duration::from_secs(6));
            tokio::task::yield_now().await;
            if rows().await == 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(rows().await, 1, "the audit row was written again later");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_put_back_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("dir");
        let sub = dir.path().join("made");
        std::fs::create_dir_all(&sub).expect("mkdir");
        let file = sub.join("a.md");
        std::fs::write(&file, "new").expect("write");
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o555)).expect("locks");
        let stuck = put_back_all(&[(file.clone(), None, "new".into())], Some(&sub));
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).expect("unlocks");
        assert_eq!(stuck.len(), 1);
        assert!(stuck[0].contains("a.md"), "{stuck:?}");
        // Unlocked it goes, and the folder the write made goes with it.
        assert!(put_back_all(&[(file, None, "new".into())], Some(&sub)).is_empty());
        assert!(!sub.exists());
    }

    fn engine_at(dir: &std::path::Path, clock: crate::Clock) -> Engine {
        put(dir, "hangar.yaml", "notifications: false\n");
        Engine::builder(dir)
            .store(hangar_store::Store::in_memory().expect("store"))
            .executors(crate::executor::Executors::default())
            .notifier(std::sync::Arc::new(crate::notify::RecordingNotifier::default()))
            .clock(clock)
            .build()
            .expect("engine")
    }

    /// An automation held after the preview and before the first file is written gets nothing, and the journal row is rolled back.
    #[tokio::test]
    async fn an_automation_held_just_before_the_write_gets_nothing() {
        let dir = tempfile::tempdir().expect("dir");
        put(dir.path(), "automations/a/automation.yaml", "name: A\nsteps: []\n");
        let e = engine_at(dir.path(), crate::Clock::manual());
        e.inner.store.trip("a", "r-1").await.expect("trips");
        let err = e.write_plan(&plan_for("g", &["a"]), "change", None).await.expect_err("refused");
        assert!(matches!(&err, EngineError::Conflict(m) if m.contains("held") && m.contains("nothing was written")), "{err}");
        assert!(e.inner.store.applying_changes().await.expect("rows").is_empty(), "nothing is left journalled");
        assert!(!dir.path().join("guidelines").exists());
    }

    /// A held user of the guideline a line is added to, held after the preview and before the first file, stops the write too:
    /// it would read the new line.
    #[tokio::test]
    async fn a_user_of_the_extended_guideline_held_just_before_the_write_gets_nothing_written() {
        let dir = tempfile::tempdir().expect("dir");
        put(dir.path(), "guidelines/g.md", "---\nname: G\ndescription: How replies read.\n---\n\n- Be kind.\n");
        put(dir.path(), "automations/a/automation.yaml", "name: A\nsteps: []\n");
        put(dir.path(), "automations/user/automation.yaml", "name: User\nguidelines: [g]\nsteps: []\n");
        let e = engine_at(dir.path(), crate::Clock::manual());
        e.reload();
        e.inner.store.trip("user", "r-1").await.expect("trips");
        let mut plan = plan_for("g", &["a"]);
        plan.extending = true;
        let err = e.write_plan(&plan, "change", None).await.expect_err("refused");
        assert!(
            matches!(&err, EngineError::Conflict(m) if m.contains("User") && m.contains("held") && m.contains("nothing was written")),
            "{err}"
        );
        assert!(e.inner.store.applying_changes().await.expect("rows").is_empty(), "nothing is left journalled");
    }

    /// A stale suggestion holds the rule back for a week, not a day; the words are compared, not the line.
    #[tokio::test]
    async fn a_held_back_rule_is_judged_by_its_words_and_a_stale_one_waits_a_week() {
        let dir = tempfile::tempdir().expect("dir");
        let clock = crate::Clock::manual();
        let e = engine_at(dir.path(), clock.clone());
        let row = |status, decided: Option<chrono::DateTime<Utc>>| Suggestion {
            id: "s".into(),
            automation_id: HOME.into(),
            facet: core::FACET.into(),
            from: core::normalise("Keep replies short, with no emoji."),
            to: "new:x".into(),
            runs: 2,
            evidence: vec![],
            days: 0,
            cost_usd: None,
            status,
            reason: None,
            created_at: e.now(),
            decided_at: decided,
        };
        let respelt = core::normalise("Please keep replies short with no emoji!");
        assert!(e.held_back(&[row(SuggestionStatus::Dismissed, None)], &respelt), "another spelling of the same words is held");
        assert!(!e.held_back(&[row(SuggestionStatus::Dismissed, None)], &core::normalise("Keep replies long, with emoji.")));
        let stale = row(SuggestionStatus::Stale, Some(e.now()));
        clock.advance(std::time::Duration::from_secs(3 * 86_400));
        assert!(e.held_back(std::slice::from_ref(&stale), &respelt), "three days after: still held");
        clock.advance(std::time::Duration::from_secs(5 * 86_400));
        assert!(!e.held_back(&[stale], &respelt), "eight days after: offered again");
    }

    /// What one pass reads is kept while no definition file changes, and read again when one does.
    #[tokio::test]
    async fn a_pass_over_the_home_is_kept_until_a_definition_changes() {
        let dir = tempfile::tempdir().expect("dir");
        put(dir.path(), "automations/a/automation.yaml", "name: A\nsteps: []\n");
        let e = engine_at(dir.path(), crate::Clock::manual());
        let (one, two) = (e.scan().await.expect("scan"), e.scan().await.expect("scan"));
        assert!(Arc::ptr_eq(&one, &two), "the same pass");
        std::thread::sleep(std::time::Duration::from_millis(20));
        put(dir.path(), "automations/a/guidelines/learned.md", "- Keep it short.\n");
        e.reload();
        let three = e.scan().await.expect("scan");
        assert!(!Arc::ptr_eq(&one, &three), "read again");
        assert!(three.texts.iter().any(|(a, f, _)| a == "a" && f.ends_with("learned.md")));
    }

    #[test]
    fn the_rule_a_change_added_is_found_only_when_nothing_else_moved() {
        let old = "---\nname: L\n---\n\n- Keep it short.\n";
        assert_eq!(added_rule(old, &format!("{old}- Sign off with a first name.\n")).as_deref(), Some("Sign off with a first name."));
        // A new file: its front matter and header come with the rule.
        assert_eq!(
            added_rule("", "---\nname: L\ndescription: d\n---\n\nEdit these.\n\n- Sign off with a first name.\n").as_deref(),
            Some("Sign off with a first name.")
        );
        // Two rules, an edited old line, or prose beside the rule is not one added line of wording.
        assert_eq!(added_rule(old, &format!("{old}- A b c.\n- D e f.\n")), None);
        assert_eq!(added_rule(old, "---\nname: L\n---\n\n- Keep it very short.\n- Sign off.\n"), None);
        assert_eq!(added_rule(old, &format!("{old}Some prose.\n- Sign off here.\n")), None);
        assert_eq!(added_rule(old, old), None);
    }
}
