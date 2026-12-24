//! The one notification record per alert and channel (#68). A row of `alert_deliveries` holds the alert's notification
//! to a channel in whatever form it takes, and every path (the alert, the delivery check, the release of what quiet
//! hours held, the digest, the sweep) is a compare-and-set on it:
//!
//! ```text
//!   (none) --open_slot--> pending | offering | digest | low | quiet | suppressed | offered   (the slot, a unique index, decides who)
//!   digest | low | quiet | failed | dropped --take--> offering   (a release, or the delivery check, offers it)
//!   sent (only when `unoffered`: no offer was tried) --take--> offering   (the delivery check upgrades it; `folded` and
//!                                                                          `digested` are told and never upgraded)
//!   digest | low | quiet --take--> pending            (a critical one is sent now)
//!   digesting --take--> offering --step--> digesting   (the pass offers a row it claimed; a refused post leaves it in the pass)
//!   offering --offered--> offered                     (posted: the message is the notification)
//!   offering --step--> pending | digest | low | quiet | suppressed | dropped
//!                                                      (the post failed: the claimer delivers or re-holds it under its claim)
//!   offering --give_back--> `was`                      (a claim that took an existing row gives it back; refused for a fresh one)
//!   pending --settle--> sent | failed | dropped
//!   digesting --finish_batch--> digested | held again | failed      (by the pass's batch id)
//!   pending | offering | digesting --take_stale / reset_stale_digesting--> the sweeper, when `claimed_at` is past the lease
//! ```
//!
//! Every claim has its own token (`holder`, the engine's id and a fresh one per claim), and the rows of a plain send or an
//! offer move only while their holder is that token (`step`, `settle`, `offered`, `give_back`, `bind_offer`): a statement that
//! changed no row says it lost, and the caller then delivers nothing and settles nothing. The rows of a digest pass are
//! claimed together under one token and a per-pass batch id, and settle by that batch id (`finish_batch`), which no other
//! claim shares; a sweep takes them back only by lease.

use chrono::{DateTime, Duration, Utc};
use hangar_core::alerts::ChannelKind;
use rusqlite::{OptionalExtension, params};

use crate::alerts::{Delivery, delivery_from};
use crate::{AlertRow, Result, Store};

/// How long a claim may stand with nothing settled before its holder is taken to have died: the longest a holder is
/// busy with one row (three attempts with their waits, a slow chat) with a wide margin; a digest pass touches its claims
/// after claiming and after each channel's send.
pub const CLAIM_LEASE_MINUTES: i64 = 15;

/// The states in which someone is finishing the row.
pub const CLAIMED: [&str; 3] = ["pending", "offering", "digesting"];

/// A row as the record keeps it: the delivery, who holds it and since when, and where it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    pub delivery: Delivery,
    pub holder: Option<String>,
    pub claimed_at: Option<DateTime<Utc>>,
    /// The state the row was in when it was claimed: where a claim that cannot finish returns it.
    pub was: Option<String>,
    /// The chat offer that is (or was being made as) the notification.
    pub offer_id: Option<String>,
    pub message_ref: Option<String>,
    /// A plain message given because no offer was tried: the delivery check may upgrade it to an offer.
    pub unoffered: bool,
}

/// What opening the slot of an alert and channel found.
#[derive(Debug, Clone, PartialEq)]
pub enum Slot {
    /// This call inserted the row: the notification is its to finish (or, for a held row, to leave held).
    Won(Delivery),
    /// The row was there already: whoever made it answers for it.
    Taken(Box<Notification>),
}

fn notification_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<Notification> {
    Ok(Notification {
        delivery: delivery_from(r)?,
        holder: r.get("holder")?,
        claimed_at: r.get("claimed_at")?,
        was: r.get("was")?,
        offer_id: r.get("offer_id")?,
        message_ref: r.get("message_ref")?,
        unoffered: r.get::<_, i64>("unoffered")? != 0,
    })
}

