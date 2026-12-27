//! `reads: granted` in the engine (#69): which folders an AI-tool run may read beyond its workspace and
//! its path grants, what its recent runs read outside them, the one-click offer to grant that (with Undo),
//! and the switch itself.
//!
//! - [`plan_for`] is the run's read plan: its automation folder, the knowledge packs it links and the
//!   folders its programs are found in. `None` for a home on `open` and for a command automation.
//! - [`reads_report`] says, per automation, which files and folders its recent runs' tool calls named that no
//!   grant covers. **What it can see** (`reads_scan`): the paths a read tool's fields and a shell command's
//!   arguments name (`Read`, `view_file`, `list_dir`, `cat ~/x`, `ls /srv/y`, `$HOME/z`), in the last runs' transcripts,
//!   that exist now, from every call except a read tool's that ended in an error (a failed *shell* command still
//!   counts: it may have read several files before one failed), never what a command writes or is given as text.
//!   **What it cannot:** what a program reads by itself (`git` reading `~/.gitconfig`, a script
//!   reading its config), paths built at run time (`$X/y`, a glob, a path relative to a folder it `cd`ed into),
//!   and anything a run never tried. A clean report is therefore never proof that switching is safe; it lists
//!   what is known to break.
//! - [`Engine::add_read_grants`] and [`Engine::undo_read_grants`] write and put back exactly the lines shown.
//! - [`Engine::set_reads`] switches the home, naming the automations that would lose access.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::Duration;
use hangar_confine::reads::{ReadPlan, system_reads, tool_dirs};
use hangar_core::enums::Reads;
use hangar_core::model::AuditEntry;
use hangar_core::paths::real;
use hangar_core::registry::{Registry, Resolved};
use hangar_core::spec::Settings;
use hangar_core::tag_edit::{line_diff, nested_value, set_nested_key, set_top_entry};
use hangar_store::{RunFilter, Store};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{Engine, EngineError, Result};

/// How many of an automation's latest runs, and how far back, the report reads.
pub const RUNS_LOOKED_AT: usize = 20;
pub const WINDOW_DAYS: i64 = 30;
/// How many runs must name a path in the owner's own folders before it is offered as a grant.
pub const USER_DATA_RUNS: usize = 2;
/// The owner's own folders under the home folder, whose contents one run's say-so does not offer.
const USER_DATA: &[&str] = &["Documents", "Desktop", "Downloads", "Pictures", "Movies", "Music", "Library/Mobile Documents"];
/// The most paths offered for one automation at once; the rest wait for the next look.
pub const MAX_OFFERED: usize = 12;
/// The most paths the scan cache holds in all.
const MAX_CACHED_PATHS: usize = 200_000;
/// The most of one transcript read, as for usage (`cap_tune`).
const MAX_TRANSCRIPT: u64 = 32 * 1024 * 1024;

/// The extra folders a granted run may read, besides its workspace and its path grants: its automation folder, the
/// folder of each linked pack that gives runs its folders (not a `lookup` pack's), and the folders its programs are in.
pub fn extras(r: &Resolved<'_>, path_var: &std::ffi::OsStr, home: &Path) -> Vec<PathBuf> {
    let mut out = vec![real(&r.automation.dir)];
    // The same test as the folder grants (`confinement::grants`): a `lookup` pack is reached through the knowledge tool
    // only, so its folder is neither granted nor in the print, and not readable here either (#88 R02-F001).
    out.extend(r.knowledge.iter().filter(|k| k.spec.access.paths()).map(|k| real(&k.dir)));
    out.extend(tool_dirs(path_var, home));
    out
}

