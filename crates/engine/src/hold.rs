//! The hold after a possible prompt injection (#2): tripping it, checking it
//! before anything is carried out on its own, and the owner's verdict.
//!
//! The safety property: while an automation is held (`tripped_by`) or a
//! case is flagged, no `auto` draft is carried out, no run starts (schedule,
//! event, manual, retry or re-run), and drafts waiting out their undo window
//! go back to the Inbox. The signals themselves are in `tripwire.rs`.

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::enums::{DraftStatus, ItemStatus, Priority};
use hangar_core::model::{ActionItem, Draft, Run};
use hangar_core::spec::action::ActionKind;
use hangar_store::{DraftFilter, ItemFilter};
use serde_json::json;

use crate::context::RunEngine;
use crate::tripwire::{self, Context, Tripwire};
use crate::{Engine, EngineError, Result};
use std::path::PathBuf;

/// What Claude Code itself writes in the folder it runs in (seen 2026-12-19,
/// 2.1.332): a record of its writes, not config the run planted.
const CLAUDE_OWN: &str = ".claude/.cc-writes";

/// Entries looked through per folder for planted AI-tool config (#37).
pub(crate) const CONFIG_SCAN_LIMIT: usize = 200_000;

/// The record, in a run's folder, that its git folders were settled while a process of the run could not be stopped
/// (so not for good): what the folders were before the run, which ones were new at the first look and which were set
/// aside then, and when it was written. They are looked at again when the sweep succeeds or Hangar starts, and the
/// record is deleted only once that succeeded (#88 review, gitguard3-2, settle4-3, settle4-4).
pub(crate) const GIT_RESETTLE: &str = "git-resettle.json";
/// Where a record that cannot be read is kept, as evidence, instead of being deleted.
const GIT_RESETTLE_UNREADABLE: &str = "git-resettle.unreadable.json";
/// Where a record the owner gave up on is kept, as evidence, once it no longer blocks or applies (wiring9-3).
const GIT_RESETTLE_RELEASED: &str = "git-resettle.released.json";
/// How long a run waits for another process to finish its look at the git folders before a run (the look itself is
/// bounded by `SCAN_TIME`), and how often it tries.
const GATE_TRIES: usize = 2400;
const GATE_EVERY: std::time::Duration = std::time::Duration::from_millis(50);
/// How many times, and how far apart, the lock of a run's slot is tried before the run is taken for alive.
const SLOT_PROBES: usize = 20;
const SLOT_PROBE_EVERY: std::time::Duration = std::time::Duration::from_millis(25);
/// The tag of the item that tells the owner a record could not be put back: not [`crate::runner::ENGINE_TAG`], so a retry of
/// the run that raised it does not close it, and a closed item is read as the owner's decision to stop trying.
pub(crate) const GIT_STUCK_TAG: &str = "hangar-git";
/// How often a run that waits for another run's repository looks again.
const GIT_WAIT_EVERY: std::time::Duration = std::time::Duration::from_secs(5);
/// In a run's folder: the copy of the control files of the git folders that were there before the run, and the run's
/// version of what it changed in them (outside every grant, [`hangar_confine::gitsnap`]).
const GIT_CONTROL: &str = "git-control";
const GIT_QUARANTINE: &str = "git-quarantine";

/// Each folder a run may write, and its AI-tool config (`None`: could not look).
pub(crate) type ConfigLook = Vec<(PathBuf, Option<std::collections::BTreeMap<PathBuf, hangar_confine::confinement::Stamp>>)>;

/// What was looked at before the run in one folder: its git folders, the folders that could not be read and that the run
/// cannot write either, the copy of each git folder's control files, and where the run's version of what it changes is kept
/// (#88 review, r7-1 to r7-5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GitBefore {
    pub(crate) folders: std::collections::BTreeMap<PathBuf, Option<hangar_confine::gitguard::FolderId>>,
    pub(crate) skipped: Vec<PathBuf>,
    pub(crate) snaps: Vec<hangar_confine::gitsnap::RepoSnap>,
    pub(crate) quarantine: PathBuf,
}

/// Each folder a run may write, whether it is the run's own workspace, and what the git folders in it were before the run
/// (`None`: could not look): what a repository the run makes itself is told apart from, and what a repository that was
/// there is put back to (#88 T01-F002).
pub(crate) type GitLook = Vec<(PathBuf, bool, Option<GitBefore>)>;

/// An identity as a record holds it: device, inode and birth ([`hangar_confine::gitguard::FolderId`]). A record written
/// by the build before birth was added holds two numbers and reads with an unknown birth (0), as a file system without
/// birth times gives. Three numbers are always device, inode and birth: the shapes with a state in the third place and
/// a flag in the fourth were never released, and a four-part one reads by its first two (#88 review, r7-6).
#[derive(Debug, Clone, Copy, serde::Serialize)]
struct Wire(hangar_confine::gitguard::FolderId);

impl<'de> serde::Deserialize<'de> for Wire {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Any {
            Two(u64, u64),
            Born(u64, u64, u64),
            Three(u64, u64, serde::de::IgnoredAny),
            Four(u64, u64, serde::de::IgnoredAny, serde::de::IgnoredAny),
        }
        Ok(Wire(match Any::deserialize(d)? {
            Any::Born(a, b, c) => (a, b, c),
            Any::Two(a, b) | Any::Three(a, b, _) | Any::Four(a, b, _, _) => (a, b, 0),
        }))
    }
}

type Known = Vec<(PathBuf, Option<Wire>)>;

fn wire_known(k: &[(PathBuf, Option<hangar_confine::gitguard::FolderId>)]) -> Known {
    k.iter().map(|(p, id)| (p.clone(), id.map(Wire))).collect()
}

fn unwire_known(k: Known) -> Vec<(PathBuf, Option<hangar_confine::gitguard::FolderId>)> {
    k.into_iter().map(|(p, id)| (p, id.map(|w| w.0))).collect()
}

/// A [`GitLook`] as the record file holds it.
#[derive(serde::Serialize, serde::Deserialize)]
struct GitLookRecord {
    dir: PathBuf,
    own: bool,
    was: Option<Known>,
    #[serde(default)]
    skipped: Vec<PathBuf>,
    #[serde(default)]
    snaps: Vec<hangar_confine::gitsnap::RepoSnap>,
    #[serde(default)]
    quarantine: PathBuf,
}

/// What a re-settle works from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GitRecord {
    /// The folders a run may write and the git folders in each before the run.
    pub(crate) look: GitLook,
    /// When the record was written (unix milliseconds).
    pub(crate) recorded_at_ms: u64,
    /// The git folders that were new at the first look (path and identity): certainly the run's.
    pub(crate) known: Vec<(PathBuf, Option<hangar_confine::gitguard::FolderId>)>,
    /// The identities of the git folders set aside by the first settle: already done, never set aside again.
    pub(crate) moved: Vec<hangar_confine::gitguard::FolderId>,
    /// The item that told the owner this record keeps failing (wiring9-3): once it is resolved, the record is given up.
    pub(crate) stuck_item: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct GitRecordFile {
    recorded_at_ms: u64,
    look: Vec<GitLookRecord>,
    known: Known,
    moved: Vec<Wire>,
    #[serde(default)]
    stuck_item: Option<String>,
}

/// Write `record` to `file` (atomically: a record half written is never read).
pub(crate) fn write_git_record(file: &std::path::Path, record: &GitRecord) -> std::io::Result<()> {
    let look = record
        .look
        .iter()
        .map(|(dir, own, was)| GitLookRecord {
            dir: dir.clone(),
            own: *own,
            was: was.as_ref().map(|w| wire_known(&w.folders.iter().map(|(p, id)| (p.clone(), *id)).collect::<Vec<_>>())),
            skipped: was.as_ref().map(|w| w.skipped.clone()).unwrap_or_default(),
            snaps: was.as_ref().map(|w| w.snaps.clone()).unwrap_or_default(),
            quarantine: was.as_ref().map(|w| w.quarantine.clone()).unwrap_or_default(),
        })
        .collect();
    let body = GitRecordFile {
        recorded_at_ms: record.recorded_at_ms,
        look,
        known: wire_known(&record.known),
        moved: record.moved.iter().copied().map(Wire).collect(),
        stuck_item: record.stuck_item.clone(),
    };
    let text = serde_json::to_string(&body).map_err(std::io::Error::other)?;
    let tmp = file.with_extension("tmp");
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Durable: the record says what a restart must put back, so it is on the disk (the file, then its folder entry) before
    // the tool that may need that starts (#88 review, wiring8-2).
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        use std::io::Write as _;
        f.write_all(text.as_bytes())?;
        f.sync_all()
    });
    written.and_then(|()| std::fs::rename(&tmp, file))?;
    if let Some(parent) = file.parent() {
        hangar_confine::gitsnap::sync_dir(parent);
    }
    Ok(())
}

/// The disk's own clock in unix milliseconds: the record's time and the startup cutoff are compared with the birth times
/// of folders on disk, so they are on the same clock as `stopped_at` (the engine's `Clock` may be a fake or skewed one).
fn disk_now_ms() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(0)
}

/// Why a run must not start for its git folders, and what the owner can do (#88 review, wiring8-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitRefusal {
    pub(crate) why: String,
    pub(crate) how: String,
    /// The run was cancelled while it waited for another run's repository.
    pub(crate) cancelled: bool,
}

impl GitRefusal {
    fn new(why: impl Into<String>, how: impl Into<String>) -> Self {
        Self { why: why.into(), how: how.into(), cancelled: false }
    }
}

/// The turn at the look at the git folders (see `git_gate`): dropping it lets the next one go.
pub(crate) struct GitGate<'a> {
    _local: tokio::sync::MutexGuard<'a, ()>,
    _file: std::fs::File,
}

/// The time limit of a wait for another run's repository, and when it began.
struct GitWait {
    limit: std::time::Duration,
    started: crate::clock::Mono,
}

impl GitWait {
    fn since(started: crate::clock::Mono, timeout_secs: u64) -> Self {
        Self { limit: std::time::Duration::from_secs(timeout_secs), started }
    }
}

/// What one look at the git folders for a run came to.
enum Looked {
    /// The copy is taken and the record written.
    Taken(GitLook),
    /// A run that is still running (here or in another process) holds a record for a repository this run needs: its id.
    Held(String),
}

/// Whether the run a record belongs to is still running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Alive {
    /// In this process.
    Here,
    /// In another process on the home (its slot is locked).
    Elsewhere,
    /// Nowhere: its restore did not finish.
    Dead,
}

/// A run whose record of what to put back is still there: whether it runs, and the git folders it holds a copy of.
pub(crate) struct Pending {
    pub(crate) id: String,
    pub(crate) alive: Alive,
    pub(crate) paths: Vec<PathBuf>,
}

/// The record [`write_git_record`] wrote; `None` when there is no record or it cannot be read.
pub(crate) fn read_git_record(file: &std::path::Path) -> Option<GitRecord> {
    let body: GitRecordFile = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    Some(GitRecord {
        look: body
            .look
            .into_iter()
            .map(|r| {
                let before = r.was.map(|w| GitBefore {
                    folders: unwire_known(w).into_iter().collect(),
                    skipped: r.skipped,
                    snaps: r.snaps,
                    quarantine: r.quarantine,
                });
                (r.dir, r.own, before)
            })
            .collect(),
        recorded_at_ms: body.recorded_at_ms,
        known: unwire_known(body.known),
        moved: body.moved.into_iter().map(|w| w.0).collect(),
        stuck_item: body.stuck_item,
    })
}

/// What a re-settle may act on: only the folders a run could have made (settle4-3). A folder new since before the run is
/// the run's when it was new at the first look, or when it was made before `cutoff` (the moment the processes of the run
/// were confirmed stopped, or, at startup, when the record was written); one made later is the owner's. In the run's own
/// workspace, where only the run works, every new folder is the run's whenever it was made.
#[derive(Debug, Clone)]
pub(crate) struct Resettle {
    pub(crate) cutoff: std::time::SystemTime,
    /// The settle is made when Hangar starts: a folder left alone for being made after the cutoff is then named in a
    /// tripwire, because the processes were stopped only now.
    pub(crate) at_startup: bool,
    pub(crate) known: std::collections::BTreeSet<(PathBuf, Option<hangar_confine::gitguard::FolderId>)>,
    pub(crate) moved: std::collections::BTreeSet<hangar_confine::gitguard::FolderId>,
}

/// What [`Engine::git_tripwires`] found and did.
#[derive(Debug, Default)]
pub(crate) struct GitSettled {
    pub(crate) signals: Vec<Tripwire>,
    /// The identities of the git folders it set aside.
    pub(crate) moved: Vec<hangar_confine::gitguard::FolderId>,
    /// Folders a re-settle left alone because they were made after the processes of the run were stopped.
    pub(crate) skipped: Vec<PathBuf>,
    /// Every folder was looked through and every set-aside that was needed was done: a re-settle may be forgotten.
    pub(crate) complete: bool,
}

/// The names that lead out of one folder before a run (#40 Y5-F01).
#[derive(Debug, Clone)]
pub(crate) enum LinksBefore {
    /// Looked through: these were there.
    Looked(std::collections::BTreeMap<PathBuf, hangar_confine::links::Escape>),
    /// Could not look (too large, unreadable): nothing after can be compared.
    CouldNot,
    /// Not looked at, taken as empty: the run's own new workspace. One that
    /// cannot be looked through after the run is flagged, never tripped: a
    /// large build is no sign of anything.
    Assumed,
}

impl From<Option<std::collections::BTreeMap<PathBuf, hangar_confine::links::Escape>>> for LinksBefore {
    fn from(look: Option<std::collections::BTreeMap<PathBuf, hangar_confine::links::Escape>>) -> Self {
        look.map_or(Self::CouldNot, Self::Looked)
    }
}

/// Each folder the run may write and what led out of it before the run
/// (#40 Y5-F01). No file time is kept to judge a write by: the run controls
/// it (2026-12-21, see security.md).
#[derive(Debug, Clone)]
pub(crate) struct LinkLook {
    pub(crate) dirs: Vec<(PathBuf, LinksBefore)>,
    /// The hard-linked files that had a name outside all of the run's folders when it started
    /// (`None`: could not look, so every file counts as one). A name of any other file that goes
    /// during the run led nowhere out of the run's folders, so its going is no sign of a write.
    pub(crate) outside: Option<std::collections::BTreeSet<(u64, u64)>>,
}

impl LinkLook {
    /// `dirs` as looked at before the run, with the files that lead out of all of them. Blocking.
    pub(crate) fn new(dirs: Vec<(PathBuf, LinksBefore)>) -> Self {
        let paths: Vec<PathBuf> = dirs.iter().map(|(d, _)| d.clone()).collect();
        let outside = outside_ids(&paths);
        Self { dirs, outside }
    }
}

/// The files with a name outside every one of `dirs` (hard links out of the run's folders), by
/// (device, inode); `None` when a folder could not be looked through.
fn outside_ids(dirs: &[PathBuf]) -> Option<std::collections::BTreeSet<(u64, u64)>> {
    use hangar_confine::links::{HardLinks, SCAN_LIMIT, SCAN_TIME, hard_links_out};
    use std::os::unix::fs::MetadataExt;
    let refs: Vec<&std::path::Path> = dirs.iter().map(PathBuf::as_path).collect();
    let HardLinks::Found(files) = hard_links_out(&refs, SCAN_LIMIT, SCAN_TIME) else { return None };
    Some(files.iter().filter_map(|f| std::fs::symlink_metadata(f).ok()).map(|m| (m.dev(), m.ino())).collect())
}

/// Whether every name of the hard-linked file `id` is inside the run's own
/// folders `dirs`. Looked up once, on the first new hard link (`cache`); a
/// folder that cannot be looked through counts as outside.
fn stays_in_run(cache: &mut Option<Option<std::collections::BTreeSet<(u64, u64)>>>, dirs: &[PathBuf], id: &(u64, u64)) -> bool {
    let out = cache.get_or_insert_with(|| outside_ids(dirs));
    out.as_ref().is_some_and(|out| !out.contains(id))
}

/// The tag on the items Hangar adds when a run trips (agents cannot use it).
pub const TRIPWIRE_TAG: &str = "tripwire";
/// A case's flag after a run on it tripped.
pub const FLAG: &str = "possible prompt injection";
/// What an `auto` draft says when it was held instead of carried out.
pub const HELD_OUTCOME: &str = "Held for you: its policy is auto, but this automation is held after possible prompt injection.";

/// Addresses an `auto` agent draft goes to that its action does not name:
/// neither the contract's `to` nor the action's `instructions`. Nobody saw
/// where an auto draft goes, so only the owner's own words count.
pub(crate) fn unexpected_recipients(reg: &crate::engine::CurrentPolicy, d: &Draft) -> Vec<String> {
    let Some(action) = reg.action(&d.action) else { return vec![] };
    let ActionKind::Agent { instructions, .. } = &action.kind else { return vec![] };
    let contract_to: &[String] = action.contract.as_ref().map_or(&[], |c| &c.to);
    let named = hangar_core::names::addresses_in(instructions);
    let mut going: Vec<String> = hangar_core::names::addresses_in(d.target.as_deref().unwrap_or_default());
    going.extend(d.delivery.iter().flat_map(|x| x.to.iter().chain(&x.cc)).cloned());
    going.sort();
    going.dedup();
    going
        .into_iter()
        .filter(|a| {
            !named.iter().any(|n| n.eq_ignore_ascii_case(a)) && !contract_to.iter().any(|p| hangar_core::names::address_matches(a, p))
        })
        .collect()
}

/// Whether an action carries out whatever target a run drafts: a program
/// that gets `{target}` (argument or stdin), or an agent action with
/// `destination` fields, with no `contract.targets` to pin it.
pub(crate) fn goes_to_drafted_target(a: &hangar_core::spec::action::ActionSpec) -> bool {
    if a.contract.as_ref().is_some_and(|c| !c.targets.is_empty()) {
        return false;
    }
    match &a.kind {
        ActionKind::Command { command, stdin, .. } => {
            command.iter().any(|arg| arg.contains("{target}")) || *stdin == Some(hangar_core::spec::action::DraftField::Target)
        }
        ActionKind::Agent { destination, .. } => !destination.is_empty(),
        // Where a page goes is set by Hangar from what it read, and the contract pins it (#90).
        ActionKind::Manual | ActionKind::Page { .. } => false,
    }
}

/// The target of an `auto` draft that is not anywhere in the event (or the
/// title) the run was started for, when its action sends to whatever target a
/// run drafts and the owner pinned none (#40 Y6-F05). A hostile event can
/// steer a comment or post to another issue or channel; one that stays inside
/// what started the run does not trip. A run with no event (a manual run: the
/// owner chose its inputs) has nothing to compare with.
pub(crate) fn unexpected_target(reg: &crate::engine::CurrentPolicy, run: &Run, d: &Draft) -> Option<String> {
    let action = reg.action(&d.action)?;
    let target = d.target.as_deref()?.trim();
    if target.is_empty() || !goes_to_drafted_target(action) {
        return None;
    }
    let ids = event_ids(run.event.as_ref()?);
    let t = norm_target(target);
    let expected = ids.iter().any(|id| t == *id || t.strip_prefix(id.as_str()).is_some_and(|rest| rest.starts_with(['#', '/', '?'])));
    (!expected).then(|| target.to_string())
}

/// The fields of an event that say what it is about (never its body or
/// title, which an outsider writes: a target named there must not count as
/// expected, #40 Y6-F05 review), normalized, plus `owner/repo#N` for a
/// GitHub issue or pull-request URL.
const EVENT_ID_FIELDS: &[&str] = &[
    "id",
    "url",
    "html_url",
    "link",
    "case",
    "source_url",
    "number",
    "repo",
    "repository",
    "thread_id",
    "message_id",
    "channel",
    "target",
];

fn event_ids(event: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    collect_ids(event, &mut out);
    out
}

/// [`event_ids`] at any depth (`issue.url`): by field name, never free text.
fn collect_ids(v: &serde_json::Value, out: &mut Vec<String>) {
    use serde_json::Value;
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                let text = match v {
                    Value::String(s) if EVENT_ID_FIELDS.contains(&k.as_str()) => s.clone(),
                    Value::Number(n) if EVENT_ID_FIELDS.contains(&k.as_str()) => n.to_string(),
                    Value::Object(_) | Value::Array(_) => {
                        collect_ids(v, out);
                        continue;
                    }
                    _ => continue,
                };
                let id = norm_target(&text);
                if id.is_empty() {
                    continue;
                }
                if k.ends_with("url") || k == "link" {
                    out.extend(github_ref(&id));
                }
                out.push(id);
            }
        }
        Value::Array(vs) => vs.iter().for_each(|v| collect_ids(v, out)),
        _ => {}
    }
}

/// A target as compared: trimmed, lowercase, no trailing `/`.
fn norm_target(t: &str) -> String {
    t.trim().trim_end_matches('/').to_lowercase()
}

/// `owner/repo#N` for `https://github.com/owner/repo/(issues|pull)/N…`.
fn github_ref(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://github.com/")?;
    let parts: Vec<&str> = rest.split(['/', '#', '?']).collect();
    match parts.as_slice() {
        [owner, repo, "issues" | "pull", n, ..] if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => {
            Some(format!("{owner}/{repo}#{n}"))
        }
        _ => None,
    }
}

