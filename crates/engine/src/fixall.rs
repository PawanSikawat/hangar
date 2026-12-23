//! Fix all safe (#74): every fix Hangar can make without a model and that can never widen, shown together and applied
//! on one confirm.
//!
//! - **What is offered** is worked out from the files and the store on every call, never remembered: Hangar's own
//!   wording fixes of a knowledge pack, skill or guideline that does not load (never an automation's own file: it has
//!   not been running, so fixing it would start it, which is Fix…'s own click), connector levels lowered to what their
//!   runs used (a file's levels are one fix), local packs whose index is behind. Everything else is named apart with why
//!   (`hangar_core::fixall`). Listing can mark a grant suggestion stale: it judges each pending one again first.
//! - **Applying** is per fix, never all-or-nothing: each fix takes the edits lock, checks the hash of the file the owner
//!   previewed inside it, proves the fix safe again on the file as it is, and checks it in a private copy of the
//!   definitions (a dry run) before the live registry is ever reloaded. The journal comes first: a `pending` row with
//!   the changed lines and the hash before and after is written, then the file, then the row is flipped to `applied`
//!   (a compare-and-set). A stop in between is settled at startup from the file. A fix that fails any step writes
//!   nothing, or puts its file back, and is named with why; the others go on.
//! - **Undo** rebuilds the text before from the journal's changed lines, only while the file hashes to what the fix left;
//!   one changed since is kept and named. A reindex has nothing to undo: indexing again is the way back.
//! - Every fix keeps its own audit entry (the existing kinds, with the batch and the journal row it was one of) and its
//!   History row, from which it can be undone; the batch adds one `health.fix_all` entry holding counts only, and only
//!   when something was applied.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use chrono::{DateTime, Utc};
use hangar_core::change::file_diff;
use hangar_core::deffix::{self, FileKind};
use hangar_core::fixall::{self, Left, make_patch, restore, text_hash};
use hangar_core::model::new_id;
use hangar_core::tune::SuggestionStatus;
use hangar_store::BatchFix;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::definitions::{file_error, in_shape, lf_text, write_atomic};
use crate::fix::{chain, put_back_reason, sha};
use crate::{Engine, EngineError, Result};

/// Files larger than this are never fixed in a batch (Fix… still works on them, one at a time).
const MAX_BYTES: u64 = 128 * 1024;
/// The most fixes one confirm may carry.
pub const MAX_PICKS: usize = 200;
/// How old a journal row or a claimed suggestion must be before a start settles it: younger ones may be another
/// process's work in progress on the same home.
pub const SETTLE_GRACE: std::time::Duration = std::time::Duration::from_secs(120);
/// How many open batches the result card lists.
const MAX_OPEN: usize = 10;
/// What a dry run copies of the definitions: at most this many files, each this small, this deep.
const COPY_FILES: usize = 5000;
const COPY_BYTES: u64 = 1024 * 1024;
const COPY_DEPTH: usize = 8;

/// Which batch a fix was one of, for its audit entry.
#[derive(Debug, Clone)]
pub(crate) struct BatchNote {
    pub batch: String,
    /// Its place in the batch, from 1.
    pub n: usize,
    pub of: usize,
}

/// `detail` with the batch and journal row an entry was one of, when it was one.
pub(crate) fn with_batch(mut detail: Value, note: Option<&BatchNote>, fix: Option<&str>) -> Value {
    if let Some(o) = detail.as_object_mut() {
        if let Some(n) = note {
            o.insert("batch".into(), json!(n.batch));
            o.insert("batch_n".into(), json!(n.n));
            o.insert("batch_of".into(), json!(n.of));
        }
        if let Some(f) = fix {
            o.insert("fix".into(), json!(f));
        }
    }
    detail
}

/// One fix Fix all safe would make.
#[derive(Debug, Clone, Serialize)]
pub struct SafeFix {
    /// `definition:<file>`, `level:<suggestion ids, comma-separated>` or `reindex:<pack>`.
    pub id: String,
    /// `definition`, `level` or `reindex`.
    pub kind: &'static str,
    /// The automation or pack it is about.
    pub who: String,
    pub file: Option<String>,
    pub words: String,
    pub reason: String,
    /// The exact change (none for a reindex).
    pub diff: Vec<[String; 2]>,
    /// What was checked.
    pub proof: String,
    /// Whether the fix appears in an automation's History; one for a global skill, guideline or pack is in the Audit log.
    pub history: bool,
    /// What the owner saw; the apply is refused when it is no longer so.
    pub hash: String,
}

/// A fix that stays out, with why.
#[derive(Debug, Clone, Serialize)]
pub struct LeftOut {
    pub what: String,
    pub kind: Left,
    pub tag: &'static str,
    pub why: String,
    /// A page the owner can open to do it by hand.
    pub link: Option<String>,
}

fn left_out(what: impl Into<String>, kind: Left, why: impl Into<String>, link: Option<String>) -> LeftOut {
    LeftOut { what: what.into(), kind, tag: kind.tag(), why: why.into(), link }
}

/// What Fix all safe offers now.
#[derive(Debug, Clone, Serialize)]
pub struct SafeFixes {
    pub fixes: Vec<SafeFix>,
    pub left_out: Vec<LeftOut>,
    /// Every batch that still has a file fix to undo, newest first.
    pub batches: Vec<BatchView>,
}

/// One fix of a batch, as the result shows it.
#[derive(Debug, Clone, Serialize)]
pub struct BatchRow {
    pub id: String,
    pub kind: String,
    pub who: String,
    pub words: String,
    pub file: Option<String>,
    /// `applied`, `reverted` or `refused`.
    pub state: String,
    /// Why a refused fix was refused.
    pub why: Option<String>,
    /// What Undo would do that the owner should know ("widens github again to write").
    pub note: Option<String>,
}

/// A batch that was applied.
#[derive(Debug, Clone, Serialize)]
pub struct BatchView {
    pub batch: String,
    pub at: DateTime<Utc>,
    pub fixes: Vec<BatchRow>,
}

/// One fix the owner confirmed, with the hash of what they saw.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    pub id: String,
    pub hash: String,
}

/// How one picked fix went.
#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub id: String,
    /// The recorded fix, when applied: what Undo names.
    pub fix: Option<String>,
    pub words: String,
    pub who: String,
    pub applied: bool,
    /// `stale`, `no_load`, `unsafe`, `gone` or `failed`, when it was not applied.
    pub refusal: Option<&'static str>,
    /// Why it was refused, or what the owner should know about a fix that did go in.
    pub why: Option<String>,
}

/// What an apply did.
#[derive(Debug, Clone, Serialize)]
pub struct Applied {
    /// The batch's id; empty when nothing was applied (then nothing was recorded).
    pub batch: String,
    pub results: Vec<Outcome>,
    pub applied: usize,
    pub refused: usize,
    pub left_out: usize,
    pub batches: Vec<BatchView>,
}

/// How one fix's Undo went.
#[derive(Debug, Clone, Serialize)]
pub struct UndoOutcome {
    pub id: String,
    pub words: String,
    pub who: String,
    pub undone: bool,
    pub why: Option<String>,
}

