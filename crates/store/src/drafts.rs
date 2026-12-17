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
}

const COLUMNS: &str = "id, run_id, automation_id, action, target, subject, body, rationale, policy, status, outcome, created_at, decided_at, send_at, nothing_sent, changed, delivery, shadow";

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
    })
}

impl Store {
    pub async fn save_draft(&self, d: Draft) -> Result<()> {
        self.call(move |c| {
            c.execute(
                &format!(
                    "INSERT INTO drafts ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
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
                    d.shadow
                ],
            )?;
            Ok(())
        })
        .await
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
        let id = id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE drafts SET status = ?1, decided_at = COALESCE(decided_at, ?2) WHERE id = ?3 AND status = ?4",
                params![to.as_str(), chrono::Utc::now(), id, from.as_str()],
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
            sql.push_str(" ORDER BY created_at DESC LIMIT ?");
            args.push(Sql::Integer(f.limit.unwrap_or(200).min(5000) as i64));
            let mut stmt = c.prepare(&sql)?;
            Ok(stmt.query_map(params_from_iter(args), from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
}
