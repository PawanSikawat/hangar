//! Offers made in a chat (#43): one message per draft per channel, and the
//! one-time tokens its buttons carry. A token is stored as the SHA-256 of
//! the secret that is in the button (a copy of the database cannot make a
//! button), is bound to its offer (draft, the hash of the text shown, an
//! expiry) and is used at most once: [`Store::use_token`] decides that in one
//! step, so two presses at once cannot both win.

use chrono::{DateTime, Utc};
use hangar_core::alerts::ChannelKind;
use hangar_core::remote::{Verb, Via};
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use crate::{Result, Store};

/// One message offered in a chat.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Offer {
    pub id: String,
    pub draft_id: String,
    pub channel: ChannelKind,
    /// The draft's `seen` when offered (`hangar_core::seen::draft`, #62): the column keeps its name from before it was one fingerprint. An offer made before then no longer matches and is refused at the press, which is the safe way to fail.
    pub text_hash: String,
    /// The chat or channel it was posted in.
    pub chat: String,
    /// Telegram's `message_id`, or Slack's `ts`; empty until it is posted.
    pub message_ref: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    /// A fingerprint of the bot and chat the offer was made under (`unknown` for an offer from before it was
    /// kept). An offer made under another configuration than the channel has now is not this channel's.
    pub config: String,
    /// `open`, or `closed` once a decision (or the expiry) closed it.
    pub state: String,
    /// Where the draft was decided, once it was.
    pub decided_via: Option<Via>,
    /// Still open and answerable, but being replaced by a fresh offer (its Stop is about to run out): it no longer
    /// holds the claim, and is closed once the fresh one is posted.
    pub retiring: bool,
}

impl Offer {
    /// Whether the offer's buttons can still be answered in `channel` as it is set up now: open, in this chat,
    /// made under this configuration of the bot (`config`), and not past its expiry. The one definition the
    /// offer shortcut, the retirement of stale offers and the Inbox's "offered in" all use.
    pub fn is_live(&self, channel: ChannelKind, chat: &str, config: &str, now: DateTime<Utc>) -> bool {
        self.channel == channel && self.state == "open" && self.chat == chat && self.config == config && self.expires_at > now
    }
}

/// What pressing a token found.
#[derive(Debug, Clone, PartialEq)]
pub enum TokenUse {
    /// First use, in time: the offer and what the button decides.
    Consumed(Box<Offer>, Verb),
    /// Used before (or its offer was closed by a decision elsewhere).
    Used,
    /// Past its expiry.
    Expired,
    /// Not a token Hangar made.
    Unknown,
}

const COLUMNS: &str = "id, draft_id, channel, text_hash, chat, message_ref, created_at, expires_at, state, decided_via, config, retiring";

fn offer(r: &Row<'_>) -> rusqlite::Result<Offer> {
    let channel: String = r.get("channel")?;
    Ok(Offer {
        id: r.get("id")?,
        draft_id: r.get("draft_id")?,
        channel: channel.parse().map_err(|e| rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e)))?,
        text_hash: r.get("text_hash")?,
        chat: r.get("chat")?,
        message_ref: r.get("message_ref")?,
        created_at: r.get("created_at")?,
        expires_at: r.get("expires_at")?,
        state: r.get("state")?,
        config: r.get("config")?,
        decided_via: r.get::<_, Option<String>>("decided_via")?.and_then(|s| s.parse().ok()),
        retiring: r.get::<_, i64>("retiring")? != 0,
    })
}

