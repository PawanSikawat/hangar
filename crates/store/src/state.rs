//! Small pieces of engine state: trigger cursors, seen events, knowledge
//! freshness, pauses.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use hangar_core::enums::EventOutcome;
use hangar_core::model::EventRecord;

use crate::{Result, Store};

/// Where an automation's trigger stands.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TriggerState {
    pub last_fired_at: Option<DateTime<Utc>>,
    pub last_polled_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    /// Since when its event source has failed, poll after poll (#22).
    /// Written only by [`Store::record_poll`] and [`Store::clear_failing`].
    pub failing_since: Option<DateTime<Utc>>,
    pub paused: bool,
    /// The run this automation is held for after a possible prompt
    /// injection. Separate from `paused` (the owner's own switch); changed
    /// only through `Store::trip` and `Store::release_trip`.
    pub tripped_by: Option<String>,
}

/// When a knowledge pack was last refreshed.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct KnowledgeState {
    pub refreshed_at: Option<DateTime<Utc>>,
    pub last_attempt_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
    /// What the last refresh still waits for the owner to approve (a remote source's Reindex). Not a failure: it is
    /// cleared by the owner's Reindex that fetches it, or by a refresh that finds nothing waiting.
    pub waiting: Option<String>,
    /// The pack's current version (a git commit, or a hash of a folder).
    pub version: Option<String>,
    /// The last versions seen, newest first (at most [`KEEP_VERSIONS`]).
    pub versions: Vec<KnowledgeVersion>,
}

/// How many knowledge versions are remembered.
pub const KEEP_VERSIONS: usize = 7;

/// One version of a knowledge pack and when Hangar first saw it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KnowledgeVersion {
    pub version: String,
    pub since: DateTime<Utc>,
}

impl KnowledgeState {
    /// Record `version` as current; a new one goes on top of the history.
    pub fn observe(&mut self, version: &str, now: DateTime<Utc>) -> bool {
        if self.version.as_deref() == Some(version) {
            return false;
        }
        self.version = Some(version.to_string());
        self.versions.retain(|v| v.version != version);
        self.versions.insert(0, KnowledgeVersion { version: version.to_string(), since: now });
        self.versions.truncate(KEEP_VERSIONS);
        true
    }
}

/// The app-wide pause switch's key.
const PAUSE_ALL: &str = "pause_all";

