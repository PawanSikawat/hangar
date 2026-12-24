//! A history of the changes made through Hangar (#14 slice 18): one
//! automation's, or every action's, `definition.*` audit entries, each with
//! who made it, the change in words, where it came from and, where Hangar
//! already measures it, how it did. Read only; edits made in an editor are
//! not recorded, and the card says so.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use hangar_core::analyse::ProposalStatus;
use hangar_core::history::{self as core, Owner};
use hangar_core::model::AuditEntry;
use hangar_store::AuditFilter;
use serde::Serialize;

use crate::{Engine, Result};

/// One change.
#[derive(Debug, Clone, Serialize)]
pub struct HistoryRow {
    pub id: String,
    pub at: DateTime<Utc>,
    /// `you`, `auto`, `startup` or `hangar`.
    pub by: &'static str,
    /// `automation:<id>` or `action:<id>`.
    pub element: String,
    /// The automation's or action's name.
    pub name: String,
    /// The change in words (plain text, cut).
    pub what: String,
    /// The file, inside the element's folder.
    pub file: Option<String>,
    /// Where it came from: `(proposal | suggestion | run, id)`, only when it still exists.
    pub from: Option<(&'static str, String)>,
    /// How it did, in words, where Hangar measures it; with a tone (`ok`, `bad`).
    pub since: Option<(String, &'static str)>,
    /// A fix of Fix all safe (#74) that can still be undone from this row: `(batch, fix)`.
    pub undo: Option<(String, String)>,
}

/// A page of history.
#[derive(Debug, Clone, Serialize)]
pub struct History {
    pub rows: Vec<HistoryRow>,
    /// More rows older than the last one.
    pub more: bool,
    /// The audit chain failed its last health check: rows may not be trustworthy.
    pub chain_broken: bool,
}

impl<S: crate::Scope> Engine<S> {
    /// Each shown `definition.*` entry with the element it belongs to, newest
    /// first. Proposals and suggestions are looked up in two queries.
    async fn owned_entries(&self) -> Result<Vec<(String, AuditEntry)>> {
        let mut entries =
            self.inner.store.list_audit(AuditFilter { action_prefix: Some(core::ACTION_PREFIX.into()), ..Default::default() }).await?;
        // Change… (#83) audits under its own prefix; both lists are newest first, so merge by time.
        entries.extend(
            self.inner.store.list_audit(AuditFilter { action_prefix: Some(core::CHANGE_PREFIX.into()), ..Default::default() }).await?,
        );
        entries.extend(
            self.inner.store.list_audit(AuditFilter { action_prefix: Some(core::SEND_AFTER_PREFIX.into()), ..Default::default() }).await?,
        );
        entries.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.id.cmp(&a.id)));
        let proposals: HashMap<String, String> =
            self.inner.store.proposals(None, &[]).await?.into_iter().map(|p| (p.id, p.element)).collect();
        let suggestions: HashMap<String, String> =
            self.inner.store.suggestions(None, &[]).await?.into_iter().map(|s| (s.id, core::element(&s.automation_id))).collect();
        let mut out = Vec::new();
        for e in entries.into_iter().filter(|e| core::SHOWN.contains(&e.action.as_str())) {
            let owner = match core::owner(&e) {
                Owner::Element(el) => Some(el),
                Owner::Lookup(kind, id) => {
                    let known = if kind == "proposal" { proposals.get(&id) } else { suggestions.get(&id) };
                    // One that is gone: the file may still tell.
                    known.cloned().or_else(|| match core::owner(&AuditEntry { subject: String::new(), ..e.clone() }) {
                        Owner::Element(el) => Some(el),
                        _ => None,
                    })
                }
                Owner::Unknown => None,
            };
            if let Some(el) = owner {
                out.push((el, e));
            }
        }
        Ok(out)
    }

    fn name_of(&self, element: &str) -> String {
        let reg = self.registry();
        match element.split_once(':') {
            _ if element == core::ALL_ACTIONS => hangar_core::layout::ACTIONS_FILE.to_string(),
            Some(("automation", id)) => reg.automations.get(id).map_or_else(|| id.to_string(), |a| a.spec.name.clone()),
            Some(("action", id)) => reg.actions.get(id).map_or_else(|| id.to_string(), |a| a.name.clone()),
            Some(("home", _)) => "Alerts".to_string(),
            _ => element.to_string(),
        }
    }

