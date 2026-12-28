//! Notion pages and page trees, read through the owner's Notion connector (#90 slice 3).
//!
//! The same pinned sessions as Drive and Confluence: Claude Code with no allow rule, Hangar's approver allowing only
//! the planned calls, answers read by `tool_use_id`, one session per page. Notion has no cheap listing of a tree and
//! no page version: a page's children are the `<page>` blocks of its own content, and a page is compared by the hash
//! of its title and text. So a tree is **walked in turn**: each refresh reads at most [`MAX_READS`] pages, the ones
//! never read first (breadth first, so a parent comes before what is under it), then the ones read longest ago.
//!
//! What the walk remembers, in the source's fetch record (`Fetch.version`, one line each):
//! - `t <id> <parent|-> <depth> <read unix time>`: a page of the tree, where it sits, when it was last read;
//! - `h <id> <time>`: a page that failed for good, not read again before `<time>` (unless the owner clicks Reindex);
//! - `x <id> <stamp>`: a page that would be removed but waits: for the owner (most of a tree at once), or until every
//!   page that could list it has been read since `<stamp>` (a page that left one parent may have a new one not read yet);
//! - `c`: the tree went past the page limit and has not been seen under it since: removals stay paused.
//!
//! A page is removed only on proof: Notion says exactly that it does not exist (`object_not_found`), or it is in the
//! trash, or a parent that was read this time no longer lists it. An outage, a rate limit or a refusal keeps the index.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use chrono::{DateTime, Utc};
use hangar_core::knotion::{self as core, NotionTools};
use hangar_store::{DocStat, Fetch};

use crate::Engine;
use crate::approver::Planned;
use crate::kconfluence::{cost, kinds};
use crate::kdrive::ReadError;
use crate::kremote::{Fetched, RemoteDoc, fetch};

/// One Notion source's context for a fetch.
pub(crate) struct NotionSource<'a> {
    pub pack: &'a str,
    /// Its index in the pack's `sources`.
    pub i: usize,
    pub tools: &'a NotionTools,
    /// As written in `knowledge.yaml` (an id or an address).
    pub page: &'a str,
    pub workspace: Option<&'a str>,
    pub tree: bool,
    /// Its documents as indexed.
    pub prev: &'a HashMap<String, DocStat>,
    /// Its last fetch (the walk's state, and until when failed pages wait).
    pub prev_fetch: Option<&'a Fetch>,
    /// The owner clicked Reindex: large removals apply, failed pages are tried again.
    pub owner: bool,
}

/// How long a page that failed for good is not read again, unless the owner clicks Reindex.
const HOLD_FAILED: chrono::Duration = chrono::Duration::hours(24);
/// How long one tree's reads may take in a refresh; the rest wait for the next.
const READ_TIME: Duration = Duration::from_secs(15 * 60);
const MAX_READS: usize = hangar_core::kdrive::MAX_READS;

/// What the walk knows of one page of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Node {
    parent: Option<String>,
    depth: usize,
    /// When it was last read: a counter that follows the clock (unix seconds, and one more for each read after it in
    /// the same second), so the order of reads never ties. 0: never.
    read_at: i64,
}

/// The walk's state: kept in the fetch record between refreshes.
#[derive(Debug, Default)]
struct State {
    nodes: BTreeMap<String, Node>,
    held: BTreeMap<String, DateTime<Utc>>,
    /// Page and the read stamp at which it was first found no longer listed.
    pending: BTreeMap<String, i64>,
    /// The tree went past [`core::MAX_PAGES`] and has not been seen under it since.
    capped: bool,
}

/// An id in the one spelling the walk keys by (dashed, lowercase), or `None`.
fn canon(id: &str) -> Option<String> {
    core::page_id(id).ok()
}

impl State {
    fn parse(v: Option<&str>, now: DateTime<Utc>) -> Self {
        let mut s = State::default();
        for line in v.unwrap_or_default().lines() {
            let f: Vec<&str> = line.split(' ').collect();
            match f.as_slice() {
                ["t", id, parent, depth, read] => {
                    let parent = if *parent == "-" { Some(None) } else { canon(parent).map(Some) };
                    if let (Some(id), Some(parent), Ok(depth), Ok(read_at)) =
                        (canon(id), parent, depth.parse::<usize>(), read.parse::<i64>())
                    {
                        s.nodes.insert(id, Node { parent, depth: depth.min(core::MAX_DEPTH), read_at: read_at.max(0) });
                    }
                }
                ["h", id, until] => {
                    if let (Some(id), Ok(t)) = (canon(id), DateTime::parse_from_rfc3339(until).map(|t| t.with_timezone(&Utc)))
                        && t > now
                    {
                        s.held.insert(id, t);
                    }
                }
                ["x", id] => s.pending.extend(canon(id).map(|i| (i, 0))),
                ["x", id, at] => s.pending.extend(canon(id).zip(at.parse::<i64>().ok()).map(|(i, a)| (i, a.max(0)))),
                ["c"] => s.capped = true,
                _ => {}
            }
        }
        s
    }

