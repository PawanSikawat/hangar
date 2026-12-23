//! Fix all safe (#74): every fix Hangar can make without a model and that can never widen, shown together and applied
//! on one confirm.
//!
//! - **What is offered** is worked out from the files and the store on every call, never remembered: Hangar's own
//!   definition fixes that touch wording only, a connector level lowered to what its runs used, a local knowledge pack
//!   whose index is behind. Everything else is named apart with why (`hangar_core::fixall`).
//! - **Applying** is per fix, never all-or-nothing: each fix takes the edits lock, checks the hash of the file the owner
//!   previewed inside it, proves the fix safe again on the file as it is, writes atomically, reloads, and puts the file
//!   back if it would not load. A fix that fails any of that writes nothing, is named with why, and the others go on.
//!   Two fixes in one file are one chained fix.
//! - **Undo** puts each file back to its exact text, only while it is as the fix left it; one changed since is kept and
//!   named. A reindex has nothing to undo: indexing again is the way back.
//! - Every fix keeps its own audit entry (the existing kinds, with the batch it was one of) and History row; the batch
//!   adds one `health.fix_all` entry holding counts only.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use hangar_core::change::file_diff;
use hangar_core::deffix::{self, FileKind};
use hangar_core::fixall::{self, Left};
use hangar_core::model::new_id;
use hangar_core::tune::SuggestionStatus;
use hangar_store::BatchFix;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::definitions::{file_error, read_lf, write_atomic};
use crate::fix::{chain, put_back_reason, sha};
use crate::{Engine, EngineError, Result};

/// Files larger than this are never fixed in a batch (Fix… still works on them, one at a time).
const MAX_BYTES: u64 = 128 * 1024;
/// The most fixes one confirm may carry.
pub const MAX_PICKS: usize = 200;

/// Which batch a fix was one of, for its audit entry.
#[derive(Debug, Clone)]
pub(crate) struct BatchNote {
    pub batch: String,
    /// Its place in the batch, from 1.
    pub n: usize,
    pub of: usize,
}

/// `detail` with the batch an entry was one of, when it was one.
pub(crate) fn with_batch(mut detail: Value, note: Option<&BatchNote>) -> Value {
    if let (Some(n), Some(o)) = (note, detail.as_object_mut()) {
        o.insert("batch".into(), json!(n.batch));
        o.insert("batch_n".into(), json!(n.n));
        o.insert("batch_of".into(), json!(n.of));
    }
    detail
}

/// One fix Fix all safe would make.
#[derive(Debug, Clone, Serialize)]
pub struct SafeFix {
    /// `definition:<file>`, `level:<suggestion id>` or `reindex:<pack>`.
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
    /// The automation did not load, so it has not been running: applying makes it live on its trigger again.
    pub goes_live: bool,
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
    /// The newest batch that still has something to undo.
    pub last: Option<BatchView>,
}

/// One applied fix, as the result shows it.
#[derive(Debug, Clone, Serialize)]
pub struct BatchRow {
    pub id: String,
    pub kind: String,
    pub who: String,
    pub words: String,
    pub file: Option<String>,
    /// `applied` or `reverted`.
    pub state: String,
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
    pub why: Option<String>,
}

/// What an apply did.
#[derive(Debug, Clone, Serialize)]
pub struct Applied {
    pub batch: String,
    pub results: Vec<Outcome>,
    pub applied: usize,
    pub refused: usize,
    pub left_out: usize,
    pub last: Option<BatchView>,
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
    pub last: Option<BatchView>,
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
    let w = done.iter().map(|f| f.what.clone()).collect::<Vec<_>>().join(", then ");
    let mut c = w.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or(w)
}

/// `words` read in the middle of a sentence ("Fix undone: quote the value …").
fn lower_first(words: &str) -> String {
    let mut c = words.chars();
    c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn read_text(path: &std::path::Path, rel: &str) -> Result<String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| file_error(rel, e))?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(EngineError::Invalid(format!("{rel} is not a plain file of a size Hangar fixes in a batch")));
    }
    std::fs::read_to_string(path).map_err(|e| file_error(rel, e))
}

impl Engine {
    async fn is_held(&self, automation: &str) -> bool {
        self.inner.store.trigger_state(automation).await.ok().is_some_and(|s| s.tripped_by.is_some())
    }

    /// The home-relative file's automation, when it belongs to one.
    fn automation_of_file(file: &str) -> Option<String> {
        hangar_core::history::file_owner(file).and_then(|e| e.strip_prefix("automation:").map(str::to_string))
    }

