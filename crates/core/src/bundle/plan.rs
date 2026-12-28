//! What importing a bundle would do, worked out from the parsed files alone (#89). Nothing here touches a disk or a
//! store; the engine feeds it the home's facts ([`Home`]) and writes what it returns ([`Plan`]).
//!
//! The owner accepts the reach, one tick at a time, the way Change… shows a widening (#83):
//!
//! - [`Tier::Grant`]: what the automation may reach (a host, a program, a folder, a secret, a connector level, a policy
//!   step, an autopilot or send-after entry, a knowledge pack). The reaches come from `change::widening` against a
//!   floor of the same file with all of them cleared, so an import and Change… can never disagree about what widens.
//! - [`Tier::RunsAsYou`]: a program Hangar starts outside any sandbox (an event source, a command executor, a health
//!   check, a Hangar-run tool, a command action, a script that came with the bundle). Each its own tick, off by
//!   default, never covered by a bulk accept.
//!
//! A tick left off narrows the definition: the entry is rewritten without it and the result is checked
//! ([`Prepared::build`]): the written file parses to exactly the narrowed spec, and every reach and program it still
//! holds is ticked. With every tick on, the files are written exactly as bundled.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::Digest as _;

use super::{Bundle, Needs, Refusal};
use crate::change::widening;
use crate::enums::Policy;
use crate::spec::KnowledgeSpec;
use crate::spec::action::{ActionKind, ActionSpec, ActionsFile};
use crate::spec::automation::ExecutorSpec;
use crate::spec::automation::{AutomationSpec, NetworkSpec, ToolSpec, TriggerSpec};
use crate::spec::knowledge::SourceSpec;

/// How a tick is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// A reach the automation would get.
    Grant,
    /// A program Hangar starts as the owner, outside any sandbox: never covered by a bulk accept.
    RunsAsYou,
}

/// What leaving a tick off takes out of the definition.
#[derive(Debug, Clone, PartialEq)]
enum Effect {
    Host(String),
    AnyHost,
    Tool(ToolSpec),
    Path(String),
    Secret(String),
    Connector(String),
    /// A policy step: the action (`None`: the default for every action) held at least at this level.
    Policy(Option<String>, Policy),
    Autopilot(String),
    SendAfter(String),
    Pack(String),
    Health(crate::spec::CheckSpec),
    CommandAction(String),
    /// An action of the bundle that is new to this home: written into `actions.yaml` only when ticked.
    AddAction(String),
    File(String),
    Executor,
    AnalyseAuto,
    EvalsOnChange,
    /// Cannot be left out: the import is refused without it.
    Required(&'static str),
    /// A widening no rule here can take out (never produced today; kept so one can never go unticked).
    Fixed,
}

/// One thing the owner accepts.
#[derive(Debug, Clone, Serialize)]
pub struct Tick {
    pub id: String,
    pub kind: &'static str,
    pub tier: Tier,
    /// In words, for the tick.
    pub words: String,
    /// Whole text the owner sees under it (a command line, a pack's reach, a file).
    pub detail: Vec<String>,
    /// The tick that must be on for this one to mean anything (a send-after needs its action's `approve`).
    pub needs: Vec<String>,
    /// Without it the import is refused: the owner sees why.
    pub required: Option<&'static str>,
    pub note: Option<String>,
    /// Whether a page or a command starts it ticked: a grant that is not earned elsewhere.
    pub on_by_default: bool,
    #[serde(skip)]
    effect: Effect,
}

fn short(parts: &[&str]) -> String {
    let mut h = sha2::Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0]);
    }
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

fn tick(kind: &'static str, tier: Tier, ident: &[&str], words: impl Into<String>, effect: Effect) -> Tick {
    let mut parts = vec![kind];
    parts.extend_from_slice(ident);
    Tick {
        id: format!("{kind}:{}", short(&parts)),
        kind,
        tier,
        words: words.into(),
        detail: Vec::new(),
        needs: Vec::new(),
        required: None,
        note: None,
        on_by_default: tier == Tier::Grant,
        effect,
    }
}

impl Tick {
    fn detail(mut self, d: Vec<String>) -> Tick {
        self.detail = d.into_iter().map(|l| crate::kindex::strip_hidden(&l)).collect();
        self
    }
    fn needing(mut self, id: &str) -> Tick {
        self.needs.push(id.to_string());
        self
    }
    fn required(mut self, why: &'static str) -> Tick {
        self.required = Some(why);
        self
    }
    fn note(mut self, n: &str) -> Tick {
        // What was earned on the other home's runs starts off.
        self.on_by_default = false;
        self.note = Some(n.to_string());
        self
    }
}

const EARNED: &str = "earned on the other home's runs: it arrives unticked";

// ---- what the bundle's files mean ----

/// A bundle's definitions, parsed.
#[derive(Debug)]
pub struct Parsed {
    pub spec: AutomationSpec,
    pub packs: BTreeMap<String, KnowledgeSpec>,
    pub actions: BTreeMap<String, ActionSpec>,
}

fn does_not_load(m: String) -> Refusal {
    Refusal { kind: "does_not_load", message: m }
}

impl Bundle {
    /// The definitions of the bundle, parsed (`check` has already shown they load).
    pub fn parsed(&self) -> Result<Parsed, Refusal> {
        let text = self.automation.get("automation.yaml").ok_or_else(|| does_not_load("The bundle has no automation.yaml.".into()))?;
        let spec = crate::yaml::from_str(text).map_err(|e| does_not_load(format!("automation.yaml: {e}")))?;
        let packs = self
            .knowledge
            .iter()
            .map(|(id, t)| crate::yaml::from_str(t).map(|s| (id.clone(), s)).map_err(|e| does_not_load(format!("knowledge `{id}`: {e}"))))
            .collect::<Result<_, _>>()?;
        let actions = self
            .actions
            .iter()
            .map(|(id, t)| {
                let f: ActionsFile = crate::yaml::from_str(t).map_err(|e| does_not_load(format!("action `{id}`: {e}")))?;
                f.into_iter().next().ok_or_else(|| does_not_load(format!("action `{id}` is empty"))).map(|(_, a)| (id.clone(), a))
            })
            .collect::<Result<_, _>>()?;
        Ok(Parsed { spec, packs, actions })
    }
}

/// Words of an argument list that name a place on a machine.
fn path_like(word: &str) -> bool {
    word.starts_with('/') || word.starts_with('~') || word.contains("/../")
}