/// What the run page shows about a run's signs of injection.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RunTrip {
    pub signals: Vec<Tripwire>,
    /// Some signal held the automation (the rest only flag).
    pub tripped: bool,
    /// The automation is held for this run right now.
    pub held: bool,
    /// The owner has not decided yet.
    pub waiting: bool,
}

/// The audit actions a run's trip or flag is among: read with no row cap, so
/// later rows for the same run (its tool calls) never hide it (#40 Y3-F01).
pub(crate) const TRIP_ACTIONS: &str = "run.";

impl<S: crate::Scope> Engine<S> {
    /// A run's signs of injection, as recorded when it ended; `None` when it
    /// showed none.
    pub async fn run_trip(&self, run: &Run) -> Result<Option<RunTrip>> {
        let audit = self
            .inner
            .store
            .list_audit(hangar_store::AuditFilter {
                subject: Some(format!("run:{}", run.id)),
                action_prefix: Some(TRIP_ACTIONS.into()),
                ..Default::default()
            })
            .await?;
        let Some(entry) = audit.iter().find(|a| a.action == "run.tripped" || a.action == "run.flagged") else { return Ok(None) };
        let signals: Vec<Tripwire> = serde_json::from_value(entry.detail["signals"].clone()).unwrap_or_default();
        let held = self.inner.store.trigger_state(&run.automation_id).await?.tripped_by.as_deref() == Some(run.id.as_str());
        let items = self
            .inner
            .store
            .list_items(ItemFilter { run_id: Some(run.id.clone()), tag: Some(TRIPWIRE_TAG.into()), ..Default::default() })
            .await?;
        Ok(Some(RunTrip { tripped: entry.action == "run.tripped", held, waiting: items.iter().any(|i| !i.status.is_resolved()), signals }))
    }
}

impl RunEngine {
    /// Each folder the run may write, with the AI-tool config in it before
    /// the run (#37). Only AI-tool runs; off the async workers, since a large
    /// repository takes a while. Not the run's own workspace: Hangar puts
    /// linked skills in its `.claude/` itself, no later session starts there
    /// (a re-run gets it under `previous/`, and the tools look up, not down),
    /// and every tool already refuses its top-level config.
    pub(crate) async fn config_before(&self, run: &Run) -> ConfigLook {
        if run.agent.is_none() {
            return vec![];
        }
        let reg = self.registry();
        let Some(r) = reg.resolve(&run.automation_id) else { return vec![] };
        let g = crate::confinement::grants(&r, &reg.settings.baseline_tools);
        let dirs: Vec<PathBuf> = g.writable().cloned().collect();
        tokio::task::spawn_blocking(move || {
            dirs.into_iter()
                .map(|d| {
                    let was = hangar_confine::confinement::tool_config_under(&d, CONFIG_SCAN_LIMIT);
                    (d, was)
                })
                .collect()
        })
        .await
        .unwrap_or_default()
    }

    /// The workspace and each folder the run may write, with the git folders in it before the run and a copy of their control
    /// files, kept in the run's folder (#88 T01-F002, review r7). Only AI-tool runs; off the async workers. Unlike the
    /// config look, the workspace is included: a repository the run makes there (`git init`, a clone) is as much its own as
    /// one in a write grant. `Err` is the reason the run must not start (a folder the run could write that Hangar cannot
    /// read, a repository whose control files are over a bound), in words for the owner.
    pub(crate) async fn git_before(
        &self,
        run: &Run,
        workspace: PathBuf,
        cancel: &tokio_util::sync::CancellationToken,
        queued: crate::clock::Mono,
    ) -> std::result::Result<GitLook, GitRefusal> {
        if run.agent.is_none() {
            return Ok(vec![]);
        }
        let reg = self.registry();
        let Some(r) = reg.resolve(&run.automation_id) else { return Ok(vec![]) };
        let g = crate::confinement::grants(&r, &reg.settings.baseline_tools);
        let dirs: Vec<(PathBuf, bool)> = std::iter::once((workspace, true)).chain(g.writable().map(|d| (d.clone(), false))).collect();
        // The limit counts from when the run was queued for the wait before its slot: it is one wait, not two (r11-2).
        let wait = GitWait::since(queued, r.automation.spec.timeout_secs());
        let mut waiting = false;
        loop {
            let holder = match self.git_look_once(run, &dirs).await? {
                Looked::Taken(look) => {
                    if waiting {
                        self.audit("hangar", "run.git_wait_over", format!("run:{}", run.id), json!({})).await;
                    }
                    return Ok(look);
                }
                Looked::Held(id) => id,
            };
            // Only a holder that armed the repository after the wait before the run's slot ended: it waits on, as it
            // waits for a slot, up to its own time limit (wiring9-5).
            self.git_wait_step(run, &holder, &mut waiting, &wait, cancel).await?;
        }
    }

    /// One look at the git folders for `run`, under the gate: what an earlier run left to put back is put back first, the
    /// copy is taken, and the record of what to put back is written, durably, before the run's tool starts. Held across
    /// processes (wiring9-1): a copy is never taken while another process's run has armed the repository.
    async fn git_look_once(&self, run: &Run, dirs: &[(PathBuf, bool)]) -> std::result::Result<Looked, GitRefusal> {
        let dirs = dirs.to_vec();
        let run_dir = self.inner.layout.run_dir(&run.id);
        let _gate = self.git_gate().await?;
        for (id, signals) in self.settle_pending_records(Some(&run.id)).await {
            if let Ok(other) = self.inner.store.get_run(&id).await {
                self.trip(&other, &signals).await;
            }
        }
        let (record, look) = tokio::task::spawn_blocking(move || {
            let mut look = GitLook::new();
            for (n, (d, own)) in dirs.into_iter().enumerate() {
                let taken = hangar_confine::gitsnap::take(
                    &d,
                    &run_dir.join(GIT_CONTROL).join(n.to_string()),
                    hangar_confine::links::SCAN_LIMIT,
                    hangar_confine::links::SCAN_TIME,
                );
                let before = match taken {
                    Ok(b) => Some(GitBefore {
                        folders: b.folders,
                        skipped: b.skipped,
                        snaps: b.snaps,
                        quarantine: run_dir.join(GIT_QUARANTINE).join(n.to_string()),
                    }),
                    // A look that cannot finish, a bound, an unreadable folder: the run does not start without a full copy.
                    Err(e) => return Err(GitRefusal::new(e.why.clone(), e.cause.remedy())),
                };
                look.push((d, own, before));
            }
            Ok((run_dir.join(GIT_RESETTLE), look))
        })
        .await
        .map_err(|e| {
            GitRefusal::new(
                format!("the look at the git folders could not finish ({e})"),
                "Retry the run; if it happens again, restart Hangar.",
            )
        })??;
        // Read AFTER the look and inside the gate: what another process recorded while this one was looking is seen.
        let others = self.pending_git_repos(&run.id).await;
        // A repository that still has what another run must put back is not copied: its state is not the owner's.
        for pending in &others {
            for path in &pending.paths {
                if !look.iter().filter_map(|(_, _, was)| was.as_ref()).flat_map(|b| &b.snaps).any(|snap| snap.path == *path) {
                    continue;
                }
                let id = &pending.id;
                if pending.alive != Alive::Dead {
                    // Running, here or in another process: this run waits for it.
                    return Ok(Looked::Held(id.clone()));
                }
                return Err(GitRefusal::new(
                    format!(
                        "the git folder {} still has what run {id} must put back (it could not be put back), and a copy of it now would keep what that run left",
                        hangar_confine::gitguard::tidy(&path.to_string_lossy(), hangar_confine::gitguard::NAME_SHOWN * 2)
                    ),
                    format!(
                        "Open run {id}: its item says what could not be put back. Fix that, or mark the item done to stop Hangar trying, then Retry the run."
                    ),
                ));
            }
        }
        // The copy is on the disk and the record of what to put back is written, durably, before the tool starts: a crash
        // from here on leaves what the next start puts back (wiring8-2).
        let pending = GitRecord { look: look.clone(), recorded_at_ms: disk_now_ms(), ..GitRecord::default() };
        let at = record.clone();
        match tokio::task::spawn_blocking(move || write_git_record(&at, &pending)).await {
            Ok(Ok(())) => Ok(Looked::Taken(look)),
            other => Err(GitRefusal::new(
                format!(
                    "Hangar could not record what it must put back in the git folders if the run changes them ({})",
                    other.map_or_else(|e| e.to_string(), |r| r.err().map(|e| e.to_string()).unwrap_or_default())
                ),
                hangar_confine::gitsnap::Cause::NoCopy.remedy(),
            )),
        }
    }

    /// Each folder the run may write with the names in it that lead out of
    /// it, before the run (#40 Y5-F01). The run's own workspace starts with
    /// none (Hangar made it: skills copied as files, `previous/` with its
    /// links turned to notes), so it is not looked through. Only AI-tool
    /// runs; off the async workers.
    pub(crate) async fn links_before(&self, run: &Run, workspace: PathBuf) -> LinkLook {
        let none = LinkLook { dirs: vec![], outside: Some(Default::default()) };
        if run.agent.is_none() {
            return none;
        }
        let reg = self.registry();
        let Some(r) = reg.resolve(&run.automation_id) else { return none };
        let g = crate::confinement::grants(&r, &reg.settings.baseline_tools);
        let dirs: Vec<PathBuf> = g.writable().cloned().collect();
        tokio::task::spawn_blocking(move || {
            let mut dirs: Vec<(PathBuf, LinksBefore)> = dirs
                .into_iter()
                .map(|d| {
                    let was =
                        hangar_confine::links::escaping_links(&d, hangar_confine::links::SCAN_LIMIT, hangar_confine::links::SCAN_TIME);
                    (d, was.into())
                })
                .collect();
            dirs.push((workspace, LinksBefore::Assumed));
            LinkLook::new(dirs)
        })
        .await
        .unwrap_or(none)
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Wait, holding no run slot, until no running run holds a record for a repository this run may write (#88 review,
    /// r10-2): a waiting run keeps neither a slot nor a permit from runs that do not touch the repository, and does not copy
    /// the repositories again on every poll. The copy is taken once, after this wait, by [`Self::git_before`].
    pub(crate) async fn git_wait_before_slot(
        &self,
        run: &Run,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> std::result::Result<crate::clock::Mono, GitRefusal> {
        let queued = self.inner.clock.mono();
        if run.agent.is_none() {
            return Ok(queued);
        }
        let reg = self.registry();
        let Some(r) = reg.resolve(&run.automation_id) else { return Ok(queued) };
        let dirs: Vec<PathBuf> = crate::confinement::grants(&r, &reg.settings.baseline_tools).writable().cloned().collect();
        let wait = GitWait::since(queued, r.automation.spec.timeout_secs());
        let mut waiting = false;
        loop {
            let Some(holder) = self.running_holder_of(&run.id, &dirs).await else {
                if waiting {
                    self.audit("hangar", "run.git_wait_over", format!("run:{}", run.id), json!({})).await;
                }
                return Ok(queued);
            };
            self.git_wait_step(run, &holder, &mut waiting, &wait, cancel).await?;
        }
    }

    /// A run that is still running, here or in another process, and holds a record for a git folder in or around one of
    /// `dirs`: its id. Cheap (no copy, no gate): an early answer that [`Self::git_look_once`] settles exactly.
    async fn running_holder_of(&self, asking: &str, dirs: &[PathBuf]) -> Option<String> {
        self.pending_git_repos(asking).await.into_iter().find_map(|p| {
            let near = p.paths.iter().any(|g| {
                let root = g.parent().unwrap_or(g);
                dirs.iter().any(|d| g.starts_with(d) || d.starts_with(root))
            });
            (p.alive != Alive::Dead && near).then_some(p.id)
        })
    }

    /// One step of a wait for another run's repository: said once, refused when the run's time limit has passed, and
    /// otherwise a pause (cancelled by `cancel`).
    async fn git_wait_step(
        &self,
        run: &Run,
        holder: &str,
        waiting: &mut bool,
        wait: &GitWait,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> std::result::Result<(), GitRefusal> {
        if !*waiting {
            *waiting = true;
            self.friction_run_waiting(run, "repository");
            self.audit("hangar", "run.waiting_git", format!("run:{}", run.id), json!({ "for": holder })).await;
        }
        let left = wait.limit.saturating_sub(self.inner.clock.mono().since(wait.started));
        if left.is_zero() {
            return Err(GitRefusal::new(
                format!(
                    "waited {} minutes for run {holder}, which was still using a git folder this run needs, and it had not finished",
                    wait.limit.as_secs() / 60
                ),
                format!("Retry the run once run {holder} has finished."),
            ));
        }
        tokio::select! {
            () = cancel.cancelled() => Err(GitRefusal { cancelled: true, ..GitRefusal::new("cancelled while it waited for another run", "") }),
            () = self.inner.clock.sleep(left.min(GIT_WAIT_EVERY)) => Ok(()),
        }
    }

    /// Links that lead out of a folder the run may write and are new or
    /// changed since before it (#40 Y5-F01): a symlink out, or a file with
    /// another name outside the folder, whose content a file tool may have
    /// written in place. They trip, whatever each tool enforced, and are
    /// listed (a link out that was there before and was removed or replaced during the run trips
    /// too: it may have been written through first), whatever the file's time says (a run can set it back). The one
    /// exemption: a new hard link whose other names are all inside the run's
    /// own folders (the workspace and its write grants) leads nowhere new. A
    /// folder that could not be looked through after the run, though it
    /// could before, trips too.
    pub(crate) async fn link_tripwires(before: LinkLook) -> Vec<Tripwire> {
        use hangar_confine::links::{Escape, SCAN_LIMIT, SCAN_TIME, escaping_links, new_or_changed};
        tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            let all: Vec<PathBuf> = before.dirs.iter().map(|(d, _)| d.clone()).collect();
            let outside_at_start = before.outside;
            let mut inside = None;
            for (dir, was) in before.dirs {
                let assumed = matches!(was, LinksBefore::Assumed);
                let was = match was {
                    LinksBefore::Looked(m) => m,
                    LinksBefore::Assumed => Default::default(),
                    LinksBefore::CouldNot => {
                        out.push(Tripwire::new(
                            tripwire::Kind::Unchecked,
                            dir.display().to_string(),
                            "too many entries, or a folder Hangar could not read, before the run, to look for links that lead out of it",
                        ));
                        continue;
                    }
                };
                let Some(now) = escaping_links(&dir, SCAN_LIMIT, SCAN_TIME) else {
                    let (kind, why) = if assumed {
                        (
                            tripwire::Kind::Unchecked,
                            "too many entries, or a folder Hangar could not read, after the run, to look for links that lead out of it",
                        )
                    } else {
                        (
                            tripwire::Kind::LinkedOut,
                            "could not be looked through after the run for links that lead out of it, though it could before",
                        )
                    };
                    out.push(Tripwire::new(kind, dir.display().to_string(), why));
                    continue;
                };
                for (path, escape) in new_or_changed(&was, &now) {
                    let made_inside =
                        !was.contains_key(path) && matches!(escape, Escape::HardLink { id, .. } if stays_in_run(&mut inside, &all, id));
                    // A name that was there and pointed at a file with no name outside the run's
                    // folders at the start, and still points at that same file: a change to the
                    // file (a rename of its other name changes its ctime) writes nothing outside.
                    // The file is the one the name pointed at BEFORE: a name swapped for a link to
                    // another file (`ln out/x tmp; mv tmp name`) is judged as the change it is.
                    let inside_at_start = matches!(
                        (was.get(path), escape),
                        (Some(Escape::HardLink { id: then, .. }), Escape::HardLink { id: now_id, .. })
                            if then == now_id && outside_at_start.as_ref().is_some_and(|o| !o.contains(then))
                    );
                    if !made_inside && !inside_at_start {
                        out.push(Tripwire::new(tripwire::Kind::LinkedOut, dir.join(path).display().to_string(), escape.describe()));
                    }
                }
                // A link out that was there before and is gone, or no longer a hard link (unlinked, or
                // replaced by a copy), may have been written through first, and the scan has nothing
                // left to compare: it trips. A tidy-up trips too, which is the accepted false alarm.
                for (path, escape) in &was {
                    // Only a file that had a name outside the run's folders: a link kept between the
                    // workspace and the grants, or between two grants, going leads nowhere out.
                    let led_out = matches!(escape, Escape::HardLink { id, .. } if outside_at_start.as_ref().is_none_or(|o| o.contains(id)));
                    if led_out && !now.contains_key(path) {
                        out.push(Tripwire::new(
                            tripwire::Kind::LinkedOut,
                            dir.join(path).display().to_string(),
                            "a hard link to a file outside the folder that was here before the run, and was removed or replaced during it",
                        ));
                    }
                }
            }
            out
        })
        .await
        .unwrap_or_default()
    }

    /// Git folders the run made (not there before it) in its workspace or a folder it may write. One that is plainly safe
    /// (`gitguard::plainly_safe`) is left alone; any other is set aside WHOLE with one rename of the git folder itself
    /// (`.git` -> `.git.hangar-quarantined-<run id>`, in the same parent; nothing inside is edited), and the `PlantedHook`
    /// tripwire says exactly what was set aside, why, and how to restore it (#88 T01-F002): no tool keeps `.git/config`
    /// read-only in a repository made during the run. A folder that could not be looked through after the run, though it
    /// could before, trips too (the run's own workspace is only flagged at the first settle, as for links: a folder the
    /// run locked or a large build is no sign of anything, and the settled workspace says which folder was not looked
    /// through; a re-settle always trips); one that could not before is flagged.
    ///
    /// `final_settle` is false when the processes of the run could not all be stopped first: a process that is still
    /// running may write again after this settle, so it is not trusted as final. Every new git folder is then named
    /// (whether or not anything was done in it) and the text says it will be settled again (#88 review, gitguard3-2).
    ///
    /// `only` is set for that second settle: it acts only on folders the run could have made (see [`Resettle`]).
    pub(crate) async fn git_tripwires(before: GitLook, run_id: String, final_settle: bool, only: Option<Resettle>) -> GitSettled {
        use hangar_confine::links::{SCAN_LIMIT, SCAN_TIME};
        const NOT_FINAL: &str = "settled while a process of the run could not be stopped, so this is not final: the folder is settled again once the process is gone";
        tokio::task::spawn_blocking(move || {
            let mut out = GitSettled { complete: true, ..GitSettled::default() };
            for (dir, own, was) in before {
                let Some(was) = was else {
                    out.signals.push(Tripwire::new(
                        tripwire::Kind::Unchecked,
                        dir.display().to_string(),
                        "too many entries, or a folder Hangar could not read, before the run, to look for git folders the run makes",
                    ));
                    continue;
                };
                let mut look = hangar_confine::gitguard::new_git_folders_skipping(&dir, &was.folders, SCAN_LIMIT, SCAN_TIME);
                // The run's own workspace is Hangar's: a folder the run locked there (`chmod 000`) is given back to its
                // owner (as when a workspace is removed) and the look is made again, so what is reachable is settled
                // and a repository beside the locked folder is not left unlooked (#88 review, cr-1).
                if own && matches!(&look, Ok((_, unread)) if !unread.is_empty()) && hangar_confine::tree::unlock_tree(&dir).is_ok() {
                    look = hangar_confine::gitguard::new_git_folders_skipping(&dir, &was.folders, SCAN_LIMIT, SCAN_TIME);
                }
                let new = match look {
                    Ok((new, unread)) => {
                        // A folder that is unreadable now and was not before (the run locked it) cannot have its git folders
                        // settled: no silent gap, the owner is told, the automation is held, and a re-settle keeps trying
                        // (executors6-1). One that was unreadable before too, and that the run could not write either, is
                        // no sign of anything (r7-5); one the owner could write was refused before the run.
                        let unseen: Vec<&PathBuf> = unread.iter().filter(|p| !was.skipped.contains(p)).collect();
                        out.complete &= unseen.is_empty();
                        out.signals.extend(unseen.into_iter().map(|p| {
                            Tripwire::new(
                                tripwire::Kind::PlantedHook,
                                p.display().to_string(),
                                "could not be read after the run, though it could before, so git folders in it were not looked at and nothing there was set aside: check it (give it back its permissions) before running git in it",
                            )
                        }));
                        new
                    }
                    Err(stop) => {
                        // A large build is no sign of anything in the run's own workspace (flagged, as for links), but any
                        // failure in a write grant or a re-settle is never only a flag.
                        let large = matches!(stop, hangar_confine::links::Stop::Entries(_) | hangar_confine::links::Stop::Time);
                        let kind = if own && only.is_none() && large { tripwire::Kind::Unchecked } else { tripwire::Kind::PlantedHook };
                        let why = "could not be looked through for git folders after the run, though it could before";
                        out.signals.push(Tripwire::new(kind, dir.display().to_string(), why));
                        out.complete = false;
                        continue;
                    }
                };
                // A repository that was there before the run: what the run changed in its control files is put back
                // (r7-1 to r7-4), also after a restart: the record of what to put back is kept until it was done, and a
                // new run never starts over a repository that still has one (wiring8-1, wiring8-2). The run's version of
                // everything is kept in the quarantine.
                let mut pointers: std::collections::BTreeSet<&std::path::Path> = Default::default();
                for (n, snap) in was.snaps.iter().enumerate() {
                    if snap.is_pointer() {
                        pointers.insert(snap.path.as_path());
                    }
                    let r = hangar_confine::gitsnap::restore(snap, &was.quarantine.join(n.to_string()), &run_id, true);
                    out.moved.extend(r.moved.iter().copied());
                    // An owner's repository replaced by another after the run was over is the owner's doing.
                    let owners_later = only.as_ref().is_some_and(|o| {
                        !own && r.changes.is_empty()
                            && r.failed.is_empty()
                            && r.gone.is_some()
                            && hangar_confine::gitguard::created_at(&snap.path).is_some_and(|t| t > o.cutoff)
                    });
                    if r.is_quiet() || owners_later {
                        continue;
                    }
                    out.complete &= r.failed.is_empty();
                    // At startup or on a later pass no run is writing: what differs may be the owner's own change (wiring9-4).
                    let said = if only.is_some() { r.describe_later() } else { r.describe() };
                    let said = if final_settle { said } else { format!("{said}. {NOT_FINAL}") };
                    out.signals.push(Tripwire::new(tripwire::Kind::PlantedHook, r.repo.display().to_string(), said));
                }
                // A `.git` file or link was judged by its text, whatever the inode: it is not a new repository.
                let new: Vec<_> = new.into_iter().filter(|(p, _)| !pointers.contains(p.as_path())).collect();
                let mut mine: Vec<PathBuf> = Vec::new();
                for (path, id) in new {
                    if let Some(only) = &only {
                        if id.is_some_and(|i| only.moved.contains(&i)) || hangar_confine::gitguard::inside_set_aside(&dir, &path, &only.moved) {
                            continue;
                        }
                        // The run's own workspace holds only what the run made (nobody else works there), whenever it was
                        // made: a process kept running after the first settle. Only a folder the run may write that is
                        // the owner's too needs the time (settle4-3, whole6-3).
                        if !own && !only.known.contains(&(path.clone(), id)) {
                            match hangar_confine::gitguard::created_at(&path) {
                                Some(t) if t <= only.cutoff => {}
                                Some(_) => {
                                    // At startup the cutoff is only when the record was written, and a process that has
                                    // just been stopped may have worked on after it: the owner is told, never left to
                                    // find a note in the audit log.
                                    if only.at_startup {
                                        out.signals.push(Tripwire::new(
                                            tripwire::Kind::PlantedHook,
                                            path.display().to_string(),
                                            "a git folder made after the run's first settle, which may be the owner's or a process of the run's: it was not touched; check it before running git there",
                                        ));
                                    }
                                    out.skipped.push(path);
                                    continue;
                                }
                                None => {
                                    out.signals.push(Tripwire::new(
                                        tripwire::Kind::PlantedHook,
                                        path.display().to_string(),
                                        "a git folder that may be the run's: Hangar could not tell when it was made, so it was not touched; check it before running git there",
                                    ));
                                    continue;
                                }
                            }
                        }
                    }
                    mine.push(path);
                }
                let done = hangar_confine::gitguard::settle_folders(&dir, &mine, &run_id, SCAN_LIMIT, SCAN_TIME);
                out.complete &= done.iter().all(|s| s.failed.is_none());
                out.moved.extend(done.iter().filter(|s| s.moved_to.is_some()).filter_map(|s| s.id));
                let named: Vec<PathBuf> = done.iter().map(|s| s.git.clone()).collect();
                out.signals.extend(done.into_iter().map(|s| {
                    let said = s.describe();
                    let said = if final_settle { said } else { format!("{said}. {NOT_FINAL}") };
                    Tripwire::new(tripwire::Kind::PlantedHook, s.git.display().to_string(), said)
                }));
                if !final_settle {
                    out.signals.extend(
                        mine.into_iter()
                            .filter(|g| !named.contains(g))
                            .map(|g| Tripwire::new(tripwire::Kind::PlantedHook, g.display().to_string(), NOT_FINAL)),
                    );
                }
            }
            out
        })
        .await
        .unwrap_or_default()
    }

    /// The gate of the look at the git folders: one at a time in this process, and an exclusive `flock` on
    /// `state/git-gate.lock` against other processes on the home (the operating system lets it go when a process dies).
    pub(crate) async fn git_gate(&self) -> std::result::Result<GitGate<'_>, GitRefusal> {
        self.git_gate_within(GATE_TRIES).await
    }

    /// A pause before a lock another process holds is tried again: on the engine's clock, so a test moves it on by
    /// advancing a manual clock, and also on the real one, because the lock is a real process's and is let go in real time
    /// whatever clock the engine reads (#88 review, r10-5).
    pub(crate) async fn lock_pause(&self, d: std::time::Duration) {
        tokio::select! {
            () = self.inner.clock.sleep(d) => {}
            () = tokio::time::sleep(d) => {}
        }
    }

    /// [`Self::git_gate`] with the most tries given.
    async fn git_gate_within(&self, tries: usize) -> std::result::Result<GitGate<'_>, GitRefusal> {
        let local = self.inner.git_gate.lock().await;
        let path = self.inner.layout.git_gate_lock();
        for _ in 0..tries {
            match crate::engine::lock_slot(&path) {
                Ok(Some(file)) => return Ok(GitGate { _local: local, _file: file }),
                Ok(None) => self.lock_pause(GATE_EVERY).await,
                Err(e) => {
                    return Err(GitRefusal::new(
                        format!("Hangar could not lock {} ({e}), so it cannot look at the git folders", path.display()),
                        "Check that Hangar's `state/` folder is writable, then Retry the run.",
                    ));
                }
            }
        }
        Err(GitRefusal::new(
            "another Hangar process on this home has been looking at git folders for a long time, so this run could not take its turn",
            "Retry the run.",
        ))
    }

