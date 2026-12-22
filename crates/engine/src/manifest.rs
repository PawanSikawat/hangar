//! What a run was given (#65): the manifest, and the print that is its hash.
//!
//! An earned autopilot (#44) is only as good as its answer to "is this the same thing that earned the
//! trust?". That answer is the **print**, and it is the hash of one list, the run's manifest:
//!
//! - **the files** copied into the run's workspace: each one's path (relative to the workspace) and the
//!   hash of its content. [`crate::workspace::stage_skills`] and [`crate::workspace::copy_dir`] are the
//!   only ways a file gets into a workspace, and each records the file as it writes it, so a file cannot be
//!   added without entering the manifest, and one that is not copied cannot be in it;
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
}

/// Everything a run was given. [`Manifest::print`] is its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Manifest {
    pub hangar: String,
    /// The AI tool the automation declares, whose installed version completes the print.
    pub tool: Option<Agent>,
    pub files: Vec<FileEntry>,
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
    pub fn print(&self, version: &Option<String>) -> String {
        let mut h = sha2::Sha256::new();
        h.update(format!("hangar {}\ntool {:?} version {version:?}\n", self.hangar, self.tool));
        for f in &self.files {
            h.update(format!("file {} {}\n", f.path, f.hash));
        }
        for (k, v) in &self.definitions {
            h.update(format!("definition {k} {v}\n"));
        }
        h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
    }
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
        Manifest { hangar: env!("CARGO_PKG_VERSION").to_string(), tool: spec.agent(), files, definitions: defs }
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
