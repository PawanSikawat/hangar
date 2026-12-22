//! Knowledge gaps (#14 slice 9): what an automation's runs searched their
//! knowledge packs for and did not find, on its Learning card.
//!
//! The lookup server writes each search that found nothing to the run's
//! `gaps.jsonl` (the searched words only). When the run ends, [`Engine::record_gaps`]
//! keeps the misses no later search in the run answered, and removes the
//! file. The card shows a gap once it missed in two different cases, leaving
//! out runs a tripwire tripped or flagged and flagged cases. Check again
//! searches the current index the way the run did; Dismiss is the owner's.
//! No model reads the words, and nothing here adds a source or links a pack.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use hangar_core::enums::Trust;
use hangar_core::kgap::{self, Miss, Searched};
use hangar_core::model::Run;
use hangar_store::GapRow;
use serde::Serialize;
use serde_json::json;

use crate::{Engine, EngineError, Result};

/// The most gaps the card shows.
const SHOWN: usize = 20;

/// One gap: the same words, missed in one or more cases.
#[derive(Debug, Clone, Serialize)]
pub struct Gap {
    pub key: String,
    /// The words searched for; `None` when the searches held a link or an address.
    pub terms: Option<Vec<String>>,
    pub cases: usize,
    pub runs: usize,
    pub last: DateTime<Utc>,
    pub packs: Vec<String>,
    pub latest_run: String,
    pub latest_title: String,
    /// Shown again after the owner dismissed it.
    pub again: bool,
    /// What Check again found, when nothing missed since: `answered`,
    /// `untrusted`, `unanswered` or `unchecked`.
    pub checked: Option<String>,
    pub checked_at: Option<DateTime<Utc>>,
    /// Checked as answered, then missed again since.
    pub missed_again: bool,
}

/// The card.
#[derive(Debug, Clone, Serialize)]
pub struct GapsView {
    /// The automation looks a pack up (`access: lookup | both`).
    pub lookup: bool,
    pub gaps: Vec<Gap>,
    /// Gaps seen in one case only, not shown yet.
    pub once: usize,
}

