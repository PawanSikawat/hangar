//! Google Docs and Drive folders, read through the owner's Drive connector
//! (#15 slice 3b).
//!
//! Every read is a short Claude Code session shaped like a delivery: no allow
//! rule for any tool, no programs, no folders but an empty scratch, and
//! Hangar's approver as the permission prompt with a **plan** of the exact
//! calls (tool and input), each allowed once. Anything else is denied before
//! it runs, whatever the connector's own setting (checked 2026-12-17). Hangar
//! then reads the connector's answers from the transcript, matched to the
//! planned calls by `tool_use_id`, never the agent's words.
//!
//! Metadata first (one session a source, no document text); then one session
//! per changed document, so a document that asks for anything else fails
//! only itself and is never in the context while another is read. A refresh
//! that would remove most of a folder waits for the owner's Reindex.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use hangar_core::kdrive::{self as core, DriveTools, File};
use hangar_store::{DocStat, Fetch};

use crate::Engine;
use crate::approver::Planned;
use crate::kremote::{Fetched, RemoteDoc, fetch};
pub use crate::pinned::{Session, planned_answers};

/// Skipped files by kind, in words: "2 Sheets, 1 PDFs".
fn kinds(skipped: &BTreeMap<&'static str, usize>) -> String {
    skipped.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ")
}

fn cost(usd: f64) -> String {
    match usd {
        u if u <= 0.0 => String::new(),
        u if u < 0.005 => " · under $0.01".into(),
        u => format!(" · ${u:.2}"),
    }
}

/// The day of a Drive `modifiedTime` (`2026-12-14T09:00:00.000Z`).
fn day(modified: &str) -> &str {
    modified.get(..10).unwrap_or(modified)
}

/// A document's text with its title on top, unless it already has a heading.
fn titled(title: &str, text: &str, markdown: bool) -> String {
    if !markdown || title.is_empty() || text.trim_start().starts_with('#') {
        return text.to_string();
    }
    format!("# {title}\n\n{text}")
}

impl<S: crate::Scope> Engine<S> {
    /// Fetch one `gdoc` or `gdrive` source. `prev`: this source's documents
    /// as indexed; `owner`: the owner clicked Reindex (large removals apply).
    pub(crate) async fn fetch_drive(&self, src: &DriveSource<'_>, what: Drive<'_>) -> Fetched {
        let (prev_fetch, owner) = (src.prev_fetch, src.owner);
        // Documents that failed at a version are not read again until they
        // change, or the owner clicks Reindex.
        let failed: Failed = if owner { Failed::default() } else { Failed::parse(prev_fetch.and_then(|f| f.version.as_deref())) };
        match what {
            Drive::Doc(file) => self.fetch_gdoc(src, file, &failed).await,
            Drive::Folder(folder) => self.fetch_folder(src, folder, &failed).await,
        }
    }

