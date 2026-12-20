//! Programs Hangar itself starts, outside any sandbox, with the owner's
//! rights (`claude`, `codex`, `agy`, a command action, an event source, a
//! check, `git`, `gh`, Hangar's own binary), and the write grants that could replace one (#40
//! Y5-F06). Rule 5: never run anything an agent can write. A run that may
//! write the folder a program lives in, or a folder earlier on `PATH` than
//! the one it was found in, could plant its own copy and Hangar would run it.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::registry::Registry;
use crate::spec::automation::{EventSourceSpec, ExecutorSpec, TriggerSpec};

/// Programs Hangar starts by name through `PATH` for its own work.
const HELPERS: &[&str] = if cfg!(target_os = "macos") { &["ps", "kill", "lsof", "osascript"] } else { &["ps", "kill", "lsof"] };

/// The folder a program is run from that `grant` (a folder a run may write)
/// covers, if any: the program's own path when it has a `/`, else the
/// `PATH` folders searched for it (up to the one holding it; all when it is
/// not found), so a copy planted in any of them could win.
pub fn covered_by(grant: &Path, program: &str, base: &Path, path_var: &OsStr) -> Option<PathBuf> {
    if program.contains('/') {
        let p = crate::paths::resolve(program, base);
        return crate::paths::within(&p, grant).then_some(p);
    }
    for dir in std::env::split_paths(path_var) {
        // An empty `PATH` entry means the current folder.
        let dir = if dir.as_os_str().is_empty() { base.to_path_buf() } else { dir };
        if crate::paths::within(&dir, grant) {
            return Some(dir);
        }
        if is_executable(&dir.join(program)) {
            break;
        }
    }
    None
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Every program the home has Hangar start outside a sandbox, with the
/// folder its relative path is read from: the AI tools, command actions,
/// executors, event sources, checks, and `git` / `gh` for knowledge sources.
pub fn programs(reg: &Registry) -> Vec<(String, PathBuf)> {
    use crate::enums::Agent;
    let root = reg.layout.root().to_path_buf();
    let mut out: Vec<(String, PathBuf)> = Agent::ALL.iter().map(|a| (reg.settings.binary(*a), root.clone())).collect();
    // Hangar's own binary is the approver and tool server Claude Code starts
    // outside its sandbox, and the helpers Hangar starts by name for process
    // and notification work (#40 Z3-F04).
    if let Some(me) = std::env::current_exe().ok().and_then(|p| p.to_str().map(str::to_string)) {
        out.push((me, root.clone()));
    }
    out.extend(HELPERS.iter().map(|h| ((*h).to_string(), root.clone())));
    fn add(out: &mut Vec<(String, PathBuf)>, c: &[String], base: &Path) {
        if let Some(first) = c.first() {
            out.push((first.clone(), base.to_path_buf()));
        }
    }
    for a in reg.actions.values() {
        if let crate::spec::action::ActionKind::Command { command, .. } = &a.kind {
            add(&mut out, command, &root);
        }
    }
    for c in reg.connectors.values() {
        if let Some(check) = &c.check {
            add(&mut out, &check.command, &root);
        }
    }
    for a in reg.automations.values() {
        if let Some(ExecutorSpec::Command { command }) = &a.spec.executor {
            add(&mut out, command, &a.dir);
        }
        if let TriggerSpec::Event { source: EventSourceSpec::Command { command, .. }, .. } = &a.spec.trigger {
            add(&mut out, command, &a.dir);
        }
        for check in &a.spec.health {
            add(&mut out, &check.command, &a.dir);
        }
        // Hangar-run tools (`run_by: hangar`) are started by Hangar, not the run.
        for t in &a.spec.capabilities.tools {
            if let crate::spec::automation::ToolSpec::Hangar(h) = t {
                out.push((h.name.clone(), root.clone()));
            }
        }
    }
    for k in reg.knowledge.values() {
        for s in &k.spec.sources {
            match s {
                crate::spec::knowledge::SourceSpec::Git { .. } => out.push(("git".into(), root.clone())),
                crate::spec::knowledge::SourceSpec::Github { .. } => out.push(("gh".into(), root.clone())),
                _ => {}
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn exe(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir).expect("mkdir");
        std::fs::write(dir.join(name), "#!/bin/sh\n").expect("write");
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    #[test]
    fn a_grant_that_covers_where_a_program_is_found_or_searched_is_caught() {
        let t = tempfile::tempdir().expect("tempdir");
        let (early, late, other, project) = (t.path().join("early"), t.path().join("late"), t.path().join("other"), t.path().join("proj"));
        exe(&late, "gh");
        std::fs::create_dir_all(&early).expect("mkdir");
        std::fs::create_dir_all(&other).expect("mkdir");
        exe(&project.join(".venv/bin"), "tool");
        let path = std::env::join_paths([&early, &late]).expect("PATH");
        let cov = |grant: &Path, prog: &str| covered_by(grant, prog, t.path(), &path);
        // A folder searched before the one holding `gh` could shadow it.
        assert_eq!(cov(&early, "gh"), Some(early.clone()));
        assert_eq!(cov(t.path(), "gh"), Some(early.clone()), "a parent of PATH folders covers them");
        // The folder holding it, and nothing after it.
        assert_eq!(cov(&late, "gh"), Some(late.clone()));
        assert_eq!(cov(&other, "gh"), None);
        // Not found anywhere: every PATH folder was searched.
        assert_eq!(cov(&late, "nothing"), Some(late.clone()));
        // Found in the first folder: later ones are never reached.
        exe(&early, "git");
        assert_eq!(cov(&late, "git"), None);
        assert_eq!(cov(&early, "git"), Some(early.clone()));
        // A program given by path is covered by a grant over it, at `..` spellings too.
        let tool = project.join(".venv/bin/tool");
        assert_eq!(cov(&project, tool.to_str().expect("utf8")), Some(tool.clone()));
        assert!(cov(&project, "./proj/.venv/bin/../bin/tool").is_some());
        assert_eq!(cov(&other, tool.to_str().expect("utf8")), None);
        // An empty PATH entry is the working folder.
        let cwd_path = std::env::join_paths([PathBuf::new()]).expect("PATH");
        assert_eq!(covered_by(&other, "gh", &other, &cwd_path), Some(other.clone()));
    }
}