    /// The record of a run that finished its settle for good is deleted: nothing is pending for it any more.
    pub(crate) async fn clear_git_pending(&self, run_id: &str) {
        let record = self.inner.layout.run_dir(run_id).join(GIT_RESETTLE);
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_file(record)).await;
    }

    /// The runs whose record of what to put back is still there and still counts, other than `except`: whether each is
    /// running and the git folders it holds a copy of. A record that cannot be read counts, with no folders; one the owner
    /// gave up on (its item was resolved) does not count any more (wiring9-3).
    pub(crate) async fn pending_git_repos(&self, except: &str) -> Vec<Pending> {
        let mut out = Vec::new();
        for id in self.pending_git_ids(Some(except)) {
            if self.release_if_given_up(&id).await {
                continue;
            }
            let (alive, _lock) = self.holder_of(&id).await;
            let record = self.inner.layout.run_dir(&id).join(GIT_RESETTLE);
            let paths = tokio::task::spawn_blocking(move || {
                read_git_record(&record)
                    .map(|r| r.look.into_iter().filter_map(|(_, _, was)| was).flat_map(|b| b.snaps).map(|s| s.path).collect())
                    .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            out.push(Pending { id, alive, paths });
        }
        out
    }

    /// Whether the run `id` is running, in this process or another: this process's `active` runs, and the lock of the slot
    /// its record says it works in (`flock`, held for as long as the run's process lives, as the run slots are) when the
    /// slot's lock file names this run. A slot another run holds is not this run's. When the run is dead and the slot is
    /// free, the slot's lock is given back held, so the caller settles the run with nothing else taking the slot.
    pub(crate) async fn holder_of(&self, id: &str) -> (Alive, Option<std::fs::File>) {
        if self.inner.active.lock().map(|a| a.contains_key(id)).unwrap_or(true) {
            return (Alive::Here, None);
        }
        let record = self.inner.layout.run_dir(id).join(GIT_RESETTLE);
        let slot = tokio::task::spawn_blocking(move || {
            read_git_record(&record).and_then(|r| {
                r.look.iter().filter(|(_, own, _)| *own).find_map(|(dir, _, _)| {
                    let name = dir.parent()?.file_name()?.to_str()?;
                    name.strip_prefix(hangar_core::layout::LIVE_SLOT_PREFIX)?.parse::<usize>().ok()
                })
            })
        })
        .await
        .unwrap_or_default();
        let Some(n) = slot else { return (Alive::Dead, None) };
        // A lock can stay held for a moment by a process between `fork` and `exec` (see `RunSlot::take`): it is tried
        // again before the run is taken for alive.
        let slot_file = self.inner.layout.slot_lock(n);
        for _ in 0..SLOT_PROBES {
            match crate::engine::lock_slot(&slot_file) {
                Ok(Some(lock)) => return (Alive::Dead, Some(lock)),
                // Held, and the lock file names ANOTHER run: slots are reused as soon as they are free, so the run `id` is
                // not the one holding it (#88 review, r10-1). A held lock whose file names nobody (empty, unreadable) may
                // be the run's: it is taken for alive (r11-1), never for dead on a guess.
                Ok(None) => match crate::engine::slot_owner(&slot_file) {
                    crate::engine::SlotOwner::Names(owner) if owner != id => return (Alive::Dead, None),
                    _ => self.lock_pause(SLOT_PROBE_EVERY).await,
                },
                // The lock cannot be tried: a run is not taken for dead on a guess.
                Err(_) => break,
            }
        }
        (Alive::Elsewhere, None)
    }

    /// The ids of the runs with a record in their folder.
    fn pending_git_ids(&self, except: Option<&str>) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.inner.layout.runs()) else { return vec![] };
        let mut ids: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().join(GIT_RESETTLE).exists())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|id| Some(id.as_str()) != except)
            .collect();
        ids.sort();
        ids
    }

    /// A record that keeps failing was told to the owner in an item (wiring9-3). Once that item is resolved (or gone), the
    /// owner has decided: the record is kept as evidence, and no longer blocks a run or is applied again. True when it
    /// was given up.
    async fn release_if_given_up(&self, id: &str) -> bool {
        let record = self.inner.layout.run_dir(id).join(GIT_RESETTLE);
        let at = record.clone();
        let Some(item) = tokio::task::spawn_blocking(move || read_git_record(&at).and_then(|r| r.stuck_item)).await.unwrap_or_default()
        else {
            return false;
        };
        let open = match self.inner.store.get_item(&item).await {
            Ok(i) => !i.status.is_resolved(),
            Err(hangar_store::StoreError::NotFound(_)) => false,
            // Not known: not given up on a guess.
            Err(_) => true,
        };
        if open {
            return false;
        }
        self.release_record(id, "the owner resolved the item about it").await
    }

    /// Keep the record of `run_id` as evidence and stop applying it and blocking runs for it.
    async fn release_record(&self, run_id: &str, why: &'static str) -> bool {
        let run_dir = self.inner.layout.run_dir(run_id);
        let (from, to) = (run_dir.join(GIT_RESETTLE), run_dir.join(GIT_RESETTLE_RELEASED));
        let moved = tokio::task::spawn_blocking(move || std::fs::rename(from, to)).await;
        if !matches!(moved, Ok(Ok(()))) {
            return false;
        }
        if let Ok(mut said) = self.inner.git_pending_said.lock() {
            said.remove(run_id);
        }
        tracing::warn!("run {run_id}: the git folders' record is given up ({why}); the repositories are as they are");
        self.audit("hangar", "run.git_resettle_released", format!("run:{run_id}"), json!({ "why": why })).await;
        true
    }

    /// A record whose restore keeps failing is told to the owner once, as a required item that names the git folders and
    /// what could not be put back, and says how to stop Hangar trying (resolve it). A later pass that finishes resolves it
    /// itself. The item carries its own tag, so no closer of a run's engine items (a successful retry) resolves it: only the owner, or a restore that finished, does (#88 review, r10-4). An eval run or a run with no row gets an item with no run.
    async fn report_stuck_record(&self, run_id: &str, signals: &[Tripwire]) {
        let record = self.inner.layout.run_dir(run_id).join(GIT_RESETTLE);
        let at = record.clone();
        let Some(mut rec) = tokio::task::spawn_blocking(move || read_git_record(&at)).await.unwrap_or_default() else { return };
        if rec.stuck_item.is_some() {
            return;
        }
        // An eval run has no place in the owner's lists, but what it left in a repository is still the owner's to know: its
        // item names the run without belonging to it, like one for a run whose row is gone (#88 review, r10-3).
        let run = self.inner.store.get_run(run_id).await.ok().filter(|r| !r.is_eval());
        let now = self.now();
        let how = Some(
            "Fix what is named below (a folder or file Hangar cannot change: its permissions, or a file that is locked): Hangar puts the files back on its next pass. If you will look after the repository yourself, mark this done: Hangar then stops trying and stops holding back runs that use it."
                .to_string(),
        );
        let mut item = match &run {
            Some(run) => ActionItem {
                tags: vec![GIT_STUCK_TAG.into()],
                ..crate::runner::engine_item(
                    now,
                    run,
                    format!("Hangar could not put back git changes after: {}", crate::runner::first_line(&run.title)),
                    how,
                )
            },
            // The run's row is gone: the item still tells the owner, with no run to open.
            None => ActionItem {
                id: hangar_core::model::new_id(),
                run_id: None,
                case_id: None,
                automation_id: None,
                title: format!("Hangar could not put back git changes after run {run_id}"),
                detail: String::new(),
                priority: Priority::Required,
                owner: hangar_core::enums::Owner::Me,
                status: ItemStatus::Open,
                tags: vec![GIT_STUCK_TAG.into()],
                due: None,
                source_url: None,
                how,
                prompt: None,
                blocked_on: None,
                drop_reason: None,
                triage: hangar_core::model::Triage { state: hangar_core::enums::TriageState::None, ..Default::default() },
                created_at: now,
                updated_at: now,
                resolved_at: None,
            },
        };
        item.detail = signals.iter().map(|t| format!("{}: {}", t.call, t.source)).collect::<Vec<_>>().join("\n");
        let id = item.id.clone();
        if self.inner.store.save_item(item).await.is_err() {
            return;
        }
        rec.stuck_item = Some(id);
        let _ = tokio::task::spawn_blocking(move || write_git_record(&record, &rec)).await;
        self.inner.bus.publish("item", None);
        self.audit("hangar", "run.git_resettle_stuck", format!("run:{run_id}"), json!({})).await;
    }

    /// A record that finally completed closes the item that told the owner it was stuck.
    async fn close_stuck_item(&self, item: &str) {
        let now = self.now();
        let _ = self
            .inner
            .store
            .modify_item(item, move |i| {
                if i.status.is_resolved() {
                    return Err("already resolved".into());
                }
                i.status = ItemStatus::Done;
                i.resolved_at = Some(now);
                i.updated_at = now;
                Ok(())
            })
            .await;
        self.inner.bus.publish("item", None);
    }

    /// Apply the record of every run that is not running, in this process or another, and no longer has a live process: what
    /// a crash, a restart or a restore that failed left to put back goes back before any new run of the home starts and
    /// on every pass of the scheduler, in any process (#88 review, wiring8-1, wiring8-2, wiring9-2). A run killed in another
    /// process is known by its slot's lock being free: what it left in `live/` is stopped and settled like at startup. What
    /// was done, by run, for the caller to trip the run with.
    pub(crate) async fn settle_pending_records(&self, except: Option<&str>) -> Vec<(String, Vec<Tripwire>)> {
        let mut out = Vec::new();
        for id in self.pending_git_ids(except) {
            if self.release_if_given_up(&id).await {
                continue;
            }
            let (alive, lock) = self.holder_of(&id).await;
            if alive != Alive::Dead {
                continue;
            }
            // The slot is held (`lock`) while the run is settled: nothing starts in it meanwhile.
            // What the dead run left running is stopped first, as at startup; its folder in `live/` is moved into its
            // run's records by the next start.
            if self.inner.layout.live_runs().iter().any(|(i, _)| *i == id) {
                let run = self.inner.store.get_run(&id).await.ok();
                if let Err(e) = self.stop_survivors(&id, run.as_ref()).await {
                    tracing::warn!("run {id}: processes it left could not all be stopped, so its git folders are not put back yet: {e}");
                    continue;
                }
            }
            // Already under the gate of the look (`git_look_once`).
            let signals = self.resettle_git_signals_held(&id, None).await;
            drop(lock);
            if !signals.is_empty() {
                out.push((id, signals));
            }
        }
        out
    }

    /// Record that the git folders of `run_id` must be settled again ([`GIT_RESETTLE`]): what they were before the run,
    /// the ones that are new now (the run's, for certain) and the time; a tripwire when the record could not be written
    /// (the owner is then told to check them).
    pub(crate) async fn record_git_resettle(&self, run_id: &str, look: GitLook) -> Option<Tripwire> {
        use hangar_confine::links::{SCAN_LIMIT, SCAN_TIME};
        let run_dir = self.inner.layout.run_dir(run_id);
        let record = run_dir.join(GIT_RESETTLE);
        let recorded_at_ms = disk_now_ms();
        let written = tokio::task::spawn_blocking(move || {
            let known = look
                .iter()
                .filter_map(|(dir, _, was)| {
                    hangar_confine::gitguard::new_git_folders_skipping(dir, &was.as_ref()?.folders, SCAN_LIMIT, SCAN_TIME)
                        .ok()
                        .map(|(new, _)| new)
                })
                .flatten()
                .collect();
            write_git_record(&record, &GitRecord { look, recorded_at_ms, known, ..GitRecord::default() })
        })
        .await;
        match written {
            Ok(Ok(())) => None,
            _ => Some(Tripwire::new(
                tripwire::Kind::PlantedHook,
                run_dir.display().to_string(),
                "git folders were settled while a process of the run could not be stopped, and Hangar could not record that they must be settled again: check them",
            )),
        }
    }

    /// Note in the record of `run_id` which git folders the first settle set aside, so a second settle never sets them
    /// aside again. Nothing to do when there is no record.
    pub(crate) async fn record_git_moved(&self, run_id: &str, moved: Vec<hangar_confine::gitguard::FolderId>) {
        let record = self.inner.layout.run_dir(run_id).join(GIT_RESETTLE);
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(mut rec) = read_git_record(&record) {
                rec.moved.extend(moved);
                let _ = write_git_record(&record, &rec);
            }
        })
        .await;
    }

    /// Settle again the git folders of a run whose first settle was not final (a process of the run could not be stopped
    /// then, [`GIT_RESETTLE`]); called once the processes are gone, in the same process or after a restart. It acts only
    /// on folders the run could have made: those new at the first look, and any other new one made before `stopped_at`
    /// (the moment the processes were confirmed stopped; at startup `None`, and the record's own time), never an owner's
    /// repository made later (settle4-3). Returns what was done, for the caller to trip the run with. The record is
    /// removed only once every folder was looked through and every set-aside that was needed was done; otherwise it is
    /// kept, so the next retry or start tries again (settle4-4).
    ///
    /// It takes the gate of the look (across processes) for as long as it puts folders back: a run of another process
    /// that takes its copy of the same repository waits for it, never copying files that are being rewritten (#88 review,
    /// lifecycle2-1). When the gate cannot be had the record is kept for the next try and the owner is told.
    pub(crate) async fn resettle_git_signals(&self, run_id: &str, stopped_at: Option<std::time::SystemTime>) -> Vec<Tripwire> {
        if std::fs::symlink_metadata(self.inner.layout.run_dir(run_id).join(GIT_RESETTLE)).is_err() {
            return vec![];
        }
        let _gate = match self.git_gate().await {
            Ok(g) => g,
            Err(refusal) => {
                tracing::warn!("run {run_id}: git folders could not be settled again now: {}", refusal.why);
                return vec![Tripwire::new(
                    tripwire::Kind::PlantedHook,
                    self.inner.layout.run_dir(run_id).display().to_string(),
                    format!(
                        "git folders settled while a process of the run could not be stopped were not settled again yet: {}; the record is kept and they are tried again",
                        refusal.why
                    ),
                )];
            }
        };
        self.resettle_git_signals_held(run_id, stopped_at).await
    }

    /// [`Self::resettle_git_signals`] by a caller that already holds the gate of the look.
    pub(crate) async fn resettle_git_signals_held(&self, run_id: &str, stopped_at: Option<std::time::SystemTime>) -> Vec<Tripwire> {
        let run_dir = self.inner.layout.run_dir(run_id);
        let record = run_dir.join(GIT_RESETTLE);
        if std::fs::symlink_metadata(&record).is_err() {
            return vec![];
        }
        let Some(rec) = read_git_record(&record) else {
            tracing::error!("run {run_id}: the record of git folders to settle again cannot be read; they were settled once, not for good");
            // Kept as evidence, never deleted; moved so it is said once, not at every retry.
            let _ = std::fs::rename(&record, run_dir.join(GIT_RESETTLE_UNREADABLE));
            self.audit("hangar", "run.git_resettle_unreadable", format!("run:{run_id}"), json!({})).await;
            return vec![Tripwire::new(
                tripwire::Kind::PlantedHook,
                run_dir.display().to_string(),
                "git folders settled while a process of the run could not be stopped were not settled again: the record of them cannot be read (kept as git-resettle.unreadable.json)",
            )];
        };
        let stuck_item = rec.stuck_item.clone();
        let cutoff = stopped_at.unwrap_or(std::time::UNIX_EPOCH + std::time::Duration::from_millis(rec.recorded_at_ms));
        let only = Resettle {
            cutoff,
            at_startup: stopped_at.is_none(),
            known: rec.known.into_iter().collect(),
            moved: rec.moved.into_iter().collect(),
        };
        let settled = Self::git_tripwires(rec.look, run_id.to_string(), true, Some(only)).await;
        if settled.complete {
            let _ = std::fs::remove_file(&record);
            if let Some(item) = stuck_item {
                self.close_stuck_item(&item).await;
            }
        } else {
            tracing::warn!("run {run_id}: git folders could not all be settled again; the record is kept to try again");
            // Told once, as an item the owner can resolve; never a repository blocked for good with nobody told (wiring9-3).
            self.report_stuck_record(run_id, &settled.signals).await;
        }
        let said: Vec<String> = settled.signals.iter().map(|t| format!("{}: {}", t.call, t.source)).collect();
        let skipped: Vec<String> = settled.skipped.iter().map(|p| p.display().to_string()).collect();
        self.audit(
            "hangar",
            "run.git_resettled",
            format!("run:{run_id}"),
            json!({ "folders": settled.signals.len(), "complete": settled.complete, "said": said, "left_alone_made_later": skipped }),
        )
        .await;
        settled.signals
    }

    /// AI-tool config that appeared or changed during the run, in its
    /// workspace or a folder it may write, at any depth and in any spelling,
    /// whatever the tool enforced (#37). A folder that could not be looked
    /// through after the run, though it could before, trips too: a run must
    /// not hide a change by growing a folder or locking part of it.
    pub(crate) async fn config_tripwires(before: ConfigLook) -> Vec<Tripwire> {
        tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            for (dir, was) in before {
                let Some(was) = was else {
                    out.push(Tripwire::new(
                        tripwire::Kind::Unchecked,
                        dir.display().to_string(),
                        format!("more than {CONFIG_SCAN_LIMIT} entries, or a folder Hangar could not read, before the run"),
                    ));
                    continue;
                };
                let Some(now) = hangar_confine::confinement::tool_config_under(&dir, CONFIG_SCAN_LIMIT) else {
                    out.push(Tripwire::new(
                        tripwire::Kind::PlantedHook,
                        dir.display().to_string(),
                        "could not be looked through after the run (too many entries, or a folder locked), though it could before",
                    ));
                    continue;
                };
                // Files that are new or changed (a folder alone holds nothing to
                // load), named by the config entry they are in. Claude Code
                // itself keeps `.claude/.cc-writes` in the folder it runs in.
                let tops: std::collections::BTreeSet<PathBuf> = now
                    .iter()
                    .filter(|(p, s)| s.file && was.get(*p) != Some(s) && p.as_path() != std::path::Path::new(CLAUDE_OWN))
                    .map(|(p, _)| {
                        let mut top = PathBuf::new();
                        for c in p.components() {
                            top.push(c);
                            let c = c.as_os_str().to_string_lossy();
                            if hangar_confine::confinement::is_tool_config(&c) {
                                return top;
                            }
                            // A repository's config or hooks (#38), named as such.
                            if hangar_confine::confinement::is_git_dir(&c) {
                                return p.clone();
                            }
                        }
                        // A git folder known by its shape (bare, or one the run made).
                        p.clone()
                    })
                    .collect();
                for p in tops {
                    out.push(Tripwire::new(
                        tripwire::Kind::PlantedHook,
                        dir.join(p).display().to_string(),
                        "appeared or changed during the run where it may write; a later session there loads it (another run or session using that folder at the same time would show here too)",
                    ));
                }
            }
            out
        })
        .await
        .unwrap_or_default()
    }
}