/// What a run of `r` may read under the home's `reads` setting: `None` on `open` or for a command automation
/// (which no AI tool runs).
pub fn plan_for(settings: &Settings, r: &Resolved<'_>) -> Option<ReadPlan> {
    if settings.reads != Reads::Granted || r.executor.agent().is_none() {
        return None;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let path = std::env::var_os("PATH").unwrap_or_default();
    Some(ReadPlan::here(extras(r, &path, &home)))
}

/// The grants of a run of `r` before anything is prepared for it: the plan from its capabilities, the denials,
/// the read plan and the environment it is passed. A run adds its Hangar-run tool and knowledge servers to
/// this; [`preview_grants`] adds placeholders for them. One place, so the owner's view and a run agree.
pub fn planned_grants(r: &Resolved<'_>, settings: &Settings, deny_read: Vec<crate::confinement::DenyRead>) -> crate::confinement::Grants {
    let mut g = crate::confinement::grants(r, &settings.baseline_tools);
    g.deny_read = deny_read;
    // #88 mcr-2: a clone withheld for holding a login is also kept from reading under `reads: open`.
    g.deny_withheld();
    g.reads = plan_for(settings, r);
    g.env.pass = settings.pass_env.clone();
    g
}

/// What an automation's run is told to allow, for the owner to read (#88 T09-F004): the grants of a run
/// ([`planned_grants`], with the denials as the home sets them) and a placeholder for each server a run
/// prepares for its Hangar-run tools and knowledge lookup, so their rules show.
pub fn preview_grants(root: &Path, r: &Resolved<'_>, settings: &Settings) -> crate::confinement::Grants {
    let denials = crate::confinement::denials(root, settings, &r.automation.spec.capabilities.secrets, None);
    let mut g = planned_grants(r, settings, denials);
    let server = |name: &str, tools: Vec<String>, command: &'static str| crate::tools::ToolsServer {
        server: name.to_string(),
        spec: PathBuf::from("<spec>"),
        tools,
        program: PathBuf::from("hangar"),
        command,
    };
    let tools: Vec<String> = r
        .automation
        .spec
        .capabilities
        .tools
        .iter()
        .filter_map(|t| t.hangar())
        .flat_map(|t| t.commands.iter().map(|c| t.tool_name(c)))
        .collect();
    if !tools.is_empty() && r.executor.agent().is_some() {
        g.tools_server = Some(server("hangar_tools", tools, "tools-mcp"));
    }
    if r.knowledge.iter().any(|k| k.spec.access.lookup()) && r.executor.agent().is_some() {
        g.knowledge_server =
            Some(server("hangar_knowledge", crate::kindex::TOOLS.iter().map(|t| (*t).to_string()).collect(), "knowledge-mcp"));
    }
    g
}

// ---- the report -------------------------------------------------------------------------------

/// One path some recent runs read that no grant covers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OutsideRead {
    /// As the grant would name it (`~/…` under the home folder).
    pub path: String,
    pub folder: bool,
    /// In how many of the runs looked at.
    pub runs: usize,
}

/// What one automation's recent runs read outside what a `granted` run may.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AutomationReads {
    pub id: String,
    pub name: String,
    /// AI-tool runs read, newest first.
    pub runs_looked_at: usize,
    /// Recent runs whose transcript could not be read at all (gone, or not readable): not counted above, said apart.
    pub unreadable: usize,
    /// What a grant would let them keep reading.
    pub outside: Vec<OutsideRead>,
    /// More than [`MAX_OFFERED`]: how many were left for the next look.
    pub more: usize,
    /// Paths they read that stay refused whatever is granted (secrets, Hangar's state).
    pub stays_denied: Vec<String>,
    /// Paths in the owner's own folders (Documents, Desktop, Downloads, ...) that only one run named. A name in a run's
    /// commands can come from text the run read, so such a path is shown apart and is never offered as a grant until
    /// a second run names it ([`USER_DATA_RUNS`]).
    pub named_once: Vec<OutsideRead>,
}

/// One AI tool's standing for `granted`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolReads {
    pub id: String,
    pub name: String,
    /// Used by these automations.
    pub used_by: Vec<String>,
    /// This installed version passed the `reads-granted` line of Verify safety.
    pub verified: bool,
    /// Why not, in a sentence.
    pub why: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReadsReport {
    /// The home's setting now.
    pub reads: Reads,
    pub automations: Vec<AutomationReads>,
    pub tools: Vec<ToolReads>,
    /// What this report cannot see.
    pub caveat: &'static str,
}

pub const CAVEAT: &str = "Hangar sees the files and folders a run's calls named. It cannot see what a program reads by itself (git reading ~/.gitconfig, a script reading its config), a path built while it runs (a variable, a glob, a folder it changed into), what a script, `eval` or `python -c` opens, or anything a run never tried. A clean list does not prove a switch is safe.";

/// A path as a grant names it: `~/…` under the home folder, else as it is.
pub fn grant_name(p: &Path, home: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(rest) if !rest.as_os_str().is_empty() && !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

/// The key a grant is written under: plain when it is plain, quoted otherwise.
pub fn grant_key(path: &str) -> String {
    if path.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '~')) {
        path.to_string()
    } else {
        // The characters YAML cannot hold raw or ends a line at are written as \uXXXX (U10, EF10).
        hangar_core::yaml::quote(path)
    }
}

/// Whether `p` is something a granted run reads without any grant, or a place every run already refuses.
#[derive(Debug)]
struct Covered {
    allowed: Vec<PathBuf>,
    denied: Vec<hangar_confine::confinement::DenyRead>,
    /// Folders every run works in: workspaces and records, which a run reads in its own right.
    own: Vec<PathBuf>,
}

impl Covered {
    fn allows(&self, p: &Path) -> bool {
        self.allowed.iter().chain(&self.own).any(|a| hangar_core::paths::within_real(p, a))
    }