    async fn fetch_gdoc(&self, src: &DriveSource<'_>, id: &str, failed: &Failed) -> Fetched {
        let (pack, i, tools, prev) = (src.pack, src.i, src.tools, src.prev);
        let fail = |d: String| Fetched::Keep(fetch(self.now(), i, "failed", d, None));
        let s = self.pinned_session(pack, vec![Planned { tool: tools.metadata.clone(), input: core::metadata_input(id) }], 0.2).await;
        if !s.unplanned.is_empty() {
            return fail(format!("asked for calls Hangar did not plan ({}): refused before they ran", s.unplanned.join(", ")));
        }
        let gone = |what: &str| {
            let mut f = fetch(self.now(), i, "removed", format!("{what}: its text is no longer served"), None);
            f.title = None;
            Fetched::Docs { docs: vec![], complete: true, fetch: f }
        };
        let f = match s.answers.into_iter().next().flatten() {
            None => return fail(s.error.unwrap_or_else(|| "the connector did not answer".into())),
            Some(Err(e)) if core::gone(&e, id) => return gone("the file is not in Drive, or no longer shared with you"),
            Some(Err(e)) => return fail(crate::kremote::error_line(&e)),
            Some(Ok(a)) => match core::parse_file(&a) {
                Some(f) if f.id == id => f,
                Some(f) => return fail(format!("the connector answered for another file ({})", f.id)),
                None => return fail("the connector's answer was not a file".into()),
            },
        };
        if f.trashed {
            return gone("the file is in Drive's trash");
        }
        let markdown = match core::indexable(&f) {
            Ok(m) => m,
            Err(kind) => {
                let mut x = fetch(self.now(), i, "skipped", format!("not a document Hangar indexes ({kind})"), None);
                x.title = Some(f.title.as_str().to_string());
                return Fetched::Docs { docs: vec![], complete: true, fetch: x };
            }
        };
        let key = format!("{i}/{}", f.id);
        let mut spent = s.cost;
        if failed.has(&f) {
            let mut x =
                fetch(self.now(), i, "failed", "it could not be read at this version; read again when it changes, or click Reindex", None);
            (x.title, x.version) = (Some(f.title.as_str().to_string()), failed.text());
            return Fetched::Keep(x);
        }
        let (doc, status, detail) = if prev.get(&key).is_some_and(|d| !d.deleted && d.hash == f.modified) {
            (
                RemoteDoc { key, version: f.modified.clone(), text: None, markdown, code: None },
                "unchanged",
                format!("edited {}", day(&f.modified)),
            )
        } else {
            match self.read_one(pack, tools, &f).await {
                (Ok(text), c) => {
                    spent += c;
                    (
                        RemoteDoc {
                            key,
                            version: f.modified.clone(),
                            text: Some(titled(f.title.as_str(), &text, markdown)),
                            markdown,
                            code: None,
                        },
                        "changed",
                        format!("edited {}", day(&f.modified)),
                    )
                }
                (Err(e), c) => {
                    let mut x = fetch(self.now(), i, "failed", format!("{}; the last version is kept{}", e.text(), cost(spent + c)), None);
                    // Only a failure that would happen again waits for a change; an outage is tried at the next refresh.
                    (x.title, x.version) = (Some(f.title.as_str().to_string()), if e.fixed() { Failed::of(&[&f]).text() } else { None });
                    return Fetched::Keep(x);
                }
            }
        };
        let mut x = fetch(self.now(), i, status, format!("{detail}{}", cost(spent)), None);
        x.title = Some(f.title.as_str().to_string());
        Fetched::Docs { docs: vec![doc], complete: true, fetch: x }
    }

    /// Read one document in its own session: its text, or why not.
    async fn read_one(&self, pack: &str, tools: &DriveTools, f: &File) -> (Result<String, ReadError>, f64) {
        let s = self.pinned_session(pack, vec![Planned { tool: tools.read.clone(), input: core::read_input(&f.id) }], 0.5).await;
        let title = f.title.as_str();
        if !s.unplanned.is_empty() {
            let why = format!("“{title}” asked for calls Hangar did not plan ({}): refused before they ran", s.unplanned.join(", "));
            return (Err(ReadError::Fixed(why)), s.cost);
        }
        let r = match s.answers.into_iter().next().flatten() {
            None => Err(ReadError::Transient(s.error.unwrap_or_else(|| "the connector did not answer".into()))),
            Some(Err(e)) => Err(ReadError::Transient(crate::kremote::error_line(&e))),
            Some(Ok(a)) => core::read_text(&a).map_err(ReadError::Fixed),
        };
        (r.map_err(|e| e.titled(title)), s.cost)
    }