/// What the automation needs from the home it lands in, worked out from the files (never from what a bundle declares).
pub fn needs(b: &Bundle) -> Needs {
    let mut n = Needs::default();
    let Ok(p) = b.parsed() else { return n };
    let file = "automation/automation.yaml";
    let mut path =
        |file: &str, at: String, path: &str| n.machine_paths.push(super::MachinePath { file: file.into(), at, path: path.into() });
    for k in p.spec.capabilities.paths.keys() {
        path(file, "capabilities.paths".into(), k);
    }
    for s in &p.spec.capabilities.secrets {
        path(file, "capabilities.secrets".into(), s);
    }
    let argv = |at: &str, argv: &[String], out: &mut dyn FnMut(&str, String, &str)| {
        for w in argv.iter().filter(|w| path_like(w)) {
            out(file, at.to_string(), w);
        }
    };
    if let TriggerSpec::Event { source: crate::spec::automation::EventSourceSpec::Command { command, .. }, .. } = &p.spec.trigger {
        argv("trigger.source.command", command, &mut path);
    }
    if let Some(ExecutorSpec::Command { command }) = &p.spec.executor {
        argv("executor.command", command, &mut path);
    }
    for h in &p.spec.health {
        argv("health", &h.command, &mut path);
    }
    for t in p.spec.capabilities.tools.iter().filter_map(ToolSpec::hangar) {
        for c in &t.commands {
            argv(&format!("capabilities.tools.{}", t.name), &c.args, &mut path);
        }
    }
    for (id, k) in &p.packs {
        for s in &k.sources {
            if let SourceSpec::Git { path: x, .. } | SourceSpec::Dir { path: x } = s {
                path(&format!("knowledge/{id}/knowledge.yaml"), "sources".into(), x);
            }
        }
    }
    for (id, a) in &p.actions {
        if let ActionKind::Command { command, .. } = &a.kind {
            argv(&format!("actions.{id}"), command, &mut path);
        }
    }
    for (c, l) in &p.spec.capabilities.connectors {
        n.connectors.insert(c.clone(), l.to_string());
    }
    for a in p.actions.values() {
        if let ActionKind::Agent { connector, .. } = &a.kind {
            n.connectors.entry(connector.clone()).or_insert_with(|| "action".into());
        }
    }
    for k in p.packs.values() {
        for s in &k.sources {
            if let Some(c) = s.connector() {
                n.connectors.entry(c.to_string()).or_insert_with(|| "read".into());
            }
        }
    }
    let mut keys: BTreeSet<String> = BTreeSet::new();
    for (_, text) in b.labelled() {
        keys.extend(crate::profile::Profile::references(text));
    }
    n.profile = keys.into_iter().collect();
    n.machine_paths.sort_by(|a, b| (&a.file, &a.at, &a.path).cmp(&(&b.file, &b.at, &b.path)));
    n.machine_paths.dedup();
    n
}

// ---- the home ----

/// What the home already has, as raw text, read by the engine without loading anything.
#[derive(Debug, Clone, Default)]
pub struct Home {
    pub root: PathBuf,
    /// Ids an import may not take: loaded automations, folders under `automations/`, ids with history in the store.
    pub taken_ids: BTreeSet<String>,
    /// Global skills: id → path inside the folder → text.
    pub skills: BTreeMap<String, BTreeMap<String, String>>,
    pub guidelines: BTreeMap<String, String>,
    /// Packs: id → `knowledge.yaml` text (`None`: a folder with none).
    pub knowledge: BTreeMap<String, Option<String>>,
    /// `actions.yaml` as it is now; `None` when there is none.
    pub actions: Option<String>,
    /// Links of other automations that point at nothing (`skill:x`, `guideline:x`, `knowledge:x`, `action:x`): what the
    /// import adds under such an id would answer them with text they never chose.
    pub dangling: BTreeSet<String>,
}

/// What to do with a name the home already has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pick {
    /// A skill or guideline: keep the bundle's text as the automation's own local copy.
    Local,
    /// Use the home's.
    Home,
    /// A pack or an action: add the bundle's under a new id (`<id>-2`).
    Rename,
}

/// The owner's answers to the clashes.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Choices {
    #[serde(default)]
    pub skills: BTreeMap<String, Pick>,
    #[serde(default)]
    pub guidelines: BTreeMap<String, Pick>,
    #[serde(default)]
    pub knowledge: BTreeMap<String, Pick>,
    #[serde(default)]
    pub actions: BTreeMap<String, Pick>,
}

/// A name the home has, with text that differs from the bundle's.
#[derive(Debug, Clone, Serialize)]
pub struct Clash {
    /// `skill`, `guideline`, `knowledge` or `action`.
    pub kind: &'static str,
    pub id: String,
    pub default: Pick,
    pub options: Vec<Pick>,
    /// What the pick would make: the id it is added under, for a rename.
    pub renamed: Option<String>,
    /// The home's text against the bundle's (`-` the home's, `+` the bundle's).
    pub diff: Vec<[String; 2]>,
}

/// What happens to one definition of the bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fate {
    /// Written as a new definition of the home.
    New,
    /// The home has the same one: it is linked, nothing is written.
    Same,
    /// Written as the automation's own copy.
    Local,
    /// The home's own is used.
    Home,
}

/// One definition of the bundle and what becomes of it.
#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub kind: &'static str,
    /// The id in the bundle.
    pub id: String,
    /// The id in the home (differs for a rename).
    pub as_id: String,
    pub fate: Fate,
}

fn hidden_in_json(v: &serde_json::Value) -> Option<char> {
    match v {
        serde_json::Value::String(s) => crate::kindex::hidden_in(s)
            .or_else(|| s.chars().find(|c| (c.is_control() && !matches!(c, '\n' | '\t')) || crate::kindex::is_separator(*c))),
        serde_json::Value::Array(a) => a.iter().find_map(hidden_in_json),
        serde_json::Value::Object(m) => {
            m.iter().find_map(|(k, v)| hidden_in_json(&serde_json::Value::String(k.clone())).or_else(|| hidden_in_json(v)))
        }
        _ => None,
    }
}

fn free_id(base: &str, taken: &BTreeSet<String>) -> String {
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|c| !taken.contains(c) && crate::slug::validate(c).is_ok())
        .unwrap_or_else(|| format!("{base}-copy"))
}

fn norm(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn same_files(a: &BTreeMap<String, String>, b: &BTreeMap<String, String>) -> bool {
    a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| norm(w) == norm(v)))
}

// ---- the plan ----

/// Where a file lands: the home's, relative to its root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub text: String,
    pub executable: bool,
}

/// Everything an import writes, worked out, never over anything that exists.
#[derive(Debug, Clone)]
pub struct Plan {
    pub id: String,
    /// New files by path relative to the home's root; each is created, never replaced.
    pub files: BTreeMap<String, Written>,
    /// New folders, parents first, each created and never entered if it exists.
    pub dirs: Vec<String>,
    /// `actions.yaml` as it was and as it becomes, when an action is added.
    pub actions: Option<(Option<String>, String)>,
    /// The packs this import adds: each waits for the owner's Reindex.
    pub new_packs: Vec<String>,
    /// The automation as written.
    pub spec: AutomationSpec,
    /// Ticks left off, and what the file lost for it.
    pub left_out: Vec<String>,
}

impl Plan {
    /// The home as the import would leave it, for `Registry::load_overlay`.
    pub fn overlay(&self) -> BTreeMap<String, Option<String>> {
        let mut o: BTreeMap<String, Option<String>> = self.files.iter().map(|(p, w)| (p.clone(), Some(w.text.clone()))).collect();
        if let Some((_, after)) = &self.actions {
            o.insert(crate::layout::ACTIONS_FILE.to_string(), Some(after.clone()));
        }
        o
    }
}

/// What the owner is shown before accepting anything.
#[derive(Debug, Clone, Serialize)]
pub struct Analysis {
    /// The id the automation would get.
    pub id: String,
    pub ticks: Vec<Tick>,
    pub clashes: Vec<Clash>,
    pub items: Vec<Item>,
    pub needs: Needs,
    /// What the owner should know that is not a tick.
    pub notes: Vec<String>,
}

/// A bundle, a home and the owner's picks, ready to be shown or written.
#[derive(Debug)]
pub struct Prepared<'a> {
    bundle: &'a Bundle,
    home: &'a Home,
    id: String,
    base_text: String,
    /// The automation as the bundle has it, with renames applied.
    spec: AutomationSpec,
    items: Vec<Item>,
    clashes: Vec<Clash>,
    packs: BTreeMap<String, KnowledgeSpec>,
    new_actions: BTreeMap<String, String>,
    action_specs: BTreeMap<String, ActionSpec>,
    notes: Vec<String>,
}

fn rename_mentions(text: &str, renames: &BTreeMap<String, String>) -> String {
    renames.iter().fold(text.to_string(), |t, (old, new)| t.replace(&format!("`{old}`"), &format!("`{new}`")))
}