/// What an Undo did.
#[derive(Debug, Clone, Serialize)]
pub struct Undone {
    pub results: Vec<UndoOutcome>,
    pub undone: usize,
    pub kept: usize,
    /// The batch as it is now, every row with its state, open or not.
    pub batch: BatchView,
    pub batches: Vec<BatchView>,
}

/// Why a fix was not applied.
struct Refusal {
    kind: &'static str,
    why: String,
}

fn refuse<T>(kind: &'static str, why: impl Into<String>) -> std::result::Result<T, Refusal> {
    Err(Refusal { kind, why: why.into() })
}

impl From<EngineError> for Refusal {
    fn from(e: EngineError) -> Self {
        let kind = match &e {
            EngineError::Conflict(_) => "stale",
            _ => "failed",
        };
        Refusal { kind, why: e.to_string() }
    }
}

/// A fix that went in, and what the owner should know about it (it could not be recorded at once, or put back).
struct Done {
    fix: BatchFix,
    note: Option<String>,
}

/// The automation or pack a definition file is about.
fn who_of(file: &str) -> String {
    let parts: Vec<&str> = file.split('/').collect();
    match parts.as_slice() {
        [_, id, ..] if parts.len() > 2 => (*id).to_string(),
        [_, name] => name.trim_end_matches(".md").to_string(),
        _ => file.to_string(),
    }
}

/// Hangar's own fixes in words, as one sentence start: "Quote the value on line 9, then rename …".
fn fix_words(done: &[hangar_core::yaml_fix::Fix]) -> String {
    upper_first(&done.iter().map(|f| f.what.clone()).collect::<Vec<_>>().join(", then "))
}

fn upper_first(w: &str) -> String {
    let mut c = w.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// `words` read in the middle of a sentence ("Fix undone: quote the value …").
fn lower_first(words: &str) -> String {
    let mut c = words.chars();
    c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn read_text(path: &Path, rel: &str) -> Result<String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| file_error(rel, e))?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(EngineError::Invalid(format!("{rel} is not a plain file of a size Hangar fixes in a batch")));
    }
    std::fs::read_to_string(path).map_err(|e| file_error(rel, e))
}

/// The definition files of `from` (yaml and Markdown only), copied into `to`.
fn copy_tree(from: &Path, to: &Path, depth: usize, count: &mut usize) -> std::io::Result<()> {
    if depth > COPY_DEPTH || !from.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let meta = std::fs::symlink_metadata(entry.path())?;
        let name = entry.file_name();
        if meta.is_dir() {
            copy_tree(&entry.path(), &to.join(&name), depth + 1, count)?;
        } else if meta.is_file()
            && meta.len() <= COPY_BYTES
            && matches!(Path::new(&name).extension().and_then(|e| e.to_str()), Some("yaml" | "yml" | "md"))
        {
            *count += 1;
            if *count > COPY_FILES {
                return Err(std::io::Error::other("too many definition files"));
            }
            std::fs::copy(entry.path(), to.join(&name))?;
        }
    }
    Ok(())
}

/// Why a file would still have a problem, or lose something that loaded, with `after` in place of what is loaded.
fn judge_after(kind: FileKind, rel: &str, key: &str, before: &hangar_core::Registry, after: &hangar_core::Registry) -> Option<String> {
    put_back_reason(kind, rel, key, before, after)
        .or_else(|| after.problems.iter().find(|q| q.file == rel).map(|q| format!("the file would still have a problem: {}", q.message)))
}

impl Engine {
    /// Why an automation may not be changed now: held after a possible prompt injection, or its hold state cannot be
    /// read (fails closed). `None` when it is free.
    async fn hold_reason(&self, automation: &str) -> Option<String> {
        match self.inner.store.trigger_state(automation).await {
            Ok(s) if s.tripped_by.is_some() => {
                Some(format!("{automation} is held after a possible prompt injection: nothing is changed on it"))
            }
            Ok(_) => None,
            Err(_) => Some(format!("could not check its hold state ({automation}): nothing is changed on it")),
        }
    }

    /// The home-relative file's automation, when it belongs to one.
    fn automation_of_file(file: &str) -> Option<String> {
        hangar_core::history::file_owner(file).and_then(|e| e.strip_prefix("automation:").map(str::to_string))
    }

    /// The definitions as they would be with `rel` holding `text`, loaded from a private copy: nothing live changes.
    fn dry_load(&self, rel: &str, text: &str) -> Result<hangar_core::Registry> {
        let tmp = tempfile::tempdir().map_err(|e| EngineError::Io(e.to_string()))?;
        let root = self.layout().root();
        let mut count = 0;
        let io = |e: std::io::Error| EngineError::Io(format!("a private copy of the definitions: {e}"));
        for name in [
            hangar_core::layout::SETTINGS_FILE,
            hangar_core::layout::CONNECTORS_FILE,
            hangar_core::layout::ACTIONS_FILE,
            hangar_core::profile::PROFILE_FILE,
        ] {
            let from = root.join(name);
            if std::fs::symlink_metadata(&from).is_ok_and(|m| m.is_file()) {
                std::fs::copy(&from, tmp.path().join(name)).map_err(io)?;
            }
        }
        for dir in [
            hangar_core::layout::AUTOMATIONS_DIR,
            hangar_core::layout::SKILLS_DIR,
            hangar_core::layout::GUIDELINES_DIR,
            hangar_core::layout::KNOWLEDGE_DIR,
        ] {
            copy_tree(&root.join(dir), &tmp.path().join(dir), 0, &mut count).map_err(io)?;
        }
        let target = tmp.path().join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        std::fs::write(&target, text).map_err(io)?;
        Ok(hangar_core::Registry::load(tmp.path()))
    }
}

// What a whole file would bring live is judged by Fix… (one definition, the owner's choice) and by Fix all safe alike.
impl<S: crate::Scope> Engine<S> {
    /// The loaded automations whose runs a skill, guideline or pack reaches: an automation's own local one, or every
    /// loaded automation that lists a global one. A file that does not load is not part of anyone's runs; once it loads,
    /// every line of it is, so these are the runs a fix would change.
    pub(crate) fn linkers(&self, kind: FileKind, rel: &str) -> Vec<String> {
        let reg = self.registry();
        let parts: Vec<&str> = rel.split('/').collect();
        if parts.first() == Some(&hangar_core::layout::AUTOMATIONS_DIR) {
            return parts.get(1).filter(|a| reg.automations.contains_key(**a)).map(|a| vec![(*a).to_string()]).unwrap_or_default();
        }
        let Some(id) = parts.get(1).map(|p| p.trim_end_matches(".md")) else { return vec![] };
        reg.automations
            .values()
            .filter(|a| match kind {
                FileKind::Skill => a.spec.skills.iter().any(|s| s == id) && !a.local_skills.contains_key(id),
                FileKind::Guideline => a.spec.guidelines.iter().any(|g| g == id) && !a.local_guidelines.contains_key(id),
                FileKind::Knowledge => a.spec.knowledge.iter().any(|k| k == id),
                _ => false,
            })
            .map(|a| a.id.clone())
            .collect()
    }

