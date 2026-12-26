//! Where things live inside a Hangar home directory.
//!
//! ```text
//! <home>/
//!   hangar.yaml                 settings
//!   connectors.yaml             services automations may use, by access level
//!   actions.yaml                outward actions an approved draft can run
//!   automations/<id>/
//!     automation.yaml           the automation
//!     runbook.md                optional, referenced by `runbook:`
//!     skills/<id>/SKILL.md      local skills (owned by this automation)
//!     guidelines/<id>.md        local guidelines
//!   skills/<id>/SKILL.md        global skills
//!   guidelines/<id>.md          global guidelines
//!   knowledge/<id>/knowledge.yaml
//!   state/hangar.db             runtime records (never hand-edited)
//!   runs/<run-id>/              each run's workspace, prompt and transcript
//!   live/                       in-flight run working folders
//!   exports/                    friction exports
//!   .gitignore                  keeps the four runtime folders out of git
//! ```
//!
//! Everything except `state/`, `runs/`, `live/` and `exports/` is definitions: user-written, safe to
//! version in a local git repository (the home's `.gitignore` leaves the runtime folders out).

use std::path::{Path, PathBuf};

/// Environment variable that overrides the home directory.
pub const HOME_ENV: &str = "HANGAR_HOME";

pub const SETTINGS_FILE: &str = "hangar.yaml";
pub const CONNECTORS_FILE: &str = "connectors.yaml";
pub const ACTIONS_FILE: &str = "actions.yaml";
pub const AUTOMATIONS_DIR: &str = "automations";
pub const AUTOMATION_FILE: &str = "automation.yaml";
pub const SKILLS_DIR: &str = "skills";
pub const SKILL_FILE: &str = "SKILL.md";
pub const GUIDELINES_DIR: &str = "guidelines";
pub const KNOWLEDGE_DIR: &str = "knowledge";
pub const KNOWLEDGE_FILE: &str = "knowledge.yaml";
pub const STATE_DIR: &str = "state";
pub const DB_FILE: &str = "hangar.db";
pub const RUNS_DIR: &str = "runs";
/// The start of the name of a folder in `live/` that holds one concurrent
/// run's working folder.
pub const LIVE_SLOT_PREFIX: &str = "slot-";

/// Directories holding runtime data rather than definitions.
pub const RUNTIME_DIRS: &[&str] = &[STATE_DIR, RUNS_DIR, "live", "exports"];

/// The home's `.gitignore`: the runtime folders hold the database, alert tokens, session hashes,
/// transcripts and fetched text, which must never reach a repository.
pub const GITIGNORE_TEXT: &str =
    "# Written by Hangar: runtime data (database, alert tokens, run records). Never commit these.\nstate/\nruns/\nlive/\nexports/\n";

