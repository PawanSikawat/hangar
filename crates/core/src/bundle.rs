//! An automation as one readable file (#89): `<id>.hangar.yaml`, made by `hangar export` and read by `hangar import`.
//!
//! A bundle holds one automation with what it leans on: its own folder, the global skills and guidelines it links, the
//! definitions (never the contents) of the knowledge packs it links, and the `actions.yaml` entries it uses. It never
//! holds a secret, a run record, a draft or a profile value.
//!
//! Every byte of a bundle read from disk is outside text (AGENTS.md rule 3): [`parse`] keeps the texts as
//! [`Outside<String>`] until they have passed every check below, and the only way out is a [`Bundle`], which exists
//! only checked:
//!
//! - size and shape: at most [`MAX_BYTES`] of files, [`MAX_FILES`] files, [`MAX_DEPTH`] folders deep, no byte-order
//!   mark or NUL, nothing a YAML alias could amplify, no duplicate key, a typed schema that refuses what it does not know;
//! - paths: ids are slugs, folder names plain ASCII (never hidden, never a junk or secret name), no two that differ only
//!   in case; there are no free-form paths, so nothing can name a place outside the folder Hangar picks;
//! - text: no hidden character, no padding, one line ending, and each definition loads the way the loader reads it;
//!   a skill or guideline has no front matter beyond name, description and tags;
//! - secrets: see [`scan`].
//!
//! [`plan`] turns a checked bundle into what an import would add, one tick for each reach.

use std::collections::{BTreeMap, BTreeSet};

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::outside::Outside;

pub mod plan;
pub mod scan;

pub use scan::Finding;

/// The format version this Hangar reads and writes.
pub const FORMAT: u32 = 1;
/// The most bytes of file text in one bundle (the size of the largest definition Hangar reads).
pub const MAX_BYTES: usize = crate::registry::MAX_DEFINITION_BYTES as usize;
/// The most bytes of a bundle file itself: its texts, quoted.
pub const MAX_FILE_BYTES: usize = MAX_BYTES + MAX_BYTES / 4;
/// The most files in one bundle.
pub const MAX_FILES: usize = 256;
/// The most folders deep a path inside the bundle goes.
pub const MAX_DEPTH: usize = 8;
/// The longest name of one folder or file inside a bundle.
const MAX_NAME: usize = 64;

/// Why a bundle is refused, with the state the console draws for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refusal {
    /// `not_a_bundle`, `newer`, `too_big`, `bad_path`, `hidden`, `does_not_load` or `secret`.
    pub kind: &'static str,
    pub message: String,
}

impl Refusal {
    fn new(kind: &'static str, message: impl Into<String>) -> Refusal {
        // A message may echo a path or a name from the file: no invisible or control character reaches a screen.
        let message: String = crate::kindex::strip_hidden(&message.into()).chars().filter(|c| !c.is_control() || *c == '\n').collect();
        Refusal { kind, message }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// A path that names a place on the exporter's machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachinePath {
    pub file: String,
    pub at: String,
    pub path: String,
}

/// What the automation needs from the home it lands in. Informational: an import works it out again from the files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Needs {
    #[serde(default)]
    pub connectors: BTreeMap<String, String>,
    #[serde(default)]
    pub profile: Vec<String>,
    #[serde(default)]
    pub machine_paths: Vec<MachinePath>,
}

/// A checked bundle: one automation and what it leans on, as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    /// The Hangar that wrote it.
    pub hangar_version: String,
    pub exported_at: String,
    /// The id the exporter used; a suggestion only.
    pub suggested_id: String,
    /// The automation's folder: path inside it → text.
    pub automation: BTreeMap<String, String>,
    /// Global skills: id → path inside the skill's folder → text.
    pub skills: BTreeMap<String, BTreeMap<String, String>>,
    pub guidelines: BTreeMap<String, String>,
    /// Knowledge packs' `knowledge.yaml`, by id.
    pub knowledge: BTreeMap<String, String>,
    /// `actions.yaml` entries as written (the entry's own key line included), by id.
    pub actions: BTreeMap<String, String>,
    /// Files that were executable, as `automation/<path>` or `skills/<id>/<path>`.
    pub executable: BTreeSet<String>,
}

// ---- the file as written ----

