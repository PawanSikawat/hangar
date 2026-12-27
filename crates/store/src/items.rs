//! Action items.

use hangar_core::enums::{ItemStatus, Owner, Priority};
use hangar_core::model::ActionItem;
use rusqlite::types::Value as Sql;
use rusqlite::{OptionalExtension, Row, params, params_from_iter};

use crate::codec::{Day, json, placeholders, to_json, vocab};
use crate::{Result, Store, StoreError};

/// Which items to list. Empty fields match everything.
#[derive(Debug, Clone, Default)]
pub struct ItemFilter {
    pub run_id: Option<String>,
    pub case_id: Option<String>,
    pub automation_id: Option<String>,
    pub statuses: Vec<ItemStatus>,
    pub owners: Vec<Owner>,
    pub priorities: Vec<Priority>,
    pub tag: Option<String>,
    /// Substring of the title or detail (case-insensitive).
    pub text: Option<String>,
    pub limit: Option<usize>,
}

impl ItemFilter {
    /// Items still needing something done.
    pub fn unresolved() -> Self {
        Self { statuses: vec![ItemStatus::Open, ItemStatus::InProgress, ItemStatus::Blocked], ..Self::default() }
    }
}

const COLUMNS: &str = "id, run_id, case_id, automation_id, title, detail, priority, owner, status, tags, due, source_url, how, prompt, blocked_on, drop_reason, triage, created_at, updated_at, resolved_at";

fn from_row(r: &Row<'_>) -> rusqlite::Result<ActionItem> {
    Ok(ActionItem {
        id: r.get("id")?,
        run_id: r.get("run_id")?,
        case_id: r.get("case_id")?,
        automation_id: r.get("automation_id")?,
        title: r.get("title")?,
        detail: r.get("detail")?,
        priority: vocab(r, "priority")?,
        owner: vocab(r, "owner")?,
        status: vocab(r, "status")?,
        tags: json(r, "tags")?,
        due: r.get::<_, Option<Day>>("due")?.map(|d| d.0),
        source_url: crate::codec::url(r, "source_url")?,
        how: r.get("how")?,
        prompt: r.get("prompt")?,
        blocked_on: r.get("blocked_on")?,
        drop_reason: r.get("drop_reason")?,
        triage: json(r, "triage")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
        resolved_at: r.get("resolved_at")?,
    })
}

/// Where the owner changed what triage set (#14 slice 8): values only.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TriageCorrection {
    pub item_id: String,
    pub field: String,
    pub claude: String,
    pub yours: String,
    pub at: chrono::DateTime<chrono::Utc>,
}

/// Insert an item, or update everything but its id, origin and creation.
pub(crate) fn write_item(c: &rusqlite::Connection, i: &ActionItem) -> rusqlite::Result<usize> {
    c.execute(
        &format!(
            "INSERT INTO action_items ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)
             ON CONFLICT(id) DO UPDATE SET
               title = excluded.title, detail = excluded.detail, priority = excluded.priority,
               owner = excluded.owner, status = excluded.status, tags = excluded.tags, due = excluded.due,
               source_url = excluded.source_url, how = excluded.how, prompt = excluded.prompt,
               blocked_on = excluded.blocked_on, drop_reason = excluded.drop_reason,
               triage = excluded.triage, updated_at = excluded.updated_at, resolved_at = excluded.resolved_at,
               once_key = CASE WHEN excluded.status IN ('done', 'dropped') THEN NULL ELSE action_items.once_key END"
        ),
        params![
            i.id,
            i.run_id,
            i.case_id,
            i.automation_id,
            i.title,
            i.detail,
            i.priority.as_str(),
            i.owner.as_str(),
            i.status.as_str(),
            to_json(&i.tags),
            i.due.map(|d| d.format("%Y-%m-%d").to_string()),
            i.source_url.as_ref().map(|u| u.as_str()),
            i.how,
            i.prompt,
            i.blocked_on,
            i.drop_reason,
            to_json(&i.triage),
            i.created_at,
            i.updated_at,
            i.resolved_at,
        ],
    )
}

/// [`Store::save_item_once`]'s statement: the plain insert, which does nothing when the key (or the id) is taken.
fn write_item_once(c: &rusqlite::Connection, i: &ActionItem, key: &str) -> rusqlite::Result<bool> {
    let n = c.execute(
        &format!(
            "INSERT INTO action_items ({COLUMNS}, once_key) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
             ON CONFLICT DO NOTHING"
        ),
        params![
            i.id,
            i.run_id,
            i.case_id,
            i.automation_id,
            i.title,
            i.detail,
            i.priority.as_str(),
            i.owner.as_str(),
            i.status.as_str(),
            to_json(&i.tags),
            i.due.map(|d| d.format("%Y-%m-%d").to_string()),
            i.source_url.as_ref().map(|u| u.as_str()),
            i.how,
            i.prompt,
            i.blocked_on,
            i.drop_reason,
            to_json(&i.triage),
            i.created_at,
            i.updated_at,
            i.resolved_at,
            key,
        ],
    )?;
    Ok(n == 1)
}

