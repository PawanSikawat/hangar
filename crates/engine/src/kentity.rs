//! Entities (#15 slice 6): names declared at the top level of a pack's code
//! files, and where the pack mentions them, computed when asked from the
//! index (nothing stored). Only file-tree sources (`dir`, `git`, `github`)
//! are read, as for links. Every line answered is pack text: the lookup
//! server fences each with its node's trust.

use std::collections::BTreeMap;

use hangar_core::kentity::{self as core, CANDIDATES, MAP_BUDGET, MAX_LISTED, MAX_MENTIONS, MENTIONS_PER_DOC};
use hangar_core::ksplit::lang_of;
use hangar_store::KnowledgeIndex;
use serde::Serialize;

/// Where a name is declared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Def {
    pub key: String,
    pub title: String,
}

/// Where a name is mentioned: the node, and a short line around it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Mention {
    pub key: String,
    pub title: String,
    pub line: String,
}

/// A pack's declared names, from its code nodes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NameMap {
    pub names: BTreeMap<String, Vec<Def>>,
    /// The budget of code nodes was reached: some names may be missing.
    pub cut: bool,
}

/// One entity's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entity {
    pub name: String,
    pub defs: Vec<Def>,
    pub mentions: Vec<Mention>,
    /// More mentions may exist (the search cap or the answer cap was reached).
    pub at_least: bool,
    /// The name map was cut: a definition may be missing.
    pub map_cut: bool,
}

fn in_tree(prefixes: &[String], doc: &str) -> bool {
    prefixes.iter().any(|p| doc.starts_with(p.as_str()))
}

/// The names `pack`'s code files declare, from at most [`MAP_BUDGET`] code nodes.
pub fn name_map(ix: &KnowledgeIndex, pack: &str, prefixes: &[String]) -> hangar_store::Result<NameMap> {
    let mut names: BTreeMap<String, Vec<Def>> = BTreeMap::new();
    let cut = ix.visit_nodes(
        pack,
        MAP_BUDGET,
        |doc| in_tree(prefixes, doc) && lang_of(doc).is_some(),
        |key, doc, title, text| {
            let Some(lang) = lang_of(doc) else { return };
            for n in core::declared_in(lang, text) {
                names.entry(n).or_default().push(Def { key: key.to_string(), title: title.to_string() });
            }
        },
    )?;
    Ok(NameMap { names, cut })
}

/// `name`'s definitions (from `map`) and mentions in `pack`.
pub fn entity_of(ix: &KnowledgeIndex, pack: &str, name: &str, prefixes: &[String], map: &NameMap) -> hangar_store::Result<Entity> {
    let defs = map.names.get(name).cloned().unwrap_or_default();
    let candidates = match hangar_core::kindex::fts_query(name) {
        Some(query) => ix.mention_candidates(pack, &query, CANDIDATES)?,
        None => vec![],
    };
    let mut at_least = candidates.len() >= CANDIDATES;
    let mut per_doc: BTreeMap<String, usize> = BTreeMap::new();
    let mut mentions = Vec::new();
    for (key, doc, title, text) in candidates {
        if !in_tree(prefixes, &doc) || defs.iter().any(|d| d.key == key) {
            continue;
        }
        let Some(line) = core::mention(&text, name, hangar_core::kindex::is_markdown(&doc)) else { continue };
        let n = per_doc.entry(doc).or_default();
        if *n >= MENTIONS_PER_DOC {
            continue;
        }
        if mentions.len() == MAX_MENTIONS {
            at_least = true;
            break;
        }
        *n += 1;
        mentions.push(Mention { key, title, line });
    }
    Ok(Entity { name: name.to_string(), defs, mentions, at_least, map_cut: map.cut })
}

/// Declared names starting with `prefix`, with how many declarations each
/// has, at most [`MAX_LISTED`]; and whether more matched.
pub fn names_with(map: &NameMap, prefix: &str) -> (Vec<(String, usize)>, bool) {
    let mut out: Vec<(String, usize)> =
        map.names.range(prefix.to_string()..).take_while(|(n, _)| n.starts_with(prefix)).map(|(n, d)| (n.clone(), d.len())).collect();
    let more = out.len() > MAX_LISTED;
    out.truncate(MAX_LISTED);
    (out, more)
}

/// An entity answer as a run reads it: keys and titles, each line fenced as
/// data by `fence` (given the node's key).
pub fn render(e: &Entity, fence: impl Fn(&str, &str) -> String) -> String {
    let mut s = String::new();
    if e.defs.is_empty() {
        s.push_str(&format!(
            "No code in this pack declares `{}` at the top level{}.\n",
            e.name,
            if e.map_cut { " (among the files read: the pack is large)" } else { "" }
        ));
    } else {
        s.push_str(&format!("Declared in ({}):\n", e.defs.len()));
        for d in &e.defs {
            s.push_str(&fence(&d.key, &format!("- `{}`: {}", d.key, d.title.replace('\n', " "))));
            s.push('\n');
        }
    }
    if e.mentions.is_empty() {
        s.push_str("Mentioned nowhere else in the pack.");
    } else {
        s.push_str(&format!("Mentioned in ({}{}):\n", if e.at_least { "at least " } else { "" }, e.mentions.len()));
        for m in &e.mentions {
            s.push_str(&fence(&m.key, &format!("- `{}`: {}\n  {}", m.key, m.title.replace('\n', " "), m.line)));
            s.push('\n');
        }
    }
    s.trim_end().to_string()
}

/// How many names a pack declares, and whether the map was cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct EntityCount {
    pub names: usize,
    pub cut: bool,
}

impl<S: crate::Scope> crate::Engine<S> {
    fn entity_map(&self, id: &str) -> crate::Result<std::sync::Arc<NameMap>> {
        let reg = self.registry();
        let k = reg.knowledge.get(id).ok_or_else(|| crate::EngineError::NotFound(format!("knowledge {id}")))?;
        let prefixes = crate::klinks::linkable_prefixes(&k.spec.sources);
        let generation = self.inner.kindex.pack(id)?.map_or(0, |p| p.generation);
        // Built once per pack generation and source set: the live index changes
        // only on a refresh, and the prefixes when the sources change.
        let key = format!("{id}@{generation}@{}", prefixes.join(","));
        if let Some(m) = self.inner.entity_maps.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&key) {
            return Ok(m.clone());
        }
        // Built outside the lock: another pack's request never waits on this scan.
        let m = std::sync::Arc::new(name_map(&self.inner.kindex, id, &prefixes)?);
        let mut maps = self.inner.entity_maps.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        maps.retain(|k, _| !k.starts_with(&format!("{id}@")));
        maps.insert(key, m.clone());
        Ok(m)
    }

    /// How many names a pack's code declares (the Knowledge page's line).
    pub fn entity_count(&self, id: &str) -> crate::Result<EntityCount> {
        let m = self.entity_map(id)?;
        Ok(EntityCount { names: m.names.len(), cut: m.cut })
    }

    /// Where `name` is declared in a pack's code, and where the pack mentions it.
    pub fn knowledge_entity(&self, id: &str, name: &str) -> crate::Result<Entity> {
        if !core::valid_name(name) {
            return Err(crate::EngineError::Invalid("a name is 3 to 100 letters, digits or underscores".into()));
        }
        let map = self.entity_map(id)?;
        let reg = self.registry();
        let prefixes = reg.knowledge.get(id).map(|k| crate::klinks::linkable_prefixes(&k.spec.sources)).unwrap_or_default();
        Ok(entity_of(&self.inner.kindex, id, name, &prefixes, &map)?)
    }
}

#[cfg(test)]
mod tests;