    async fn fetch_folder(&self, src: &DriveSource<'_>, folder: &str, failed: &Failed) -> Fetched {
        let (pack, i, tools, prev, owner) = (src.pack, src.i, src.tools, src.prev, src.owner);
        let fail = |d: String| Fetched::Keep(fetch(self.now(), i, "failed", d, None));
        let plan = vec![
            Planned { tool: tools.metadata.clone(), input: core::metadata_input(folder) },
            Planned { tool: tools.search.clone(), input: core::listing_input(folder) },
        ];
        let s = self.pinned_session(pack, plan, 0.3).await;
        if !s.unplanned.is_empty() {
            return fail(format!("asked for calls Hangar did not plan ({}): refused before they ran", s.unplanned.join(", ")));
        }
        let mut answers = s.answers.into_iter();
        let (meta, listing) = (answers.next().flatten(), answers.next().flatten());
        let mut spent = s.cost;
        // The folder must be what it says before its listing can remove anything.
        let (title, files, more, bad) = match meta {
            None => return fail(s.error.unwrap_or_else(|| "the connector did not answer".into())),
            Some(Err(e)) if core::gone(&e, folder) => (core::Title::default(), vec![], false, 0),
            Some(Err(e)) => return fail(crate::kremote::error_line(&e)),
            Some(Ok(a)) => match core::parse_file(&a) {
                Some(f) if f.id == folder && f.mime == core::FOLDER_MIME && !f.trashed => match listing {
                    Some(Ok(l)) => match core::parse_listing(&l) {
                        Some((files, more, bad)) => (f.title, files, more, bad),
                        None => return fail("the connector's listing was not a list of files".into()),
                    },
                    Some(Err(e)) => return fail(crate::kremote::error_line(&e)),
                    None => return fail(s.error.unwrap_or_else(|| "the connector did not list the folder".into())),
                },
                Some(f) if f.id == folder && f.trashed => (f.title, vec![], false, 0),
                Some(f) if f.id == folder => return fail(format!("{folder} is not a folder ({})", f.mime)),
                _ => return fail("the connector's answer was not this folder".into()),
            },
        };
        let mut skipped: BTreeMap<&'static str, usize> = BTreeMap::new();
        if bad > 0 {
            skipped.insert("entries that are not files", bad);
        }
        let mut docs = Vec::new();
        let mut to_read = Vec::new();
        for f in files.iter().filter(|f| !f.trashed) {
            let markdown = match core::indexable(f) {
                Ok(m) => m,
                Err(kind) => {
                    *skipped.entry(kind).or_default() += 1;
                    continue;
                }
            };
            let key = format!("{i}/{}", f.id);
            match prev.get(&key).filter(|d| !d.deleted) {
                Some(d) if d.hash == f.modified => {
                    docs.push(RemoteDoc { key, version: f.modified.clone(), text: None, markdown, code: None })
                }
                before => to_read.push((f, key, markdown, before.map(|d| d.hash.clone()))),
            }
        }
        // A document that failed at this version waits for a change (or Reindex), so it never takes a read from the others.
        let (mut read, mut failures, mut first_error, mut later, mut waiting, mut transient) = (0, Vec::new(), None, 0, 0, 0);
        let started = self.inner.clock.mono();
        let mut n = 0;
        for (f, key, markdown, before) in to_read {
            // Over the cap, or failed: what was indexed stays as it was.
            let keep = |docs: &mut Vec<RemoteDoc>| {
                if let Some(old) = &before {
                    docs.push(RemoteDoc { key: key.clone(), version: old.clone(), text: None, markdown, code: None });
                }
            };
            if failed.has(f) {
                waiting += 1;
                failures.push(f);
                keep(&mut docs);
                continue;
            }
            if n >= core::MAX_READS || self.inner.clock.mono().since(started) > READ_TIME {
                later += 1;
                keep(&mut docs);
                continue;
            }
            n += 1;
            match self.read_one(pack, tools, f).await {
                (Ok(text), c) => {
                    spent += c;
                    read += 1;
                    docs.push(RemoteDoc {
                        key,
                        version: f.modified.clone(),
                        text: Some(titled(f.title.as_str(), &text, markdown)),
                        markdown,
                        code: None,
                    });
                }
                (Err(e), c) => {
                    spent += c;
                    if e.fixed() {
                        failures.push(f);
                    } else {
                        transient += 1;
                    }
                    first_error.get_or_insert(e.text().to_string());
                    keep(&mut docs);
                }
            }
        }
        let failed_now = failures.len() - waiting + transient;
        let live = prev.values().filter(|d| !d.deleted).count();
        let removed = if more { 0 } else { prev.iter().filter(|(k, d)| !d.deleted && !docs.iter().any(|x| &x.key == *k)).count() };
        // Most of a folder gone at once is more often a lost share or the
        // wrong account than a clean-up: only the owner's Reindex applies it.
        let hold = !owner && removed > 0 && (removed * 2 > live || removed == live);
        let mut parts = vec![format!("{} documents, {read} read", docs.len())];
        if removed > 0 && !hold {
            parts.push(format!("{removed} removed"));
        }
        if !skipped.is_empty() {
            parts.push(format!("skipped: {}", kinds(&skipped)));
        }
        if later > 0 {
            parts.push(format!("{later} more at the next refresh"));
        }
        if more {
            parts.push(format!("more than {} files: only the first {} are indexed", core::MAX_LISTED, core::MAX_LISTED));
        }
        if let Some(e) = &first_error {
            parts.push(format!("{failed_now} not read ({e})"));
        }
        if waiting > 0 {
            parts.push(format!("{waiting} that could not be read wait until they change, or Reindex"));
        }
        let (status, detail) = if hold {
            ("waiting", format!("{removed} of {live} documents would be removed: nothing removed yet; click Reindex to confirm"))
        } else if failed_now > 0 {
            ("failed", parts.join(" · "))
        } else if read > 0 || removed > 0 {
            ("changed", parts.join(" · "))
        } else {
            ("unchanged", parts.join(" · "))
        };
        let mut x = fetch(self.now(), i, status, format!("{detail}{}", cost(spent)), Failed::of(&failures).text());
        x.title = Some(title.as_str().to_string()).filter(|t| !t.is_empty());
        Fetched::Docs { docs, complete: !more && !hold, fetch: x }
    }
}

