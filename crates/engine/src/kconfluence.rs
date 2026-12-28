//! Confluence pages and page trees, read through the owner's Atlassian
//! connector (#15 slice 3c).
//!
//! The same pinned sessions as Drive (`kdrive`): Claude Code with no allow
//! rule, Hangar's approver allowing only the planned calls, answers read by
//! `tool_use_id`. A tree is listed first (titles and dates, no page text,
//! following the listing's cursor up to [`core::MAX_LISTINGS`] times); then
//! each changed page is read in its own session. A page read gives no version,
//! so the root and a single page are read at every refresh and compared by the
//! hash of their text. Every answer must come from the source's site.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use chrono::{DateTime, Utc};
use hangar_core::kconfluence::{self as core, ConfluenceTools, Listed};
use hangar_store::{DocStat, Fetch};

use crate::Engine;
use crate::approver::Planned;
use crate::kdrive::ReadError;
use crate::kremote::{Fetched, RemoteDoc, fetch};

/// One Confluence source's context for a fetch.
pub(crate) struct ConfluenceSource<'a> {
    pub pack: &'a str,
    /// Its index in the pack's `sources`.
    pub i: usize,
    pub tools: &'a ConfluenceTools,
    pub site: &'a str,
    pub page: &'a str,
    pub tree: bool,
    /// Its documents as indexed.
    pub prev: &'a HashMap<String, DocStat>,
    /// Its last fetch (which pages could not be read, and until when).
    pub prev_fetch: Option<&'a Fetch>,
    /// The owner clicked Reindex: large removals apply, failed pages are tried again.
    pub owner: bool,
}

/// How long a root or single page that failed for good is not read again
/// (it has no version to wait on), unless the owner clicks Reindex.
const HOLD_FAILED: chrono::Duration = chrono::Duration::hours(24);
/// How long one tree's reads may take in a refresh; the rest wait for the next.
const READ_TIME: Duration = Duration::from_secs(15 * 60);

/// Pages that could not be read, kept in the source's fetch record
/// (`Fetch.version`) as lines: `<id>@<version>` for a listed page (read again
/// when it changes), `<id>@until:<time>` for the root or a single page.
#[derive(Debug, Default)]
struct Failed(std::collections::BTreeSet<String>);

impl Failed {
    fn parse(v: Option<&str>) -> Self {
        Failed(v.unwrap_or_default().lines().filter(|l| !l.is_empty()).map(String::from).collect())
    }

    fn listed(&self, p: &Listed) -> bool {
        self.0.contains(&format!("{}@{}", p.id, core::listed_version(&p.modified)))
    }

    /// When a root or single page that failed may be read again, if later than now.
    fn held(&self, id: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.0
            .iter()
            .filter_map(|l| l.strip_prefix(&format!("{id}@until:")))
            .filter_map(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&Utc))
            .find(|t| *t > now)
    }

    fn add_listed(&mut self, p: &Listed) {
        self.0.insert(format!("{}@{}", p.id, core::listed_version(&p.modified)));
    }

    fn hold(&mut self, id: &str, until: DateTime<Utc>) {
        self.0.insert(format!("{id}@until:{}", until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)));
    }

    fn text(&self) -> Option<String> {
        (!self.0.is_empty()).then(|| self.0.iter().cloned().collect::<Vec<_>>().join("\n"))
    }
}

pub(crate) fn cost(usd: f64) -> String {
    match usd {
        u if u <= 0.0 => String::new(),
        u if u < 0.005 => " · under $0.01".into(),
        u => format!(" · ${u:.2}"),
    }
}

/// What reading one page gave.
enum Read {
    Page(core::Page),
    /// The connector says it is not there (or no longer shared with the owner).
    Gone,
    Failed(ReadError),
}

impl<S: crate::Scope> Engine<S> {
    /// Fetch one `confluence` source.
    pub(crate) async fn fetch_confluence(&self, src: &ConfluenceSource<'_>) -> Fetched {
        let failed = if src.owner { Failed::default() } else { Failed::parse(src.prev_fetch.and_then(|f| f.version.as_deref())) };
        if src.tree { self.fetch_tree(src, failed).await } else { self.fetch_page(src, failed).await }
    }