/// Write the home's `.gitignore` if there is none (an owner's own is never touched). Returns
/// whether it wrote one.
pub fn write_gitignore(root: &Path) -> std::io::Result<bool> {
    use std::io::Write as _;
    match std::fs::OpenOptions::new().write(true).create_new(true).open(root.join(".gitignore")) {
        Ok(mut f) => f.write_all(GITIGNORE_TEXT.as_bytes()).map(|()| true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// The default home: `$HANGAR_HOME`, else `~/Hangar`.
pub fn default_home() -> PathBuf {
    std::env::var_os(HOME_ENV).map(PathBuf::from).unwrap_or_else(|| crate::paths::expand_home("~/Hangar"))
}

/// The path made absolute against the current directory (it need not exist), so a path handed to a
/// child that runs elsewhere still means the same place.
pub fn absolute(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

/// Paths inside one home directory.
#[derive(Debug, Clone)]
pub struct Layout {
    root: PathBuf,
}

impl Layout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: absolute(root.into()) }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn settings(&self) -> PathBuf {
        self.root.join(SETTINGS_FILE)
    }
    pub fn connectors(&self) -> PathBuf {
        self.root.join(CONNECTORS_FILE)
    }
    pub fn actions(&self) -> PathBuf {
        self.root.join(ACTIONS_FILE)
    }
    pub fn automations(&self) -> PathBuf {
        self.root.join(AUTOMATIONS_DIR)
    }
    pub fn automation_dir(&self, id: &str) -> PathBuf {
        self.automations().join(id)
    }
    pub fn skills(&self) -> PathBuf {
        self.root.join(SKILLS_DIR)
    }
    pub fn guidelines(&self) -> PathBuf {
        self.root.join(GUIDELINES_DIR)
    }
    pub fn knowledge(&self) -> PathBuf {
        self.root.join(KNOWLEDGE_DIR)
    }
    pub fn db(&self) -> PathBuf {
        self.root.join(STATE_DIR).join(DB_FILE)
    }
    pub fn runs(&self) -> PathBuf {
        self.root.join(RUNS_DIR)
    }
    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.runs().join(run_id)
    }
    /// Records of the programs this home's Hangar started and has not yet
    /// stopped (#21), so a restart can stop what a crash left running.
    pub fn children(&self) -> PathBuf {
        self.root.join(STATE_DIR).join("children")
    }
    /// Where runs work while they are running (`live/slot-<n>/<run id>`); a
    /// run's folder moves to `runs/<run id>/workspace` when it ends, where no
    /// other run can read it.
    ///
    /// A run is denied every slot but its own, and every slot exists before
    /// any run starts, so a run started later is denied too: a list of the
    /// folders that exist at one run's start would miss it (#40 CONF-F04).
    pub fn live(&self) -> PathBuf {
        self.root.join("live")
    }
    /// The lock file of slot `n` (`state/slot-<n>.lock`): held, by `flock`, by the one process
    /// whose run works in the slot, so two Hangar processes on a home never share one (#40 Y4-F01).
    pub fn slot_lock(&self, n: usize) -> PathBuf {
        self.root.join(STATE_DIR).join(format!("{LIVE_SLOT_PREFIX}{n}.lock"))
    }
    /// The lock file of the look at git folders before a run (`state/git-gate.lock`): held, by `flock`, by the one process
    /// that is taking a copy of a repository's control files and writing its record, so two Hangar processes on a home
    /// never copy each other's armed state (#88 review, wiring9-1).
    pub fn git_gate_lock(&self) -> PathBuf {
        self.root.join(STATE_DIR).join("git-gate.lock")
    }
    /// The lock file of one tool's Verify safety (`state/verify-<tool>.lock`): held, by `flock`, by the one process whose
    /// check works in `state/verify/<tool>/`, so two Hangar processes on a home never clear each other's evidence (#88 T10-F010).
    pub fn verify_lock(&self, agent: crate::enums::Agent) -> PathBuf {
        self.root.join(STATE_DIR).join(format!("verify-{}.lock", agent.as_str()))
    }
    /// The folder of slot `n`, one per concurrent run.
    pub fn live_slot(&self, n: usize) -> PathBuf {
        self.live().join(format!("{LIVE_SLOT_PREFIX}{n}"))
    }
    /// The folder run `run_id` works in when it holds slot `n`.
    pub fn live_dir_in(&self, n: usize, run_id: &str) -> PathBuf {
        self.live_slot(n).join(run_id)
    }
    /// Where a run's working folder is now: in whichever slot holds it, else
    /// where a Hangar before slots kept it (`live/<run id>`).
    pub fn live_dir(&self, run_id: &str) -> PathBuf {
        self.live_runs().into_iter().find(|(id, _)| id == run_id).map(|(_, p)| p).unwrap_or_else(|| self.live().join(run_id))
    }
    /// Every working folder in `live/`, as `(run id, folder)`: in a slot, or
    /// one a Hangar before slots left (`live/<run id>`).
    pub fn live_runs(&self) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(self.live()) else { return out };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with(LIVE_SLOT_PREFIX) {
                if let Ok(inner) = std::fs::read_dir(e.path()) {
                    out.extend(inner.flatten().map(|r| (r.file_name().to_string_lossy().to_string(), r.path())));
                }
            } else {
                out.push((name, e.path()));
            }
        }
        out
    }
    /// A path relative to the home, for messages.
    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root).unwrap_or(path).display().to_string()
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    fn a_working_folder_is_found_in_its_slot_or_where_an_older_hangar_left_it() {
        let home = tempfile::tempdir().expect("tempdir");
        let l = Layout::new(home.path());
        assert_eq!(l.live_runs(), vec![], "no live folder yet");
        assert_eq!(l.live_dir("r0"), home.path().join("live/r0"), "unknown: the older place");
        std::fs::create_dir_all(l.live_dir_in(1, "r1")).expect("mkdir");
        std::fs::create_dir_all(l.live_slot(0)).expect("mkdir");
        std::fs::create_dir_all(l.live().join("r-old")).expect("mkdir");
        assert_eq!(l.live_dir("r1"), home.path().join("live/slot-1/r1"));
        assert_eq!(l.live_dir("r-old"), home.path().join("live/r-old"));
        let mut all: Vec<String> = l.live_runs().into_iter().map(|(id, _)| id).collect();
        all.sort();
        assert_eq!(all, ["r-old", "r1"], "an empty slot holds no run, and a slot is not a run");
    }
}

#[cfg(test)]
mod absolute_tests {
    use super::*;

    #[test]
    fn a_relative_home_becomes_absolute_in_every_derived_path() {
        let layout = Layout::new("some/home");
        assert!(layout.root().is_absolute());
        assert!(layout.automation_dir("x").is_absolute());
        assert!(layout.settings().is_absolute());
        assert!(Layout::new("/abs/home").root().ends_with("abs/home"));
    }
}
