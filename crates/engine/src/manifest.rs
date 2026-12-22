//! What a run was given (#65): the manifest, and the print that is its hash.
//!
//! An earned autopilot (#44) is only as good as its answer to "is this the same thing that earned the
//! trust?". That answer is the **print**, and it is the hash of one list, the run's manifest:
//!
//! - **the files** copied into the run's workspace: each one's path (relative to the workspace) and the
//!   hash of its content. [`crate::workspace::stage_skills`] and [`crate::workspace::copy_dir`] are the
//!   only ways a file gets into a workspace, and each records the file as it writes it, so a file cannot be
//!   added without entering the manifest, and one that is not copied cannot be in it;
//! - **the reach**: what the run is given to read in place, not copied: its automation's folder (the
//!   program a command executor runs, the checklist a runbook names, and `HANGAR_AUTOMATION_DIR` is
//!   handed to every run), each folder the run is granted to read (a `paths:` grant, a knowledge pack
//!   with folder access) and any program file a command executor names. It is listed by
//!   [`reach_of`] from the same [`Grants`] the confinement is built from, so a new grant enters the
//!   manifest by being a grant. Each file is its path, hash and mode, with the same exclusions as the
//!   staged files (junk, Hangar's temporaries) and the automation's `evals/` and own file (the latter
//!   is in the definitions, without the blocks an autopilot writes). A folder the run may write is
//!   no input (the run itself changes it), so only its grant is in the manifest, in the definitions;
//! - **the definitions** the run executes from, read from the same registry snapshot as the run (the
//!   automation's own file without the blocks an autopilot writes itself, its runbook, its guidelines, the
//!   actions, connectors and settings, the knowledge it links, the profile values it uses, the AI tool and
//!   model), so they are exactly the ones it executed with;
//! - **the tool's installed version**, which is only known once the tool has been asked.
//!
//! The same function that prepares a run's workspace answers "what would a run be given now?" with no
//! destination (`Engine::autopilot_print`), so the print a record is judged by and the print a run kept
//! are the same computation, never two lists kept in step. Files Hangar never copies in (editor junk,
//! hidden temporary files, another automation's files) are not in it, and so change nothing.

use std::collections::BTreeMap;

use std::path::{Path, PathBuf};

use hangar_confine::confinement::Grants;
use hangar_core::enums::Agent;
use hangar_core::registry::{Registry, Resolved};
use serde::Serialize;
use serde_json::Value;
use sha2::Digest as _;

use crate::{Engine, Result};

/// The run's manifest, in the run's own records.
pub const MANIFEST_FILE: &str = "manifest.json";

/// One file given to a run: where it is in the workspace and what it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileEntry {
    pub path: String,
    pub hash: String,
    /// The permission bits: they decide what a run can execute.
    pub mode: u32,
}

/// Everything a run was given. [`Manifest::print`] is its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Manifest {
    pub hangar: String,
    /// The AI tool the automation declares, whose installed version completes the print.
    pub tool: Option<Agent>,
    pub files: Vec<FileEntry>,
    /// What it may read in place, see [`reach_of`].
    pub reach: Vec<FileEntry>,
    /// Why the reach could not be listed (too large to list), so no print can be made of it.
    pub unsettled: Option<String>,
    /// The definitions the run executes from, by name, each as a hash.
    pub definitions: BTreeMap<String, String>,
}