/// A bundle file as read. `needs` is read and dropped: an import never trusts it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    #[allow(dead_code)] // read by `Peek` first, so a newer file is told apart
    hangar_bundle: u32,
    hangar_version: String,
    exported_at: String,
    automation: String,
    #[serde(default)]
    #[allow(dead_code)]
    needs: Option<serde::de::IgnoredAny>,
    files: WireFiles,
    #[serde(default, deserialize_with = "unique_list")]
    executable: Vec<String>,
}

/// A bundle file as written.
#[derive(Serialize)]
struct WireOut {
    hangar_bundle: u32,
    hangar_version: String,
    exported_at: String,
    automation: String,
    needs: Needs,
    files: WireFiles,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    executable: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireFiles {
    #[serde(deserialize_with = "unique_map")]
    automation: BTreeMap<String, Outside<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "unique_map")]
    skills: BTreeMap<String, Uniq>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "unique_map")]
    guidelines: BTreeMap<String, Outside<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "unique_map")]
    knowledge: BTreeMap<String, Outside<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "unique_map")]
    actions: BTreeMap<String, Outside<String>>,
}

/// Only that it names a bundle format, read from a file whose other keys a newer Hangar may have added.
#[derive(Deserialize)]
struct Peek {
    #[serde(rename = "hangar_bundle")]
    _hangar_bundle: serde::de::IgnoredAny,
}

#[derive(Deserialize)]
struct PeekVersion {
    hangar_bundle: u64,
}

/// One skill's files: a map in which a name may appear once.
#[derive(Serialize)]
#[serde(transparent)]
struct Uniq(BTreeMap<String, Outside<String>>);

impl<'de> Deserialize<'de> for Uniq {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        unique_map(d).map(Uniq)
    }
}

/// A map in which a key may appear once: YAML's own rule is "last wins", which would hide a file from a reader.
fn unique_map<'de, D, V>(d: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct Unique<V>(std::marker::PhantomData<V>);
    impl<'de, V: Deserialize<'de>> Visitor<'de> for Unique<V> {
        type Value = BTreeMap<String, V>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a mapping")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((k, v)) = m.next_entry::<String, V>()? {
                if out.insert(k.clone(), v).is_some() {
                    return Err(serde::de::Error::custom(format!("`{k}` is named twice")));
                }
            }
            Ok(out)
        }
    }
    d.deserialize_map(Unique(std::marker::PhantomData))
}

fn unique_list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let v = Vec::<String>::deserialize(d)?;
    let set: BTreeSet<&String> = v.iter().collect();
    if set.len() != v.len() {
        return Err(serde::de::Error::custom("`executable` names a file twice"));
    }
    Ok(v)
}

// ---- reading ----

/// Read a bundle from `text`, outside text: refused unless every check passes.
pub fn parse(text: &str) -> Result<Bundle, Refusal> {
    if text.len() > MAX_FILE_BYTES {
        return Err(Refusal::new(
            "too_big",
            format!("The file is {} KB; a bundle is at most {} KB.", text.len() / 1024, MAX_FILE_BYTES / 1024),
        ));
    }
    if text.starts_with('\u{feff}') || text.contains('\0') {
        return Err(Refusal::new("not_a_bundle", "A bundle is plain UTF-8 text without a byte-order mark or NUL."));
    }
    if crate::endings::of(text).is_err() {
        return Err(Refusal::new("not_a_bundle", "The file mixes Windows and Unix line endings."));
    }
    // Is it one of ours, and which version? Read before the strict parse, so a newer file is told apart from a wrong one.
    let not_a_bundle = || Refusal::new("not_a_bundle", "This is not a Hangar bundle (a `hangar_bundle:` file made by `hangar export`).");
    if crate::yaml::from_str::<Peek>(text).is_err() {
        return Err(not_a_bundle());
    }
    let version = crate::yaml::from_str::<PeekVersion>(text).map_err(|_| not_a_bundle())?.hangar_bundle;
    if version == 0 {
        return Err(not_a_bundle());
    }
    if version != u64::from(FORMAT) {
        return Err(Refusal::new("newer", "This bundle was made by a newer Hangar; update Hangar to read it."));
    }
    // Before anything is built: no tag, and the strings of the file may not add up to more than the file (an alias
    // repeating a text would otherwise be expanded as many times as it is named).
    let seen = std::cell::Cell::new(0);
    if let Err(e) = crate::yaml::from_str_seed(text, Count { seen: &seen, limit: text.len() }) {
        let m = e.to_string();
        return Err(Refusal::new(
            "not_a_bundle",
            if m.contains(ALIAS) {
                "A YAML alias repeats text in this file; a bundle holds each text once.".to_string()
            } else if m.contains(TAGGED) {
                "A bundle holds plain text only: this one has a YAML `!tag`.".to_string()
            } else {
                format!("This is not a bundle Hangar can read: {m}")
            },
        ));
    }
    let wire: Wire =
        crate::yaml::from_str(text).map_err(|e| Refusal::new("not_a_bundle", format!("This is not a bundle Hangar can read: {e}")))?;
    from_wire(wire, text.len())
}

