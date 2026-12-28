//! Export an automation as one bundle file (#89), and (in `import`) read one back.
//!
//! Export reads every text raw from the home's files, never from the loaded registry: the registry holds profile
//! values already filled in, and a bundle must carry the `{{profile.x}}` placeholders, never the values. What goes in
//! is an allow-list (the automation's folder, the global skills and guidelines it links, the definitions of the packs
//! it links, the `actions.yaml` entries it uses); `state/`, `runs/`, the database, `profile.yaml`, `hangar.yaml`,
//! `connectors.yaml` and the owner's triage notes are never opened. The same checker that reads a bundle checks what
//! is about to be written, so whatever exports also imports.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use hangar_core::bundle::{Bundle, Finding};
use hangar_core::registry::MAX_DEFINITION_BYTES;
use serde::Serialize;
use serde_json::json;

use crate::Result;
use crate::engine::Engine;
use crate::error::EngineError;

/// What an export holds back, in words for the dialog and the docs.
pub const NEVER: &[&str] = &[
    "secrets, tokens and connector credentials",
    "run records and transcripts",
    "drafts and what you approved",
    "the values in your profile",
    "knowledge contents and indexes",
];

/// What the owner chose for one export.
#[derive(Debug, Clone, Default)]
pub struct ExportOptions {
    /// Include the automation's `evals/` (they hold real event text).
    pub with_evals: bool,
    /// Findings of the kind that may be confirmed (long random-looking strings), by key.
    pub not_secret: BTreeSet<String>,
}

/// One file of the bundle.
#[derive(Debug, Clone, Serialize)]
pub struct FileRow {
    pub label: String,
    pub bytes: usize,
}

/// Why an export is refused, with the state the page draws for it.
#[derive(Debug, Clone, Serialize)]
pub struct Refused {
    /// `symlink`, `binary`, `size`, `load`, `secret`, `hidden` or `path`.
    pub kind: &'static str,
    pub message: String,
}

/// What an export would hold, or why it is refused. Nothing is written.
#[derive(Debug, Clone, Serialize)]
pub struct ExportReport {
    pub id: String,
    pub files: Vec<FileRow>,
    pub needs: hangar_core::bundle::Needs,
    pub warnings: Vec<String>,
    /// Long random-looking strings the owner may confirm are not secrets.
    pub findings: Vec<Finding>,
    pub refused: Option<Refused>,
    pub never: Vec<&'static str>,
}

/// A written export.
#[derive(Debug, Clone, Serialize)]
pub struct Exported {
    pub path: PathBuf,
    pub text: String,
    pub warnings: Vec<String>,
    pub files: usize,
}

fn refuse(kind: &'static str, message: impl Into<String>) -> EngineError {
    EngineError::Refused { kind, conflict: false, message: message.into() }
}

/// A file's text, as written on disk: a plain file, readable UTF-8, within the size of a definition.
pub(crate) fn read_plain(path: &Path, label: &str) -> Result<String> {
    use std::io::Read as _;
    use std::os::unix::fs::MetadataExt as _;
    let meta = std::fs::symlink_metadata(path).map_err(|e| EngineError::Io(format!("{label}: {e}")))?;
    if meta.file_type().is_symlink() {
        return Err(refuse("symlink", format!("{label} is a symbolic link; a bundle holds files only.")));
    }
    if !meta.is_file() {
        return Err(refuse("symlink", format!("{label} is not a plain file.")));
    }
    if meta.len() > MAX_DEFINITION_BYTES {
        return Err(refuse(
            "size",
            format!("{label} is {} KB; a bundle holds at most {} KB.", meta.len() / 1024, MAX_DEFINITION_BYTES / 1024),
        ));
    }
    // The file that was looked at is the file that is read: a link swapped in between is another file, and a file that
    // grew is read only up to the limit.
    let file = std::fs::File::open(path).map_err(|e| EngineError::Io(format!("{label}: {e}")))?;
    let opened = file.metadata().map_err(|e| EngineError::Io(format!("{label}: {e}")))?;
    if !opened.is_file() || (opened.dev(), opened.ino()) != (meta.dev(), meta.ino()) {
        return Err(refuse("symlink", format!("{label} changed while it was read; try again.")));
    }
    let mut bytes = Vec::new();
    file.take(MAX_DEFINITION_BYTES + 1).read_to_end(&mut bytes).map_err(|e| EngineError::Io(format!("{label}: {e}")))?;
    if bytes.len() as u64 > MAX_DEFINITION_BYTES {
        return Err(refuse("size", format!("{label} is larger than a bundle holds ({} KB).", MAX_DEFINITION_BYTES / 1024)));
    }
    if let Some(why) = hangar_core::kindex::unreadable(&bytes) {
        return Err(refuse("binary", format!("{label} is {why}; a bundle holds text files only.")));
    }
    String::from_utf8(bytes).map_err(|_| refuse("binary", format!("{label} is not UTF-8.")))
}