    fn refuses(&self, p: &Path) -> bool {
        use hangar_confine::confinement::DenyRead;
        self.denied.iter().any(|d| match d {
            DenyRead::Path(x) => hangar_core::paths::within_real(p, x),
            DenyRead::Pattern(x) => hangar_core::paths::within_real(p, &fixed_part(x)),
        })
    }
}

/// The fixed part of a glob: every component before the first one with a wildcard.
fn fixed_part(pattern: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for c in Path::new(pattern).components() {
        if c.as_os_str().to_string_lossy().contains(['*', '?', '[']) {
            break;
        }
        out.push(c);
    }
    out
}
/// What may be offered as a grant (review U2) and what is already covered: a path a granted run reads anyway, one
/// every run refuses, and never `/`, a top-level folder, the home, a folder that holds the home, Hangar's own home
/// or a denial, or one the system list already covers (or holds).
#[derive(Debug)]
pub struct Offer {
    home: PathBuf,
    root: PathBuf,
    cover: Covered,
    system: Vec<PathBuf>,
    /// The temp roots: `/tmp`, `/var/folders`, this process's `temp_dir`.
    temp: Vec<PathBuf>,
}

impl Offer {
    /// The rules for one automation of `reg`.
    pub fn of(reg: &Registry, r: &Resolved<'_>, home: &Path, path_var: &std::ffi::OsStr) -> Self {
        let grants = hangar_confine::confinement::grants(r, &reg.settings.baseline_tools);
        let mut allowed: Vec<PathBuf> = grants.dirs.iter().map(|(p, _)| real(p)).collect();
        allowed.extend(extras(r, path_var, home));
        let system = system_reads();
        allowed.extend(system.iter().cloned());
        let root = real(reg.layout.root());
        let cover = Covered {
            allowed,
            denied: hangar_confine::confinement::denials(&root, &reg.settings, &r.automation.spec.capabilities.secrets, None),
            own: vec![root.join("runs"), root.join("live")],
        };
        let temp = ["/tmp", "/private/tmp", "/var/tmp", "/private/var/tmp", "/var/folders", "/private/var/folders"]
            .iter()
            .map(PathBuf::from)
            .chain([real(&std::env::temp_dir())])
            .collect();
        Self { home: real(home), root, cover, system, temp }
    }

    /// Whether `p` (real) is inside one of the owner's own folders under the home folder.
    fn in_user_data(&self, p: &Path) -> bool {
        USER_DATA.iter().any(|d| p.starts_with(self.home.join(d)))
    }

    /// Whether `p` (real) is something to offer as a grant: never `/`, a top-level folder, the home or what holds it,
    /// Hangar's home or **anything inside it** (its definitions, `connectors.yaml`, other automations' folders and
    /// knowledge: what this automation is given is already covered, and the rest is not a read to grant from a
    /// report; review EF6), a whole volume (`/Volumes/<drive>`), a keychain or credential folder, a temp root, a
    /// system path or what holds one, or what holds a denial.
    pub fn offerable(&self, p: &Path) -> bool {
        use hangar_confine::confinement::DenyRead;
        let named = p.components().filter(|c| matches!(c, std::path::Component::Normal(_))).count();
        let volume = p.strip_prefix("/Volumes").is_ok_and(|rest| rest.components().count() <= 1);
        named >= 2
            && !volume
            && !self.home.starts_with(p)
            && !p.starts_with(&self.root)
            && !self.root.starts_with(p)
            && !SENSITIVE.iter().any(|s| p.starts_with(s) || Path::new(s).starts_with(p))
            && !self.temp.iter().any(|t| p.starts_with(t) || t.starts_with(p))
            && !self.system.iter().any(|s| s.starts_with(p))
            && !self.cover.denied.iter().any(|d| match d {
                DenyRead::Path(x) => x.starts_with(p),
                DenyRead::Pattern(x) => fixed_part(x).starts_with(p),
            })
    }
}

/// Folders of credentials and system records no report should offer, however a run came to name them.
const SENSITIVE: &[&str] = &[
    "/Library/Keychains",
    "/Library/Preferences",
    "/private/var/db",
    "/private/etc/ssh",
    "/etc/ssh",
    "/private/etc/sudoers.d",
    "/etc/sudoers.d",
];