const ALIAS: &str = "ALIAS-REPEATS-TEXT";
const TAGGED: &str = "TAG-PRESENT";

/// Walks a document without building it, adding up the length of every string (keys included) as an alias would repeat
/// it, and refusing a tag.
struct Count<'a> {
    seen: &'a std::cell::Cell<usize>,
    limit: usize,
}

impl Count<'_> {
    fn add<E: serde::de::Error>(&self, n: usize) -> Result<(), E> {
        self.seen.set(self.seen.get() + n);
        if self.seen.get() > self.limit { Err(E::custom(ALIAS)) } else { Ok(()) }
    }
    fn child(&self) -> Count<'_> {
        Count { seen: self.seen, limit: self.limit }
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for Count<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Count<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a YAML value")
    }
    // Every node costs one, and a string its length too: a legitimate file never has more nodes and bytes than it has bytes,
    // while an alias that repeats a list of nulls is paid for each repetition.
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<(), E> {
        self.add(v.len() + 1)
    }
    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<(), E> {
        self.add(1)
    }
    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<(), E> {
        self.add(1)
    }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<(), E> {
        self.add(1)
    }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<(), E> {
        self.add(1)
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        self.add(1)
    }
    fn visit_none<E: serde::de::Error>(self) -> Result<(), E> {
        self.add(1)
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        serde::de::DeserializeSeed::deserialize(self, d)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut s: A) -> Result<(), A::Error> {
        self.add(1)?;
        while s.next_element_seed(self.child())?.is_some() {}
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<(), A::Error> {
        self.add(1)?;
        while m.next_key_seed(self.child())?.is_some() {
            m.next_value_seed(self.child())?;
        }
        Ok(())
    }
    fn visit_enum<A: serde::de::EnumAccess<'de>>(self, _: A) -> Result<(), A::Error> {
        Err(serde::de::Error::custom(TAGGED))
    }
}

/// Every string of a file, summed: it can never exceed the file unless an alias repeated one.
#[allow(clippy::disallowed_methods)] // only lengths are read
fn wire_bytes(w: &Wire) -> usize {
    let t = |m: &BTreeMap<String, Outside<String>>| m.iter().map(|(k, v)| k.len() + v.inspect_unchecked().len()).sum::<usize>();
    w.hangar_version.len()
        + w.exported_at.len()
        + w.automation.len()
        + t(&w.files.automation)
        + w.files.skills.iter().map(|(k, m)| k.len() + t(&m.0)).sum::<usize>()
        + t(&w.files.guidelines)
        + t(&w.files.knowledge)
        + t(&w.files.actions)
        + w.executable.iter().map(String::len).sum::<usize>()
}

/// What a raw text is, outside, as plain text (the one place the wire's texts are opened: each goes through [`Bundle::check`]).
#[allow(clippy::disallowed_methods)] // the checks of `Bundle::check` run on every text before a `Bundle` exists
fn open(m: BTreeMap<String, Outside<String>>) -> BTreeMap<String, String> {
    m.into_iter().map(|(k, v)| (k, v.into_unchecked())).collect()
}

#[allow(clippy::disallowed_methods)] // see `open`
fn from_wire(w: Wire, file_len: usize) -> Result<Bundle, Refusal> {
    if wire_bytes(&w) > file_len {
        return Err(Refusal::new("not_a_bundle", "A YAML alias repeats text in this file; a bundle holds each text once."));
    }
    let b = Bundle {
        hangar_version: w.hangar_version,
        exported_at: w.exported_at,
        suggested_id: w.automation,
        automation: open(w.files.automation),
        skills: w.files.skills.into_iter().map(|(k, m)| (k, open(m.0))).collect(),
        guidelines: open(w.files.guidelines),
        knowledge: open(w.files.knowledge),
        actions: open(w.files.actions),
        executable: w.executable.into_iter().collect(),
    };
    b.check()?;
    Ok(b)
}