impl<S: crate::Scope> Engine<S> {
    /// Keep a finished run's searches that found nothing, and remove the
    /// file they were written to, whatever the run was.
    pub(crate) async fn record_gaps(&self, run: &Run) {
        let path = crate::tools::dir(self.layout().root(), &run.id).join(crate::kindex::GAPS_FILE);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        // Never evidence: an eval's input is a file, a re-run's is steered.
        if run.is_eval() || run.context.rerun_of.is_some() || run.context.note.is_some() {
            return;
        }
        // Only what the lookup server writes counts: plain words, over packs
        // this automation looks up.
        let packs: HashSet<String> = self
            .registry()
            .resolve(&run.automation_id)
            .map(|r| r.knowledge.iter().filter(|k| k.spec.access.lookup()).map(|k| k.id.clone()).collect())
            .unwrap_or_default();
        let misses: Vec<Miss> = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Miss>(l).ok())
            .filter(|m| m.terms.as_deref().is_none_or(kgap::plain_terms))
            .map(|mut m| {
                m.packs.retain(|p| packs.contains(p));
                m
            })
            .filter(|m| !m.packs.is_empty())
            .collect();
        let searches: Vec<Searched> = crate::kindex::lookups(self.layout().root(), &run.id)
            .into_iter()
            .filter(|l| l.tool == "knowledge_search" && l.refused.is_none())
            .map(|l| Searched { at: l.at, pack: l.pack, results: l.results })
            .collect();
        // One row per group: the same words searched again in the run add
        // their packs and keep the latest time.
        let mut rows: BTreeMap<String, GapRow> = BTreeMap::new();
        for m in kgap::settle(misses, &searches) {
            let key = kgap::group_key(m.terms.as_deref());
            let row = rows.entry(key.clone()).or_insert_with(|| GapRow {
                run_id: run.id.clone(),
                key,
                automation_id: run.automation_id.clone(),
                case_id: run.case_id.clone(),
                terms: m.terms.clone(),
                packs: vec![],
                at: m.at,
            });
            row.packs.extend(m.packs);
            row.packs.sort();
            row.packs.dedup();
            if m.at > row.at {
                row.at = m.at;
            }
        }
        let rows: Vec<GapRow> = rows.into_values().collect();
        if rows.is_empty() {
            return;
        }
        if let Err(e) = self.inner.store.record_gaps(&run.automation_id, rows, Utc::now()).await {
            tracing::warn!("could not keep the knowledge gaps of run {}: {e}", run.id);
        }
    }

    /// At startup: a run that a stop ended before it finished left its
    /// `gaps.jsonl`; record (or drop) and remove it like the run's end would.
    pub(crate) async fn settle_gap_files(&self) -> usize {
        let Ok(entries) = std::fs::read_dir(self.layout().root().join("state/tools")) else { return 0 };
        let mut n = 0;
        for e in entries.flatten() {
            if !e.path().join(crate::kindex::GAPS_FILE).exists() {
                continue;
            }
            let id = e.file_name().to_string_lossy().to_string();
            match self.inner.store.get_run(&id).await {
                Ok(run) if run.status.is_terminal() => {
                    self.record_gaps(&run).await;
                    n += 1;
                }
                Ok(_) => {}
                // No such run: nothing to keep.
                Err(_) => {
                    let _ = std::fs::remove_file(e.path().join(crate::kindex::GAPS_FILE));
                }
            }
        }
        n
    }

    /// An automation's knowledge gaps, for its Learning card.
    pub async fn knowledge_gaps(&self, automation_id: &str) -> Result<GapsView> {
        let reg = self.registry();
        let r = reg.resolve(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        // Skipped: the gaps are still recorded, never offered.
        if self.skipped(automation_id, "knowledge.gaps") {
            return Ok(GapsView { lookup: false, gaps: vec![], once: 0 });
        }
        let lookup = r.knowledge.iter().any(|k| k.spec.access.lookup());
        let (since, suspect, flagged) = self.left_out(automation_id).await?;
        let rows: Vec<GapRow> = self
            .inner
            .store
            .knowledge_gaps(automation_id, since)
            .await?
            .into_iter()
            .filter(|g| !suspect.contains(&g.run_id) && !g.case_id.as_ref().is_some_and(|c| flagged.contains(c)))
            .collect();
        let marks: HashMap<String, hangar_store::GapMark> =
            self.inner.store.gap_marks(automation_id).await?.into_iter().map(|m| (m.key.clone(), m)).collect();
        // Rows come newest first: a group's first row is its latest.
        let mut groups: BTreeMap<&str, Vec<&GapRow>> = BTreeMap::new();
        for g in &rows {
            groups.entry(g.key.as_str()).or_default().push(g);
        }
        let (mut gaps, mut once) = (Vec::new(), 0);
        for (key, group) in groups {
            let latest = group[0];
            let cases = group.iter().map(|g| g.case_id.as_deref().unwrap_or(&g.run_id)).collect::<HashSet<_>>().len();
            let runs = group.iter().map(|g| g.run_id.as_str()).collect::<HashSet<_>>().len();
            let mark = marks.get(key).cloned().unwrap_or_default();
            if mark.dismissed_cases.is_some_and(|d| cases < d + kgap::RESURFACE_CASES) {
                continue;
            }
            if cases < kgap::MIN_CASES {
                once += 1;
                continue;
            }
            let mut packs: Vec<String> = group.iter().flat_map(|g| g.packs.iter().cloned()).collect();
            packs.sort();
            packs.dedup();
            let current = mark.checked_at.is_some_and(|at| at >= latest.at);
            gaps.push(Gap {
                key: key.to_string(),
                terms: latest.terms.clone(),
                cases,
                runs,
                last: latest.at,
                packs,
                latest_run: latest.run_id.clone(),
                latest_title: String::new(),
                again: mark.dismissed_cases.is_some(),
                checked: mark.checked.clone().filter(|_| current),
                checked_at: mark.checked_at.filter(|_| current),
                missed_again: !current && mark.checked.as_deref() == Some("answered"),
            });
        }
        // Answered ones last; then the most cases, the latest first.
        gaps.sort_by_key(|g| (g.checked.as_deref() == Some("answered"), std::cmp::Reverse((g.cases, g.last))));
        gaps.truncate(SHOWN);
        for g in &mut gaps {
            g.latest_title = self.inner.store.get_run(&g.latest_run).await.map(|r| r.title).unwrap_or_default();
        }
        Ok(GapsView { lookup, gaps, once })
    }

    /// The window, and the runs and cases that are never evidence: runs a
    /// tripwire tripped or flagged, and flagged cases.
    async fn left_out(&self, automation_id: &str) -> Result<(DateTime<Utc>, HashSet<String>, HashSet<String>)> {
        let since = Utc::now() - Duration::days(kgap::KEEP_DAYS);
        Ok((since, self.inner.store.suspect_runs(since).await?, self.flagged_cases(automation_id).await?))
    }

    /// Check again: search each shown gap's words in the current index, over
    /// the packs it searched that the automation still looks up, as a run
    /// would. A hit counts only from a pack served at trust high or medium:
    /// an outsider who can write a Drive folder could plant the words.
    pub async fn check_gaps(&self, automation_id: &str) -> Result<GapsView> {
        if self.skipped(automation_id, "knowledge.gaps") {
            return Err(EngineError::Conflict(crate::analyse::SKIPPED.into()));
        }
        let view = self.knowledge_gaps(automation_id).await?;
        let reg = self.registry();
        let r = reg.resolve(automation_id).ok_or_else(|| EngineError::NotFound(format!("automation {automation_id}")))?;
        let current: HashMap<&str, bool> = r
            .knowledge
            .iter()
            .filter(|k| k.spec.access.lookup() && self.knowledge_generation(&k.id).is_some())
            .map(|k| (k.id.as_str(), k.spec.served_trust() != Trust::Low))
            .collect();
        let now = Utc::now();
        for g in &view.gaps {
            let packs: Vec<String> = g.packs.iter().filter(|p| current.contains_key(p.as_str())).cloned().collect();
            let query = g.terms.as_ref().and_then(|t| hangar_core::kindex::fts_query(&t.join(" ")));
            // Trusted packs first, so untrusted hits can never crowd one out.
            let (trusted, untrusted): (Vec<String>, Vec<String>) =
                packs.into_iter().partition(|p| current.get(p.as_str()).copied().unwrap_or(false));
            let found =
                |q: &str, packs: &[String]| -> Result<bool> { Ok(!packs.is_empty() && !self.inner.kindex.search(q, packs, 1)?.is_empty()) };
            let state = match query {
                Some(q) if !(trusted.is_empty() && untrusted.is_empty()) => {
                    if found(&q, &trusted)? {
                        "answered"
                    } else if found(&q, &untrusted)? {
                        "untrusted"
                    } else {
                        "unanswered"
                    }
                }
                _ => "unchecked",
            };
            self.inner.store.set_gap_check(automation_id, &g.key, state, now).await?;
        }
        self.knowledge_gaps(automation_id).await
    }

    /// Dismiss a gap the owner saw in `cases` cases; refused when it missed
    /// in more since. It shows again after two more cases.
    pub async fn dismiss_gap(&self, automation_id: &str, key: &str, cases: usize) -> Result<()> {
        if self.skipped(automation_id, "knowledge.gaps") {
            return Err(EngineError::Conflict(crate::analyse::SKIPPED.into()));
        }
        let view = self.knowledge_gaps(automation_id).await?;
        let g = view.gaps.iter().find(|g| g.key == key).ok_or_else(|| EngineError::NotFound(format!("knowledge gap {key}")))?;
        let (since, suspect, flagged) = self.left_out(automation_id).await?;
        // Counted and written in one transaction: a miss recorded meanwhile refuses it.
        let seen = if g.cases == cases {
            self.inner.store.dismiss_gap_if(automation_id, key, cases, since, suspect, flagged, Utc::now()).await?
        } else {
            Err(g.cases)
        };
        if let Err(now) = seen {
            return Err(EngineError::Conflict(format!(
                "it found nothing in another case since you opened this page ({now} cases now, not {cases}): look at it again"
            )));
        }
        self.audit("me", "knowledge.gap.dismissed", format!("automation:{automation_id}"), json!({ "key": key, "cases": cases })).await;
        Ok(())
    }
}