impl Store {
    pub async fn trigger_state(&self, automation_id: &str) -> Result<TriggerState> {
        let id = automation_id.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT last_fired_at, last_polled_at, last_error, paused, tripped_by, failing_since FROM trigger_state WHERE automation_id = ?",
                [&id],
                |r| {
                    Ok(TriggerState {
                        last_fired_at: r.get(0)?,
                        last_polled_at: r.get(1)?,
                        last_error: r.get(2)?,
                        paused: r.get(3)?,
                        tripped_by: r.get(4)?,
                        failing_since: r.get(5)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
        })
        .await
    }

    pub async fn set_trigger_state(&self, automation_id: &str, s: TriggerState) -> Result<()> {
        let id = automation_id.to_string();
        self.call(move |c| {
            c.execute(
                "INSERT INTO trigger_state (automation_id, last_fired_at, last_polled_at, last_error, paused)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(automation_id) DO UPDATE SET last_fired_at = excluded.last_fired_at,
                   last_polled_at = excluded.last_polled_at, last_error = excluded.last_error, paused = excluded.paused",
                params![id, s.last_fired_at, s.last_polled_at, s.last_error, s.paused],
            )?;
            Ok(())
        })
        .await
    }

    /// Write an automation's trigger state only when it has none: true when this call wrote it. An import claims its
    /// pause this way, so a second process importing the same id never overwrites (and later undoes) the first's row.
    pub async fn claim_trigger_state(&self, automation_id: &str, s: TriggerState) -> Result<bool> {
        let id = automation_id.to_string();
        self.call(move |c| {
            Ok(c.execute(
                "INSERT INTO trigger_state (automation_id, last_fired_at, last_polled_at, last_error, paused)
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(automation_id) DO NOTHING",
                params![id, s.last_fired_at, s.last_polled_at, s.last_error, s.paused],
            )? == 1)
        })
        .await
    }

    /// Set only the owner's pause switch, so a tick's `last_fired_at` written
    /// meanwhile stands (#40 RUN-F09).
    pub async fn set_paused(&self, automation_id: &str, paused: bool) -> Result<()> {
        let id = automation_id.to_string();
        self.call(move |c| {
            c.execute(
                "INSERT INTO trigger_state (automation_id, paused) VALUES (?1, ?2)
                 ON CONFLICT(automation_id) DO UPDATE SET paused = excluded.paused",
                params![id, paused],
            )?;
            Ok(())
        })
        .await
    }

    /// Set only when a schedule last fired, so a pause set meanwhile stands
    /// (#40 RUN-F09).
    pub async fn set_last_fired(&self, automation_id: &str, at: DateTime<Utc>) -> Result<()> {
        let id = automation_id.to_string();
        self.call(move |c| {
            c.execute(
                "INSERT INTO trigger_state (automation_id, last_fired_at, paused) VALUES (?1, ?2, 0)
                 ON CONFLICT(automation_id) DO UPDATE SET last_fired_at = excluded.last_fired_at",
                params![id, at],
            )?;
            Ok(())
        })
        .await
    }

    /// Record a poll's outcome (#22), touching only what a poll owns, so a
    /// pause the owner set meanwhile stands. A failure (`failed`) keeps the
    /// time its failing began, or starts it at `at` when there was none or
    /// the previous poll was before `gap_before` (polling had stopped). A
    /// poll that worked leaves it for [`Store::clear_failing`]. Returns
    /// since when it has failed and whether that was raised.
    pub async fn record_poll(
        &self,
        automation_id: &str,
        at: DateTime<Utc>,
        error: Option<String>,
        failed: bool,
        gap_before: DateTime<Utc>,
    ) -> Result<(Option<DateTime<Utc>>, bool)> {
        let id = automation_id.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                "INSERT INTO trigger_state (automation_id, last_polled_at, last_error, paused, failing_since)
                 VALUES (?1, ?2, ?3, 0, CASE WHEN ?4 THEN ?2 END)
                 ON CONFLICT(automation_id) DO UPDATE SET
                   failing_since = CASE
                     WHEN NOT ?4 THEN trigger_state.failing_since
                     WHEN trigger_state.failing_since IS NULL OR trigger_state.last_polled_at IS NULL
                          OR trigger_state.last_polled_at < ?5 THEN ?2
                     ELSE trigger_state.failing_since END,
                   failing_raised = CASE
                     WHEN ?4 AND (trigger_state.failing_since IS NULL OR trigger_state.last_polled_at IS NULL
                          OR trigger_state.last_polled_at < ?5) THEN 0
                     ELSE trigger_state.failing_raised END,
                   last_polled_at = excluded.last_polled_at, last_error = excluded.last_error
                 RETURNING failing_since, failing_raised",
                params![id, at, error, failed, gap_before],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .await
    }

    /// Claim the one raise of a failing source (#22): true only for the
    /// first caller while it keeps failing, whatever happened to its item.
    pub async fn claim_failing_raised(&self, automation_id: &str, raised: bool) -> Result<bool> {
        let id = automation_id.to_string();
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE trigger_state SET failing_raised = ?2 WHERE automation_id = ?1 AND failing_raised = ?3 AND failing_since IS NOT NULL",
                params![id, raised, !raised],
            )? == 1)
        })
        .await
    }

    /// A failing source works again (#22): no longer failing, nothing raised.
    pub async fn clear_failing(&self, automation_id: &str) -> Result<()> {
        let id = automation_id.to_string();
        self.call(move |c| {
            c.execute("UPDATE trigger_state SET failing_since = NULL, failing_raised = 0 WHERE automation_id = ?1", params![id])?;
            Ok(())
        })
        .await
    }

    /// Hold an automation for `run_id`, atomically. An automation already
    /// held stays held for its first run. Returns the run it is held for.
    pub async fn trip(&self, automation_id: &str, run_id: &str) -> Result<String> {
        let (a, r) = (automation_id.to_string(), run_id.to_string());
        self.call(move |c| {
            c.execute(
                "INSERT INTO trigger_state (automation_id, paused, tripped_by) VALUES (?1, 0, ?2)
                 ON CONFLICT(automation_id) DO UPDATE SET tripped_by = coalesce(trigger_state.tripped_by, excluded.tripped_by)",
                params![a, r],
            )?;
            Ok(c.query_row("SELECT tripped_by FROM trigger_state WHERE automation_id = ?", [&a], |row| row.get::<_, Option<String>>(0))?
                .unwrap_or(r))
        })
        .await
    }

    /// Every held automation and the run it is held for, by automation (#28).
    pub async fn held_automations(&self) -> Result<Vec<(String, String)>> {
        self.call(move |c| {
            let mut st =
                c.prepare("SELECT automation_id, tripped_by FROM trigger_state WHERE tripped_by IS NOT NULL ORDER BY automation_id")?;
            let rows =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await
    }

    /// Release an automation's hold, or hand it to `next` (another run still
    /// waiting for a look), atomically.
    pub async fn release_trip(&self, automation_id: &str, next: Option<String>) -> Result<()> {
        let a = automation_id.to_string();
        self.call(move |c| {
            c.execute("UPDATE trigger_state SET tripped_by = ?2 WHERE automation_id = ?1", params![a, next])?;
            Ok(())
        })
        .await
    }

    /// The signs of a run that tripped, written together so no reader sees one without the other (#88 T07-F004): the hold
    /// (an automation already held stays held for its first run), the flag on the run's case, and the run's items. Any part
    /// may be absent. Returns the run the automation is held for, when it was held here.
    pub async fn record_signs(
        &self,
        hold: Option<(&str, &str)>,
        flag: Option<(&str, &str)>,
        items: Vec<hangar_core::model::ActionItem>,
    ) -> Result<Option<String>> {
        let hold = hold.map(|(a, r)| (a.to_string(), r.to_string()));
        let flag = flag.map(|(case, text)| (case.to_string(), text.to_string()));
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let held = match hold {
                Some((a, r)) => {
                    tx.execute(
                        "INSERT INTO trigger_state (automation_id, paused, tripped_by) VALUES (?1, 0, ?2)
                         ON CONFLICT(automation_id) DO UPDATE SET tripped_by = coalesce(trigger_state.tripped_by, excluded.tripped_by)",
                        params![a, r],
                    )?;
                    tx.query_row("SELECT tripped_by FROM trigger_state WHERE automation_id = ?", [&a], |row| {
                        row.get::<_, Option<String>>(0)
                    })?
                }
                None => None,
            };
            if let Some((case, text)) = flag {
                tx.execute("UPDATE cases SET flag = ?2 WHERE id = ?1", params![case, text])?;
            }
            for i in &items {
                crate::items::write_item(&tx, i)?;
            }
            tx.commit()?;
            Ok(held)
        })
        .await
    }

    /// Lift an automation's hold, deciding from what is stored at this moment (#88 T07-F004): if another run of it still has
    /// an open required item tagged `tag`, the hold passes to that run; otherwise it is cleared. `None` when it was not
    /// held; `Some(next)` otherwise, with the run it now waits for. One transaction: an item saved meanwhile is seen.
    pub async fn lift_hold(&self, automation_id: &str, run_id: &str, tag: &str) -> Result<Option<Option<String>>> {
        let (a, run, tag) = (automation_id.to_string(), run_id.to_string(), tag.to_lowercase());
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let held: Option<String> =
                tx.query_row("SELECT tripped_by FROM trigger_state WHERE automation_id = ?1", [&a], |r| r.get(0)).optional()?.flatten();
            if held.is_none() {
                return Ok(None);
            }
            let next: Option<String> = tx
                .query_row(
                    "SELECT run_id FROM action_items
                      WHERE automation_id = ?1 AND run_id IS NOT NULL AND run_id <> ?2 AND priority = 'required'
                        AND status NOT IN ('done', 'dropped') AND EXISTS (SELECT 1 FROM json_each(action_items.tags) WHERE value = ?3)
                      ORDER BY created_at DESC LIMIT 1",
                    params![a, run, tag],
                    |r| r.get(0),
                )
                .optional()?;
            tx.execute("UPDATE trigger_state SET tripped_by = ?2 WHERE automation_id = ?1", params![a, next])?;
            tx.commit()?;
            Ok(Some(next))
        })
        .await
    }

    /// Record an event as seen. Returns true the first time only.
    pub async fn mark_event_seen(&self, automation_id: &str, event_id: &str) -> Result<bool> {
        let now = self.now();
        let (a, e) = (automation_id.to_string(), event_id.to_string());
        self.call(move |c| {
            let n =
                c.execute("INSERT OR IGNORE INTO seen_events (automation_id, event_id, seen_at) VALUES (?1, ?2, ?3)", params![a, e, now])?;
            Ok(n == 1)
        })
        .await
    }

    /// At startup, forget the claims whose outcome was never recorded (Hangar
    /// stopped between claiming an event and saving its run), so the next poll
    /// sees those events as new (#40 Y3-F07). A claim whose event already has
    /// a run is kept: only its outcome went unrecorded, and forgetting it would
    /// run the event twice (#40 Y3-F07 review). Returns how many.
    pub async fn forget_unrecorded_events(&self) -> Result<usize> {
        self.call(|c| {
            Ok(c.execute(
                "DELETE FROM seen_events WHERE outcome IS NULL AND NOT EXISTS (
                     SELECT 1 FROM runs r WHERE r.automation_id = seen_events.automation_id
                       AND json_extract(r.event, '$.id') = seen_events.event_id)",
                [],
            )?)
        })
        .await
    }

    /// Undo a claim of an event that was not handled (its run could not
    /// start): only while nothing is recorded for it, so the next poll sees
    /// it as new (#40 RUN-F02).
    pub async fn unmark_event_seen(&self, automation_id: &str, event_id: &str) -> Result<()> {
        let (a, e) = (automation_id.to_string(), event_id.to_string());
        self.call(move |c| {
            c.execute("DELETE FROM seen_events WHERE automation_id = ?1 AND event_id = ?2 AND outcome IS NULL", params![a, e])?;
            Ok(())
        })
        .await
    }

    /// Record what happened to a seen event (and the event itself).
    pub async fn record_event(&self, rec: EventRecord) -> Result<()> {
        self.call(move |c| {
            c.execute(
                "INSERT INTO seen_events (automation_id, event_id, seen_at, outcome, title, case_id, run_id, event)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(automation_id, event_id) DO UPDATE SET outcome = excluded.outcome, title = excluded.title,
                   case_id = excluded.case_id, run_id = excluded.run_id, event = coalesce(excluded.event, seen_events.event)",
                params![
                    rec.automation_id,
                    rec.event_id,
                    rec.seen_at,
                    rec.outcome.as_str(),
                    rec.title,
                    rec.case_id,
                    rec.run_id,
                    rec.event.as_ref().map(|e| e.to_string())
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Keep the content of an event seen before contents were stored, so it
    /// can still be run later. Changes nothing for events that have it.
    pub async fn backfill_event(
        &self,
        automation_id: &str,
        event_id: &str,
        title: Option<String>,
        event: &serde_json::Value,
    ) -> Result<()> {
        let (a, e, ev) = (automation_id.to_string(), event_id.to_string(), event.to_string());
        self.call(move |c| {
            c.execute(
                "UPDATE seen_events SET event = ?3, title = coalesce(title, ?4) WHERE automation_id = ?1 AND event_id = ?2 AND event IS NULL",
                params![a, e, ev, title],
            )?;
            Ok(())
        })
        .await
    }

    /// An automation's most recently seen events, newest first.
    pub async fn list_events(&self, automation_id: &str, limit: usize) -> Result<Vec<EventRecord>> {
        let a = automation_id.to_string();
        self.call(move |c| {
            let mut st = c.prepare(
                "SELECT automation_id, event_id, seen_at, outcome, title, case_id, run_id, event FROM seen_events
                 WHERE automation_id = ?1 ORDER BY seen_at DESC, rowid DESC LIMIT ?2",
            )?;
            let rows = st.query_map(params![a, limit as i64], event_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn get_event(&self, automation_id: &str, event_id: &str) -> Result<EventRecord> {
        let (a, e) = (automation_id.to_string(), event_id.to_string());
        self.call(move |c| {
            c.query_row(
                "SELECT automation_id, event_id, seen_at, outcome, title, case_id, run_id, event FROM seen_events WHERE automation_id = ?1 AND event_id = ?2",
                params![a, e],
                event_from_row,
            )
            .optional()?
            .ok_or_else(|| crate::StoreError::NotFound(format!("event {e}")))
        })
        .await
    }

    /// Whether an automation has ever seen an event (the first poll seeds the
    /// cursor instead of starting a run for every historical event).
    pub async fn has_seen_events(&self, automation_id: &str) -> Result<bool> {
        let a = automation_id.to_string();
        self.call(move |c| Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM seen_events WHERE automation_id = ?)", [&a], |r| r.get(0))?)).await
    }

    /// Whether an event source's first successful poll is behind it (#40 RUN-F03).
    pub async fn is_seeded(&self, automation_id: &str) -> Result<bool> {
        let a = automation_id.to_string();
        self.call(move |c| {
            Ok(c.query_row("SELECT seeded FROM trigger_state WHERE automation_id = ?", [&a], |r| r.get::<_, bool>(0))
                .optional()?
                .unwrap_or(false))
        })
        .await
    }

    /// Remember that the first successful poll happened, however many events it found.
    pub async fn mark_seeded(&self, automation_id: &str) -> Result<()> {
        let a = automation_id.to_string();
        self.call(move |c| {
            c.execute(
                "INSERT INTO trigger_state (automation_id, paused, seeded) VALUES (?1, 0, 1)
                 ON CONFLICT(automation_id) DO UPDATE SET seeded = 1",
                [&a],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn knowledge_state(&self, knowledge_id: &str) -> Result<KnowledgeState> {
        let id = knowledge_id.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT refreshed_at, last_attempt_at, error, version, versions, waiting FROM knowledge_state WHERE knowledge_id = ?",
                [&id],
                |r| {
                    Ok(KnowledgeState {
                        refreshed_at: r.get(0)?,
                        last_attempt_at: r.get(1)?,
                        error: r.get(2)?,
                        version: r.get(3)?,
                        versions: r.get::<_, Option<String>>(4)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default(),
                        waiting: r.get(5)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
        })
        .await
    }

    /// Every automation id that has any record at all (a run, a case, a draft, a trigger state, spend, an eval…): an id
    /// like that is never given to a new automation, which would inherit what the old one earned (#89). Shared-change
    /// rows (their `automation_id` is `home:…`) are not records of an automation.
    pub async fn known_automation_ids(&self) -> Result<Vec<String>> {
        const TABLES: &[&str] = &[
            "cases",
            "runs",
            "action_items",
            "drafts",
            "trigger_state",
            "seen_events",
            "spend",
            "eval_sets",
            "suggestions",
            "reminder_feedback",
            "knowledge_gaps",
            "gap_marks",
            "model_trials",
            "autopilot_stops",
            "auto_retries",
            "send_countdowns",
            "changes",
        ];
        self.call(|c| {
            let mut parts: Vec<String> = TABLES
                .iter()
                .map(|t| format!("SELECT automation_id AS a FROM {t} WHERE automation_id IS NOT NULL AND automation_id NOT LIKE 'home:%'"))
                .collect();
            // An alert names its automation directly; what the tuning loop keeps is keyed `automation:<id>`.
            parts.push("SELECT automation AS a FROM alerts WHERE automation IS NOT NULL".into());
            for t in ["proposals", "signals", "skip_offers"] {
                parts.push(format!("SELECT substr(element, 12) AS a FROM {t} WHERE element LIKE 'automation:%'"));
            }
            let sql = parts.join(" UNION ");
            let mut st = c.prepare(&format!("{sql} ORDER BY a"))?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await
    }

    /// Whether anything but its trigger state is recorded for an automation: a run, a draft, a case, spend.
    pub async fn automation_has_history(&self, automation_id: &str) -> Result<bool> {
        let id = automation_id.to_string();
        self.call(move |c| {
            for t in ["cases", "runs", "action_items", "drafts", "spend", "eval_sets", "seen_events"] {
                let found: bool =
                    c.query_row(&format!("SELECT EXISTS (SELECT 1 FROM {t} WHERE automation_id = ?)"), [&id], |r| r.get(0))?;
                if found {
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .await
    }

    /// Forget an automation's trigger state (its pause, its last tick): what an import's undo does for the id it made.
    pub async fn forget_trigger_state(&self, automation_id: &str) -> Result<()> {
        let id = automation_id.to_string();
        self.call(move |c| {
            c.execute("DELETE FROM trigger_state WHERE automation_id = ?", [&id])?;
            Ok(())
        })
        .await
    }

    /// [`Store::forget_trigger_state`], only while the row is still the one an import wrote (its `last_fired_at`): another
    /// process that imported the same id and paused it first keeps its row.
    pub async fn forget_trigger_state_written_at(&self, automation_id: &str, at: DateTime<Utc>) -> Result<bool> {
        let id = automation_id.to_string();
        self.call(
            move |c| Ok(c.execute("DELETE FROM trigger_state WHERE automation_id = ?1 AND last_fired_at = ?2", params![id, at])? == 1),
        )
        .await
    }

    /// Hold a pack for the owner's Reindex (#89), keeping an earlier hold's time. Returns whether this call took the hold.
    pub async fn hold_knowledge(&self, knowledge_id: &str, at: DateTime<Utc>) -> Result<bool> {
        let id = knowledge_id.to_string();
        self.call(move |c| {
            Ok(c.execute("INSERT INTO knowledge_hold (knowledge_id, held_at) VALUES (?1, ?2) ON CONFLICT DO NOTHING", params![id, at])?
                == 1)
        })
        .await
    }

    /// Whether a pack waits for the owner's Reindex.
    pub async fn knowledge_held(&self, knowledge_id: &str) -> Result<bool> {
        let id = knowledge_id.to_string();
        self.call(move |c| Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM knowledge_hold WHERE knowledge_id = ?)", [&id], |r| r.get(0))?))
            .await
    }

    /// Every pack held.
    pub async fn held_knowledge(&self) -> Result<Vec<String>> {
        self.call(|c| {
            let mut st = c.prepare("SELECT knowledge_id FROM knowledge_hold ORDER BY knowledge_id")?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await
    }

    /// Let a pack go (the owner's Reindex). Returns whether this call deleted the hold: only that caller goes on.
    pub async fn release_knowledge(&self, knowledge_id: &str) -> Result<bool> {
        let id = knowledge_id.to_string();
        self.call(move |c| Ok(c.execute("DELETE FROM knowledge_hold WHERE knowledge_id = ?", [&id])? == 1)).await
    }

    pub async fn set_knowledge_state(&self, knowledge_id: &str, s: KnowledgeState) -> Result<()> {
        let id = knowledge_id.to_string();
        self.call(move |c| {
            c.execute(
                "INSERT INTO knowledge_state (knowledge_id, refreshed_at, last_attempt_at, error, version, versions, waiting) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(knowledge_id) DO UPDATE SET refreshed_at = excluded.refreshed_at,
                   last_attempt_at = excluded.last_attempt_at, error = excluded.error,
                   version = excluded.version, versions = excluded.versions, waiting = excluded.waiting",
                params![id, s.refreshed_at, s.last_attempt_at, s.error, s.version, serde_json::to_string(&s.versions).unwrap_or_default(), s.waiting],
            )?;
            Ok(())
        })
        .await
    }

    /// The app-wide kill switch.
    pub async fn paused_all(&self) -> Result<bool> {
        self.call(|c| {
            Ok(c.query_row("SELECT value FROM app_state WHERE key = ?", [PAUSE_ALL], |r| r.get::<_, String>(0))
                .optional()?
                .is_some_and(|v| v == "true"))
        })
        .await
    }

    pub async fn set_paused_all(&self, paused: bool) -> Result<()> {
        self.call(move |c| {
            c.execute(
                "INSERT INTO app_state (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![PAUSE_ALL, paused.to_string()],
            )?;
            Ok(())
        })
        .await
    }

    /// A JSON value kept under `key` (for small records such as AI tool
    /// verifications); `None` when unset.
    pub async fn app_value(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let key = key.to_string();
        self.call(move |c| {
            let raw = c.query_row("SELECT value FROM app_state WHERE key = ?", [&key], |r| r.get::<_, String>(0)).optional()?;
            Ok(raw.and_then(|v| serde_json::from_str(&v).ok()))
        })
        .await
    }

    /// The stored text of an app value as written, not parsed: for a flag that must read a damaged row as set.
    pub async fn app_value_raw(&self, key: &str) -> Result<Option<String>> {
        let key = key.to_string();
        self.call(move |c| Ok(c.query_row("SELECT value FROM app_state WHERE key = ?", [&key], |r| r.get::<_, String>(0)).optional()?))
            .await
    }

    pub async fn set_app_value(&self, key: &str, value: &serde_json::Value) -> Result<()> {
        let (key, value) = (key.to_string(), value.to_string());
        self.call(move |c| {
            c.execute(
                "INSERT INTO app_state (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
            Ok(())
        })
        .await
    }
}

fn event_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<EventRecord> {
    Ok(EventRecord {
        automation_id: r.get(0)?,
        event_id: r.get(1)?,
        seen_at: r.get(2)?,
        // Events seen before outcomes were recorded were the first poll's.
        outcome: r.get::<_, Option<String>>(3)?.and_then(|o| o.parse().ok()).unwrap_or(EventOutcome::Seeded),
        title: r.get(4)?,
        case_id: r.get(5)?,
        run_id: r.get(6)?,
        event: r.get::<_, Option<String>>(7)?.and_then(|e| serde_json::from_str(&e).ok()),
    })
}