// ---- the checks ----

/// One folder or file name inside a bundle.
fn name_problem(seg: &str) -> Option<String> {
    let stem = seg.split('.').next().unwrap_or_default().to_ascii_lowercase();
    let reserved = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    let ok = !seg.is_empty()
        && !reserved
        && !seg.ends_with('.')
        && seg.len() <= MAX_NAME
        && seg.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && !seg.starts_with('.')
        && !crate::registry::is_junk(std::ffi::OsStr::new(seg));
    if !ok {
        return Some(format!(
            "`{}` is not a plain file name (letters, digits, `.`, `_` and `-`, not starting with a dot)",
            crate::kindex::strip_hidden(seg).chars().take(40).collect::<String>()
        ));
    }
    None
}

/// The role names only count in their own case: a file system that folds case would read `skill.md` as the skill.
fn case_problem(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    let canonical = |lower: &str, exact: &str, p: &str| p.eq_ignore_ascii_case(lower) && p != exact;
    let off = parts.first().is_some_and(|p| canonical("skills", "skills", p) || canonical("guidelines", "guidelines", p))
        || (parts.len() == 1 && canonical("automation.yaml", "automation.yaml", parts[0]))
        || (parts.len() >= 2 && parts[0] == "skills" && parts.last().is_some_and(|f| canonical("skill.md", "SKILL.md", f)));
    off.then(|| format!("`{path}` uses the name of a definition in another letter case"))
}

/// A path inside one folder of a bundle.
fn path_problem(path: &str) -> Option<String> {
    let segs: Vec<&str> = path.split('/').collect();
    if segs.len() > MAX_DEPTH {
        return Some(format!("`{path}` is more than {MAX_DEPTH} folders deep"));
    }
    segs.iter().find_map(|s| name_problem(s)).or_else(|| case_problem(path))
}

/// What a file of the bundle is to Hangar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// `automation.yaml`.
    Automation,
    Skill,
    Guideline,
    /// Anything else in a folder: the runbook, a script, a reference.
    Other,
}

/// The role of `path` inside an automation's folder.
pub fn automation_role(path: &str) -> Role {
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        ["automation.yaml"] => Role::Automation,
        ["skills", _, "SKILL.md"] => Role::Skill,
        ["guidelines", g] if g.ends_with(".md") => Role::Guideline,
        _ => Role::Other,
    }
}

impl Bundle {
    /// Every file with the name a refusal or a tick shows it by: `automation/<path>`, `skills/<id>/<path>`,
    /// `guidelines/<id>.md`, `knowledge/<id>/knowledge.yaml`, `actions/<id>`.
    pub fn labelled(&self) -> Vec<(String, &str)> {
        let mut out: Vec<(String, &str)> = self.automation.iter().map(|(p, t)| (format!("automation/{p}"), t.as_str())).collect();
        for (id, files) in &self.skills {
            out.extend(files.iter().map(|(p, t)| (format!("skills/{id}/{p}"), t.as_str())));
        }
        out.extend(self.guidelines.iter().map(|(id, t)| (format!("guidelines/{id}.md"), t.as_str())));
        out.extend(self.knowledge.iter().map(|(id, t)| (format!("knowledge/{id}/knowledge.yaml"), t.as_str())));
        out.extend(self.actions.iter().map(|(id, t)| (format!("actions/{id}"), t.as_str())));
        out
    }

    /// The findings that need no confirm to be refused, and those the owner may confirm.
    pub fn findings(&self) -> Vec<Finding> {
        let mut out = Vec::new();
        for (label, text) in self.labelled() {
            out.extend(scan::scan_name(&label));
            out.extend(scan::scan_text(&label, text));
        }
        out
    }

    /// The findings the owner may say are not secrets, minus those already confirmed (by key).
    pub fn soft_findings(&self, confirmed: &BTreeSet<String>) -> Vec<Finding> {
        self.findings().into_iter().filter(|f| !f.hard && !confirmed.contains(&f.key)).collect()
    }