/// What the recent runs of one automation read outside what it may read. Pure over its inputs: each run is the set
/// of paths its calls named as written ([`crate::reads_scan::candidate_paths`]), made real and checked to exist here.
pub fn outside_of(
    reg: &Registry,
    r: &Resolved<'_>,
    runs: &[std::sync::Arc<BTreeSet<PathBuf>>],
    home: &Path,
    path_var: &std::ffi::OsStr,
    exists: &dyn Fn(&Path) -> bool,
) -> AutomationReads {
    let offer = Offer::of(reg, r, home, path_var);
    let cover = &offer.cover;
    let mut counts: BTreeMap<PathBuf, usize> = BTreeMap::new();
    let mut denied: BTreeSet<PathBuf> = BTreeSet::new();
    for run in runs {
        let named: BTreeSet<PathBuf> = run.iter().map(|p| real(p)).filter(|p| exists(p)).collect();
        for p in named {
            if cover.allows(&p) {
                continue;
            }
            if cover.refuses(&p) {
                denied.insert(p);
            } else if !p.starts_with("/dev") && !p.starts_with("/proc") && offer.offerable(&p) {
                *counts.entry(p).or_default() += 1;
            }
        }
    }
    // A path inside another named one is that one's: the shorter is the grant.
    let names: Vec<PathBuf> = counts.keys().cloned().collect();
    let mut outside: Vec<OutsideRead> = Vec::new();
    let mut named_once: Vec<OutsideRead> = Vec::new();
    for (p, runs) in &counts {
        if names.iter().any(|o| o != p && p.starts_with(o)) {
            continue;
        }
        let inside: usize = counts.iter().filter(|(q, _)| q.starts_with(p)).map(|(_, n)| *n).max().unwrap_or(*runs);
        let read = OutsideRead { path: grant_name(p, home), folder: p.is_dir(), runs: inside };
        if inside < USER_DATA_RUNS && offer.in_user_data(p) { named_once.push(read) } else { outside.push(read) }
    }
    named_once.sort_by(|a, b| a.path.cmp(&b.path));
    outside.sort_by(|a, b| b.runs.cmp(&a.runs).then_with(|| a.path.cmp(&b.path)));
    let more = outside.len().saturating_sub(MAX_OFFERED);
    outside.truncate(MAX_OFFERED);
    AutomationReads {
        id: r.automation.id.clone(),
        name: r.automation.spec.name.clone(),
        runs_looked_at: runs.len(),
        unreadable: 0,
        outside,
        more,
        stays_denied: denied.iter().map(|p| grant_name(p, home)).collect(),
        named_once,
    }
}

type Scanned = std::sync::Arc<BTreeSet<PathBuf>>;

/// What was found in one transcript, by file and by when it last changed (review U3): a Health load, and each call of
/// the switch, finds the same 20 transcripts unchanged, so they are scanned once.
fn scanned(path: &Path) -> Option<Scanned> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::SystemTime;
    type Entry = (SystemTime, u64, Scanned);
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Entry>>> = OnceLock::new();
    let meta = std::fs::metadata(path).ok()?;
    let key = (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len());
    let cache = CACHE.get_or_init(Default::default);
    if let Ok(c) = cache.lock()
        && let Some((m, l, found)) = c.get(path)
        && (*m, *l) == key
    {
        return Some(found.clone());
    }
    // The cap can cut a transcript in the middle of a character: decoded lossily, so such a run still counts (EF8).
    let mut bytes = Vec::new();
    use std::io::Read as _;
    std::fs::File::open(path).and_then(|f| f.take(MAX_TRANSCRIPT).read_to_end(&mut bytes)).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let found: Scanned = std::sync::Arc::new(crate::reads_scan::candidate_paths(&text, &home));
    if let Ok(mut c) = cache.lock() {
        // Bounded by entries and by the paths they hold, so a few huge transcripts cannot fill it either.
        if c.len() > 4000 || c.values().map(|e| e.2.len()).sum::<usize>() > MAX_CACHED_PATHS {
            c.clear();
        }
        c.insert(path.to_path_buf(), (key.0, key.1, found.clone()));
    }
    Some(found)
}

