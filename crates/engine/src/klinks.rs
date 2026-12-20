//! Links between documents of a pack (#15 slice 4), computed when asked
//! from text the index already holds: nothing is stored, followed or
//! fetched. Only file trees (`dir`, `git`, `github` sources) and Markdown
//! documents have links; both ends are in the same source, so they have the
//! same trust.
//!
//! - **Links to:** a key's own text, parsed (one document at most).
//! - **Linked from:** a full-text prefilter on the document's file name over
//!   the same pack finds at most 200 candidate sections; each is parsed and
//!   only links that resolve to the key count. Anchors are resolved against
//!   live sections at that moment, so removed ones never answer.

use std::collections::{BTreeMap, HashMap};

use hangar_core::klinks;
use hangar_store::KnowledgeIndex;
use serde::Serialize;

/// The most targets listed.
pub const MAX_TO: usize = 50;
/// The most linking documents listed, and sections of each.
pub const MAX_FROM_DOCS: usize = 50;
pub const MAX_FROM_SECTIONS: usize = 5;
/// The most sections the prefilter reads for "linked from".
pub const CANDIDATES: usize = 200;

/// One target of a key's links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkTo {
    pub key: String,
    pub title: Option<String>,
    /// No live document has that name (a dead link).
    pub missing: bool,
}

/// A document whose sections link to the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkFrom {
    pub doc: String,
    pub title: String,
    /// `(key, title)` of the linking sections, at most five.
    pub sections: Vec<(String, String)>,
    pub more: usize,
}

/// A key's links inside its pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct Links {
    /// Its document is Markdown in a file tree: links are read.
    pub linkable: bool,
    pub to: Vec<LinkTo>,
    pub to_more: usize,
    pub from: Vec<LinkFrom>,
    pub from_more: usize,
    /// The prefilter hit its limit: there may be more documents linking here.
    pub at_least: bool,
}

/// The source prefixes (`<index>/`) of a pack's file-tree sources.
pub fn linkable_prefixes(sources: &[hangar_core::spec::knowledge::SourceSpec]) -> Vec<String> {
    sources.iter().enumerate().filter(|(_, s)| matches!(s.kind(), "dir" | "git" | "github")).map(|(i, _)| format!("{i}/")).collect()
}

/// The document a live node belongs to, as the index holds it. A key cannot
/// be split at `#`: a file or URL may have one (`0/c#-guide.md`), #40 KNOW-F04.
fn doc_of(ix: &KnowledgeIndex, pack: &str, key: &str) -> hangar_store::Result<Option<String>> {
    Ok(ix.node(pack, key)?.filter(|n| n.deleted_gen.is_none()).map(|n| n.doc))
}

fn reads_links(prefixes: &[String], doc: &str) -> bool {
    prefixes.iter().any(|p| doc.starts_with(p.as_str())) && hangar_core::kindex::is_markdown(doc)
}

