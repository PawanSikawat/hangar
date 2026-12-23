//! Snoozed Inbox rows (#50): a row's key, the moment it returns and what the owner chose about
//! critical alerts meanwhile. Whether a row is hidden is `until > now` at the moment of reading,
//! never a timer, so a Hangar that was stopped through the end of a snooze shows the row again at
//! its next start. A snooze changes only what the list shows and what notifies: nothing here is
//! read by a gate, a hold or a policy. One thing outlives it: a snooze asked for in a chat (`via`, #80) names the chat the
//! draft is offered in again when it ends, once (`reoffered_at`), through the same gate as any offer.

use chrono::{DateTime, Duration, Utc};
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use crate::{Result, Store};

/// Returned snoozes are kept this long, so the row can say it came back.
/// How long a returned snooze is kept (for its note), and how long an expired one that is still not seen is.
pub const KEEP_RETURNED_DAYS: i64 = 7;

/// One snooze.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SnoozeRow {
    /// `draft:<id>`, `need:<key>` or `suggestion:<id>`.
    pub key: String,
    /// The row's kind (`draft`, `need`, `suggestion`), the part of the key before the colon.
    pub kind: String,
    pub until: DateTime<Utc>,
    /// The owner said critical alerts about this row may be silenced too. Off unless said.
    pub silence_critical: bool,
    pub created_at: DateTime<Utc>,
    /// What it was set on: the run that tripped a hold, for example. A different cause (a new hold) is never
    /// covered by it. Empty when the row has no instance of its own.
    pub cause: String,
    /// When it was seen to have ended (the note "snoozed, now back"), once it has.
    pub returned_at: Option<DateTime<Utc>>,
    /// Where it was asked for, when not in the Inbox: `telegram` or `slack` (a short reply, #80). The Inbox shows it
    /// ("snoozed from Slack"), and when the snooze ends it names the chat the draft is offered in again (never a decision: the
    /// offer passes the usual gate).
    pub via: Option<String>,
}

/// Where the re-offer of a returned chat snooze stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reoffer {
    pub settled_at: Option<DateTime<Utc>>,
    pub tries: u32,
    pub after: Option<DateTime<Utc>>,
    /// The chats still to be offered in: those whose live message the snooze closed (`telegram`, `slack`).
    pub on: Vec<String>,
}

fn from_row(r: &Row<'_>) -> rusqlite::Result<SnoozeRow> {
    Ok(SnoozeRow {
        key: r.get("key")?,
        kind: r.get("kind")?,
        until: r.get("until")?,
        silence_critical: r.get::<_, i64>("silence_critical")? != 0,
        created_at: r.get("created_at")?,
        cause: r.get("cause")?,
        returned_at: r.get("returned_at")?,
        via: r.get("via")?,
    })
}

impl Store {
    /// Snooze a row (or change its snooze): replaces any earlier one for the key.
    pub async fn set_snooze(&self, s: SnoozeRow) -> Result<()> {
        self.call(move |c| {
            c.execute(
                "INSERT INTO snoozes (key, kind, until, silence_critical, created_at, cause, returned_at, via) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7)
                 ON CONFLICT(key) DO UPDATE SET kind = excluded.kind, until = excluded.until,
                   silence_critical = excluded.silence_critical, created_at = excluded.created_at, cause = excluded.cause, returned_at = NULL, via = excluded.via,
                   reoffered_at = NULL, reoffer_tries = 0, reoffer_after = NULL, reoffer_on = NULL",
                params![s.key, s.kind, s.until, i64::from(s.silence_critical), s.created_at, s.cause, s.via],
            )?;
            Ok(())
        })
        .await
    }

    /// End a snooze at once (or forget its note). False when there was none.
    pub async fn clear_snooze(&self, key: &str) -> Result<bool> {
        let key = key.to_string();
        self.call(move |c| Ok(c.execute("DELETE FROM snoozes WHERE key = ?1", params![key])? > 0)).await
    }

    /// The snooze on a key that is still running at `now`.
    pub async fn active_snooze(&self, key: &str, now: DateTime<Utc>) -> Result<Option<SnoozeRow>> {
        let key = key.to_string();
        self.call(move |c| {
            Ok(c.query_row("SELECT * FROM snoozes WHERE key = ?1 AND until > ?2", params![key, now], from_row).optional()?)
        })
        .await
    }