    fn text(&self) -> Option<String> {
        let mut lines: Vec<String> =
            self.nodes.iter().map(|(id, n)| format!("t {id} {} {} {}", n.parent.as_deref().unwrap_or("-"), n.depth, n.read_at)).collect();
        lines.extend(self.held.iter().map(|(id, t)| format!("h {id} {}", t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))));
        lines.extend(self.pending.iter().map(|(id, at)| format!("x {id} {at}")));
        if self.capped {
            lines.push("c".into());
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// `id` and every page under it, by the parents as they are now.
    fn subtree(&self, id: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::from([id.to_string()]);
        loop {
            let more: Vec<String> = self
                .nodes
                .iter()
                .filter(|(k, n)| !out.contains(*k) && n.parent.as_ref().is_some_and(|p| out.contains(p)))
                .map(|(k, _)| k.clone())
                .collect();
            if more.is_empty() {
                return out;
            }
            out.extend(more);
        }
    }
}

/// What reading one page gave.
enum Read {
    Page(Box<core::Fetched>),
    /// Notion says it is not there, or it is in the trash.
    Gone,
    Failed(ReadError),
}

impl<S: crate::Scope> Engine<S> {
    /// Fetch one `notion` source.
    pub(crate) async fn fetch_notion(&self, src: &NotionSource<'_>) -> Fetched {
        let Ok(root) = core::page_id(src.page) else {
            return Fetched::Keep(fetch(
                self.now(),
                src.i,
                "failed",
                "its page is not a Notion page id or address",
                src.prev_fetch.and_then(|f| f.version.clone()),
            ));
        };
        let mut state = State::parse(src.prev_fetch.and_then(|f| f.version.as_deref()), self.now());
        // The owner's Reindex tries failed pages again at once.
        if src.owner {
            state.held.clear();
        }
        if src.tree { self.fetch_notion_tree(src, &root, state).await } else { self.fetch_notion_page(src, &root, state).await }
    }

    /// Read one page in its own session.
    async fn read_notion_page(&self, src: &NotionSource<'_>, id: &str) -> (Read, f64) {
        let plan = vec![Planned { tool: src.tools.fetch.clone(), input: core::fetch_input(id, src.workspace) }];
        let s = self.pinned_session(src.pack, plan, 0.5).await;
        if !s.unplanned.is_empty() {
            let why = format!("page {id} asked for calls Hangar did not plan ({}): refused before they ran", s.unplanned.join(", "));
            return (Read::Failed(ReadError::Fixed(why)), s.cost);
        }
        let r = match s.answers.into_iter().next().flatten() {
            None => Read::Failed(ReadError::Transient(s.error.unwrap_or_else(|| "the connector did not answer".into()))),
            Some(Err(e)) if core::gone(&e, id) => Read::Gone,
            Some(Err(e)) => Read::Failed(ReadError::Transient(crate::kremote::error_line(&e))),
            Some(Ok(a)) => match core::parse_fetch(&a) {
                Ok(f) if f.id != id => {
                    Read::Failed(ReadError::Fixed(format!("page {id}: the connector answered for another page ({})", f.id)))
                }
                Ok(f) if f.deleted => Read::Gone,
                Ok(f) => Read::Page(Box::new(f)),
                Err(e) => Read::Failed(ReadError::Fixed(format!("page {id}: {e}"))),
            },
        };
        (r, s.cost)
    }

    /// A page as a document: unchanged when its text hashes as before. `None`: not indexable (too large).
    fn notion_doc(&self, src: &NotionSource<'_>, id: &str, f: &core::Fetched) -> Result<(RemoteDoc, bool), ReadError> {
        let text = core::page_markdown(f).map_err(|e| ReadError::Fixed(format!("page {id}: {e}")))?;
        let key = format!("{}/{id}", src.i);
        let version = core::text_version(&text);
        let same = src.prev.get(&key).is_some_and(|d| !d.deleted && d.hash == version);
        Ok((RemoteDoc { key, version, text: (!same).then_some(text), markdown: true, code: None }, !same))
    }