fn claimed(state: &str) -> bool {
    CLAIMED.contains(&state)
}

impl Store {
    /// Make the one row of this alert and channel in `d.state`, claimed by `holder` when that state is a claim. The unique
    /// slot decides: [`Slot::Taken`] carries the row that is there, and the caller delivers nothing.
    pub async fn open_slot(&self, d: Delivery, holder: &str, unoffered: bool) -> Result<Slot> {
        let holder = holder.to_string();
        let now = self.now();
        self.call(move |c| {
            let slot = format!("{}|{}", d.alert_id, d.channel.as_str());
            let own = claimed(&d.state) || d.state == "offering";
            let n = c.execute(
                "INSERT INTO alert_deliveries (id, alert_id, channel, kind, state, attempts, code, at, next_try, automation, held_as, slot, holder, claimed_at, unoffered)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, CASE WHEN ?5 IN ('digest', 'low', 'quiet') THEN ?5 END, ?11, ?12, ?13, ?14)
                 ON CONFLICT(slot) DO NOTHING",
                params![
                    d.id,
                    d.alert_id,
                    d.channel.as_str(),
                    d.kind.as_str(),
                    d.state,
                    d.attempts,
                    d.code,
                    d.at,
                    d.next_try,
                    d.automation,
                    slot,
                    own.then_some(holder.as_str()),
                    own.then_some(now),
                    i64::from(unoffered)
                ],
            )?;
            if n == 1 {
                return Ok(Slot::Won(d));
            }
            let there = c.query_row("SELECT * FROM alert_deliveries WHERE slot = ?1", params![slot], notification_from)?;
            Ok(Slot::Taken(Box::new(there)))
        })
        .await
    }

    /// The row of an alert and channel, when there is one.
    pub async fn notification(&self, alert_id: &str, channel: ChannelKind) -> Result<Option<Notification>> {
        let slot = format!("{alert_id}|{}", channel.as_str());
        self.call(move |c| {
            Ok(c.query_row("SELECT * FROM alert_deliveries WHERE slot = ?1", params![slot], notification_from).optional()?)
        })
        .await
    }

