//! Edits to definition files made from the app: tags on automations, skills,
//! guidelines and knowledge packs; an automation's AI tool; and the AI tool
//! settings in `hangar.yaml`.
//!
//! Definitions are hand-written files and stay the source of truth, so an edit
//! changes only the part being edited (see `hangar_core::tag_edit`), is written
//! atomically, and is undone if the file would no longer load.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hangar_core::endings;
use hangar_core::enums::Agent;
use hangar_core::layout;
use hangar_core::registry::{Automation, Registry};
use hangar_core::spec::Doc;
use hangar_core::spec::automation::ExecutorSpec;
use hangar_core::spec::settings::AgentSettings;
use hangar_core::tag_edit::{
    add_capability, clean_tags, line_diff, set_front_matter_tags, set_nested_key, set_top_entry, set_yaml_tags, top_entry, unset_nested_key,
};
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// A definition that carries tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagTarget {
    Automation(String),
    /// A skill: global, or local to `automation`.
    Skill {
        id: String,
        automation: Option<String>,
    },
    /// A guideline: global, or local to `automation`.
    Guideline {
        id: String,
        automation: Option<String>,
    },
    Knowledge(String),
}

impl TagTarget {
    /// Every definition that carries tags and a description.
    pub fn all(reg: &Registry) -> Vec<TagTarget> {
        let mut out: Vec<TagTarget> = reg.automations.keys().map(|id| TagTarget::Automation(id.clone())).collect();
        out.extend(reg.skills.keys().map(|id| TagTarget::Skill { id: id.clone(), automation: None }));
        out.extend(reg.guidelines.keys().map(|id| TagTarget::Guideline { id: id.clone(), automation: None }));
        for a in reg.automations.values() {
            out.extend(a.local_skills.keys().map(|id| TagTarget::Skill { id: id.clone(), automation: Some(a.id.clone()) }));
            out.extend(a.local_guidelines.keys().map(|id| TagTarget::Guideline { id: id.clone(), automation: Some(a.id.clone()) }));
        }
        out.extend(reg.knowledge.keys().map(|id| TagTarget::Knowledge(id.clone())));
        out
    }

    /// `automation`, `skill`, `guideline` or `knowledge`.
    pub fn kind(&self) -> &'static str {
        match self {
            TagTarget::Automation(_) => "automation",
            TagTarget::Skill { .. } => "skill",
            TagTarget::Guideline { .. } => "guideline",
            TagTarget::Knowledge(_) => "knowledge",
        }
    }

    /// A stable key: `kind:id`, or `kind:id@automation` for a local document.
    pub fn key(&self) -> String {
        match self {
            TagTarget::Skill { automation: Some(a), .. } | TagTarget::Guideline { automation: Some(a), .. } => {
                format!("{}@{a}", self.subject())
            }
            _ => self.subject(),
        }
    }

    /// The audit-log subject, `kind:id`.
    fn subject(&self) -> String {
        match self {
            TagTarget::Automation(id) => format!("automation:{id}"),
            TagTarget::Skill { id, .. } => format!("skill:{id}"),
            TagTarget::Guideline { id, .. } => format!("guideline:{id}"),
            TagTarget::Knowledge(id) => format!("knowledge:{id}"),
        }
    }

    /// The file holding the definition, and whether its tags live in front matter.
    pub(crate) fn file(&self, reg: &Registry) -> Result<(PathBuf, bool)> {
        let found = match self {
            TagTarget::Automation(id) => reg.automations.get(id).map(|a| (a.dir.join(layout::AUTOMATION_FILE), false)),
            TagTarget::Skill { id, automation } => {
                find_doc(reg, &reg.skills, |a| &a.local_skills, id, automation.as_deref()).map(|d| (d.path.clone(), true))
            }
            TagTarget::Guideline { id, automation } => {
                find_doc(reg, &reg.guidelines, |a| &a.local_guidelines, id, automation.as_deref()).map(|d| (d.path.clone(), true))
            }
            TagTarget::Knowledge(id) => reg.knowledge.get(id).map(|k| (k.dir.join(layout::KNOWLEDGE_FILE), false)),
        };
        found.ok_or_else(|| EngineError::NotFound(self.subject().replace(':', " ")))
    }
}

/// A global document, or the one local to `owner`.
fn find_doc<'a>(
    reg: &'a Registry,
    global: &'a BTreeMap<String, Doc>,
    local: fn(&Automation) -> &BTreeMap<String, Doc>,
    id: &str,
    owner: Option<&str>,
) -> Option<&'a Doc> {
    match owner {
        Some(a) => reg.automations.get(a).and_then(|a| local(a).get(id)),
        None => global.get(id),
    }
}

/// Write `text` to `path` through a new temporary file, so a crash never
/// leaves half a definition behind, but only if the file still holds
/// `expected` (the owner may have saved it in an editor meanwhile). A
/// symlinked definition is written where it points, with its permissions.
/// A definition file that could not be written: a conflict when it changed
/// on disk meanwhile (an edit outside Hangar), else an I/O error.
pub(crate) fn file_error(rel: &str, e: std::io::Error) -> EngineError {
    if e.kind() == std::io::ErrorKind::ResourceBusy {
        EngineError::Conflict(format!("{rel}: {e}"))
    } else {
        EngineError::Io(format!("{rel}: {e}"))
    }
}

pub(crate) fn write_atomic(path: &Path, text: &str, expected: &str) -> std::io::Result<()> {
    write_atomic_via(path, text, expected, |step| {
        #[cfg(test)]
        ON_STEP.with(|h| h.borrow_mut().as_mut().map(|f| f(step)));
        #[cfg(not(test))]
        let _ = step;
    })
}

// A test's hand on every `write_atomic` of its own thread, to save a file at a given moment of the Nth write.
#[cfg(test)]
pub(crate) type OnStep = std::cell::RefCell<Option<Box<dyn FnMut(Step)>>>;
#[cfg(test)]
thread_local! {
    pub(crate) static ON_STEP: OnStep = const { std::cell::RefCell::new(None) };
}

