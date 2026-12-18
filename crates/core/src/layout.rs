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
//! ```
//!
//! Everything except `state/` and `runs/` is definitions: user-written, safe to
//! version in a local git repository.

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

/// Directories holding runtime data rather than definitions.
pub const RUNTIME_DIRS: &[&str] = &[STATE_DIR, RUNS_DIR];

/// The default home: `$HANGAR_HOME`, else `~/Hangar`.
pub fn default_home() -> PathBuf {
    std::env::var_os(HOME_ENV).map(PathBuf::from).unwrap_or_else(|| crate::paths::expand_home("~/Hangar"))
}

/// Paths inside one home directory.
#[derive(Debug, Clone)]
pub struct Layout {
    root: PathBuf,
}

impl Layout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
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
    /// Where runs work while they are running (`live/<run id>`); a run's
    /// folder moves to `runs/<run id>/workspace` when it ends, where no other
    /// run can read it.
    pub fn live(&self) -> PathBuf {
        self.root.join("live")
    }
    pub fn live_dir(&self, run_id: &str) -> PathBuf {
        self.live().join(run_id)
    }
    /// A path relative to the home, for messages.
    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root).unwrap_or(path).display().to_string()
    }
}