    /// The approval alert last raised for a draft: what the delivery check (which has no alert in hand) delivers for.
    pub async fn approval_alert_of(&self, draft_id: &str) -> Result<Option<AlertRow>> {
        let link = format!("inbox/{draft_id}");
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT * FROM alerts WHERE kind = 'approval' AND link = ?1 ORDER BY at DESC, rowid DESC LIMIT 1",
                params![link],
                crate::alerts::alert_from,
            )
            .optional()?)
        })
        .await
    }

    /// Claim the row: move it from one of `from` to `to` for `holder`, remembering the state it was in. The one statement
    /// decides, so of two callers only one gets `true`. `owned_by`: only while that holder still holds it (a claim of
    /// the caller's own that it moves on).
    pub async fn take(&self, id: &str, from: &[&str], to: &str, holder: &str, owned_by: Option<&str>) -> Result<bool> {
        let (id, to, holder) = (id.to_string(), to.to_string(), holder.to_string());
        let owned_by = owned_by.map(str::to_string);
        let from: Vec<String> = from.iter().map(|s| (*s).to_string()).collect();
        let now = self.now();
        self.call(move |c| {
            let marks = (0..from.len()).map(|i| format!("?{}", i + 6)).collect::<Vec<_>>().join(", ");
            let sql = format!(
                "UPDATE alert_deliveries SET was = state, state = ?2, holder = ?3, claimed_at = ?4
                  WHERE id = ?1 AND (?5 IS NULL OR holder = ?5) AND state IN ({marks})"
            );
            let mut args: Vec<&dyn rusqlite::ToSql> = vec![&id, &to, &holder, &now, &owned_by];
            args.extend(from.iter().map(|s| s as &dyn rusqlite::ToSql));
            Ok(c.execute(&sql, args.as_slice())? == 1)
        })
        .await
    }

    /// The holder moves its row on: `from` to `to`, only while it is still the holder in `from`. `release` gives the claim
    /// up (a row that is waiting again, or settled); otherwise the claim goes on in `to` with a fresh lease.
    pub async fn step(&self, id: &str, holder: &str, from: &str, to: &str, release: bool) -> Result<bool> {
        let (id, holder, from, to) = (id.to_string(), holder.to_string(), from.to_string(), to.to_string());
        let now = self.now();
        self.call(move |c| {
            let n = if release {
                c.execute(
                    "UPDATE alert_deliveries SET state = ?4, holder = NULL, claimed_at = NULL, was = NULL, held_as = CASE WHEN ?4 IN ('digest', 'low', 'quiet') THEN ?4 ELSE held_as END
                      WHERE id = ?1 AND state = ?3 AND holder = ?2",
                    params![id, holder, from, to],
                )?
            } else {
                c.execute(
                    "UPDATE alert_deliveries SET state = ?4, claimed_at = ?5 WHERE id = ?1 AND state = ?3 AND holder = ?2",
                    params![id, holder, from, to, now],
                )?
            };
            Ok(n == 1)
        })
        .await
    }

    /// Give a claimed row back to the state it was claimed from (`was`), when the holder could not do what it claimed it
    /// for; false when the holder no longer holds it, or the row was made by this claim (it was nothing before).
    pub async fn give_back(&self, id: &str, holder: &str, from: &str) -> Result<bool> {
        let (id, holder, from) = (id.to_string(), holder.to_string(), from.to_string());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE alert_deliveries SET state = was, was = NULL, holder = NULL, claimed_at = NULL
                  WHERE id = ?1 AND state = ?3 AND holder = ?2 AND was IS NOT NULL",
                params![id, holder, from],
            )? == 1)
        })
        .await
    }

    /// The holder of a `pending` row records how its send ended (`sent`, `failed`, `dropped`); only the holder can.
    pub async fn settle(&self, id: &str, holder: &str, to: &str, attempts: u32, code: u32) -> Result<bool> {
        let (id, holder, to) = (id.to_string(), holder.to_string(), to.to_string());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE alert_deliveries SET state = ?3, attempts = ?4, code = ?5, next_try = NULL, claimed_at = NULL, was = NULL
                  WHERE id = ?1 AND state = 'pending' AND holder = ?2",
                params![id, holder, to, attempts, code],
            )? == 1)
        })
        .await
    }

    /// The holder of an `offering` row records that the message was posted: the row is the offer's notification.
    pub async fn offered(&self, id: &str, holder: &str, message_ref: &str) -> Result<bool> {
        let (id, holder, m) = (id.to_string(), holder.to_string(), message_ref.to_string());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE alert_deliveries SET state = 'offered', message_ref = ?3, was = NULL, claimed_at = NULL
                  WHERE id = ?1 AND state = 'offering' AND holder = ?2",
                params![id, holder, m],
            )? == 1)
        })
        .await
    }

    /// The holder of an `offering` row records which offer carries its buttons, before anything is posted, so a sweeper
    /// that takes the row over can close the offer too.
    pub async fn bind_offer(&self, id: &str, holder: &str, offer_id: &str) -> Result<bool> {
        let (id, holder, offer) = (id.to_string(), holder.to_string(), offer_id.to_string());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE alert_deliveries SET offer_id = ?3 WHERE id = ?1 AND state = 'offering' AND holder = ?2",
                params![id, holder, offer],
            )? == 1)
        })
        .await
    }

    /// Take over the claims past the lease (a start passes `cutoff` in the future, and `not_held_by` the engine's own prefix, so it
    /// never takes a claim this engine is making now): rows in `states` claimed before `cutoff` move to `holder` with a fresh
    /// lease, each by its own compare-and-set on who held it and since when, so of two sweepers only one gets a row.
    /// Returns the rows this call took.
    pub async fn take_stale(
        &self,
        states: &[&str],
        cutoff: DateTime<Utc>,
        holder: &str,
        not_held_by: Option<&str>,
    ) -> Result<Vec<Notification>> {
        let (holder, states) = (holder.to_string(), states.iter().map(|s| (*s).to_string()).collect::<Vec<_>>());
        let not_held_by = not_held_by.map(str::to_string);
        let now = self.now();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let mut out = vec![];
            for st in &states {
                // The claim as written (text), so the statement below compares exactly what it read.
                let rows: Vec<(String, String, String, Option<DateTime<Utc>>)> = {
                    let mut q = tx.prepare(
                        "SELECT id, ifnull(holder, ''), ifnull(claimed_at, ''), claimed_at FROM alert_deliveries WHERE state = ?1",
                    )?;
                    q.query_map(params![st], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?
                };
                let mine = |h: &str| not_held_by.as_deref().is_some_and(|p| !p.is_empty() && h.starts_with(p));
                for (id, was_holder, was_at, _) in rows.into_iter().filter(|r| r.3.is_none_or(|at| at < cutoff) && !mine(&r.1)) {
                    let won = tx.execute(
                        "UPDATE alert_deliveries SET holder = ?2, claimed_at = ?3
                          WHERE id = ?1 AND state = ?4 AND ifnull(holder, '') = ?5 AND ifnull(claimed_at, '') = ?6",
                        params![id, holder, now, st, was_holder, was_at],
                    )?;
                    if won == 1 {
                        out.push(tx.query_row("SELECT * FROM alert_deliveries WHERE id = ?1", params![id], notification_from)?);
                    }
                }
            }
            tx.commit()?;
            Ok(out)
        })
        .await
    }

    /// The summaries a pass claimed under `holder` are still being sent: their lease starts again.
    pub async fn touch_held(&self, holder: &str) -> Result<()> {
        let holder = holder.to_string();
        let now = self.now();
        self.call(move |c| {
            c.execute("UPDATE alert_deliveries SET claimed_at = ?2 WHERE holder = ?1 AND state = 'digesting'", params![holder, now])?;
            Ok(())
        })
        .await
    }

    /// Summaries claimed before `cutoff` whose holder never settled them wait again, as at a start but only for a claim past
    /// its lease (another process on the home may be sending its own). A claim of the day reopens the day. Returns the rows.
    pub async fn reset_stale_digesting(&self, cutoff: DateTime<Utc>) -> Result<usize> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute(
                "UPDATE alert_channels SET digest_on = NULL WHERE channel IN
                   (SELECT DISTINCT channel FROM alert_deliveries WHERE state = 'digesting' AND batch LIKE 'day:%' AND julianday(ifnull(claimed_at, '1970-01-01')) < julianday(?1))",
                params![cutoff],
            )?;
            let n = tx.execute(
                "UPDATE alert_deliveries SET state = coalesce(held_as, 'digest'), batch = NULL, holder = NULL, claimed_at = NULL
                  WHERE state = 'digesting' AND julianday(ifnull(claimed_at, '1970-01-01')) < julianday(?1)",
                params![cutoff],
            )?;
            tx.commit()?;
            Ok(n)
        })
        .await
    }

    /// Drop the pre-#68 copies of the delivery and offer tables once they are 30 days old (`kept_copies`): they hold chat ids and
    /// message references that nothing reads. Run at each start. The names come from the table Hangar itself filled, and
    /// only the two it made are ever dropped.
    pub async fn drop_expired_copies(&self) -> Result<usize> {
        let now = self.now();
        self.call(move |c| {
            let due: Vec<String> = {
                let mut q = c.prepare("SELECT name FROM kept_copies WHERE julianday(drop_after) < julianday(?1)")?;
                q.query_map(params![now], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
            };
            let mut dropped = 0;
            for name in due.into_iter().filter(|n| matches!(n.as_str(), "alert_deliveries_pre68" | "remote_offers_pre68")) {
                c.execute(&format!("DROP TABLE IF EXISTS {name}"), [])?;
                c.execute("DELETE FROM kept_copies WHERE name = ?1", params![name])?;
                dropped += 1;
            }
            Ok(dropped)
        })
        .await
    }

    /// The cutoff for a lease at `now`.
    pub fn lease_cutoff(now: DateTime<Utc>) -> DateTime<Utc> {
        now - Duration::minutes(CLAIM_LEASE_MINUTES)
    }

    /// Make a draft unreadable (tests): its status is a word no status is, so reading it is an error and not "not found".
    #[cfg(feature = "test-support")]
    pub async fn corrupt_draft(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        self.call(move |c| {
            c.execute("UPDATE drafts SET status = 'bogus' WHERE id = ?1", params![id])?;
            Ok(())
        })
        .await
    }

    /// Make snoozes unwritable (tests): the table is renamed, so a snooze fails after every read that comes before it has passed.
    #[cfg(feature = "test-support")]
    pub async fn break_snoozes(&self) -> Result<()> {
        self.call(|c| {
            c.execute("ALTER TABLE snoozes RENAME TO snoozes_broken", [])?;
            Ok(())
        })
        .await
    }

    /// Make every claim `minutes` older (tests): a holder that died that long ago.
    #[cfg(feature = "test-support")]
    pub async fn age_claims(&self, minutes: i64) -> Result<()> {
        self.call(move |c| {
            let rows: Vec<(String, DateTime<Utc>)> = {
                let mut q = c.prepare("SELECT id, claimed_at FROM alert_deliveries WHERE claimed_at IS NOT NULL")?;
                q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
            };
            for (id, at) in rows {
                c.execute("UPDATE alert_deliveries SET claimed_at = ?1 WHERE id = ?2", params![at - Duration::minutes(minutes), id])?;
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn copies(s: &Store) -> Vec<String> {
        s.call(|c| {
            let mut q = c.prepare("SELECT name FROM sqlite_master WHERE name LIKE '%_pre68' OR name = 'precious' ORDER BY name")?;
            Ok(q.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?)
        })
        .await
        .expect("names")
    }

    #[tokio::test]
    async fn the_pre_68_copies_are_dropped_by_hangar_once_they_are_thirty_days_old() {
        let s = Store::in_memory().expect("store");
        assert_eq!(copies(&s).await, ["alert_deliveries_pre68", "remote_offers_pre68"], "kept at first");
        assert_eq!(s.drop_expired_copies().await.expect("young"), 0, "not yet due");
        assert_eq!(copies(&s).await.len(), 2);
        // Only the two Hangar made can be dropped: a row naming any other table is left alone, and so is the table.
        s.call(|c| {
            c.execute_batch(
                "CREATE TABLE precious (x); INSERT INTO kept_copies (name, drop_after) VALUES ('precious', '2000-01-01T00:00:00+00:00');
                 UPDATE kept_copies SET drop_after = '2000-01-01T00:00:00+00:00' WHERE name = 'alert_deliveries_pre68';",
            )?;
            Ok(())
        })
        .await
        .expect("due");
        assert_eq!(s.drop_expired_copies().await.expect("one due"), 1);
        assert_eq!(copies(&s).await, ["precious", "remote_offers_pre68"]);
        let rows: Vec<String> = s
            .call(|c| {
                Ok(c.prepare("SELECT name FROM kept_copies ORDER BY name")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .await
            .expect("rows");
        assert_eq!(rows, ["precious", "remote_offers_pre68"], "its row went with it");
        s.call(|c| Ok(c.execute("UPDATE kept_copies SET drop_after = '2000-01-01T00:00:00+00:00'", [])?)).await.expect("all due");
        assert_eq!(s.drop_expired_copies().await.expect("rest"), 1, "the other copy; the unknown name is never dropped");
        assert_eq!(copies(&s).await, ["precious"]);
        assert_eq!(s.drop_expired_copies().await.expect("again"), 0, "a second run does nothing");
    }
}