    /// Every snooze still running at `now`, the soonest to end first.
    pub async fn active_snoozes(&self, now: DateTime<Utc>) -> Result<Vec<SnoozeRow>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT * FROM snoozes WHERE until > ?1 ORDER BY until, key")?;
            Ok(q.query_map(params![now], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Snoozes that ended and have not been noted yet, and (when asked) the ones noted since
    /// `since`: what "came back" shows.
    pub async fn ended_snoozes(&self, now: DateTime<Utc>) -> Result<Vec<SnoozeRow>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT * FROM snoozes WHERE until <= ?1 ORDER BY until, key")?;
            Ok(q.query_map(params![now], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// A source read cleanly and says these needs are over: the snoozes under `prefix` that `alive` does not vouch for are
    /// deleted. Synchronous, like the registry load, and used only where the source's own read is the proof.
    pub fn end_snoozes_outside(&self, prefix: &str, alive: &dyn Fn(&str) -> bool) -> Result<usize> {
        let conn = self.conn.lock().map_err(|_| crate::StoreError::Task("connection lock poisoned".into()))?;
        let mut q = conn.prepare("SELECT key FROM snoozes WHERE key LIKE ?1")?;
        let gone: Vec<String> = q
            .query_map(params![format!("{prefix}%")], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|k| !alive(k))
            .collect();
        for k in &gone {
            conn.execute("DELETE FROM snoozes WHERE key = ?1", params![k])?;
        }
        Ok(gone.len())
    }

    /// When the episode `key` (a need's) began: now, if none is recorded. Reading it never ends one.
    pub async fn episode_since(&self, key: &str, now: DateTime<Utc>) -> Result<DateTime<Utc>> {
        let key = key.to_string();
        self.call(move |c| {
            c.execute("INSERT OR IGNORE INTO episodes (key, since) VALUES (?1, ?2)", params![key, now])?;
            Ok(c.query_row("SELECT since FROM episodes WHERE key = ?1", params![key], |r| r.get(0))?)
        })
        .await
    }

    /// The episode `key` is over, because the thing that knows said so (a check passed): it is forgotten, and so is
    /// any snooze of the need, which was of that episode.
    pub async fn end_episode(&self, key: &str) -> Result<()> {
        let key = key.to_string();
        self.call(move |c| {
            c.execute("DELETE FROM episodes WHERE key = ?1", params![key])?;
            c.execute("DELETE FROM snoozes WHERE key = ?1", params![format!("need:{key}")])?;
            Ok(())
        })
        .await
    }

    /// The registry was (re)loaded: the episodes under `prefix` whose key `alive` does not vouch for (and that do not
    /// start with `except`) are over, and so are their snoozes. `alive` must say "yes" for anything that might still
    /// exist: only proof that it is gone ends an episode. Synchronous, because the load is: the episode ends at the
    /// moment the load is written, not after it.
    pub fn end_episodes_outside(&self, prefix: &str, alive: &dyn Fn(&str) -> bool, except: &str) -> Result<usize> {
        let conn = self.conn.lock().map_err(|_| crate::StoreError::Task("connection lock poisoned".into()))?;
        let mut q = conn.prepare("SELECT key FROM episodes WHERE key LIKE ?1")?;
        let like = format!("{prefix}%");
        let gone: Vec<String> = q
            .query_map(params![like], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|k| !alive(k) && (except.is_empty() || !k.starts_with(except)))
            .collect();
        for k in &gone {
            conn.execute("DELETE FROM episodes WHERE key = ?1", params![k])?;
            conn.execute("DELETE FROM snoozes WHERE key = ?1", params![format!("need:{k}")])?;
        }
        Ok(gone.len())
    }

    /// Where the re-offer of a returned chat snooze stands (#80): settled (posted, or refused for good), how many posts failed,
    /// and when the next try may be made.
    pub async fn reoffer_state(&self, key: &str) -> Result<Reoffer> {
        let key = key.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT reoffered_at, reoffer_tries, reoffer_after, reoffer_on FROM snoozes WHERE key = ?1",
                params![key],
                |r| {
                    let on: Option<String> = r.get(3)?;
                    Ok(Reoffer {
                        settled_at: r.get(0)?,
                        tries: r.get(1)?,
                        after: r.get(2)?,
                        on: on.unwrap_or_default().split(',').filter(|c| !c.is_empty()).map(str::to_string).collect(),
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
        })
        .await
    }

    /// The chats whose live message a snooze closed, to be offered in again when it ends: added to the running snooze of `key`
    /// (never twice). A snooze that is not running is left alone.
    pub async fn add_reoffer_channels(&self, key: &str, channels: &[String]) -> Result<()> {
        let (key, channels) = (key.to_string(), channels.to_vec());
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let have: Option<Option<String>> = tx
                .query_row("SELECT reoffer_on FROM snoozes WHERE key = ?1 AND reoffered_at IS NULL", params![key], |r| r.get(0))
                .optional()?;
            if let Some(have) = have {
                let mut all: Vec<String> = have.unwrap_or_default().split(',').filter(|c| !c.is_empty()).map(str::to_string).collect();
                for ch in channels {
                    if !all.contains(&ch) {
                        all.push(ch);
                    }
                }
                tx.execute("UPDATE snoozes SET reoffer_on = ?2 WHERE key = ?1", params![key, all.join(",")])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// One chat of a returned snooze is done (offered, or refused for good): it is taken off the list, and the snooze is settled
    /// when none is left. Compare-and-set on the snooze that was loaded, like [`Self::settle_reoffer`].
    pub async fn settle_reoffer_channel(&self, row: &SnoozeRow, channel: &str, at: DateTime<Utc>) -> Result<bool> {
        let (key, until, created, channel) = (row.key.clone(), row.until, row.created_at, channel.to_string());
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let have: Option<Option<String>> = tx
                .query_row(
                    "SELECT reoffer_on FROM snoozes WHERE key = ?1 AND until = ?2 AND created_at = ?3 AND reoffered_at IS NULL",
                    params![key, until, created],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(have) = have else { return Ok(false) };
            let left: Vec<String> =
                have.unwrap_or_default().split(',').filter(|c| !c.is_empty() && *c != channel).map(str::to_string).collect();
            if left.is_empty() {
                tx.execute("UPDATE snoozes SET reoffer_on = NULL, reoffered_at = ?2 WHERE key = ?1", params![key, at])?;
            } else {
                tx.execute("UPDATE snoozes SET reoffer_on = ?2 WHERE key = ?1", params![key, left.join(",")])?;
            }
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// The re-offer is done (offered, or refused for a reason that will not pass): never tried again. Compare-and-set on the
    /// snooze the caller loaded (`row`: its key, `until` and `created_at`): a draft snoozed again meanwhile is a new snooze,
    /// which a stale pass must not settle. True only for the caller that settled it.
    pub async fn settle_reoffer(&self, row: &SnoozeRow, at: DateTime<Utc>) -> Result<bool> {
        let (key, until, created) = (row.key.clone(), row.until, row.created_at);
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE snoozes SET reoffered_at = ?4 WHERE key = ?1 AND until = ?2 AND created_at = ?3 AND reoffered_at IS NULL",
                params![key, until, created, at],
            )? > 0)
        })
        .await
    }

    /// A post failed: how many have, and not to try again before `after`; on the snooze that was loaded, like [`Self::settle_reoffer`].
    pub async fn fail_reoffer(&self, row: &SnoozeRow, tries: u32, after: DateTime<Utc>) -> Result<()> {
        let (key, until, created) = (row.key.clone(), row.until, row.created_at);
        self.call(move |c| {
            c.execute(
                "UPDATE snoozes SET reoffer_tries = ?4, reoffer_after = ?5 WHERE key = ?1 AND until = ?2 AND created_at = ?3 AND reoffered_at IS NULL",
                params![key, until, created, tries, after],
            )?;
            Ok(())
        })
        .await
    }

    /// Note that an ended snooze was seen to have returned. Compare-and-set: true only for the
    /// caller that noted it, so a count is never taken twice. Old notes are dropped.
    pub async fn mark_snooze_returned(&self, key: &str, at: DateTime<Utc>) -> Result<bool> {
        let key = key.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let n =
                tx.execute("UPDATE snoozes SET returned_at = ?2 WHERE key = ?1 AND returned_at IS NULL AND until <= ?2", params![key, at])?;
            tx.execute(
                "DELETE FROM snoozes WHERE returned_at IS NOT NULL AND returned_at < ?1",
                params![at - Duration::days(KEEP_RETURNED_DAYS)],
            )?;
            tx.commit()?;
            Ok(n > 0)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snooze(key: &str, until: DateTime<Utc>) -> SnoozeRow {
        SnoozeRow {
            key: key.into(),
            kind: key.split(':').next().unwrap_or_default().into(),
            until,
            silence_critical: false,
            created_at: Utc::now() - Duration::hours(1),
            cause: String::new(),
            returned_at: None,
            via: None,
        }
    }

    #[tokio::test]
    async fn a_snooze_is_hidden_until_its_time_by_the_clock_it_is_read_with() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        s.set_snooze(snooze("draft:a", now + Duration::hours(2))).await.expect("set");
        s.set_snooze(snooze("need:held:x", now + Duration::hours(1))).await.expect("set");
        assert_eq!(
            s.active_snoozes(now).await.expect("active").iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
            ["need:held:x", "draft:a"]
        );
        // A later read (a restart hours on) sees it ended, with no timer having run.
        let later = now + Duration::minutes(90);
        assert_eq!(s.active_snoozes(later).await.expect("later").len(), 1);
        assert!(s.active_snooze("need:held:x", later).await.expect("one").is_none());
        assert!(s.active_snooze("draft:a", later).await.expect("one").is_some());
        let ended = s.ended_snoozes(later).await.expect("ended");
        assert_eq!(ended.len(), 1);
        assert!(s.mark_snooze_returned("need:held:x", later).await.expect("noted"));
        assert!(!s.mark_snooze_returned("need:held:x", later).await.expect("again"), "noted once");
        assert!(!s.mark_snooze_returned("draft:a", later).await.expect("not ended"), "a running snooze is not noted");
        // Snoozing again replaces it and forgets the note.
        s.set_snooze(snooze("need:held:x", later + Duration::hours(1))).await.expect("again");
        assert!(s.active_snooze("need:held:x", later).await.expect("one").is_some_and(|r| r.returned_at.is_none() && !r.silence_critical));
        assert!(s.clear_snooze("need:held:x").await.expect("cleared"));
        assert!(!s.clear_snooze("need:held:x").await.expect("none"));
    }

    #[tokio::test]
    async fn a_re_offer_is_settled_or_failed_only_on_the_snooze_it_was_loaded_from() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        let mut a = snooze("draft:a", now - Duration::hours(1));
        a.via = Some("telegram".into());
        s.set_snooze(a.clone()).await.expect("first");
        // A pass loaded that row; before it settles it, the owner snoozes the draft again.
        let mut b = snooze("draft:a", now + Duration::hours(3));
        b.created_at = now;
        b.via = Some("slack".into());
        s.set_snooze(b).await.expect("again");
        assert!(!s.settle_reoffer(&a, now).await.expect("settle"), "the stale row settles nothing");
        s.fail_reoffer(&a, 4, now + Duration::hours(1)).await.expect("fail");
        assert_eq!(s.reoffer_state("draft:a").await.expect("state"), Reoffer::default(), "the new snooze is as it was set");
    }

    #[tokio::test]
    async fn an_episode_begins_once_and_ends_only_when_told() {
        let s = Store::in_memory().expect("store");
        let t0 = Utc::now() - Duration::hours(3);
        assert_eq!(s.episode_since("disk", t0).await.expect("begins"), t0);
        assert_eq!(s.episode_since("disk", Utc::now()).await.expect("same"), t0, "reading never starts a new one");
        s.set_snooze(snooze("need:disk", Utc::now() + Duration::hours(1))).await.expect("snooze");
        s.end_episode("disk").await.expect("over");
        assert!(s.active_snooze("need:disk", Utc::now()).await.expect("row").is_none(), "its snooze went with it");
        let t1 = Utc::now();
        assert_eq!(s.episode_since("disk", t1).await.expect("new"), t1, "the next one is a new one");
    }

    #[tokio::test]
    async fn a_load_ends_the_episodes_of_what_is_no_longer_there() {
        let s = Store::in_memory().expect("store");
        let t = Utc::now();
        for k in ["problem:a", "problem:b", "health:vote", "health:gone", "health:app", "health:unreadable-holds", "disk"] {
            s.episode_since(k, t).await.expect("episode");
        }
        s.set_snooze(snooze("need:problem:a", Utc::now() + Duration::hours(1))).await.expect("snooze");
        assert_eq!(s.end_episodes_outside("problem:", &|k| k == "problem:b", "").expect("problems"), 1);
        let alive = |k: &str| k == "health:app" || k == "health:vote";
        assert_eq!(s.end_episodes_outside("health:", &alive, "health:unreadable-").expect("health"), 1, "only the deleted automation's");
        assert!(s.active_snooze("need:problem:a", Utc::now()).await.expect("row").is_none());
        // What is left is still the same episode: reading it again does not start a new one.
        assert_eq!(s.episode_since("problem:b", Utc::now()).await.expect("kept"), t);
        assert_eq!(s.episode_since("disk", Utc::now()).await.expect("untouched"), t);
    }

    #[tokio::test]
    async fn old_notes_are_dropped() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        s.set_snooze(snooze("draft:old", now - Duration::days(9))).await.expect("old");
        assert!(s.mark_snooze_returned("draft:old", now - Duration::days(8)).await.expect("noted"));
        s.set_snooze(snooze("draft:new", now - Duration::hours(1))).await.expect("new");
        assert!(s.mark_snooze_returned("draft:new", now).await.expect("noted"));
        let rows = s.ended_snoozes(now).await.expect("ended");
        assert_eq!(rows.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), ["draft:new"], "a week-old note is gone");
    }
}
