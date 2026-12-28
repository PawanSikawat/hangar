//! Drafts: proposed outward actions.

use hangar_core::enums::DraftStatus;
use hangar_core::model::Draft;
use rusqlite::types::Value as Sql;
use rusqlite::{OptionalExtension, Row, params, params_from_iter};

use crate::codec::{placeholders, vocab};
use crate::{Result, Store, StoreError};

#[derive(Debug, Clone, Default)]
pub struct DraftFilter {
    pub statuses: Vec<DraftStatus>,
    pub run_id: Option<String>,
    pub limit: Option<usize>,
    /// No limit at all: for the recoveries and de-duplication that must see
    /// every draft of a status (#40 Y3-F11).
    pub uncapped: bool,
    /// Only drafts decided after this moment, newest decision first (#49: what went out since).
    pub decided_after: Option<chrono::DateTime<chrono::Utc>>,
    /// Only drafts with this policy (#49: what went out on its own).
    pub policy: Option<hangar_core::enums::Policy>,
    /// Only drafts that are, or are not, shadow drafts.
    pub shadow: Option<bool>,
    /// The id of the oldest draft already shown: only drafts created before it (the Inbox's "Load older").
    pub before: Option<String>,
}

/// One action's drafts for one automation (#23): see
/// [`Store::automation_action_counts`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ActionCount {
    pub action: String,
    /// Drafts that show the automation uses the action.
    pub used: u32,
    pub last_used: Option<chrono::DateTime<chrono::Utc>>,
    /// Drafts its policy refused.
    pub refused: u32,
    /// The run of the latest refused one, and when it was made.
    pub last_refused_run: Option<String>,
    pub last_refused: Option<chrono::DateTime<chrono::Utc>>,
}

/// Where a sent draft went (see [`Store::sent_reach`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentReach {
    pub automation_id: String,
    pub action: String,
    pub target: Option<String>,
    pub delivery: Option<hangar_core::model::DeliveryTarget>,
}

const COLUMNS: &str = "id, run_id, automation_id, action, target, subject, body, rationale, policy, status, outcome, created_at, decided_at, send_at, nothing_sent, changed, delivery, shadow, page";

fn from_row(r: &Row<'_>) -> rusqlite::Result<Draft> {
    Ok(Draft {
        id: r.get("id")?,
        run_id: r.get("run_id")?,
        automation_id: r.get("automation_id")?,
        action: r.get("action")?,
        target: r.get("target")?,
        subject: r.get("subject")?,
        body: r.get("body")?,
        rationale: r.get("rationale")?,
        policy: vocab(r, "policy")?,
        status: vocab(r, "status")?,
        outcome: r.get("outcome")?,
        created_at: r.get("created_at")?,
        decided_at: r.get("decided_at")?,
        send_at: r.get("send_at")?,
        nothing_sent: r.get("nothing_sent")?,
        changed: r.get::<_, Option<String>>("changed")?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
        delivery: r.get::<_, Option<String>>("delivery")?.and_then(|s| serde_json::from_str(&s).ok()),
        shadow: r.get("shadow")?,
        page: r.get::<_, Option<String>>("page")?.and_then(|s| serde_json::from_str(&s).ok()),
    })
}