/// No part of `path` below the home is a symbolic link (a folder that is one would carry another place into a bundle).
pub(crate) fn no_link_below(home: &Path, path: &Path, label: &str) -> Result<()> {
    let rel = path.strip_prefix(home).unwrap_or(path);
    let mut at = home.to_path_buf();
    for part in rel.components() {
        at.push(part);
        if std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(refuse("symlink", format!("{label} goes through a symbolic link; a bundle holds files only.")));
        }
    }
    Ok(())
}

/// Whether a file has an executable bit.
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

/// The files of a folder, by path inside it. Junk is skipped, hidden files are left out and named, a link refuses.
pub(crate) fn walk(
    dir: &Path,
    label: &str,
    skip_top: &[&str],
    files: &mut BTreeMap<String, String>,
    exec: &mut BTreeSet<String>,
    left_out: &mut Vec<String>,
) -> Result<()> {
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    let (mut count, mut bytes) = (0usize, 0usize);
    while let Some((d, rel)) = stack.pop() {
        let mut entries: Vec<_> =
            std::fs::read_dir(&d).map_err(|e| EngineError::Io(format!("{label}{rel}: {e}")))?.filter_map(std::result::Result::ok).collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for e in entries {
            let name = e.file_name();
            // What a tool leaves beside the files (`__pycache__`, `*.pyc`) is not part of the automation.
            if hangar_core::registry::is_junk(&name) || name == "__pycache__" || name.to_string_lossy().ends_with(".pyc") {
                continue;
            }
            let Some(n) = name.to_str() else {
                return Err(refuse("path", format!("{label}{rel} holds a file whose name is not text.")));
            };
            let here = if rel.is_empty() { n.to_string() } else { format!("{rel}/{n}") };
            if rel.is_empty() && skip_top.iter().any(|s| s.eq_ignore_ascii_case(n)) {
                continue;
            }
            if hangar_core::kindex::secret_name(n) {
                return Err(refuse(
                    "secret",
                    format!("{label}{here} is named like a file that holds a secret; take it out of the folder to export."),
                ));
            }
            if n.starts_with('.') {
                left_out.push(format!("`{label}{here}` is a hidden file and is left out."));
                continue;
            }
            let ty = e.file_type().map_err(|err| EngineError::Io(format!("{label}{here}: {err}")))?;
            if ty.is_symlink() {
                return Err(refuse("symlink", format!("{label}{here} is a symbolic link; a bundle holds files only.")));
            }
            if ty.is_dir() {
                stack.push((e.path(), here));
                continue;
            }
            let text = read_plain(&e.path(), &format!("{label}{here}"))?;
            // Stop reading a tree that can never fit.
            count += 1;
            bytes += text.len();
            if count > hangar_core::bundle::MAX_FILES || bytes > hangar_core::bundle::MAX_BYTES {
                return Err(refuse(
                    "size",
                    format!(
                        "{label} holds more than a bundle may ({} files, {} KB).",
                        hangar_core::bundle::MAX_FILES,
                        hangar_core::bundle::MAX_BYTES / 1024
                    ),
                ));
            }
            let lower = here.to_ascii_lowercase();
            if executable(&e.path()) && !lower.ends_with(".md") && !lower.ends_with(".yaml") {
                exec.insert(here.clone());
            }
            files.insert(here, text);
        }
    }
    Ok(())
}

fn refusal_view(e: EngineError) -> std::result::Result<Refused, EngineError> {
    match e {
        EngineError::Refused { kind, message, .. } => Ok(Refused { kind, message }),
        other => Err(other),
    }
}