    /// Every check that needs no home. A `Bundle` that passes can be shown, planned and written.
    pub fn check(&self) -> Result<(), Refusal> {
        slug_or(&self.suggested_id, "the automation's name")?;
        for (what, v) in [("version", &self.hangar_version), ("date", &self.exported_at)] {
            if v.len() > 64 || !v.chars().all(|c| c.is_ascii_graphic()) {
                return Err(Refusal::new("not_a_bundle", format!("The bundle's {what} is not a short plain word.")));
            }
            if scan::scan_text(what, v).iter().any(|f| f.hard) {
                return Err(Refusal::new("secret", format!("It holds what looks like a secret in its {what}.")));
            }
        }
        if self.automation.is_empty() || !self.automation.contains_key("automation.yaml") {
            return Err(Refusal::new("does_not_load", "The bundle has no automation.yaml."));
        }
        let total: usize = self.labelled().iter().map(|(_, t)| t.len()).sum();
        let files = self.labelled().len();
        if files > MAX_FILES {
            return Err(Refusal::new("too_big", format!("The bundle has {files} files; at most {MAX_FILES}.")));
        }
        if total > MAX_BYTES {
            return Err(Refusal::new(
                "too_big",
                format!("The files hold {} KB; a bundle holds at most {} KB.", total / 1024, MAX_BYTES / 1024),
            ));
        }
        self.check_paths()?;
        for (label, text) in self.labelled() {
            check_text(&label, text)?;
        }
        self.check_definitions()?;
        self.check_executable()?;
        // Secrets last: a bundle that is wrong in other ways says so first.
        let hard: Vec<String> = self.findings().into_iter().filter(|f| f.hard).map(|f| f.describe()).collect();
        if !hard.is_empty() {
            let more = if hard.len() > 5 { format!(" (and {} more)", hard.len() - 5) } else { String::new() };
            return Err(Refusal::new(
                "secret",
                format!("It holds what looks like a secret: {}{more}.", hard.into_iter().take(5).collect::<Vec<_>>().join("; ")),
            ));
        }
        Ok(())
    }

    fn check_paths(&self) -> Result<(), Refusal> {
        let bad = |m: String| Refusal::new("bad_path", m);
        let mut seen = BTreeSet::new();
        let mut folded = |kind: &str, path: &str| -> Result<(), Refusal> {
            if seen.insert(format!("{kind}/{}", path.to_lowercase())) {
                Ok(())
            } else {
                Err(bad(format!("`{path}` appears twice, differing only in letter case")))
            }
        };
        let dir_conflict = |paths: Vec<&String>, what: &str| -> Result<(), Refusal> {
            // Compared without regard to case: a file `notes` and a folder `Notes/` are one name on a case-folding disk.
            let lower: Vec<String> = paths.iter().map(|p| p.to_lowercase()).collect();
            for (a, la) in paths.iter().zip(&lower) {
                if lower.iter().any(|b| b.len() > la.len() && b.starts_with(&format!("{la}/"))) {
                    return Err(bad(format!("{what}: `{a}` is both a file and a folder")));
                }
            }
            Ok(())
        };
        for path in self.automation.keys() {
            if let Some(m) = path_problem(path) {
                return Err(bad(m));
            }
            folded("automation", path)?;
            // A local skill or guideline is named by its file.
            let parts: Vec<&str> = path.split('/').collect();
            match parts.as_slice() {
                ["skills", sid, rest @ ..] => {
                    slug_or(sid, "a local skill's id")?;
                    if rest.is_empty() {
                        return Err(bad(format!("`{path}` is a skill folder with no files")));
                    }
                }
                ["guidelines", g] => {
                    let id = g.strip_suffix(".md").ok_or_else(|| bad(format!("`{path}`: a guideline is a `.md` file")))?;
                    slug_or(id, "a local guideline's id")?;
                }
                ["guidelines", ..] => return Err(bad(format!("`{path}`: guidelines are files directly in `guidelines/`"))),
                _ => {}
            }
        }
        dir_conflict(self.automation.keys().collect(), "automation")?;
        for (id, files) in &self.skills {
            slug_or(id, "a skill's id")?;
            if !files.contains_key("SKILL.md") {
                return Err(Refusal::new("does_not_load", format!("The skill `{id}` has no SKILL.md.")));
            }
            for path in files.keys() {
                if let Some(m) = path_problem(path) {
                    return Err(bad(m));
                }
                if path.eq_ignore_ascii_case("skill.md") && path != "SKILL.md" {
                    return Err(bad(format!("`{path}` uses the name of a definition in another letter case")));
                }
                folded(&format!("skills/{id}"), path)?;
            }
            dir_conflict(files.keys().collect(), &format!("skill `{id}`"))?;
        }
        for id in self.guidelines.keys() {
            slug_or(id, "a guideline's id")?;
        }
        for id in self.knowledge.keys() {
            slug_or(id, "a knowledge pack's id")?;
        }
        for id in self.actions.keys() {
            slug_or(id, "an action's id")?;
        }
        Ok(())
    }