impl Store {
    pub async fn save_item(&self, item: ActionItem) -> Result<()> {
        self.save_items(vec![item]).await
    }

    /// Save an item that is raised once while it is unresolved, whoever asks (`key`): an insert that does nothing when an
    /// unresolved item holds the key, so two processes settling at once raise one. `true` when this call made the row, and
    /// only then is the caller the one that said it. A resolved item gives its key up, so the next occurrence is new
    /// (#88 mcr-7).
    pub async fn save_item_once(&self, item: ActionItem, key: &str) -> Result<bool> {
        let key = key.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let made = write_item_once(&tx, &item, &key)?;
            tx.commit()?;
            Ok(made)
        })
        .await
    }

    /// Claim a once-only notice (`key`, see [`Store::claim_once`]) and save its items in one transaction: the claim is
    /// kept only when the items are, so a save that fails (a full disk) loses no notice, the next attempt makes it. `true`
    /// when this call took the claim and saved the items; `false` (nothing written) when the notice was already given.
    pub async fn save_items_claiming_once(&self, items: Vec<ActionItem>, key: &str, at: chrono::DateTime<chrono::Utc>) -> Result<bool> {
        let key = key.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let n = tx.execute("INSERT INTO once (key, at) VALUES (?1, ?2) ON CONFLICT DO NOTHING", rusqlite::params![key, at])?;
            if n != 1 {
                return Ok(false);
            }
            for i in &items {
                write_item(&tx, i)?;
            }
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// Save several items in one transaction.
    pub async fn save_items(&self, items: Vec<ActionItem>) -> Result<()> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for i in &items {
                write_item(&tx, i)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Read an item, change it with `f` and save it, in one transaction, so
    /// nothing written in between is overwritten (decisions are
    /// compare-and-set). Gives back the item after and before; `f`'s refusal
    /// changes nothing.
    pub async fn modify_item<F>(&self, id: &str, f: F) -> Result<std::result::Result<(ActionItem, ActionItem), String>>
    where
        F: FnOnce(&mut ActionItem) -> std::result::Result<(), String> + Send + 'static,
    {
        let id = id.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let before = tx
                .query_row(&format!("SELECT {COLUMNS} FROM action_items WHERE id = ?"), [&id], from_row)
                .optional()?
                .ok_or_else(|| StoreError::NotFound(format!("action item {id}")))?;
            let mut item = before.clone();
            if let Err(why) = f(&mut item) {
                return Ok(Err(why));
            }
            write_item(&tx, &item)?;
            tx.commit()?;
            Ok(Ok((item, before)))
        })
        .await
    }

    /// Record (or, with `None`, clear) where the owner changed what triage
    /// set on one field of an item (#14 slice 8).
    pub async fn set_triage_correction(&self, item_id: &str, field: &str, value: Option<(String, String)>) -> Result<()> {
        let now = self.now();
        let (id, field) = (item_id.to_string(), field.to_string());
        self.call(move |c| {
            match value {
                Some((claude, yours)) => c.execute(
                    "INSERT INTO triage_corrections (item_id, field, claude, yours, at) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(item_id, field) DO UPDATE SET yours = excluded.yours, at = excluded.at",
                    params![id, field, claude, yours, now],
                )?,
                None => c.execute("DELETE FROM triage_corrections WHERE item_id = ?1 AND field = ?2", params![id, field])?,
            };
            Ok(())
        })
        .await
    }

    /// Forget an item's corrections (it was triaged again, or deleted).
    pub async fn clear_triage_corrections(&self, item_id: &str) -> Result<()> {
        let id = item_id.to_string();
        self.call(move |c| {
            c.execute("DELETE FROM triage_corrections WHERE item_id = ?1", [&id])?;
            Ok(())
        })
        .await
    }

    /// Corrections since `since`: item, field, the value triage set, the owner's, when.
    pub async fn triage_corrections(&self, since: chrono::DateTime<chrono::Utc>) -> Result<Vec<TriageCorrection>> {
        self.call(move |c| {
            let mut st = c.prepare("SELECT item_id, field, claude, yours, at FROM triage_corrections WHERE at >= ?1 ORDER BY at DESC")?;
            let rows = st.query_map(params![since], |r| {
                Ok(TriageCorrection { item_id: r.get(0)?, field: r.get(1)?, claude: r.get(2)?, yours: r.get(3)?, at: r.get(4)? })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        })
        .await
    }

    pub async fn get_item(&self, id: &str) -> Result<ActionItem> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row(&format!("SELECT {COLUMNS} FROM action_items WHERE id = ?"), [&id], from_row)
                .optional()?
                .ok_or_else(|| StoreError::NotFound(format!("action item {id}")))
        })
        .await
    }

    pub async fn delete_item(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        self.call(move |c| match c.execute("DELETE FROM action_items WHERE id = ?", [&id])? {
            0 => Err(StoreError::NotFound(format!("action item {id}"))),
            _ => {
                crate::empty_log(c);
                Ok(())
            }
        })
        .await
    }

    /// Every item whose triage is still pending, however many there are
    /// (startup settles them all, #40 X1-F09).
    pub async fn pending_triage_items(&self) -> Result<Vec<String>> {
        self.call(|c| {
            let mut st = c.prepare("SELECT id FROM action_items WHERE json_extract(triage, '$.state') = 'pending'")?;
            let ids = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(ids)
        })
        .await
    }

    /// Items, most urgent first: unresolved before resolved, then by priority,
    /// due date and age.
    pub async fn list_items(&self, f: ItemFilter) -> Result<Vec<ActionItem>> {
        self.call(move |c| {
            let mut sql = format!("SELECT {COLUMNS} FROM action_items WHERE 1 = 1");
            let mut args: Vec<Sql> = Vec::new();
            for (col, v) in [("run_id", f.run_id), ("case_id", f.case_id), ("automation_id", f.automation_id)] {
                if let Some(v) = v {
                    sql.push_str(&format!(" AND {col} = ?"));
                    args.push(Sql::Text(v));
                }
            }
            let mut any_of = |col: &str, vals: Vec<&'static str>| {
                if !vals.is_empty() {
                    sql.push_str(&format!(" AND {col} IN ({})", placeholders(vals.len())));
                    args.extend(vals.into_iter().map(|v| Sql::Text(v.into())));
                }
            };
            any_of("status", f.statuses.iter().map(|s| s.as_str()).collect());
            any_of("owner", f.owners.iter().map(|s| s.as_str()).collect());
            any_of("priority", f.priorities.iter().map(|s| s.as_str()).collect());
            if let Some(tag) = f.tag {
                sql.push_str(" AND EXISTS (SELECT 1 FROM json_each(action_items.tags) WHERE value = ?)");
                args.push(Sql::Text(tag.to_lowercase()));
            }
            if let Some(text) = f.text.filter(|t| !t.trim().is_empty()) {
                sql.push_str(" AND (instr(lower(title), ?) > 0 OR instr(lower(detail), ?) > 0)");
                let t = text.trim().to_lowercase();
                args.push(Sql::Text(t.clone()));
                args.push(Sql::Text(t));
            }
            sql.push_str(
                " ORDER BY CASE WHEN status IN ('done', 'dropped') THEN 1 ELSE 0 END,
                   CASE priority WHEN 'required' THEN 0 WHEN 'recommended' THEN 1 ELSE 2 END,
                   due IS NULL, due, created_at DESC LIMIT ?",
            );
            args.push(Sql::Integer(f.limit.unwrap_or(500).min(5000) as i64));
            let mut stmt = c.prepare(&sql)?;
            Ok(stmt.query_map(params_from_iter(args), from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Items with no run and no automation whose triage finished, however many items there are.
    pub async fn triaged_hand_items(&self) -> Result<Vec<ActionItem>> {
        self.call(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLUMNS} FROM action_items WHERE run_id IS NULL AND automation_id IS NULL
                 AND json_extract(triage, '$.state') = 'done'"
            ))?;
            Ok(st.query_map([], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The titles of the items with these ids (an id with no item has no entry).
    pub async fn item_titles(&self, ids: &[String]) -> Result<std::collections::HashMap<String, String>> {
        let ids = ids.to_vec();
        self.call(move |c| {
            let mut out = std::collections::HashMap::new();
            for chunk in ids.chunks(500) {
                let mut st = c.prepare(&format!("SELECT id, title FROM action_items WHERE id IN ({})", placeholders(chunk.len())))?;
                for row in st.query_map(params_from_iter(chunk.iter()), |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
                    let (id, title) = row?;
                    out.insert(id, title);
                }
            }
            Ok(out)
        })
        .await
    }

    /// Items made by hand (no run) created in `[from, to]`, oldest first.
    pub async fn hand_items(&self, from: chrono::DateTime<chrono::Utc>, to: chrono::DateTime<chrono::Utc>) -> Result<Vec<ActionItem>> {
        self.call(move |c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLUMNS} FROM action_items WHERE run_id IS NULL AND created_at >= ?1 AND created_at <= ?2 ORDER BY created_at"
            ))?;
            Ok(st.query_map(params![from, to], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Every tag in use, with how many unresolved items carry it.
    pub async fn item_tags(&self) -> Result<Vec<(String, u64)>> {
        self.call(|c| {
            let mut stmt = c.prepare(
                "SELECT j.value, COUNT(*) FROM action_items, json_each(action_items.tags) j
                 WHERE status NOT IN ('done', 'dropped') GROUP BY j.value ORDER BY COUNT(*) DESC, j.value",
            )?;
            Ok(stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
}