    async fn fetch_notion_page(&self, src: &NotionSource<'_>, id: &str, state: State) -> Fetched {
        let (i, now) = (src.i, self.now());
        if let Some(until) = state.held.get(id) {
            let mut x = fetch(
                now,
                i,
                "failed",
                format!("it could not be read; read again after {}, or click Reindex", until.format("%Y-%m-%d %H:%M UTC")),
                state.text(),
            );
            x.title = src.prev_fetch.and_then(|f| f.title.clone());
            return Fetched::Keep(x);
        }
        let (r, spent) = self.read_notion_page(src, id).await;
        let failed = |e: ReadError| {
            let mut held = State::default();
            if e.fixed() {
                held.held.insert(id.to_string(), now + HOLD_FAILED);
            }
            let mut x = fetch(now, i, "failed", format!("{}; the last version is kept{}", e.text(), cost(spent)), held.text());
            x.title = src.prev_fetch.and_then(|f| f.title.clone());
            Fetched::Keep(x)
        };
        match r {
            Read::Page(f) => match self.notion_doc(src, id, &f) {
                Ok((doc, changed)) => {
                    let mut parts =
                        vec![if changed { "read: its text changed" } else { "read to compare: its text is the same" }.to_string()];
                    if f.unknown_blocks > 0 {
                        parts.push(format!("{} blocks the connector did not return, shown as a line in the text", f.unknown_blocks));
                    }
                    if !f.converted.skipped.is_empty() {
                        parts.push(format!("skipped: {}", kinds(&f.converted.skipped)));
                    }
                    let mut x =
                        fetch(now, i, if changed { "changed" } else { "unchanged" }, format!("{}{}", parts.join(" · "), cost(spent)), None);
                    x.title = Some(f.title.as_str().to_string()).filter(|t| !t.is_empty());
                    Fetched::Docs { docs: vec![doc], complete: true, fetch: x }
                }
                Err(e) => failed(e),
            },
            Read::Gone => {
                let x = fetch(
                    now,
                    i,
                    "removed",
                    "Notion says the page is not found, or it is in the trash: its text is no longer served",
                    None,
                );
                Fetched::Docs { docs: vec![], complete: true, fetch: x }
            }
            Read::Failed(e) => failed(e),
        }
    }

