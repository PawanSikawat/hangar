//! Pages kept in Notion or Confluence (#90): what a draft for a page action holds, and Hangar's own record of the
//! pages it wrote.
//!
//! `drafts.page` is written by [`Store::set_page`] only (`update_draft` never touches it), like `delivery`. The
//! `page_writes` table is the one source for "a page this action created": every move is one compare-and-set
//! statement and the caller acts on whether its own statement took the row (AGENTS.md, rule 8).

use chrono::{DateTime, Utc};
use hangar_core::page::PageWrite;
use rusqlite::{OptionalExtension, Row, params};

use crate::{Result, Store};

/// One page Hangar wrote, by the draft that wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageWriteRow {
    pub draft_id: String,
    pub action: String,
    pub provider: String,
    pub page_id: String,
    /// The write created the page.
    pub created: bool,
    pub at: DateTime<Utc>,
    /// [`hangar_core::page::text_hash`] of the page as read back after the write.
    pub after_hash: Option<String>,
    /// `None`: Undo is still available; `claimed`: an Undo is running; `done`.
    pub undo: Option<String>,
    pub undone_at: Option<DateTime<Utc>>,
}

const COLUMNS: &str = "draft_id, action, provider, page_id, created, at, after_hash, undo, undone_at";

fn from_row(r: &Row<'_>) -> rusqlite::Result<PageWriteRow> {
    Ok(PageWriteRow {
        draft_id: r.get("draft_id")?,
        action: r.get("action")?,
        provider: r.get("provider")?,
        page_id: r.get("page_id")?,
        created: r.get("created")?,
        at: r.get("at")?,
        after_hash: r.get("after_hash")?,
        undo: r.get("undo")?,
        undone_at: r.get("undone_at")?,
    })
}

impl Store {
    /// Record what Hangar read of, or wrote to, the page a draft is for. The only writer of `drafts.page` after the
    /// draft is proposed.
    pub async fn set_page(&self, id: &str, page: &PageWrite) -> Result<()> {
        let (id, json) = (id.to_string(), serde_json::to_string(page).unwrap_or_default());
        self.call(move |c| {
            c.execute("UPDATE drafts SET page = ?1 WHERE id = ?2", params![json, id])?;
            Ok(())
        })
        .await
    }

    /// [`Self::set_page`] only while the draft is still `status`: a check that finishes after the draft was decided, or a
    /// write's record after the draft left `approved`, never overwrites what a later step recorded. Returns whether it was saved.
    pub async fn set_page_while(&self, id: &str, page: &PageWrite, status: hangar_core::enums::DraftStatus) -> Result<bool> {
        let (id, json) = (id.to_string(), serde_json::to_string(page).unwrap_or_default());
        self.call(move |c| {
            Ok(c.execute("UPDATE drafts SET page = ?1 WHERE id = ?2 AND status = ?3", params![json, id, status.as_str()])? == 1)
        })
        .await
    }