    /// Read one page in its own session.
    async fn read_page(&self, src: &ConfluenceSource<'_>, id: &str) -> (Read, f64) {
        let plan = vec![Planned { tool: src.tools.page.clone(), input: core::page_input(src.site, id) }];
        let s = self.pinned_session(src.pack, plan, 0.5).await;
        if !s.unplanned.is_empty() {
            let why = format!("page {id} asked for calls Hangar did not plan ({}): refused before they ran", s.unplanned.join(", "));
            return (Read::Failed(ReadError::Fixed(why)), s.cost);
        }
        let r = match s.answers.into_iter().next().flatten() {
            None => Read::Failed(ReadError::Transient(s.error.unwrap_or_else(|| "the connector did not answer".into()))),
            Some(Err(e)) if core::gone(&e, id) => Read::Gone,
            Some(Err(e)) => Read::Failed(ReadError::Transient(crate::kremote::error_line(&e))),
            Some(Ok(a)) => match core::parse_page(&a, src.site, id) {
                Ok(Some(p)) => Read::Page(p),
                // Archived, trashed or a draft: no longer served.
                Ok(None) => Read::Gone,
                Err(e) => Read::Failed(ReadError::Fixed(format!("page {id}: {e}"))),
            },
        };
        (r, s.cost)
    }

    /// A page as a document: unchanged when its text hashes as before.
    fn page_doc(&self, src: &ConfluenceSource<'_>, id: &str, page: core::Page) -> (RemoteDoc, bool) {
        let key = format!("{}/{id}", src.i);
        let version = core::text_version(&page.text);
        let same = src.prev.get(&key).is_some_and(|d| !d.deleted && d.hash == version);
        (RemoteDoc { key, version, text: (!same).then_some(page.text), markdown: true, code: None }, !same)
    }

    async fn fetch_page(&self, src: &ConfluenceSource<'_>, failed: Failed) -> Fetched {
        let (i, id) = (src.i, src.page);
        let now = self.now();
        if let Some(until) = failed.held(id, now) {
            let mut x = fetch(
                self.now(),
                i,
                "failed",
                format!("it could not be read; read again after {}, or click Reindex", until.format("%Y-%m-%d %H:%M UTC")),
                failed.text(),
            );
            x.title = src.prev_fetch.and_then(|f| f.title.clone());
            return Fetched::Keep(x);
        }
        let (r, spent) = self.read_page(src, id).await;
        match r {
            Read::Page(p) => {
                let title = p.title.as_str().to_string();
                let (doc, changed) = self.page_doc(src, id, p);
                let detail = if changed { "read: its text changed" } else { "read to compare: its text is the same" };
                let mut x = fetch(self.now(), i, if changed { "changed" } else { "unchanged" }, format!("{detail}{}", cost(spent)), None);
                x.title = Some(title).filter(|t| !t.is_empty());
                Fetched::Docs { docs: vec![doc], complete: true, fetch: x }
            }
            Read::Gone => {
                let x = fetch(
                    self.now(),
                    i,
                    "removed",
                    format!(
                        "the page is not on {}, no longer current, or no longer shared with you: its text is no longer served",
                        src.site
                    ),
                    None,
                );
                Fetched::Docs { docs: vec![], complete: true, fetch: x }
            }
            Read::Failed(e) => {
                let mut held = Failed::default();
                if e.fixed() {
                    held.hold(id, now + HOLD_FAILED);
                }
                let mut x = fetch(self.now(), i, "failed", format!("{}; the last version is kept{}", e.text(), cost(spent)), held.text());
                x.title = src.prev_fetch.and_then(|f| f.title.clone());
                Fetched::Keep(x)
            }
        }
    }