/// Where [`write_atomic_via`] is, for a test to save a file at exactly that moment.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Step {
    /// The new text is written and synced; the file on disk is about to be checked.
    Written,
    /// The file on disk was checked; the swap is next.
    Checked,
    /// The two names were exchanged; what was displaced, now under the temporary name, is about to be read.
    Displaced,
}

fn write_atomic_via(path: &Path, text: &str, expected: &str, mut at: impl FnMut(Step)) -> std::io::Result<()> {
    use std::io::Write as _;
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("definition");
    let tmp = target.with_file_name(format!(".{name}.{}{}", hangar_core::model::new_id(), hangar_core::registry::ATOMIC_TMP_SUFFIX));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = f.write_all(text.as_bytes()).and_then(|()| f.sync_all());
    if let Ok(meta) = std::fs::metadata(&target) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    let written_failed = written.is_err();
    let result = match written {
        Err(e) => Err(e),
        Ok(()) => swap_in(&target, &tmp, text, expected, true, &mut at),
    };
    // The temporary goes only when it holds what Hangar wrote (or nothing): when a failed swap left something else
    // under it, that is the owner's save and it stays.
    if result.is_ok() || written_failed || std::fs::read_to_string(&tmp).map_or(true, |left| left == text) {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn changed_meanwhile() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::ResourceBusy, "the file changed on disk meanwhile; nothing was written")
}

/// Replace `target` by `tmp` only if `target` holds `expected`, checked at the swap and not before the slow write.
/// The file is read and compared, then `tmp` and `target` are exchanged in one step (`exchange`: `renameat2`
/// `RENAME_EXCHANGE` on Linux, `RENAME_SWAP` on macOS), and what was displaced, now under `tmp`, is read again: a save
/// that landed in between (in place, or by an editor's rename, or by another Hangar process) is put back and the
/// write refused. Where the filesystem cannot exchange (or `exchange` is false) the swap is a compare then a plain
/// rename, so a save in that window of microseconds is lost; no hard link is needed either way. A file that does not
/// exist yet is made only if still absent.
fn swap_in(target: &Path, tmp: &Path, text: &str, expected: &str, exchange: bool, at: &mut impl FnMut(Step)) -> std::io::Result<()> {
    at(Step::Written);
    match std::fs::read_to_string(target) {
        Ok(now) if now == expected => {}
        Ok(_) => return Err(changed_meanwhile()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if !expected.is_empty() {
                return Err(changed_meanwhile());
            }
            return std::fs::hard_link(tmp, target)
                .map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { changed_meanwhile() } else { e });
        }
        Err(e) => return Err(e),
    }
    at(Step::Checked);
    if exchange {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        match renameat_with(CWD, tmp, CWD, target, RenameFlags::EXCHANGE) {
            Ok(()) => {
                at(Step::Displaced);
                if std::fs::read_to_string(tmp).is_ok_and(|displaced| displaced == expected) {
                    return Ok(());
                }
                return Err(put_back(target, tmp, text, exchange_names));
            }
            Err(e) if e == rustix::io::Errno::NOENT => return Err(changed_meanwhile()),
            Err(e)
                if [rustix::io::Errno::NOSYS, rustix::io::Errno::INVAL, rustix::io::Errno::NOTSUP, rustix::io::Errno::OPNOTSUPP]
                    .contains(&e) => {}
            Err(e) => return Err(e.into()),
        }
    }
    std::fs::rename(tmp, target)
}

fn exchange_names(a: &Path, b: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE)?)
}

/// What was displaced is not what was checked (a save landed between the check and the exchange): put it back, and
/// never lose a save of the owner's. The put-back is itself an exchange, so what sits under `tmp` afterwards is whatever
/// was at `target` just before it: Hangar's `text` as a rule, but a newer save if the owner saved meanwhile. In that case
/// the newer save is exchanged back to `target` and the older one is kept beside it, named in the error. If the put-back
/// fails, the displaced save is kept under a visible name and the error says so (the owner's save is never deleted; the
/// target then holds Hangar's text and the owner's work is in the kept file).
fn put_back(target: &Path, tmp: &Path, text: &str, exchange: impl Fn(&Path, &Path) -> std::io::Result<()>) -> std::io::Error {
    if let Err(e) = exchange(tmp, target) {
        return kept_error(target, tmp, &format!("it could not be put back ({e})"));
    }
    if std::fs::read_to_string(tmp).is_ok_and(|left| left == text) {
        return changed_meanwhile();
    }
    // A newer save was at the target and now sits under `tmp`: it must be the one at the target.
    match exchange(tmp, target) {
        Ok(()) => kept_error(target, tmp, "a second save landed while it was put back"),
        Err(e) => kept_error(target, tmp, &format!("a newer save is held there, it could not be put back ({e})")),
    }
}

/// Move what is under `tmp` to a visible name beside `target` and say where it is. If it cannot be moved, it stays where it is.
fn kept_error(target: &Path, tmp: &Path, why: &str) -> std::io::Error {
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("definition");
    let kept = target.with_file_name(format!("{name}.hangar-kept-{}", hangar_core::model::new_id()));
    let at = if std::fs::rename(tmp, &kept).is_ok() { kept } else { tmp.to_path_buf() };
    let shown = at.file_name().and_then(|n| n.to_str()).unwrap_or("a file beside it").to_string();
    std::io::Error::new(
        std::io::ErrorKind::ResourceBusy,
        format!("the file changed on disk meanwhile; nothing was written, and your save is kept as {shown} ({why})"),
    )
}

/// Write a file that must not exist yet, atomically: the text goes to a
/// temporary name in the same folder, is synced, then renamed into place, so
/// a full disk or a kill leaves no partial definition (#40 X1-F06). The
/// temporary is removed on any error.
pub(crate) fn write_new_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    write_new_via(path, |f| {
        use std::io::Write as _;
        f.write_all(text.as_bytes())
    })
}