/// Why a document could not be read: `Fixed` would happen again at this
/// version (a cut answer, too large, unplanned calls), so it waits for a
/// change or Reindex; `Transient` (an outage, a rate limit, a session that
/// did not answer) is tried again at the next refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReadError {
    Fixed(String),
    Transient(String),
}

impl ReadError {
    pub(crate) fn fixed(&self) -> bool {
        matches!(self, ReadError::Fixed(_))
    }

    pub(crate) fn text(&self) -> &str {
        match self {
            ReadError::Fixed(t) | ReadError::Transient(t) => t,
        }
    }

    /// The same error, naming the document.
    fn titled(self, title: &str) -> Self {
        match self {
            ReadError::Fixed(t) => ReadError::Fixed(format!("“{title}”: {t}")),
            ReadError::Transient(t) => ReadError::Transient(format!("“{title}”: {t}")),
        }
    }
}

/// What a Drive source names.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Drive<'a> {
    Doc(&'a str),
    Folder(&'a str),
}

/// One Drive source's context for a fetch.
pub(crate) struct DriveSource<'a> {
    pub pack: &'a str,
    /// Its index in the pack's `sources`.
    pub i: usize,
    pub tools: &'a DriveTools,
    /// Its documents as indexed.
    pub prev: &'a HashMap<String, DocStat>,
    /// Its last fetch (which documents could not be read, at which version).
    pub prev_fetch: Option<&'a Fetch>,
    /// The owner clicked Reindex: large removals apply, failed documents are tried again.
    pub owner: bool,
}

/// How long one folder's reads may take in a refresh; the rest wait for the next.
const READ_TIME: Duration = Duration::from_secs(15 * 60);

/// Documents that could not be read, by id and version, kept in the source's
/// fetch record (`Fetch.version`) as `id@modifiedTime` lines.
#[derive(Debug, Default)]
struct Failed(std::collections::HashSet<String>);

impl Failed {
    fn parse(v: Option<&str>) -> Self {
        Failed(v.unwrap_or_default().lines().filter(|l| !l.is_empty()).map(String::from).collect())
    }

    fn of(files: &[&File]) -> Self {
        Failed(files.iter().map(|f| format!("{}@{}", f.id, f.modified)).collect())
    }

    fn has(&self, f: &File) -> bool {
        self.0.contains(&format!("{}@{}", f.id, f.modified))
    }

    fn text(&self) -> Option<String> {
        let mut v: Vec<&String> = self.0.iter().collect();
        v.sort();
        (!v.is_empty()).then(|| v.into_iter().cloned().collect::<Vec<_>>().join("\n"))
    }
}

/// The owner-approval part of connector sources (Drive, Confluence): the
/// full tool names each uses, so changing `connectors.yaml` asks for Reindex
/// again.
pub fn tools_signature(tools: &[(usize, Vec<&str>)]) -> String {
    tools.iter().map(|(i, t)| format!("{i}:{}", t.join(","))).collect::<Vec<_>>().join(";")
}