    /// Each definition loads the way the loader reads it, and a skill or guideline carries no front matter that grants.
    fn check_definitions(&self) -> Result<(), Refusal> {
        use crate::deffix::{FileKind, syntax_problem};
        let load = |label: &str, kind: FileKind, text: &str| -> Result<(), Refusal> {
            match syntax_problem(kind, text) {
                Some(p) => Err(Refusal::new("does_not_load", format!("{label} would not load: {p}"))),
                None => Ok(()),
            }
        };
        let front = |label: &str, text: &str| -> Result<(), Refusal> {
            match crate::change::front_extras(text) {
                Err(e) => Err(Refusal::new("does_not_load", format!("{label}: {e}"))),
                Ok(extras) if !extras.is_empty() => Err(Refusal::new(
                    "does_not_load",
                    format!(
                        "{label} has a `{}` entry in its front matter, which an import never writes (only name, description and tags)",
                        extras[0].0
                    ),
                )),
                Ok(_) => Ok(()),
            }
        };
        for (path, text) in &self.automation {
            let label = format!("automation/{path}");
            match automation_role(path) {
                Role::Automation => load(&label, FileKind::Automation, text)?,
                Role::Skill => {
                    load(&label, FileKind::Skill, text)?;
                    front(&label, text)?;
                }
                Role::Guideline => {
                    load(&label, FileKind::Guideline, text)?;
                    front(&label, text)?;
                }
                Role::Other => {}
            }
        }
        for (id, files) in &self.skills {
            let label = format!("skills/{id}/SKILL.md");
            let text = &files["SKILL.md"];
            load(&label, FileKind::Skill, text)?;
            front(&label, text)?;
        }
        for (id, text) in &self.guidelines {
            let label = format!("guidelines/{id}.md");
            load(&label, FileKind::Guideline, text)?;
            front(&label, text)?;
        }
        for (id, text) in &self.knowledge {
            load(&format!("knowledge/{id}/knowledge.yaml"), FileKind::Knowledge, text)?;
        }
        for (id, text) in &self.actions {
            let label = format!("actions/{id}");
            load(&label, FileKind::Actions, text)?;
            let keys: Vec<String> =
                crate::yaml::from_str::<BTreeMap<String, crate::yaml::Value>>(text).map(|m| m.into_keys().collect()).unwrap_or_default();
            if keys != [id.clone()] {
                return Err(Refusal::new("does_not_load", format!("{label} must hold exactly the entry `{id}`.")));
            }
        }
        Ok(())
    }

    fn check_executable(&self) -> Result<(), Refusal> {
        let have: BTreeSet<String> = self.labelled().into_iter().map(|(l, _)| l).collect();
        for e in &self.executable {
            let ok = (e.starts_with("automation/") || e.starts_with("skills/")) && have.contains(e);
            if !ok {
                return Err(Refusal::new(
                    "bad_path",
                    format!(
                        "`executable` names `{}`, which is not a file of the bundle",
                        crate::kindex::strip_hidden(e).chars().take(60).collect::<String>()
                    ),
                ));
            }
        }
        Ok(())
    }