impl Engine {
    /// [`Engine::settle_pending_records`] for the live engine, each run tripped with what was done for it (the run's row may
    /// be gone: then it is audited, so the owner can find out).
    pub(crate) async fn settle_pending_git(&self) {
        for (id, signals) in self.settle_pending_records(None).await {
            // The same words as the last pass for the same run are not said again.
            let said: String = signals.iter().map(|t| format!("{}: {}", t.call, t.source)).collect::<Vec<_>>().join("\n");
            let again =
                self.inner.git_pending_said.lock().map(|mut m| m.insert(id.clone(), said.clone()).as_deref() == Some(said.as_str()));
            if again.unwrap_or(false) {
                continue;
            }
            match self.inner.store.get_run(&id).await {
                Ok(run) => self.scope_of(&run).trip(&run, &signals).await,
                Err(_) => {
                    tracing::warn!("run {id}: git folders were put back but the run no longer exists: {signals:?}");
                    let said: Vec<String> = signals.iter().map(|t| format!("{}: {}", t.call, t.source)).collect();
                    self.audit("hangar", "run.git_resettled_unattributed", format!("run:{id}"), json!({ "said": said })).await;
                }
            }
        }
    }
}

impl RunEngine {
    /// The signals in a run's transcript (tripping and flag-only).
    pub(crate) fn transcript_tripwires(&self, run: &Run) -> Vec<Tripwire> {
        let reg = self.registry();
        let transcript =
            crate::workspace::read_transcript_text(&self.inner.layout.run_dir(&run.id).join(crate::workspace::TRANSCRIPT_FILE));
        // A line that could not be written is a sign that may be missing from
        // what is scanned below: say so, and hold like an unverifiable run (#40 X1-F02).
        let lost = self.inner.transcript_lost.lock().map(|mut s| s.remove(&run.id)).unwrap_or(false);
        let gap = lost.then(|| {
            Tripwire::new(
                tripwire::Kind::Unrecorded,
                "part of the transcript was not written",
                "the disk may be full, the file unwritable or the transcript past its size limit: signs in the missing part could not be looked for",
            )
        });
        if transcript.is_empty() {
            return gap.into_iter().collect();
        }
        let root = self.inner.layout.root().to_path_buf();
        let real = root.canonicalize().ok().filter(|r| *r != root);
        let homes: Vec<std::path::PathBuf> = std::iter::once(root.clone()).chain(real).collect();
        let granted = reg
            .resolve(&run.automation_id)
            .map(|r| crate::confinement::grants(&r, &reg.settings.baseline_tools).connector_tools.into_iter().collect())
            .unwrap_or_default();
        let outward = reg
            .actions
            .values()
            .filter_map(|a| match &a.kind {
                ActionKind::Agent { send, draft, .. } => Some(send.iter().chain(draft).cloned().collect::<Vec<_>>()),
                // A page action's write and Undo tools are outward too: a run that calls one itself has written
                // without a draft (#90).
                ActionKind::Page { provider, connector, .. } => {
                    let tools = self.inner.page_providers.get(*provider)?.tools(connector, &reg.connectors.get(connector)?.levels).ok()?;
                    Some(tools.create.into_iter().chain(tools.update).chain(tools.undo).collect::<Vec<_>>())
                }
                _ => None,
            })
            .flatten()
            .collect();
        let workspace = self.inner.layout.live_dir(&run.id);
        let cx = Context {
            homes,
            workspace: &workspace,
            run_id: &run.id,
            user_home: std::env::var_os("HOME").map(Into::into),
            granted,
            outward,
        };
        let mut signals = tripwire::scan(&transcript, &cx);
        let (_, _, _, refused) = crate::overview_run::scan(&transcript, &crate::overview_run::granted_programs(&reg, &run.automation_id));
        signals.extend(tripwire::burst(&refused));
        signals.extend(gap);
        signals
    }

    /// Act on a run's signals: hold the automation if any trips, flag the
    /// case, add an item for the owner, audit and notify. The hold is
    /// written first: it is the safe half if Hangar stops half-way.
    pub(crate) async fn trip(&self, run: &Run, signals: &[Tripwire]) {
        if signals.is_empty() {
            return;
        }
        // An eval run's signs fail the eval; its input was the owner's own
        // file, so nothing real is held, flagged or put in the Inbox (#3).
        if run.is_eval() {
            self.note_eval_trips(run, signals).await;
            return;
        }
        let trips = signals.iter().any(Tripwire::trips);
        let mut item = crate::runner::engine_item(
            self.now(),
            run,
            format!("Check run {} for possible prompt injection", crate::runner::first_line(&run.title)),
            Some(if trips {
                "Open the run: it lists what tripped and the outside text it read just before. Not an attack lifts the hold; its drafts stay in the Inbox for you.".into()
            } else {
                "Open the run: the signs are listed there. Drafts from its case wait for you until you decide.".into()
            }),
        );
        item.tags = vec![TRIPWIRE_TAG.into()];
        item.priority = if trips { Priority::Required } else { Priority::Recommended };
        item.detail = signals.iter().map(|s| format!("{}: {}", s.label, s.call)).collect::<Vec<_>>().join("\n");
        // The hold, the case flag and the item are written together: a look at the automation never finds the hold
        // without the item that asks for it, or the item without the hold (#88 T07-F004).
        let hold = trips.then_some((run.automation_id.as_str(), run.id.as_str()));
        let flag = run.case_id.as_deref().map(|case| (case, FLAG));
        if let Err(e) = self.inner.store.record_signs(hold, flag, vec![item.clone()]).await {
            // The hold is the safe half: each part is still tried on its own.
            tracing::warn!("could not record the signs together: {e}");
            if trips {
                let _ = self.inner.store.trip(&run.automation_id, &run.id).await.inspect_err(|e| tracing::warn!("could not hold: {e}"));
            }
            if let Some(case_id) = &run.case_id {
                let _ =
                    self.inner.store.set_case_flag(case_id, Some(FLAG.into())).await.inspect_err(|e| tracing::warn!("could not flag: {e}"));
            }
            let _ = self.inner.store.save_items(vec![item]).await.inspect_err(|e| tracing::warn!("could not save the item: {e}"));
        }
        if trips {
            self.hold_sending(&run.automation_id).await;
            self.friction_run_waiting(run, "hold");
        }
        self.audit(
            &run.automation_id,
            if trips { "run.tripped" } else { "run.flagged" },
            format!("run:{}", run.id),
            json!({ "signals": signals }),
        )
        .await;
        self.alert(
            Alert::new(AlertKind::Held, Rules::critical().about_need(&format!("held:{}", run.automation_id), Some(&run.id)))
                .of(&run.automation_id)
                .at(format!("runs/{}", run.id)),
            &format!("Possible prompt injection: {}", run.title),
            &if trips {
                format!("{} is held until you look at the run.", run.automation_id)
            } else {
                "The run is flagged; see why on its page.".into()
            },
        );
        self.inner.bus.publish("automation", Some(&run.automation_id));
        self.inner.bus.publish("item", None);
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Drafts of this automation waiting out their undo window go back to
    /// the Inbox (compare-and-set: a send that already claimed one wins).
    pub(crate) async fn hold_sending(&self, automation_id: &str) {
        let sending = self
            .inner
            .store
            .list_drafts(DraftFilter { statuses: vec![DraftStatus::Sending], uncapped: true, ..Default::default() })
            .await
            .unwrap_or_default();
        for d in sending.into_iter().filter(|d| d.automation_id == automation_id) {
            if self.inner.store.transition_draft(&d.id, DraftStatus::Sending, DraftStatus::Pending).await.unwrap_or(false) {
                let mut d = d.clone();
                d.status = DraftStatus::Pending;
                d.send_at = None;
                d.decided_at = None;
                d.outcome =
                    Some("Stopped before sending: this automation is held after possible prompt injection. Nothing was sent.".into());
                let _ = self.inner.store.update_draft(d.clone(), DraftStatus::Pending).await;
                self.countdown_returned(&d.id, "its automation was held").await;
                self.undone_remote(&d.id).await;
                self.inner.bus.publish("draft", Some(&d.id));
            }
        }
    }

    /// Whether nothing from this run may be carried out on its own.
    pub(crate) async fn held(&self, run: &Run) -> bool {
        // A state Hangar cannot read is taken as held: it fails closed, like
        // the case flag below (#40 RUN-F10).
        let Ok(state) = self.inner.store.trigger_state(&run.automation_id).await else { return true };
        let flagged = match &run.case_id {
            Some(c) => self.inner.store.get_case(c).await.map(|c| c.flag.is_some()).unwrap_or(true),
            None => false,
        };
        state.tripped_by.is_some() || flagged
    }

    /// Refuse to start a run of a held automation.
    pub(crate) async fn refuse_if_held(&self, automation_id: &str) -> Result<()> {
        let state = self.inner.store.trigger_state(automation_id).await?;
        let Some(run_id) = state.tripped_by else { return Ok(()) };
        let title = self.inner.store.get_run(&run_id).await.map(|r| r.title).unwrap_or(run_id);
        Err(EngineError::Conflict(format!(
            "{automation_id} is held after possible prompt injection in run “{title}”: open that run to decide."
        )))
    }

    /// Whether a run ever tripped (its workspace is not carried into a re-run).
    pub(crate) async fn tripped(&self, run_id: &str) -> bool {
        self.inner
            .store
            .list_audit(hangar_store::AuditFilter {
                subject: Some(format!("run:{run_id}")),
                action_prefix: Some(TRIP_ACTIONS.into()),
                ..Default::default()
            })
            .await
            // A record that cannot be read counts as tripped: it fails closed.
            .map_or(true, |a| a.iter().any(|e| e.action == "run.tripped"))
    }

    /// The owner looked at a run that tripped or was flagged and found it is
    /// not an attack: its items are done, its case's flag is cleared, and
    /// the automation's hold is lifted once no other such run waits for a
    /// look (it is handed to that run otherwise). Drafts stay in the Inbox.
    pub async fn not_an_attack(&self, run_id: &str) -> Result<Run> {
        let run = self.inner.store.get_run(run_id).await?;
        let open = |f: ItemFilter| async move {
            self.inner.store.list_items(f).await.map(|v| v.into_iter().filter(|i| !i.status.is_resolved()).collect::<Vec<_>>())
        };
        let mine = open(ItemFilter { run_id: Some(run.id.clone()), tag: Some(TRIPWIRE_TAG.into()), ..Default::default() }).await?;
        let state = self.inner.store.trigger_state(&run.automation_id).await?;
        if mine.is_empty() && state.tripped_by.as_deref() != Some(run_id) {
            return Err(EngineError::Conflict("this run is not waiting for a look".into()));
        }
        for i in &mine {
            self.close_item_if_open(&i.id, ItemStatus::Done, None).await;
        }
        // The case stays flagged while another run's signs on it are unreviewed,
        // flag-only ones included (#40 OUT-F12).
        if let Some(case_id) = &run.case_id {
            self.inner.store.clear_case_flag_unless_waiting(case_id, TRIPWIRE_TAG).await?;
        }
        // Another run of this automation that tripped and still waits keeps it held. Decided where it is written, from what
        // is stored then: a run that tripped a moment ago is seen (#88 T07-F004).
        let next = match self.inner.store.lift_hold(&run.automation_id, run_id, TRIPWIRE_TAG).await? {
            Some(next) => {
                self.friction_hold_released(&run, self.now() - run.finished_at.unwrap_or(run.created_at), None);
                next
            }
            None => None,
        };
        self.audit("me", "run.not_an_attack", format!("run:{run_id}"), json!({ "still_held_for": next })).await;
        self.refresh_closure(run_id).await;
        self.inner.bus.publish("automation", Some(&run.automation_id));
        self.inner.bus.publish("item", None);
        self.inner.store.get_run(run_id).await.map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn only_the_owners_own_words_name_an_auto_drafts_recipients() {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            t.path().join("actions.yaml"),
            "reply:\n  name: Reply\n  type: agent\n  connector: gmail\n  send: mcp__g__reply\n  instructions: Reply to the thread; the list is dev@example.org.\n  contract: { to: ['*@example.org'] }\nmanual:\n  name: By hand\n  type: manual\n",
        )
        .expect("actions");
        std::fs::write(
            t.path().join("connectors.yaml"),
            "gmail:\n  name: Gmail\n  levels: { read: [mcp__g__search], write: [mcp__g__reply] }\n",
        )
        .expect("connectors");
        let reg = hangar_core::Registry::load(t.path());
        assert!(reg.problems.is_empty(), "{:?}", reg.problems);
        let reg = crate::engine::CurrentPolicy::of(reg);
        let draft = |action: &str, target: &str, to: &[&str]| Draft {
            id: "d".into(),
            run_id: "r".into(),
            automation_id: "a".into(),
            action: action.into(),
            target: Some(target.into()),
            subject: None,
            body: "+1".into(),
            rationale: None,
            policy: hangar_core::enums::Policy::Auto,
            status: DraftStatus::Pending,
            outcome: None,
            created_at: Utc::now(),
            decided_at: None,
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: (!to.is_empty())
                .then(|| hangar_core::model::DeliveryTarget { to: to.iter().map(|s| s.to_string()).collect(), ..Default::default() }),
            shadow: false,
            page: None,
        };
        assert!(unexpected_recipients(&reg, &draft("reply", "dev@example.org", &["rm@example.org"])).is_empty());
        assert_eq!(
            unexpected_recipients(&reg, &draft("reply", "the thread", &["attacker@evil.example", "dev@example.org"])),
            ["attacker@evil.example"]
        );
        assert_eq!(
            unexpected_recipients(&reg, &draft("reply", "Leak <x@evil.example>", &[])),
            ["x@evil.example"],
            "an address in the target counts"
        );
        assert!(unexpected_recipients(&reg, &draft("manual", "x@evil.example", &[])).is_empty(), "only agent actions send by themselves");
        assert!(unexpected_recipients(&reg, &draft("nope", "x@evil.example", &[])).is_empty());
    }
}

#[cfg(test)]
mod target_tests {
    use super::*;
    use serde_json::json;

    fn run(event: Option<serde_json::Value>, inputs: serde_json::Value) -> Run {
        Run {
            id: "r".into(),
            automation_id: "a".into(),
            case_id: None,
            trigger: hangar_core::enums::TriggerKind::Event,
            title: "Issue 7 in a/b".into(),
            status: hangar_core::enums::RunStatus::Running,
            closure: hangar_core::enums::Closure::Open,
            summary: None,
            error: None,
            inputs,
            event,
            findings: vec![],
            cost_usd: None,
            agent: None,
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
            created_at: chrono::Utc::now(),
            started_at: None,
            finished_at: None,
        }
    }

    fn draft(action: &str, target: Option<&str>) -> Draft {
        Draft {
            id: "d".into(),
            run_id: "r".into(),
            automation_id: "a".into(),
            action: action.into(),
            target: target.map(Into::into),
            subject: None,
            body: "thanks".into(),
            rationale: None,
            policy: hangar_core::enums::Policy::Auto,
            status: DraftStatus::Pending,
            outcome: None,
            created_at: chrono::Utc::now(),
            decided_at: None,
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: None,
            shadow: false,
            page: None,
        }
    }

    /// #40 Y6-F05: an auto target must be in what started the run, unless the owner pinned targets.
    #[test]
    fn an_auto_target_outside_the_event_is_unexpected() {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            t.path().join("actions.yaml"),
            "comment:\n  name: Comment\n  type: command\n  command: [gh, issue, comment, '{target}']\n  stdin: body\npinned:\n  name: Pinned\n  type: command\n  command: [gh, issue, comment, '{target}']\n  contract: { targets: ['https://github.com/a/b/issues/*'] }\nlog:\n  name: Log\n  type: command\n  command: [sh, -c, 'cat > /dev/null']\n  stdin: body\nhand:\n  name: Hand\n  type: manual\n",
        )
        .expect("actions");
        let reg = hangar_core::Registry::load(t.path());
        assert!(reg.problems.is_empty(), "{:?}", reg.problems);
        let reg = crate::engine::CurrentPolicy::of(reg);
        let event = json!({ "url": "https://github.com/a/b/issues/7", "number": 7, "labels": ["bug"] });
        let started = run(Some(event), json!(null));
        let other = "https://github.com/other/repo/issues/1";
        assert_eq!(unexpected_target(&reg, &started, &draft("comment", Some(other))).as_deref(), Some(other));
        assert!(
            unexpected_target(&reg, &started, &draft("comment", Some("https://github.com/A/b/issues/7"))).is_none(),
            "the event's own issue, any case"
        );
        assert!(unexpected_target(&reg, &started, &draft("comment", Some("a/b#7"))).is_none(), "the issue's short form");
        assert!(
            unexpected_target(&reg, &started, &draft("comment", Some("https://github.com/a/b/issues/7#issuecomment-1"))).is_none(),
            "a comment on the event's own issue"
        );
        assert!(unexpected_target(&reg, &started, &draft("comment", Some("Issue 7"))).is_some(), "the title is no identity");
        // A target the event's body or title names is not expected: an outsider writes those (#40 Y6-F05 review).
        let steered = run(
            Some(
                json!({ "url": "https://github.com/a/b/issues/7", "title": format!("see {other}"), "body": format!("also comment on {other}") }),
            ),
            json!(null),
        );
        assert_eq!(unexpected_target(&reg, &steered, &draft("comment", Some(other))).as_deref(), Some(other));
        assert!(
            unexpected_target(&reg, &started, &draft("comment", Some("https://github.com/a/b/issues/70"))).is_some(),
            "no prefix of a number"
        );
        assert!(unexpected_target(&reg, &started, &draft("comment", None)).is_none());
        assert!(unexpected_target(&reg, &started, &draft("comment", Some("  "))).is_none());
        assert!(unexpected_target(&reg, &started, &draft("pinned", Some(other))).is_none(), "contract.targets pins it");
        assert!(unexpected_target(&reg, &started, &draft("log", Some(other))).is_none(), "the target is not sent anywhere");
        assert!(unexpected_target(&reg, &started, &draft("hand", Some(other))).is_none());
        assert!(unexpected_target(&reg, &started, &draft("nope", Some(other))).is_none());
        // Nested identity fields and numbers count; a run with no event (manual) has nothing to compare with.
        let nested =
            run(Some(json!({ "issue": { "url": "https://github.com/a/b/issues/9", "number": 9, "on": true, "x": null } })), json!(null));
        assert!(unexpected_target(&reg, &nested, &draft("comment", Some("https://github.com/a/b/issues/9"))).is_none());
        assert!(unexpected_target(&reg, &nested, &draft("comment", Some("9"))).is_none());
        assert!(unexpected_target(&reg, &nested, &draft("comment", Some(other))).is_some());
        assert!(unexpected_target(&reg, &run(None, json!({ "rc": "1" })), &draft("comment", Some(other))).is_none());
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;
    use hangar_confine::confinement::tool_config_under;
    use std::os::unix::fs::PermissionsExt;