/// One automation's report, read from the store and the run records. The scan reads files, so it runs off the
/// async threads (review U3); a store that cannot be read is an error, never "nothing read".
pub async fn automation_reads(
    reg: &std::sync::Arc<Registry>,
    store: &Store,
    id: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Option<AutomationReads>> {
    let Some(r) = reg.resolve(id) else { return Ok(None) };
    if r.executor.agent().is_none() {
        return Ok(None);
    }
    let runs =
        store.list_runs(RunFilter { automation_id: Some(id.to_string()), limit: Some(RUNS_LOOKED_AT), ..Default::default() }).await?;
    let since = now - Duration::days(WINDOW_DAYS);
    let files: Vec<PathBuf> = runs
        .into_iter()
        .filter(|r| r.agent.is_some() && r.created_at >= since)
        .map(|run| reg.layout.run_dir(&run.id).join(crate::workspace::TRANSCRIPT_FILE))
        .collect();
    let (reg, id) = (reg.clone(), id.to_string());
    tokio::task::spawn_blocking(move || {
        let r = reg.resolve(&id)?;
        let runs: Vec<Scanned> = files.iter().filter_map(|f| scanned(f)).collect();
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut report = outside_of(&reg, &r, &runs, &home, &path, &Path::exists);
        report.unreadable = files.len() - runs.len();
        Some(report)
    })
    .await
    .map_err(|e| EngineError::Io(format!("the read report could not be made: {e}")))
}

impl Engine {
    /// For every AI-tool automation: what its recent runs read outside what `granted` allows, and for every tool
    /// whether this home could run it on `granted` now.
    pub async fn reads_report(&self) -> Result<ReadsReport> {
        let reg = self.registry();
        let now = self.now();
        let mut automations = Vec::new();
        for id in reg.automations.keys() {
            if let Some(a) = automation_reads(&reg, &self.inner.store, id, now).await? {
                automations.push(a);
            }
        }
        let mut tools = Vec::new();
        for agent in hangar_core::enums::Agent::ALL {
            let used_by: Vec<String> = reg
                .automations
                .values()
                .filter_map(|a| reg.resolve(&a.id))
                .filter(|r| r.executor.agent() == Some(*agent))
                .map(|r| r.automation.id.clone())
                .collect();
            if used_by.is_empty() && *agent != reg.settings.default_agent {
                continue;
            }
            let verification = self.agent_verification(*agent).await;
            let version = self.detect_agent(*agent, false).await.version;
            let current = verification.as_ref().filter(|v| Some(&v.version) == version.as_ref());
            let verified = current.is_some_and(|v| v.trusted() && crate::agents::reads_line_passed(v));
            let why = (!verified).then(|| match current {
                Some(v) => crate::agents::reads_line_detail(v),
                None => "this version has not passed Verify safety on this machine yet".to_string(),
            });
            tools.push(ToolReads { id: agent.as_str().into(), name: agent.name().into(), used_by, verified, why });
        }
        Ok(ReadsReport { reads: reg.settings.reads, automations, tools, caveat: CAVEAT })
    }

    /// The exact change "Add these read grants" makes for `paths` (each as the report offered it): one
    /// `capabilities.paths` line per path, `read`. `dry_run` only returns it. Every path must be one the report
    /// offers for this automation now, so nothing else can be granted through this call.
    pub async fn add_read_grants(
        &self,
        id: &str,
        paths: &[String],
        dry_run: bool,
        seen: Option<&str>,
    ) -> Result<(String, String, Option<String>)> {
        let reg = self.registry();
        let a = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let offered = automation_reads(&reg, &self.inner.store, id, self.now()).await?.map(|r| r.outside).unwrap_or_default();
        if paths.is_empty() {
            return Err(EngineError::Invalid("no paths given".into()));
        }
        // Only what the report offers now can be granted: `offered` is made by `Offer::offerable`, so a path it
        // refuses (`/`, a top-level folder, the home, Hangar's home, a denial, a system path, ...) is never in it,
        // and an exact match is the whole check (a second pass of the same rule over the same list could reject
        // nothing more; review EF7).
        for p in paths {
            if !offered.iter().any(|o| &o.path == p) {
                return Err(EngineError::Invalid(format!(
                    "`{p}` is not something this automation's recent runs read outside their grants"
                )));
            }
        }
        let file = a.dir.join(hangar_core::layout::AUTOMATION_FILE);
        let rel = self.layout().relative(&file);
        let original = crate::definitions::read_lf(&file, &rel)?;
        let edited = with_grants(&original, paths, &rel)?;
        let diff = line_diff(&original, &edited);
        if dry_run {
            return Ok((diff, rel, None));
        }
        let wanted = paths.to_vec();
        let shown = seen.map(str::to_string);
        let file_rel = rel.clone();
        // What the audit row holds (and Undo puts back) is what the edit wrote, taken inside it (U5), not a
        // second computation from an earlier read of the file.
        let mut written: Option<(String, String)> = None;
        self.edit_definition(
            &file,
            |t| {
                let edited = with_grants(t, &wanted, &file_rel)?;
                if shown.as_deref().is_some_and(|s| s != hangar_core::seen::change(&file_rel, &line_diff(t, &edited))) {
                    return Err(EngineError::Conflict(hangar_core::seen::CHANGED.into()));
                }
                written = Some((t.to_string(), edited.clone()));
                Ok(edited)
            },
            "these read grants",
        )
        .await?;
        let (original, edited) = written.unwrap_or((original, edited));
        let entry = AuditEntry::new(
            "me",
            "reads.granted",
            format!("automation:{id}"),
            json!({ "automation": id, "file": rel, "paths": paths, "before": original, "after": edited }),
        );
        let audit_id = entry.id.clone();
        let audit_id = match self.inner.store.audit(entry).await {
            Ok(()) => Some(audit_id),
            Err(e) => {
                tracing::warn!("could not write the audit log: {e}");
                None
            }
        };
        self.inner.bus.publish("automation", Some(id));
        Ok((diff, rel, audit_id))
    }

    /// Put back what [`Self::add_read_grants`] added: remove exactly those lines, and only while each is still the
    /// `read` line that change wrote (anything else is the owner's later edit, and a conflict). Once.
    pub async fn undo_read_grants(&self, id: &str, audit_id: &str) -> Result<String> {
        let subject = format!("automation:{id}");
        let rows = self
            .inner
            .store
            .list_audit(hangar_store::AuditFilter {
                subject: Some(subject.clone()),
                action_prefix: Some("reads.".into()),
                ..Default::default()
            })
            .await?;
        let e = rows
            .iter()
            .find(|e| e.id == audit_id && e.action == "reads.granted")
            .ok_or_else(|| EngineError::NotFound(format!("change {audit_id}")))?;
        if rows.iter().any(|r| r.action == "reads.undone" && r.detail.get("undid").and_then(Value::as_str) == Some(audit_id)) {
            return Err(EngineError::Conflict("this change was already undone".into()));
        }
        let paths: Vec<String> =
            e.detail.get("paths").and_then(Value::as_array).into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect();
        let a = self
            .registry()
            .automations
            .get(id)
            .map(|a| a.dir.join(hangar_core::layout::AUTOMATION_FILE))
            .ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        let rel = self.layout().relative(&a);
        let text = |k: &str| e.detail.get(k).and_then(Value::as_str).map(str::to_string);
        let (before, after) = text("before")
            .zip(text("after"))
            .ok_or_else(|| EngineError::Invalid("that change did not record the file, so Hangar will not guess what to put back".into()))?;
        let stale =
            || EngineError::Conflict(format!("{rel} is no longer as that change left it (it was edited since), so nothing was undone"));
        // The file as the change left it goes back to what it was, and only while it is still exactly that.
        self.edit_definition(&a, |t| if t == after { Ok(before.clone()) } else { Err(stale()) }, "undoing these read grants").await?;
        let entry =
            AuditEntry::new("me", "reads.undone", subject, json!({ "automation": id, "file": rel, "undid": audit_id, "paths": paths }));
        if let Err(e) = self.inner.store.audit(entry).await {
            tracing::warn!("could not write the audit log: {e}");
        }
        self.inner.bus.publish("automation", Some(id));
        Ok(rel)
    }
}

/// `text` with each path a `read` grant under `capabilities.paths`, refusing one that is already there.
pub fn with_grants(text: &str, paths: &[String], rel: &str) -> Result<String> {
    let mut out = text.to_string();
    if hangar_core::tag_edit::top_entry(&out, "capabilities").is_none() {
        // No `capabilities:` yet: the whole entry, with the lines shown.
        let mut entry = String::from("capabilities:\n  paths:");
        for p in paths {
            entry.push_str(&format!("\n    {}: read", grant_key(p)));
        }
        return Ok(set_top_entry(&out, "capabilities", Some(&entry), &["steps", "trigger", "executor", "name"]));
    }
    for p in paths {
        let key = grant_key(p);
        if nested_value(&out, "capabilities", "paths", &key).is_some() {
            return Err(EngineError::Conflict(format!("{rel}: `{p}` is already granted")));
        }
        out = set_nested_key(&out, "capabilities", "paths", &key, "read").map_err(|e| {
            let lines = paths.iter().map(|p| format!("{}: read", grant_key(p))).collect::<Vec<_>>().join(", ");
            EngineError::Invalid(format!("{rel}: {e}; add `paths: {{ {lines} }}` under `capabilities:` by hand"))
        })?;
    }
    Ok(out)
}

// ---- the switch -------------------------------------------------------------------------------

/// What moving the home to `to` would do.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SwitchPreview {
    pub from: Reads,
    pub to: Reads,
    /// The change to `hangar.yaml`.
    pub diff: String,
    pub file: String,
    /// Automations whose recent runs read something no grant covers: they would lose that access.
    pub would_lose: Vec<AutomationReads>,
    /// Tools a run could not start on until they pass Verify safety's `reads-granted` line.
    pub blocked_tools: Vec<ToolReads>,
    /// AI-tool automations with no run to look at: nothing is known about what they read (U6), which is not the same
    /// as "nothing outside its grants".
    pub no_runs: Vec<String>,
    /// Automations with paths only one run named ([`AutomationReads::named_once`]): shown apart, not counted in
    /// `would_lose`, because a name from one run may have been steered by text it read (#88). Only for `granted`.
    pub named_once: Vec<AutomationReads>,
    /// What the shown change hashes to, as for every confirmed change (#62).
    pub seen: String,
}