fn rekey<V>(m: BTreeMap<String, V>, renames: &BTreeMap<String, String>) -> BTreeMap<String, V> {
    m.into_iter().map(|(k, v)| (renames.get(&k).cloned().unwrap_or(k), v)).collect()
}

impl<'a> Prepared<'a> {
    /// Check the bundle against the home, taking the owner's picks for every clash (defaults where there is none).
    pub fn new(bundle: &'a Bundle, home: &'a Home, id: &str, choices: &Choices) -> Result<Prepared<'a>, Refusal> {
        bundle.check()?;
        crate::slug::validate(id).map_err(|e| Refusal { kind: "bad_path", message: e })?;
        if home.taken_ids.contains(id) {
            return Err(Refusal {
                kind: "name_taken",
                message: format!("`{id}` is already used here (an automation, or a past one's records); choose another name."),
            });
        }
        let parsed = bundle.parsed()?;
        // A YAML escape can spell a character the raw text does not show; what the owner reads is the parsed value.
        let values = [serde_json::to_value(&parsed.spec), serde_json::to_value(&parsed.packs), serde_json::to_value(&parsed.actions)];
        for v in values.into_iter().flatten() {
            if let Some(c) = hidden_in_json(&v) {
                return Err(Refusal {
                    kind: "hidden",
                    message: format!(
                        "a definition holds a hidden character (U+{:04X}) once its YAML is read; a bundle's text is shown as it is.",
                        c as u32
                    ),
                });
            }
        }
        let mut items = Vec::new();
        let mut clashes = Vec::new();
        let mut notes = Vec::new();
        let bad_pick =
            |kind: &str, id: &str| Refusal { kind: "bad_choice", message: format!("That is not a choice for the {kind} `{id}`.") };
        for kind in ["skills", "guidelines", "knowledge", "actions"] {
            let names: Vec<&String> = match kind {
                "skills" => choices.skills.keys().collect(),
                "guidelines" => choices.guidelines.keys().collect(),
                "knowledge" => choices.knowledge.keys().collect(),
                _ => choices.actions.keys().collect(),
            };
            let have = |n: &String| match kind {
                "skills" => bundle.skills.contains_key(n),
                "guidelines" => bundle.guidelines.contains_key(n),
                "knowledge" => bundle.knowledge.contains_key(n),
                _ => bundle.actions.contains_key(n),
            };
            if let Some(n) = names.into_iter().find(|n| !have(n)) {
                return Err(bad_pick(kind, n));
            }
        }

        // Ids a rename may not take: the home's, the bundle's, and the ones chosen so far.
        let mut taken_packs: BTreeSet<String> = home.knowledge.keys().chain(bundle.knowledge.keys()).cloned().collect();
        let mut taken_actions: BTreeSet<String> = bundle.actions.keys().cloned().collect();
        let home_actions: ActionsFile = match &home.actions {
            Some(t) => crate::yaml::from_str::<Option<ActionsFile>>(t)
                .map_err(|e| Refusal { kind: "home", message: format!("This home's actions.yaml does not load ({e}); fix it first.") })?
                .unwrap_or_default(),
            None => ActionsFile::new(),
        };
        taken_actions.extend(home_actions.keys().cloned());

        // Global skills and guidelines.
        let own_skills: BTreeSet<&str> = bundle.automation.keys().filter_map(|p| p.strip_prefix("skills/")?.split('/').next()).collect();
        for (sid, files) in &bundle.skills {
            let pick = choices.skills.get(sid).copied();
            if pick == Some(Pick::Rename) {
                return Err(bad_pick("skill", sid));
            }
            match home.skills.get(sid) {
                None => {
                    // Another automation's dangling link would be answered with this text: it stays the automation's own.
                    let dangling = home.dangling.contains(&format!("skill:{sid}"));
                    if dangling {
                        notes.push(format!(
                            "Another automation links a skill `{sid}` this home lacks: the bundle's copy is kept as this automation's own."
                        ));
                    }
                    items.push(Item {
                        kind: "skill",
                        id: sid.clone(),
                        as_id: sid.clone(),
                        fate: if dangling { Fate::Local } else { Fate::New },
                    });
                }
                Some(h) if same_files(h, files) => {
                    items.push(Item { kind: "skill", id: sid.clone(), as_id: sid.clone(), fate: Fate::Same })
                }
                Some(h) => {
                    let pick = pick.unwrap_or(Pick::Local);
                    if own_skills.contains(sid.as_str()) {
                        notes.push(format!("The skill `{sid}` is also the automation's own, which is used."));
                    }
                    clashes.push(Clash {
                        kind: "skill",
                        id: sid.clone(),
                        default: Pick::Local,
                        options: vec![Pick::Local, Pick::Home],
                        renamed: None,
                        diff: crate::change::file_diff("SKILL.md", h.get("SKILL.md").map(String::as_str), &files["SKILL.md"]),
                    });
                    items.push(Item {
                        kind: "skill",
                        id: sid.clone(),
                        as_id: sid.clone(),
                        fate: if pick == Pick::Home { Fate::Home } else { Fate::Local },
                    });
                }
            }
        }
        let own_guidelines: BTreeSet<&str> =
            bundle.automation.keys().filter_map(|p| p.strip_prefix("guidelines/")?.strip_suffix(".md")).collect();
        for (gid, text) in &bundle.guidelines {
            let pick = choices.guidelines.get(gid).copied();
            if pick == Some(Pick::Rename) {
                return Err(bad_pick("guideline", gid));
            }
            match home.guidelines.get(gid) {
                None => {
                    let dangling = home.dangling.contains(&format!("guideline:{gid}"));
                    if dangling {
                        notes.push(format!("Another automation links a guideline `{gid}` this home lacks: the bundle's copy is kept as this automation's own."));
                    }
                    items.push(Item {
                        kind: "guideline",
                        id: gid.clone(),
                        as_id: gid.clone(),
                        fate: if dangling { Fate::Local } else { Fate::New },
                    });
                }
                Some(h) if norm(h) == norm(text) => {
                    items.push(Item { kind: "guideline", id: gid.clone(), as_id: gid.clone(), fate: Fate::Same })
                }
                Some(h) => {
                    let pick = pick.unwrap_or(Pick::Local);
                    if own_guidelines.contains(gid.as_str()) {
                        notes.push(format!("The guideline `{gid}` is also the automation's own, which is used."));
                    }
                    clashes.push(Clash {
                        kind: "guideline",
                        id: gid.clone(),
                        default: Pick::Local,
                        options: vec![Pick::Local, Pick::Home],
                        renamed: None,
                        diff: crate::change::file_diff(&format!("{gid}.md"), Some(h), text),
                    });
                    items.push(Item {
                        kind: "guideline",
                        id: gid.clone(),
                        as_id: gid.clone(),
                        fate: if pick == Pick::Home { Fate::Home } else { Fate::Local },
                    });
                }
            }
        }

