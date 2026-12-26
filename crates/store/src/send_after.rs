//! Countdowns of "send unless you stop it" (#75): one row per draft, ever, kept so a countdown survives a restart.
//!
//! Every move is one compare-and-set `UPDATE` and the caller acts on whether its own update took the row (AGENTS.md,
//! rule 8): two passes, a Stop and an Approve cannot all win. The primary key makes "one countdown per draft" the
//! database's, so a draft put back in the Inbox (stopped, undone, restored after a restart) never counts down again.
//! Times are stored, never timers; the engine reads them on its `Clock`.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use crate::{Result, Store};

/// The states a countdown is still live in.
const LIVE: &str = "('awaiting', 'running', 'paused', 'firing')";

/// One draft's countdown.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Countdown {
    pub draft_id: String,
    pub automation_id: String,
    pub action: String,
    pub delay_secs: u64,
    /// `awaiting`, `running`, `paused`, `firing`, then the ends: `sent`, `stopped`, `approved`, `ended`, `undone`, `undone_off`.
    pub state: String,
    pub created_at: DateTime<Utc>,
    /// When a notification first reached the owner, and through which channel (`macos` is this computer).
    pub delivered_at: Option<DateTime<Utc>>,
    pub delivered_via: Option<String>,
    /// The draft's `seen` fingerprint when it was shown: a countdown starts only on a draft that still matches it.
    pub delivered_seen: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    /// The draft's `seen` fingerprint when it started: what the owner could see from then on.
    pub seen: Option<String>,
    pub due_at: Option<DateTime<Utc>>,
    /// What a pause keeps.
    pub remaining_secs: Option<i64>,
    /// The last pass that saw it count.
    pub checked_at: Option<DateTime<Utc>>,
    /// Why it is paused: `quiet`, `away` or `paused`.
    pub paused_for: Option<String>,
    pub ended_at: Option<DateTime<Utc>>,
    pub why: Option<String>,
}

impl Countdown {
    /// Whether it can still send or be stopped.
    pub fn is_live(&self) -> bool {
        matches!(self.state.as_str(), "awaiting" | "running" | "paused" | "firing")
    }
}

fn from_row(r: &Row<'_>) -> rusqlite::Result<Countdown> {
    Ok(Countdown {
        draft_id: r.get("draft_id")?,
        automation_id: r.get("automation_id")?,
        action: r.get("action")?,
        delay_secs: r.get::<_, i64>("delay_secs")?.try_into().unwrap_or(0),
        state: r.get("state")?,
        created_at: r.get("created_at")?,
        delivered_at: r.get("delivered_at")?,
        delivered_via: r.get("delivered_via")?,
        delivered_seen: r.get("delivered_seen")?,
        started_at: r.get("started_at")?,
        seen: r.get("seen")?,
        due_at: r.get("due_at")?,
        remaining_secs: r.get("remaining_secs")?,
        checked_at: r.get("checked_at")?,
        paused_for: r.get("paused_for")?,
        ended_at: r.get("ended_at")?,
        why: r.get("why")?,
    })
}