/// [`write_new_atomic`] with the file's mode given (an executable is made so before it is published).
pub(crate) fn write_new_atomic_mode(path: &Path, text: &str, mode: Option<u32>) -> std::io::Result<()> {
    write_new_via_mode(path, mode, |f| {
        use std::io::Write as _;
        f.write_all(text.as_bytes())
    })
}

/// [`write_new_atomic`] with the writing step given, so a test can fail it.
fn write_new_via(path: &Path, write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>) -> std::io::Result<()> {
    write_new_via_mode(path, None, write)
}

fn write_new_via_mode(
    path: &Path,
    mode: Option<u32>,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if path.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "the file already exists"));
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("definition");
    let tmp = path.with_file_name(format!(".{name}.{}{}", hangar_core::model::new_id(), hangar_core::registry::ATOMIC_TMP_SUFFIX));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    if let Some(m) = mode {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(m);
    }
    let mut f = opts.open(&tmp)?;
    if let Some(m) = mode {
        // The process's umask may have taken a bit off the mode the file was made with.
        use std::os::unix::fs::PermissionsExt as _;
        if let Err(e) = f.set_permissions(std::fs::Permissions::from_mode(m)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    // Published by a hard link, which fails if the name is taken: unlike a
    // rename, it never replaces a file that appeared since the check above.
    let done = write(&mut f).and_then(|()| f.sync_all()).and_then(|()| std::fs::hard_link(&tmp, path));
    let _ = std::fs::remove_file(&tmp);
    done
}

/// What a one-click fix adds to an automation's capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantKind {
    /// A program, to `capabilities.tools`.
    Tool,
    /// A host, to `capabilities.network`.
    Host,
}

/// A YAML scalar, quoted when it is not a plain word.
fn scalar(v: &str) -> String {
    if !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '~')) {
        v.to_string()
    } else {
        hangar_core::yaml::quote(v)
    }
}

/// `{ a: x, b: y }` from the pairs that have a value.
fn flow(pairs: &[(&str, Option<String>)]) -> String {
    let parts: Vec<String> = pairs.iter().filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}: {v}"))).collect();
    format!("{{ {} }}", parts.join(", "))
}

/// The `executor:` line for an AI tool.
fn executor_entry(spec: &ExecutorSpec) -> String {
    let budget = match spec {
        ExecutorSpec::Claude { max_budget_usd, .. } => max_budget_usd.map(|b| b.to_string()),
        _ => None,
    };
    format!(
        "executor: {}",
        flow(&[
            ("type", Some(spec.kind().to_string())),
            ("model", spec.model().map(scalar)),
            ("effort", spec.effort().map(scalar)),
            ("max_budget_usd", budget),
        ])
    )
}

/// The `agents:` entry of `hangar.yaml`, or `None` when nothing is set.
fn agents_entry(agents: &BTreeMap<Agent, AgentSettings>) -> Option<String> {
    let lines: Vec<String> = agents
        .iter()
        .filter(|(_, a)| a.binary.is_some() || a.model.is_some() || a.effort.is_some() || a.auto_verify.is_some())
        .map(|(id, a)| {
            format!(
                "  {id}: {}",
                flow(&[
                    ("binary", a.binary.as_deref().map(scalar)),
                    ("model", a.model.as_deref().map(scalar)),
                    ("effort", a.effort.as_deref().map(scalar)),
                    ("auto_verify", a.auto_verify.map(|b| b.to_string())),
                ])
            )
        })
        .collect();
    (!lines.is_empty()).then(|| format!("agents:\n{}", lines.join("\n")))
}

/// `hangar.yaml`'s text with one tool's default `model` and `effort` set (or, with `None`, removed), changing only
/// those keys: the other tools' lines, the tool's other keys and every comment stay as written. A block that cannot be
/// edited in place (written as one flow mapping, or with anchors) is rebuilt from `text`'s own `agents:` entry, never
/// from the registry, which may be older than the file (#88 A03-F005).
fn agent_defaults_text(text: &str, agent: Agent, model: Option<&str>, effort: Option<&str>) -> Result<String> {
    let id = agent.as_str();
    let in_place = [("model", model), ("effort", effort)].into_iter().try_fold(text.to_string(), |t, (key, v)| match v {
        Some(v) => set_nested_key(&t, "agents", id, key, &scalar(v)),
        None => unset_nested_key(&t, "agents", id, key),
    });
    let edited = match in_place {
        Ok(t) => t,
        Err(_) => {
            #[derive(serde::Deserialize)]
            struct Doc {
                #[serde(default)]
                agents: BTreeMap<Agent, AgentSettings>,
            }
            let mut agents = match top_entry(text, "agents") {
                Some(entry) => {
                    hangar_core::yaml::from_str::<Doc>(&entry)
                        .map_err(|e| EngineError::Invalid(format!("hangar.yaml: `agents:` cannot be read: {e}")))?
                        .agents
                }
                None => BTreeMap::new(),
            };
            let entry = agents.entry(agent).or_default();
            entry.model = model.map(String::from);
            entry.effort = effort.map(String::from);
            set_top_entry(text, "agents", agents_entry(&agents).as_deref(), &[])
        }
    };
    // Nothing left in it: the entry goes, as it did before the first default was set.
    Ok(if top_entry(&edited, "agents").as_deref() == Some("agents:") { set_top_entry(&edited, "agents", None, &[]) } else { edited })
}

/// The executor an automation's own text sets: `None` when it has no `executor:` entry or it cannot be read.
fn executor_in(text: &str) -> Option<ExecutorSpec> {
    #[derive(serde::Deserialize)]
    struct Doc {
        executor: Option<ExecutorSpec>,
    }
    hangar_core::yaml::from_str::<Doc>(&top_entry(text, "executor")?).ok()?.executor
}