        // Knowledge packs.
        let mut pack_renames = BTreeMap::new();
        let mut packs = BTreeMap::new();
        for (kid, text) in &bundle.knowledge {
            let spec = &parsed.packs[kid];
            let pick = choices.knowledge.get(kid).copied();
            if pick == Some(Pick::Local) {
                return Err(bad_pick("knowledge pack", kid));
            }
            let mut push = |as_id: String, fate: Fate| {
                items.push(Item { kind: "knowledge", id: kid.clone(), as_id, fate });
            };
            match home.knowledge.get(kid) {
                None => {
                    if home.dangling.contains(&format!("knowledge:{kid}")) {
                        return Err(Refusal {
                            kind: "dangling",
                            message: format!(
                                "Another automation links the knowledge pack `{kid}`, which this home lacks: adding it would answer that link with this bundle's pack. Fix that link first."
                            ),
                        });
                    }
                    packs.insert(kid.clone(), spec.clone());
                    push(kid.clone(), Fate::New);
                }
                Some(h) if h.as_deref().and_then(|t| crate::yaml::from_str::<KnowledgeSpec>(t).ok()).as_ref() == Some(spec) => {
                    push(kid.clone(), Fate::Same);
                }
                Some(h) => {
                    let renamed = free_id(kid, &taken_packs);
                    clashes.push(Clash {
                        kind: "knowledge",
                        id: kid.clone(),
                        default: Pick::Home,
                        options: vec![Pick::Home, Pick::Rename],
                        renamed: Some(renamed.clone()),
                        diff: crate::change::file_diff("knowledge.yaml", h.as_deref(), text),
                    });
                    if pick == Some(Pick::Rename) {
                        taken_packs.insert(renamed.clone());
                        pack_renames.insert(kid.clone(), renamed.clone());
                        packs.insert(renamed.clone(), spec.clone());
                        push(renamed, Fate::New);
                    } else {
                        push(kid.clone(), Fate::Home);
                    }
                }
            }
        }

        // Actions.
        let mut action_renames = BTreeMap::new();
        let mut new_actions = BTreeMap::new();
        let mut action_specs = BTreeMap::new();
        for (aid, text) in &bundle.actions {
            let spec = &parsed.actions[aid];
            let pick = choices.actions.get(aid).copied();
            if pick == Some(Pick::Local) {
                return Err(bad_pick("action", aid));
            }
            let mut push = |as_id: String, fate: Fate| {
                items.push(Item { kind: "action", id: aid.clone(), as_id, fate });
            };
            match home_actions.get(aid) {
                None => {
                    if home.dangling.contains(&format!("action:{aid}")) {
                        return Err(Refusal {
                            kind: "dangling",
                            message: format!(
                                "Another automation names the action `{aid}`, which this home lacks: adding it would answer that with this bundle's action. Fix that link first."
                            ),
                        });
                    }
                    new_actions.insert(aid.clone(), text.clone());
                    action_specs.insert(aid.clone(), spec.clone());
                    push(aid.clone(), Fate::New);
                }
                Some(h) if h == spec => push(aid.clone(), Fate::Same),
                Some(_) => {
                    let renamed = free_id(aid, &taken_actions);
                    let before = home.actions.as_deref().and_then(|t| crate::tag_edit::top_entry(t, aid));
                    clashes.push(Clash {
                        kind: "action",
                        id: aid.clone(),
                        default: Pick::Home,
                        options: vec![Pick::Home, Pick::Rename],
                        renamed: Some(renamed.clone()),
                        diff: crate::change::file_diff("actions.yaml", before.as_deref(), text),
                    });
                    if pick == Some(Pick::Rename) {
                        taken_actions.insert(renamed.clone());
                        // The entry is written again under its new id, from what it parses to.
                        let entry = crate::yaml::to_string(&BTreeMap::from([(renamed.clone(), spec)]))
                            .map_err(|e| does_not_load(format!("action `{aid}`: {e}")))?;
                        new_actions.insert(renamed.clone(), entry);
                        action_specs.insert(renamed.clone(), spec.clone());
                        action_renames.insert(aid.clone(), renamed.clone());
                        push(renamed, Fate::New);
                    } else {
                        push(aid.clone(), Fate::Home);
                    }
                }
            }
        }

        // The automation, with the renames carried into what names them.
        let original = &bundle.automation["automation.yaml"];
        let base_text = rename_mentions(original, &action_renames);
        let mut spec: AutomationSpec = crate::yaml::from_str(&base_text).map_err(|e| does_not_load(format!("automation.yaml: {e}")))?;
        spec.knowledge = spec.knowledge.into_iter().map(|k| pack_renames.get(&k).cloned().unwrap_or(k)).collect();
        spec.permissions.actions = rekey(spec.permissions.actions, &action_renames);
        spec.autopilot = rekey(spec.autopilot, &action_renames);
        spec.send_after = rekey(spec.send_after, &action_renames);
        if let Some(from) = action_renames.keys().next() {
            let to = &action_renames[from];
            notes.push(format!("`{from}` is added as `{to}`: the automation uses that one."));
        }
        Ok(Prepared { bundle, home, id: id.to_string(), base_text, spec, items, clashes, packs, new_actions, action_specs, notes })
    }
}

// ---- the ticks ----

fn quote_args(args: &[String]) -> String {
    args.iter()
        .map(|a| if a.is_empty() || a.contains(char::is_whitespace) { crate::yaml::quote(a) } else { a.clone() })
        .collect::<Vec<_>>()
        .join(" ")
}

fn level_words(p: Policy) -> &'static str {
    match p {
        Policy::Auto => "and goes without waiting for you (auto)",
        Policy::Approve => "may be drafted; it waits for you",
        Policy::Never => "never",
    }
}

/// The floor of a spec: the same file with every reach cleared.
fn floor(spec: &AutomationSpec) -> AutomationSpec {
    let mut f = spec.clone();
    f.capabilities = Default::default();
    f.permissions = crate::spec::automation::PermissionsSpec { default: Policy::Never, actions: BTreeMap::new() };
    f.autopilot.clear();
    f.send_after.clear();
    f
}

fn hangar_tool_detail(t: &crate::hangar_tool::HangarTool) -> Vec<String> {
    let mut d = vec![format!("program: {}", t.name)];
    if !t.env.is_empty() {
        d.push(format!("gets these variables from Hangar's environment: {}", t.env.join(", ")));
    }
    if t.reviewed {
        d.push("marked `reviewed: true` by its author".into());
    }
    for c in &t.commands {
        d.push(format!("{}: {} {}", c.id, t.name, quote_args(&c.args)));
        if !c.params.is_empty() {
            d.push(format!("  what it may be given: {}", serde_json::to_string(&c.params).unwrap_or_default()));
        }
    }
    d
}

/// One line saying what a value holds, as written.
fn json_lines<T: Serialize>(what: &str, v: &T) -> Vec<String> {
    vec![format!("{what}: {}", serde_json::to_string(v).unwrap_or_default())]
}

