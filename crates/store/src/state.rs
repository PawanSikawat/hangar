//! Small pieces of engine state: trigger cursors, seen events, knowledge
//! freshness, pauses.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use crate::{Result, Store};

/// Where an automation's trigger stands.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TriggerState {
    pub last_fired_at: Option<DateTime<Utc>>,
    pub last_polled_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub paused: bool,
}

/// When a knowledge pack was last refreshed.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct KnowledgeState {
    pub refreshed_at: Option<DateTime<Utc>>,
    pub last_attempt_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

/// The app-wide pause switch's key.
const PAUSE_ALL: &str = "pause_all";

impl Store {
    pub async fn trigger_state(&self, automation_id: &str) -> Result<TriggerState> {
        let id = automation_id.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT last_fired_at, last_polled_at, last_error, paused FROM trigger_state WHERE automation_id = ?",
                [&id],
                |r| Ok(TriggerState { last_fired_at: r.get(0)?, last_polled_at: r.get(1)?, last_error: r.get(2)?, paused: r.get(3)? }),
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

    /// Record an event as seen. Returns true the first time only.
    pub async fn mark_event_seen(&self, automation_id: &str, event_id: &str) -> Result<bool> {
        let (a, e) = (automation_id.to_string(), event_id.to_string());
        self.call(move |c| {
            let n = c.execute(
                "INSERT OR IGNORE INTO seen_events (automation_id, event_id, seen_at) VALUES (?1, ?2, ?3)",
                params![a, e, Utc::now()],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Whether an automation has ever seen an event (the first poll seeds the
    /// cursor instead of starting a run for every historical event).
    pub async fn has_seen_events(&self, automation_id: &str) -> Result<bool> {
        let a = automation_id.to_string();
        self.call(move |c| Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM seen_events WHERE automation_id = ?)", [&a], |r| r.get(0))?)).await
    }

    pub async fn knowledge_state(&self, knowledge_id: &str) -> Result<KnowledgeState> {
        let id = knowledge_id.to_string();
        self.call(move |c| {
            Ok(c.query_row("SELECT refreshed_at, last_attempt_at, error FROM knowledge_state WHERE knowledge_id = ?", [&id], |r| {
                Ok(KnowledgeState { refreshed_at: r.get(0)?, last_attempt_at: r.get(1)?, error: r.get(2)? })
            })
            .optional()?
            .unwrap_or_default())
        })
        .await
    }

    pub async fn set_knowledge_state(&self, knowledge_id: &str, s: KnowledgeState) -> Result<()> {
        let id = knowledge_id.to_string();
        self.call(move |c| {
            c.execute(
                "INSERT INTO knowledge_state (knowledge_id, refreshed_at, last_attempt_at, error) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(knowledge_id) DO UPDATE SET refreshed_at = excluded.refreshed_at,
                   last_attempt_at = excluded.last_attempt_at, error = excluded.error",
                params![id, s.refreshed_at, s.last_attempt_at, s.error],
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