impl Engine {
    /// Gather the bundle for an automation from the files on disk.
    fn gather_bundle(&self, id: &str, opts: &ExportOptions) -> Result<(Bundle, Vec<String>)> {
        // A fresh read of the files, with no side effect (a reload also starts background work).
        let reg = hangar_core::Registry::load(self.layout().root());
        let automation = reg.automations.get(id).ok_or_else(|| EngineError::NotFound(format!("automation {id}")))?;
        if let Some(r) = reg.resolve(id)
            && let Some(m) = r.missing.iter().find(|m| !m.starts_with("connector:"))
        {
            return Err(refuse(
                "load",
                format!("`{id}` links to `{m}`, which this home does not have; a bundle cannot carry what is missing."),
            ));
        }
        let spec = &automation.spec;
        let layout = self.layout();
        let mut warnings = Vec::new();
        let mut exec = BTreeSet::new();
        let mut files = BTreeMap::new();
        let home = layout.root();
        no_link_below(home, &automation.dir, &format!("automations/{id}"))?;
        let skip: &[&str] = if opts.with_evals { &[] } else { &[hangar_core::eval::EVALS_DIR] };
        walk(&automation.dir, "", skip, &mut files, &mut exec, &mut warnings)?;
        let mut executable: BTreeSet<String> = exec.into_iter().map(|p| format!("automation/{p}")).collect();
        if opts.with_evals && files.keys().any(|p| p.starts_with(&format!("{}/", hangar_core::eval::EVALS_DIR))) {
            warnings.push("The evals are included: they can hold real event text from your runs.".into());
        }
        if files.contains_key("guidelines/learned.md") {
            warnings.push(
                "guidelines/learned.md is included: it holds rules Hangar learned from how you decided its drafts, which may say more about your work than you mean to share."
                    .into(),
            );
        }
        let mut skills = BTreeMap::new();
        for sid in spec.skills.iter().filter(|s| !automation.local_skills.contains_key(*s)) {
            let (mut f, mut e) = (BTreeMap::new(), BTreeSet::new());
            no_link_below(home, &layout.skills().join(sid), &format!("skills/{sid}"))?;
            walk(&layout.skills().join(sid), &format!("skills/{sid}/"), &[], &mut f, &mut e, &mut warnings)?;
            executable.extend(e.into_iter().map(|p| format!("skills/{sid}/{p}")));
            skills.insert(sid.clone(), f);
        }
        let mut guidelines = BTreeMap::new();
        for gid in spec.guidelines.iter().filter(|g| !automation.local_guidelines.contains_key(*g)) {
            no_link_below(home, &layout.guidelines().join(format!("{gid}.md")), &format!("guidelines/{gid}.md"))?;
            guidelines.insert(gid.clone(), read_plain(&layout.guidelines().join(format!("{gid}.md")), &format!("guidelines/{gid}.md"))?);
        }
        let mut knowledge = BTreeMap::new();
        for kid in &spec.knowledge {
            let label = format!("knowledge/{kid}/knowledge.yaml");
            no_link_below(home, &layout.knowledge().join(kid).join(hangar_core::layout::KNOWLEDGE_FILE), &label)?;
            knowledge.insert(kid.clone(), read_plain(&layout.knowledge().join(kid).join(hangar_core::layout::KNOWLEDGE_FILE), &label)?);
        }
        // The actions it uses: named in its permissions, or named as code in its words.
        let mut words: Vec<&str> = files.values().map(String::as_str).collect();
        for f in skills.values() {
            words.extend(f.values().map(String::as_str));
        }
        words.extend(guidelines.values().map(String::as_str));
        let mut used: BTreeSet<String> =
            spec.permissions.actions.keys().chain(spec.autopilot.keys()).chain(spec.send_after.keys()).cloned().collect();
        used.extend(reg.actions.keys().filter(|a| words.iter().any(|w| hangar_core::scope::mentions(w, a))).cloned());
        used.retain(|a| reg.actions.contains_key(a));
        let mut actions = BTreeMap::new();
        if !used.is_empty() {
            no_link_below(home, &layout.actions(), hangar_core::layout::ACTIONS_FILE)?;
            let raw = read_plain(&layout.actions(), hangar_core::layout::ACTIONS_FILE)?;
            for a in used {
                let entry = hangar_core::tag_edit::top_entry(&raw, &a).ok_or_else(|| {
                    refuse(
                        "load",
                        format!("the action `{a}` cannot be cut out of actions.yaml as one entry; write it as a plain `{a}:` block."),
                    )
                })?;
                actions.insert(a, format!("{entry}\n"));
            }
        }
        let bundle = Bundle {
            hangar_version: env!("CARGO_PKG_VERSION").to_string(),
            exported_at: self.now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            suggested_id: id.to_string(),
            automation: files,
            skills,
            guidelines,
            knowledge,
            actions,
            executable,
        };
        // Absolute paths under the owner's own folder: kept, with a warning.
        let home_dir = std::env::var_os("HOME").map(|h| h.to_string_lossy().trim_end_matches('/').to_string()).filter(|h| !h.is_empty());
        let machine = hangar_core::bundle::plan::needs(&bundle).machine_paths;
        match home_dir {
            Some(h) => {
                for m in machine.iter().filter(|m| m.path == h || m.path.starts_with(&format!("{h}/"))) {
                    warnings.push(format!("{} ({}): `{}` names your user folder; `~/...` travels better.", m.file, m.at, m.path));
                }
            }
            None => {
                if machine.iter().any(|m| m.path.starts_with('/')) {
                    warnings.push("Hangar could not tell your user folder, so it could not check whether the absolute paths name it; `~/...` travels better.".into());
                }
            }
        }
        Ok((bundle, warnings))
    }