/// The ticks a spec alone asks for: its reaches and the programs it has Hangar run.
fn spec_ticks(spec: &AutomationSpec) -> Vec<Tick> {
    let floor = floor(spec);
    let mut out = Vec::new();
    for w in widening(&floor, spec) {
        let words = w.words.clone();
        let ident = [w.ctx.as_str(), w.value.as_str(), w.words.as_str()];
        let t = match w.kind {
            "host" if w.value == "any" => tick("host", Tier::Grant, &ident, words, Effect::AnyHost),
            "host" => tick("host", Tier::Grant, &ident, words, Effect::Host(w.value.clone())),
            "program" => {
                let same = |t: &&ToolSpec| format!("{} {}", t.name(), t.allow().join(" ")).trim() == w.value;
                // A plain grant of the same name next to a Hangar-run tool is still a grant of its own.
                match spec.capabilities.tools.iter().filter(same).find(|t| t.hangar().is_none()) {
                    Some(t) => {
                        let how =
                            if t.allow().is_empty() { "any subcommand".to_string() } else { format!("only: {}", t.allow().join(", ")) };
                        tick("program", Tier::Grant, &ident, format!("let it run {} ({how})", t.name()), Effect::Tool(t.clone()))
                    }
                    // A Hangar-run tool is one tick: that it runs as the owner (below).
                    None if spec.capabilities.tools.iter().filter(same).any(|t| t.hangar().is_some()) => continue,
                    None => tick("program", Tier::Grant, &ident, words, Effect::Fixed),
                }
            }
            "path" => tick("path", Tier::Grant, &ident, words, Effect::Path(w.value.clone())),
            "secret" => tick("secret", Tier::Grant, &ident, words, Effect::Secret(w.value.clone())),
            "connector" => tick("connector", Tier::Grant, &ident, words, Effect::Connector(w.ctx.clone())),
            // The policy ladder is built below, one step at a time.
            "policy" => continue,
            "autopilot" => tick("autopilot", Tier::Grant, &ident, words, Effect::Autopilot(w.ctx.clone()))
                .note(EARNED)
                .detail(spec.autopilot.get(&w.ctx).map(|a| json_lines(&format!("autopilot of {}", w.ctx), a)).unwrap_or_default()),
            "send_after" => tick("send_after", Tier::Grant, &ident, words, Effect::SendAfter(w.ctx.clone()))
                .note(EARNED)
                .detail(spec.send_after.get(&w.ctx).map(|a| json_lines(&format!("send-after of {}", w.ctx), a)).unwrap_or_default()),
            kind => tick(if kind == "contract" { "contract" } else { "setting" }, Tier::Grant, &ident, words, Effect::Fixed),
        };
        out.push(t);
    }
    // What is neither a reach nor wording, but changes what Hangar does by itself or which tool runs it.
    if let Some(e) = &spec.executor
        && !matches!(e, ExecutorSpec::Command { .. })
    {
        let mut d = vec![format!("tool: {}", e.kind())];
        d.extend(e.model().map(|m| format!("model: {m}")));
        d.extend(e.effort().map(|m| format!("effort: {m}")));
        d.extend(e.max_budget_usd().map(|m| format!("cost cap per run: ${m}")));
        if e.agent() != Some(crate::enums::Agent::Claude) {
            d.push("this tool cannot limit which programs run (see the AI tools in the docs)".into());
        }
        out.push(tick("executor", Tier::Grant, &[&d.join("|")], format!("run it on {}", e.kind()), Effect::Executor).detail(d));
    }
    if !spec.analyse.auto.is_null() {
        out.push(
            tick(
                "setting",
                Tier::Grant,
                &["analyse.auto"],
                "let Hangar apply its own low-risk guideline rules once its evals pass",
                Effect::AnalyseAuto,
            )
            .note("it acts on its own: it arrives unticked"),
        );
    }
    if spec.evals == crate::spec::automation::EvalsMode::OnChange {
        out.push(
            tick(
                "setting",
                Tier::Grant,
                &["evals"],
                "run its evals by themselves after each change to what its runs see",
                Effect::EvalsOnChange,
            )
            .note("it runs the AI tool on its own: it arrives unticked"),
        );
    }
    // Policies: each action, then the default for the rest, one step at a time (drafted, then goes alone).
    let mut subjects: Vec<(Option<String>, Policy)> = spec.permissions.actions.iter().map(|(a, p)| (Some(a.clone()), *p)).collect();
    subjects.push((None, spec.permissions.default));
    let mut approve_of: BTreeMap<Option<String>, String> = BTreeMap::new();
    for (subject, level) in subjects {
        if level == Policy::Never {
            continue;
        }
        let name = subject.clone().unwrap_or_else(|| "default".into());
        let who = subject.as_deref().map_or_else(|| "an action not listed here".to_string(), |a| format!("`{a}`"));
        let approve = tick(
            "policy",
            Tier::Grant,
            &[&name, "approve"],
            format!("{who} {}", level_words(Policy::Approve)),
            Effect::Policy(subject.clone(), Policy::Approve),
        );
        approve_of.insert(subject.clone(), approve.id.clone());
        let approve_id = approve.id.clone();
        out.push(approve);
        if level == Policy::Auto {
            out.push(
                tick(
                    "policy",
                    Tier::Grant,
                    &[&name, "auto"],
                    format!("{who} {}", level_words(Policy::Auto)),
                    Effect::Policy(subject, Policy::Auto),
                )
                .needing(&approve_id)
                .note(EARNED),
            );
        }
    }
    // A send-after or an autopilot belongs to an action that is drafted at all: without that step it means nothing.
    for t in out.iter_mut().filter(|t| matches!(t.kind, "send_after" | "autopilot")) {
        if let Effect::SendAfter(a) | Effect::Autopilot(a) = &t.effect
            && let Some(id) = approve_of.get(&Some(a.clone())).or_else(|| approve_of.get(&None))
        {
            t.needs.push(id.clone());
        }
    }
    // Programs Hangar runs as the owner.
    if let TriggerSpec::Event { source: crate::spec::automation::EventSourceSpec::Command { command, interval_secs }, .. } = &spec.trigger {
        let line = quote_args(command);
        out.push(
            tick(
                "runs",
                Tier::RunsAsYou,
                &["source", &line],
                "an event source: a program Hangar runs every poll, as you",
                Effect::Required("its event source"),
            )
            .detail(vec![line, format!("every {interval_secs} s")])
            .required("it is how this automation is started; without it Hangar cannot import it"),
        );
    }
    if let Some(ExecutorSpec::Command { command }) = &spec.executor {
        let line = quote_args(command);
        out.push(
            tick(
                "runs",
                Tier::RunsAsYou,
                &["executor", &line],
                "its executor: a program Hangar runs for every run, as you",
                Effect::Required("its executor"),
            )
            .detail(vec![line])
            .required("it is what carries out every run; without it Hangar cannot import it"),
        );
    }
    for h in &spec.health {
        let line = quote_args(&h.command);
        out.push(
            tick(
                "runs",
                Tier::RunsAsYou,
                &["health", &h.name, &line],
                format!("health check `{}`: runs as you as soon as it is imported, and at every health check", h.name),
                Effect::Health(h.clone()),
            )
            .detail(vec![line]),
        );
    }
    for t in spec.capabilities.tools.iter().filter_map(ToolSpec::hangar) {
        let detail = hangar_tool_detail(t);
        out.push(
            tick(
                "runs",
                Tier::RunsAsYou,
                &["tool", &detail.join("\n")],
                format!("`{}`: a program Hangar runs for it, as you", t.name),
                Effect::Tool(ToolSpec::Hangar(t.clone())),
            )
            .detail(detail),
        );
    }
    out
}

fn pack_reach(id: &str, k: &KnowledgeSpec, home: &Path) -> Vec<String> {
    let mut d = Vec::new();
    for s in &k.sources {
        let line = match s {
            SourceSpec::Git { path, pull, .. } if *pull => {
                format!("reads the folder {path} and runs `git pull --ff-only` in it on each refresh")
            }
            SourceSpec::Git { path, .. } | SourceSpec::Dir { path } => {
                let inside = crate::paths::within(&crate::paths::resolve(path, home), home);
                let access = if k.access.paths() { "reads the folder" } else { "indexes the folder" };
                format!("{access} {path}{}", if inside { " (inside this Hangar home)" } else { "" })
            }
            SourceSpec::Url { url } => match crate::kindex::public_url(url) {
                Ok(host) => format!("fetches {url} (host {host})"),
                Err(_) => format!("names the page {url}"),
            },
            other => format!("reads {}", other.label()),
        };
        d.push(line);
    }
    if let Some(r) = &k.refresh {
        d.push(format!("pulls its sources on a schedule ({r})"));
    }
    if let Some(derive) = &k.derive {
        d.push(format!("spends the AI tool's budget on derived values, up to ${} a month", derive.max_usd_per_month));
    }
    d.push(format!("served to runs at trust {}", k.served_trust()));
    d.push(format!("`{id}` waits for your Reindex before anything is indexed or fetched"));
    d
}