    /// The history of `element` (`automation:<id>`), or of every action and
    /// `actions.yaml` with `action:*`, after the row `before` (an entry id).
    pub async fn history(&self, element: &str, before: Option<&str>) -> Result<History> {
        let all = element == core::ALL_ACTIONS;
        let mut mine: Vec<(String, AuditEntry)> =
            self.owned_entries().await?.into_iter().filter(|(el, _)| if all { el.starts_with("action:") } else { el == element }).collect();
        if let Some(b) = before {
            // Newest first: the page after the row the owner last saw.
            let at = mine.iter().position(|(_, e)| e.id == b).map_or(0, |i| i + 1);
            mine.drain(..at);
        }
        let more = mine.len() > core::PAGE;
        mine.truncate(core::PAGE);
        let measures = self.history_measures(&mine).await;
        // A change's audit row holds counts and ids only: its sentence is in the changes row, read here for its words.
        let mut sentences: HashMap<String, String> = HashMap::new();
        for (_, e) in mine.iter().filter(|(_, e)| e.action.starts_with(core::CHANGE_PREFIX)) {
            if let Some(id) = e.detail.get("change").and_then(serde_json::Value::as_str) {
                if let Ok(Some(c)) = self.inner.store.change(id).await {
                    sentences.insert(id.to_string(), c.sentence);
                }
            }
        }
        // A row made by Fix all safe (#74) names its journal row: it can be undone here while that fix is still applied.
        let fix_ids: Vec<String> = mine
            .iter()
            .filter(|(_, e)| matches!(e.action.as_str(), "definition.fixed" | "definition.tuned"))
            .filter_map(|(_, e)| e.detail.get("fix").and_then(serde_json::Value::as_str).map(String::from))
            .collect();
        let fix_states =
            if fix_ids.is_empty() { Default::default() } else { self.inner.store.batch_fix_states(&fix_ids).await.unwrap_or_default() };
        let rows = mine
            .into_iter()
            .map(|(el, mut e)| {
                if let Some(sentence) = e.detail.get("change").and_then(serde_json::Value::as_str).and_then(|id| sentences.get(id)) {
                    e.detail["sentence"] = serde_json::json!(sentence);
                }
                let from = core::source(&e).filter(|(k, id)| measures.exists.contains(&format!("{k}:{id}")));
                // Only the row that made the change carries how it did.
                let applied = matches!(e.action.as_str(), "definition.evolved" | "definition.tuned");
                let since = from.as_ref().filter(|_| applied).and_then(|(k, id)| measures.since.get(&format!("{k}:{id}")).cloned());
                HistoryRow {
                    id: e.id.clone(),
                    at: e.at,
                    by: core::by(&e),
                    name: self.name_of(&el),
                    element: el,
                    what: core::words(&e),
                    file: core::shown_file(&e),
                    from,
                    since,
                    undo: e
                        .detail
                        .get("fix")
                        .and_then(serde_json::Value::as_str)
                        .and_then(|id| fix_states.get(id))
                        .filter(|(_, state)| state == "applied")
                        .and_then(|(batch, _)| e.detail["fix"].as_str().map(|id| (batch.clone(), id.to_string()))),
                }
            })
            .collect();
        let chain_broken = self
            .cached_health("app")
            .is_some_and(|r| r.checks.iter().any(|c| c.id == "audit" && c.status == hangar_core::enums::CheckStatus::Fail));
        Ok(History { rows, more, chain_broken })
    }

    /// What the shown rows' proposals and suggestions measured, computed once,
    /// without changing anything (no stale checks: a read never writes).
    async fn history_measures(&self, rows: &[(String, AuditEntry)]) -> Measures {
        let mut m = Measures::default();
        let elements: std::collections::BTreeSet<&str> = rows.iter().map(|(el, _)| el.as_str()).collect();
        for el in elements {
            if let Ok(proposals) = self.inner.store.proposals(Some(el), &[]).await {
                for p in &proposals {
                    m.exists.insert(format!("proposal:{}", p.id));
                }
                let accepted: Vec<_> = proposals.into_iter().filter(|p| p.status == ProposalStatus::Accepted).collect();
                if let Ok(measured) = self.measured(el, &accepted).await {
                    for r in measured {
                        if let Some(x) = r.measure {
                            let tone = match x.outcome {
                                hangar_core::analyse::Outcome::Kept => "ok",
                                hangar_core::analyse::Outcome::Worse => "bad",
                                _ => "",
                            };
                            let words = format!(
                                "{} of {} approved as written since, was {} of {}",
                                x.after.as_written, x.after.of, x.before.as_written, x.before.of
                            );
                            m.since.insert(format!("proposal:{}", r.proposal.id), (words, tone));
                        }
                    }
                }
            }
            let sid = el.strip_prefix("automation:").unwrap_or(el);
            let Ok(all) = self.inner.store.suggestions(Some(sid), &[]).await else { continue };
            for s in all {
                let key = format!("suggestion:{}", s.id);
                m.exists.insert(key.clone());
                if s.status != hangar_core::tune::SuggestionStatus::Applied {
                    continue;
                }
                let Ok(v) = self.view(s).await else { continue };
                let words = if let Some(c) = v.contract.as_ref().and_then(|c| c.since) {
                    Some((format!("{} drafts since, {} refused by it", c.0, c.1), ""))
                } else if let Some((runs, refused)) = v.grant_measure {
                    Some((format!("{runs} runs since, {refused} refused a tool it took away"), if refused > 0 { "bad" } else { "ok" }))
                } else {
                    v.measure.map(|t| (format!("{} scheduled runs since, {} found something", t.runs, t.found), ""))
                };
                if let Some(w) = words {
                    m.since.insert(key, w);
                }
            }
        }
        for (_, e) in rows {
            if let Some(("run", id)) = core::source(e)
                && self.inner.store.get_run(&id).await.is_ok()
            {
                m.exists.insert(format!("run:{id}"));
            }
        }
        m
    }
}

#[derive(Default)]
struct Measures {
    exists: std::collections::HashSet<String>,
    since: HashMap<String, (String, &'static str)>,
}