/// When a Drive source was fetched within the last hour, a refresh keeps it
/// (each fetch is a model call).
pub fn too_soon(prev: Option<&Fetch>, now: chrono::DateTime<chrono::Utc>) -> bool {
    prev.and_then(|f| f.at).is_some_and(|at| now - at < chrono::Duration::hours(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn line(v: Value) -> String {
        v.to_string()
    }

    #[test]
    fn answers_are_matched_to_planned_calls_by_id() {
        let plan = vec![
            Planned { tool: "mcp__d__get_file_metadata".into(), input: json!({ "fileId": "A" }) },
            Planned { tool: "mcp__d__search_files".into(), input: json!({ "query": "q" }) },
        ];
        let t = [
            line(json!({"message": {"content": [{"type": "tool_use", "id": "t0", "name": "ToolSearch", "input": {}},
                                                 {"type": "tool_use", "id": "t9", "name": "StructuredOutput", "input": {"summary": "done"}}]}})),
            line(json!({"message": {"content": [{"type": "tool_use", "id": "t1", "name": "mcp__d__get_file_metadata", "input": {"fileId": "A"}},
                                                 {"type": "tool_use", "id": "t2", "name": "mcp__d__share_file", "input": {"fileId": "A"}},
                                                 {"type": "tool_use", "id": "t3", "name": "mcp__d__search_files", "input": {"query": "q", "pageSize": 5}}]}})),
            // The agent's own words that look like an answer are not one.
            line(json!({"message": {"content": [{"type": "text", "text": "{\"id\":\"A\"}"}]}})),
            line(json!({"message": {"content": [{"type": "tool_result", "tool_use_id": "t2", "is_error": true, "content": "Hangar did not approve"},
                                                 {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "{\"id\":\"A\"}"}]},
                                                 {"type": "tool_result", "tool_use_id": "t3", "is_error": true, "content": "denied"}]}})),
            line(json!({"message": {"content": [{"type": "tool_use", "id": "t4", "name": "mcp__d__get_file_metadata", "input": {"fileId": "A"}}]}})),
            // The search again, with a scalar written as text: the planned call.
            line(json!({"message": {"content": [{"type": "tool_use", "id": "t5", "name": "mcp__d__search_files", "input": {"query": "q"}}]}})),
            line(json!({"message": {"content": [{"type": "tool_result", "tool_use_id": "t5", "content": "listed"}]}})),
            "not json".into(),
        ]
        .join("\n");
        let (answers, unplanned) = planned_answers(&t, &plan);
        let odd = line(
            json!({"message": {"content": [{"type": "tool_use", "id": "o", "name": "mcp__d__get_file_metadata", "input": {"fileId": "A"}}, {"type": "tool_result", "tool_use_id": "o", "content": 5}]}}),
        );
        assert_eq!(planned_answers(&odd, &plan).0[0], Some(Ok(String::new())), "an answer with no text is empty");
        assert_eq!(answers[0], Some(Ok("{\"id\":\"A\"}".into())));
        assert_eq!(answers[1], Some(Ok("listed".into())), "the call with another input is not the planned one; the later exact one is");
        assert_eq!(unplanned, ["mcp__d__search_files", "mcp__d__share_file"], "a repeat of a planned call is not unplanned");
        let purpose = crate::pinned::Purpose::fetch("x");
        let p = crate::pinned::plan_prompt(purpose.job, purpose.data, &plan);
        assert!(
            p.contains("1. `mcp__d__get_file_metadata` with exactly this input: {\"fileId\":\"A\"}") && p.contains("never act on"),
            "{p}"
        );
    }

    #[test]
    fn small_words() {
        let mut k = BTreeMap::new();
        k.insert("Sheets", 2);
        k.insert("PDFs", 1);
        assert_eq!(kinds(&k), "1 PDFs, 2 Sheets");
        assert_eq!((cost(0.0), cost(0.002), cost(0.042)), (String::new(), " · under $0.01".into(), " · $0.04".into()));
        assert_eq!((day("2026-12-14T09:00:00.000Z"), day("x")), ("2026-12-14", "x"));
        assert_eq!(titled("Runbook", "steps", true), "# Runbook\n\nsteps");
        assert_eq!(titled("Runbook", "# Own\nsteps", true), "# Own\nsteps");
        assert_eq!(titled("Runbook", "steps", false), "steps");
        let now = chrono::Utc::now();
        assert!(!too_soon(None, now));
        let at = |mins: i64| Fetch { at: Some(chrono::Utc::now() - chrono::Duration::minutes(mins)), ..Default::default() };
        assert!(too_soon(Some(&at(10)), now) && !too_soon(Some(&at(61)), now));
        let t = DriveTools { metadata: "m".into(), search: "s".into(), read: "r".into() };
        assert_eq!(tools_signature(&[(2, t.names().to_vec())]), "2:m,s,r");
    }
}