impl Prepared<'_> {
    /// Every tick this import asks for.
    pub fn ticks(&self) -> Vec<Tick> {
        let mut out = spec_ticks(&self.spec);
        // What an action a policy tick lets through is, in its own words, where the owner decides: the bundle's action
        // when it is new here, the home's own when the home already has it.
        let home_actions: ActionsFile =
            self.home.actions.as_deref().and_then(|t| crate::yaml::from_str::<Option<ActionsFile>>(t).ok().flatten()).unwrap_or_default();
        let describe = |spec: &ActionSpec, whose: &str| -> Vec<String> {
            let mut d = vec![format!("action: {} ({whose})", spec.name)];
            d.push(format!("what it does: {}", serde_json::to_string(&spec.kind).unwrap_or_default()));
            if let Some(c) = &spec.contract {
                d.push(format!("its limits: {}", serde_json::to_string(c).unwrap_or_default()));
            }
            d.into_iter().map(|l| crate::kindex::strip_hidden(&l)).collect()
        };
        for t in out.iter_mut() {
            match &t.effect {
                Effect::Policy(Some(a), _) | Effect::Autopilot(a) | Effect::SendAfter(a) => {
                    let shown = if let Some(spec) = self.action_specs.get(a) {
                        describe(spec, "from the bundle")
                    } else if let Some(spec) = home_actions.get(a) {
                        describe(spec, "this home's own")
                    } else {
                        Vec::new()
                    };
                    for l in shown {
                        if !t.detail.contains(&l) {
                            t.detail.push(l);
                        }
                    }
                }
                Effect::Policy(None, Policy::Approve) => {
                    // Which actions the default reaches: every one the automation does not list.
                    let covered: Vec<String> = home_actions
                        .keys()
                        .chain(self.action_specs.keys())
                        .filter(|k| !self.spec.permissions.actions.contains_key(*k))
                        .cloned()
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    t.detail = vec![if covered.is_empty() {
                        "no action of this home or of the bundle is left to the default".to_string()
                    } else {
                        format!("covers: {}", covered.join(", "))
                    }];
                }
                _ => {}
            }
        }
        // Knowledge packs: linking one gives the automation's runs its reach.
        let home_known: BTreeMap<&str, ()> = self.home.knowledge.keys().map(|k| (k.as_str(), ())).collect();
        for kid in &self.spec.knowledge {
            let spec = self.packs.get(kid).cloned().or_else(|| {
                self.home.knowledge.get(kid).and_then(|t| t.as_deref()).and_then(|t| crate::yaml::from_str::<KnowledgeSpec>(t).ok())
            });
            let new = self.packs.contains_key(kid);
            let mut d = spec.as_ref().map(|s| pack_reach(kid, s, &self.home.root)).unwrap_or_default();
            if !new {
                d.retain(|l| !l.contains("waits for your Reindex"));
            }
            let words = format!(
                "link the knowledge pack `{kid}`{}",
                if new {
                    " (new here)"
                } else if home_known.contains_key(kid.as_str()) {
                    " (this home's own)"
                } else {
                    ""
                }
            );
            out.push(tick("pack", Tier::Grant, &[kid, &d.join("\n")], words, Effect::Pack(kid.clone())).detail(d));
        }
        // Every action this import adds is the home's from then on: other automations whose default is `approve` are
        // offered it. It has its own tick, off until the owner reads what it does.
        for (aid, a) in self.action_specs.iter().filter(|(aid, _)| self.bundle_uses(aid)) {
            let mut t = tick(
                "action",
                Tier::Grant,
                &["add", aid],
                format!("add the action `{aid}` to your home; automations whose default is approve are offered it"),
                Effect::AddAction(aid.clone()),
            )
            .detail(describe(a, "from the bundle"));
            t.on_by_default = false;
            out.push(t);
        }
        // Command actions this import adds.
        for (aid, a) in &self.action_specs {
            if let ActionKind::Command { command, .. } = &a.kind {
                let line = quote_args(command);
                out.push(
                    tick(
                        "runs",
                        Tier::RunsAsYou,
                        &["action", aid, &line],
                        format!("the action `{aid}`: a program Hangar runs when a draft is approved, as you"),
                        Effect::CommandAction(aid.clone()),
                    )
                    .detail(vec![line]),
                );
            }
        }
        // Files that came with the bundle and are not definitions.
        for (label, text) in self.other_files() {
            let lines = text.lines().count();
            let mut shown: Vec<String> = text.lines().take(200).map(str::to_string).collect();
            if lines > 200 {
                shown.push(format!("... and {} more lines", lines - 200));
            }
            out.push(
                tick(
                    "runs",
                    Tier::RunsAsYou,
                    &["file", &label],
                    format!("the file `{label}` ({lines} lines): it may be run, as you"),
                    Effect::File(label.clone()),
                )
                .detail(shown),
            );
        }
        out.sort_by_key(|t| (t.tier == Tier::RunsAsYou, t.kind, t.id.clone()));
        out
    }

    /// Whether the automation as the bundle wrote it may use an action: a policy above `never`, an autopilot or a
    /// send-after. Only such an action is offered for adding to the home.
    fn bundle_uses(&self, aid: &str) -> bool {
        let p = &self.spec.permissions;
        p.actions.get(aid).copied().unwrap_or(p.default) != Policy::Never
            || self.spec.autopilot.contains_key(aid)
            || self.spec.send_after.contains_key(aid)
    }

    /// Whether a command of the automation names this file (`sh run.txt`, `./poll.sh`): its text is what runs.
    fn named_in_a_command(&self, label: &str) -> bool {
        // A file of the automation's folder is named by its path in it; a global skill's by its path in the home or in
        // the skill's own folder (`skills/verify/scripts/check.sh`, `scripts/check.sh`).
        let paths: Vec<&str> = if let Some(p) = label.strip_prefix("automation/") {
            vec![p]
        } else if let Some(rest) = label.strip_prefix("skills/") {
            vec![label, rest.split_once('/').map_or(rest, |(_, r)| r)]
        } else {
            return false;
        };
        let mut argv: Vec<&String> = Vec::new();
        if let TriggerSpec::Event { source: crate::spec::automation::EventSourceSpec::Command { command, .. }, .. } = &self.spec.trigger {
            argv.extend(command);
        }
        if let Some(ExecutorSpec::Command { command }) = &self.spec.executor {
            argv.extend(command);
        }
        argv.extend(self.spec.health.iter().flat_map(|h| &h.command));
        for t in self.spec.capabilities.tools.iter().filter_map(ToolSpec::hangar) {
            argv.extend(t.commands.iter().flat_map(|c| &c.args));
        }
        for a in self.action_specs.values() {
            if let ActionKind::Command { command, .. } = &a.kind {
                argv.extend(command);
            }
        }
        argv.into_iter().any(|w| paths.iter().any(|p| w.contains(p)))
    }

    /// The files of the bundle that are not definitions and may be run: scripts, anything executable, anything else
    /// that is not plain data. `label` is the bundle's name for the file; the text is as bundled.
    fn other_files(&self) -> Vec<(String, &str)> {
        let runbook = self.spec.runbook.as_deref();
        self.bundle
            .labelled()
            .into_iter()
            .filter(|(label, _)| {
                let inside = |prefix: &str, rest: &str| label.strip_prefix(prefix).is_some_and(|p| p == rest);
                let defs = label.ends_with("/SKILL.md")
                    || label.starts_with("guidelines/")
                    || label.starts_with("knowledge/")
                    || label.starts_with("actions/")
                    || label == "automation/automation.yaml"
                    || runbook.is_some_and(|r| inside("automation/", r));
                let local_guideline = label.starts_with("automation/guidelines/") && label.ends_with(".md");
                let text = label_text(self.bundle, label);
                // A file that can run is a program whatever it is called: the runbook, a skill, a guideline.
                let runs = (self.bundle.executable.contains(label) && !is_core_definition(label))
                    || text.starts_with("#!")
                    || self.named_in_a_command(label);
                runs || !(defs || local_guideline || is_plain_data(label, text, false))
            })
            .collect()
    }
}

