//! Cases: threads of related runs.

use chrono::{DateTime, Utc};
use hangar_core::enums::CaseStatus;
use hangar_core::model::{Case, CaseClosed, Deadline};
use rusqlite::types::Value as Sql;
use rusqlite::{OptionalExtension, Row, params, params_from_iter};

use crate::codec::{json_opt, to_json, vocab};
use crate::{Result, Store, StoreError};

#[derive(Debug, Clone, Default)]
pub struct CaseFilter {
    pub automation_id: Option<String>,
    pub status: Option<CaseStatus>,
    pub limit: Option<usize>,
    /// Only cases last updated before this moment (the stale check asks in SQL).
    pub updated_before: Option<DateTime<Utc>>,
    /// Only cases with a deadline.
    pub with_deadline: bool,
    /// No limit at all: a check that must see every matching case (#40 Y3-F03).
    pub uncapped: bool,
    /// Only cases closed after this moment, newest closing first (#49).
    pub closed_after: Option<DateTime<Utc>>,
}

const COLUMNS: &str = "id, automation_id, key, title, url, status, created_at, updated_at, closed, deadline";
/// What is read: the saved columns plus the flag, which only `set_case_flag` writes.
const READ: &str = "id, automation_id, key, title, url, status, created_at, updated_at, closed, deadline, flag";

fn from_row(r: &Row<'_>) -> rusqlite::Result<Case> {
    Ok(Case {
        id: r.get("id")?,
        automation_id: r.get("automation_id")?,
        key: r.get("key")?,
        title: r.get("title")?,
        url: crate::codec::url(r, "url")?,
        status: vocab(r, "status")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
        closed: json_opt(r, "closed")?,
        deadline: json_opt(r, "deadline")?,
        flag: r.get("flag")?,
    })
}

impl Store {
    /// Flag a case (or clear its flag with `None`), atomically.
    pub async fn set_case_flag(&self, case_id: &str, flag: Option<String>) -> Result<()> {
        let id = case_id.to_string();
        self.call(move |c| {
            c.execute("UPDATE cases SET flag = ?2 WHERE id = ?1", params![id, flag])?;
            Ok(())
        })
        .await
    }