/// The automations that have a path only one run named, as the switch lists them apart from what they would lose.
pub fn with_named_once(automations: &[AutomationReads]) -> Vec<AutomationReads> {
    automations.iter().filter(|a| !a.named_once.is_empty()).cloned().collect()
}

fn set_reads_text(text: &str, to: Reads) -> String {
    let entry = (to == Reads::Granted).then(|| format!("reads: {to}"));
    set_top_entry(text, "reads", entry.as_deref(), &[])
}

impl Engine {
    /// Preview moving the home to `to`: the change, who loses what, which tools cannot yet run on it.
    pub async fn reads_switch_preview(&self, to: Reads) -> Result<SwitchPreview> {
        let report = self.reads_report().await?;
        let rel = self.layout().relative(&self.layout().settings());
        let original = std::fs::read_to_string(self.layout().settings()).unwrap_or_default();
        let diff = line_diff(&original, &set_reads_text(&original, to));
        let unseen: Vec<String> = report.automations.iter().filter(|a| a.runs_looked_at == 0).map(|a| a.id.clone()).collect();
        let named_once = if to == Reads::Granted { with_named_once(&report.automations) } else { vec![] };
        let would_lose =
            if to == Reads::Granted { report.automations.into_iter().filter(|a| !a.outside.is_empty()).collect() } else { vec![] };
        let blocked_tools =
            if to == Reads::Granted { report.tools.into_iter().filter(|t| !t.verified && !t.used_by.is_empty()).collect() } else { vec![] };
        let no_runs = if to == Reads::Granted { unseen } else { vec![] };
        let seen = hangar_core::seen::change(&rel, &diff);
        Ok(SwitchPreview { from: report.reads, to, diff, file: rel, would_lose, blocked_tools, no_runs, named_once, seen })
    }