impl Store {
    /// Give a draft its countdown, waiting for a notification to reach the owner. True when this call made the row.
    pub async fn add_countdown(
        &self,
        draft_id: &str,
        automation_id: &str,
        action: &str,
        delay_secs: u64,
        at: DateTime<Utc>,
    ) -> Result<bool> {
        let (d, a, x) = (draft_id.to_string(), automation_id.to_string(), action.to_string());
        let delay = i64::try_from(delay_secs).unwrap_or(i64::MAX);
        self.call(move |c| {
            let n = c.execute(
                "INSERT INTO send_countdowns (draft_id, automation_id, action, delay_secs, state, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'awaiting', ?5) ON CONFLICT DO NOTHING",
                params![d, a, x, delay, at],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// A draft's countdown, if it ever had one.
    pub async fn countdown(&self, draft_id: &str) -> Result<Option<Countdown>> {
        let d = draft_id.to_string();
        self.call(move |c| Ok(c.query_row("SELECT * FROM send_countdowns WHERE draft_id = ?1", params![d], from_row).optional()?)).await
    }

    /// The countdowns of these drafts that exist, for a list.
    pub async fn countdowns_of(&self, draft_ids: Vec<String>) -> Result<Vec<Countdown>> {
        self.call(move |c| {
            let mut out = Vec::new();
            for id in &draft_ids {
                if let Some(x) = c.query_row("SELECT * FROM send_countdowns WHERE draft_id = ?1", params![id], from_row).optional()? {
                    out.push(x);
                }
            }
            Ok(out)
        })
        .await
    }

    /// Every countdown that can still send or be stopped, oldest first.
    pub async fn live_countdowns(&self) -> Result<Vec<Countdown>> {
        self.call(move |c| {
            let mut q = c.prepare(&format!("SELECT * FROM send_countdowns WHERE state IN {LIVE} ORDER BY created_at, draft_id"))?;
            Ok(q.query_map([], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The countdowns in `state`.
    pub async fn countdowns_in(&self, state: &str) -> Result<Vec<Countdown>> {
        let state = state.to_string();
        self.call(move |c| {
            let mut q = c.prepare("SELECT * FROM send_countdowns WHERE state = ?1 ORDER BY created_at, draft_id")?;
            Ok(q.query_map(params![state], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// A notification reached the owner: the first one is kept. True when this call set it.
    pub async fn note_countdown_delivered(&self, draft_id: &str, at: DateTime<Utc>, via: &str, seen: Option<&str>) -> Result<bool> {
        let (d, v, s) = (draft_id.to_string(), via.to_string(), seen.map(str::to_string));
        self.call(move |c| {
            let n = c.execute(
                "UPDATE send_countdowns SET delivered_at = ?2, delivered_via = ?3, delivered_seen = ?4
                  WHERE draft_id = ?1 AND state = 'awaiting' AND delivered_at IS NULL",
                params![d, at, v, s],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// What was shown is not what the draft is any more: forget the showing, so the countdown waits for a fresh open or
    /// offer. True when this call cleared it.
    pub async fn clear_countdown_delivery(&self, draft_id: &str) -> Result<bool> {
        let d = draft_id.to_string();
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE send_countdowns SET delivered_at = NULL, delivered_via = NULL, delivered_seen = NULL
                  WHERE draft_id = ?1 AND state = 'awaiting' AND delivered_at IS NOT NULL",
                params![d],
            )? == 1)
        })
        .await
    }

    /// The owner opened the draft in the Inbox while a countdown whose chat Stop is gone (or whose chat connection is down, so
    /// it never started) waits: the Inbox is its Stop now.
    pub async fn rehome_countdown_to_inbox(&self, draft_id: &str, seen: &str) -> Result<bool> {
        let (d, s) = (draft_id.to_string(), seen.to_string());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE send_countdowns SET delivered_via = 'inbox', delivered_seen = ?2
                  WHERE draft_id = ?1 AND delivered_via IS NOT 'inbox'
                    AND (state IN ('running', 'paused') OR (state = 'awaiting' AND delivered_at IS NOT NULL))",
                params![d, s],
            )? == 1)
        })
        .await
    }

    /// Start counting: only a countdown a notification reached, from `awaiting`. True when this call started it.
    pub async fn start_countdown(&self, draft_id: &str, seen: &str, now: DateTime<Utc>, due: DateTime<Utc>) -> Result<bool> {
        let (d, s) = (draft_id.to_string(), seen.to_string());
        self.call(move |c| {
            let n = c.execute(
                "UPDATE send_countdowns SET state = 'running', started_at = ?2, seen = ?3, due_at = ?4, checked_at = ?2
                  WHERE draft_id = ?1 AND state = 'awaiting' AND delivered_at IS NOT NULL",
                params![d, now, s, due],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Note that a pass saw a running countdown count at `now`. True when it is still running.
    pub async fn touch_countdown(&self, draft_id: &str, now: DateTime<Utc>) -> Result<bool> {
        let d = draft_id.to_string();
        self.call(move |c| {
            Ok(c.execute("UPDATE send_countdowns SET checked_at = ?2 WHERE draft_id = ?1 AND state = 'running'", params![d, now])? == 1)
        })
        .await
    }

    /// Stop counting without ending: what is left is kept. True when this call paused it.
    pub async fn pause_countdown(&self, draft_id: &str, remaining_secs: i64, for_: &str) -> Result<bool> {
        let (d, f) = (draft_id.to_string(), for_.to_string());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE send_countdowns SET state = 'paused', remaining_secs = ?2, paused_for = ?3, due_at = NULL
                  WHERE draft_id = ?1 AND state = 'running'",
                params![d, remaining_secs, f],
            )? == 1)
        })
        .await
    }

    /// Count again from what was kept. True when this call resumed it.
    pub async fn resume_countdown(&self, draft_id: &str, now: DateTime<Utc>, due: DateTime<Utc>) -> Result<bool> {
        let d = draft_id.to_string();
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE send_countdowns SET state = 'running', due_at = ?3, checked_at = ?2, paused_for = NULL
                  WHERE draft_id = ?1 AND state = 'paused'",
                params![d, now, due],
            )? == 1)
        })
        .await
    }

    /// Take a countdown whose time is up to send it. True only for the one caller whose update took it.
    pub async fn claim_countdown_fire(&self, draft_id: &str, now: DateTime<Utc>) -> Result<bool> {
        let d = draft_id.to_string();
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE send_countdowns SET state = 'firing', checked_at = ?2
                  WHERE draft_id = ?1 AND state = 'running' AND due_at <= ?2",
                params![d, now],
            )? == 1)
        })
        .await
    }

    /// End a live countdown as `state` (`sent`, `stopped`, `approved`, `ended`), with why. True when this call ended it.
    pub async fn end_countdown(&self, draft_id: &str, state: &str, why: Option<&str>, now: DateTime<Utc>) -> Result<bool> {
        self.end_countdown_from(draft_id, &["awaiting", "running", "paused", "firing"], state, why, now).await
    }

    /// End a countdown that is `firing` (the one that claimed it) as `state`.
    pub async fn end_countdown_firing(&self, draft_id: &str, state: &str, why: Option<&str>, now: DateTime<Utc>) -> Result<bool> {
        self.end_countdown_from(draft_id, &["firing"], state, why, now).await
    }

    /// End a countdown that has not started to send (a Stop or an owner's decision cannot take a send already made).
    pub async fn end_countdown_waiting(&self, draft_id: &str, state: &str, why: Option<&str>, now: DateTime<Utc>) -> Result<bool> {
        self.end_countdown_from(draft_id, &["awaiting", "running", "paused"], state, why, now).await
    }

    async fn end_countdown_from(&self, draft_id: &str, from: &[&str], state: &str, why: Option<&str>, now: DateTime<Utc>) -> Result<bool> {
        let (d, s, w) = (draft_id.to_string(), state.to_string(), why.map(str::to_string));
        let from = from.iter().map(|f| format!("'{f}'")).collect::<Vec<_>>().join(", ");
        self.call(move |c| {
            Ok(c.execute(
                &format!(
                    "UPDATE send_countdowns SET state = ?2, why = ?3, ended_at = ?4, due_at = NULL
                      WHERE draft_id = ?1 AND state IN ({from})"
                ),
                params![d, s, w, now],
            )? == 1)
        })
        .await
    }

    /// The owner undid a send this countdown made: `sent` -> `undone`. True when this call did.
    pub async fn countdown_undone(&self, draft_id: &str) -> Result<bool> {
        let (d, now) = (draft_id.to_string(), self.now());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE send_countdowns SET state = 'undone', ended_at = COALESCE(ended_at, ?2) WHERE draft_id = ?1 AND state IN ('sent', 'firing')",
                params![d, now],
            )? == 1)
        })
        .await
    }

    /// A draft a countdown sent is waiting again by another route than its Undo: `sent` -> `returned`, so a later Undo of
    /// the owner's own approval is never taken for the countdown's. True when this call did.
    pub async fn close_sent_countdown(&self, draft_id: &str, why: &str, now: DateTime<Utc>) -> Result<bool> {
        let (d, w) = (draft_id.to_string(), why.to_string());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE send_countdowns SET state = 'returned', why = ?2, ended_at = ?3 WHERE draft_id = ?1 AND state IN ('sent', 'firing')",
                params![d, w, now],
            )? == 1)
        })
        .await
    }

    /// The step was switched back in the file: `undone` -> `undone_off`.
    pub async fn countdown_switched_off(&self, draft_id: &str) -> Result<bool> {
        let d = draft_id.to_string();
        self.call(move |c| {
            Ok(c.execute("UPDATE send_countdowns SET state = 'undone_off' WHERE draft_id = ?1 AND state = 'undone'", params![d])? == 1)
        })
        .await
    }

    /// Whether the last send this action's countdown made was undone and the step is still not switched back: while
    /// it is, no new countdown starts (the switch-back failed, and fails closed).
    pub async fn countdown_undone_pending(&self, automation_id: &str, action: &str) -> Result<bool> {
        let (a, x) = (automation_id.to_string(), action.to_string());
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM send_countdowns WHERE automation_id = ?1 AND action = ?2 AND state = 'undone')",
                params![a, x],
                |r| r.get(0),
            )?)
        })
        .await
    }

    /// The drafts whose countdown sent them since `since` (an undone one went too), newest first.
    pub async fn countdown_sent_since(&self, since: DateTime<Utc>) -> Result<Vec<String>> {
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT draft_id FROM send_countdowns WHERE state IN ('sent', 'undone', 'undone_off') AND ended_at >= ?1
                  ORDER BY ended_at DESC LIMIT 500",
            )?;
            Ok(q.query_map(params![since], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Since `since`: how many of this action's countdowns sent and how many were stopped.
    pub async fn countdown_counts(&self, automation_id: &str, action: &str, since: DateTime<Utc>) -> Result<(usize, usize)> {
        let (a, x) = (automation_id.to_string(), action.to_string());
        self.call(move |c| {
            let n = |states: &str| -> rusqlite::Result<usize> {
                c.query_row(
                    &format!(
                        "SELECT count(*) FROM send_countdowns WHERE automation_id = ?1 AND action = ?2 AND ended_at >= ?3
                            AND state IN {states}"
                    ),
                    params![a, x, since],
                    |r| r.get::<_, i64>(0),
                )
                .map(|v| usize::try_from(v).unwrap_or(0))
            };
            Ok((n("('sent', 'undone', 'undone_off')")?, n("('stopped')")?))
        })
        .await
    }
}