    /// Record a page Hangar wrote. One row per draft; a created page once per action. Returns whether this call
    /// recorded it (false: the draft, or that created page, was already recorded).
    pub async fn record_page_write(&self, row: PageWriteRow) -> Result<bool> {
        self.call(move |c| {
            let n = c.execute(
                &format!("INSERT OR IGNORE INTO page_writes ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"),
                params![row.draft_id, row.action, row.provider, row.page_id, row.created, row.at, row.after_hash, row.undo, row.undone_at],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// What Hangar recorded of the write a draft made.
    pub async fn page_write(&self, draft_id: &str) -> Result<Option<PageWriteRow>> {
        let id = draft_id.to_string();
        self.call(move |c| Ok(c.query_row(&format!("SELECT {COLUMNS} FROM page_writes WHERE draft_id = ?1"), [id], from_row).optional()?))
            .await
    }

    /// Whether `action` created this page and it was not taken back since.
    pub async fn is_own_page(&self, action: &str, provider: &str, page_id: &str) -> Result<bool> {
        let (action, provider, page_id) = (action.to_string(), provider.to_string(), page_id.to_string());
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM page_writes WHERE action = ?1 AND provider = ?2 AND page_id = ?3 AND created = 1
                                  AND undo IS NOT 'done')",
                params![action, provider, page_id],
                |r| r.get(0),
            )?)
        })
        .await
    }

    /// The pages `action` created and has not taken back, newest first.
    pub async fn own_pages(&self, action: &str, provider: &str) -> Result<Vec<PageWriteRow>> {
        let (action, provider) = (action.to_string(), provider.to_string());
        self.call(move |c| {
            let mut q = c.prepare(&format!(
                "SELECT {COLUMNS} FROM page_writes WHERE action = ?1 AND provider = ?2 AND created = 1 AND undo IS NOT 'done' ORDER BY at DESC"
            ))?;
            Ok(q.query_map(params![action, provider], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Every page write an action made, newest first.
    pub async fn page_writes_of(&self, action: &str) -> Result<Vec<PageWriteRow>> {
        let action = action.to_string();
        self.call(move |c| {
            let mut q = c.prepare(&format!("SELECT {COLUMNS} FROM page_writes WHERE action = ?1 ORDER BY at DESC"))?;
            Ok(q.query_map(params![action], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Fix what the page read as after the write, once it is known.
    pub async fn set_after_hash(&self, draft_id: &str, hash: &str) -> Result<()> {
        let (id, hash) = (draft_id.to_string(), hash.to_string());
        self.call(move |c| {
            c.execute("UPDATE page_writes SET after_hash = ?1 WHERE draft_id = ?2", params![hash, id])?;
            Ok(())
        })
        .await
    }

    /// Claim the Undo of a write: only the first caller gets it, and only while Undo has not been done.
    pub async fn claim_page_undo(&self, draft_id: &str) -> Result<bool> {
        let id = draft_id.to_string();
        self.call(move |c| Ok(c.execute("UPDATE page_writes SET undo = 'claimed' WHERE draft_id = ?1 AND undo IS NULL", [id])? == 1)).await
    }

    /// End a claimed Undo: `done`, or released when the page certainly was not touched (the claim can be made again).
    pub async fn finish_page_undo(&self, draft_id: &str, done: bool) -> Result<bool> {
        let (id, now) = (draft_id.to_string(), self.now());
        self.call(move |c| {
            let n = if done {
                c.execute(
                    "UPDATE page_writes SET undo = 'done', undone_at = ?2 WHERE draft_id = ?1 AND undo = 'claimed'",
                    params![id, now],
                )?
            } else {
                c.execute("UPDATE page_writes SET undo = NULL WHERE draft_id = ?1 AND undo = 'claimed'", [id])?
            };
            Ok(n == 1)
        })
        .await
    }

    /// Drop the page text a draft kept (what Hangar read, for the diff and for Undo) from drafts that were decided before
    /// `before`: the owner's page content is not kept longer than an Undo can use it. Returns how many drafts changed.
    pub async fn purge_page_texts(&self, before: DateTime<Utc>) -> Result<usize> {
        self.call(move |c| {
            // What a read-back differed by is the page's own text too: dropped with the rest.
            let changed = c.execute(
                "UPDATE drafts SET changed = NULL
                  WHERE page IS NOT NULL AND changed IS NOT NULL AND status NOT IN ('pending', 'sending', 'approved')
                    AND julianday(COALESCE(json_extract(page, '$.written.at'), decided_at, created_at)) < julianday(?1)",
                params![before],
            )?;
            let texts = c.execute(
                "UPDATE drafts SET page = json_remove(page, '$.base.text', '$.base.raw')
                  WHERE page IS NOT NULL AND status NOT IN ('pending', 'sending', 'approved')
                    AND (json_extract(page, '$.base.text') IS NOT NULL OR json_extract(page, '$.base.raw') IS NOT NULL)
                    AND julianday(COALESCE(json_extract(page, '$.written.at'), decided_at, created_at)) < julianday(?1)",
                params![before],
            )?;
            Ok(texts.max(changed))
        })
        .await
    }
}