/// The hash of some text, in hex.
pub fn hash_hex(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The AI tool an automation declares (the one `Engine::detect_agent` is asked about for the print).
pub fn declared_agent(reg: &Registry, r: &Resolved<'_>) -> Option<Agent> {
    reg.settings.complete(&r.executor).agent()
}

impl Manifest {
    /// The print: the manifest and the tool's installed version, hashed.
    pub fn print(&self, version: &Option<String>) -> Option<String> {
        if self.unsettled.is_some() {
            return None;
        }
        let mut h = sha2::Sha256::new();
        h.update(format!("hangar {}\ntool {:?} version {version:?}\n", self.hangar, self.tool));
        for f in &self.files {
            h.update(format!("file {} {} {:o}\n", f.path, f.hash, f.mode));
        }
        for f in &self.reach {
            h.update(format!("reach {} {} {:o}\n", f.path, f.hash, f.mode));
        }
        for (k, v) in &self.definitions {
            h.update(format!("definition {k} {v}\n"));
        }
        Some(h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect())
    }
}

/// The most files a reach may list before it is called too large (a print is then not made).
const REACH_LIMIT: usize = 50_000;
/// A file larger than this is listed by its size, as the evals' fingerprint does.
const HASH_LIMIT: u64 = 4 * 1024 * 1024;

/// What a run may read in place (see the module doc), derived from the run's own grants: the
/// automation's folder (without `evals/` and its own file), every folder the grants give it read-only
/// and each program file a command executor names outside that folder. `Err` carries why it is too
/// large to list.
pub fn reach_of(r: &Resolved<'_>, grants: &Grants) -> std::result::Result<Vec<FileEntry>, String> {
    let dir = &r.automation.dir;
    let mut roots: Vec<(String, PathBuf, Vec<PathBuf>)> = vec![(
        "automation".into(),
        dir.clone(),
        vec![dir.join(hangar_core::eval::EVALS_DIR), dir.join(hangar_core::layout::AUTOMATION_FILE)],
    )];
    roots.extend(grants.read_only().map(|p| (p.display().to_string(), p.clone(), Vec::new())));
    if let hangar_core::spec::automation::ExecutorSpec::Command { command } = &r.executor {
        for arg in command.iter().filter(|a| a.contains('/')) {
            let file = hangar_core::paths::resolve(arg, dir);
            if file.is_file() && !hangar_core::paths::within(&file, dir) {
                roots.push((file.display().to_string(), file, Vec::new()));
            }
        }
    }
    let mut out = Vec::new();
    for (label, root, skip) in &roots {
        walk(label, root, Path::new(""), &skip.iter().map(PathBuf::as_path).collect::<Vec<_>>(), REACH_LIMIT, &mut out)?;
    }
    Ok(out)
}

fn walk(label: &str, root: &Path, rel: &Path, skip: &[&Path], limit: usize, out: &mut Vec<FileEntry>) -> std::result::Result<(), String> {
    let here = root.join(rel);
    let shown = if rel.as_os_str().is_empty() { label.to_string() } else { format!("{label}/{}", rel.display()) };
    let entry = |hash: String, mode: u32| FileEntry { path: shown.clone(), hash, mode };
    let Ok(meta) = std::fs::symlink_metadata(&here) else {
        out.push(entry("missing".into(), 0));
        return Ok(());
    };
    if meta.is_dir() {
        let mut names: Vec<_> = std::fs::read_dir(&here).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
        names.sort();
        for name in names {
            if hangar_core::registry::is_junk(&name) || skip.contains(&here.join(&name).as_path()) {
                continue;
            }
            walk(label, root, &rel.join(name), skip, limit, out)?;
        }
    } else if meta.file_type().is_symlink() {
        let target = std::fs::read_link(&here).map(|t| format!("{t:?}")).unwrap_or_default();
        out.push(entry(hash_hex(format!("link {target}").as_bytes()), 0));
    } else if meta.is_file() {
        let hash = if meta.len() <= HASH_LIMIT {
            std::fs::read(&here).map_or_else(|_| "unreadable".to_string(), |b| hash_hex(&b))
        } else {
            hash_hex(format!("large {}", meta.len()).as_bytes())
        };
        out.push(entry(hash, crate::workspace::mode_of(&meta)));
    }
    if out.len() > limit {
        return Err(format!("{label} holds more than {limit} files to list"));
    }
    Ok(())
}

/// A definition as a hash of its JSON, without the keys that decide nothing about what a run does.
fn json_hash(v: &impl Serialize, drop: &[&str]) -> String {
    let mut value = serde_json::to_value(v).unwrap_or(Value::Null);
    if let Value::Object(m) = &mut value {
        m.retain(|k, _| !drop.contains(&k.as_str()));
    }
    hash_hex(value.to_string().as_bytes())
}

impl<S: crate::Scope> Engine<S> {
    /// The manifest of a run about to start from `reg`, given the files its workspace was prepared with.
    pub(crate) async fn manifest_of(&self, reg: &Registry, r: &Resolved<'_>, files: Vec<FileEntry>) -> Manifest {
        let id = r.automation.id.as_str();
        let mut defs = BTreeMap::new();
        // What an autopilot writes into the file itself (and what only steers Hangar's suggestions or
        // warnings) decides nothing about what a run does.
        defs.insert("automation".to_string(), json_hash(&r.automation.spec, &["permissions", "autopilot", "shadow", "analyse", "limits"]));
        defs.insert("runbook".into(), hash_hex(r.automation.runbook.as_deref().unwrap_or_default().as_bytes()));
        for g in &r.guidelines {
            defs.insert(format!("guideline {}", g.id), json_hash(g, &["path"]));
        }
        let actions: BTreeMap<_, _> = reg.actions.iter().map(|(k, a)| (k, json_hash(a, &["analyse"]))).collect();
        defs.insert("actions".into(), json_hash(&actions, &[]));
        defs.insert("connectors".into(), json_hash(&reg.connectors, &[]));
        defs.insert("settings".into(), json_hash(&reg.settings, &[]));
        for k in &r.knowledge {
            defs.insert(format!("knowledge {}", k.id), format!("{} {:?}", json_hash(&k.spec, &[]), crate::knowledge::version(k).await));
        }
        for key in reg.profile_keys_for(id) {
            let value = reg.profile.values.get(key).map_or("", |v| v.value.as_str());
            defs.insert(format!("profile {key}"), hash_hex(value.as_bytes()));
        }
        let spec = reg.settings.complete(&r.executor);
        defs.insert("executor".into(), format!("{:?} {:?} {:?}", spec.agent(), spec.model(), spec.effort()));
        let (reach, unsettled) = match reach_of(r, &crate::confinement::grants(r, &reg.settings.baseline_tools)) {
            Ok(reach) => (reach, None),
            Err(why) => (Vec::new(), Some(why)),
        };
        Manifest { hangar: env!("CARGO_PKG_VERSION").to_string(), tool: spec.agent(), files, reach, unsettled, definitions: defs }
    }

    /// The manifest a run of `automation_id` would be given from this scope's registry now: the same
    /// staging that prepares a workspace, with nowhere to write.
    pub async fn current_manifest(&self, automation_id: &str) -> Result<Manifest> {
        let reg = self.registry();
        let r = reg.resolve(automation_id).ok_or_else(|| crate::EngineError::NotFound(format!("automation {automation_id}")))?;
        let denials = crate::confinement::denials(self.layout().root(), &reg.settings, &r.automation.spec.capabilities.secrets, None);
        let secrets = crate::workspace::secret_paths(&denials);
        let files = crate::workspace::stage_skills(&r, &reg.profile, &secrets, None)?;
        Ok(self.manifest_of(&reg, &r, files).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_is_listed_without_junk_skips_links_unfollowed_and_a_missing_root_named() {
        let t = tempfile::tempdir().expect("tempdir");
        let root = t.path();
        std::fs::create_dir_all(root.join("sub")).expect("mkdir");
        std::fs::write(root.join("a.txt"), "a").expect("write");
        std::fs::write(root.join("sub/b.txt"), "b").expect("write");
        std::fs::write(root.join(".DS_Store"), "junk").expect("write");
        std::fs::write(root.join("skipped.txt"), "s").expect("write");
        std::os::unix::fs::symlink("a.txt", root.join("link")).expect("link");
        let mut out = Vec::new();
        walk("r", root, Path::new(""), &[&root.join("skipped.txt")], 100, &mut out).expect("walks");
        let paths: Vec<&str> = out.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["r/a.txt", "r/link", "r/sub/b.txt"]);
        assert_eq!(out[0].hash, hash_hex(b"a"));
        let mut gone = Vec::new();
        walk("gone", &root.join("nothing"), Path::new(""), &[], 100, &mut gone).expect("walks");
        assert_eq!((gone[0].path.as_str(), gone[0].hash.as_str()), ("gone", "missing"));
    }

    #[test]
    fn a_tree_past_the_limit_is_too_large_and_no_print_is_made_of_it() {
        let t = tempfile::tempdir().expect("tempdir");
        for n in 0..3 {
            std::fs::write(t.path().join(format!("f{n}")), "x").expect("write");
        }
        let mut out = Vec::new();
        let why = walk("big", t.path(), Path::new(""), &[], 2, &mut out).expect_err("too many");
        assert!(why.contains("more than 2 files"), "{why}");
        let m =
            Manifest { hangar: "x".into(), tool: None, files: vec![], reach: vec![], unsettled: Some(why), definitions: BTreeMap::new() };
        assert_eq!(m.print(&None), None);
        assert!(Manifest { unsettled: None, ..m }.print(&None).is_some());
    }
}