impl Store {
    /// Claim the one open offer of this draft in this channel and record the two tokens (as their hashes)
    /// its buttons carry. The unique index `remote_offers_open` decides, not a read: the insert is
    /// `ON CONFLICT DO NOTHING`, and `Ok(false)` means another offer (of this process or another one on
    /// this home) holds the claim, so the caller must not post. An offer that was posted is kept; one
    /// that could not be posted is released with [`Store::drop_offer`].
    pub async fn add_offer(&self, o: Offer, tokens: Vec<(String, Verb)>) -> Result<bool> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let inserted = tx.execute(
                &format!(
                    "INSERT INTO remote_offers ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) ON CONFLICT DO NOTHING"
                ),
                params![
                    o.id,
                    o.draft_id,
                    o.channel.as_str(),
                    o.text_hash,
                    o.chat,
                    o.message_ref,
                    o.created_at,
                    o.expires_at,
                    o.state,
                    o.decided_via.map(Via::as_str),
                    o.config,
                    i64::from(o.retiring)
                ],
            )?;
            if inserted == 0 {
                return Ok(false);
            }
            for (hash, verb) in tokens {
                tx.execute(
                    "INSERT INTO remote_tokens (token_hash, offer_id, verb) VALUES (?1, ?2, ?3)",
                    params![hash, o.id, verb.as_str()],
                )?;
            }
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// Close the open offers of `draft_id` in `channel` that can no longer be answered, so a fresh claim can
    /// be made: past their expiry, made for another chat than `chat` or under another configuration of the
    /// channel than `config` (a changed bot with the same chat). Their tokens die. Returns them, to
    /// edit their messages. A claim whose holder died before it posted is not retired here: its row of the one
    /// record is finished by [`Store::take_stale`].
    pub async fn retire_stale_offers(
        &self,
        draft_id: &str,
        channel: ChannelKind,
        chat: &str,
        config: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<Offer>> {
        let (id, chat, config) = (draft_id.to_string(), chat.to_string(), config.to_string());
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let open = {
                let mut q =
                    tx.prepare(&format!("SELECT {COLUMNS} FROM remote_offers WHERE draft_id = ?1 AND channel = ?2 AND state = 'open'"))?;
                q.query_map(params![id, channel.as_str()], offer)?.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let stale: Vec<Offer> = open.into_iter().filter(|o| !o.is_live(channel, &chat, &config, now)).collect();
            for o in &stale {
                tx.execute("UPDATE remote_offers SET state = 'closed' WHERE id = ?1", [&o.id])?;
                tx.execute("UPDATE remote_tokens SET used_at = COALESCE(used_at, ?1) WHERE offer_id = ?2", params![now, o.id])?;
            }
            tx.commit()?;
            Ok(stale)
        })
        .await
    }