/// `entry` in place of the `executor:` entry's first line, with that line's trailing comment kept when both are one line.
fn keep_comment(text: &str, entry: String) -> String {
    let Some(old) = top_entry(text, "executor").filter(|o| !o.contains('\n')) else { return entry };
    match old.find(" #") {
        Some(at) => format!("{entry}{}", &old[old[..at].trim_end().len()..]),
        None => entry,
    }
}

/// A definition's text with `\n` line endings and no byte-order mark, and
/// the shape to put back (#24): what an edit and its preview see. Refused
/// when its line endings are mixed or it holds a stray carriage return.
pub(crate) fn lf_text(rel: &str, raw: &str) -> Result<(String, endings::Shape)> {
    endings::split(raw).map_err(|m| EngineError::Invalid(format!("{rel} {m}")))
}

/// An edit's result (with `\n` endings) in the file's own shape.
pub(crate) fn in_shape(rel: &str, text: &str, shape: endings::Shape) -> Result<String> {
    endings::restore(text, shape).map_err(|m| EngineError::Invalid(format!("{rel}: {m}")))
}

/// The owner's whole new text for a file (a rules file from the page, with
/// `\n` endings), in the shape of the file it replaces. A file no one shape
/// would keep is refused, as every other edit refuses it.
pub(crate) fn keep_endings(rel: &str, text: &str, current: &str) -> Result<String> {
    let (_, shape) = lf_text(rel, current)?;
    in_shape(rel, text, shape)
}