    /// Move the home to `to`, on what the owner saw (`seen`, as every confirmed change).
    pub async fn set_reads(&self, to: Reads, seen: Option<&str>) -> Result<SwitchPreview> {
        let preview = self.reads_switch_preview(to).await?;
        if seen != Some(preview.seen.as_str()) {
            return Err(EngineError::Conflict(hangar_core::seen::CHANGED.into()));
        }
        let from = self.registry().settings.reads;
        self.edit_definition(&self.layout().settings(), |t| Ok(set_reads_text(t, to)), "this setting").await?;
        self.audit(
            "me",
            "settings.reads",
            "settings".into(),
            json!({ "from": from, "to": to, "file": preview.file, "would_lose": preview.would_lose.iter().map(|a| a.id.clone()).collect::<Vec<_>>() }),
        )
        .await;
        self.inner.bus.publish("registry", None);
        Ok(preview)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_is_named_under_the_home_and_quoted_only_when_it_has_to_be() {
        assert_eq!(grant_name(Path::new("/h/x"), Path::new("/h")), "~/x");
        assert_eq!(grant_key("~/a-b_c.d/e"), "~/a-b_c.d/e");
        assert_eq!(grant_key("/a b"), "\"/a b\"");
        assert_eq!(fixed_part("/h/runs/*/workspace/**"), PathBuf::from("/h/runs"));
        assert_eq!(fixed_part("/plain/file"), PathBuf::from("/plain/file"));
    }

    /// U10: no blank line under a bare `capabilities:`, and a path with a line-break character is one quoted key.
    #[test]
    fn a_bare_capabilities_entry_gets_its_grant_without_a_blank_line_and_odd_paths_stay_one_key() {
        let out = with_grants("name: A\ncapabilities:\n", &["/a".into()], "a.yaml").expect("added");
        assert_eq!(out, "name: A\ncapabilities:\n  paths:\n    /a: read\n");
        for odd in
            ["\u{2028}", "\u{2029}", "\u{85}", "\n", "\r", "\u{b}", "\u{c}", "\t", "\u{7f}", "\u{80}", "\u{9f}", "\u{fffe}", "\u{ffff}"]
        {
            let path = format!("/a{odd}b");
            let out = with_grants("name: A\n", std::slice::from_ref(&path), "a.yaml").expect("added");
            let spec: hangar_core::spec::automation::AutomationSpec =
                hangar_core::yaml::from_str(&out).unwrap_or_else(|e| panic!("{odd:?} does not load: {e}\n{out}"));
            assert_eq!(spec.capabilities.paths.len(), 1, "{odd:?}: one key");
            assert!(spec.capabilities.paths.contains_key(&path), "{odd:?}: the key is the path, exactly");
        }
    }

    /// U3: a transcript is scanned once while it is unchanged, and again when it changes.
    #[test]
    fn a_transcript_is_scanned_again_only_when_it_changed() {
        let t = tempfile::tempdir().expect("tempdir");
        let f = t.path().join("transcript.jsonl");
        let line = |p: &str| {
            json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "1", "name": "Read", "input": { "path": p } }] } }).to_string()
        };
        std::fs::write(&f, line("/a/one")).expect("w");
        let first = scanned(&f).expect("scanned");
        assert!(first.contains(Path::new("/a/one")));
        assert!(std::sync::Arc::ptr_eq(&first, &scanned(&f).expect("again")), "unchanged: the same result, not a second scan");
        std::fs::write(&f, format!("{}\n{}", line("/a/one"), line("/b/two"))).expect("w");
        let next = scanned(&f).expect("scanned");
        assert!(next.contains(Path::new("/b/two")), "a changed file is read again");
        assert!(scanned(&t.path().join("missing.jsonl")).is_none());
    }

    /// #88 R02-F001: under `reads: granted` a linked pack's folder is readable only when its sources are granted as
    /// folders (`access: paths`, `both`): a `lookup` pack is reached through the knowledge tool, so its folder is no
    /// more in the plan than it is in the confinement grants or the print.
    #[test]
    fn a_lookup_packs_folder_is_not_readable_under_granted_and_a_paths_pack_is() {
        let t = tempfile::tempdir().expect("tempdir");
        let w = |rel: &str, text: &str| {
            let p = t.path().join(rel);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(p, text).expect("w");
        };
        w("knowledge/kb/knowledge.yaml", "name: KB\naccess: lookup\nsources:\n  - { type: dir, path: docs }\n");
        w("knowledge/both/knowledge.yaml", "name: Both\naccess: both\nsources:\n  - { type: dir, path: docs }\n");
        w("knowledge/plain/knowledge.yaml", "name: Plain\nsources:\n  - { type: dir, path: docs }\n");
        w("knowledge/kb/docs/x.md", "x");
        w("automations/a/automation.yaml", "name: A\nknowledge: [kb, both, plain]\n");
        let reg = Registry::load(t.path());
        let r = reg.resolve("a").expect("resolves");
        let got = extras(&r, std::ffi::OsStr::new(""), Path::new("/nowhere"));
        let pack = |id: &str| real(&t.path().join("knowledge").join(id));
        assert!(!got.contains(&pack("kb")), "a lookup pack's folder is not in the plan: {got:?}");
        assert!(got.contains(&pack("both")) && got.contains(&pack("plain")), "{got:?}");
        assert!(got.contains(&real(&t.path().join("automations/a"))));
        let plan = plan_for(&Settings { reads: Reads::Granted, ..Settings::default() }, &r).expect("a plan");
        assert!(!plan.extra.contains(&pack("kb")), "the same through the run's plan");
    }

    /// U2: what is too wide or too sensitive to offer.
    #[test]
    fn nothing_too_wide_is_offered_as_a_grant() {
        let offer = Offer {
            home: PathBuf::from("/Users/me"),
            root: PathBuf::from("/Users/me/Hangar"),
            cover: Covered {
                allowed: vec![],
                denied: vec![
                    hangar_confine::confinement::DenyRead::Path(PathBuf::from("/Users/me/.ssh")),
                    hangar_confine::confinement::DenyRead::Pattern("/Users/me/Hangar/runs/*/workspace/**".into()),
                ],
                own: vec![],
            },
            system: vec![PathBuf::from("/usr/bin"), PathBuf::from("/opt/homebrew/bin")],
            temp: vec![PathBuf::from("/private/tmp"), PathBuf::from("/private/var/folders")],
        };
        for no in [
            "/",
            "/Users",
            "/opt",
            "/Users/me",
            "/Users/me/Hangar",
            "/usr",
            "/opt/homebrew",
            "/usr/bin",
            "/Users/me/Hangar/runs",
            "/Users/me/Hangar/automations",
            "/Users/me/Hangar/connectors.yaml",
            "/Users/me/Hangar/knowledge/pack",
            "/Volumes",
            "/Volumes/Drive",
            "/Library/Keychains",
            "/Library/Keychains/System.keychain",
            "/private/tmp",
            "/private/tmp/x",
            "/private/var/folders/ab/T/x",
            "/private/var/db/dslocal",
        ] {
            assert!(!offer.offerable(Path::new(no)), "{no}");
        }
        for yes in ["/Users/me/work", "/Users/other", "/srv/data", "/Volumes/Drive/projects"] {
            assert!(offer.offerable(Path::new(yes)), "{yes}");
        }
    }

    /// EF8: a transcript cut in the middle of a character by the size cap is still a run that was looked at.
    #[test]
    fn a_transcript_cut_mid_character_is_still_scanned() {
        let t = tempfile::tempdir().expect("tempdir");
        let f = t.path().join("transcript.jsonl");
        let line = json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": "1", "name": "Read", "input": { "path": "/a/one" } }] } }).to_string();
        let mut bytes = format!("{line}\n").into_bytes();
        bytes.extend_from_slice(&"é".as_bytes()[..1]);
        std::fs::write(&f, bytes).expect("w");
        assert!(scanned(&f).expect("read despite the broken character").contains(Path::new("/a/one")));
    }
}