    /// What the whole of `fixed` would bring into the runs that link it: `(what, where)` — a skill's or guideline's front
    /// matter keys beyond name, description and tags (or front matter that cannot be read as the AI tools read it), a
    /// pack's sources and access, in the first automation that links it. `None` when it brings nothing beyond words.
    /// Judging only the changed lines misses all of it: the unchanged lines of a file that did not load become live with it.
    pub(crate) fn brings_in(&self, kind: FileKind, rel: &str, fixed: &str) -> Option<(String, String)> {
        let linkers = self.linkers(kind, rel);
        let place = linkers.first().map_or_else(|| "the runs of any automation that links it".to_string(), |a| format!("{a}'s runs"));
        match kind {
            FileKind::Skill | FileKind::Guideline => match hangar_core::change::front_extras(fixed) {
                Err(e) => Some((format!("front matter that cannot be read the way the AI tools read it ({e})"), place)),
                Ok(extras) if extras.is_empty() => None,
                Ok(extras) => Some((extras.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join(", "), place)),
            },
            FileKind::Knowledge => linkers.first().map(|a| ("the pack's sources and access".to_string(), format!("{a}'s runs"))),
            _ => None,
        }
    }

    /// The warning Fix… shows before the owner's own click: what the whole file would bring live.
    pub(crate) fn bring_in_warning(&self, kind: FileKind, rel: &str, fixed: &str) -> Option<String> {
        self.brings_in(kind, rel, fixed).map(|(what, place)| format!("This file will load with {what} in {place}."))
    }
}

impl Engine {
    /// The whole-file judgement of a batch fix: it may bring nothing beyond words into any run (`brings_in`).
    fn whole_file(&self, kind: FileKind, rel: &str, fixed: &str) -> std::result::Result<(), (Left, String)> {
        match self.brings_in(kind, rel, fixed) {
            Some((what, place)) => {
                Err((Left::Widens, format!("it would bring {what} into {place} once the file loads: use Fix… to review it")))
            }
            None => Ok(()),
        }
    }