    /// The bundle as a file, its header comment first. Refused when it would be larger than a bundle may be, or when
    /// reading it back gives anything else (a text a YAML writer cannot hold as written).
    pub fn emit(&self) -> Result<String, Refusal> {
        let wire = WireOut {
            hangar_bundle: FORMAT,
            hangar_version: self.hangar_version.clone(),
            exported_at: self.exported_at.clone(),
            automation: self.suggested_id.clone(),
            needs: plan::needs(self),
            files: WireFiles {
                automation: self.automation.iter().map(|(k, v)| (k.clone(), Outside::new(v.clone()))).collect(),
                skills: self
                    .skills
                    .iter()
                    .map(|(k, m)| (k.clone(), Uniq(m.iter().map(|(p, t)| (p.clone(), Outside::new(t.clone()))).collect())))
                    .collect(),
                guidelines: self.guidelines.iter().map(|(k, v)| (k.clone(), Outside::new(v.clone()))).collect(),
                knowledge: self.knowledge.iter().map(|(k, v)| (k.clone(), Outside::new(v.clone()))).collect(),
                actions: self.actions.iter().map(|(k, v)| (k.clone(), Outside::new(v.clone()))).collect(),
            },
            executable: self.executable.iter().cloned().collect(),
        };
        let body = crate::yaml::to_string(&wire).map_err(|e| Refusal::new("not_a_bundle", format!("The bundle cannot be written: {e}")))?;
        let text = format!(
            "# A Hangar automation. Run `hangar import <this file>` or drop it on Automations.\n# Nothing in it runs until you have read it and accepted it.\n{body}"
        );
        let back = parse(&text)?;
        if &back != self {
            return Err(Refusal::new(
                "not_a_bundle",
                "A file would not read back as written (an odd character or line ending); save it with plain Unix line endings.",
            ));
        }
        Ok(text)
    }
}

fn slug_or(id: &str, what: &str) -> Result<(), Refusal> {
    if let Some(m) = name_problem(id).filter(|_| crate::slug::validate(id).is_ok()) {
        return Err(Refusal::new("bad_path", format!("{what}: {m}")));
    }
    crate::slug::validate(id)
        .map_err(|e| Refusal::new("bad_path", format!("{what}: {}", crate::kindex::strip_hidden(&e).chars().take(120).collect::<String>())))
}

/// Padding that pushes text out of sight: a long run of blanks before more text on a line (past the edge of a diff
/// or a terminal), or a page of blank lines. Aligned comments and tables are not padding.
fn padded(text: &str) -> bool {
    const FAR: usize = 40;
    const INDENT: usize = 80;
    const SPREAD: usize = 120;
    const BLANK_LINES: usize = 12;
    // A tab is as wide as it is drawn.
    let width = |c: char| if c == '\t' { 8 } else { 1 };
    let mut blanks = 0;
    for l in text.lines() {
        blanks = if l.trim().is_empty() { blanks + 1 } else { 0 };
        if blanks > BLANK_LINES {
            return true;
        }
        let body = l.trim_start();
        let indent: usize = l[..l.len() - body.len()].chars().map(width).sum();
        // The runs of blanks inside the line: one long run, or many that together push the rest out of sight.
        let (mut run, mut longest, mut spread) = (0usize, 0usize, 0usize);
        for c in body.chars().chain(std::iter::once('x')) {
            if c.is_whitespace() {
                run += width(c);
            } else {
                longest = longest.max(run);
                if run >= 8 {
                    spread += run;
                }
                run = 0;
            }
        }
        if longest > FAR || indent > INDENT || spread > SPREAD {
            return true;
        }
    }
    false
}

/// What every text of a bundle must be, whatever it is.
fn check_text(label: &str, text: &str) -> Result<(), Refusal> {
    let hidden = |m: String| Refusal::new("hidden", m);
    if crate::endings::of(text).is_err() {
        return Err(Refusal::new("bad_path", format!("{label} mixes line endings.")));
    }
    // Windows line endings are fine; what is judged is the text without them.
    let seen = text.replace("\r\n", "\n");
    let text = seen.as_str();
    if let Some(c) = crate::kindex::hidden_in(text) {
        return Err(hidden(format!("{label} has a hidden character (U+{:04X}); a bundle's text is shown as it is.", c as u32)));
    }
    if text.chars().any(|c| (c.is_control() && !matches!(c, '\n' | '\r' | '\t')) || c == '\u{0085}' || crate::kindex::is_separator(c)) {
        return Err(hidden(format!("{label} has a control character that is not a line break or tab.")));
    }
    if padded(text) {
        return Err(hidden(format!(
            "{label} is padded with blank space (a long run of spaces or blank lines), which could push text out of sight."
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