/// Text the owner typed or pasted on the page, with `\n` line endings: a
/// lone carriage return (an old Mac or terminal paste) is a line break too.
pub(crate) fn typed(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// A definition file read as [`lf_text`] sees it, for a preview whose hash
/// an edit compares under the edits lock.
pub(crate) fn read_lf(path: &Path, rel: &str) -> Result<String> {
    let raw = std::fs::read_to_string(path).map_err(|e| file_error(rel, e))?;
    lf_text(rel, &raw).map(|(t, _)| t)
}

/// A model name as typed: trimmed, `None` when empty; one word that cannot
/// be taken for an option (`ModelName`, #8).
pub(crate) fn clean_model(model: Option<String>) -> Result<Option<String>> {
    hangar_core::outside::ModelName::parse(model.as_deref())
        .map(|m| m.map(hangar_core::outside::ModelName::into_string))
        .map_err(EngineError::Invalid)
}

fn clean_effort(agent: Agent, effort: Option<String>) -> Result<Option<String>> {
    let Some(e) = effort.map(|e| e.trim().to_string()).filter(|e| !e.is_empty()) else { return Ok(None) };
    if !agent.efforts().contains(&e.as_str()) {
        return Err(EngineError::Invalid(format!("{} has no effort `{e}` ({})", agent.name(), agent.efforts().join(", "))));
    }
    Ok(Some(e))
}

impl Engine {
    /// Rewrite one definition file: `edit` gets the text and returns the new
    /// text. Written atomically; undone if the file then has new problems.
    /// The edit sees `\n` line endings and its result keeps the file's own
    /// (#24); a file that mixes both is refused before the edit runs.
    pub(crate) async fn edit_definition(&self, path: &Path, edit: impl FnOnce(&str) -> Result<String>, what: &str) -> Result<String> {
        let _one_at_a_time = self.inner.edits.lock().await;
        let before = self.registry();
        let rel = self.layout().relative(path);
        let io = |e: std::io::Error| file_error(&rel, e);
        let original = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && rel == layout::SETTINGS_FILE => String::new(),
            Err(e) => return Err(io(e)),
        };
        let (text, shape) = lf_text(&rel, &original)?;
        let edited = in_shape(&rel, &edit(&text)?, shape)?;
        if edited != original {
            write_atomic(path, &edited, &original).map_err(io)?;
            let after = self.reload();
            // Undone if the file has any problem it did not have before (not
            // just more of them: one new problem can replace an old one).
            let problems = |reg: &Registry| reg.problems.iter().filter(|p| p.file == rel).map(|p| p.message.clone()).collect::<Vec<_>>();
            let old = problems(&before);
            if problems(&after).iter().any(|p| !old.contains(p)) {
                let why = after.problems.iter().find(|p| p.file == rel).map(|p| format!(": {}", p.message)).unwrap_or_default();
                return Err(self.put_back(path, &original, &edited, &rel, what, &why));
            }
        }
        Ok(rel)
    }

    /// Undo an edit that would not load.
    fn put_back(&self, path: &Path, original: &str, edited: &str, rel: &str, what: &str, why: &str) -> EngineError {
        let head = format!("{rel} would not load with {what}{why}");
        self.put_back_file(path, original, edited, format!("{head}, so nothing was changed"), &head)
    }

    /// Write `original` back over `edited` after a reload found `edited` unfit. Done: reload and say `done`. When the
    /// original cannot be written back (a full disk, a file changed meanwhile), reload anyway and say, after `head`,
    /// that the file is left as edited, so the owner is not told it was left alone (#40 X1-F07). The one way Fix…, a
    /// profile edit and every other definition edit undo a write.
    pub(crate) fn put_back_file(&self, path: &Path, original: &str, edited: &str, done: String, head: &str) -> EngineError {
        match write_atomic(path, original, edited) {
            Ok(()) => {
                self.reload();
                EngineError::Invalid(done)
            }
            Err(e) => {
                self.reload();
                EngineError::Invalid(format!(
                    "{head}, and the old text could not be put back ({e}); the file is left as edited, so fix or restore it by hand"
                ))
            }
        }
    }

    /// Run an automation on another AI tool from now on: rewrites its
    /// `executor:` entry. Refused for a tool that cannot confine it.
    pub async fn set_automation_agent(
        &self,
        id: &str,
        agent: Agent,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<ExecutorSpec> {
        let reg = self.registry();
        let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let current = reg.executor_of(&a.spec);
        if current.agent().is_none() {
            return Err(EngineError::Invalid("this automation runs a command, not an AI tool".into()));
        }
        if let Some(r) = reg.resolve(id)
            && let Some(why) = hangar_core::compat::incompatibilities(&r, agent).first()
        {
            return Err(EngineError::Invalid(format!("{} cannot run this automation: it {why}", agent.name())));
        }
        let (model, effort) = (clean_model(model)?, clean_effort(agent, effort)?);
        let path = a.dir.join(layout::AUTOMATION_FILE);
        let mut switched = None;
        let rel = self
            .edit_definition(
                &path,
                |t| {
                    // What the file says now, not what the registry loaded: a cap or a comment written since is kept.
                    let now = executor_in(t).unwrap_or_else(|| current.clone());
                    let mut spec = ExecutorSpec::for_agent(agent, model, effort);
                    if let (ExecutorSpec::Claude { max_budget_usd: keep, .. }, ExecutorSpec::Claude { max_budget_usd, .. }) = (&now, &mut spec) {
                        *max_budget_usd = *keep;
                    }
                    // The cap is Claude-only; the switch would delete the owner's hand-written limit
                    // from the file and going back would not restore it, so it is refused (#40 EDIT-F05).
                    if let (ExecutorSpec::Claude { max_budget_usd: Some(cap), .. }, false) = (&now, agent == Agent::Claude) {
                        return Err(EngineError::Invalid(format!(
                            "this automation has `max_budget_usd: {cap}`, which only Claude Code enforces; {} would run without that cap. Remove it from automation.yaml first if that is what you want",
                            agent.name()
                        )));
                    }
                    let entry = keep_comment(t, executor_entry(&spec));
                    switched = Some(spec);
                    Ok(set_top_entry(t, "executor", Some(&entry), &["trigger", "tags", "description", "name"]))
                },
                "this AI tool",
            )
            .await?;
        let spec = switched.unwrap_or_else(|| ExecutorSpec::for_agent(agent, None, None));
        self.audit(
            "me",
            "definition.agent_changed",
            format!("automation:{id}"),
            json!({ "agent": agent, "model": spec.model(), "effort": spec.effort(), "file": rel }),
        )
        .await;
        Ok(spec)
    }

    /// The AI tool for automations without an `executor:` and for triage.
    /// Refused while an automation that relies on the default could not run on it.
    pub async fn set_default_agent(&self, agent: Agent) -> Result<()> {
        let reg = self.registry();
        let stuck: Vec<String> = reg
            .automations
            .values()
            .filter(|a| a.spec.executor.is_none())
            .filter_map(|a| reg.resolve(&a.id))
            .filter(|r| !hangar_core::compat::incompatibilities(r, agent).is_empty())
            .map(|r| r.automation.id.clone())
            .collect();
        if !stuck.is_empty() {
            return Err(EngineError::Invalid(format!(
                "{} has no `executor:` and needs Claude Code ({}); give {} `executor: {{ type: claude }}` first",
                stuck.join(", "),
                "connectors or limited tools",
                if stuck.len() == 1 { "it" } else { "them" }
            )));
        }
        let line = format!("default_agent: {agent}");
        let rel = self
            .edit_definition(&self.layout().settings(), |t| Ok(set_top_entry(t, "default_agent", Some(&line), &[])), "this default")
            .await?;
        self.audit("me", "settings.default_agent", "settings".into(), json!({ "agent": agent, "file": rel })).await;
        Ok(())
    }

    /// A tool's default model and effort (used where an automation sets none).
    pub async fn set_agent_defaults(&self, agent: Agent, model: Option<String>, effort: Option<String>) -> Result<AgentSettings> {
        let (model, effort) = (clean_model(model)?, clean_effort(agent, effort)?);
        let rel = self
            .edit_definition(
                &self.layout().settings(),
                |t| agent_defaults_text(t, agent, model.as_deref(), effort.as_deref()),
                "these defaults",
            )
            .await?;
        let saved = self.registry().settings.agent(agent);
        self.audit(
            "me",
            "settings.agent_defaults",
            format!("agent:{agent}"),
            json!({ "model": saved.model, "effort": saved.effort, "file": rel }),
        )
        .await;
        Ok(saved)
    }

    /// Grant an automation one more program (`tools`) or host (`network`): a
    /// one-click fix for a refused command. `dry_run` only returns the change.
    /// Returns the changed lines and the file.
    pub async fn add_grant(&self, id: &str, kind: GrantKind, value: &str, dry_run: bool) -> Result<(String, String)> {
        self.add_grant_seen(id, kind, value, dry_run, None).await
    }

    /// [`Self::add_grant`] for a decision made on what the owner was shown (#62): `seen` is
    /// [`hangar_core::seen::change`] of the change the dialog showed, compared with the change this
    /// would write, inside the edit itself, so a file that changed in between is never written.
    pub async fn add_grant_seen(
        &self,
        id: &str,
        kind: GrantKind,
        value: &str,
        dry_run: bool,
        seen: Option<&str>,
    ) -> Result<(String, String)> {
        // Exactly one plain name (#8): no wildcard, list or YAML syntax can make
        // one click grant more than the one program or host the owner saw.
        let value = match kind {
            GrantKind::Tool => hangar_core::outside::ProgramName::parse(value).map(|p| p.as_str().to_string()),
            GrantKind::Host => hangar_core::outside::HostName::parse(value).map(|h| h.as_str().to_string()),
        }
        .map_err(EngineError::Invalid)?;
        let value = value.as_str();
        let reg = self.registry();
        let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let path = a.dir.join(layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&path);
        let original = read_lf(&path, &rel)?;
        let key = if kind == GrantKind::Tool { "tools" } else { "network" };
        let edited = add_capability(&original, key, value).map_err(|e| EngineError::Invalid(format!("{rel}: {e}")))?;
        let diff = line_diff(&original, &edited);
        if dry_run {
            return Ok((diff, rel));
        }
        let written = self
            .edit_definition(
                &path,
                |t| {
                    let edited = add_capability(t, key, value).map_err(EngineError::Invalid)?;
                    if seen.is_some_and(|s| s != hangar_core::seen::change(&rel, &line_diff(t, &edited))) {
                        return Err(EngineError::Conflict(hangar_core::seen::CHANGED.into()));
                    }
                    Ok(edited)
                },
                &format!("{key} {value}"),
            )
            .await;
        if matches!(&written, Err(EngineError::Conflict(m)) if m == hangar_core::seen::CHANGED) {
            // Recorded like every other refusal on what was seen (#62).
            self.refused(crate::seen::Subject::Change(id), "changed").await;
        }
        written?;
        self.audit("me", "definition.granted", format!("automation:{id}"), json!({ "kind": key, "value": value, "file": rel })).await;
        Ok((diff, rel))
    }

    /// "Raise its timeout" / "Raise its run cap" on a run that one of its own
    /// limits stopped (#14): one field, the exact change shown first
    /// (`dry_run`). Judged only from the run's structured `stop`, never from
    /// text; refused for eval runs and runs that tripped, and when the file no
    /// longer holds the value that stopped the run.
    pub async fn raise_limit(&self, run_id: &str, dry_run: bool) -> Result<Raise> {
        use hangar_core::model::{CapSource, StopReason};
        let run = self.inner.store.get_run(run_id).await?;
        if run.is_eval() {
            return Err(EngineError::Conflict("an eval run's limits are its set's, not the automation's".into()));
        }
        let stop = run.stop.clone().ok_or_else(|| EngineError::Invalid("this run was not stopped by one of its own limits".into()))?;
        if self.tripped(&run.id).await {
            return Err(EngineError::Conflict(
                "this run showed signs of prompt injection: Hangar does not raise its limits from it".into(),
            ));
        }
        let reg = self.registry();
        let a =
            reg.automations.get(&run.automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {}", run.automation_id)))?;
        let agent =
            reg.executor_of(&a.spec).agent().ok_or_else(|| EngineError::Invalid("a command automation has no AI-tool limits".into()))?;
        let path = a.dir.join(layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&path);
        let (field, from, to, note) = match stop {
            StopReason::Timeout { limit_secs } => {
                let now = a.spec.timeout_secs();
                if now != limit_secs {
                    return Err(EngineError::Conflict(format!(
                        "its timeout is already {} (it was {} for this run)",
                        hours(now),
                        hours(limit_secs)
                    )));
                }
                if now >= MAX_TIMEOUT_SECS {
                    return Err(EngineError::Invalid(format!("its timeout is already at the {} limit", hours(MAX_TIMEOUT_SECS))));
                }
                let note = (agent != hangar_core::enums::Agent::Claude)
                    .then(|| format!("{} reports no dollar cost, so a longer timeout can also mean more spend.", agent.name()));
                ("timeout_secs", now.to_string(), (now * 2).min(MAX_TIMEOUT_SECS).to_string(), note)
            }
            StopReason::Budget { cap_usd, source } => {
                let own = match source {
                    CapSource::Own => reg.executor_of(&a.spec).max_budget_usd(),
                    CapSource::PerRun => {
                        return Err(EngineError::Invalid(
                            "it stopped at the home's per-run cap: raise budget.per_run_usd in hangar.yaml (it applies to every automation)".into(),
                        ));
                    }
                    CapSource::Month => {
                        return Err(EngineError::Invalid(
                            "it stopped at what this month's budget left: raise budget.monthly_usd, or wait for the next month".into(),
                        ));
                    }
                    CapSource::Run => return Err(EngineError::Invalid("it stopped at this run's own cap, set when it was started".into())),
                };
                if own.is_none_or(|o| (o - cap_usd).abs() > 0.005) {
                    return Err(EngineError::Conflict("its run cap changed since this run".into()));
                }
                let limit = reg.settings.budget.per_run_usd.unwrap_or(f64::INFINITY);
                let to = ((cap_usd * 1.5).min(limit) * 100.0).round() / 100.0;
                if to <= cap_usd + 0.005 {
                    return Err(EngineError::Invalid(format!(
                        "the home's per-run cap (${limit:.2}) allows no more: raise budget.per_run_usd in hangar.yaml"
                    )));
                }
                ("executor.max_budget_usd", format!("{cap_usd}"), format!("{to}"), None)
            }
        };
        let edit = |t: &str| -> Result<String> {
            if field == "timeout_secs" {
                Ok(hangar_core::tag_edit::set_top_entry(
                    t,
                    "timeout_secs",
                    Some(&format!("timeout_secs: {to}")),
                    &["executor", "trigger", "tags", "description", "name"],
                ))
            } else {
                hangar_core::tag_edit::set_entry_key(t, "executor", "max_budget_usd", &to)
                    .map_err(|e| EngineError::Invalid(format!("{rel}: {e}")))
            }
        };
        let original = read_lf(&path, &rel)?;
        let diff = line_diff(&original, &edit(&original)?);
        let raise = Raise { field, from, to: to.clone(), file: rel.clone(), diff, note };
        if dry_run {
            return Ok(raise);
        }
        self.edit_definition(&path, edit, field).await?;
        self.audit(
            "me",
            "definition.limit_raised",
            format!("automation:{}", run.automation_id),
            json!({ "run": run.id, "field": field, "from": raise.from, "to": raise.to, "file": rel }),
        )
        .await;
        Ok(raise)
    }

    /// Replace a definition's tags. Returns the tags as saved (cleaned).
    pub async fn set_tags(&self, target: &TagTarget, tags: Vec<String>) -> Result<Vec<String>> {
        self.set_tags_if(target, tags, None).await
    }

    /// Like `set_tags`, but with `expected` (the tags the caller drew) the file must still hold exactly those
    /// (in any order), else nothing is written and the answer is a conflict: a second click or tab built from
    /// a stale list never undoes a change made since (R04-F002). The check reads the file under the edit lock.
    pub async fn set_tags_if(&self, target: &TagTarget, tags: Vec<String>, expected: Option<Vec<String>>) -> Result<Vec<String>> {
        let tags = clean_tags(tags).map_err(EngineError::Invalid)?;
        let expected = expected.map(clean_tags).transpose().map_err(EngineError::Invalid)?;
        let (path, front_matter) = target.file(&self.registry())?;
        let rel = self
            .edit_definition(
                &path,
                |t| {
                    if let Some(expected) = &expected {
                        let held = hangar_core::tag_edit::current_tags(t, front_matter);
                        let sorted = |v: &[String]| {
                            let mut v = v.to_vec();
                            v.sort();
                            v
                        };
                        if held.as_deref().map(sorted) != Some(sorted(expected)) {
                            return Err(EngineError::Conflict("its tags changed since this page was drawn: nothing was saved".into()));
                        }
                    }
                    if front_matter { set_front_matter_tags(t, &tags).map_err(EngineError::Invalid) } else { Ok(set_yaml_tags(t, &tags)) }
                },
                "these tags",
            )
            .await?;
        self.audit("me", "definition.tagged", target.subject(), json!({ "tags": tags, "file": rel })).await;
        Ok(tags)
    }
}

/// The longest timeout a one-click raise sets.
pub const MAX_TIMEOUT_SECS: u64 = 4 * 3600;

/// What a one-click raise changes (#14).
#[derive(Debug, Clone, serde::Serialize)]
pub struct Raise {
    pub field: &'static str,
    pub from: String,
    pub to: String,
    pub file: String,
    /// The changed lines.
    pub diff: String,
    /// What to know before raising it.
    pub note: Option<String>,
}

fn hours(secs: u64) -> String {
    if secs % 3600 == 0 { format!("{} h", secs / 3600) } else { format!("{} min", secs / 60) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_new_file_is_written_whole_or_not_at_all() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("automation.yaml");
        let err = write_new_via(&path, |_| Err(std::io::Error::other("disk full"))).expect_err("fails");
        assert_eq!(err.to_string(), "disk full");
        assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 0, "no partial file or temp is left");
        write_new_atomic(&path, "name: x\n").expect("written");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "name: x\n");
        let again = write_new_atomic(&path, "other").expect_err("exists");
        assert_eq!(again.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "name: x\n");
        assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 1);
        // One that appears while Hangar writes (a second accept, the owner's
        // editor) is kept, never replaced.
        let raced = dir.path().join("learned.md");
        let err = write_new_via(&raced, |f| {
            std::fs::write(&raced, "the owner's\n")?;
            std::io::Write::write_all(f, b"Hangar's\n")
        })
        .expect_err("taken meanwhile");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&raced).expect("read"), "the owner's\n");
        assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 2, "no temp left");
    }

    use super::*;

    /// #40 X1-F07: when the undo write fails, the owner is told the file is
    /// left as edited, and the registry is reloaded to match it.
    #[test]
    fn a_failed_undo_says_the_file_is_left_as_edited_and_reloads() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(root.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::create_dir_all(root.join("automations/vote")).expect("mkdir");
        let path = root.join("automations/vote/automation.yaml");
        let good = "name: Vote\ndescription: Votes\nsteps:\n  - { title: Read, instructions: Read it. }\nlifecycle: single\n";
        std::fs::write(&path, good).expect("write");
        let engine = Engine::builder(root).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        assert!(engine.registry().automations.contains_key("vote"));
        // The file now holds text that is neither what was read nor what was edited: the undo is refused.
        std::fs::write(&path, "name: [broken\n").expect("someone else wrote");
        let err = engine.put_back(&path, good, "name: Edited\n", "automations/vote/automation.yaml", "this edit", ": bad");
        let EngineError::Invalid(m) = err else { panic!("{err:?}") };
        assert!(m.contains("left as edited") && m.contains("changed on disk meanwhile"), "{m}");
        assert!(!engine.registry().automations.contains_key("vote"), "the registry was reloaded");
        // The plain path still puts the original back.
        std::fs::write(&path, "name: Edited\n").expect("edited");
        let err = engine.put_back(&path, good, "name: Edited\n", "automations/vote/automation.yaml", "this edit", ": bad");
        assert!(matches!(&err, EngineError::Invalid(m) if m.ends_with("so nothing was changed")), "{err:?}");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), good);
    }

    /// T04-F001: a save that lands after the text is written and before the swap (in place, or by an editor's
    /// rename) is refused, never replaced, and nothing is left behind.
    #[test]
    fn a_hand_edit_saved_while_hangar_writes_is_kept_and_the_write_is_refused() {
        let kept = |at: Step, save: fn(&Path)| {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("automation.yaml");
            std::fs::write(&path, "name: Read\n").expect("write");
            let err = write_atomic_via(&path, "name: Hangar's\n", "name: Read\n", |s| {
                if s == at {
                    save(&path);
                }
            })
            .expect_err("refused");
            assert_eq!(err.kind(), std::io::ErrorKind::ResourceBusy, "{at:?}");
            assert_eq!(std::fs::read_to_string(&path).expect("read"), "name: Hand edit\n", "{at:?}");
            assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 1, "{at:?}: no temporary is left");
        };
        let in_place: fn(&Path) = |p| std::fs::write(p, "name: Hand edit\n").expect("save");
        let by_rename: fn(&Path) = |p| {
            let other = p.with_file_name(".editor-swap");
            std::fs::write(&other, "name: Hand edit\n").expect("save");
            std::fs::rename(&other, p).expect("rename");
        };
        kept(Step::Written, in_place);
        kept(Step::Written, by_rename);
        kept(Step::Checked, in_place);
        kept(Step::Checked, by_rename);
    }

    /// Audit #88 (triggers2-1): a second save landing between the exchange and the put-back is never deleted or put
    /// under the older one; the newest save stays at the target and the older one is kept, named in the error.
    #[test]
    fn a_save_landing_during_the_put_back_is_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("automation.yaml");
        std::fs::write(&path, "name: Read\n").expect("write");
        let err = write_atomic_via(&path, "name: Hangar's\n", "name: Read\n", |s| match s {
            Step::Checked => std::fs::write(&path, "name: First\n").expect("save"),
            Step::Displaced => {
                let other = path.with_file_name(".editor-swap");
                std::fs::write(&other, "name: Second\n").expect("save");
                std::fs::rename(&other, &path).expect("rename");
            }
            Step::Written => {}
        })
        .expect_err("refused");
        assert_eq!(err.kind(), std::io::ErrorKind::ResourceBusy);
        assert!(err.to_string().contains("hangar-kept"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "name: Second\n", "the newest save is at the target");
        let kept: Vec<_> = std::fs::read_dir(dir.path()).expect("dir").map(|e| e.expect("e").path()).filter(|p| p != &path).collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read_to_string(&kept[0]).expect("read"), "name: First\n");
    }

    /// Audit #88 (triggers2-1): when the put-back itself fails, the displaced save is kept under a visible name and
    /// the temporary is not deleted with it.
    #[test]
    fn a_failed_put_back_keeps_the_displaced_save() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("automation.yaml");
        let tmp = dir.path().join(".tmp");
        std::fs::write(&target, "name: Hangar's\n").expect("target");
        std::fs::write(&tmp, "name: Theirs\n").expect("tmp");
        let err = put_back(&target, &tmp, "name: Hangar's\n", |_, _| Err(std::io::Error::other("disk")));
        assert!(err.to_string().contains("hangar-kept") && err.to_string().contains("could not be put back"), "{err}");
        assert!(!tmp.exists());
        // If even the move to a visible name fails, the file stays where it is.
        std::fs::write(&tmp, "name: Theirs\n").expect("tmp");
        let missing = dir.path().join("no-such-dir").join("automation.yaml");
        let err = kept_error(&missing, &tmp, "why");
        assert!(err.to_string().contains(".tmp"), "{err}");
        assert!(tmp.exists());
        // A newer save that cannot be put back is named too.
        let err = put_back(&target, &tmp, "other", |a, b| {
            if a == tmp.as_path() && b == target.as_path() && std::fs::read_to_string(a).is_ok_and(|t| t == "name: Theirs\n") {
                std::fs::write(a, "name: Newer\n")?;
                return Ok(());
            }
            Err(std::io::Error::other("disk"))
        });
        assert!(err.to_string().contains("newer save"), "{err}");
    }

    /// T04-F001 (review): where the filesystem cannot exchange two names, or a hard link is refused, a write still works:
    /// compare, then rename.
    #[test]
    fn a_write_without_an_exchange_compares_and_renames() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("automation.yaml");
        std::fs::write(&path, "name: Read\n").expect("write");
        let tmp = dir.path().join("tmp");
        std::fs::write(&tmp, "name: Mine\n").expect("tmp");
        swap_in(&path, &tmp, "name: Mine\n", "name: Read\n", false, &mut |_| {}).expect("swapped");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "name: Mine\n");
        std::fs::write(&tmp, "name: Again\n").expect("tmp");
        let err = swap_in(&path, &tmp, "name: Again\n", "name: Other\n", false, &mut |_| {}).expect_err("refused");
        assert_eq!(err.kind(), std::io::ErrorKind::ResourceBusy);
        // A file that cannot be read as text is an error, not a conflict.
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).expect("mkdir");
        assert!(swap_in(&folder, &tmp, "", "", true, &mut |_| {}).is_err());
        // Gone at the exchange: refused as changed.
        let err = swap_in(&path, &tmp, "name: Mine\n", "name: Mine\n", true, &mut |s| {
            if s == Step::Checked {
                std::fs::remove_file(&path).expect("remove");
            }
        })
        .expect_err("gone");
        assert_eq!(err.kind(), std::io::ErrorKind::ResourceBusy);
    }

    #[test]
    fn a_write_replaces_what_was_read_makes_a_missing_file_once_and_reports_what_it_cannot_do() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("automation.yaml");
        write_atomic(&path, "name: New\n", "").expect("made");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "name: New\n");
        write_atomic(&path, "name: Newer\n", "name: New\n").expect("replaced");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "name: Newer\n");
        assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 1, "no temporary is left");
        // A file Hangar read that is gone now, or one that appears while it is made.
        let gone = dir.path().join("gone.yaml");
        assert_eq!(write_atomic(&gone, "x", "was here\n").expect_err("gone").kind(), std::io::ErrorKind::ResourceBusy);
        assert!(!gone.exists());
        let appears = dir.path().join("appears.yaml");
        let err = write_atomic_via(&appears, "x", "", |_| std::fs::write(&appears, "theirs\n").expect("save")).expect_err("taken");
        assert_eq!(err.kind(), std::io::ErrorKind::ResourceBusy);
        assert_eq!(std::fs::read_to_string(&appears).expect("read"), "theirs\n");
        assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 2);
        // Something that is not a file cannot be swapped.
        let folder = dir.path().join("folder.yaml");
        std::fs::create_dir(&folder).expect("mkdir");
        assert!(write_atomic(&folder, "x", "").is_err());
        assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 3, "no temporary is left");
    }

    #[test]
    fn a_file_changed_outside_hangar_is_a_conflict_and_is_left_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("automation.yaml");
        std::fs::write(&path, "name: Mine\n").expect("write");
        let err = write_atomic(&path, "name: Hangar's\n", "name: What Hangar read\n").expect_err("refused");
        assert!(matches!(file_error("automation.yaml", err), EngineError::Conflict(m) if m.contains("changed on disk meanwhile")));
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "name: Mine\n");
        let other = std::io::Error::other("disk on fire");
        assert!(matches!(file_error("automation.yaml", other), EngineError::Io(_)));
    }
}