    async fn fetch_notion_tree(&self, src: &NotionSource<'_>, root: &str, mut st: State) -> Fetched {
        let (i, owner) = (src.i, src.owner);
        let now = self.now();
        // Where the walk starts: the root, and every page already indexed (a record lost or older than the
        // walk's state still must not make its pages look removed).
        st.nodes.entry(root.to_string()).or_insert(Node { parent: None, depth: 0, read_at: 0 });
        let live_docs: BTreeSet<String> =
            src.prev.iter().filter(|(_, d)| !d.deleted).filter_map(|(k, _)| k.strip_prefix(&format!("{i}/")).and_then(canon)).collect();
        for id in &live_docs {
            st.nodes.entry(id.clone()).or_insert(Node { parent: None, depth: 1, read_at: 0 });
        }
        let live = live_docs.len();
        let mut fresh: BTreeMap<String, RemoteDoc> = BTreeMap::new();
        let mut read_now: BTreeSet<String> = BTreeSet::new();
        // Pages a read parent no longer lists, pages Notion says are not there, and what to stop reading because of them
        // (judged again at the end, by the parents as they are then).
        let mut unlisted: BTreeMap<String, i64> = BTreeMap::new();
        let mut missing: BTreeSet<String> = BTreeSet::new();
        let mut skip: BTreeSet<String> = BTreeSet::new();
        // The first parent to list a page this time is its parent: a later listing never moves it (nor the root).
        let mut listed_by: BTreeMap<String, String> = BTreeMap::new();
        let mut stamp = st.nodes.values().map(|n| n.read_at).max().unwrap_or(0).max(now.timestamp());
        let mut title = src.prev_fetch.and_then(|f| f.title.clone());
        let (mut spent, mut changed, mut transient, mut fixed, mut unknown, mut too_deep, mut pages_read) = (0.0, 0, 0, 0, 0, 0, 0);
        let (mut first_error, mut dropped) = (None::<String>, false);
        let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
        let started = self.inner.clock.mono();
        // On the owner's Reindex, the parents of the pages whose removal waits are read first (or the page itself, for a
        // root), so the confirmation applies to what is true now.
        let verify: BTreeSet<String> = if owner {
            st.pending.keys().map(|x| st.nodes.get(x).and_then(|n| n.parent.clone()).unwrap_or_else(|| x.clone())).collect()
        } else {
            BTreeSet::new()
        };
        let pending_before = std::mem::take(&mut st.pending);
        let root_held = st.held.get(root).copied();
        while read_now.len() < MAX_READS && self.inner.clock.mono().since(started) <= READ_TIME {
            let next = st
                .nodes
                .iter()
                .filter(|(id, _)| !read_now.contains(*id) && !skip.contains(*id) && !st.held.contains_key(*id))
                .min_by_key(|(id, n)| (!verify.contains(*id), n.read_at, n.depth, (*id).clone()))
                .map(|(id, n)| (id.clone(), n.depth));
            let Some((id, depth)) = next else { break };
            read_now.insert(id.clone());
            let (r, c) = self.read_notion_page(src, &id).await;
            spent += c;
            stamp = stamp.saturating_add(1);
            match r {
                Read::Page(f) => {
                    let page = match self.notion_doc(src, &id, &f) {
                        Ok(p) => p,
                        Err(e) => {
                            fixed += 1;
                            st.held.insert(id.clone(), now + HOLD_FAILED);
                            first_error.get_or_insert(e.text().to_string());
                            // A page that fails conversion has had its turn: it must not stall the pages after it.
                            if let Some(n) = st.nodes.get_mut(&id) {
                                n.read_at = stamp;
                            }
                            continue;
                        }
                    };
                    pages_read += 1;
                    changed += usize::from(page.1);
                    fresh.insert(id.clone(), page.0);
                    unknown += f.unknown_blocks;
                    for (k, n) in &f.converted.skipped {
                        *skipped.entry(k.clone()).or_default() += n;
                    }
                    if id == root {
                        title = Some(f.title.as_str().to_string()).filter(|t| !t.is_empty());
                    }
                    if let Some(n) = st.nodes.get_mut(&id) {
                        n.read_at = stamp;
                    }
                    let listed: BTreeSet<String> = f.converted.children.iter().map(|c| c.id.clone()).collect();
                    for c in &f.converted.children {
                        if c.id == root || c.id == id || listed_by.contains_key(&c.id) {
                            continue;
                        }
                        // A page cannot be under its own descendant.
                        if st.nodes.contains_key(&c.id) && st.subtree(&c.id).contains(&id) {
                            continue;
                        }
                        listed_by.insert(c.id.clone(), id.clone());
                        let known = st.nodes.len();
                        match st.nodes.get_mut(&c.id) {
                            Some(n) => {
                                n.parent = Some(id.clone());
                                n.depth = (depth + 1).min(core::MAX_DEPTH);
                            }
                            None if depth + 1 > core::MAX_DEPTH => too_deep += 1,
                            None if known >= core::MAX_PAGES => dropped = true,
                            None => {
                                st.nodes.insert(c.id.clone(), Node { parent: Some(id.clone()), depth: depth + 1, read_at: 0 });
                            }
                        }
                    }
                    // A parent that was read and no longer lists a page: the page left the tree (unless another parent
                    // lists it this time: it was moved, and judged at the end).
                    let gone: Vec<String> = st
                        .nodes
                        .iter()
                        .filter(|(k, n)| n.parent.as_deref() == Some(id.as_str()) && !listed.contains(*k))
                        .map(|(k, _)| k.clone())
                        .collect();
                    for u in gone {
                        skip.extend(st.subtree(&u));
                        unlisted.entry(u).or_insert(stamp);
                    }
                }
                Read::Gone => {
                    skip.extend(st.subtree(&id));
                    missing.insert(id.clone());
                    // A read that found it gone counts as a turn too: the pages after it are not starved.
                    if let Some(n) = st.nodes.get_mut(&id) {
                        n.read_at = stamp;
                    }
                }
                Read::Failed(e) => {
                    if e.fixed() {
                        fixed += 1;
                        st.held.insert(id.clone(), now + HOLD_FAILED);
                    } else {
                        transient += 1;
                    }
                    first_error.get_or_insert(e.text().to_string());
                    // A read that failed counts as a turn: the next page waits no longer for it.
                    if let Some(n) = st.nodes.get_mut(&id) {
                        n.read_at = stamp;
                    }
                }
            }
        }
        // What is removed is judged by the parents as they are at the end: a page listed again by another parent was
        // moved, and keeps what is under it.
        let listed_again: BTreeSet<String> = listed_by.keys().cloned().collect();
        let mut detected: BTreeSet<String> = BTreeSet::new();
        for r in &missing {
            detected.extend(st.subtree(r));
        }
        // A page its read parent stopped listing may have a new parent that was not read yet: it goes only when every
        // other page of the tree was read since it was first missed (or on the owner's Reindex, which read its parent
        // again first); until then it waits.
        let mut waiting: BTreeMap<String, i64> = BTreeMap::new();
        let leavers: Vec<(&String, &i64)> = unlisted.iter().filter(|(r, _)| !missing.contains(*r) && !listed_again.contains(*r)).collect();
        // The pages that are out of the tree (or about to be) cannot be where another page went: only the rest must be read.
        let mut out_of_tree: BTreeSet<String> = detected.clone();
        out_of_tree.extend(pending_before.keys().cloned());
        for (r, _) in &leavers {
            out_of_tree.extend(st.subtree(r));
        }
        for (r, at) in leavers {
            let first = pending_before.get(r).copied().unwrap_or(*at).min(*at);
            if st.nodes.iter().filter(|(k, _)| !out_of_tree.contains(*k)).all(|(_, n)| n.read_at >= first) {
                detected.extend(st.subtree(r));
            } else {
                waiting.extend(st.subtree(r).into_iter().map(|m| (m, first)));
            }
        }
        // Waiting from before and not seen since: neither confirmed nor cleared (its parent was not read again).
        let unverified: BTreeMap<String, i64> = pending_before
            .into_iter()
            .filter(|(x, _)| st.nodes.contains_key(x) && !listed_again.contains(x) && !detected.contains(x) && !waiting.contains_key(x))
            .collect();
        let candidates: BTreeSet<String> = detected.iter().chain(waiting.keys()).chain(unverified.keys()).cloned().collect();
        let removed = candidates.iter().filter(|x| live_docs.contains(*x)).count();
        // Most of a tree gone at once is more often a lost permission or the wrong account than a clean-up: only the
        // owner's Reindex applies it. A tree past the page limit pauses removals until it is seen under it again.
        if dropped {
            st.capped = true;
        } else if pages_read > 0 && st.nodes.len() < core::MAX_PAGES {
            st.capped = false;
        }
        let hold = !owner && removed > 0 && (removed * 2 > live || removed == live);
        let apply = !hold && !st.capped;
        let applied = detected.iter().filter(|x| live_docs.contains(*x)).count();
        st.pending = waiting;
        st.pending.extend(unverified);
        if apply {
            for x in &detected {
                st.nodes.remove(x);
                st.held.remove(x);
            }
        } else {
            st.pending.extend(detected.iter().map(|x| (x.clone(), stamp)));
        }
        st.held.retain(|id, _| st.nodes.contains_key(id));
        let mut docs: Vec<RemoteDoc> = Vec::new();
        for id in st.nodes.keys() {
            let key = format!("{i}/{id}");
            if let Some(d) = fresh.remove(id) {
                docs.push(d);
            } else if let Some(old) = src.prev.get(&key).filter(|d| !d.deleted) {
                docs.push(RemoteDoc { key, version: old.hash.clone(), text: None, markdown: true, code: None });
            }
        }
        let total = st.nodes.len();
        let unread = st.nodes.values().filter(|n| n.read_at == 0).count();
        let waiting = st.held.len();
        let mut parts = vec![format!("{total} pages, {} read", read_now.len())];
        if apply && applied > 0 {
            parts.push(format!("{applied} removed"));
        }
        if !skipped.is_empty() {
            parts.push(format!("skipped: {}", kinds(&skipped)));
        }
        if unknown > 0 {
            parts.push(format!("{unknown} blocks the connector did not return, shown as lines in the text"));
        }
        if too_deep > 0 {
            parts.push(format!("{too_deep} pages deeper than {} levels are not followed", core::MAX_DEPTH));
        }
        if unread > 0 {
            parts.push(format!("{unread} not read yet: read in turn, {MAX_READS} a refresh, or click Reindex"));
        } else if total > MAX_READS {
            parts.push(format!("read in turn: a change is seen within {} refreshes", total.div_ceil(MAX_READS)));
        }
        if st.capped {
            parts.push(format!(
                "more than {} pages under it: the first {} are indexed, and nothing is removed until the tree is seen under that again",
                core::MAX_PAGES,
                core::MAX_PAGES
            ));
        }
        if let Some(e) = &first_error {
            parts.push(format!("{} not read ({e})", fixed + transient));
        }
        if waiting > 0 {
            parts.push(format!("{waiting} that could not be read wait until tomorrow, or Reindex"));
        }
        let root_gone = missing.contains(root);
        let (status, detail) = if hold {
            ("waiting", format!("{removed} of {live} pages are gone from the tree: nothing removed yet; click Reindex to confirm"))
        } else if root_gone {
            let why = "Notion says the root page is not found, or it is in the trash";
            if apply && applied > 0 {
                ("removed", format!("{why}: its text and the pages under it are no longer served"))
            } else {
                ("failed", format!("{why}: nothing indexed from it"))
            }
        } else if let Some(until) = root_held.filter(|_| !read_now.contains(root)) {
            (
                "failed",
                format!(
                    "its root page could not be read; read again after {}, or click Reindex · {}",
                    until.format("%Y-%m-%d %H:%M UTC"),
                    parts.join(" · ")
                ),
            )
        } else if !st.pending.is_empty() {
            (
                "waiting",
                format!(
                    "{} pages may be gone from the tree, but not every page that could list them was read since: nothing removed yet; checked again at the next refresh, or click Reindex to confirm · {}",
                    st.pending.len(),
                    parts.join(" · ")
                ),
            )
        } else if fixed + transient > 0 {
            ("failed", parts.join(" · "))
        } else if changed > 0 || (apply && applied > 0) {
            ("changed", parts.join(" · "))
        } else {
            ("unchanged", parts.join(" · "))
        };
        let mut x = fetch(now, i, status, format!("{detail}{}", cost(spent)), st.text());
        x.title = title;
        Fetched::Docs { docs, complete: apply, fetch: x }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "00000000-0000-4000-8000-00000000000a";
    const B: &str = "00000000-0000-4000-8000-00000000000b";
    const C: &str = "00000000-0000-4000-8000-00000000000c";

    #[test]
    fn the_walk_is_kept_as_lines_and_failures_expire() {
        let now = Utc::now();
        let mut s = State::default();
        assert_eq!(s.text(), None);
        s.nodes.insert(A.into(), Node { parent: None, depth: 0, read_at: 5 });
        s.nodes.insert(B.into(), Node { parent: Some(A.into()), depth: 1, read_at: 0 });
        s.nodes.insert(C.into(), Node { parent: Some(B.into()), depth: 2, read_at: 0 });
        s.held.insert(B.into(), now + chrono::Duration::hours(1));
        s.held.insert(A.into(), now - chrono::Duration::hours(1));
        s.pending.insert(C.into(), 7);
        s.capped = true;
        let back = State::parse(s.text().as_deref(), now);
        assert_eq!((back.nodes.len(), back.held.len(), back.pending.len(), back.capped), (3, 1, 1, true), "an expired hold is not kept");
        assert_eq!(back.pending[C], 7);
        assert_eq!(back.nodes[B], Node { parent: Some(A.into()), depth: 1, read_at: 0 });
        assert_eq!(back.subtree(B), BTreeSet::from([B.to_string(), C.to_string()]));
    }

    #[test]
    fn a_line_that_is_not_state_is_not_state_and_ids_are_kept_in_one_spelling() {
        let now = Utc::now();
        let junk =
            State::parse(Some(&format!("t {A} - x y\nh {A} nope\nzzz\nt not-an-id - 1 2\nt {B} also-not - 1 2\nx nope\nt {C} - 1 2")), now);
        assert_eq!((junk.nodes.len(), junk.held.len(), junk.pending.len()), (1, 0, 0), "{junk:?}");
        // Undashed, uppercase ids are the same page; a depth past the limit and a negative stamp are clamped.
        let s = State::parse(Some("t 00000000000040008000000000000A0B - 99 -5\nx 00000000000040008000000000000A0C"), now);
        assert_eq!(s.nodes["00000000-0000-4000-8000-000000000a0b"], Node { parent: None, depth: core::MAX_DEPTH, read_at: 0 });
        assert_eq!(s.pending.get("00000000-0000-4000-8000-000000000a0c"), Some(&0), "an older line has no stamp");
    }
}
