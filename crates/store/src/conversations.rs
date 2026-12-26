//! Kept conversations of "Talk it through" (#86): one row per half-finished conversation, so the owner can pick it up
//! later, after a restart too. `state` is the engine's own JSON (the transcript, the checklist, what was spent); the store
//! never reads inside it. Nothing here is a definition: a conversation writes nothing to the home until Save, and a
//! saved, discarded or old one is deleted, so the owner's words and the model's text are not kept longer than they are useful.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::{Result, Store};

/// One kept conversation.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationRow {
    pub id: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub state: String,
}

impl Store {
    /// Make a conversation. It is made once: an id that exists is an error, so nothing is ever brought back by a write.
    pub async fn create_conversation(&self, id: &str, at: DateTime<Utc>, state: &str) -> Result<()> {
        let (id, state) = (id.to_string(), state.to_string());
        self.call(move |c| {
            c.execute("INSERT INTO conversations (id, created_at, updated_at, state) VALUES (?1, ?2, ?2, ?3)", params![id, at, state])?;
            Ok(())
        })
        .await
    }

    /// Replace a conversation's state only if it is still exactly `expected` (compare-and-set on the state itself, never on
    /// a clock): true when this call took it. An UPDATE only: a conversation that was discarded or saved meanwhile is not
    /// there, so nothing comes back, and a second claimer of the same state loses.
    pub async fn swap_conversation(&self, id: &str, expected: &str, at: DateTime<Utc>, state: &str) -> Result<bool> {
        let (id, expected, state) = (id.to_string(), expected.to_string(), state.to_string());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE conversations SET updated_at = ?3, state = ?4 WHERE id = ?1 AND state = ?2",
                params![id, expected, at, state],
            )? == 1)
        })
        .await
    }

    /// One kept conversation.
    pub async fn conversation(&self, id: &str) -> Result<Option<ConversationRow>> {
        let id = id.to_string();
        self.call(move |c| {
            Ok(c.query_row("SELECT id, created_at, updated_at, state FROM conversations WHERE id = ?1", params![id], row).optional()?)
        })
        .await
    }

    /// Every kept conversation, the most recently touched first.
    pub async fn conversations(&self) -> Result<Vec<ConversationRow>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT id, created_at, updated_at, state FROM conversations ORDER BY updated_at DESC, id")?;
            Ok(q.query_map([], row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Forget one. True when it was there.
    pub async fn delete_conversation(&self, id: &str) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| {
            let did = c.execute("DELETE FROM conversations WHERE id = ?1", params![id])? == 1;
            if did {
                crate::empty_log(c);
            }
            Ok(did)
        })
        .await
    }

    /// Forget every one not touched since `before`. Returns how many.
    pub async fn prune_conversations(&self, before: DateTime<Utc>) -> Result<usize> {
        self.call(move |c| {
            let n = c.execute("DELETE FROM conversations WHERE updated_at < ?1", params![before])?;
            if n > 0 {
                crate::empty_log(c);
            }
            Ok(n)
        })
        .await
    }
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ConversationRow> {
    Ok(ConversationRow { id: r.get(0)?, created_at: r.get(1)?, updated_at: r.get(2)?, state: r.get(3)? })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[tokio::test]
    async fn a_conversation_is_made_swapped_listed_and_forgotten_and_never_brought_back_by_a_write() {
        let s = Store::in_memory().expect("store");
        let t0 = Utc::now();
        s.create_conversation("a", t0, "one").await.expect("create");
        s.create_conversation("b", t0 + Duration::minutes(1), "two").await.expect("create");
        assert!(s.create_conversation("a", t0, "again").await.is_err(), "made once");
        assert!(s.swap_conversation("a", "one", t0 + Duration::minutes(2), "three").await.expect("swap"));
        assert!(
            !s.swap_conversation("a", "one", t0 + Duration::minutes(3), "late").await.expect("lost"),
            "the second claim of the same state loses"
        );
        let all = s.conversations().await.expect("list");
        assert_eq!(all.iter().map(|c| (c.id.as_str(), c.state.as_str())).collect::<Vec<_>>(), [("a", "three"), ("b", "two")]);
        assert_eq!(all[0].created_at, t0, "made once, touched after");
        assert!(s.conversation("nope").await.expect("get").is_none());
        assert_eq!(s.prune_conversations(t0 + Duration::minutes(2)).await.expect("prune"), 1, "only b is older");
        assert!(s.delete_conversation("a").await.expect("delete"));
        assert!(!s.delete_conversation("a").await.expect("again"));
        // A write after a discard finds nothing to update and brings nothing back.
        assert!(!s.swap_conversation("a", "three", t0, "revived").await.expect("swap"));
        assert!(s.conversations().await.expect("list").is_empty());
    }
}