/// A key's links, or `None` when it is not a live node of the pack.
pub fn links_of(ix: &KnowledgeIndex, pack: &str, key: &str, prefixes: &[String]) -> hangar_store::Result<Option<Links>> {
    let Some(doc) = doc_of(ix, pack, key)? else { return Ok(None) };
    let doc = doc.as_str();
    let sections = ix.document_sections(pack, doc)?;
    let Some(here) = sections.iter().find(|s| s.0 == key) else { return Ok(None) };
    if !reads_links(prefixes, doc) {
        return Ok(Some(Links::default()));
    }
    let mut docs: HashMap<String, Vec<(String, String, String)>> = HashMap::new();
    docs.insert(doc.to_string(), sections.clone());
    let mut sections_of = |d: &str| -> hangar_store::Result<Vec<(String, String, String)>> {
        if let Some(s) = docs.get(d) {
            return Ok(s.clone());
        }
        let s = ix.document_sections(pack, d)?;
        docs.insert(d.to_string(), s.clone());
        Ok(s)
    };
    let titles = |s: &[(String, String, String)]| s.iter().map(|(k, t, _)| (k.clone(), t.clone())).collect::<Vec<_>>();

    // Links to: from the key's own text (a document: all its sections).
    let texts: Vec<&str> = if key == doc { sections.iter().map(|s| s.2.as_str()).collect() } else { vec![here.2.as_str()] };
    let mut to: Vec<LinkTo> = Vec::new();
    for l in klinks::links(doc, texts) {
        let target = sections_of(&l.doc)?;
        let item = match target.first() {
            None => LinkTo { key: l.doc.clone(), title: None, missing: true },
            Some((dk, dt, _)) => {
                // A link into a code file names the file (#15 slice 5): `#L10` is not a section.
                let named = l
                    .anchor
                    .as_deref()
                    .filter(|_| hangar_core::ksplit::lang_of(&l.doc).is_none())
                    .and_then(|a| klinks::anchor_key(&titles(&target), a).map(str::to_string));
                match named.and_then(|k| target.iter().find(|s| s.0 == k).cloned()) {
                    Some((k, t, _)) => LinkTo { key: k, title: Some(t), missing: false },
                    None => LinkTo { key: dk.clone(), title: Some(dt.clone()), missing: false },
                }
            }
        };
        if item.key != key && !to.iter().any(|x| x.key == item.key) {
            to.push(item);
        }
    }
    let to_more = to.len().saturating_sub(MAX_TO);
    to.truncate(MAX_TO);

    // Linked from: candidates that mention the file name, parsed.
    let file = doc.rsplit('/').next().unwrap_or(doc);
    let source = doc.split('/').next().unwrap_or_default();
    let mut from: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut at_least = false;
    // Same-document links by `#anchor`, for a section.
    if key != doc {
        let target = titles(&sections);
        for (k, t, text) in sections.iter().filter(|s| s.0 != key) {
            let names_it = klinks::links(doc, [text.as_str()])
                .into_iter()
                .any(|l| l.doc == doc && l.anchor.as_deref().and_then(|a| klinks::anchor_key(&target, a)) == Some(key));
            if names_it {
                from.entry(doc.to_string()).or_default().push((k.clone(), t.clone()));
            }
        }
    }
    // The file name as written, or percent-encoded as links often spell it.
    let encoded = encode(file);
    let query = match (hangar_core::kindex::fts_query(file), hangar_core::kindex::fts_query(&encoded)) {
        (Some(a), Some(b)) if a != b => Some(format!("({a}) OR ({b})")),
        (a, b) => a.or(b),
    };
    if let Some(q) = query {
        let hits = ix.search(&q, &[pack.to_string()], CANDIDATES)?;
        at_least = hits.len() >= CANDIDATES;
        let target = titles(&sections);
        for h in hits {
            let Some(d) = doc_of(ix, pack, &h.key)? else { continue };
            if d == doc || d.split('/').next() != Some(source) || !reads_links(prefixes, &d) {
                continue;
            }
            let secs = sections_of(&d)?;
            let Some((k, t, text)) = secs.iter().find(|s| s.0 == h.key) else { continue };
            let hits_key = klinks::links(&d, [text.as_str()])
                .into_iter()
                .any(|l| l.doc == doc && (key == doc || l.anchor.as_deref().and_then(|a| klinks::anchor_key(&target, a)) == Some(key)));
            if hits_key {
                from.entry(d).or_default().push((k.clone(), t.clone()));
            }
        }
    }
    let from_more = from.len().saturating_sub(MAX_FROM_DOCS);
    let mut out_from = Vec::new();
    for (d, mut secs) in from.into_iter().take(MAX_FROM_DOCS) {
        secs.sort();
        let title = sections_of(&d)?.first().map(|s| s.1.clone()).unwrap_or_default();
        let more = secs.len().saturating_sub(MAX_FROM_SECTIONS);
        secs.truncate(MAX_FROM_SECTIONS);
        out_from.push(LinkFrom { doc: d, title, sections: secs, more });
    }
    Ok(Some(Links { linkable: true, to, to_more, from: out_from, from_more, at_least }))
}

/// A file name percent-encoded the way links spell it (`my notes.md` →
/// `my%20notes.md`): everything but letters, digits and `-._~`.
fn encode(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The links as the lookup tool lists them (inside the pack's fence).
pub fn render(l: &Links) -> String {
    let one = |s: &str| s.replace(['\n', '\r'], " ");
    let mut out = vec![format!("Links to ({}):", l.to.len() + l.to_more)];
    for t in &l.to {
        out.push(match (&t.title, t.missing) {
            (_, true) => format!("- `{}` (missing)", t.key),
            (Some(title), _) => format!("- `{}`: {}", t.key, one(title)),
            (None, _) => format!("- `{}`", t.key),
        });
    }
    if l.to_more > 0 {
        out.push(format!("- +{} more", l.to_more));
    }
    let n = l.from.len() + l.from_more;
    out.push(format!("Linked from ({}{n} document{}):", if l.at_least { "at least " } else { "" }, if n == 1 { "" } else { "s" }));
    for f in &l.from {
        let secs: Vec<String> = f.sections.iter().map(|(k, t)| format!("`{k}` {}", one(t))).collect();
        out.push(format!(
            "- `{}`: {} ({}{})",
            f.doc,
            one(&f.title),
            secs.join(", "),
            if f.more > 0 { format!(", +{} more", f.more) } else { String::new() }
        ));
    }
    if l.from_more > 0 {
        out.push(format!("- +{} more", l.from_more));
    }
    out.join("\n")
}