    /// List a tree's pages (up to [`core::MAX_LISTINGS`] answers): the
    /// listing, or why it failed (`None`: the root is gone).
    async fn list_tree(&self, src: &ConfluenceSource<'_>) -> (Result<Option<core::Listing>, String>, f64) {
        let Some(tool) = src.tools.descendants.clone() else {
            return (Err("its connector does not list the Confluence tools".into()), 0.0);
        };
        let (mut all, mut cursor, mut spent) = (core::Listing::default(), None::<String>, 0.0);
        for n in 0..core::MAX_LISTINGS {
            let plan = vec![Planned { tool: tool.clone(), input: core::descendants_input(src.site, src.page, cursor.as_deref()) }];
            let s = self.pinned_session(src.pack, plan, 0.3).await;
            spent += s.cost;
            if !s.unplanned.is_empty() {
                return (Err(format!("asked for calls Hangar did not plan ({}): refused before they ran", s.unplanned.join(", "))), spent);
            }
            let part = match s.answers.into_iter().next().flatten() {
                None => return (Err(s.error.unwrap_or_else(|| "the connector did not answer".into())), spent),
                Some(Err(e)) if n == 0 && core::gone(&e, src.page) => return (Ok(None), spent),
                Some(Err(e)) => return (Err(crate::kremote::error_line(&e)), spent),
                Some(Ok(a)) => match core::parse_listing(&a, src.site) {
                    Ok(l) => l,
                    Err(e) => return (Err(e), spent),
                },
            };
            // A page in two parts of the listing is one page.
            for p in part.pages {
                if !all.pages.iter().any(|q| q.id == p.id) {
                    all.pages.push(p);
                }
            }
            all.unversioned.extend(part.unversioned);
            for (k, c) in part.skipped {
                *all.skipped.entry(k).or_default() += c;
            }
            all.more = part.more;
            cursor = part.next;
            if !all.more || cursor.is_none() {
                break;
            }
        }
        (Ok(Some(all)), spent)
    }

