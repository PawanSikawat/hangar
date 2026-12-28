//! Descriptions: who wrote each definition's description, and the content
//! (everything but the description) it was written for.

use chrono::{DateTime, Utc};
use hangar_core::enums::DescSource;
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use crate::codec::vocab;
use crate::{Result, Store};

/// One definition's description record. `subject` is `kind:id`, or
/// `kind:id@automation` for a local skill or guideline.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DescRecord {
    pub subject: String,
    pub source: DescSource,
    /// Hash of the file without its description, when the description was
    /// written (or adopted).
    pub content_hash: String,
    pub written_at: DateTime<Utc>,
    /// The last failed attempt to write one, and when.
    pub error: Option<String>,
    pub attempted_at: Option<DateTime<Utc>>,
}

const COLUMNS: &str = "subject, source, content_hash, written_at, error, attempted_at";

fn from_row(r: &Row<'_>) -> rusqlite::Result<DescRecord> {
    Ok(DescRecord {
        subject: r.get("subject")?,
        source: vocab(r, "source")?,
        content_hash: r.get("content_hash")?,
        written_at: r.get("written_at")?,
        error: r.get("error")?,
        attempted_at: r.get("attempted_at")?,
    })
}

impl Store {
    pub async fn description(&self, subject: &str) -> Result<Option<DescRecord>> {
        let s = subject.to_string();
        self.call(move |c| Ok(c.query_row(&format!("SELECT {COLUMNS} FROM descriptions WHERE subject = ?"), [&s], from_row).optional()?))
            .await
    }

    pub async fn descriptions(&self) -> Result<Vec<DescRecord>> {
        self.call(|c| {
            let mut st = c.prepare(&format!("SELECT {COLUMNS} FROM descriptions ORDER BY subject"))?;
            let rows = st.query_map([], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn save_description(&self, d: DescRecord) -> Result<()> {
        self.call(move |c| {
            c.execute(
                &format!(
                    "INSERT INTO descriptions ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(subject) DO UPDATE SET source = excluded.source, content_hash = excluded.content_hash,
                       written_at = excluded.written_at, error = excluded.error, attempted_at = excluded.attempted_at"
                ),
                params![d.subject, d.source.as_str(), d.content_hash, d.written_at, d.error, d.attempted_at],
            )?;
            Ok(())
        })
        .await
    }

    /// Forget what was recorded about these subjects: an import writes files whose descriptions are the file's own, so a
    /// record left by an earlier file of the same name must not judge them.
    pub async fn forget_descriptions(&self, subjects: &[String]) -> Result<()> {
        let subjects = subjects.to_vec();
        self.call(move |c| {
            for s in &subjects {
                c.execute("DELETE FROM descriptions WHERE subject = ?", [s])?;
            }
            Ok(())
        })
        .await
    }
}
