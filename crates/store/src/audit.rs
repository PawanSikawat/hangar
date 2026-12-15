//! The audit log: append-only.

use hangar_core::model::AuditEntry;
use rusqlite::types::Value as Sql;
use rusqlite::{Row, params, params_from_iter};

use crate::codec::{json, to_json};
use crate::{Result, Store};

#[derive(Debug, Clone, Default)]
pub struct AuditFilter {
    /// `<kind>:<id>`, or a `<kind>:` prefix.
    pub subject: Option<String>,
    pub actor: Option<String>,
    pub limit: Option<usize>,
}

fn from_row(r: &Row<'_>) -> rusqlite::Result<AuditEntry> {
    Ok(AuditEntry {
        id: r.get("id")?,
        at: r.get("at")?,
        actor: r.get("actor")?,
        action: r.get("action")?,
        subject: r.get("subject")?,
        detail: json(r, "detail")?,
    })
}

impl Store {
    pub async fn audit(&self, e: AuditEntry) -> Result<()> {
        self.call(move |c| {
            c.execute(
                "INSERT INTO audit (id, at, actor, action, subject, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![e.id, e.at, e.actor, e.action, e.subject, to_json(&e.detail)],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn list_audit(&self, f: AuditFilter) -> Result<Vec<AuditEntry>> {
        self.call(move |c| {
            let mut sql = "SELECT id, at, actor, action, subject, detail FROM audit WHERE 1 = 1".to_string();
            let mut args: Vec<Sql> = Vec::new();
            if let Some(s) = f.subject {
                if s.ends_with(':') {
                    sql.push_str(" AND substr(subject, 1, ?) = ?");
                    args.push(Sql::Integer(s.len() as i64));
                } else {
                    sql.push_str(" AND subject = ?");
                }
                args.push(Sql::Text(s));
            }
            if let Some(a) = f.actor {
                sql.push_str(" AND actor = ?");
                args.push(Sql::Text(a));
            }
            sql.push_str(" ORDER BY at DESC, id DESC LIMIT ?");
            args.push(Sql::Integer(f.limit.unwrap_or(300).min(5000) as i64));
            let mut stmt = c.prepare(&sql)?;
            Ok(stmt.query_map(params_from_iter(args), from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
}