    /// What exporting `id` would hold, or why it is refused. Nothing is written.
    pub fn export_preview(&self, id: &str, opts: &ExportOptions) -> Result<ExportReport> {
        let mut report = ExportReport {
            id: id.to_string(),
            files: Vec::new(),
            needs: Default::default(),
            warnings: Vec::new(),
            findings: Vec::new(),
            refused: None,
            never: NEVER.to_vec(),
        };
        let (bundle, warnings) = match self.gather_bundle(id, opts) {
            Ok(g) => g,
            Err(e) => {
                report.refused = Some(refusal_view(e)?);
                return Ok(report);
            }
        };
        // Nothing of an unchecked bundle (its paths, its needs) is shown until it has passed every check.
        if let Err(r) = bundle.check() {
            report.refused = Some(Refused { kind: if r.kind == "does_not_load" { "load" } else { r.kind }, message: r.message });
            return Ok(report);
        }
        report.findings = bundle.soft_findings(&opts.not_secret);
        // What export would also refuse: the file as written must read back as this bundle.
        if report.findings.is_empty()
            && let Err(r) = bundle.emit()
        {
            report.refused = Some(Refused { kind: if r.kind == "too_big" { "size" } else { r.kind }, message: r.message });
            return Ok(report);
        }
        report.warnings = warnings;
        report.files = bundle.labelled().into_iter().map(|(label, t)| FileRow { label, bytes: t.len() }).collect();
        report.needs = hangar_core::bundle::plan::needs(&bundle);
        Ok(report)
    }

    /// Export `id` to a new file: `out`, or `exports/<id>-<stamp>.hangar.yaml` in the home. Never overwrites.
    pub async fn export_automation(&self, id: &str, opts: &ExportOptions, out: Option<&Path>) -> Result<Exported> {
        let (bundle, warnings) = self.gather_bundle(id, opts)?;
        bundle.check().map_err(|r| refuse(if r.kind == "does_not_load" { "load" } else { r.kind }, r.message))?;
        let pending = bundle.soft_findings(&opts.not_secret);
        if !pending.is_empty() {
            let list = pending.iter().take(5).map(Finding::describe).collect::<Vec<_>>().join("; ");
            return Err(refuse(
                "secret",
                format!("{list}: say whether each is a secret (a long random-looking string) before it is exported."),
            ));
        }
        let text = bundle.emit().map_err(|r| refuse(if r.kind == "too_big" { "size" } else { r.kind }, r.message))?;
        let path = match out {
            Some(p) => p.to_path_buf(),
            None => {
                let dir = self.layout().root().join("exports");
                hangar_store::private_dir(&dir).map_err(|e| EngineError::Io(format!("exports/: {e}")))?;
                let stamp = self.now().format("%Y%m%d-%H%M%S").to_string();
                dir.join(format!("{id}-{stamp}.hangar.yaml"))
            }
        };
        crate::friction::write_new_private(&path, &text).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                EngineError::Conflict(format!("{} already exists; nothing was replaced", path.display()))
            } else {
                EngineError::Io(format!("{}: {e}", path.display()))
            }
        })?;
        let files = bundle.labelled().len();
        self.audit(
            "me",
            "automation.exported",
            format!("automation:{id}"),
            json!({ "files": files, "skills": bundle.skills.len(), "guidelines": bundle.guidelines.len(), "knowledge": bundle.knowledge.len(), "actions": bundle.actions.len(), "evals": opts.with_evals }),
        )
        .await;
        Ok(Exported { path, text, warnings, files })
    }
}