    /// Clear a case's flag unless an item tagged `tag` of it is still open (#88 T07-F004): decided and written in one
    /// statement, so an item saved meanwhile keeps the flag. True when the flag was cleared.
    pub async fn clear_case_flag_unless_waiting(&self, case_id: &str, tag: &str) -> Result<bool> {
        let (id, tag) = (case_id.to_string(), tag.to_lowercase());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE cases SET flag = NULL WHERE id = ?1 AND NOT EXISTS
                   (SELECT 1 FROM action_items WHERE case_id = ?1 AND status NOT IN ('done', 'dropped')
                      AND EXISTS (SELECT 1 FROM json_each(action_items.tags) WHERE value = ?2))",
                params![id, tag],
            )? == 1)
        })
        .await
    }

    /// Move a case from one status to another, only if it is still in `from`
    /// (a compare-and-set, #40 RUN-F06). `closed` is the closing record (or
    /// `None` when reopening). True if it moved.
    pub async fn set_case_status(
        &self,
        case_id: &str,
        from: CaseStatus,
        to: CaseStatus,
        closed: Option<CaseClosed>,
        at: DateTime<Utc>,
    ) -> Result<bool> {
        let id = case_id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE cases SET status = ?3, closed = ?4, updated_at = ?5 WHERE id = ?1 AND status = ?2",
                params![id, from.as_str(), to.as_str(), closed.as_ref().map(to_json), at],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Note activity on an open case. A case that closed meanwhile stays
    /// closed; false then (#40 RUN-F06).
    pub async fn touch_case(&self, case_id: &str, at: DateTime<Utc>) -> Result<bool> {
        let id = case_id.to_string();
        self.call(move |c| Ok(c.execute("UPDATE cases SET updated_at = ?2 WHERE id = ?1 AND status = 'active'", params![id, at])? == 1))
            .await
    }

    /// Set (or clear) a case's deadline without touching its status. False if
    /// the case is gone.
    pub async fn set_case_deadline(&self, case_id: &str, deadline: Option<Deadline>) -> Result<bool> {
        let id = case_id.to_string();
        self.call(move |c| Ok(c.execute("UPDATE cases SET deadline = ?2 WHERE id = ?1", params![id, deadline.as_ref().map(to_json)])? == 1))
            .await
    }

    /// Remove a case that was opened for an event whose run then could not
    /// start: only while no run belongs to it (#40 RUN-F02). True if removed.
    pub async fn discard_unstarted_case(&self, id: &str) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| {
            let n = c.execute("DELETE FROM cases WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM runs WHERE case_id = ?1)", params![id])?;
            if n == 1 {
                crate::empty_log(c);
            }
            Ok(n == 1)
        })
        .await
    }

    pub async fn save_case(&self, case: Case) -> Result<()> {
        self.call(move |c| {
            c.execute(
                &format!(
                    "INSERT INTO cases ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(id) DO UPDATE SET title = excluded.title, url = excluded.url,
                       status = excluded.status, updated_at = excluded.updated_at, closed = excluded.closed,
                       deadline = excluded.deadline"
                ),
                params![
                    case.id,
                    case.automation_id,
                    case.key,
                    case.title,
                    case.url.as_ref().map(|u| u.as_str()),
                    case.status.as_str(),
                    case.created_at,
                    case.updated_at,
                    case.closed.as_ref().map(to_json),
                    case.deadline.as_ref().map(to_json),
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn get_case(&self, id: &str) -> Result<Case> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row(&format!("SELECT {READ} FROM cases WHERE id = ?"), [&id], from_row)
                .optional()?
                .ok_or_else(|| StoreError::NotFound(format!("case {id}")))
        })
        .await
    }

    /// The case an automation keeps for a source key, if any.
    pub async fn find_case(&self, automation_id: &str, key: &str) -> Result<Option<Case>> {
        let (a, k) = (automation_id.to_string(), key.to_string());
        self.call(move |c| {
            Ok(c.query_row(&format!("SELECT {READ} FROM cases WHERE automation_id = ? AND key = ?"), [&a, &k], from_row).optional()?)
        })
        .await
    }

    /// Every flagged case's id, of one automation or all (never capped:
    /// evidence that leaves one out would count a flagged case).
    pub async fn flagged_case_ids(&self, automation_id: Option<&str>) -> Result<std::collections::HashSet<String>> {
        let a = automation_id.map(str::to_string);
        self.call(move |c| {
            let mut q = c.prepare("SELECT id FROM cases WHERE flag IS NOT NULL AND (?1 IS NULL OR automation_id = ?1)")?;
            let rows = q.query_map(params![a], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub async fn list_cases(&self, f: CaseFilter) -> Result<Vec<Case>> {
        self.call(move |c| {
            let mut sql = format!("SELECT {READ} FROM cases WHERE 1 = 1");
            let mut args: Vec<Sql> = Vec::new();
            if let Some(a) = f.automation_id {
                sql.push_str(" AND automation_id = ?");
                args.push(Sql::Text(a));
            }
            if let Some(s) = f.status {
                sql.push_str(" AND status = ?");
                args.push(Sql::Text(s.as_str().into()));
            }
            if let Some(t) = f.updated_before {
                sql.push_str(" AND updated_at < ?");
                args.push(Sql::Text(t.format("%F %T%.f%:z").to_string()));
            }
            if f.with_deadline {
                sql.push_str(" AND deadline IS NOT NULL");
            }
            let order = if let Some(t) = f.closed_after {
                sql.push_str(" AND closed IS NOT NULL AND julianday(json_extract(closed, '$.at')) > julianday(?)");
                args.push(Sql::Text(t.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)));
                " ORDER BY julianday(json_extract(closed, '$.at')) DESC LIMIT ?"
            } else {
                " ORDER BY updated_at DESC LIMIT ?"
            };
            sql.push_str(order);
            args.push(Sql::Integer(if f.uncapped { -1 } else { f.limit.unwrap_or(200).min(5000) as i64 }));
            let mut stmt = c.prepare(&sql)?;
            Ok(stmt.query_map(params_from_iter(args), from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
}