impl Store {
    pub async fn save_draft(&self, d: Draft) -> Result<()> {
        self.call(move |c| {
            c.execute(
                &format!(
                    "INSERT INTO drafts ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
                     ON CONFLICT(id) DO UPDATE SET target = excluded.target, subject = excluded.subject,
                       body = excluded.body, status = excluded.status, outcome = excluded.outcome,
                       decided_at = excluded.decided_at, send_at = excluded.send_at, nothing_sent = excluded.nothing_sent, changed = excluded.changed"
                ),
                params![
                    d.id,
                    d.run_id,
                    d.automation_id,
                    d.action,
                    d.target,
                    d.subject,
                    d.body,
                    d.rationale,
                    d.policy.as_str(),
                    d.status.as_str(),
                    d.outcome,
                    d.created_at,
                    d.decided_at,
                    d.send_at,
                    d.nothing_sent,
                    (!d.changed.is_empty()).then(|| serde_json::to_string(&d.changed).unwrap_or_default()),
                    d.delivery.as_ref().map(|x| serde_json::to_string(x).unwrap_or_default()),
                    d.shadow,
                    d.page.as_ref().map(|x| serde_json::to_string(x).unwrap_or_default())
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// [`Self::save_draft`] with the digest of the action the draft was proposed against
    /// (`ActionSpec::fingerprint`). Written once: a later save never changes it.
    pub async fn save_draft_for(&self, d: Draft, action_hash: Option<String>) -> Result<()> {
        let id = d.id.clone();
        self.save_draft(d).await?;
        if let Some(h) = action_hash {
            self.call(move |c| {
                c.execute("UPDATE drafts SET action_hash = ?2 WHERE id = ?1 AND action_hash IS NULL", params![id, h])?;
                Ok(())
            })
            .await?;
        }
        Ok(())
    }

    /// The digest of the action as it was when the draft was proposed; `None` for a draft from before it was kept.
    pub async fn draft_action_hash(&self, id: &str) -> Result<Option<String>> {
        let id = id.to_string();
        self.call(move |c| Ok(c.query_row("SELECT action_hash FROM drafts WHERE id = ?1", [id], |r| r.get::<_, Option<String>>(0))?)).await
    }

    /// Record what Hangar read about where a draft goes. The only writer of
    /// `delivery` after the draft is proposed: `update_draft` never touches it.
    pub async fn set_delivery(&self, id: &str, delivery: &hangar_core::model::DeliveryTarget) -> Result<()> {
        let (id, json) = (id.to_string(), serde_json::to_string(delivery).unwrap_or_default());
        self.call(move |c| {
            c.execute("UPDATE drafts SET delivery = ?1 WHERE id = ?2", params![json, id])?;
            Ok(())
        })
        .await
    }

    /// Save a draft's fields only while its status is still `expected`, the
    /// state the caller moved it into. A decision that lands in between (an
    /// Undo, a Send now) is never overwritten. Returns whether it was saved.
    pub async fn update_draft(&self, d: Draft, expected: DraftStatus) -> Result<bool> {
        self.call(move |c| {
            let n = c.execute(
                "UPDATE drafts SET target = ?1, subject = ?2, body = ?3, status = ?4, outcome = ?5, decided_at = ?6, send_at = ?7,
                   nothing_sent = ?8, changed = ?9 WHERE id = ?10 AND status = ?11",
                params![
                    d.target,
                    d.subject,
                    d.body,
                    d.status.as_str(),
                    d.outcome,
                    d.decided_at,
                    d.send_at,
                    d.nothing_sent,
                    (!d.changed.is_empty()).then(|| serde_json::to_string(&d.changed).unwrap_or_default()),
                    d.id,
                    expected.as_str()
                ],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// The owner decided this draft by hand: it was proposed as `auto` and held for them (unchecked, over a limit,
    /// the action switched), and their approval is theirs, not the automation's own send. `policy` is how a draft
    /// was decided, which is what the recap, Today and the autopilot view count by. Returns whether it changed.
    pub async fn decided_by_owner(&self, id: &str) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| Ok(c.execute("UPDATE drafts SET policy = 'approve' WHERE id = ?1 AND policy = 'auto'", params![id])? == 1)).await
    }

    pub async fn get_draft(&self, id: &str) -> Result<Draft> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row(&format!("SELECT {COLUMNS} FROM drafts WHERE id = ?"), [&id], from_row)
                .optional()?
                .ok_or_else(|| StoreError::NotFound(format!("draft {id}")))
        })
        .await
    }

    /// Atomically move a draft from `from` to `to`. Returns false when it was not
    /// in `from` (someone else decided first), so a draft is never acted on twice.
    pub async fn transition_draft(&self, id: &str, from: DraftStatus, to: DraftStatus) -> Result<bool> {
        let now = self.now();
        let id = id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE drafts SET status = ?1, decided_at = COALESCE(decided_at, ?2) WHERE id = ?3 AND status = ?4",
                params![to.as_str(), now, id, from.as_str()],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// The end of one undo window: move a draft from `sending` to `approved`
    /// only while it is still waiting out that window (`send_at`). An Undo
    /// and a new approval start another window, which this one never claims.
    pub async fn claim_send(&self, id: &str, send_at: chrono::DateTime<chrono::Utc>) -> Result<bool> {
        let now = self.now();
        let id = id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE drafts SET status = ?1, decided_at = COALESCE(decided_at, ?2) WHERE id = ?3 AND status = ?4 AND send_at = ?5",
                params![DraftStatus::Approved.as_str(), now, id, DraftStatus::Sending.as_str(), send_at],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Every draft of one action created since `since`, newest first (never
    /// capped: a contract rule must be checked against all of them).
    pub async fn action_drafts(&self, action: &str, since: chrono::DateTime<chrono::Utc>) -> Result<Vec<Draft>> {
        let action = action.to_string();
        self.call(move |c| {
            let mut q =
                c.prepare(&format!("SELECT {COLUMNS} FROM drafts WHERE action = ?1 AND created_at >= ?2 ORDER BY created_at DESC"))?;
            Ok(q.query_map(params![action, since], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// One automation's drafts since `since`, counted per action (#23).
    /// `used` leaves out what says nothing about the actions it uses: eval
    /// runs, runs that tripped or were flagged, flagged cases, drafts its
    /// policy refused and drafts refused at ingest (a contract, bad delivery
    /// details: decided as they were created). A draft the owner rejected
    /// later still counts: the automation did propose it. `refused` counts
    /// drafts its policy refused (an action it may not use, or no action at
    /// all), suspect runs included: that is what an injection looks like.
    pub async fn automation_action_counts(&self, automation_id: &str, since: chrono::DateTime<chrono::Utc>) -> Result<Vec<ActionCount>> {
        let automation_id = automation_id.to_string();
        self.call(move |c| {
            let mut q = c.prepare(
                "WITH d AS (
                    SELECT d.action, d.policy, d.created_at, d.run_id,
                           (d.status = 'rejected' AND d.decided_at = d.created_at) AS at_ingest,
                           (c.flag IS NOT NULL OR EXISTS (SELECT 1 FROM audit a WHERE a.subject = 'run:' || d.run_id
                                AND a.action IN ('run.tripped', 'run.flagged'))) AS suspect
                    FROM drafts d JOIN runs r ON r.id = d.run_id LEFT JOIN cases c ON c.id = r.case_id
                    WHERE d.automation_id = ?1 AND d.created_at >= ?2 AND r.kind = 'real')
                 SELECT action,
                        SUM(policy != 'never' AND NOT at_ingest AND NOT suspect),
                        MAX(CASE WHEN policy != 'never' AND NOT at_ingest AND NOT suspect THEN created_at END),
                        SUM(policy = 'never'),
                        MAX(CASE WHEN policy = 'never' THEN created_at || '|' || run_id END),
                        MAX(CASE WHEN policy = 'never' THEN created_at END)
                 FROM d GROUP BY action ORDER BY action",
            )?;
            let rows = q.query_map(params![automation_id, since], |r| {
                let last_refused: Option<String> = r.get(4)?;
                Ok(ActionCount {
                    action: r.get(0)?,
                    used: r.get::<_, i64>(1)?.try_into().unwrap_or(0),
                    last_used: r.get(2)?,
                    refused: r.get::<_, i64>(3)?.try_into().unwrap_or(0),
                    last_refused_run: last_refused.and_then(|s| s.rsplit_once('|').map(|(_, id)| id.to_string())),
                    last_refused: r.get(5)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Who the drafts that went out reached, without their bodies: one row per distinct (automation, action,
    /// target, delivery), so what it costs follows the people written to and not every draft ever sent.
    pub async fn sent_reach(&self) -> Result<Vec<SentReach>> {
        self.call(move |c| {
            let mut stmt = c.prepare("SELECT DISTINCT automation_id, action, target, delivery FROM drafts WHERE status = ?1")?;
            let rows = stmt.query_map(params![DraftStatus::Sent.as_str()], |r| {
                Ok(SentReach {
                    automation_id: r.get(0)?,
                    action: r.get(1)?,
                    target: r.get(2)?,
                    delivery: r.get::<_, Option<String>>(3)?.and_then(|s| serde_json::from_str(&s).ok()),
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    pub async fn list_drafts(&self, f: DraftFilter) -> Result<Vec<Draft>> {
        self.call(move |c| {
            let mut sql = format!("SELECT {COLUMNS} FROM drafts WHERE 1 = 1");
            let mut args: Vec<Sql> = Vec::new();
            if !f.statuses.is_empty() {
                sql.push_str(&format!(" AND status IN ({})", placeholders(f.statuses.len())));
                args.extend(f.statuses.iter().map(|s| Sql::Text(s.as_str().into())));
            }
            if let Some(r) = f.run_id {
                sql.push_str(" AND run_id = ?");
                args.push(Sql::Text(r));
            }
            if let Some(p) = f.policy {
                sql.push_str(" AND policy = ?");
                args.push(Sql::Text(p.as_str().into()));
            }
            if let Some(s) = f.shadow {
                sql.push_str(" AND shadow = ?");
                args.push(Sql::Integer(i64::from(s)));
            }
            if let Some(b) = f.before {
                sql.push_str(" AND (created_at, id) < (SELECT created_at, id FROM drafts WHERE id = ?)");
                args.push(Sql::Text(b));
            }
            let order = if let Some(t) = f.decided_after {
                sql.push_str(" AND decided_at IS NOT NULL AND julianday(decided_at) > julianday(?)");
                args.push(Sql::Text(t.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)));
                " ORDER BY julianday(decided_at) DESC LIMIT ?"
            } else {
                " ORDER BY created_at DESC, id DESC LIMIT ?"
            };
            sql.push_str(order);
            args.push(Sql::Integer(if f.uncapped { -1 } else { f.limit.unwrap_or(200).min(5000) as i64 }));
            let mut stmt = c.prepare(&sql)?;
            Ok(stmt.query_map(params_from_iter(args), from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
}