    /// Close the open offers that were claimed before `cutoff` and never got a message: their poster died (the lease of
    /// a first notification is the row's, [`Store::take_stale`]; this is the buttons' claim of a fresh message, which owes
    /// no notification). Each by a compare-and-set on its state and message; their tokens die. The ones this call closed.
    pub async fn close_unposted_offers(&self, cutoff: DateTime<Utc>) -> Result<Vec<Offer>> {
        let now = self.now();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let open = {
                let mut q = tx.prepare(&format!("SELECT {COLUMNS} FROM remote_offers WHERE state = 'open' AND message_ref = ''"))?;
                q.query_map([], offer)?.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let mut closed = vec![];
            for o in open.into_iter().filter(|o| o.created_at < cutoff) {
                if tx.execute("UPDATE remote_offers SET state = 'closed' WHERE id = ?1 AND state = 'open' AND message_ref = ''", [&o.id])?
                    == 1
                {
                    tx.execute("UPDATE remote_tokens SET used_at = COALESCE(used_at, ?1) WHERE offer_id = ?2", params![now, o.id])?;
                    closed.push(o);
                }
            }
            tx.commit()?;
            Ok(closed)
        })
        .await
    }

    /// The message the chat gave the offer, once it is posted.
    pub async fn set_offer_message(&self, id: &str, message_ref: &str) -> Result<()> {
        let (id, m) = (id.to_string(), message_ref.to_string());
        self.call(move |c| {
            c.execute("UPDATE remote_offers SET message_ref = ?1 WHERE id = ?2", params![m, id])?;
            Ok(())
        })
        .await
    }

    /// Forget an offer that was never posted.
    pub async fn drop_offer(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute("DELETE FROM remote_tokens WHERE offer_id = ?1", [&id])?;
            tx.execute("DELETE FROM remote_offers WHERE id = ?1", [&id])?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Press a token. It is consumed here, before anything is decided, and
    /// with it the other button of its offer, so one message decides once.
    pub async fn use_token(&self, token_hash: &str, now: DateTime<Utc>) -> Result<TokenUse> {
        let hash = token_hash.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let found: Option<(String, String, Option<DateTime<Utc>>)> = tx
                .query_row("SELECT offer_id, verb, used_at FROM remote_tokens WHERE token_hash = ?1", [&hash], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()?;
            let Some((offer_id, verb, used)) = found else { return Ok(TokenUse::Unknown) };
            let o = tx.query_row(&format!("SELECT {COLUMNS} FROM remote_offers WHERE id = ?1"), [&offer_id], offer)?;
            if used.is_some() || o.state != "open" {
                return Ok(TokenUse::Used);
            }
            if o.expires_at <= now {
                return Ok(TokenUse::Expired);
            }
            let Ok(verb) = verb.parse::<Verb>() else { return Ok(TokenUse::Unknown) };
            tx.execute("UPDATE remote_tokens SET used_at = ?1 WHERE offer_id = ?2 AND used_at IS NULL", params![now, offer_id])?;
            tx.commit()?;
            Ok(TokenUse::Consumed(Box::new(o), verb))
        })
        .await
    }

    /// Close every open offer of a draft (a decision was made, in `via`), and
    /// kill their tokens. Returns the offers that were open, to edit their
    /// messages.
    pub async fn close_offers(&self, draft_id: &str, via: Via) -> Result<Vec<Offer>> {
        self.close_offers_by(draft_id, via, None).await
    }

    /// [`Self::close_offers`], and how it was decided when not by a button (`reply`, #80), written by the same statement as where.
    pub async fn close_offers_by(&self, draft_id: &str, via: Via, by: Option<&str>) -> Result<Vec<Offer>> {
        let now = self.now();
        let by = by.map(str::to_string);
        let id = draft_id.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let open = {
                let mut q = tx.prepare(&format!("SELECT {COLUMNS} FROM remote_offers WHERE draft_id = ?1 AND state = 'open'"))?;
                q.query_map([&id], offer)?.collect::<rusqlite::Result<Vec<_>>>()?
            };
            tx.execute(
                "UPDATE remote_offers SET state = 'closed', decided_via = ?1, decided_by = ?3 WHERE draft_id = ?2 AND state = 'open'",
                params![via.as_str(), id, by],
            )?;
            tx.execute(
                "UPDATE remote_tokens SET used_at = COALESCE(used_at, ?1) WHERE offer_id IN (SELECT id FROM remote_offers WHERE draft_id = ?2)",
                params![now, id],
            )?;
            tx.commit()?;
            Ok(open)
        })
        .await
    }

    /// Close every open offer of a draft that was snoozed (#80, #85): its buttons are dead and its tokens used, with no
    /// `decided_via`, since nothing was decided. Returns the offers that were open, to edit their messages.
    pub async fn close_offers_for_snooze(&self, draft_id: &str) -> Result<Vec<Offer>> {
        let now = self.now();
        let id = draft_id.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let open = {
                let mut q = tx.prepare(&format!(
                    "SELECT {COLUMNS} FROM remote_offers WHERE draft_id = ?1 AND state = 'open' AND message_ref <> ''"
                ))?;
                q.query_map([&id], offer)?.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for o in &open {
                tx.execute("UPDATE remote_offers SET state = 'closed' WHERE id = ?1", [&o.id])?;
                tx.execute("UPDATE remote_tokens SET used_at = COALESCE(used_at, ?1) WHERE offer_id = ?2", params![now, o.id])?;
            }
            tx.commit()?;
            Ok(open)
        })
        .await
    }

    /// How a draft was decided in a chat, when it was not by a button: `reply`.
    pub async fn decided_by(&self, draft_id: &str) -> Result<Option<String>> {
        let id = draft_id.to_string();
        self.call(move |c| {
            Ok(c.query_row("SELECT decided_by FROM remote_offers WHERE draft_id = ?1 AND decided_by IS NOT NULL LIMIT 1", [&id], |r| {
                r.get(0)
            })
            .optional()?)
        })
        .await
    }

    /// End one offer without a decision (a refusal said why): its tokens die. Whether this call closed it:
    /// false when it was already closed (decided by a press, or closed by another path), so a caller that
    /// edits the message afterwards does not overwrite what that path wrote.
    pub async fn finish_offer(&self, id: &str) -> Result<bool> {
        let now = self.now();
        let id = id.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let closed = tx.execute("UPDATE remote_offers SET state = 'closed' WHERE id = ?1 AND state = 'open'", [&id])? == 1;
            tx.execute("UPDATE remote_tokens SET used_at = COALESCE(used_at, ?1) WHERE offer_id = ?2", params![now, id])?;
            tx.commit()?;
            Ok(closed)
        })
        .await
    }

    /// Close every open offer in a channel (it was turned off); the offers that were open. A claim with no
    /// message yet is left alone: it has nothing to edit, and its notification is finished by its holder or,
    /// if that died, by [`Store::take_stale`], never lost here.
    pub async fn close_channel_offers(&self, channel: ChannelKind) -> Result<Vec<Offer>> {
        let now = self.now();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let open = {
                let mut q = tx
                    .prepare(&format!("SELECT {COLUMNS} FROM remote_offers WHERE channel = ?1 AND state = 'open' AND message_ref <> ''"))?;
                q.query_map([channel.as_str()], offer)?.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for o in &open {
                tx.execute("UPDATE remote_offers SET state = 'closed' WHERE id = ?1", [&o.id])?;
                tx.execute("UPDATE remote_tokens SET used_at = COALESCE(used_at, ?1) WHERE offer_id = ?2", params![now, o.id])?;
            }
            tx.commit()?;
            Ok(open)
        })
        .await
    }

    /// Open offers whose buttons have expired: closed here (no decision), and
    /// returned so their messages can say so.
    pub async fn expire_offers(&self, now: DateTime<Utc>) -> Result<Vec<Offer>> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let all = {
                let mut q = tx.prepare(&format!("SELECT {COLUMNS} FROM remote_offers WHERE state = 'open'"))?;
                q.query_map([], offer)?.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let due: Vec<Offer> = all.into_iter().filter(|o| o.expires_at <= now).collect();
            for o in &due {
                tx.execute("UPDATE remote_offers SET state = 'closed' WHERE id = ?1", [&o.id])?;
                tx.execute("UPDATE remote_tokens SET used_at = COALESCE(used_at, ?1) WHERE offer_id = ?2", params![now, o.id])?;
            }
            tx.commit()?;
            Ok(due)
        })
        .await
    }

    /// Open offers that carry a Stop and whose buttons run out by `before`. An offer without a Stop (a message that cut the
    /// text off) is not one: it is not what a countdown stands on.
    pub async fn open_offers_expiring(&self, before: DateTime<Utc>) -> Result<Vec<Offer>> {
        self.call(move |c| {
            let mut q = c.prepare(&format!(
                "SELECT {COLUMNS} FROM remote_offers WHERE state = 'open' AND message_ref != '' AND expires_at <= ?1
                   AND EXISTS (SELECT 1 FROM remote_tokens t WHERE t.offer_id = remote_offers.id AND t.verb = 'stop' AND t.used_at IS NULL)"
            ))?;
            Ok(q.query_map(params![before], offer)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The ids of a draft's open offers whose Stop can still be pressed (its token is unused).
    pub async fn offers_with_stop(&self, draft_id: &str) -> Result<Vec<String>> {
        let id = draft_id.to_string();
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT o.id FROM remote_offers o WHERE o.draft_id = ?1 AND o.state = 'open'
                    AND EXISTS (SELECT 1 FROM remote_tokens t WHERE t.offer_id = o.id AND t.verb = 'stop' AND t.used_at IS NULL)",
            )?;
            Ok(q.query_map([&id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Free the claim of an open offer so a fresh one can be posted beside it while it still answers. Whether this
    /// call (or an earlier one) has it retiring: false when it is not open any more.
    pub async fn retire_offer_for_replacement(&self, id: &str) -> Result<bool> {
        let id = id.to_string();
        self.call(move |c| Ok(c.execute("UPDATE remote_offers SET retiring = 1 WHERE id = ?1 AND state = 'open'", [&id])? == 1)).await
    }

    /// The offers of a draft, newest first.
    pub async fn offers_for(&self, draft_id: &str) -> Result<Vec<Offer>> {
        let id = draft_id.to_string();
        self.call(move |c| {
            let mut q = c.prepare(&format!("SELECT {COLUMNS} FROM remote_offers WHERE draft_id = ?1 ORDER BY created_at DESC"))?;
            Ok(q.query_map([&id], offer)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The open offer a channel gave `message_ref` (a notification's id on the desktop, #72), if any. A
    /// signal names a notification only by that id, so this is how it finds what it is about.
    pub async fn open_offer_by_ref(&self, channel: ChannelKind, message_ref: &str) -> Result<Option<Offer>> {
        let r = message_ref.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                &format!("SELECT {COLUMNS} FROM remote_offers WHERE channel = ?1 AND message_ref = ?2 AND state = 'open' AND retiring = 0 ORDER BY created_at DESC LIMIT 1"),
                params![channel.as_str(), r],
                offer,
            )
            .optional()?)
        })
        .await
    }

    /// The offer, open or closed, that `chat` gave `message_ref` as its message (a reply names its message only by that
    /// id, #80): how a reply finds the offer it answers, and how one to a closed message still says so. `None`: no offer
    /// of Hangar's was ever posted there under that id (or it is forgotten), so the message is not a reply to one.
    pub async fn offer_by_message(&self, channel: ChannelKind, chat: &str, message_ref: &str) -> Result<Option<Offer>> {
        // A claim not posted yet has an empty message: it is nobody's reply target.
        if message_ref.is_empty() {
            return Ok(None);
        }
        let (chat, r) = (chat.to_string(), message_ref.to_string());
        self.call(move |c| {
            Ok(c.query_row(
                &format!("SELECT {COLUMNS} FROM remote_offers WHERE channel = ?1 AND chat = ?2 AND message_ref = ?3 ORDER BY created_at DESC LIMIT 1"),
                params![channel.as_str(), chat, r],
                offer,
            )
            .optional()?)
        })
        .await
    }

    /// Where a draft was decided, when a chat offer says it was decided in one.
    pub async fn decided_via(&self, draft_id: &str) -> Result<Option<Via>> {
        let id = draft_id.to_string();
        self.call(move |c| {
            let v: Option<String> = c
                // A channel a decision was made in wins over `inbox`: an offer that finished posting after the decision
                // landed, before it was recorded, is closed as `inbox` for want of better (`close_if_decided_meanwhile`), and
                // a draft is decided once, so at most one channel is real.
                .query_row(
                    "SELECT decided_via FROM remote_offers WHERE draft_id = ?1 AND decided_via IS NOT NULL ORDER BY decided_via = 'inbox' LIMIT 1",
                    [&id],
                    |r| {
                    r.get(0)
                })
                .optional()?;
            Ok(v.and_then(|s| s.parse().ok()))
        })
        .await
    }

    /// Make every offer `hours` older, as if that long had passed (tests).
    #[cfg(feature = "test-support")]
    pub async fn age_offers(&self, hours: i64) -> Result<()> {
        self.call(move |c| {
            let rows: Vec<(String, DateTime<Utc>, DateTime<Utc>)> = {
                let mut q = c.prepare("SELECT id, created_at, expires_at FROM remote_offers")?;
                q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
            };
            for (id, created, expires) in rows {
                let back = chrono::Duration::hours(hours);
                c.execute(
                    "UPDATE remote_offers SET created_at = ?1, expires_at = ?2 WHERE id = ?3",
                    params![created - back, expires - back, id],
                )?;
            }
            Ok(())
        })
        .await
    }

    /// A decision was undone (the draft waits again): forget where the draft was
    /// decided, so a later decision is never credited to the chat of the earlier
    /// one. Returns the offers whose messages said it was decided.
    pub async fn clear_decided(&self, draft_id: &str) -> Result<Vec<Offer>> {
        let id = draft_id.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let was = {
                let mut q = tx.prepare(&format!("SELECT {COLUMNS} FROM remote_offers WHERE draft_id = ?1 AND decided_via IS NOT NULL"))?;
                q.query_map([&id], offer)?.collect::<rusqlite::Result<Vec<_>>>()?
            };
            tx.execute("UPDATE remote_offers SET decided_via = NULL, decided_by = NULL WHERE draft_id = ?1", [&id])?;
            tx.commit()?;
            Ok(was)
        })
        .await
    }

    /// Forget closed offers made before `before` (their buttons are long dead).
    pub async fn prune_offers(&self, before: DateTime<Utc>) -> Result<usize> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let old: Vec<String> = {
                let mut q = tx.prepare("SELECT id, created_at FROM remote_offers WHERE state = 'closed'")?;
                let rows: Vec<(String, DateTime<Utc>)> =
                    q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
                rows.into_iter().filter(|(_, at)| *at < before).map(|(id, _)| id).collect()
            };
            for id in &old {
                tx.execute("DELETE FROM remote_tokens WHERE offer_id = ?1", [id])?;
                tx.execute("DELETE FROM remote_offers WHERE id = ?1", [id])?;
            }
            tx.commit()?;
            Ok(old.len())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// #88 A08-F002: a press that reads, then writes, waits for another process's write instead of failing at once.
    /// Ordered by events, not time: the other connection commits only once the press's own connection has been told the
    /// database is busy (a counting busy handler), and a hang guard ends the wait if it never is.
    #[tokio::test]
    async fn a_chat_press_waits_for_a_write_in_another_process() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("hangar.db");
        let s = Store::open(&path).expect("open");
        let now = Utc::now();
        let offer = Offer {
            id: "o1".into(),
            draft_id: "d1".into(),
            channel: ChannelKind::Telegram,
            text_hash: "h".into(),
            chat: "1".into(),
            message_ref: String::new(),
            created_at: now,
            expires_at: now + chrono::Duration::hours(24),
            state: "open".into(),
            decided_via: None,
            config: "c".into(),
            retiring: false,
        };
        s.add_offer(offer, vec![("ta".into(), Verb::Approve)]).await.expect("offer");
        let busy = Arc::new(AtomicUsize::new(0));
        {
            let seen = Arc::clone(&busy);
            let mut conn = s.conn.lock().expect("conn");
            // The same wait as the store's own busy timeout, but counted, and ending (a hang guard) if never released.
            conn.busy_handler(Some(move |n: i32| {
                seen.fetch_add(1, Ordering::SeqCst);
                std::thread::yield_now();
                n < 2_000_000
            }))
            .expect("handler");
        }
        let other = rusqlite::Connection::open(&path).expect("other process");
        other.execute_batch("BEGIN IMMEDIATE").expect("holds the write lock");
        let press = {
            let s = s.clone();
            tokio::spawn(async move { s.use_token("ta", Utc::now()).await })
        };
        while busy.load(Ordering::SeqCst) == 0 {
            assert!(!press.is_finished(), "the press went through while the lock was held");
            tokio::task::yield_now().await;
        }
        other
            .execute_batch(
                "INSERT INTO conversations (id, created_at, updated_at, state) VALUES ('x', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', ''); COMMIT",
            )
            .expect("commits");
        let got = press.await.expect("joined").expect("the press waited and then went through");
        assert!(matches!(got, TokenUse::Consumed(..)), "{got:?}");
    }
}