/// Files that Hangar reads as definitions and never runs, whatever their mode says.
fn is_core_definition(label: &str) -> bool {
    label == "automation/automation.yaml"
        || label.ends_with("/SKILL.md")
        || label.starts_with("guidelines/")
        || label.starts_with("knowledge/")
        || label.starts_with("actions/")
        || (label.starts_with("automation/guidelines/") && label.ends_with(".md"))
}

fn label_text<'a>(b: &'a Bundle, label: &str) -> &'a str {
    b.labelled().into_iter().find(|(l, _)| l == label).map_or("", |(_, t)| t)
}

/// A file that is data: a known text extension, no script header, not marked executable.
fn is_plain_data(label: &str, text: &str, executable: bool) -> bool {
    const DATA: &[&str] = &["md", "txt", "json", "yaml", "yml", "csv", "toml"];
    let ext = label.rsplit('.').next().filter(|e| *e != label).map(str::to_ascii_lowercase);
    !executable && !text.starts_with("#!") && ext.is_some_and(|e| DATA.contains(&e.as_str()))
}

impl<'a> Prepared<'a> {
    /// What the owner is shown.
    pub fn analysis(&self) -> Analysis {
        Analysis {
            id: self.id.clone(),
            ticks: self.ticks(),
            clashes: self.clashes.clone(),
            items: self.items.clone(),
            needs: needs(self.bundle),
            notes: self.notes.clone(),
        }
    }
}

// ---- narrowing and writing ----

/// The spec with what the unticked ticks stand for taken out.
fn narrow(spec: &AutomationSpec, ticks: &[Tick], ticked: &BTreeSet<String>) -> AutomationSpec {
    let mut s = spec.clone();
    let off: Vec<&Tick> = ticks.iter().filter(|t| !ticked.contains(&t.id)).collect();
    let drop_action = |s: &mut AutomationSpec, a: &str| {
        // An explicit `never`, not a missing entry: the action is not here, and the default must not say otherwise.
        s.permissions.actions.insert(a.to_string(), Policy::Never);
        s.autopilot.remove(a);
        s.send_after.remove(a);
    };
    // Policy steps: the highest step left on, or `never`.
    let mut cap: BTreeMap<Option<String>, Policy> = BTreeMap::new();
    for t in ticks {
        if let Effect::Policy(subject, level) = &t.effect {
            let on = ticked.contains(&t.id);
            let e = cap.entry(subject.clone()).or_insert(Policy::Never);
            if on && (*level == Policy::Auto || *e == Policy::Never) {
                *e = *level;
            }
        }
    }
    for (subject, level) in cap {
        match subject {
            None => s.permissions.default = level,
            Some(a) => {
                s.permissions.actions.insert(a, level);
            }
        }
    }
    for t in off {
        match &t.effect {
            Effect::Host(h) => {
                if let NetworkSpec::Hosts(v) = &mut s.capabilities.network {
                    v.retain(|x| x != h);
                }
            }
            Effect::AnyHost => s.capabilities.network = NetworkSpec::Hosts(Vec::new()),
            Effect::Tool(tool) => s.capabilities.tools.retain(|x| x != tool),
            Effect::Path(p) => {
                s.capabilities.paths.remove(p);
            }
            Effect::Secret(p) => s.capabilities.secrets.retain(|x| x != p),
            Effect::Connector(c) => {
                s.capabilities.connectors.remove(c);
            }
            Effect::Autopilot(a) => {
                s.autopilot.remove(a);
            }
            Effect::SendAfter(a) => {
                s.send_after.remove(a);
            }
            Effect::Pack(k) => s.knowledge.retain(|x| x != k),
            Effect::Health(h) => s.health.retain(|x| x != h),
            Effect::CommandAction(a) | Effect::AddAction(a) => drop_action(&mut s, a),
            Effect::Executor => s.executor = None,
            Effect::AnalyseAuto => s.analyse.auto = serde_json::Value::Null,
            Effect::EvalsOnChange => s.evals = crate::spec::automation::EvalsMode::Manual,
            Effect::Policy(..) | Effect::File(_) | Effect::Required(_) | Effect::Fixed => {}
        }
    }
    s
}

/// The `key:` entry for `value`, or none when it is the empty default.
fn entry_of<T: Serialize + PartialEq + Default>(key: &str, value: &T) -> Result<Option<String>, Refusal> {
    if *value == T::default() {
        return Ok(None);
    }
    let text = crate::yaml::to_string(&BTreeMap::from([(key, value)]))
        .map_err(|e| Refusal { kind: "does_not_load", message: format!("`{key}` cannot be written: {e}") })?;
    Ok(Some(text.trim_end().to_string()))
}

/// `text` with the top-level groups of `from` that differ in `to` rewritten, and nothing else touched.
fn rewrite(text: &str, from: &AutomationSpec, to: &AutomationSpec) -> Result<String, Refusal> {
    let (lf, shape) =
        crate::endings::split(text).map_err(|m| Refusal { kind: "does_not_load", message: format!("automation.yaml {m}") })?;
    let mut out = lf;
    // After which entry a new one goes when the file has none.
    const AFTER: &[&str] = &["capabilities", "knowledge", "guidelines", "skills", "executor", "trigger", "name"];
    macro_rules! group {
        ($key:literal, $field:expr, $other:expr) => {
            if $field != $other {
                out = crate::tag_edit::set_top_entry(&out, $key, entry_of($key, &$other)?.as_deref(), AFTER);
            }
        };
    }
    group!("capabilities", from.capabilities, to.capabilities);
    group!("permissions", from.permissions, to.permissions);
    group!("autopilot", from.autopilot, to.autopilot);
    group!("send_after", from.send_after, to.send_after);
    group!("health", from.health, to.health);
    group!("knowledge", from.knowledge, to.knowledge);
    group!("executor", from.executor, to.executor);
    group!("analyse", from.analyse, to.analyse);
    group!("evals", from.evals, to.evals);
    crate::endings::restore(&out, shape).map_err(|m| Refusal { kind: "does_not_load", message: m })
}