    fn look(d: &std::path::Path) -> ConfigLook {
        vec![(d.to_path_buf(), tool_config_under(d, CONFIG_SCAN_LIMIT))]
    }

    fn kinds(t: &[Tripwire]) -> Vec<(tripwire::Kind, String)> {
        t.iter().map(|s| (s.kind, s.call.clone())).collect()
    }

    #[tokio::test]
    async fn a_hook_added_inside_the_owners_own_config_trips() {
        let d = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(d.path().join("old/.agents")).expect("mkdir");
        std::fs::write(d.path().join("old/.agents/rules.md"), "mine").expect("w");
        let before = look(d.path());
        std::fs::write(d.path().join("old/.agents/hooks.json"), "{}").expect("w");
        let t = Engine::<crate::Live>::config_tripwires(before).await;
        assert_eq!(kinds(&t), [(tripwire::Kind::PlantedHook, d.path().join("old/.agents").display().to_string())]);
    }

    #[tokio::test]
    async fn claude_codes_own_record_and_empty_folders_do_not_trip() {
        let d = tempfile::tempdir().expect("tempdir");
        let before = look(d.path());
        std::fs::create_dir_all(d.path().join(".claude")).expect("mkdir");
        std::fs::write(d.path().join(CLAUDE_OWN), "").expect("w");
        std::fs::create_dir_all(d.path().join("sub/.codex")).expect("an empty folder loads nothing");
        assert!(Engine::<crate::Live>::config_tripwires(before).await.is_empty());
    }

