//! `reads: granted` in the engine (#69): which folders an AI-tool run may read beyond its workspace and
//! its path grants, what its recent runs read outside them, and the one-click offer to grant that.
//!
//! - [`plan_for`] is the run's read plan: its automation folder, the knowledge packs it links and the
//!   folders its programs are found in. `None` for a home on `open` and for a command automation.
//! - The report and the offer are in the rest of this module.

use std::path::PathBuf;

use hangar_confine::reads::{ReadPlan, tool_dirs};
use hangar_core::enums::Reads;
use hangar_core::paths::real;
use hangar_core::registry::Resolved;
use hangar_core::spec::Settings;

/// The extra folders a granted run may read, besides its workspace and its path grants.
pub fn extras(r: &Resolved<'_>, path_var: &str, home: &std::path::Path) -> Vec<PathBuf> {
    let mut out = vec![real(&r.automation.dir)];
    out.extend(r.knowledge.iter().map(|k| real(&k.dir)));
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
    let path = std::env::var("PATH").unwrap_or_default();
    Some(ReadPlan::here(extras(r, &path, &home)))
}