    /// Every fix Fix all safe would make now, and what stays out.
    pub async fn safe_fixes(&self) -> Result<SafeFixes> {
        let (mut fixes, mut left) = (Vec::new(), Vec::new());
        self.definition_candidates(&mut fixes, &mut left).await;
        self.level_candidates(&mut fixes, &mut left).await?;
        self.reindex_candidates(&mut fixes, &mut left).await;
        self.knowledge_notes(&mut left);
        Ok(SafeFixes { fixes, left_out: left, last: self.last_batch().await? })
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
            if let Some(a) = Self::automation_of_file(&p.file).filter(|_| kind == FileKind::Automation) {
                if self.is_held(&a).await {
                    left.push(left_out(
                        what,
                        Left::Held,
                        format!("{a} is held after a possible prompt injection: nothing is changed on it."),
                        None,
                    ));
                    continue;
                }
            }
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
            let (old_l, new_l) = (deffix::lines(&text), deffix::lines(&fixed));
            let mut diff = Vec::new();
            for f in &done {
                diff.push(["@".to_string(), format!("line {}", f.line)]);
                diff.push(["-".to_string(), f.before.clone()]);
                diff.push(["+".to_string(), f.after.clone()]);
            }
            let n = (0..old_l.len()).filter(|&i| old_l[i] != new_l[i]).count();
            let live = kind == FileKind::Automation;
            fixes.push(SafeFix {
                id: format!("definition:{}", p.file),
                kind: "definition",
                who: who.clone(),
                file: Some(p.file.clone()),
                words: fix_words(&done),
                reason: format!(
                    "Hangar's own fix makes the file load. It changes {n} line{} of wording and nothing a run may do.{}",
                    if n == 1 { "" } else { "s" },
                    if live {
                        format!(" {who} has not been running while its file did not load: it runs again on its trigger.")
                    } else {
                        String::new()
                    }
                ),
                diff,
                proof: "wording only".into(),
                goes_live: live,
                hash: sha(&text),
            });
        }
    }

    async fn level_candidates(&self, fixes: &mut Vec<SafeFix>, left: &mut Vec<LeftOut>) -> Result<()> {
        let pending = self.suggestions(None, &[SuggestionStatus::Pending]).await?;
        for v in pending {
            let s = v.suggestion;
            let Some(connector) = crate::cap_tune::connector_of(&s).map(str::to_string) else { continue };
            let reg = self.registry();
            let Some(a) = reg.automations.get(&s.automation_id) else { continue };
            let path = a.dir.join(hangar_core::layout::AUTOMATION_FILE);
            let rel = self.layout().relative(&path);
            let what = format!("Lower {connector} on {} from {} to {}", a.spec.name, s.from, s.to);
            // A held automation's suggestions are judged stale before they get here (`suggestions`), so none is listed.
            let Ok(original) = read_lf(&path, &rel) else { continue };
            let Ok(edited) = crate::cap_tune::rewrite(&connector, &original, &s.from, &s.to, &rel) else { continue };
            if let Err((kind, why)) = fixall::level_safe(&original, &edited) {
                left.push(left_out(what, kind, why, None));
                continue;
            }
            fixes.push(SafeFix {
                id: format!("level:{}", s.id),
                kind: "level",
                who: s.automation_id.clone(),
                file: Some(rel.clone()),
                words: format!("Lower {connector} from {} to {}", s.from, s.to),
                reason: format!(
                    "Its runs never used more than {} of {connector} ({} runs looked at). One step down; nothing else in the file changes.",
                    s.to, s.runs
                ),
                diff: file_diff(&rel, Some(&original), &edited),
                proof: format!("narrowing: connector level {} → {}", s.from, s.to),
                goes_live: false,
                hash: sha(&original),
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
                goes_live: false,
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

    /// The newest batch that still has something to undo, with each fix's state.
    pub async fn last_batch(&self) -> Result<Option<BatchView>> {
        let Some(id) = self.inner.store.last_open_batch().await? else { return Ok(None) };
        self.batch_view(&id).await.map(Some)
    }

    async fn batch_view(&self, batch: &str) -> Result<BatchView> {
        let rows = self.inner.store.batch_fixes(batch).await?;
        let at = rows.first().map_or_else(|| self.now(), |r| r.applied_at);
        let fixes = rows
            .into_iter()
            .map(|r| BatchRow { id: r.id, kind: r.kind, who: r.subject, words: r.words, file: r.file, state: r.state })
            .collect();
        Ok(BatchView { batch: batch.to_string(), at, fixes })
    }

    /// The preview the owner is about to confirm: the same list, and the opening counted for the friction log.
    pub async fn safe_fixes_preview(&self) -> Result<SafeFixes> {
        self.friction_step(hangar_core::friction::Kind::FixAllOpened, None);
        self.safe_fixes().await
    }

    /// Apply the fixes the owner confirmed (`picks`: what they saw), one at a time. Nothing is applied that is not
    /// proved safe again on the file as it is now; a fix that is stale or would not load writes nothing and is named.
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
                Ok(f) => {
                    applied += 1;
                    results.push(Outcome {
                        id: p.id.clone(),
                        fix: Some(f.id),
                        words: f.words,
                        who: f.subject,
                        applied: true,
                        refusal: None,
                        why: None,
                    });
                }
                Err(r) => {
                    let (words, who) = match kind {
                        "definition" => (format!("Fix {rest}"), who_of(rest)),
                        "level" => {
                            let who = self.inner.store.get_suggestion(rest).await.map(|s| s.automation_id).unwrap_or_default();
                            ("Lower a connector level".to_string(), who)
                        }
                        "reindex" => (format!("Reindex {rest}"), rest.to_string()),
                        _ => (p.id.clone(), String::new()),
                    };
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
        Ok(Applied { batch, results, applied, refused, left_out, last: self.last_batch().await? })
    }

    async fn record(&self, note: &BatchNote, f: BatchFix) -> std::result::Result<BatchFix, Refusal> {
        let f = BatchFix { batch: note.batch.clone(), seq: u32::try_from(note.n).unwrap_or(u32::MAX), ..f };
        self.inner.store.add_batch_fix(f.clone()).await.map_err(|e| Refusal { kind: "failed", why: e.to_string() })?;
        Ok(f)
    }

    async fn apply_definition(&self, file: &str, hash: &str, note: &BatchNote) -> std::result::Result<BatchFix, Refusal> {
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
        if let Some(a) = Self::automation_of_file(file).filter(|_| kind == FileKind::Automation) {
            if self.is_held(&a).await {
                return refuse("unsafe", format!("{a} is held: nothing is changed on it"));
            }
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
        let before = self.registry();
        write_atomic(&path, &fixed, &text).map_err(|e| file_error(file, e))?;
        let after = self.reload();
        // Unlike Fix… (which keeps a fix that leaves another problem), a batch keeps only a file that loads whole.
        let still =
            || after.problems.iter().find(|q| q.file == file).map(|q| format!("the file would still have a problem: {}", q.message));
        if let Some(why) = put_back_reason(kind, file, &key, &before, &after).or_else(still) {
            write_atomic(&path, &text, &fixed).map_err(|e| file_error(file, e))?;
            self.reload();
            return refuse("no_load", format!("{file} was put back: {why}. Nothing was changed."));
        }
        let words = done.iter().map(|f| f.what.clone()).collect::<Vec<_>>();
        let shown = fix_words(&done);
        let (old_l, new_l) = (deffix::lines(&text), deffix::lines(&fixed));
        let lines = (0..old_l.len()).filter(|&i| old_l[i] != new_l[i]).count();
        self.audit(
            "me",
            "definition.fixed",
            format!("file:{file}"),
            with_batch(
                json!({ "file": file, "problem": p.message, "source": "hangar", "fixes": words, "lines": lines, "access": false }),
                Some(note),
            ),
        )
        .await;
        let f = BatchFix {
            id: new_id(),
            batch: String::new(),
            seq: 0,
            kind: "definition".into(),
            subject: who_of(file),
            file: Some(file.to_string()),
            words: shown,
            suggestion_id: None,
            before: Some(text),
            after: Some(fixed),
            after_hash: None,
            state: "applied".into(),
            applied_at: self.now(),
            reverted_at: None,
        };
        self.record(note, f).await
    }

    async fn apply_level(&self, suggestion: &str, hash: &str, note: &BatchNote) -> std::result::Result<BatchFix, Refusal> {
        let _one_at_a_time = self.inner.edits.lock().await;
        let s = self
            .inner
            .store
            .get_suggestion(suggestion)
            .await
            .map_err(|_| Refusal { kind: "gone", why: "this suggestion is gone".into() })?;
        if s.status != SuggestionStatus::Pending {
            return refuse("stale", format!("this suggestion is {} now", s.status));
        }
        let Some(connector) = crate::cap_tune::connector_of(&s).map(str::to_string) else {
            return refuse("unsafe", "this is not a connector level");
        };
        let reg = self.registry();
        let Some(a) = reg.automations.get(&s.automation_id) else { return refuse("gone", "the automation is gone") };
        if self.is_held(&s.automation_id).await {
            return refuse("unsafe", format!("{} is held: nothing is changed on it", a.spec.name));
        }
        let path = a.dir.join(hangar_core::layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&path);
        let original = read_lf(&path, &rel)?;
        if sha(&original) != hash {
            return refuse("stale", format!("{rel} changed since the preview: nothing was written"));
        }
        let edited = crate::cap_tune::rewrite(&connector, &original, &s.from, &s.to, &rel)?;
        if let Err((_, why)) = fixall::level_safe(&original, &edited) {
            return refuse("unsafe", why);
        }
        self.apply_suggestion_in(suggestion, Some(&sha(&original)), false, Some(note)).await.map_err(|e| match e {
            EngineError::Invalid(m) if m.contains("would not load") => Refusal { kind: "no_load", why: m },
            e => Refusal::from(e),
        })?;
        let after = read_lf(&path, &rel)?;
        let f = BatchFix {
            id: new_id(),
            batch: String::new(),
            seq: 0,
            kind: "level".into(),
            subject: s.automation_id.clone(),
            file: Some(rel),
            words: format!("Lowered {connector} from {} to {}", s.from, s.to),
            suggestion_id: Some(s.id.clone()),
            before: None,
            after: None,
            after_hash: Some(sha(&after)),
            state: "applied".into(),
            applied_at: self.now(),
            reverted_at: None,
        };
        self.record(note, f).await
    }

    async fn apply_reindex(&self, pack: &str, hash: &str, note: &BatchNote) -> std::result::Result<BatchFix, Refusal> {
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
            batch: String::new(),
            seq: 0,
            kind: "reindex".into(),
            subject: pack.to_string(),
            file: None,
            words: format!("Reindexed {pack}"),
            suggestion_id: None,
            before: None,
            after: None,
            after_hash: None,
            state: "applied".into(),
            applied_at: self.now(),
            reverted_at: None,
        };
        self.record(note, f).await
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
        for f in rows.iter().rev().filter(|r| only.is_none_or(|id| r.id == id)) {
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
        Ok(Undone { results, undone, kept, last: self.last_batch().await? })
    }

    /// Undo one fix: `Ok` with a note when there was nothing to put back, `Err` with why it was kept.
    async fn undo_one(&self, f: &BatchFix) -> std::result::Result<Option<String>, String> {
        match f.kind.as_str() {
            "reindex" => {
                self.inner.store.revert_batch_fix(&f.id, self.now()).await.map_err(|e| e.to_string())?;
                Ok(Some("nothing to undo: reindex again to go back".into()))
            }
            "level" => self.undo_level(f).await.map(|()| None),
            _ => self.undo_definition(f).await.map(|()| None),
        }
    }

    async fn undo_definition(&self, f: &BatchFix) -> std::result::Result<(), String> {
        let _one_at_a_time = self.inner.edits.lock().await;
        let (Some(file), Some(before), Some(after)) = (f.file.as_deref(), f.before.as_deref(), f.after.as_deref()) else {
            return Err("Hangar did not keep the text of this fix, so it will not guess".into());
        };
        let path = self.layout().root().join(file);
        let current = read_text(&path, file).map_err(|e| e.to_string())?;
        if current == before {
            // Put back already, by hand: only the record is settled.
            self.inner.store.revert_batch_fix(&f.id, self.now()).await.map_err(|e| e.to_string())?;
            return Ok(());
        }
        if current != after {
            return Err(format!("{file} changed since the fix, so it was kept as it is"));
        }
        write_atomic(&path, before, after).map_err(|e| file_error(file, e).to_string())?;
        self.reload();
        if self.inner.store.revert_batch_fix(&f.id, self.now()).await.map_err(|e| e.to_string())? {
            self.audit(
                "me",
                "definition.fix_undone",
                format!("file:{file}"),
                json!({ "file": file, "fixes": [lower_first(&f.words)], "batch": f.batch }),
            )
            .await;
        }
        Ok(())
    }

    async fn undo_level(&self, f: &BatchFix) -> std::result::Result<(), String> {
        let _one_at_a_time = self.inner.edits.lock().await;
        let (Some(file), Some(sid), Some(after_hash)) = (f.file.as_deref(), f.suggestion_id.as_deref(), f.after_hash.as_deref()) else {
            return Err("Hangar did not keep what this fix wrote, so it will not guess".into());
        };
        let path = self.layout().root().join(file);
        let current = read_lf(&path, file).map_err(|e| e.to_string())?;
        if sha(&current) != after_hash {
            return Err(format!("{file} changed since the fix, so it was kept as it is"));
        }
        self.undo_suggestion_in(sid, true).await.map_err(|e| e.to_string())?;
        self.inner.store.revert_batch_fix(&f.id, self.now()).await.map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