    /// Whether `fixed` in place of `rel` would load whole and start nothing running, judged in a dry run. `plain`: the
    /// whole file was proved to hold words only (a skill or guideline with name, description and tags), so linking it
    /// brings nothing; otherwise no automation loaded now may gain a link that did not resolve before.
    fn judge_definition(&self, kind: FileKind, rel: &str, key: &str, fixed: &str, plain: bool) -> std::result::Result<(), (Left, String)> {
        let before = self.registry();
        let dry = self.dry_load(rel, fixed).map_err(|e| (Left::OwnClick, format!("it could not be checked first: {e}")))?;
        if let Some(why) = judge_after(kind, rel, key, &before, &dry) {
            return Err((Left::OwnClick, why));
        }
        if let Some(id) = dry.automations.keys().find(|id| !before.automations.contains_key(*id)) {
            return Err((
                Left::WouldRun,
                format!(
                    "it would start {id} running again: it has not been running while a file it links did not load, so that is for you to decide; use Fix… on it"
                ),
            ));
        }
        if !plain {
            let missing = |r: &hangar_core::Registry, id: &str| r.resolve(id).map(|x| x.missing).unwrap_or_default();
            for id in before.automations.keys() {
                let (was, now) = (missing(&before, id), missing(&dry, id));
                if let Some(link) = was.iter().find(|l| !now.contains(l)) {
                    return Err((
                        Left::Widens,
                        format!("it would bring {link} into {id}'s runs, which ran without it: use Fix… to review it"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Whether lowering levels (`after` in place of the automation's file) leaves the file loading as before, in a dry run.
    fn judge_level(&self, rel: &str, after: &str) -> std::result::Result<(), String> {
        let before = self.registry();
        let dry = self.dry_load(rel, after).map_err(|e| format!("it could not be checked first: {e}"))?;
        let problems =
            |r: &hangar_core::Registry| r.problems.iter().filter(|p| p.file == rel).map(|p| p.message.clone()).collect::<Vec<_>>();
        let old = problems(&before);
        if let Some(p) = problems(&dry).into_iter().find(|p| !old.contains(p)) {
            return Err(format!("the file would have a new problem: {p}"));
        }
        if before.automations.keys().any(|id| !dry.automations.contains_key(id)) {
            return Err("an automation would stop loading".into());
        }
        Ok(())
    }

    /// Why any automation these runs belong to may not be changed now (held, or its hold state cannot be read).
    async fn held_linker(&self, kind: FileKind, rel: &str) -> Option<String> {
        for a in self.linkers(kind, rel) {
            if let Some(why) = self.hold_reason(&a).await {
                return Some(why);
            }
        }
        None
    }

    /// Every fix Fix all safe would make now, and what stays out. Judging the pending grant suggestions again can mark
    /// one stale, so this is a read with that one side effect.
    pub async fn safe_fixes(&self) -> Result<SafeFixes> {
        let (mut fixes, mut left) = (Vec::new(), Vec::new());
        self.definition_candidates(&mut fixes, &mut left).await;
        self.level_candidates(&mut fixes, &mut left).await?;
        self.reindex_candidates(&mut fixes, &mut left).await;
        self.knowledge_notes(&mut left);
        Ok(SafeFixes { fixes, left_out: left, batches: self.open_batch_views().await? })
    }

    async fn definition_candidates(&self, fixes: &mut Vec<SafeFix>, left: &mut Vec<LeftOut>) {
        let reg = self.registry();
        let mut seen = BTreeSet::new();
        for p in &reg.problems {
            if !seen.insert(p.file.clone()) {
                continue;
            }
            let Some(kind) = FileKind::of(&p.file) else { continue };
            let key = deffix::problem_key(p);
            let Ok((path, _, _)) = self.fix_target(&p.file, &key) else { continue };
            let what = format!("{} does not load", p.file);
            let who = who_of(&p.file);
            let Ok(text) = read_text(&path, &p.file) else {
                left.push(left_out(
                    what,
                    Left::OwnClick,
                    "the file is too large or not a plain file to fix in a batch; Fix… works on it alone.",
                    None,
                ));
                continue;
            };
            if p.message.contains("{{profile.") {
                left.push(left_out(what, Left::NeedsTool, "this is a profile value: add it in Settings → Profile.", None));
                continue;
            }
            let (fixed, done, rest) = chain(kind, &text);
            if done.is_empty() {
                left.push(left_out(
                    what,
                    Left::NeedsTool,
                    "Hangar has no fix of its own for this one. Fix… can ask your default AI tool, on your click.",
                    None,
                ));
                continue;
            }
            if let Some(rest) = rest {
                left.push(left_out(what, Left::NeedsTool, format!("Hangar's own fix leaves a problem it cannot fix: {rest}"), None));
                continue;
            }
            if let Err((kind, why)) = fixall::definition_safe(kind, &text, &fixed) {
                left.push(left_out(what, kind, why, None));
                continue;
            }
            // An automation's own file has not been running while it did not load: fixing it would start it.
            if kind == FileKind::Automation {
                left.push(left_out(
                    what,
                    Left::WouldRun,
                    format!("it would start {who} running again: it has not been running, so that is for you to decide; use Fix… on it."),
                    Some(format!("#/automations/{who}")),
                ));
                continue;
            }
            let owner = Self::automation_of_file(&p.file);
            let link = self.linkers(kind, &p.file).first().map(|a| format!("#/automations/{a}"));
            // The whole file goes live with the fix, not only the lines it changed: judged first, held after.
            if let Err((tag, why)) = self.whole_file(kind, &p.file, &fixed) {
                left.push(left_out(what, tag, format!("{why}."), link));
                continue;
            }
            if let Some(why) = self.held_linker(kind, &p.file).await {
                left.push(left_out(what, Left::Held, format!("{why}."), link));
                continue;
            }
            if let Err((tag, why)) =
                self.judge_definition(kind, &p.file, &key, &fixed, matches!(kind, FileKind::Skill | FileKind::Guideline))
            {
                left.push(left_out(what, tag, format!("{why}."), link));
                continue;
            }
            let (old_l, new_l) = (deffix::lines(&text), deffix::lines(&fixed));
            let mut diff = Vec::new();
            for f in &done {
                diff.push(["@".to_string(), format!("line {}", f.line)]);
                diff.push(["-".to_string(), f.before.clone()]);
                diff.push(["+".to_string(), f.after.clone()]);
            }
            let n = (0..old_l.len()).filter(|&i| old_l[i] != new_l[i]).count();
            fixes.push(SafeFix {
                id: format!("definition:{}", p.file),
                kind: "definition",
                who,
                file: Some(p.file.clone()),
                words: fix_words(&done),
                reason: format!(
                    "Hangar's own fix makes the file load. It changes {n} line{} of wording and nothing a run may do; no automation starts running because of it.",
                    if n == 1 { "" } else { "s" }
                ),
                diff,
                proof: "wording only".into(),
                history: owner.is_some(),
                hash: sha(&text),
            });
        }
    }

    /// The pending connector-level suggestions of one automation as one fix: its levels are one file, one write.
    async fn level_candidates(&self, fixes: &mut Vec<SafeFix>, left: &mut Vec<LeftOut>) -> Result<()> {
        let pending = self.suggestions(None, &[SuggestionStatus::Pending]).await?;
        let mut groups: BTreeMap<String, Vec<hangar_core::tune::Suggestion>> = BTreeMap::new();
        for v in pending {
            if crate::cap_tune::connector_of(&v.suggestion).is_some() {
                groups.entry(v.suggestion.automation_id.clone()).or_default().push(v.suggestion);
            }
        }
        for (automation, mut group) in groups {
            group.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
            let reg = self.registry();
            let Some(a) = reg.automations.get(&automation) else { continue };
            let path = a.dir.join(hangar_core::layout::AUTOMATION_FILE);
            let rel = self.layout().relative(&path);
            // A held automation's suggestions are judged stale before they get here (`suggestions`), so none is listed.
            let Ok(raw) = read_text(&path, &rel) else { continue };
            let Ok((lf, shape)) = lf_text(&rel, &raw) else { continue };
            let Some((edited, used)) = lower_all(&group, &lf, &rel) else { continue };
            let what = format!("Lower {} on {}", words_of_levels(&used), a.spec.name);
            if let Err((kind, why)) = fixall::level_safe(&lf, &edited) {
                left.push(left_out(what, kind, why, None));
                continue;
            }
            let Ok(after) = in_shape(&rel, &edited, shape) else { continue };
            if let Err(why) = self.judge_level(&rel, &after) {
                left.push(left_out(what, Left::OwnClick, format!("{why}."), None));
                continue;
            }
            let ids: Vec<&str> = used.iter().map(|s| s.id.as_str()).collect();
            fixes.push(SafeFix {
                id: format!("level:{}", ids.join(",")),
                kind: "level",
                who: automation.clone(),
                file: Some(rel.clone()),
                words: upper_first(&format!("lower {}", words_of_levels(&used))),
                reason: format!(
                    "{} One step down each; nothing else in the file changes.",
                    used.iter()
                        .map(|s| format!(
                            "Its runs never used more than {} of {} ({} runs looked at).",
                            s.to,
                            crate::cap_tune::connector_of(s).unwrap_or_default(),
                            s.runs
                        ))
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
                diff: file_diff(&rel, Some(&raw), &after),
                proof: format!("narrowing: {}", used.iter().map(|s| format!("{} → {}", s.from, s.to)).collect::<Vec<_>>().join(", ")),
                history: true,
                hash: sha(&raw),
            });
        }
        Ok(())
    }

    /// Whether a pack's index is behind its files, and the hash that stands for that state.
    async fn index_state(&self, k: &hangar_core::registry::Knowledge) -> Option<String> {
        // A source that is not there cannot be indexed: Health says so, and a reindex would only fail.
        if k.spec.sources.iter().any(|s| s.path().is_some_and(|p| !hangar_core::paths::resolve(p, &k.dir).exists())) {
            return None;
        }
        let current = crate::knowledge::version(k).await;
        let index = self.inner.kindex.pack(&k.id).ok().flatten();
        let label = index.as_ref().and_then(|p| p.label.clone());
        let refused = index.as_ref().is_some_and(|p| p.refused.is_some());
        let behind = current.is_some() && !refused && (index.is_none() || label != current);
        behind.then(|| sha(&format!("{}|{}|{}", k.id, current.unwrap_or_default(), label.unwrap_or_default())))
    }

    async fn reindex_candidates(&self, fixes: &mut Vec<SafeFix>, left: &mut Vec<LeftOut>) {
        let reg = self.registry();
        let mut packs: Vec<_> = reg.knowledge.values().collect();
        packs.sort_by(|a, b| a.id.cmp(&b.id));
        for k in packs {
            let Some(hash) = self.index_state(k).await else { continue };
            if k.spec.sources.iter().any(hangar_core::spec::knowledge::SourceSpec::remote) {
                left.push(left_out(
                    format!("Reindex {}", k.id),
                    Left::Remote,
                    "a remote pack is fetched over the network, so its Reindex stays your own click on the Knowledge page.",
                    Some(format!("#/knowledge/{}", k.id)),
                ));
                continue;
            }
            fixes.push(SafeFix {
                id: format!("reindex:{}", k.id),
                kind: "reindex",
                who: k.id.clone(),
                file: None,
                words: format!("Reindex {}", k.id),
                reason: "Its files changed since it was last indexed. Hangar rebuilds the search index from the pack's own local files; it fetches nothing and changes no definition file.".into(),
                diff: vec![],
                proof: "no definition file changes".into(),
                history: false,
                hash,
            });
        }
    }

    /// A pack whose own refresh is due stays the owner's click: Health's check says so, and so does this list.
    fn knowledge_notes(&self, left: &mut Vec<LeftOut>) {
        let reg = self.registry();
        let mut seen = BTreeSet::new();
        for id in reg.automations.keys() {
            let Some(report) = self.cached_health(&format!("automation:{id}")) else { continue };
            for c in report.checks.iter().filter(|c| c.category == "knowledge" && c.status == hangar_core::enums::CheckStatus::Warn) {
                let Some(pack) = c.id.strip_prefix("knowledge:").filter(|p| !p.contains(':')) else { continue };
                if !seen.insert(pack.to_string()) {
                    continue;
                }
                left.push(left_out(
                    format!("Refresh {}", c.label),
                    Left::OwnClick,
                    format!(
                        "{}; a refresh runs the pack's own refresh and fetches its sources, so it stays your click on the Knowledge page.",
                        c.detail
                    ),
                    Some(format!("#/knowledge/{pack}")),
                ));
            }
        }
    }

    /// Every batch that still has a file fix to undo (at most [`MAX_OPEN`]), newest first.
    async fn open_batch_views(&self) -> Result<Vec<BatchView>> {
        let mut out = Vec::new();
        for id in self.inner.store.open_batches(MAX_OPEN).await? {
            out.push(self.batch_view(&id).await?);
        }
        Ok(out)
    }

    async fn batch_view(&self, batch: &str) -> Result<BatchView> {
        let rows = self.inner.store.batch_fixes(batch).await?;
        let at = rows.iter().map(|r| r.applied_at).min().unwrap_or_else(|| self.now());
        let mut fixes = Vec::new();
        for r in rows {
            let note = self.undo_note(&r).await;
            fixes.push(BatchRow { id: r.id, kind: r.kind, who: r.subject, words: r.words, file: r.file, state: r.state, why: r.why, note });
        }
        Ok(BatchView { batch: batch.to_string(), at, fixes })
    }

    /// What Undo of a level fix does to the grant: it widens it again.
    async fn undo_note(&self, f: &BatchFix) -> Option<String> {
        if f.kind != "level" || f.state != "applied" {
            return None;
        }
        let mut parts = Vec::new();
        for sid in &f.suggestions {
            if let Ok(s) = self.inner.store.get_suggestion(sid).await {
                parts.push(format!("{} again to {}", crate::cap_tune::connector_of(&s).unwrap_or_default(), s.from));
            }
        }
        (!parts.is_empty()).then(|| format!("Undo widens {}", parts.join(", ")))
    }

    /// The preview the owner is about to confirm: the same list, and the opening counted for the friction log.
    pub async fn safe_fixes_preview(&self) -> Result<SafeFixes> {
        self.friction_step(hangar_core::friction::Kind::FixAllOpened, None);
        self.safe_fixes().await
    }

    /// Apply the fixes the owner confirmed (`picks`: what they saw), one at a time. Nothing is applied that is not proved
    /// safe again on the file as it is now; a fix that is stale or would not load writes nothing and is named. A batch
    /// in which nothing was applied is not recorded (no audit entry, no friction event of success, no rows).
    pub async fn apply_safe_fixes(&self, picks: &[Pick]) -> Result<Applied> {
        if picks.is_empty() {
            return Err(EngineError::Invalid("no fix was confirmed".into()));
        }
        if picks.len() > MAX_PICKS {
            return Err(EngineError::Invalid(format!("at most {MAX_PICKS} fixes at once")));
        }
        let mut unique = BTreeSet::new();
        if !picks.iter().all(|p| unique.insert(p.id.as_str())) {
            return Err(EngineError::Invalid("a fix is listed twice".into()));
        }
        let batch = new_id();
        let mut results = Vec::new();
        let mut applied = 0;
        for (i, p) in picks.iter().enumerate() {
            let note = BatchNote { batch: batch.clone(), n: i + 1, of: picks.len() };
            let (kind, rest) = p.id.split_once(':').unwrap_or(("", ""));
            let done = match kind {
                "definition" => self.apply_definition(rest, &p.hash, &note).await,
                "level" => self.apply_level(rest, &p.hash, &note).await,
                "reindex" => self.apply_reindex(rest, &p.hash, &note).await,
                _ => refuse("gone", "this is not a fix Hangar knows"),
            };
            match done {
                Ok(d) => {
                    applied += 1;
                    results.push(Outcome {
                        id: p.id.clone(),
                        fix: Some(d.fix.id),
                        words: d.fix.words,
                        who: d.fix.subject,
                        applied: true,
                        refusal: None,
                        why: d.note,
                    });
                }
                Err(r) => {
                    let (words, who) = match kind {
                        "definition" => (format!("Fix {rest}"), who_of(rest)),
                        "level" => {
                            let first = rest.split(',').next().unwrap_or_default();
                            let who = self.inner.store.get_suggestion(first).await.map(|s| s.automation_id).unwrap_or_default();
                            ("Lower a connector level".to_string(), who)
                        }
                        "reindex" => (format!("Reindex {rest}"), rest.to_string()),
                        _ => (p.id.clone(), String::new()),
                    };
                    self.friction(hangar_core::friction::Kind::FixAllRefused, |e| e.element = crate::friction::tag(r.kind));
                    results.push(Outcome {
                        id: p.id.clone(),
                        fix: None,
                        words,
                        who,
                        applied: false,
                        refusal: Some(r.kind),
                        why: Some(r.why),
                    });
                }
            }
        }
        let refused = results.len() - applied;
        if applied == 0 {
            return Ok(Applied { batch: String::new(), results, applied, refused, left_out: 0, batches: self.open_batch_views().await? });
        }
        // The refusals are kept beside what went in, so the batch reads the same after a reload.
        for (i, r) in results.iter().enumerate().filter(|(_, r)| !r.applied) {
            let kind = r.id.split_once(':').map_or("definition", |(k, _)| k);
            let row = BatchFix {
                id: new_id(),
                batch: batch.clone(),
                seq: u32::try_from(i + 1).unwrap_or(u32::MAX),
                kind: kind.to_string(),
                subject: r.who.clone(),
                file: None,
                words: r.words.clone(),
                suggestions: vec![],
                patch: None,
                before_hash: None,
                after_hash: None,
                state: "refused".into(),
                why: r.why.clone(),
                applied_at: self.now(),
                reverted_at: None,
            };
            if let Err(e) = self.inner.store.add_batch_fix(row).await {
                tracing::warn!("could not keep a refused fix of a Fix all safe batch: {e}");
            }
        }
        let left_out = self.safe_fixes().await.map(|s| s.left_out.len()).unwrap_or(0);
        self.audit(
            "me",
            "health.fix_all",
            "health".into(),
            json!({ "batch": batch, "applied": applied, "refused": refused, "left_out": left_out }),
        )
        .await;
        self.friction(hangar_core::friction::Kind::FixAllApplied, |e| {
            e.count = Some(u32::try_from(applied).unwrap_or(u32::MAX));
            e.flag = Some(refused == 0);
        });
        self.inner.bus.publish("health", None);
        Ok(Applied { batch, results, applied, refused, left_out, batches: self.open_batch_views().await? })
    }

    /// A journal row for a fix about to be written, `pending`.
    #[allow(clippy::too_many_arguments)]
    fn journal(
        &self,
        note: &BatchNote,
        kind: &str,
        subject: &str,
        file: &str,
        words: String,
        suggestions: Vec<String>,
        before: &str,
        after: &str,
    ) -> BatchFix {
        BatchFix {
            id: new_id(),
            batch: note.batch.clone(),
            seq: u32::try_from(note.n).unwrap_or(u32::MAX),
            kind: kind.into(),
            subject: subject.into(),
            file: Some(file.into()),
            words,
            suggestions,
            patch: Some(make_patch(before, after)),
            before_hash: Some(text_hash(before)),
            after_hash: Some(text_hash(after)),
            state: "pending".into(),
            why: None,
            applied_at: self.now(),
            reverted_at: None,
        }
    }

    /// Journal, write and judge one file edit; the caller holds the edits lock and has proved the edit safe. The journal
    /// row is written first (`pending`), then the file, then the real registry is reloaded and judged by `judge`; a file
    /// that fails is put back and its row dropped. When it cannot be put back the file stays changed and the outcome
    /// says so (the fix is reported as made, never as "not applied"). The row is flipped to `applied` by the caller.
    async fn write_journalled(
        &self,
        row: BatchFix,
        path: &Path,
        rel: &str,
        before: &str,
        after: &str,
        judge: impl FnOnce(&hangar_core::Registry, &hangar_core::Registry) -> Option<String>,
    ) -> std::result::Result<(BatchFix, Option<String>), Refusal> {
        if let Err(e) = self.inner.store.add_batch_fix(row.clone()).await {
            return refuse("failed", format!("it could not be journalled ({e}): nothing was written"));
        }
        let drop_row = || async { self.inner.store.drop_pending_batch_fix(&row.id).await };
        let regs_before = self.registry();
        if let Err(e) = write_atomic(path, after, before) {
            let _ = drop_row().await;
            return Err(Refusal::from(file_error(rel, e)));
        }
        let regs_after = self.reload();
        let Some(why) = judge(&regs_before, &regs_after) else { return Ok((row, None)) };
        match write_atomic(path, before, after) {
            Ok(()) => {
                self.reload();
                let _ = drop_row().await;
                refuse("no_load", format!("{rel} was put back: {why}. Nothing was changed."))
            }
            Err(e) => {
                self.reload();
                Ok((
                    row,
                    Some(format!(
                        "{rel} would not load ({why}) and could not be put back ({e}): it is left as fixed; undo it or restore it by hand"
                    )),
                ))
            }
        }
    }

    /// Flip a journalled fix to `applied`; a failure leaves it `pending` for the next start to settle, and says so.
    async fn finish_row(&self, id: &str) -> Option<String> {
        match self.inner.store.move_batch_fix(id, "pending", "applied").await {
            Ok(true) => None,
            Ok(false) | Err(_) => {
                Some("it was made but could not be recorded at once: Hangar finishes recording it at its next start".into())
            }
        }
    }

    async fn apply_definition(&self, file: &str, hash: &str, note: &BatchNote) -> std::result::Result<Done, Refusal> {
        let _one_at_a_time = self.inner.edits.lock().await;
        let reg = self.registry();
        let Some(p) = reg.problems.iter().find(|p| p.file == file) else {
            return refuse("gone", format!("{file} has no problem any more"));
        };
        let key = deffix::problem_key(p);
        let (path, kind, _) = self.fix_target(file, &key)?;
        let text = read_text(&path, file)?;
        if sha(&text) != hash {
            return refuse("stale", "the file changed since the preview: nothing was written");
        }
        if kind == FileKind::Automation {
            return refuse("unsafe", "an automation's own file would start it running again: use Fix… on it");
        }
        let (fixed, done, rest) = chain(kind, &text);
        if done.is_empty() {
            return refuse("gone", "Hangar has no fix of its own for this problem now");
        }
        if let Some(rest) = rest {
            return refuse("unsafe", format!("Hangar's own fix would leave a problem: {rest}"));
        }
        if let Err((_, why)) = fixall::definition_safe(kind, &text, &fixed) {
            return refuse("unsafe", why);
        }
        // The whole file goes live, not only its changed lines: it may bring nothing beyond words into any run.
        if let Err((_, why)) = self.whole_file(kind, file, &fixed) {
            return refuse("unsafe", why);
        }
        if let Some(why) = self.held_linker(kind, file).await {
            return refuse("unsafe", why);
        }
        // The dry run comes before anything live is touched: the registry is reloaded only for a fix that passed it.
        if let Err((_, why)) = self.judge_definition(kind, file, &key, &fixed, matches!(kind, FileKind::Skill | FileKind::Guideline)) {
            return refuse("unsafe", why);
        }
        let words = fix_words(&done);
        let row = self.journal(note, "definition", &who_of(file), file, words.clone(), vec![], &text, &fixed);
        let (row, warning) = self.write_journalled(row, &path, file, &text, &fixed, |b, a| judge_after(kind, file, &key, b, a)).await?;
        let (old_l, new_l) = (deffix::lines(&text), deffix::lines(&fixed));
        let lines = (0..old_l.len()).filter(|&i| old_l[i] != new_l[i]).count();
        self.audit(
            "me",
            "definition.fixed",
            format!("file:{file}"),
            with_batch(
                json!({ "file": file, "problem": p.message, "source": "hangar", "fixes": done.iter().map(|f| f.what.clone()).collect::<Vec<_>>(), "lines": lines, "access": false }),
                Some(note),
                Some(&row.id),
            ),
        )
        .await;
        let late = self.finish_row(&row.id).await;
        Ok(Done { fix: BatchFix { state: "applied".into(), ..row }, note: warning.or(late) })
    }

    async fn apply_level(&self, ids: &str, hash: &str, note: &BatchNote) -> std::result::Result<Done, Refusal> {
        let _one_at_a_time = self.inner.edits.lock().await;
        let sids: Vec<&str> = ids.split(',').filter(|s| !s.is_empty()).collect();
        if sids.is_empty() {
            return refuse("gone", "no suggestion is named");
        }
        let mut group = Vec::new();
        for sid in &sids {
            let Ok(s) = self.inner.store.get_suggestion(sid).await else { return refuse("gone", "this suggestion is gone") };
            if s.status != SuggestionStatus::Pending {
                return refuse("stale", format!("this suggestion is {} now", s.status));
            }
            if crate::cap_tune::connector_of(&s).is_none() {
                return refuse("unsafe", "this is not a connector level");
            }
            group.push(s);
        }
        let automation = group[0].automation_id.clone();
        if group.iter().any(|s| s.automation_id != automation) {
            return refuse("unsafe", "the suggestions are not all one automation's");
        }
        let reg = self.registry();
        let Some(a) = reg.automations.get(&automation) else { return refuse("gone", "the automation is gone") };
        if let Some(why) = self.hold_reason(&automation).await {
            return refuse("unsafe", why);
        }
        let path = a.dir.join(hangar_core::layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&path);
        let raw = read_text(&path, &rel)?;
        if sha(&raw) != hash {
            return refuse("stale", format!("{rel} changed since the preview: nothing was written"));
        }
        let (lf, shape) = lf_text(&rel, &raw)?;
        let Some((edited, used)) = lower_all(&group, &lf, &rel) else {
            return refuse("stale", "the levels are not as the suggestions say any more");
        };
        if used.len() != group.len() {
            return refuse("stale", "a level is not as its suggestion says any more");
        }
        if let Err((_, why)) = fixall::level_safe(&lf, &edited) {
            return refuse("unsafe", why);
        }
        let after = in_shape(&rel, &edited, shape)?;
        // The dry run before anything live is touched, as for a definition fix.
        if let Err(why) = self.judge_level(&rel, &after) {
            return refuse("unsafe", why);
        }
        // Claim every suggestion first, as a single Change does: another decision cannot take one meanwhile.
        let mut claimed = Vec::new();
        for s in &group {
            match self.inner.store.transition_suggestion(&s.id, SuggestionStatus::Pending, SuggestionStatus::Applying, None).await {
                Ok(true) => claimed.push(s.id.clone()),
                _ => {
                    self.release_claims(&claimed).await;
                    return refuse("stale", "a suggestion was just decided");
                }
            }
        }
        let words = upper_first(&format!("lowered {}", words_of_levels(&group)));
        let row = self.journal(note, "level", &automation, &rel, words, sids.iter().map(ToString::to_string).collect(), &raw, &after);
        let problems =
            |r: &hangar_core::Registry| r.problems.iter().filter(|p| p.file == rel).map(|p| p.message.clone()).collect::<Vec<_>>();
        let written = self
            .write_journalled(row, &path, &rel, &raw, &after, |b, a| {
                let old = problems(b);
                problems(a).into_iter().find(|p| !old.contains(p)).map(|p| format!("the file would have a new problem: {p}"))
            })
            .await;
        let (row, warning) = match written {
            Ok(w) => w,
            Err(r) => {
                self.release_claims(&claimed).await;
                return Err(r);
            }
        };
        self.mark_levels_applied(&row, Some(note)).await;
        let late = self.finish_row(&row.id).await;
        Ok(Done { fix: BatchFix { state: "applied".into(), ..row }, note: warning.or(late) })
    }

    /// Give claimed suggestions back, after a fix that was not made.
    async fn release_claims(&self, ids: &[String]) {
        for id in ids {
            let _ = self.inner.store.transition_suggestion(id, SuggestionStatus::Applying, SuggestionStatus::Pending, None).await;
        }
    }

    /// The suggestions of a written level fix are applied: each is audited as the change it was, and counted.
    async fn mark_levels_applied(&self, row: &BatchFix, note: Option<&BatchNote>) {
        for sid in &row.suggestions {
            let Ok(s) = self.inner.store.get_suggestion(sid).await else { continue };
            // A fix finished at startup finds its suggestions still `applying` (or, if the stop came first, `pending`).
            let from = if s.status == SuggestionStatus::Applying { SuggestionStatus::Applying } else { SuggestionStatus::Pending };
            if !self.inner.store.transition_suggestion(sid, from, SuggestionStatus::Applied, None).await.unwrap_or(false) {
                continue;
            }
            let mut detail = json!({ "automation": s.automation_id, "facet": s.facet, "file": row.file, "from": s.from, "to": s.to, "evidence": s.evidence });
            if note.is_none() {
                detail["after_stop"] = json!(true);
            }
            self.audit("me", "definition.tuned", format!("suggestion:{sid}"), with_batch(detail, note, Some(&row.id))).await;
            self.friction_suggestion(hangar_core::friction::Kind::SuggestionAccepted, &s.facet);
            self.inner.bus.publish("suggestion", Some(sid));
        }
    }

    async fn apply_reindex(&self, pack: &str, hash: &str, note: &BatchNote) -> std::result::Result<Done, Refusal> {
        let _one_at_a_time = self.inner.edits.lock().await;
        let reg = self.registry();
        let Some(k) = reg.knowledge.get(pack) else { return refuse("gone", "the pack is gone") };
        if k.spec.sources.iter().any(hangar_core::spec::knowledge::SourceSpec::remote) {
            return refuse("unsafe", "a remote pack's Reindex stays your own click");
        }
        match self.index_state(k).await {
            Some(now) if now == hash => {}
            Some(_) => return refuse("stale", "the pack changed since the preview: nothing was indexed"),
            None => return refuse("stale", "the pack's index is not behind any more"),
        }
        let r = self.index_pack_with(pack, false, false).await?;
        if let Some(why) = r.refused.or(r.error) {
            return refuse("failed", why);
        }
        let f = BatchFix {
            id: new_id(),
            batch: note.batch.clone(),
            seq: u32::try_from(note.n).unwrap_or(u32::MAX),
            kind: "reindex".into(),
            subject: pack.to_string(),
            file: None,
            words: format!("Reindexed {pack}"),
            suggestions: vec![],
            patch: None,
            before_hash: None,
            after_hash: None,
            state: "applied".into(),
            why: None,
            applied_at: self.now(),
            reverted_at: None,
        };
        // The index is rebuilt; only the record of it can fail now, and the owner is told.
        let warning =
            self.inner.store.add_batch_fix(f.clone()).await.err().map(|e| format!("it was indexed but could not be recorded: {e}"));
        Ok(Done { fix: f, note: warning })
    }

    /// Undo a batch (or one of its fixes, `only`): each file goes back to its exact text, and only while it is as the
    /// fix left it. One changed since is kept and named; a reindex has nothing to undo.
    pub async fn undo_safe_fixes(&self, batch: &str, only: Option<&str>) -> Result<Undone> {
        let rows = self.inner.store.batch_fixes(batch).await?;
        if rows.is_empty() {
            return Err(EngineError::NotFound(format!("batch {batch}")));
        }
        if let Some(id) = only {
            if !rows.iter().any(|r| r.id == id) {
                return Err(EngineError::NotFound(format!("fix {id}")));
            }
        }
        let mut results = Vec::new();
        // Undo all leaves alone what is already undone or was refused; one fix named on its own is answered, whatever its state.
        for f in rows.iter().rev().filter(|r| r.state != "refused" && only.map_or(r.state == "applied", |id| r.id == id)) {
            let out = match f.state.as_str() {
                "applied" => self.undo_one(f).await,
                _ => Err("it is already undone".to_string()),
            };
            let (undone, why) = match out {
                Ok(note) => (true, note),
                Err(why) => (false, Some(why)),
            };
            results.push(UndoOutcome { id: f.id.clone(), words: f.words.clone(), who: f.subject.clone(), undone, why });
        }
        let undone = results.iter().filter(|r| r.undone).count();
        let kept = results.len() - undone;
        self.inner.bus.publish("health", None);
        Ok(Undone { results, undone, kept, batch: self.batch_view(batch).await?, batches: self.open_batch_views().await? })
    }

    /// Undo one fix: `Ok` with a note when there was nothing to put back, `Err` with why it was kept. The rows were read
    /// before the edits lock: what counts is the row as it is inside it, so two Undos of one fix (the batch and the row)
    /// undo it once, and only the one that flipped the record audits.
    async fn undo_one(&self, f: &BatchFix) -> std::result::Result<Option<String>, String> {
        let _one_at_a_time = self.inner.edits.lock().await;
        let now = self.inner.store.batch_fix(&f.id).await.map_err(|e| e.to_string())?.ok_or("it is gone")?;
        if now.state != "applied" {
            return Err("it is already undone".into());
        }
        match now.kind.as_str() {
            "reindex" => {
                self.flip_undone(&now).await?;
                Ok(Some("nothing to undo: reindex again to go back".into()))
            }
            _ => self.undo_file_fix(&now).await,
        }
    }

    /// Mark a fix undone; a record someone else just flipped means it was already undone, so nothing is audited twice.
    async fn flip_undone(&self, f: &BatchFix) -> std::result::Result<(), String> {
        match self.inner.store.revert_batch_fix(&f.id, self.now()).await {
            Ok(true) => Ok(()),
            Ok(false) => Err("it is already undone".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Put a file fix back (the edits lock is held). The file is written first and the record flipped after it, so a stop
    /// in between is settled when Undo is tried again (the file is then already as before). A level fix also gives its
    /// suggestions back. Only a plain file inside the home is ever written, as when the fix was made.
    async fn undo_file_fix(&self, f: &BatchFix) -> std::result::Result<Option<String>, String> {
        let (Some(file), Some(patch), Some(before_hash), Some(after_hash)) =
            (f.file.as_deref(), f.patch.as_ref(), f.before_hash.as_deref(), f.after_hash.as_deref())
        else {
            return Err("Hangar did not keep what this fix wrote, so it will not guess".into());
        };
        let root = self.layout().root();
        let path = root.join(file);
        if !hangar_core::paths::within(&path, root) {
            return Err(format!("{file} is not a plain file inside the home, so Hangar does not change it"));
        }
        let current = read_text(&path, file).map_err(|e| e.to_string())?;
        let hash = text_hash(&current);
        if hash == after_hash {
            let text = restore(&current, patch, before_hash, after_hash).map_err(|e| format!("{file}: {e}, so it was kept as it is"))?;
            write_atomic(&path, &text, &current).map_err(|e| file_error(file, e).to_string())?;
            self.reload();
        } else if hash == before_hash {
            // Put back already (by hand, or by an Undo a stop interrupted): only the record is settled.
        } else if f.kind == "level" && self.levels_undone_elsewhere(f).await {
            // Its suggestions were undone from their own cards and the file moved on since: nothing of this fix is left.
            self.flip_undone(f).await?;
            return Ok(Some("already undone from its own card".into()));
        } else {
            return Err(format!("{file} changed since the fix, so it was kept as it is"));
        }
        self.flip_undone(f).await?;
        if f.kind == "level" {
            self.mark_levels_undone(f).await;
        } else {
            self.audit(
                "me",
                "definition.fix_undone",
                format!("file:{file}"),
                json!({ "file": file, "fixes": [lower_first(&f.words)], "batch": f.batch }),
            )
            .await;
        }
        Ok(None)
    }

    /// Whether every suggestion of a level fix is no longer `applied` (it was undone from its own card).
    async fn levels_undone_elsewhere(&self, f: &BatchFix) -> bool {
        for sid in &f.suggestions {
            match self.inner.store.get_suggestion(sid).await {
                Ok(s) if s.status == SuggestionStatus::Applied => return false,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        true
    }

    /// The suggestions of a level fix that was put back are undone, each audited as an undo.
    async fn mark_levels_undone(&self, f: &BatchFix) {
        for sid in &f.suggestions {
            let Ok(s) = self.inner.store.get_suggestion(sid).await else { continue };
            let moved = self
                .inner
                .store
                .transition_suggestion(sid, SuggestionStatus::Applied, SuggestionStatus::Undone, Some("Undone by you.".into()))
                .await
                .unwrap_or(false);
            if !moved {
                continue;
            }
            self.audit(
                "me",
                "definition.untuned",
                format!("suggestion:{sid}"),
                json!({ "file": f.file, "from": s.to, "to": s.from, "automation": s.automation_id, "facet": s.facet }),
            )
            .await;
            self.friction_suggestion(hangar_core::friction::Kind::SuggestionReverted, &s.facet);
            self.inner.bus.publish("suggestion", Some(sid));
        }
    }

    /// At startup: a fix whose journal row still says `pending` was caught by a stop. A file at the text the fix left:
    /// the fix took effect, so it is finished and audited (marked as finished at startup). Any other file: nothing of the
    /// fix is in it, so the row goes (what the file holds is the owner's). Returns how many rows were settled.
    pub async fn settle_pending_batch_fixes(&self) -> usize {
        self.settle_pending_batch_fixes_older_than(SETTLE_GRACE).await
    }

    /// [`Engine::settle_pending_batch_fixes`] for rows older than `grace`: a row a moment old may belong to a fix another
    /// process on this home is writing right now, so a start does not settle it from under that process.
    pub async fn settle_pending_batch_fixes_older_than(&self, grace: std::time::Duration) -> usize {
        let Ok(rows) = self.inner.store.pending_batch_fixes().await else { return 0 };
        let cutoff = self.now() - chrono::Duration::from_std(grace).unwrap_or_default();
        let mut settled = 0;
        for f in rows.into_iter().filter(|f| f.applied_at <= cutoff) {
            let at =
                f.file.as_deref().and_then(|file| std::fs::read_to_string(self.layout().root().join(file)).ok()).map(|t| text_hash(&t));
            if at.is_some() && at == f.after_hash {
                if f.kind == "level" {
                    self.mark_levels_applied(&f, None).await;
                } else {
                    let file = f.file.clone().unwrap_or_default();
                    self.audit(
                        "me",
                        "definition.fixed",
                        format!("file:{file}"),
                        with_batch(json!({ "file": file, "source": "hangar", "fixes": [lower_first(&f.words)], "access": false, "after_stop": true }), None, Some(&f.id)),
                    )
                    .await;
                }
                let _ = self.inner.store.move_batch_fix(&f.id, "pending", "applied").await;
            } else {
                let _ = self.inner.store.drop_pending_batch_fix(&f.id).await;
            }
            settled += 1;
        }
        if settled > 0 {
            self.reload();
        }
        settled
    }
}

/// Lower every suggested level in `lf` one after the other; the text then, and the suggestions that applied.
fn lower_all(group: &[hangar_core::tune::Suggestion], lf: &str, rel: &str) -> Option<(String, Vec<hangar_core::tune::Suggestion>)> {
    let mut edited = lf.to_string();
    let mut used = Vec::new();
    for s in group {
        let connector = crate::cap_tune::connector_of(s)?;
        if let Ok(next) = crate::cap_tune::rewrite(connector, &edited, &s.from, &s.to, rel) {
            edited = next;
            used.push(s.clone());
        }
    }
    (!used.is_empty()).then_some((edited, used))
}

/// "github from write to read, slack from draft to read".
fn words_of_levels(used: &[hangar_core::tune::Suggestion]) -> String {
    used.iter()
        .map(|s| format!("{} from {} to {}", crate::cap_tune::connector_of(s).unwrap_or_default(), s.from, s.to))
        .collect::<Vec<_>>()
        .join(", then ")
}

#[cfg(test)]
mod tests;