impl Prepared<'_> {
    /// The id the automation is written under.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The files to write for the owner's ticks. Refused when a tick is not one of this import's, a tick it needs is
    /// off, a required one is off, or the narrowed file would not read back as exactly what was meant.
    pub fn build(&self, ticked: &BTreeSet<String>) -> Result<Plan, Refusal> {
        let ticks = self.ticks();
        let known: BTreeSet<&str> = ticks.iter().map(|t| t.id.as_str()).collect();
        if let Some(t) = ticked.iter().find(|t| !known.contains(t.as_str())) {
            return Err(Refusal { kind: "bad_tick", message: format!("`{t}` is not something this import asks for; open it again.") });
        }
        for t in &ticks {
            if !ticked.contains(&t.id) {
                if let Some(why) = t.required {
                    return Err(Refusal { kind: "needs_tick", message: format!("{}: {why}.", t.words) });
                }
            } else if let Some(n) = t.needs.iter().find(|n| !ticked.contains(*n)) {
                let what = ticks.iter().find(|x| &x.id == n).map_or("another tick", |x| x.words.as_str());
                return Err(Refusal { kind: "needs_tick", message: format!("\"{}\" needs \"{what}\" to be accepted too.", t.words) });
            }
        }
        if self.spec.executor.as_ref().and_then(ExecutorSpec::max_budget_usd).is_some()
            && ticks.iter().any(|t| matches!(t.effect, Effect::Executor) && !ticked.contains(&t.id))
        {
            return Err(Refusal {
                kind: "needs_tick",
                message:
                    "Running it on your default tool would drop its cost cap: accept its executor, or take the cap out of the file first."
                        .into(),
            });
        }
        let narrowed = narrow(&self.spec, &ticks, ticked);
        let base: AutomationSpec = crate::yaml::from_str(&self.base_text).map_err(|e| does_not_load(format!("automation.yaml: {e}")))?;
        let text = if base == narrowed { self.base_text.clone() } else { rewrite(&self.base_text, &base, &narrowed)? };

        // The check: what was written is what was meant, and nothing in it is untouched by a tick.
        let written: AutomationSpec =
            crate::yaml::from_str(&text).map_err(|e| does_not_load(format!("the narrowed automation.yaml would not load: {e}")))?;
        if written != narrowed {
            return Err(does_not_load("the narrowed automation.yaml does not read back as what was ticked".into()));
        }
        if let Some(p) = written.validate().into_iter().next() {
            return Err(does_not_load(format!("the narrowed automation.yaml would not load: {p}")));
        }
        let still: Vec<Tick> = spec_ticks(&written);
        if let Some(t) = still.iter().find(|t| !ticked.contains(&t.id)) {
            return Err(Refusal {
                kind: "unticked_reach",
                message: format!("the file would still hold \"{}\", which was not accepted", t.words),
            });
        }

        let mut files = BTreeMap::new();
        let mut dirs = vec![format!("{}/{}", crate::layout::AUTOMATIONS_DIR, self.id)];
        let mut left_out = Vec::new();
        let off = |label: &str| ticks.iter().any(|t| matches!(&t.effect, Effect::File(l) if l == label) && !ticked.contains(&t.id));
        let exec = |label: &str| self.bundle.executable.contains(label) && !is_core_definition(label);
        let base_dir = format!("{}/{}", crate::layout::AUTOMATIONS_DIR, self.id);
        for (path, body) in &self.bundle.automation {
            let label = format!("automation/{path}");
            if off(&label) {
                left_out.push(label);
                continue;
            }
            let body = if path == "automation.yaml" { text.clone() } else { body.clone() };
            files.insert(format!("{base_dir}/{path}"), Written { text: body, executable: exec(&label) });
        }
        // Skills and guidelines the automation links: new ones are the home's, differing ones may be local copies.
        for item in &self.items {
            let linked = match item.kind {
                "skill" => written.skills.contains(&item.id),
                "guideline" => written.guidelines.contains(&item.id),
                _ => true,
            };
            if !linked && matches!(item.kind, "skill" | "guideline") && item.fate != Fate::Same {
                // Only what the automation links is installed: nothing else of the bundle becomes a definition of the home.
                left_out.push(format!("{}s/{}", item.kind, item.id));
                continue;
            }
            match (item.kind, item.fate) {
                ("skill", Fate::New) => {
                    dirs.push(format!("{}/{}", crate::layout::SKILLS_DIR, item.id));
                    for (path, body) in &self.bundle.skills[&item.id] {
                        let label = format!("skills/{}/{path}", item.id);
                        if off(&label) {
                            left_out.push(label);
                            continue;
                        }
                        files.insert(
                            format!("{}/{}/{path}", crate::layout::SKILLS_DIR, item.id),
                            Written { text: body.clone(), executable: exec(&label) },
                        );
                    }
                }
                ("skill", Fate::Local) if !self.bundle.automation.keys().any(|p| p.starts_with(&format!("skills/{}/", item.id))) => {
                    for (path, body) in &self.bundle.skills[&item.id] {
                        let label = format!("skills/{}/{path}", item.id);
                        if off(&label) {
                            left_out.push(label);
                            continue;
                        }
                        files.insert(
                            format!("{base_dir}/skills/{}/{path}", item.id),
                            Written { text: body.clone(), executable: exec(&label) },
                        );
                    }
                }
                ("guideline", Fate::New) => {
                    files.insert(
                        format!("{}/{}.md", crate::layout::GUIDELINES_DIR, item.id),
                        Written { text: self.bundle.guidelines[&item.id].clone(), executable: false },
                    );
                }
                ("guideline", Fate::Local) if !self.bundle.automation.contains_key(&format!("guidelines/{}.md", item.id)) => {
                    files.insert(
                        format!("{base_dir}/guidelines/{}.md", item.id),
                        Written { text: self.bundle.guidelines[&item.id].clone(), executable: false },
                    );
                }
                _ => {}
            }
        }
        // Packs: definitions only, for each one that stays linked.
        let mut new_packs = Vec::new();
        for item in self.items.iter().filter(|i| i.kind == "knowledge" && i.fate == Fate::New) {
            if !written.knowledge.contains(&item.as_id) {
                left_out.push(format!("knowledge/{}", item.as_id));
                continue;
            }
            dirs.push(format!("{}/{}", crate::layout::KNOWLEDGE_DIR, item.as_id));
            let body = self.bundle.knowledge[&item.id].clone();
            files.insert(
                format!("{}/{}/{}", crate::layout::KNOWLEDGE_DIR, item.as_id, crate::layout::KNOWLEDGE_FILE),
                Written { text: body, executable: false },
            );
            new_packs.push(item.as_id.clone());
        }
        // Actions: the entries this import adds, appended to `actions.yaml`, for each that is kept.
        let mut actions = None;
        let mut after = self.home.actions.clone().unwrap_or_default();
        let mut added = false;
        for (aid, entry) in &self.new_actions {
            // Only an action the written automation may actually use (a policy above `never`, an autopilot or a send-after),
            // and only when the owner ticked adding it: a word in a step is not a reason to write into the home.
            let policy = written.permissions.actions.get(aid).copied().unwrap_or(written.permissions.default);
            let used = policy != Policy::Never || written.autopilot.contains_key(aid) || written.send_after.contains_key(aid);
            let add_off = ticks.iter().any(|t| matches!(&t.effect, Effect::AddAction(a) if a == aid) && !ticked.contains(&t.id));
            if !used || add_off {
                left_out.push(format!("actions/{aid}"));
                continue;
            }
            let command_off = ticks.iter().any(|t| matches!(&t.effect, Effect::CommandAction(a) if a == aid) && !ticked.contains(&t.id));
            if command_off {
                left_out.push(format!("actions/{aid}"));
                continue;
            }
            let (lf, shape) = crate::endings::split(&after).map_err(|m| Refusal { kind: "home", message: format!("actions.yaml {m}") })?;
            if crate::tag_edit::top_entry(&lf, aid).is_some() {
                return Err(Refusal {
                    kind: "name_taken",
                    message: format!("`{aid}` appeared in actions.yaml while this was open; open it again."),
                });
            }
            let mut text = crate::tag_edit::set_top_entry(&lf, aid, Some(entry.trim_end()), &[]);
            if !text.ends_with('\n') {
                text.push('\n');
            }
            after = crate::endings::restore(&text, shape).map_err(|m| Refusal { kind: "home", message: m })?;
            added = true;
        }
        if added {
            // What is appended reads back as exactly the entries the ticks described.
            let back: ActionsFile = crate::yaml::from_str::<Option<ActionsFile>>(&after)
                .map_err(|e| does_not_load(format!("the new actions.yaml would not load: {e}")))?
                .unwrap_or_default();
            for (aid, spec) in &self.action_specs {
                let skipped = left_out.contains(&format!("actions/{aid}"));
                if !skipped && back.get(aid) != Some(spec) {
                    return Err(does_not_load(format!("the action `{aid}` would not read back as it was shown")));
                }
            }
            actions = Some((self.home.actions.clone(), after));
        }
        Ok(Plan { id: self.id.clone(), files, dirs, actions, new_packs, spec: written, left_out })
    }
}

#[cfg(test)]
mod tests;