    async fn fetch_tree(&self, src: &ConfluenceSource<'_>, failed: Failed) -> Fetched {
        let (i, owner) = (src.i, src.owner);
        let now = self.now();
        let (listing, mut spent) = self.list_tree(src).await;
        let listing = match listing {
            Ok(l) => l,
            Err(e) => {
                let mut x = fetch(self.now(), i, "failed", format!("{e}; the last index is kept{}", cost(spent)), failed.text());
                x.title = src.prev_fetch.and_then(|f| f.title.clone());
                return Fetched::Keep(x);
            }
        };
        let mut next_failed = Failed::default();
        let mut docs: Vec<RemoteDoc> = Vec::new();
        let (mut read, mut transient, mut fixed, mut first_error, mut waiting, mut later) = (0, 0, 0, None::<String>, 0, 0);
        let keep_old = |docs: &mut Vec<RemoteDoc>, id: &str| {
            let key = format!("{i}/{id}");
            if let Some(old) = src.prev.get(&key).filter(|d| !d.deleted) {
                docs.push(RemoteDoc { key, version: old.hash.clone(), text: None, markdown: true, code: None });
            }
        };
        // The root: read every refresh (a page read gives no version), unless held after failing for good.
        let mut title = src.prev_fetch.and_then(|f| f.title.clone());
        if listing.is_some() {
            if let Some(until) = failed.held(src.page, now) {
                next_failed.hold(src.page, until);
                waiting += 1;
                keep_old(&mut docs, src.page);
            } else {
                let (r, c) = self.read_page(src, src.page).await;
                spent += c;
                match r {
                    Read::Page(p) => {
                        title = Some(p.title.as_str().to_string()).filter(|t| !t.is_empty());
                        let (doc, changed) = self.page_doc(src, src.page, p);
                        read += usize::from(changed);
                        docs.push(doc);
                    }
                    // Gone or not current: counted with the tree's removals below.
                    Read::Gone => {}
                    Read::Failed(e) => {
                        if e.fixed() {
                            fixed += 1;
                            next_failed.hold(src.page, now + HOLD_FAILED);
                        } else {
                            transient += 1;
                        }
                        first_error.get_or_insert(e.text().to_string());
                        keep_old(&mut docs, src.page);
                    }
                }
            }
        }
        let listing = listing.unwrap_or_default();
        for id in &listing.unversioned {
            keep_old(&mut docs, id);
        }
        let started = self.inner.clock.mono();
        let mut n = 0;
        for p in &listing.pages {
            let key = format!("{i}/{}", p.id);
            let version = core::listed_version(&p.modified);
            if src.prev.get(&key).is_some_and(|d| !d.deleted && d.hash == version) {
                docs.push(RemoteDoc { key, version, text: None, markdown: true, code: None });
                continue;
            }
            if failed.listed(p) {
                waiting += 1;
                next_failed.add_listed(p);
                keep_old(&mut docs, &p.id);
                continue;
            }
            if n >= hangar_core::kdrive::MAX_READS || self.inner.clock.mono().since(started) > READ_TIME {
                later += 1;
                keep_old(&mut docs, &p.id);
                continue;
            }
            n += 1;
            let (r, c) = self.read_page(src, &p.id).await;
            spent += c;
            match r {
                // A listed page is versioned by the listing's date, so it is read only when that changes.
                Read::Page(page) => {
                    read += 1;
                    docs.push(RemoteDoc { key, version, text: Some(page.text), markdown: true, code: None });
                }
                Read::Gone => {}
                Read::Failed(e) => {
                    if e.fixed() {
                        fixed += 1;
                        next_failed.add_listed(p);
                    } else {
                        transient += 1;
                    }
                    first_error.get_or_insert(e.text().to_string());
                    keep_old(&mut docs, &p.id);
                }
            }
        }
        let incomplete = listing.more;
        let live = src.prev.values().filter(|d| !d.deleted).count();
        let removed =
            if incomplete { 0 } else { src.prev.iter().filter(|(k, d)| !d.deleted && !docs.iter().any(|x| &x.key == *k)).count() };
        // Most of a tree gone at once is more often a lost permission or the
        // wrong account than a clean-up: only the owner's Reindex applies it.
        let hold = !owner && removed > 0 && (removed * 2 > live || removed == live);
        let total = listing.pages.len() + 1;
        let mut parts = vec![format!("{total} pages, {read} read")];
        if removed > 0 && !hold {
            parts.push(format!("{removed} removed"));
        }
        if !listing.skipped.is_empty() {
            parts.push(format!("skipped: {}", kinds(&listing.skipped)));
        }
        if !listing.unversioned.is_empty() {
            parts.push(format!("{} listed without a date: kept as they were", listing.unversioned.len()));
        }
        if later > 0 {
            parts.push(format!("{later} more at the next refresh, or click Reindex"));
        }
        if incomplete {
            parts.push(format!(
                "more than {} pages under it: only these are indexed, and removals are paused",
                listing.pages.len() + listing.unversioned.len()
            ));
        }
        if let Some(e) = &first_error {
            parts.push(format!("{} not read ({e})", fixed + transient));
        }
        if waiting > 0 {
            parts.push(format!("{waiting} that could not be read wait until they change, or Reindex"));
        }
        let (status, detail) = if hold {
            ("waiting", format!("{removed} of {live} pages would be removed: nothing removed yet; click Reindex to confirm"))
        } else if fixed + transient > 0 {
            ("failed", parts.join(" · "))
        } else if read > 0 || removed > 0 {
            ("changed", parts.join(" · "))
        } else {
            ("unchanged", parts.join(" · "))
        };
        let mut x = fetch(self.now(), i, status, format!("{detail}{}", cost(spent)), next_failed.text());
        x.title = title;
        Fetched::Docs { docs, complete: !incomplete && !hold, fetch: x }
    }
}

/// Skipped entries by kind, in words: "1 embeds, 2 folders".
pub(crate) fn kinds(skipped: &BTreeMap<String, usize>) -> String {
    skipped.iter().map(|(k, c)| format!("{c} {k}")).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_kept_by_version_or_until_a_time() {
        let p = Listed { id: "5".into(), title: Default::default(), modified: "T1".into() };
        let mut f = Failed::default();
        assert_eq!(f.text(), None);
        f.add_listed(&p);
        let now = Utc::now();
        f.hold("9", now + chrono::Duration::hours(1));
        f.hold("8", now - chrono::Duration::hours(1));
        let back = Failed::parse(f.text().as_deref());
        assert!(back.listed(&p));
        assert!(!back.listed(&Listed { modified: "T2".into(), ..p.clone() }), "a change is read again");
        assert!(back.held("9", now).is_some() && back.held("8", now).is_none() && back.held("5", now).is_none());
        let mut k = BTreeMap::new();
        k.insert("folders".to_string(), 2);
        k.insert("embeds".to_string(), 1);
        assert_eq!(kinds(&k), "1 embeds, 2 folders");
        assert_eq!((cost(0.0), cost(0.001), cost(0.25)), (String::new(), " · under $0.01".into(), " · $0.25".into()));
    }
}