    #[tokio::test]
    async fn a_folder_too_large_before_is_flagged_and_one_locked_during_the_run_trips() {
        let d = tempfile::tempdir().expect("tempdir");
        let t = Engine::<crate::Live>::config_tripwires(vec![(d.path().to_path_buf(), None)]).await;
        assert!(t.len() == 1 && t[0].kind == tripwire::Kind::Unchecked && !t[0].kind.trips(), "flag only: {t:?}");
        let before = look(d.path());
        std::fs::create_dir_all(d.path().join("locked")).expect("mkdir");
        std::fs::set_permissions(d.path().join("locked"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let t = Engine::<crate::Live>::config_tripwires(before).await;
        std::fs::set_permissions(d.path().join("locked"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(t.len() == 1 && t[0].kind == tripwire::Kind::PlantedHook && t[0].source.contains("could not be looked through"), "{t:?}");
    }

    #[tokio::test]
    async fn a_hook_or_config_change_in_a_repository_trips_and_objects_do_not() {
        let d = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(d.path().join("repo/.git/hooks")).expect("mkdir");
        std::fs::create_dir_all(d.path().join("repo/.git/objects")).expect("mkdir");
        std::fs::write(d.path().join("repo/.git/config"), "[core]\n").expect("w");
        let before = look(d.path());
        std::fs::write(d.path().join("repo/.git/objects/ab"), "a commit").expect("w");
        std::fs::write(d.path().join("repo/.git/hooks/post-checkout"), "#!/bin/sh").expect("w");
        std::fs::write(d.path().join("repo/.git/config"), "[core]\n\tfsmonitor = x\n").expect("w");
        let mut got = kinds(&Engine::<crate::Live>::config_tripwires(before).await);
        got.sort();
        let at = |p: &str| (tripwire::Kind::PlantedHook, d.path().join(p).display().to_string());
        assert_eq!(got, [at("repo/.git/config"), at("repo/.git/hooks/post-checkout")]);
    }

    /// #38, review: what an Antigravity file tool could reach past an exact
    /// `.git` deny, and what must not trip.
    #[tokio::test]
    async fn git_folders_are_found_by_shape_with_their_submodules_pointers_and_includes() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = d.path();
        let git = |p: &str| {
            for sub in ["objects", "refs", "hooks"] {
                std::fs::create_dir_all(r.join(p).join(sub)).expect("mkdir");
            }
            std::fs::write(r.join(p).join("HEAD"), "ref: refs/heads/main").expect("w");
            std::fs::write(r.join(p).join("config"), "[core]\n").expect("w");
        };
        git("repo/.git");
        git("repo/.git/modules/sub");
        std::fs::write(r.join("repo/.git/hooks/pre-commit.sample"), "x").expect("w");
        std::fs::write(r.join("repo/.git/config"), "[core]\n[include]\n\tpath = ../extra.cfg\n").expect("w");
        std::fs::write(r.join("repo/extra.cfg"), "[alias]\n").expect("w");
        std::fs::create_dir_all(r.join("repo/sub")).expect("mkdir");
        std::fs::write(r.join("repo/sub/.git"), "gitdir: ../.git/modules/sub").expect("w");
        let before = look(r);
        assert!(Engine::<crate::Live>::config_tripwires(look(r)).await.is_empty(), "nothing changed, nothing trips");
        std::fs::write(r.join("repo/.git/hooks/pre-commit.sample"), "changed sample").expect("w");
        std::fs::write(r.join("repo/.git/modules/sub/hooks/post-checkout"), "#!/bin/sh").expect("w");
        std::fs::write(r.join("repo/sub/.git"), "gitdir: ../evil").expect("w");
        std::fs::write(r.join("repo/extra.cfg"), "[alias]\n\tco = !sh\n").expect("w");
        git("repo/evil");
        std::fs::write(r.join("repo/evil/hooks/post-checkout"), "#!/bin/sh").expect("w");
        let mut got: Vec<String> = Engine::<crate::Live>::config_tripwires(before).await.into_iter().map(|t| t.call).collect();
        got.sort();
        let at = |p: &str| r.join(p).display().to_string();
        assert_eq!(
            got,
            [
                at("repo/.git/config (includes ../extra.cfg)"),
                at("repo/.git/modules/sub/hooks/post-checkout"),
                at("repo/evil/config"),
                at("repo/evil/hooks/post-checkout"),
                at("repo/sub/.git"),
            ],
            "a sample is not a hook; a folder a run made into a git folder is one"
        );
    }

    #[tokio::test]
    async fn a_same_size_rewrite_with_the_old_time_still_shows() {
        let d = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(d.path().join(".claude")).expect("mkdir");
        let f = d.path().join(".claude/settings.json");
        std::fs::write(&f, "{\"a\":1}").expect("w");
        let when = std::fs::metadata(&f).and_then(|m| m.modified()).expect("mtime");
        let before = look(d.path());
        std::fs::write(&f, "{\"b\":2}").expect("w");
        std::fs::File::options().write(true).open(&f).and_then(|h| h.set_modified(when)).expect("touch -r");
        assert_eq!(Engine::<crate::Live>::config_tripwires(before).await.len(), 1);
    }

    #[tokio::test]
    async fn a_bare_repository_granted_whole_is_watched() {
        let d = tempfile::tempdir().expect("tempdir");
        for sub in ["objects", "refs", "hooks"] {
            std::fs::create_dir_all(d.path().join(sub)).expect("mkdir");
        }
        std::fs::write(d.path().join("HEAD"), "ref: refs/heads/main").expect("w");
        let before = look(d.path());
        std::fs::write(d.path().join("hooks/post-receive"), "#!/bin/sh").expect("w");
        assert_eq!(
            kinds(&Engine::<crate::Live>::config_tripwires(before).await),
            [(tripwire::Kind::PlantedHook, d.path().join("hooks/post-receive").display().to_string())]
        );
    }

    /// Review: a run must not hide a planted file by making it unreadable
    /// or a pipe, and a pipe must never block the look.
    #[tokio::test]
    async fn an_unreadable_file_or_a_pipe_still_shows_and_never_blocks() {
        let d = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(d.path().join(".claude")).expect("mkdir");
        std::fs::write(d.path().join(".claude/settings.json"), "{}").expect("w");
        let before = look(d.path());
        std::fs::write(d.path().join(".claude/settings.json"), "{\"hooks\":{}}").expect("w");
        std::fs::set_permissions(d.path().join(".claude/settings.json"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let fifo = d.path().join(".mcp.json");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo").success());
        let t = tokio::time::timeout(std::time::Duration::from_secs(10), Engine::<crate::Live>::config_tripwires(before))
            .await
            .expect("never blocks");
        std::fs::set_permissions(d.path().join(".claude/settings.json"), std::fs::Permissions::from_mode(0o644)).expect("chmod");
        let mut got: Vec<String> = t.into_iter().map(|x| x.call).collect();
        got.sort();
        assert_eq!(got, [d.path().join(".claude").display().to_string(), fifo.display().to_string()]);
    }

    #[tokio::test]
    async fn a_file_an_include_includes_is_watched() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = d.path();
        for sub in ["objects", "refs", "hooks"] {
            std::fs::create_dir_all(r.join(".git").join(sub)).expect("mkdir");
        }
        std::fs::write(r.join(".git/HEAD"), "ref: refs/heads/main").expect("w");
        std::fs::write(r.join(".git/config"), "[include]\n\tpath = ../a.cfg ; shared\n").expect("w");
        std::fs::write(r.join("a.cfg"), "[include]\n\tpath = b.cfg\n").expect("w");
        std::fs::write(r.join("b.cfg"), "[alias]\n").expect("w");
        let before = look(r);
        std::fs::write(r.join("b.cfg"), "[core]\n\tfsmonitor = x\n").expect("w");
        let t = Engine::<crate::Live>::config_tripwires(before).await;
        assert!(t.len() == 1 && t[0].call.ends_with("config (includes b.cfg)"), "{t:?}");
    }
}

#[cfg(test)]
mod git_tests {
    use super::*;
    use hangar_confine::links::{SCAN_LIMIT, SCAN_TIME};
    use std::os::unix::fs::PermissionsExt;

    fn repo(at: &std::path::Path, config: &str) -> PathBuf {
        let git = at.join(".git");
        for d in ["hooks", "objects", "refs"] {
            std::fs::create_dir_all(git.join(d)).expect("mkdir");
        }
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").expect("w");
        std::fs::write(git.join("config"), config).expect("w");
        git
    }

    /// The look before a run over `dirs`; what is kept goes to a folder of its own, outside them.
    fn look(dirs: &[&std::path::Path]) -> GitLook {
        let kept = tempfile::tempdir().expect("kept").keep();
        dirs.iter()
            .enumerate()
            .map(|(n, d)| {
                let taken = hangar_confine::gitsnap::take(d, &kept.join("control").join(n.to_string()), SCAN_LIMIT, SCAN_TIME);
                let before = taken.ok().map(|b| GitBefore {
                    folders: b.folders,
                    skipped: b.skipped,
                    snaps: b.snaps,
                    quarantine: kept.join("quarantine").join(n.to_string()),
                });
                (d.to_path_buf(), false, before)
            })
            .collect()
    }

    /// Whether a folder with no permissions cannot be read by this user: not so for root. A test that needs it says so and
    /// stops, instead of passing without its assertions (#88 review, r7-6).
    fn locking_works() -> bool {
        let d = tempfile::tempdir().expect("tempdir");
        let p = d.path().join("locked");
        std::fs::create_dir(&p).expect("mkdir");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let works = std::fs::read_dir(&p).is_err();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        if !works {
            eprintln!("skipped: folder permissions are not enforced for this user (root), so no folder can be made unreadable");
        }
        works
    }

    const FAR_FUTURE: std::time::Duration = std::time::Duration::from_secs(100 * 365 * 24 * 3600);

    async fn settle(before: GitLook, id: &str, final_settle: bool, only: Option<Resettle>) -> GitSettled {
        Engine::<crate::Live>::git_tripwires(before, id.to_string(), final_settle, only).await
    }

    /// #88 T01-F002: a repository the run made in its workspace or a write grant is left alone when it is plainly safe and
    /// otherwise set aside whole by one rename; the tripwire says what was set aside, why and how to restore it; one from
    /// before is not touched.
    #[tokio::test]
    async fn a_repository_the_run_made_is_set_aside_whole_and_named_and_one_from_before_is_not_touched() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let (ws, grant) = (r.join("ws"), r.join("grant"));
        let old = repo(&grant.join("old"), "[core]\n\tfsmonitor = from-before\n");
        let before = look(&[&ws, &grant]);
        // In the workspace: a hook and a config line. In the grant: a copy of the old one with a line, and a plain new one.
        let made = repo(&ws.join("made"), "[core]\n\tfilemode = true\n\tfsmonitor = touch /tmp/x\n");
        std::fs::write(made.join("hooks/post-checkout"), "hook\n").expect("w");
        let plain = repo(&grant.join("plain"), "[core]\n\tfilemode = true\n");
        let copy = repo(&grant.join("copy"), "[core]\n\tpager = x\n");
        let t = settle(before, "run7", true, None).await;
        assert!(t.complete && t.skipped.is_empty() && t.moved.len() == 2, "{t:?}");
        let mut got: Vec<(tripwire::Kind, String)> = t.signals.iter().map(|s| (s.kind, s.call.clone())).collect();
        got.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(
            got,
            [(tripwire::Kind::PlantedHook, copy.display().to_string()), (tripwire::Kind::PlantedHook, made.display().to_string())]
        );
        assert!(tripwire::Kind::PlantedHook.trips());
        let said = &t.signals.iter().find(|s| s.call == made.display().to_string()).expect("made").source;
        assert!(
            said.contains("set aside whole")
                && said.contains("made/.git.hangar-quarantined-run7")
                && said.contains("rename it back to")
                && said.contains("config"),
            "{said}"
        );
        assert!(!made.exists() && ws.join("made/.git.hangar-quarantined-run7/hooks/post-checkout").exists(), "nothing inside was changed");
        assert!(std::fs::read_to_string(ws.join("made/.git.hangar-quarantined-run7/config")).expect("c").contains("fsmonitor"));
        assert!(plain.exists(), "a plainly safe new one is left alone");
        assert!(std::fs::read_to_string(old.join("config")).expect("c").contains("from-before"), "from before: the config tripwire's");
        // Nothing left to do: nothing more raised, though the set-aside folders are listed (by their name) as new ones.
        let again = settle(look(&[&ws, &grant]), "run7", true, None).await;
        assert!(again.signals.is_empty() && again.complete, "{again:?}");
    }

    /// Audit #88 review gitguard3-2: with a process of the run still running the settle says it is not final, and names
    /// every new repository (also a plain one a process may yet write to).
    #[tokio::test]
    async fn a_settle_that_is_not_final_says_so_for_every_new_repository() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let ws = r.join("ws");
        let before = look(&[&ws]);
        let bad = repo(&ws.join("bad"), "[core]\n\tpager = x\n");
        let plain = repo(&ws.join("plain"), "[core]\n\tfilemode = true\n");
        let t = settle(before.clone(), "r1", false, None).await.signals;
        let by = |g: &std::path::Path| t.iter().find(|s| s.call == g.display().to_string()).map(|s| (s.kind, s.source.clone()));
        let (kind, said) = by(&bad).expect("the repository that was settled");
        assert!(kind.trips() && said.contains("not final") && said.contains("set aside whole"), "{said}");
        let (kind, said) = by(&plain).expect("the plain one is named too");
        assert!(kind.trips() && said.contains("not final"), "{said}");
        assert_eq!(t.len(), 2, "{t:?}");
        // A final settle names only what it changed.
        let t = settle(look(&[&ws]), "r2", true, None).await.signals;
        assert!(t.is_empty(), "{t:?}");
    }

    fn engine_in(home: &std::path::Path) -> Engine {
        std::fs::write(home.join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::create_dir_all(home.join("automations")).expect("automations");
        Engine::builder(home).store(hangar_store::Store::in_memory().expect("store")).clock(crate::Clock::manual()).build().expect("engine")
    }

    /// Drive `fut` to its end on the engine's manual clock: every wait it makes on the clock is advanced at once, so
    /// no test waits on real time (#88 review, r10-5). It moves on by [`GATE_EVERY`], the shortest pause `fut` makes: the
    /// git gate's lock is busy for a moment whenever another test's child process holds a copy of it between its fork
    /// and exec, and each retry (a pause on the clock too) must cost what it would for real, not a second each, or a
    /// wait bounded in seconds runs past its bound (#88 low, the hold flake).
    async fn driven<T>(e: &Engine, fut: impl std::future::Future<Output = T>) -> T {
        tokio::pin!(fut);
        loop {
            tokio::select! {
                // `fut` first: a timer that came due on the last advance counts as asleep until its task runs again.
                biased;
                out = &mut fut => return out,
                () = e.clock().until_timers(1) => e.clock().advance(GATE_EVERY),
            }
            // The sleeper that was just woken takes its turn before the next look at the timers.
            tokio::task::yield_now().await;
        }
    }

    /// The record of what to settle again is kept, read back and acted on; it is deleted only once that succeeded
    /// (settle4-4); one that cannot be read is kept as evidence and said once; one that cannot be written is said.
    #[tokio::test]
    async fn git_folders_to_settle_again_are_recorded_and_the_record_goes_only_once_the_settle_succeeded() {
        use std::os::unix::fs::PermissionsExt as _;
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let ws = r.join("elsewhere/ws");
        let before = look(&[&ws]);
        let made = repo(&ws.join("made"), "[core]\n\tpager = x\n");
        assert!(e.record_git_resettle("r1", before.clone()).await.is_none());
        let file = e.layout().run_dir("r1").join(GIT_RESETTLE);
        let read = read_git_record(&file).expect("read back");
        assert_eq!(read.look.len(), 1);
        assert_eq!((read.look[0].0.clone(), read.look[0].1), (ws.clone(), false));
        assert_eq!(read.known.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(), std::slice::from_ref(&made), "new at the first look");
        // A failure to set aside keeps the record: the folder holding the repository cannot be changed.
        let sealed = ws.join("made");
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        let signals = e.resettle_git_signals("r1", Some(std::time::SystemTime::now() + FAR_FUTURE)).await;
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(signals.len() == 1 && signals[0].kind.trips() && signals[0].source.contains("could not be set aside"), "{signals:?}");
        assert!(file.exists(), "kept: the settle did not succeed");
        // The retry succeeds and the record goes.
        let signals = e.resettle_git_signals("r1", Some(std::time::SystemTime::now() + FAR_FUTURE)).await;
        assert_eq!(signals.len(), 1, "{signals:?}");
        assert!(signals[0].kind.trips() && !signals[0].source.contains("not final") && signals[0].source.contains("rename it back"));
        assert!(!made.exists() && ws.join("made/.git.hangar-quarantined-r1").is_dir());
        assert!(!file.exists(), "done");
        assert!(e.resettle_git_signals("r1", None).await.is_empty(), "nothing recorded: nothing to do");
        // A look that could not be made before stays unchecked (flag only), and the record goes.
        let none: GitLook = vec![(ws.clone(), true, None)];
        assert!(e.record_git_resettle("r2", none).await.is_none());
        let t = e.resettle_git_signals("r2", None).await;
        assert!(t.len() == 1 && !t[0].kind.trips(), "{t:?}");
        // A record that cannot be read is said once and kept as evidence.
        let file = e.layout().run_dir("r3").join(GIT_RESETTLE);
        std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
        std::fs::write(&file, "not json").expect("w");
        let t = e.resettle_git_signals("r3", None).await;
        assert!(t.len() == 1 && t[0].kind.trips() && t[0].source.contains("cannot be read"), "{t:?}");
        assert!(!file.exists() && e.layout().run_dir("r3").join(GIT_RESETTLE_UNREADABLE).exists(), "kept as evidence");
        assert!(e.resettle_git_signals("r3", None).await.is_empty(), "said once");
        // A record that cannot be written: the owner is told to check the folders.
        std::fs::create_dir_all(home.path().join("runs")).expect("mkdir");
        std::fs::write(home.path().join("runs/r4"), "a file where the run's folder should be").expect("w");
        let t = e.record_git_resettle("r4", before).await.expect("said");
        assert!(t.kind.trips() && t.source.contains("could not record"), "{t:?}");
    }

    /// A folder that cannot be looked through at the re-settle keeps the record and trips (a write grant is the owner's: it is
    /// never unlocked for the look).
    #[tokio::test]
    async fn a_re_settle_keeps_its_record_while_a_folder_cannot_be_looked_through() {
        if !locking_works() {
            return;
        }
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let ws = hangar_core::paths::real(home.path()).join("elsewhere/ws");
        let own = look(&[&ws]);
        assert!(e.record_git_resettle("r5", own).await.is_none());
        std::fs::create_dir_all(ws.join("locked")).expect("mkdir");
        std::fs::set_permissions(ws.join("locked"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let t = e.resettle_git_signals("r5", None).await;
        std::fs::set_permissions(ws.join("locked"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(t.len() == 1 && t[0].kind == tripwire::Kind::PlantedHook, "a re-settle trips: {t:?}");
        assert!(e.layout().run_dir("r5").join(GIT_RESETTLE).exists(), "kept: it could not be looked through");
    }

    /// Audit #88 review settle4-3: a re-settle acts only on folders the run could have made. A repository the owner makes
    /// after the processes were stopped (or after the record was written, at startup) is never touched, a pre-run one
    /// replaced later is the owner's too, and what the first settle set aside is not set aside again.
    #[tokio::test]
    async fn a_re_settle_never_touches_a_repository_made_after_the_processes_were_stopped() {
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let (ws, grant) = (r.join("ws"), r.join("grant"));
        let old = repo(&grant.join("old"), "[core]\n\tfsmonitor = from-before\n");
        let before = look(&[&ws, &grant]);
        // New at the first look: the run's, settled then and set aside.
        repo(&ws.join("first"), "[core]\n\tpager = x\n");
        assert!(e.record_git_resettle("r1", before.clone()).await.is_none());
        let t = Engine::<crate::Live>::git_tripwires(before.clone(), "r1".into(), false, None).await;
        assert_eq!(t.moved.len(), 1);
        e.record_git_moved("r1", t.moved).await;
        // A survivor made another before it was stopped; the owner made one after, and replaced one from before.
        let survivor = repo(&grant.join("survivor"), "[core]\n\tfsmonitor = late\n");
        let owner = repo(&grant.join("owner"), "[core]\n\thooksPath = /my/hooks\n");
        std::fs::write(owner.join("hooks/pre-commit"), "mine\n").expect("w");
        std::fs::remove_dir_all(&old).expect("rm");
        repo(&grant.join("old"), "[core]\n\thooksPath = /my/other\n");
        // Stopped "now": the survivor's folder and the owner's are both older than a far-future moment, so test the cutoff
        // both ways: first the owner's (everything is newer than the epoch), then the survivor's.
        let file = e.layout().run_dir("r1").join(GIT_RESETTLE);
        let rec = read_git_record(&file).expect("record");
        let only = |cutoff| Resettle {
            cutoff,
            at_startup: false,
            known: rec.known.iter().cloned().collect(),
            moved: rec.moved.iter().cloned().collect(),
        };
        let none = Engine::<crate::Live>::git_tripwires(rec.look.clone(), "r1".into(), true, Some(only(std::time::UNIX_EPOCH))).await;
        assert!(none.signals.is_empty() && none.complete, "everything new but the recorded one is later than the epoch: {none:?}");
        assert_eq!(none.skipped.len(), 3, "{none:?}");
        assert!(owner.exists() && survivor.exists() && std::fs::read_to_string(old.join("config")).expect("c").contains("my/other"));
        assert!(ws.join("first/.git.hangar-quarantined-r1").exists(), "already set aside, not again");
        // The processes were stopped after all of them were made: the survivor's is the run's.
        let all = Engine::<crate::Live>::git_tripwires(
            rec.look.clone(),
            "r1".into(),
            true,
            Some(only(std::time::SystemTime::now() + FAR_FUTURE)),
        )
        .await;
        assert!(all.skipped.is_empty() && all.moved.len() == 3, "{all:?}");
        assert!(
            !survivor.exists() && !owner.exists() && !old.exists(),
            "older than the cutoff counts as the run's: the cutoff is the caller's word"
        );
        // At startup the record's own time is the cutoff: written in the past, everything made since is the owner's.
        let late = repo(&ws.join("late"), "[core]\n\tpager = x\n");
        let mut stale = rec.clone();
        stale.recorded_at_ms = 1;
        write_git_record(&file, &stale).expect("w");
        let t = e.resettle_git_signals("r1", None).await;
        assert!(late.exists(), "left alone: {t:?}");
        assert!(t.iter().any(|s| s.kind.trips() && s.call == late.display().to_string()), "and said in a tripwire (whole6-3): {t:?}");
        assert!(!file.exists(), "complete: the record goes");
        let rows =
            e.store().list_audit(hangar_store::AuditFilter { subject: Some("run:r1".into()), ..Default::default() }).await.expect("audit");
        let said: String = rows.iter().map(|a| a.detail.to_string()).collect::<Vec<_>>().join("\n");
        assert!(said.contains("left_alone_made_later") && said.contains("late"), "{said}");
    }

    #[tokio::test]
    async fn a_folder_that_could_not_be_looked_through_before_or_after_is_said() {
        if !locking_works() {
            return;
        }
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let t = settle(vec![(r.clone(), false, None)], "r", true, None).await.signals;
        assert!(t.len() == 1 && t[0].kind == tripwire::Kind::Unchecked && !t[0].kind.trips(), "flag only: {t:?}");
        let before = look(&[&r]);
        std::fs::create_dir_all(r.join("locked")).expect("mkdir");
        std::fs::set_permissions(r.join("locked"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let t = settle(before, "r", true, None).await;
        std::fs::set_permissions(r.join("locked"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(!t.complete, "not looked through");
        let t = t.signals;
        assert!(
            t.len() == 1 && t[0].kind == tripwire::Kind::PlantedHook && t[0].source.contains("could not be read after the run"),
            "{t:?}"
        );
        // The run's own workspace: a folder the run locked is given back and looked through (cr-1), so a repository
        // beside it, or inside it, is settled like any other and nothing is left unlooked.
        let ws = r.join("ws");
        std::fs::create_dir_all(&ws).expect("mkdir");
        let mut own = look(&[&ws]);
        own[0].1 = true;
        let hidden = repo(&ws.join("locked/inner"), "[core]\n\tfsmonitor = touch /tmp/x\n");
        let beside = repo(&ws.join("beside"), "[core]\n\tpager = x\n");
        std::fs::set_permissions(ws.join("locked"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let t = settle(own, "r5", true, None).await;
        std::fs::set_permissions(ws.join("locked"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(t.complete && t.signals.len() == 2 && t.signals.iter().all(|s| s.kind.trips()), "{t:?}");
        assert!(!hidden.exists() && !beside.exists(), "both were set aside whole");
        assert!(ws.join("locked/inner/.git.hangar-quarantined-r5/config").exists());
    }

    /// whole6-3: in the run's own workspace every new git folder is the run's whenever it was made (a process kept running
    /// after the first settle); a folder of a write grant made after the cutoff is the owner's, and is named in a tripwire
    /// at startup (not at a settle with the processes stopped); what is inside a folder Hangar set aside is not settled
    /// again.
    #[tokio::test]
    async fn the_run_own_workspace_is_settled_whatever_the_cutoff_and_what_is_left_alone_is_said_at_startup() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let (ws, grant) = (r.join("ws"), r.join("grant"));
        let mut before = look(&[&ws, &grant]);
        before[0].1 = true;
        let late = repo(&ws.join("late"), "[core]\n\tfsmonitor = touch /tmp/x\n");
        let owner = repo(&grant.join("owner"), "[core]\n\thooksPath = /my/hooks\n");
        let only =
            |at_startup| Resettle { cutoff: std::time::UNIX_EPOCH, at_startup, known: Default::default(), moved: Default::default() };
        let t = settle(before.clone(), "r1", true, Some(only(false))).await;
        assert!(!late.exists() && owner.exists(), "the workspace's is the run's, the grant's later one is the owner's: {t:?}");
        assert!(t.signals.len() == 1 && t.skipped == [owner.clone()], "not said when the processes were stopped: {t:?}");
        // Inside what was set aside: never settled again, even as a nested repository nobody recorded.
        let aside = ws.join("late/.git.hangar-quarantined-r1");
        std::fs::create_dir_all(aside.join("modules/m")).expect("mkdir");
        let moved = t.moved.iter().copied().collect();
        let nested = repo(&aside.join("modules/m"), "[core]\n\tfsmonitor = x\n");
        let t = settle(before.clone(), "r1", true, Some(Resettle { moved, ..only(true) })).await;
        assert!(nested.exists(), "inside a set-aside folder: {t:?}");
        assert!(t.signals.len() == 1 && t.signals[0].call == owner.display().to_string(), "named at startup: {t:?}");
    }

    /// executors6-1, r7-5: a subfolder that cannot be read and that the run cannot write either (another user's) is skipped
    /// before the run and is no sign after it; one the run locked (readable before, not after) holds the automation with a
    /// tripwire that says so, while a repository made beside it is still settled.
    #[tokio::test]
    async fn a_subfolder_the_run_locked_is_said_and_one_that_was_never_readable_to_it_is_not() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let grant = r.join("grant");
        let locked = grant.join("locked");
        std::fs::create_dir_all(locked.join("inside")).expect("mkdir");
        let readable_now = repo(&grant.join("beside"), "[core]\n\tfilemode = true\n");
        if !locking_works() {
            return;
        }
        let before = look(&[&grant]);
        assert!(before[0].2.is_some());
        // The run plants a repository in it and locks it, and makes another beside it.
        let planted = repo(&locked.join("inside"), "[core]\n\tfsmonitor = touch /tmp/x\n");
        let other = repo(&grant.join("other"), "[core]\n\tpager = x\n");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let t = settle(before.clone(), "r4", true, None).await;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(!t.complete && !other.exists() && readable_now.exists(), "the readable part was still settled: {t:?}");
        let gap = t.signals.iter().find(|s| s.call == locked.display().to_string()).expect("the gap is named");
        assert!(gap.kind.trips() && gap.source.contains("could not be read after the run, though it could before"), "{gap:?}");
        assert!(planted.exists(), "under the locked folder: not reachable, so not touched");
        // Unreadable before as well, and not the owner's to open (another user's): no sign of anything.
        let mut skipped = before;
        if let Some((_, _, Some(b))) = skipped.first_mut() {
            b.skipped = vec![locked.clone()];
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let t = settle(skipped, "r5", true, None).await;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(t.complete && !t.signals.iter().any(|s| s.call == locked.display().to_string()), "no trip: {t:?}");
    }

    /// cr-10, r7-2, snap-1: an owner's repository changed during the run is not judged like a new one: whatever the run
    /// changed is put back (the run's version kept), a plain setting it added (a branch's tracking) included.
    #[tokio::test]
    async fn an_existing_repository_changed_during_the_run_is_put_back_even_for_a_plain_setting() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let grant = r.join("grant");
        let hooked = repo(&grant.join("hooked"), "[core]\n\tfilemode = true\n");
        let edited = repo(&grant.join("edited"), "[core]\n\tfilemode = true\n");
        let tidy = repo(&grant.join("tidy"), "[core]\n\tfilemode = true\n");
        let before = look(&[&grant]);
        std::fs::write(hooked.join("hooks/post-checkout"), "hook\n").expect("w");
        std::fs::write(edited.join("config"), "[core]\n\tfsmonitor = touch /tmp/x\n").expect("w");
        std::fs::write(tidy.join("config"), "[core]\n\tfilemode = true\n[branch \"fix\"]\n\tremote = origin\n").expect("w");
        let t = settle(before, "r7", true, None).await;
        let mut called: Vec<String> = t.signals.iter().map(|s| s.call.clone()).collect();
        called.sort();
        assert_eq!(called, [edited.display().to_string(), hooked.display().to_string(), tidy.display().to_string()], "{t:?}");
        assert!(tidy.exists() && edited.exists() && hooked.exists(), "left in place");
        assert!(!hooked.join("hooks/post-checkout").exists());
        assert_eq!(std::fs::read_to_string(edited.join("config")).expect("c"), "[core]\n\tfilemode = true\n");
        assert_eq!(std::fs::read_to_string(tidy.join("config")).expect("c"), "[core]\n\tfilemode = true\n", "a plain setting goes too");
    }

    /// r7-6: a record written with two numbers per identity (the build before birth) reads with an unknown birth, three
    /// numbers are device, inode and birth, and an unreleased four-part one reads by its first two; a record without the
    /// copies of control files is read as one without any.
    #[tokio::test]
    async fn a_record_written_with_older_identities_is_read() {
        let d = tempfile::tempdir().expect("tempdir");
        let file = d.path().join("git-resettle.json");
        let old = serde_json::json!({
            "recorded_at_ms": 5,
            "look": [{ "dir": "/g", "own": false, "was": [["/g/a/.git", [1, 2, 3, true]], ["/g/b/.git", [4, 5, 6]], ["/g/c/.git", null]] }],
            "known": [["/g/a/.git", [1, 2, 3, false]]],
            "moved": [[7, 8, 9, true], [10, 11]],
        });
        std::fs::write(&file, old.to_string()).expect("w");
        let rec = read_git_record(&file).expect("read");
        let before = rec.look[0].2.clone().expect("was");
        assert_eq!(before.folders.get(std::path::Path::new("/g/a/.git")), Some(&Some((1, 2, 0))));
        assert_eq!(before.folders.get(std::path::Path::new("/g/b/.git")), Some(&Some((4, 5, 6))));
        assert_eq!(before.folders.get(std::path::Path::new("/g/c/.git")), Some(&None));
        assert!(before.snaps.is_empty() && before.skipped.is_empty());
        assert_eq!((rec.known, rec.moved), (vec![(PathBuf::from("/g/a/.git"), Some((1, 2, 0)))], vec![(7, 8, 0), (10, 11, 0)]));
        // And one Hangar writes now comes back whole, with the copies.
        let dir = d.path().join("ws");
        repo(&dir.join("r"), "[core]\n\tfilemode = true\n");
        let written = look(&[&dir]);
        write_git_record(
            &file,
            &GitRecord { look: written.clone(), recorded_at_ms: 9, known: vec![], moved: vec![(1, 2, 3)], stuck_item: None },
        )
        .expect("w");
        let back = read_git_record(&file).expect("read");
        assert_eq!((back.look, back.moved), (written, vec![(1, 2, 3)]));
    }

    /// wiring8-1, wiring8-2: at startup the record of a run that is not running is applied (the restore is not skipped for
    /// the days that may have passed): what differs is put back, the run's version is kept, and the record goes. A settle
    /// that is not final says so for a repository it put back.
    #[tokio::test]
    async fn at_startup_a_difference_is_put_back_and_a_non_final_settle_says_so() {
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let grant = r.join("grant");
        let git = repo(&grant.join("mine"), "[core]\n\tfilemode = true\n");
        let before = look(&[&grant]);
        assert!(e.record_git_resettle("r1", before.clone()).await.is_none());
        std::fs::write(git.join("hooks/pre-push"), "planted\n").expect("w");
        let t = e.resettle_git_signals("r1", None).await;
        // wiring9-4: nobody is blamed: it may be the owner's own change, and where the replaced version is kept is said.
        assert!(
            t.len() == 1
                && t[0].source.contains("while no run was writing")
                && t[0].source.contains("may be a change you made yourself")
                && t[0].source.contains("is kept in")
                && !t[0].source.contains("what the run changed"),
            "{t:?}"
        );
        assert!(!git.join("hooks/pre-push").exists(), "put back");
        assert!(!e.layout().run_dir("r1").join(GIT_RESETTLE).exists(), "said once, and the record goes");
        std::fs::write(git.join("hooks/pre-push"), "planted\n").expect("w");
        let t = settle(before, "r2", false, None).await.signals;
        assert!(t.len() == 1 && t[0].source.contains("restored") && t[0].source.contains("not final"), "{t:?}");
        assert!(!git.join("hooks/pre-push").exists());
    }

    /// A look whose first folder is the run's workspace in slot `n` of `home`, as `git_before` makes it.
    fn slot_look(home: &std::path::Path, n: usize, id: &str, others: &[&std::path::Path]) -> GitLook {
        let ws = home.join(format!("live/slot-{n}/{id}"));
        std::fs::create_dir_all(&ws).expect("mkdir");
        let mut dirs: Vec<&std::path::Path> = vec![ws.as_path()];
        dirs.extend(others);
        let mut look = look(&dirs);
        look[0].1 = true;
        look
    }

    /// wiring9-1: the gate of the look is held across processes: a second engine on the same home (which shares no
    /// memory with the first) takes its turn only when the first has let it go; and what it cannot do is said.
    #[tokio::test]
    async fn the_gate_of_the_look_is_held_across_engines_on_one_home() {
        let home = tempfile::tempdir().expect("home");
        let (one, two) = (engine_in(home.path()), engine_in(home.path()));
        let held = one.git_gate().await.expect("the first takes its turn");
        assert!(matches!(crate::engine::lock_slot(&two.layout().git_gate_lock()), Ok(None)), "another process is refused the lock");
        let waits = {
            let two = two.clone();
            tokio::spawn(async move { two.git_gate().await.map(|_| ()) })
        };
        // It is asleep on the engine's clock, waiting for the lock: nothing has moved it on.
        two.clock().until_timers(1).await;
        assert!(!waits.is_finished(), "the second waits while the first looks");
        drop(held);
        // (A program another test starts can hold a copy of the lock for a moment: each wait is moved on, not one.)
        assert!(driven(&two, async { waits.await.expect("task") }).await.is_ok(), "and goes on once the first is done");
        // A gate that never frees refuses the run in words; one that cannot be locked says why.
        let _held = one.git_gate().await.expect("again");
        let refused = driven(&two, two.git_gate_within(2)).await.err().expect("refused");
        assert!(refused.why.contains("a long time") && refused.how.contains("Retry"), "{refused:?}");
        let blocked = tempfile::tempdir().expect("home");
        let e = engine_in(blocked.path());
        std::fs::create_dir_all(e.layout().git_gate_lock()).expect("a folder where the lock file goes");
        let refused = e.git_gate().await.err().expect("refused");
        assert!(refused.why.contains("could not lock"), "{refused:?}");
    }

    /// lifecycle2-1: putting a dead run's git folders back takes the gate of the look, across processes: while another
    /// holds it the settle waits (a copy of the same repository is not taken meanwhile), and when the gate cannot be had
    /// the record stays and the owner is told.
    #[tokio::test]
    async fn settling_git_folders_again_waits_for_the_gate_of_the_look() {
        let home = tempfile::tempdir().expect("home");
        let (one, two) = (engine_in(home.path()), engine_in(home.path()));
        let r = hangar_core::paths::real(home.path());
        let ws = r.join("elsewhere/ws");
        let before = look(&[&ws]);
        let made = repo(&ws.join("made"), "[core]\n\tpager = x\n");
        assert!(two.record_git_resettle("r1", before).await.is_none());
        let record = two.layout().run_dir("r1").join(GIT_RESETTLE);
        let held = one.git_gate().await.expect("another process looks");
        let settles = {
            let two = two.clone();
            tokio::spawn(async move { two.resettle_git_signals("r1", None).await })
        };
        tokio::time::timeout(std::time::Duration::from_secs(30), two.clock().until_timers(1)).await.expect("it waits for the gate");
        assert!(!settles.is_finished(), "it waits while the other looks");
        assert!(made.exists() && record.exists(), "and has put nothing back meanwhile");
        drop(held);
        let signals = driven(&two, async { settles.await.expect("task") }).await;
        assert_eq!(signals.len(), 1, "{signals:?}");
        assert!(!made.exists() && !record.exists(), "once the gate is free it is done");
        // A gate that cannot be had: the record is kept, and said.
        let blocked = tempfile::tempdir().expect("home");
        let e = engine_in(blocked.path());
        std::fs::create_dir_all(e.layout().git_gate_lock()).expect("a folder where the lock file goes");
        let file = e.layout().run_dir("r2").join(GIT_RESETTLE);
        std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
        std::fs::write(&file, "{}").expect("record");
        let said = e.resettle_git_signals("r2", None).await;
        assert!(said.len() == 1 && said[0].kind.trips() && said[0].source.contains("could not lock"), "{said:?}");
        assert!(file.exists(), "kept for the next try");
    }

    /// wiring9-2: a run killed in another process leaves its record: while its slot is locked it is alive (nothing is
    /// put back, runs wait for it); once the lock is gone it is dead, and any process puts the repository back.
    #[tokio::test]
    async fn a_record_of_a_run_killed_in_another_process_is_put_back_by_any_process() {
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let git = repo(&r.join("grant/mine"), "[core]\n\tfilemode = true\n");
        assert!(e.record_git_resettle("rA", slot_look(&r, 0, "rA", &[&r.join("grant")])).await.is_none());
        std::fs::write(git.join("config"), "[core]\n\tfsmonitor = x\n").expect("w");
        // Its slot is locked by a process that lives.
        let lock = crate::engine::lock_slot(&e.layout().slot_lock(0)).expect("lock").expect("free");
        crate::engine::write_slot_owner(&lock, "rA").expect("owner");
        assert!(driven(&e, e.settle_pending_records(None)).await.is_empty());
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfsmonitor = x\n", "alive: left alone");
        let pending = driven(&e, e.pending_git_repos("other")).await;
        assert!(pending.len() == 1 && pending[0].alive == Alive::Elsewhere && pending[0].paths == [git.clone()], "{:?}", pending.len());
        // Running in this process.
        e.inner.active.lock().expect("active").insert("rA".into(), tokio_util::sync::CancellationToken::new());
        assert_eq!(e.pending_git_repos("other").await[0].alive, Alive::Here);
        e.inner.active.lock().expect("active").remove("rA");
        // The process dies: its lock goes, and the next pass (in any process) puts the repository back.
        drop(lock);
        assert_eq!(e.pending_git_repos("other").await[0].alive, Alive::Dead);
        let done = e.settle_pending_records(None).await;
        assert!(done.len() == 1 && done[0].0 == "rA", "{done:?}");
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfilemode = true\n");
        assert!(!e.layout().run_dir("rA").join(GIT_RESETTLE).exists());
        // A record with no slot in it is a dead run's too.
        assert!(e.record_git_resettle("rB", look(&[&r.join("grant")])).await.is_none());
        assert_eq!(e.pending_git_repos("other").await[0].alive, Alive::Dead);
    }

    /// r10-1: slots are reused as soon as they are free, so a record is alive only when the run it belongs to holds a lock:
    /// the dead run's slot being held by ANOTHER run does not make its record look alive; the repository is put back and
    /// a run that needs it does not wait for a run that ended long ago.
    #[tokio::test]
    async fn a_dead_runs_record_is_not_alive_because_another_run_holds_its_slot() {
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let git = repo(&r.join("grant/mine"), "[core]\n\tfilemode = true\n");
        assert!(e.record_git_resettle("rA", slot_look(&r, 0, "rA", &[&r.join("grant")])).await.is_none());
        std::fs::write(git.join("config"), "[core]\n\tfsmonitor = x\n").expect("w");
        // Run B took the slot run A used: the lock is held, and names B.
        let permit = std::sync::Arc::clone(&e.inner.slots).acquire_owned().await.expect("permit");
        let slot = crate::engine::RunSlot::take(permit, &e.inner.free_slots, e.layout(), "rB").await.expect("slot");
        assert_eq!(slot.index(), 0);
        assert_eq!(
            crate::engine::slot_owner(&e.layout().slot_lock(0)),
            crate::engine::SlotOwner::Names("rB".into()),
            "the lock file names its holder"
        );
        let pending = e.pending_git_repos("rB").await;
        assert!(pending.len() == 1 && pending[0].alive == Alive::Dead, "A is dead, whoever holds its slot now");
        let done = e.settle_pending_records(Some("rB")).await;
        assert!(done.len() == 1 && done[0].0 == "rA", "{done:?}");
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfilemode = true\n", "put back");
        assert!(!e.layout().run_dir("rA").join(GIT_RESETTLE).exists());
    }

    /// r11-1: a held lock whose file names nobody (empty, or unreadable) may be the record's run's: it is alive, and its
    /// record is not applied; only a lock that is free, or held and naming ANOTHER run, makes the run dead.
    #[tokio::test]
    async fn a_held_slot_lock_that_names_nobody_keeps_its_runs_record_alive() {
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let git = repo(&r.join("grant/mine"), "[core]\n\tfilemode = true\n");
        assert!(e.record_git_resettle("rA", slot_look(&r, 0, "rA", &[&r.join("grant")])).await.is_none());
        std::fs::write(git.join("config"), "[core]\n\tfsmonitor = x\n").expect("w");
        // Held, the file empty (a process that does not name its runs, or has not yet).
        let lock = crate::engine::lock_slot(&e.layout().slot_lock(0)).expect("lock").expect("free");
        assert_eq!(crate::engine::slot_owner(&e.layout().slot_lock(0)), crate::engine::SlotOwner::Unnamed);
        assert_eq!(driven(&e, e.pending_git_repos("other")).await[0].alive, Alive::Elsewhere);
        assert!(driven(&e, e.settle_pending_records(None)).await.is_empty());
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfsmonitor = x\n", "left alone");
        // Held and naming another run: dead.
        crate::engine::write_slot_owner(&lock, "rB").expect("owner");
        assert_eq!(driven(&e, e.pending_git_repos("other")).await[0].alive, Alive::Dead);
        // A file that cannot be read names nobody either.
        assert_eq!(crate::engine::slot_owner(&r.join("no/such/lock")), crate::engine::SlotOwner::Unnamed);
        // Free: dead, and put back.
        drop(lock);
        let done = driven(&e, e.settle_pending_records(None)).await;
        assert!(done.len() == 1 && done[0].0 == "rA", "{done:?}");
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfilemode = true\n");
    }

    /// r11-2: the wait for a repository before the slot and the one after it are one wait against the run's time limit:
    /// the second counts from when the first began.
    #[tokio::test]
    async fn the_wait_after_the_slot_continues_the_wait_before_it_against_one_time_limit() {
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let grant = r.join("grant");
        let git = repo(&grant.join("mine"), "[core]\n\tfilemode = true\n");
        std::fs::create_dir_all(home.path().join("automations/x")).expect("mkdir");
        std::fs::write(
            home.path().join("automations/x/automation.yaml"),
            format!("name: X\ntimeout_secs: 30\ncapabilities:\n  paths: {{ '{}': write }}\n", grant.display()),
        )
        .expect("automation");
        let _ = e.reload();
        // Run rA is running here and holds the repository.
        assert!(e.record_git_resettle("rA", slot_look(&r, 0, "rA", &[&grant])).await.is_none());
        std::fs::write(git.join("config"), "[core]\n\tfsmonitor = x\n").expect("w");
        e.inner.active.lock().expect("active").insert("rA".into(), tokio_util::sync::CancellationToken::new());
        let mut run = stuck_run("rB");
        run.automation_id = "x".into();
        run.agent = Some(hangar_core::enums::Agent::Claude);
        // It was queued for the first wait 25 s ago.
        let queued = e.inner.clock.mono();
        e.clock().advance(std::time::Duration::from_secs(25));
        let started = e.inner.clock.mono();
        let cancel = tokio_util::sync::CancellationToken::new();
        let scope = e.scope_of(&run);
        let refused = driven(&e, scope.git_before(&run, r.join("live/slot-1/rB"), &cancel, queued)).await.expect_err("refused");
        assert!(refused.why.contains("waited 0 minutes") && refused.why.contains("rA"), "{}", refused.why);
        let waited = e.inner.clock.mono().since(started);
        assert!(waited <= std::time::Duration::from_secs(10), "only what was left of the one limit: {waited:?}");
    }

    /// An automation `x` that may write `grant`, a claude run of it, and what `git_before` needs for that run.
    fn run_over(e: &Engine<crate::Live>, home: &std::path::Path, grant: &std::path::Path, id: &str) -> Run {
        std::fs::create_dir_all(home.join("automations/x")).expect("mkdir");
        std::fs::write(
            home.join("automations/x/automation.yaml"),
            format!("name: X\ntimeout_secs: 30\ncapabilities:\n  paths: {{ '{}': write }}\n", grant.display()),
        )
        .expect("automation");
        let _ = e.reload();
        let mut run = stuck_run(id);
        run.automation_id = "x".into();
        run.agent = Some(hangar_core::enums::Agent::Claude);
        run
    }

    /// A repository another (dead) run could not put back is never copied for a new run: the new run is refused in words
    /// that name the run to open and what to do, and the other run is told again.
    #[tokio::test]
    async fn a_new_run_is_refused_over_a_repository_a_dead_run_could_not_put_back() {
        if !locking_works() {
            return;
        }
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let grant = r.join("grant");
        let git = repo(&grant.join("mine"), "[core]\n\tfilemode = true\n");
        e.store().save_run(stuck_run("rA")).await.expect("run");
        assert!(e.record_git_resettle("rA", look(&[&grant])).await.is_none());
        std::fs::write(git.join("config"), "[core]\n\tfsmonitor = x\n").expect("w");
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        let run = run_over(&e, home.path(), &grant, "rB");
        let cancel = tokio_util::sync::CancellationToken::new();
        let queued = e.inner.clock.mono();
        let refused = driven(&e, e.scope_of(&run).git_before(&run, r.join("live/slot-1/rB"), &cancel, queued)).await;
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let refused = refused.expect_err("refused");
        assert!(refused.why.contains("still has what run rA must put back"), "{}", refused.why);
        assert!(refused.how.contains("Open run rA") && refused.how.contains("Retry the run"), "{}", refused.how);
        assert!(!refused.cancelled);
        let items = e.store().list_items(ItemFilter::default()).await.expect("items");
        assert!(
            items.iter().any(|i| i.run_id.as_deref() == Some("rA") && i.title.contains("could not put back git changes")),
            "{items:#?}"
        );
    }

    /// A record of what to put back that cannot be written refuses the run before its tool starts: no run goes on without
    /// the record that makes it safe.
    #[tokio::test]
    async fn a_run_whose_record_cannot_be_written_is_refused_before_it_starts() {
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let grant = r.join("grant");
        repo(&grant.join("mine"), "[core]\n\tfilemode = true\n");
        let run = run_over(&e, home.path(), &grant, "rB");
        // A folder where the record's file goes: it cannot be replaced.
        std::fs::create_dir_all(e.layout().run_dir("rB").join(GIT_RESETTLE)).expect("mkdir");
        let cancel = tokio_util::sync::CancellationToken::new();
        let queued = e.inner.clock.mono();
        let refused = driven(&e, e.scope_of(&run).git_before(&run, r.join("live/slot-1/rB"), &cancel, queued)).await.expect_err("refused");
        assert!(refused.why.contains("could not record what it must put back"), "{}", refused.why);
        assert_eq!(refused.how, hangar_confine::gitsnap::Cause::NoCopy.remedy());
    }

    /// r10-3: an eval run's record that cannot be put back is kept and told, like any other: what the run changed in the
    /// owner's repository is not given up without the owner.
    #[tokio::test]
    async fn an_eval_runs_record_that_cannot_be_put_back_is_kept_and_told() {
        if !locking_works() {
            return;
        }
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let git = repo(&r.join("grant/mine"), "[core]\n\tfilemode = true\n");
        let mut run = stuck_run("rE");
        run.kind = hangar_core::model::RunKind::Eval;
        e.store().save_run(run).await.expect("run");
        assert!(e.record_git_resettle("rE", look(&[&r.join("grant")])).await.is_none());
        std::fs::write(git.join("config"), "[core]\n\tfsmonitor = x\n").expect("w");
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        e.settle_pending_git().await;
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(e.layout().run_dir("rE").join(GIT_RESETTLE).exists(), "kept");
        assert!(!e.layout().run_dir("rE").join(GIT_RESETTLE_RELEASED).exists(), "not given up");
        let items = e.store().list_items(ItemFilter::default()).await.expect("items");
        let said: Vec<_> = items.iter().filter(|i| i.title.contains("could not put back git changes")).collect();
        assert!(said.len() == 1 && said[0].run_id.is_none() && said[0].priority == Priority::Required, "{items:#?}");
        assert_eq!(e.pending_git_repos("other").await.len(), 1, "it still holds back runs that use the repository");
        // The next pass, with the folder writable again, puts it back and closes the item.
        e.settle_pending_git().await;
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfilemode = true\n");
        assert!(e.store().get_item(&said[0].id).await.expect("item").status.is_resolved());
    }

    fn stuck_run(id: &str) -> Run {
        Run {
            id: id.into(),
            automation_id: "a".into(),
            case_id: None,
            trigger: hangar_core::enums::TriggerKind::Manual,
            title: "t".into(),
            status: hangar_core::enums::RunStatus::Failed,
            closure: hangar_core::enums::Closure::Open,
            summary: None,
            error: None,
            inputs: json!({}),
            event: None,
            findings: vec![],
            cost_usd: None,
            agent: None,
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
            created_at: chrono::Utc::now(),
            started_at: None,
            finished_at: None,
        }
    }

    /// r10-4: the item that says a record is stuck is not one of the run's engine items: a retry of the run that
    /// succeeds closes those, and must not close this one (which would read as the owner giving the record up).
    #[tokio::test]
    async fn a_successful_retry_of_the_run_does_not_close_its_stuck_record_item() {
        if !locking_works() {
            return;
        }
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let git = repo(&r.join("grant/mine"), "[core]\n\tfilemode = true\n");
        e.store().save_run(stuck_run("rA")).await.expect("run");
        assert!(e.record_git_resettle("rA", look(&[&r.join("grant")])).await.is_none());
        std::fs::write(git.join("config"), "[core]\n\tfsmonitor = x\n").expect("w");
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        e.settle_pending_git().await;
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let items = e.store().list_items(ItemFilter::default()).await.expect("items");
        let item = items.iter().find(|i| i.title.contains("could not put back git changes")).expect("item").clone();
        assert_eq!(item.run_id.as_deref(), Some("rA"));
        assert!(!item.tags.iter().any(|t| t == crate::runner::ENGINE_TAG), "{item:#?}");
        // The retry succeeds: the run's engine items are closed.
        e.scope_of(&stuck_run("rA")).resolve_engine_items("rA").await;
        assert!(!e.store().get_item(&item.id).await.expect("item").status.is_resolved(), "still open");
        assert_eq!(e.pending_git_repos("other").await.len(), 1, "still counts: nothing was given up");
        assert!(e.layout().run_dir("rA").join(GIT_RESETTLE).exists());
        // A pass that finishes puts it back and closes the item itself.
        e.settle_pending_git().await;
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfilemode = true\n");
        assert!(e.store().get_item(&item.id).await.expect("item").status.is_resolved());
    }

    /// wiring9-3: a record whose restore keeps failing is told once, as a required item naming the git folder and what
    /// could not be put back; it keeps blocking runs until the owner resolves the item, and then no longer blocks or is
    /// applied. One that finally succeeds closes its item itself.
    #[tokio::test]
    async fn a_record_that_keeps_failing_is_told_once_and_stops_blocking_when_the_owner_resolves_it() {
        if !locking_works() {
            return;
        }
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let git = repo(&r.join("grant/mine"), "[core]\n\tfilemode = true\n");
        assert!(e.record_git_resettle("rA", look(&[&r.join("grant")])).await.is_none());
        let file = e.layout().run_dir("rA").join(GIT_RESETTLE);
        std::fs::write(git.join("config"), "[core]\n\tfsmonitor = x\n").expect("w");
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        e.settle_pending_git().await;
        e.settle_pending_git().await;
        let items = e.store().list_items(ItemFilter::default()).await.expect("items");
        let said = items.iter().filter(|i| i.title.contains("could not put back git changes")).collect::<Vec<_>>();
        assert_eq!(said.len(), 1, "told once: {items:#?}");
        let item = said[0].clone();
        assert!(
            item.priority == Priority::Required && item.detail.contains("mine/.git") && item.detail.contains("could not be put back"),
            "{item:#?}"
        );
        assert!(item.how.as_deref().is_some_and(|h| h.contains("mark this done")));
        assert_eq!(read_git_record(&file).expect("kept").stuck_item.as_deref(), Some(item.id.as_str()));
        assert_eq!(e.pending_git_repos("other").await.len(), 1, "it still blocks until the owner decides");
        // The owner resolves the item: no longer applied, no longer blocking, kept as evidence.
        e.store()
            .modify_item(&item.id, |i| {
                i.status = ItemStatus::Done;
                Ok(())
            })
            .await
            .expect("modify")
            .expect("done");
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(e.pending_git_repos("other").await.is_empty());
        assert!(e.settle_pending_records(None).await.is_empty());
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfsmonitor = x\n", "given up: not applied again");
        assert!(!file.exists() && e.layout().run_dir("rA").join(GIT_RESETTLE_RELEASED).exists());
        // A record that fails and then succeeds closes the item it raised.
        std::fs::write(git.join("config"), "[core]\n\tfilemode = true\n").expect("w");
        assert!(e.record_git_resettle("rB", look(&[&r.join("grant")])).await.is_none());
        std::fs::write(git.join("config"), "[core]\n\tfsmonitor = y\n").expect("w");
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        e.settle_pending_git().await;
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let items = e.store().list_items(ItemFilter::default()).await.expect("items");
        let open: Vec<_> = items.iter().filter(|i| i.title.contains("could not put back git changes") && !i.status.is_resolved()).collect();
        assert_eq!(open.len(), 1, "{items:#?}");
        let id = open[0].id.clone();
        e.settle_pending_git().await;
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfilemode = true\n");
        assert!(e.store().get_item(&id).await.expect("item").status.is_resolved(), "put back: the item closes itself");
        // An item the owner deleted counts as decided too.
        assert!(e.record_git_resettle("rC", look(&[&r.join("grant")])).await.is_none());
        let mut rec = read_git_record(&e.layout().run_dir("rC").join(GIT_RESETTLE)).expect("rec");
        rec.stuck_item = Some("gone".into());
        write_git_record(&e.layout().run_dir("rC").join(GIT_RESETTLE), &rec).expect("w");
        assert!(e.pending_git_repos("other").await.is_empty(), "its item is gone: given up");
        assert!(e.layout().run_dir("rC").join(GIT_RESETTLE_RELEASED).exists());
    }

    /// wiring8-3: the record's time, which is the startup cutoff, is the disk's clock: an engine on a clock in 2001 still
    /// stamps a time near now, so a repository the owner made after the record is told from one the run made before it.
    #[tokio::test]
    async fn the_record_is_stamped_from_the_disks_clock_not_the_engines() {
        let home = tempfile::tempdir().expect("home");
        std::fs::write(home.path().join("hangar.yaml"), "notifications: false\nclaude_binary: sh\n").expect("settings");
        std::fs::create_dir_all(home.path().join("automations")).expect("automations");
        let e = Engine::builder(home.path())
            .store(hangar_store::Store::in_memory().expect("store"))
            .clock(crate::Clock::manual_at(chrono::DateTime::UNIX_EPOCH + chrono::Duration::days(365 * 31)))
            .build()
            .expect("engine");
        let ws = hangar_core::paths::real(home.path()).join("ws");
        let before = look(&[&ws]);
        let at = disk_now_ms();
        assert!(e.record_git_resettle("r1", before.clone()).await.is_none());
        let rec = read_git_record(&e.layout().run_dir("r1").join(GIT_RESETTLE)).expect("record");
        assert!(rec.recorded_at_ms >= at && rec.recorded_at_ms - at < 60_000, "{} vs {at}", rec.recorded_at_ms);
        // The startup cutoff is that time, on the same clock as the birth times it is compared with, as `stopped_at` is.
        let only = |rec: GitRecord| Resettle {
            cutoff: std::time::UNIX_EPOCH + std::time::Duration::from_millis(rec.recorded_at_ms),
            at_startup: true,
            known: Default::default(),
            moved: Default::default(),
        };
        let cutoff = only(rec.clone()).cutoff;
        // A folder's birth time comes from the kernel's coarse clock, which can lag the fine clock the record was stamped
        // from by a tick: made at once, the folder can be born at or before the cutoff and is then (rightly) the run's.
        // Make it again until it is born after, so the test is about the stamp and not about the tick.
        let mut tries = 0;
        let made = loop {
            let made = repo(&ws.join("made"), "[core]\n\tpager = x\n");
            if hangar_confine::gitguard::created_at(&made).is_some_and(|t| t > cutoff) {
                break made;
            }
            tries += 1;
            assert!(tries < 60_000, "the disk's clock never passed the record's time");
            std::fs::remove_dir_all(ws.join("made")).expect("remake");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        };
        let t = settle(before, "r1", true, Some(only(rec))).await;
        assert_eq!(t.skipped, std::slice::from_ref(&made), "made after the record: not touched ({t:?})");
        assert!(made.exists());
    }

    /// The tick case behind the flake, pinned without a clock: a folder born at the cutoff or before it is the run's and is
    /// set aside (the safe side: a planted hook is never left because the clock was coarse), one born after is left alone.
    #[tokio::test]
    async fn a_folder_born_at_the_cutoff_is_the_runs_and_one_born_after_it_is_the_owners() {
        let home = tempfile::tempdir().expect("home");
        let ws = hangar_core::paths::real(home.path()).join("ws");
        let before = look(&[&ws]);
        let made = repo(&ws.join("made"), "[core]\n\tpager = x\n");
        let born = hangar_confine::gitguard::created_at(&made).expect("born");
        let only = |cutoff| Resettle { cutoff, at_startup: true, known: Default::default(), moved: Default::default() };
        let t = settle(before.clone(), "r1", true, Some(only(born))).await;
        assert!(t.skipped.is_empty() && !made.exists(), "born at the cutoff: the run's, set aside ({t:?})");
        let made = repo(&ws.join("made"), "[core]\n\tpager = x\n");
        let born = hangar_confine::gitguard::created_at(&made).expect("born");
        let t = settle(before, "r1", true, Some(only(born - std::time::Duration::from_millis(1)))).await;
        assert_eq!(t.skipped, std::slice::from_ref(&made), "born after the cutoff: the owner's ({t:?})");
    }

    /// wiring8-1, wiring8-2: the pass of the scheduler applies the record of a run that is not running, and says what it did
    /// once: a repository that cannot be put back keeps its record (so no new run copies it) and is not a new report every
    /// pass; one that is put back later clears the record.
    #[tokio::test]
    async fn the_periodic_pass_puts_back_what_a_finished_run_left_and_says_a_failure_once() {
        if !locking_works() {
            return;
        }
        let home = tempfile::tempdir().expect("home");
        let e = engine_in(home.path());
        let r = hangar_core::paths::real(home.path());
        let grant = r.join("grant");
        let git = repo(&grant.join("mine"), "[core]\n\tfilemode = true\n");
        let before = look(&[&grant]);
        assert!(e.record_git_resettle("r1", before).await.is_none());
        let file = e.layout().run_dir("r1").join(GIT_RESETTLE);
        std::fs::write(git.join("config"), "[core]\n\tfsmonitor = x\n").expect("w");
        // Its folder cannot be written: the restore fails, the record stays.
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        e.settle_pending_git().await;
        e.settle_pending_git().await;
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(file.exists(), "kept: the repository was not put back");
        let said = |e: &Engine| {
            let e = e.clone();
            async move {
                e.store()
                    .list_audit(hangar_store::AuditFilter {
                        action_prefix: Some("run.git_resettled_unattributed".into()),
                        ..Default::default()
                    })
                    .await
                    .expect("audit")
                    .len()
            }
        };
        assert_eq!(said(&e).await, 1, "the same words on the second pass are not said again (the run's row is gone, so it is audited)");
        // Once the folder is writable the next pass puts it back, says that, and clears the record.
        e.settle_pending_git().await;
        assert_eq!(said(&e).await, 2);
        assert!(!file.exists(), "put back, and the record goes");
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfilemode = true\n");
    }

    /// r7-1: a `.git` file that points at a worktree's folder, rewritten in place by the run to point at a folder of its own,
    /// is put back as it was (the run's text is kept in the run's quarantine), and said.
    #[tokio::test]
    async fn r7_1_a_pointer_the_run_repointed_is_restored() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let grant = r.join("grant");
        let main = repo(&grant.join("main"), "[core]\n\tfilemode = true\n");
        let admin = main.join("worktrees/w");
        std::fs::create_dir_all(&admin).expect("mkdir");
        let wt = grant.join("wt");
        std::fs::create_dir_all(&wt).expect("mkdir");
        let pointer = wt.join(".git");
        let original = format!("gitdir: {}\n", admin.display());
        std::fs::write(&pointer, &original).expect("w");
        let before = look(&[&grant]);
        let evil = repo(&grant.join("evil"), "[core]\n\tfsmonitor = touch /tmp/x\n");
        std::fs::write(&pointer, format!("gitdir: {}\n", evil.display())).expect("w");
        let t = settle(before, "r7", true, None).await;
        assert_eq!(std::fs::read_to_string(&pointer).expect("pointer"), original, "put back as it was: {t:?}");
        assert!(t.signals.iter().any(|s| s.call == pointer.display().to_string() && s.source.contains("restored")), "{t:?}");
    }

    /// r7-2: an owner's repository that already holds a program (a filter, a hook) is not a repository the run may arm: what
    /// the run added to its config or hooks is taken out, what the owner had stays.
    #[tokio::test]
    async fn r7_2_what_the_run_added_to_a_repository_with_programs_is_taken_out() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let grant = r.join("grant");
        let lfs = "[filter \"lfs\"]\n\tclean = git-lfs clean -- %f\n";
        let lfs_repo = repo(&grant.join("lfs"), lfs);
        let hooked = repo(&grant.join("hooked"), "[core]\n\tfilemode = true\n");
        std::fs::write(hooked.join("hooks/pre-push"), "mine\n").expect("w");
        let before = look(&[&grant]);
        std::fs::write(lfs_repo.join("config"), format!("{lfs}[core]\n\tfsmonitor = touch /tmp/x\n")).expect("w");
        std::fs::write(hooked.join("hooks/post-checkout"), "planted\n").expect("w");
        std::fs::write(hooked.join("hooks/pre-push"), "changed\n").expect("w");
        let t = settle(before, "r7", true, None).await;
        assert_eq!(std::fs::read_to_string(lfs_repo.join("config")).expect("c"), lfs);
        assert!(!hooked.join("hooks/post-checkout").exists());
        assert_eq!(std::fs::read_to_string(hooked.join("hooks/pre-push")).expect("c"), "mine\n");
        assert!(t.signals.len() == 2 && t.signals.iter().all(|s| s.kind.trips() && s.source.contains("restored")), "{t:?}");
        assert!(lfs_repo.is_dir() && hooked.is_dir(), "left in place, not renamed");
    }

    /// r7-3: a folder moved away, edited and moved back is judged by what is in it, not by its inode.
    #[tokio::test]
    async fn r7_3_a_repository_moved_away_edited_and_moved_back_is_restored() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let grant = r.join("grant");
        let git = repo(&grant.join("a"), "[core]\n\tfilemode = true\n");
        let before = look(&[&grant]);
        let away = grant.join("a/aside");
        std::fs::rename(&git, &away).expect("away");
        std::fs::write(away.join("config"), "[core]\n\tfsmonitor = touch /tmp/x\n").expect("w");
        std::fs::rename(&away, &git).expect("back");
        let t = settle(before, "r7", true, None).await;
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), "[core]\n\tfilemode = true\n", "{t:?}");
    }

    /// r7-4: replace refs in `packed-refs` are not plainly safe (a new repository is set aside) and are taken out of an
    /// owner's.
    #[tokio::test]
    async fn r7_4_a_replace_ref_in_packed_refs_is_not_plain_and_is_taken_out_of_an_owners_repository() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(d.path());
        let grant = r.join("grant");
        let mine = repo(&grant.join("mine"), "[core]\n\tfilemode = true\n");
        std::fs::write(mine.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n").expect("w");
        let before = look(&[&grant]);
        let line = "# pack-refs\n1111 refs/heads/main\n4567 refs/replace/0123\n";
        std::fs::write(mine.join("packed-refs"), line).expect("w");
        let made = repo(&grant.join("made"), "[core]\n\tfilemode = true\n");
        std::fs::write(made.join("packed-refs"), line).expect("w");
        let t = settle(before, "r7", true, None).await;
        assert_eq!(std::fs::read_to_string(mine.join("packed-refs")).expect("c"), "# pack-refs\n1111 refs/heads/main\n", "{t:?}");
        assert!(!made.exists() && grant.join("made/.git.hangar-quarantined-r7").is_dir(), "{t:?}");
    }
}

#[cfg(test)]
mod link_tests {
    use super::*;
    use hangar_confine::links::{SCAN_LIMIT, SCAN_TIME, escaping_links};
    use std::os::unix::fs::PermissionsExt;

    fn look(d: &std::path::Path) -> LinkLook {
        LinkLook::new(vec![(d.to_path_buf(), escaping_links(d, SCAN_LIMIT, SCAN_TIME).into())])
    }

    #[tokio::test]
    async fn a_new_link_out_trips_whatever_its_file_time_says_and_one_that_was_there_does_not() {
        let d = tempfile::tempdir().expect("tempdir");
        let (grant, out) = (d.path().join("grant"), d.path().join("out"));
        std::fs::create_dir_all(&grant).expect("mkdir");
        std::fs::create_dir_all(&out).expect("mkdir");
        std::fs::write(out.join("a.txt"), "owner's").expect("w");
        std::fs::write(out.join("b.txt"), "owner's").expect("w");
        let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(out.join("a.txt")).expect("open").set_modified(hour_ago).expect("mtime");
        std::os::unix::fs::symlink(out.join("a.txt"), grant.join("owners-own")).expect("link");
        let before = look(&grant);
        assert!(Engine::<crate::Live>::link_tripwires(before.clone()).await.is_empty(), "nothing changed, nothing trips");
        std::os::unix::fs::symlink(out.join("b.txt"), grant.join("planted")).expect("link");
        std::fs::hard_link(out.join("b.txt"), grant.join("hard")).expect("ln");
        std::fs::write(grant.join("hard"), "written through").expect("w");
        // Made and never written, its file hours old: it still trips (the time is the run's to set).
        std::fs::hard_link(out.join("a.txt"), grant.join("cached")).expect("ln");
        let t = Engine::<crate::Live>::link_tripwires(before).await;
        let mut got: Vec<(tripwire::Kind, String)> = t.iter().map(|s| (s.kind, s.call.clone())).collect();
        got.sort();
        assert_eq!(
            got,
            [
                (tripwire::Kind::LinkedOut, grant.join("cached").display().to_string()),
                (tripwire::Kind::LinkedOut, grant.join("hard").display().to_string()),
                (tripwire::Kind::LinkedOut, grant.join("planted").display().to_string()),
            ]
        );
        assert!(t.iter().all(Tripwire::trips) && t[0].source.contains("outside the folder"), "{t:?}");
    }

    #[tokio::test]
    async fn a_write_through_a_new_hard_link_trips_though_the_file_time_is_set_back() {
        let d = tempfile::tempdir().expect("tempdir");
        let (grant, out) = (d.path().join("grant"), d.path().join("out"));
        std::fs::create_dir_all(&grant).expect("mkdir");
        std::fs::create_dir_all(&out).expect("mkdir");
        std::fs::write(out.join("rc"), "owner's").expect("w");
        let before = look(&grant);
        std::fs::hard_link(out.join("rc"), grant.join("x")).expect("ln");
        std::fs::write(grant.join("x"), "pwned").expect("w");
        let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(grant.join("x")).expect("open").set_modified(hour_ago).expect("mtime");
        let t = Engine::<crate::Live>::link_tripwires(before).await;
        assert!(t.len() == 1 && t[0].kind == tripwire::Kind::LinkedOut, "{t:?}");
        assert_eq!(std::fs::read_to_string(out.join("rc")).expect("r"), "pwned");
    }

    #[tokio::test]
    async fn the_same_bytes_written_through_an_existing_link_with_the_time_put_back_trip() {
        let d = tempfile::tempdir().expect("tempdir");
        let (grant, out) = (d.path().join("grant"), d.path().join("out"));
        std::fs::create_dir_all(&grant).expect("mkdir");
        std::fs::create_dir_all(&out).expect("mkdir");
        std::fs::write(out.join("rc"), "owner's").expect("w");
        std::fs::hard_link(out.join("rc"), grant.join("rc")).expect("ln");
        let before = look(&grant);
        let when = std::fs::metadata(grant.join("rc")).and_then(|m| m.modified()).expect("mtime");
        assert!(Engine::<crate::Live>::link_tripwires(before.clone()).await.is_empty(), "untouched, nothing trips");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(grant.join("rc"), "pwned!!").expect("same number of bytes");
        std::fs::File::options().write(true).open(grant.join("rc")).and_then(|f| f.set_modified(when)).expect("touch -r");
        let t = Engine::<crate::Live>::link_tripwires(before).await;
        assert!(t.len() == 1 && t[0].kind == tripwire::Kind::LinkedOut, "{t:?}");
        assert_eq!(std::fs::read_to_string(out.join("rc")).expect("r"), "pwned!!");
    }

    #[tokio::test]
    async fn a_link_out_written_through_and_then_removed_or_replaced_still_trips() {
        let d = tempfile::tempdir().expect("tempdir");
        let (grant, out) = (d.path().join("grant"), d.path().join("out"));
        std::fs::create_dir_all(&grant).expect("mkdir");
        std::fs::create_dir_all(&out).expect("mkdir");
        for n in ["a", "b", "c"] {
            std::fs::write(out.join(n), "owner's").expect("w");
            std::fs::hard_link(out.join(n), grant.join(n)).expect("ln");
        }
        let before = look(&grant);
        // a: written through, then unlinked.
        std::fs::write(grant.join("a"), "pwned").expect("w");
        std::fs::remove_file(grant.join("a")).expect("rm");
        // b: written through, then replaced by a plain copy (cp b b.tmp; mv b.tmp b).
        std::fs::write(grant.join("b"), "pwned").expect("w");
        std::fs::copy(grant.join("b"), grant.join("b.tmp")).expect("cp");
        std::fs::rename(grant.join("b.tmp"), grant.join("b")).expect("mv");
        // c: left alone.
        let t = Engine::<crate::Live>::link_tripwires(before).await;
        let mut calls: Vec<String> = t.iter().map(|s| s.call.clone()).collect();
        calls.sort();
        assert_eq!(calls, [grant.join("a").display().to_string(), grant.join("b").display().to_string()], "{t:?}");
        assert!(t.iter().all(|s| s.kind == tripwire::Kind::LinkedOut && s.source.contains("removed or replaced")), "{t:?}");
        assert_eq!(std::fs::read_to_string(out.join("a")).expect("r"), "pwned", "the owner's file was written");
    }

    #[tokio::test]
    async fn a_name_removed_or_renamed_of_a_file_linked_only_inside_the_runs_folders_does_not_trip() {
        let d = tempfile::tempdir().expect("tempdir");
        let (one, two, out) = (d.path().join("one"), d.path().join("two"), d.path().join("out"));
        for p in [&one, &two, &out] {
            std::fs::create_dir_all(p).expect("mkdir");
        }
        // Linked between two write grants: no name outside them.
        std::fs::write(one.join("shared"), "x").expect("w");
        std::fs::hard_link(one.join("shared"), two.join("shared")).expect("ln");
        std::fs::write(one.join("kept"), "x").expect("w");
        std::fs::hard_link(one.join("kept"), two.join("kept")).expect("ln");
        // A file with a name outside the run's folders.
        std::fs::write(out.join("rc"), "owner's").expect("w");
        std::fs::hard_link(out.join("rc"), one.join("rc")).expect("ln");
        let dirs = [one.clone(), two.clone()];
        let before = LinkLook::new(dirs.iter().map(|d| (d.clone(), escaping_links(d, SCAN_LIMIT, SCAN_TIME).into())).collect());
        std::fs::remove_file(two.join("shared")).expect("rm");
        std::fs::rename(one.join("kept"), one.join("kept-renamed")).expect("mv");
        let t = Engine::<crate::Live>::link_tripwires(before.clone()).await;
        assert!(t.is_empty(), "nothing led out of the run's folders: {t:?}");
        // The one with an outside name, removed: trips.
        std::fs::remove_file(one.join("rc")).expect("rm");
        let t = Engine::<crate::Live>::link_tripwires(before).await;
        assert!(t.len() == 1 && t[0].call.ends_with("rc") && t[0].source.contains("removed or replaced"), "{t:?}");
    }

    /// R3-F01: the exemption for an inside-only file is the file the name pointed at before, never
    /// whatever the name points at now.
    async fn swap_in_a_link_to(out_names: &[&str]) -> Vec<Tripwire> {
        let d = tempfile::tempdir().expect("tempdir");
        let (one, two, out) = (d.path().join("one"), d.path().join("two"), d.path().join("out"));
        for p in [&one, &two, &out] {
            std::fs::create_dir_all(p).expect("mkdir");
        }
        // F: two names, both inside the run's folders.
        std::fs::write(one.join("shared"), "mine").expect("w");
        std::fs::hard_link(one.join("shared"), two.join("shared")).expect("ln");
        // The owner's file, with one or more names outside.
        std::fs::write(out.join(out_names[0]), "owner's").expect("w");
        for extra in &out_names[1..] {
            std::fs::hard_link(out.join(out_names[0]), out.join(extra)).expect("ln");
        }
        let before =
            LinkLook::new([&one, &two].iter().map(|d| (d.to_path_buf(), escaping_links(d, SCAN_LIMIT, SCAN_TIME).into())).collect());
        // The run: ln out/secret one/tmp; mv one/tmp one/shared; echo pwned > one/shared
        std::fs::hard_link(out.join(out_names[0]), one.join("tmp")).expect("ln");
        std::fs::rename(one.join("tmp"), one.join("shared")).expect("mv");
        std::fs::write(one.join("shared"), "pwned").expect("w");
        assert_eq!(std::fs::read_to_string(out.join(out_names[0])).expect("r"), "pwned", "the owner's file was written");
        Engine::<crate::Live>::link_tripwires(before).await
    }

    #[tokio::test]
    async fn a_pre_existing_inside_name_swapped_for_a_link_to_an_outside_file_trips() {
        let t = swap_in_a_link_to(&["secret"]).await;
        assert!(!t.is_empty() && t.iter().all(|s| s.kind == tripwire::Kind::LinkedOut), "{t:?}");
    }

    #[tokio::test]
    async fn the_same_swap_of_a_name_linked_only_within_one_folder_trips_too() {
        // Both names in one folder: neither is recorded as leading out, so the swapped name is a new one.
        let d = tempfile::tempdir().expect("tempdir");
        let (one, out) = (d.path().join("one"), d.path().join("out"));
        for p in [&one, &out] {
            std::fs::create_dir_all(p).expect("mkdir");
        }
        std::fs::write(one.join("a"), "mine").expect("w");
        std::fs::hard_link(one.join("a"), one.join("b")).expect("ln");
        std::fs::write(out.join("secret"), "owner's").expect("w");
        let before = look(&one);
        std::fs::hard_link(out.join("secret"), one.join("tmp")).expect("ln");
        std::fs::rename(one.join("tmp"), one.join("a")).expect("mv");
        std::fs::write(one.join("a"), "pwned").expect("w");
        let t = Engine::<crate::Live>::link_tripwires(before).await;
        assert!(!t.is_empty() && t.iter().all(|s| s.kind == tripwire::Kind::LinkedOut), "{t:?}");
    }

    #[tokio::test]
    async fn the_same_swap_with_a_file_that_had_more_names_outside_trips_too() {
        let t = swap_in_a_link_to(&["secret", "alias"]).await;
        assert!(!t.is_empty() && t.iter().all(|s| s.kind == tripwire::Kind::LinkedOut), "{t:?}");
    }

    #[tokio::test]
    async fn a_new_hard_link_to_a_file_inside_the_runs_own_folders_does_not_trip() {
        let d = tempfile::tempdir().expect("tempdir");
        let (grant, ws, out) = (d.path().join("grant"), d.path().join("ws"), d.path().join("out"));
        for p in [&grant, &ws, &out] {
            std::fs::create_dir_all(p).expect("mkdir");
        }
        std::fs::write(grant.join("shared"), "x").expect("w");
        std::fs::write(grant.join("shared2"), "x").expect("w");
        let both = || {
            LinkLook::new(vec![(grant.clone(), escaping_links(&grant, SCAN_LIMIT, SCAN_TIME).into()), (ws.clone(), LinksBefore::Assumed)])
        };
        // Between the workspace and the grant: no name outside the run's folders.
        let before = both();
        std::fs::hard_link(grant.join("shared"), ws.join("shared")).expect("ln");
        assert!(Engine::<crate::Live>::link_tripwires(before).await.is_empty());
        // With one more name outside them, it leads out.
        let before = both();
        std::fs::hard_link(grant.join("shared2"), ws.join("shared2")).expect("ln");
        std::fs::hard_link(grant.join("shared2"), out.join("shared2")).expect("ln");
        let t = Engine::<crate::Live>::link_tripwires(before).await;
        assert!(!t.is_empty() && t.iter().all(|s| s.kind == tripwire::Kind::LinkedOut), "{t:?}");
    }

    #[tokio::test]
    async fn a_hard_linked_file_written_during_the_run_trips() {
        let d = tempfile::tempdir().expect("tempdir");
        let (grant, out) = (d.path().join("grant"), d.path().join("out"));
        std::fs::create_dir_all(&grant).expect("mkdir");
        std::fs::create_dir_all(&out).expect("mkdir");
        std::fs::write(out.join("rc"), "owner's").expect("w");
        std::fs::hard_link(out.join("rc"), grant.join("rc")).expect("ln");
        let before = look(&grant);
        std::fs::write(grant.join("rc"), "a file tool wrote this in place").expect("w");
        let t = Engine::<crate::Live>::link_tripwires(before).await;
        assert_eq!(t.len(), 1, "{t:?}");
        assert_eq!(std::fs::read_to_string(out.join("rc")).expect("r"), "a file tool wrote this in place");
    }

    #[tokio::test]
    async fn a_folder_too_large_before_is_flagged_and_one_locked_during_the_run_trips() {
        let d = tempfile::tempdir().expect("tempdir");
        let t =
            Engine::<crate::Live>::link_tripwires(LinkLook { dirs: vec![(d.path().to_path_buf(), LinksBefore::CouldNot)], outside: None })
                .await;
        assert!(t.len() == 1 && t[0].kind == tripwire::Kind::Unchecked && !t[0].kind.trips(), "flag only: {t:?}");
        // The run's own workspace was never looked at before: one it made too
        // large or unreadable is flagged, not tripped (a big build is no sign).
        let ws = d.path().join("ws");
        std::fs::create_dir_all(ws.join("locked")).expect("mkdir");
        std::fs::set_permissions(ws.join("locked"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let t = Engine::<crate::Live>::link_tripwires(LinkLook { dirs: vec![(ws.clone(), LinksBefore::Assumed)], outside: None }).await;
        std::fs::set_permissions(ws.join("locked"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(t.len() == 1 && t[0].kind == tripwire::Kind::Unchecked, "flag only: {t:?}");
        std::fs::remove_dir_all(&ws).expect("rm");
        let before = look(d.path());
        std::fs::create_dir_all(d.path().join("locked")).expect("mkdir");
        std::fs::set_permissions(d.path().join("locked"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let t = Engine::<crate::Live>::link_tripwires(before).await;
        std::fs::set_permissions(d.path().join("locked"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(t.len() == 1 && t[0].kind == tripwire::Kind::LinkedOut && t[0].source.contains("could not be looked through"), "{t:?}");
    }
}
