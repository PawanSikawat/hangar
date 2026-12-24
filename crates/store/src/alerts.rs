//! Alerts (#26): each alert as Hangar worded it (typed fields and its own
//! outward text, never a run's), its deliveries to channels (so a restart
//! loses none), and each channel's status. Kept 90 days, at most
//! [`MAX_ROWS`] alerts.

use chrono::{DateTime, Duration, Utc};
use hangar_core::alerts::{ChannelKind, Kind, Rules};
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use crate::{Result, Store};

/// How long alerts are kept, and at most how many.
pub const KEEP_DAYS: i64 = 90;
pub const MAX_ROWS: usize = 5000;

/// One alert as kept.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AlertRow {
    pub id: String,
    pub at: DateTime<Utc>,
    pub kind: Kind,
    pub automation: Option<String>,
    pub link: Option<String>,
    /// Hangar's own words, as sent outward.
    pub text: String,
    /// The channels it went to (`macos` included).
    pub sent_to: Vec<String>,
    /// What it declared about itself when it was raised (#50); [`Rules::legacy`] for one stored without.
    pub rules: Rules,
    /// The number its sentence was made from (evals that failed, automatic retries that came first), kept
    /// so a send that resumes after a restart says the same (#73).
    pub count: Option<u32>,
}

/// One delivery of an alert to a channel.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Delivery {
    pub id: String,
    pub alert_id: String,
    pub channel: ChannelKind,
    pub kind: Kind,
    /// `pending`, `sent`, `failed`, `suppressed`, `dropped`, or for a daily
    /// summary (#31) `digest` (waiting), `digesting` (claimed) and `digested`.
    pub state: String,
    pub attempts: u32,
    /// The last HTTP status, or 0 when nothing answered.
    pub code: u32,
    pub at: DateTime<Utc>,
    pub next_try: Option<DateTime<Utc>>,
    /// The alert's automation, kept so a summary never needs the alert row
    /// (which the 90-day prune may remove first).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation: Option<String>,
}

/// A channel's (or this Mac's, as `macos`) daily summaries (#31).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct DigestState {
    /// The local date of the last summary claimed.
    pub on: Option<chrono::NaiveDate>,
    /// When the last summary went.
    pub at: Option<DateTime<Utc>>,
    /// Not before this, after a summary that failed.
    pub retry: Option<DateTime<Utc>>,
}

/// What the page shows for a channel.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct ChannelStatus {
    pub last_sent: Option<DateTime<Utc>>,
    pub last_code: Option<u32>,
    /// Since when its sends fail; the owner is told once per spell.
    pub failing_since: Option<DateTime<Utc>>,
    pub told: bool,
}

fn parse<T: std::str::FromStr>(s: String) -> rusqlite::Result<T> {
    s.parse().map_err(|_| rusqlite::Error::InvalidColumnType(0, s, rusqlite::types::Type::Text))
}

pub(crate) fn alert_from(r: &Row<'_>) -> rusqlite::Result<AlertRow> {
    let to: String = r.get("sent_to")?;
    Ok(AlertRow {
        id: r.get("id")?,
        at: r.get("at")?,
        kind: parse(r.get("kind")?)?,
        automation: r.get("automation")?,
        link: r.get("link")?,
        text: r.get("text")?,
        sent_to: to.split(',').filter(|s| !s.is_empty()).map(String::from).collect(),
        rules: Rules::from_json(r.get::<_, Option<String>>("rules")?.as_deref()),
        count: r.get("count")?,
    })
}

pub(crate) fn delivery_from(r: &Row<'_>) -> rusqlite::Result<Delivery> {
    Ok(Delivery {
        id: r.get("id")?,
        alert_id: r.get("alert_id")?,
        channel: parse(r.get("channel")?)?,
        kind: parse(r.get("kind")?)?,
        state: r.get("state")?,
        attempts: r.get("attempts")?,
        code: r.get("code")?,
        at: r.get("at")?,
        next_try: r.get("next_try")?,
        automation: r.get("automation")?,
    })
}

impl Store {
    /// Keep an alert, and prune old ones (by age, then by count).
    pub async fn save_alert(&self, a: AlertRow) -> Result<()> {
        let now = self.now();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute(
                "INSERT INTO alerts (id, at, kind, automation, link, text, sent_to, rules, count) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![a.id, a.at, a.kind.as_str(), a.automation, a.link, a.text, a.sent_to.join(","), a.rules.to_json(), a.count],
            )?;
            tx.execute("DELETE FROM alerts WHERE at < ?1", params![now - Duration::days(KEEP_DAYS)])?;
            // Finished deliveries go with them; waiting ones stay until sent or dropped.
            tx.execute(
                "DELETE FROM alert_deliveries WHERE at < ?1 AND state NOT IN ('pending', 'offering', 'digest', 'low', 'quiet', 'digesting')",
                params![now - Duration::days(KEEP_DAYS)],
            )?;
            tx.execute(
                "DELETE FROM alerts WHERE id IN (SELECT id FROM alerts ORDER BY at DESC LIMIT -1 OFFSET ?1)",
                params![MAX_ROWS as i64],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Alerts, newest first, of one kind or automation when given.
    pub async fn list_alerts(&self, kind: Option<Kind>, automation: Option<String>, limit: usize) -> Result<Vec<AlertRow>> {
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT * FROM alerts WHERE (?1 IS NULL OR kind = ?1) AND (?2 IS NULL OR automation = ?2) ORDER BY at DESC LIMIT ?3",
            )?;
            let rows = q.query_map(params![kind.map(|k| k.as_str()), automation, limit as i64], alert_from)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// A delivery row as given (a fixture, a legacy shape). The first row of an alert and channel takes the slot; a second one
    /// is written without it, so it is no claim: the engine makes its rows with [`Store::open_slot`], which refuses a second.
    pub async fn add_delivery(&self, d: Delivery) -> Result<()> {
        self.call(move |c| {
            let slot = format!("{}|{}", d.alert_id, d.channel.as_str());
            c.execute(
                "INSERT INTO alert_deliveries (id, alert_id, channel, kind, state, attempts, code, at, next_try, automation, held_as, slot)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, CASE WHEN ?5 IN ('digest', 'low', 'quiet') THEN ?5 END,
                         CASE WHEN EXISTS (SELECT 1 FROM alert_deliveries WHERE slot = ?11) THEN NULL ELSE ?11 END)",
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
                    slot
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn update_delivery(&self, id: &str, state: &str, attempts: u32, code: u32, next_try: Option<DateTime<Utc>>) -> Result<()> {
        let (id, state) = (id.to_string(), state.to_string());
        self.call(move |c| {
            c.execute(
                "UPDATE alert_deliveries SET state = ?2, attempts = ?3, code = ?4, next_try = ?5 WHERE id = ?1",
                params![id, state, attempts, code, next_try],
            )?;
            Ok(())
        })
        .await
    }

    /// Deliveries still to make (a restart picks them up).
    pub async fn pending_deliveries(&self) -> Result<Vec<Delivery>> {
        self.call(|c| {
            let mut q = c.prepare("SELECT * FROM alert_deliveries WHERE state = 'pending' ORDER BY at")?;
            Ok(q.query_map([], delivery_from)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// How many deliveries of a kind to a channel since `since`, by state.
    pub async fn deliveries_since(&self, channel: ChannelKind, kind: Kind, since: DateTime<Utc>, state: &str) -> Result<usize> {
        let state = state.to_string();
        self.call(move |c| {
            let n: i64 = c.query_row(
                "SELECT count(*) FROM alert_deliveries WHERE channel = ?1 AND kind = ?2 AND at >= ?3 AND state = ?4",
                params![channel.as_str(), kind.as_str(), since, state],
                |r| r.get(0),
            )?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
        .await
    }

    /// One alert by id.
    pub async fn get_alert(&self, id: &str) -> Result<Option<AlertRow>> {
        let id = id.to_string();
        self.call(move |c| Ok(c.query_row("SELECT * FROM alerts WHERE id = ?1", params![id], alert_from).optional()?)).await
    }

    /// Deliveries of a kind to a channel since `since` that count toward the
    /// hour's cap: sent, waiting or failed.
    pub async fn capped_since(&self, channel: ChannelKind, kind: Kind, since: DateTime<Utc>) -> Result<usize> {
        self.call(move |c| {
            let n: i64 = c.query_row(
                "SELECT count(*) FROM alert_deliveries WHERE channel = ?1 AND kind = ?2 AND at >= ?3 AND state IN ('sent', 'pending', 'failed')",
                params![channel.as_str(), kind.as_str(), since],
                |r| r.get(0),
            )?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
        .await
    }

    /// How many deliveries of a kind to a channel the cap held back, not yet told.
    pub async fn held_back(&self, channel: ChannelKind, kind: Kind) -> Result<usize> {
        self.call(move |c| {
            let n: i64 = c.query_row(
                "SELECT count(*) FROM alert_deliveries WHERE channel = ?1 AND kind = ?2 AND state = 'suppressed'",
                params![channel.as_str(), kind.as_str()],
                |r| r.get(0),
            )?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
        .await
    }

    /// Mark the suppressed deliveries of a kind to a channel as told about.
    pub async fn settle_suppressed(&self, channel: ChannelKind, kind: Kind) -> Result<usize> {
        self.call(move |c| {
            let n = c.execute(
                "UPDATE alert_deliveries SET state = 'folded' WHERE channel = ?1 AND kind = ?2 AND state = 'suppressed'",
                params![channel.as_str(), kind.as_str()],
            )?;
            Ok(n)
        })
        .await
    }

    pub async fn channel_status(&self, channel: ChannelKind) -> Result<ChannelStatus> {
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT last_sent, last_code, failing_since, told FROM alert_channels WHERE channel = ?1",
                params![channel.as_str()],
                |r| {
                    Ok(ChannelStatus {
                        last_sent: r.get(0)?,
                        last_code: r.get(1)?,
                        failing_since: r.get(2)?,
                        told: r.get::<_, i64>(3)? != 0,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
        })
        .await
    }

    /// The channels whose sends are failing now, and their status (#28).
    pub async fn failing_channels(&self) -> Result<Vec<(String, ChannelStatus)>> {
        self.call(move |c| {
            let mut st = c.prepare(
                "SELECT channel, last_sent, last_code, failing_since, told FROM alert_channels WHERE failing_since IS NOT NULL ORDER BY channel",
            )?;
            let rows = st
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        ChannelStatus { last_sent: r.get(1)?, last_code: r.get(2)?, failing_since: r.get(3)?, told: r.get::<_, i64>(4)? != 0 },
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn set_channel_status(&self, channel: ChannelKind, s: ChannelStatus) -> Result<()> {
        self.call(move |c| {
            c.execute(
                "INSERT INTO alert_channels (channel, last_sent, last_code, failing_since, told) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(channel) DO UPDATE SET last_sent = excluded.last_sent, last_code = excluded.last_code,
                   failing_since = excluded.failing_since, told = excluded.told",
                params![channel.as_str(), s.last_sent, s.last_code, s.failing_since, i64::from(s.told)],
            )?;
            Ok(())
        })
        .await
    }

    /// Take the one telling of a failing spell: `true` for the caller that turned `told` on. The insert
    /// or update decides, so two processes failing at once tell once.
    pub async fn claim_channel_told(&self, channel: ChannelKind) -> Result<bool> {
        self.call(move |c| {
            let n = c.execute(
                "INSERT INTO alert_channels (channel, told) VALUES (?1, 1) ON CONFLICT(channel) DO UPDATE SET told = 1 WHERE told = 0",
                params![channel.as_str()],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Forget a removed channel's status and its waiting deliveries.
    pub async fn forget_channel(&self, channel: ChannelKind) -> Result<()> {
        self.call(move |c| {
            c.execute("DELETE FROM alert_channels WHERE channel = ?1", params![channel.as_str()])?;
            c.execute(
                "UPDATE alert_deliveries SET state = 'dropped' WHERE channel = ?1 AND state IN ('pending', 'digest', 'low', 'quiet', 'digesting')",
                params![channel.as_str()],
            )?;
            Ok(())
        })
        .await
    }

    // ---- daily summaries (#31) ----------------------------------------------------------

    /// How many alerts wait for a channel's next summary.
    pub async fn digest_waiting(&self, channel: ChannelKind) -> Result<usize> {
        self.call(move |c| {
            let n: i64 = c.query_row(
                "SELECT count(*) FROM alert_deliveries WHERE channel = ?1 AND state IN ('digest', 'low')",
                params![channel.as_str()],
                |r| r.get(0),
            )?;
            Ok(n as usize)
        })
        .await
    }

    /// Channels with alerts waiting for a summary, whatever their timing now.
    pub async fn channels_waiting(&self) -> Result<Vec<ChannelKind>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT DISTINCT channel FROM alert_deliveries WHERE state = 'digest' ORDER BY channel")?;
            let rows = q.query_map([], |r| parse::<ChannelKind>(r.get(0)?))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// A channel's (`slack`, …, or `macos`) summary record.
    pub async fn digest_state(&self, channel: &str) -> Result<DigestState> {
        let channel = channel.to_string();
        self.call(move |c| {
            Ok(c.query_row("SELECT digest_on, digest_at, digest_retry FROM alert_channels WHERE channel = ?1", params![channel], |r| {
                Ok(DigestState { on: r.get(0)?, at: r.get(1)?, retry: r.get(2)? })
            })
            .optional()?
            .unwrap_or_default())
        })
        .await
    }

    /// Claim a channel's waiting alerts for one summary, in one
    /// transaction: they (and any held back by the hourly cap before it
    /// turned daily) move to `digesting` under `batch`, and today is
    /// recorded. Returns each claimed alert's kind and automation.
    pub async fn claim_digest(&self, channel: ChannelKind, batch: &str, today: chrono::NaiveDate) -> Result<Vec<(Kind, Option<String>)>> {
        let rows = self.claim_held(channel, &format!("day:{batch}"), &["digest", "low", "suppressed"], Some(today)).await?;
        Ok(rows.into_iter().map(|r| (r.kind, r.automation)).collect())
    }

    /// [`Self::claim_held_by`], for a caller that is nobody in particular (tests).
    pub async fn claim_held(
        &self,
        channel: ChannelKind,
        batch: &str,
        states: &[&str],
        today: Option<chrono::NaiveDate>,
    ) -> Result<Vec<HeldRow>> {
        self.claim_held_by(channel, batch, states, today, "").await
    }

    /// Claim a channel's held deliveries in `states` under `batch` (one transaction) for `holder`: `digest`
    /// and `low` are the summary's, `quiet` is what quiet hours held (#50). `today`, when given, is
    /// recorded as the day a summary was claimed; quiet hours' release never records one. Each row moves by its own
    /// compare-and-set on the state it was read in, keeping that state as `was`, and a lease starts.
    pub async fn claim_held_by(
        &self,
        channel: ChannelKind,
        batch: &str,
        states: &[&str],
        today: Option<chrono::NaiveDate>,
        holder: &str,
    ) -> Result<Vec<HeldRow>> {
        let (batch, holder) = (batch.to_string(), holder.to_string());
        let states: Vec<String> = states.iter().map(|s| (*s).to_string()).collect();
        let now = self.now();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for st in &states {
                tx.execute(
                    "UPDATE alert_deliveries SET was = state, state = 'digesting', batch = ?2, holder = ?4, claimed_at = ?5
                      WHERE channel = ?1 AND state = ?3",
                    params![channel.as_str(), batch, st, holder, now],
                )?;
            }
            if let Some(today) = today {
                mark_day(&tx, channel.as_str(), today)?;
            }
            let rows = {
                let mut q = tx.prepare("SELECT id, alert_id, kind, automation, coalesce(held_as, 'digest') FROM alert_deliveries WHERE batch = ?1 AND state = 'digesting' ORDER BY at")?;
                let rows = q.query_map(params![batch], |r| {
                    Ok(HeldRow {
                        id: r.get(0)?,
                        alert_id: r.get(1)?,
                        kind: parse::<Kind>(r.get(2)?)?,
                        automation: r.get::<_, Option<String>>(3)?,
                        held_as: r.get(4)?,
                    })
                })?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            tx.commit()?;
            Ok(rows)
        })
        .await
    }

    /// Every delivery held for `channel` (a summary, the digest or quiet hours) as (delivery id, alert id), oldest first.
    pub async fn held_alerts(&self, channel: ChannelKind) -> Result<Vec<(String, String)>> {
        self.call(move |c| {
            let mut q = c.prepare(
                "SELECT id, alert_id FROM alert_deliveries WHERE channel = ?1 AND state IN ('digest', 'low', 'quiet') ORDER BY at",
            )?;
            let rows = q.query_map(params![channel.as_str()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Channels with alerts held by quiet hours.
    pub async fn channels_quiet(&self) -> Result<Vec<ChannelKind>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT DISTINCT channel FROM alert_deliveries WHERE state = 'quiet' ORDER BY channel")?;
            let rows = q.query_map([], |r| parse::<ChannelKind>(r.get(0)?))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Channels with alerts waiting for the digest because they are low urgency.
    pub async fn channels_low(&self) -> Result<Vec<ChannelKind>> {
        self.call(move |c| {
            let mut q = c.prepare("SELECT DISTINCT channel FROM alert_deliveries WHERE state = 'low' ORDER BY channel")?;
            let rows = q.query_map([], |r| parse::<ChannelKind>(r.get(0)?))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// How many alerts quiet hours hold for a channel.
    pub async fn quiet_waiting(&self, channel: ChannelKind) -> Result<usize> {
        self.call(move |c| {
            let n: i64 = c.query_row(
                "SELECT count(*) FROM alert_deliveries WHERE channel = ?1 AND state = 'quiet'",
                params![channel.as_str()],
                |r| r.get(0),
            )?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
        .await
    }

    /// Settle a claimed summary. Only rows still `digesting` under the
    /// batch move (compare-and-set): never alerts that arrived meanwhile,
    /// nor ones a removal dropped meanwhile.
    pub async fn finish_digest(&self, channel: ChannelKind, batch: &str, outcome: DigestOutcome, at: DateTime<Utc>) -> Result<()> {
        self.finish_batch(channel, &format!("day:{batch}"), outcome, at, true).await
    }

    /// [`Self::finish_digest`]; `digest` says whether the batch was the day's summary (its time is
    /// recorded) or what quiet hours held, which leaves the summary's record alone.
    pub async fn finish_batch(
        &self,
        channel: ChannelKind,
        batch: &str,
        outcome: DigestOutcome,
        at: DateTime<Utc>,
        digest: bool,
    ) -> Result<()> {
        let batch = batch.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            match outcome {
                DigestOutcome::Sent => {
                    tx.execute("UPDATE alert_deliveries SET state = 'digested', claimed_at = NULL WHERE batch = ?1 AND state = 'digesting'", params![batch])?;
                    if digest {
                        tx.execute(
                            "UPDATE alert_channels SET digest_at = ?2, digest_retry = NULL WHERE channel = ?1",
                            params![channel.as_str(), at],
                        )?;
                    } else {
                        tx.execute("UPDATE alert_channels SET digest_retry = NULL WHERE channel = ?1", params![channel.as_str()])?;
                    }
                }
                DigestOutcome::Retry(retry) => {
                    tx.execute(
                        "UPDATE alert_deliveries SET state = coalesce(held_as, 'digest'), batch = NULL, holder = NULL, claimed_at = NULL WHERE batch = ?1 AND state = 'digesting'",
                        params![batch],
                    )?;
                    tx.execute(
                        "UPDATE alert_channels SET digest_on = CASE WHEN ?3 LIKE 'day:%' THEN NULL ELSE digest_on END, digest_retry = ?2 WHERE channel = ?1",
                        params![channel.as_str(), retry, batch],
                    )?;
                }
                // Refused for good (a revoked webhook): these are not sent,
                // and today's summary is done; tomorrow's tries again.
                DigestOutcome::Refused => {
                    tx.execute("UPDATE alert_deliveries SET state = 'failed', claimed_at = NULL WHERE batch = ?1 AND state = 'digesting'", params![batch])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// At startup: a summary claimed but not settled when Hangar stopped
    /// waits again and is sent again (at least once, never lost).
    pub async fn reset_digesting(&self) -> Result<usize> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute(
                "UPDATE alert_channels SET digest_on = NULL
                 WHERE channel IN (SELECT DISTINCT channel FROM alert_deliveries WHERE state = 'digesting' AND batch LIKE 'day:%')",
                [],
            )?;
            let n =
                tx.execute("UPDATE alert_deliveries SET state = coalesce(held_as, 'digest'), batch = NULL, holder = NULL, claimed_at = NULL WHERE state = 'digesting'", [])?;
            tx.commit()?;
            Ok(n)
        })
        .await
    }

    /// The alerts held for this Mac under `tag` (`macos (summary)`, `macos (low)`, `macos (quiet)`) and
    /// not yet shown, oldest first. By id, not by time: an alert saved a moment late is still found.
    pub async fn mac_held_tag(&self, tag: &str) -> Result<Vec<AlertRow>> {
        let like = format!("%,{tag},%");
        self.call(move |c| {
            let mut q = c.prepare("SELECT * FROM alerts WHERE (',' || sent_to || ',') LIKE ?1 AND released_at IS NULL ORDER BY at, id")?;
            let rows = q.query_map(params![like], alert_from)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// How many distinct alerts are held by quiet hours or away mode, for any target: one alert held for a channel, another
    /// and this Mac counts once (the rows of a delivery are per target, the alert is one).
    pub async fn held_alert_count(&self) -> Result<usize> {
        self.call(move |c| {
            let n: i64 = c.query_row(
                "SELECT count(*) FROM (
                    SELECT alert_id AS id FROM alert_deliveries WHERE state = 'quiet'
                    UNION
                    SELECT id FROM alerts WHERE (',' || sent_to || ',') LIKE '%,macos (quiet),%' AND released_at IS NULL)",
                [],
                |r| r.get(0),
            )?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
        .await
    }

    /// How many alerts held under `tag` are waiting to be shown.
    pub async fn mac_waiting_tag(&self, tag: &str) -> Result<usize> {
        let like = format!("%,{tag},%");
        self.call(move |c| {
            let n: i64 = c.query_row(
                "SELECT count(*) FROM alerts WHERE (',' || sent_to || ',') LIKE ?1 AND released_at IS NULL",
                params![like],
                |r| r.get(0),
            )?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
        .await
    }

    /// These held alerts were shown on their own at `at` (one that became critical while it waited): released by id,
    /// without touching the summary's day or its time.
    pub async fn mac_release(&self, ids: Vec<String>, at: DateTime<Utc>) -> Result<()> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for id in &ids {
                tx.execute("UPDATE alerts SET released_at = ?2 WHERE id = ?1 AND released_at IS NULL", params![id, at])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// These held alerts (`ids`, exactly the ones that were shown) were shown at `at`: recorded only after
    /// they were, so a stop in between shows them again, once (at least once, never lost). `marker`
    /// (`MAC_CHANNEL`, `MAC_LOW`, `MAC_QUIET`) keeps the day and the time of the last one; `today` is
    /// recorded when a summary's day is used up.
    pub async fn mac_shown(&self, marker: &str, ids: Vec<String>, at: DateTime<Utc>, today: Option<chrono::NaiveDate>) -> Result<()> {
        let marker = marker.to_string();
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for id in &ids {
                tx.execute("UPDATE alerts SET released_at = ?2 WHERE id = ?1 AND released_at IS NULL", params![id, at])?;
            }
            match today {
                Some(day) => mark_day(&tx, &marker, day)?,
                None => {
                    tx.execute(
                        "INSERT INTO alert_channels (channel, told) VALUES (?1, 0) ON CONFLICT(channel) DO NOTHING",
                        params![marker],
                    )?;
                }
            }
            tx.execute("UPDATE alert_channels SET digest_at = ?2 WHERE channel = ?1", params![marker, at])?;
            tx.commit()?;
            Ok(())
        })
        .await
    }
}

/// One held delivery as claimed: which alert, of what kind, for which automation.
#[derive(Debug, Clone, PartialEq)]
pub struct HeldRow {
    /// The delivery's id: the row this one is, for a transition that is only its own.
    pub id: String,
    pub alert_id: String,
    pub kind: Kind,
    pub automation: Option<String>,
    /// What held it: `digest`, `low` or `quiet`.
    pub held_as: String,
}

/// This Mac's rows for the alerts held for it as low urgency and by quiet hours (#50): separate records
/// from its daily summary's, so each is released on its own terms.
pub const MAC_LOW: &str = "macos-low";
pub const MAC_QUIET: &str = "macos-quiet";

/// How a claimed summary ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestOutcome {
    Sent,
    /// It waits again, tried after this.
    Retry(DateTime<Utc>),
    /// Refused for good: not sent, and today is done.
    Refused,
}

/// This Mac's row in `alert_channels`: never a `ChannelKind`, so nothing that
/// sends to channels ever reads it.
pub const MAC: &str = "macos";

fn mark_day(tx: &rusqlite::Transaction<'_>, channel: &str, today: chrono::NaiveDate) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO alert_channels (channel, told, digest_on) VALUES (?1, 0, ?2)
         ON CONFLICT(channel) DO UPDATE SET digest_on = excluded.digest_on",
        params![channel, today],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(id: &str, kind: Kind, auto: Option<&str>, at: DateTime<Utc>) -> AlertRow {
        AlertRow {
            id: id.into(),
            at,
            kind,
            automation: auto.map(String::from),
            link: None,
            text: "t".into(),
            sent_to: vec!["macos".into()],
            rules: Rules::normal(),
            count: None,
        }
    }

    #[tokio::test]
    async fn alerts_are_kept_listed_and_pruned() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        s.save_alert(alert("old", Kind::Disk, None, now - Duration::days(KEEP_DAYS + 1))).await.expect("old");
        s.save_alert(alert("a", Kind::RunFailed, Some("x"), now - Duration::minutes(2))).await.expect("a");
        s.save_alert(alert("b", Kind::Held, Some("y"), now)).await.expect("b");
        let all = s.list_alerts(None, None, 10).await.expect("all");
        assert_eq!(all.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["b", "a"], "newest first, the old one pruned");
        assert_eq!(all[0].sent_to, ["macos"]);
        assert_eq!(s.list_alerts(Some(Kind::RunFailed), None, 10).await.expect("kind").len(), 1);
        assert_eq!(s.list_alerts(None, Some("y".into()), 10).await.expect("auto")[0].id, "b");
        assert_eq!(s.get_alert("a").await.expect("get").map(|a| a.kind), Some(Kind::RunFailed));
        assert_eq!(s.get_alert("nope").await.expect("none"), None);
    }

    #[tokio::test]
    async fn an_alert_keeps_the_rules_it_declared_and_an_old_one_reads_as_always_delivered() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        let mut a = alert("a", Kind::Approval, Some("x"), now);
        a.rules = Rules::approval("d1");
        s.save_alert(a.clone()).await.expect("save");
        assert_eq!(s.get_alert("a").await.expect("get").map(|r| r.rules), Some(Rules::approval("d1")));
        // Rows written before there were rules, or with text that is not rules, are the legacy ones.
        s.call(|c| {
            c.execute("INSERT INTO alerts (id, at, kind, text, sent_to) VALUES ('old', ?1, 'approval', 't', '')", params![Utc::now()])?;
            c.execute(
                "INSERT INTO alerts (id, at, kind, text, sent_to, rules) VALUES ('bad', ?1, 'approval', 't', '', 'nope')",
                params![Utc::now()],
            )?;
            Ok(())
        })
        .await
        .expect("raw rows");
        for id in ["old", "bad"] {
            assert_eq!(s.get_alert(id).await.expect("get").map(|r| r.rules), Some(Rules::legacy()), "{id}");
        }
    }

    #[tokio::test]
    async fn deliveries_survive_and_are_counted_per_channel_and_kind() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        let d = |id: &str, state: &str| Delivery {
            id: id.into(),
            alert_id: "a".into(),
            channel: ChannelKind::Slack,
            kind: Kind::RunFailed,
            state: state.into(),
            attempts: 0,
            code: 0,
            at: now,
            next_try: None,
            automation: None,
        };
        s.add_delivery(d("1", "pending")).await.expect("1");
        s.add_delivery(d("2", "sent")).await.expect("2");
        s.add_delivery(d("3", "suppressed")).await.expect("3");
        assert_eq!(s.pending_deliveries().await.expect("pending").len(), 1);
        s.update_delivery("1", "sent", 1, 200, None).await.expect("sent");
        assert!(s.pending_deliveries().await.expect("pending").is_empty());
        assert_eq!(s.deliveries_since(ChannelKind::Slack, Kind::RunFailed, now - Duration::hours(1), "sent").await.expect("n"), 2);
        assert_eq!(s.capped_since(ChannelKind::Slack, Kind::RunFailed, now - Duration::hours(1)).await.expect("n"), 2);
        assert_eq!(s.held_back(ChannelKind::Slack, Kind::RunFailed).await.expect("n"), 1);
        assert_eq!(s.settle_suppressed(ChannelKind::Slack, Kind::RunFailed).await.expect("folded"), 1);
        assert_eq!(s.deliveries_since(ChannelKind::Slack, Kind::RunFailed, now - Duration::hours(1), "suppressed").await.expect("n"), 0);
        s.add_delivery(d("4", "pending")).await.expect("4");
        s.forget_channel(ChannelKind::Slack).await.expect("forget");
        assert!(s.pending_deliveries().await.expect("pending").is_empty(), "a removed channel's waiting alerts are dropped");
    }

    #[tokio::test]
    async fn a_channels_status_round_trips() {
        let s = Store::in_memory().expect("store");
        assert_eq!(s.channel_status(ChannelKind::Telegram).await.expect("none"), ChannelStatus::default());
        let st = ChannelStatus { last_sent: Some(Utc::now()), last_code: Some(404), failing_since: Some(Utc::now()), told: true };
        s.set_channel_status(ChannelKind::Telegram, st.clone()).await.expect("set");
        let got = s.channel_status(ChannelKind::Telegram).await.expect("got");
        assert_eq!((got.last_code, got.told), (Some(404), true));
        s.set_channel_status(ChannelKind::Slack, ChannelStatus { last_code: Some(200), ..Default::default() }).await.expect("healthy");
        let failing = s.failing_channels().await.expect("failing");
        assert_eq!(failing.len(), 1, "only the failing one");
        assert_eq!((failing[0].0.as_str(), failing[0].1.last_code), ("telegram", Some(404)));
        s.forget_channel(ChannelKind::Telegram).await.expect("forget");
        assert!(s.failing_channels().await.expect("none").is_empty());
        assert_eq!(s.channel_status(ChannelKind::Telegram).await.expect("gone"), ChannelStatus::default());
    }

    #[tokio::test]
    async fn a_summary_is_claimed_settled_retried_and_never_lost() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 19).expect("d");
        let d = |id: &str, state: &str, kind: Kind, auto: Option<&str>| Delivery {
            id: id.into(),
            alert_id: format!("a-{id}"),
            channel: ChannelKind::Slack,
            kind,
            state: state.into(),
            attempts: 0,
            code: 0,
            at: now,
            next_try: None,
            automation: auto.map(String::from),
        };
        s.add_delivery(d("1", "digest", Kind::RunFailed, Some("x"))).await.expect("1");
        s.add_delivery(d("2", "digest", Kind::Limits, Some("y"))).await.expect("2");
        s.add_delivery(d("3", "suppressed", Kind::RunFailed, Some("x"))).await.expect("held back before it turned daily");
        s.add_delivery(d("4", "sent", Kind::Held, None)).await.expect("4");
        assert_eq!(s.digest_waiting(ChannelKind::Slack).await.expect("waiting"), 2);
        assert_eq!(s.channels_waiting().await.expect("channels"), [ChannelKind::Slack]);

        let rows = s.claim_digest(ChannelKind::Slack, "b1", today).await.expect("claim");
        assert_eq!(rows.len(), 3, "waiting and held back, not the sent one");
        assert_eq!(s.digest_state("slack").await.expect("state").on, Some(today));
        // Arriving while it is being sent: not part of this batch.
        s.add_delivery(d("5", "digest", Kind::RunFailed, Some("z"))).await.expect("5");
        s.finish_digest(ChannelKind::Slack, "b1", DigestOutcome::Retry(now + Duration::minutes(15)), now).await.expect("failed");
        let st = s.digest_state("slack").await.expect("state");
        assert_eq!((st.on, st.retry.is_some()), (None, true), "it goes again, after the retry");
        assert_eq!(s.digest_waiting(ChannelKind::Slack).await.expect("waiting"), 4);

        let rows = s.claim_digest(ChannelKind::Slack, "b2", today).await.expect("claim");
        assert_eq!(rows.len(), 4);
        // Stopped mid-send: at startup it waits again.
        assert_eq!(s.reset_digesting().await.expect("reset"), 4);
        assert_eq!(s.digest_state("slack").await.expect("state").on, None);
        s.claim_digest(ChannelKind::Slack, "b3", today).await.expect("claim");
        s.finish_digest(ChannelKind::Slack, "b3", DigestOutcome::Sent, now).await.expect("sent");
        let st = s.digest_state("slack").await.expect("state");
        assert_eq!((st.on, st.at.is_some(), st.retry), (Some(today), true, None));
        assert_eq!(s.digest_waiting(ChannelKind::Slack).await.expect("waiting"), 0);
        assert_eq!(s.held_back(ChannelKind::Slack, Kind::RunFailed).await.expect("held"), 0, "the held-back one went in it");

        // Refused for good: not sent, today done, nothing left waiting.
        s.add_delivery(d("7", "digest", Kind::RunFailed, None)).await.expect("7");
        s.claim_digest(ChannelKind::Slack, "b4", today).await.expect("claim");
        s.finish_digest(ChannelKind::Slack, "b4", DigestOutcome::Refused, now).await.expect("refused");
        assert_eq!(s.digest_waiting(ChannelKind::Slack).await.expect("waiting"), 0);
        assert_eq!(s.digest_state("slack").await.expect("state").on, Some(today));
        // Removed while its summary was being sent: what it dropped stays dropped.
        s.add_delivery(d("6", "digest", Kind::RunFailed, None)).await.expect("6");
        s.claim_digest(ChannelKind::Slack, "b5", today).await.expect("claim");
        s.forget_channel(ChannelKind::Slack).await.expect("forget");
        s.finish_digest(ChannelKind::Slack, "b5", DigestOutcome::Retry(now), now).await.expect("settled after");
        assert!(s.channels_waiting().await.expect("channels").is_empty(), "nothing comes back");
    }

    #[tokio::test]
    async fn this_macs_held_alerts_are_shown_once_by_id_whatever_their_time() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 19).expect("d");
        let mut a = alert("m1", Kind::RunFailed, Some("x"), now - Duration::hours(2));
        a.sent_to = vec!["macos (summary)".into(), "slack".into()];
        s.save_alert(a).await.expect("m1");
        s.save_alert(alert("m2", Kind::Held, None, now - Duration::hours(1))).await.expect("shown at once");
        assert_eq!(s.mac_waiting_tag("macos (summary)").await.expect("waiting"), 1);
        let rows = s.mac_held_tag("macos (summary)").await.expect("held");
        assert_eq!(rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["m1"]);
        // A row saved with an older time after the read (its time was taken before the save) is not skipped.
        let mut late = alert("m3", Kind::RunFailed, None, now - Duration::hours(5));
        late.sent_to = vec!["macos (summary)".into()];
        s.save_alert(late).await.expect("late");
        s.mac_shown(MAC, vec!["m1".into()], now, Some(today)).await.expect("shown");
        let st = s.digest_state(MAC).await.expect("state");
        assert_eq!((st.on, st.at.is_some()), (Some(today), true));
        let rest = s.mac_held_tag("macos (summary)").await.expect("held");
        assert_eq!(
            rest.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["m3"],
            "only what was shown is released, and the late one is still waiting"
        );
        // Not shown (a crash before this call) means shown again: nothing is lost.
        assert_eq!(s.mac_waiting_tag("macos (summary)").await.expect("waiting"), 1);
        s.mac_shown(MAC_LOW, vec![], now, None).await.expect("a marker with no day");
        assert_eq!(s.digest_state(MAC_LOW).await.expect("state").on, None);
    }

    /// A batch that claimed the summary's day reopens it when a stop undoes the claim; one that only released
    /// what quiet hours held does not, so a restart cannot send the day's summary twice.
    #[tokio::test]
    async fn a_restart_reopens_the_day_only_for_a_batch_that_claimed_it() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 19).expect("d");
        let d = |id: &str, state: &str| Delivery {
            id: id.into(),
            alert_id: "a".into(),
            channel: ChannelKind::Slack,
            kind: Kind::RunFailed,
            state: state.into(),
            attempts: 0,
            code: 0,
            at: now,
            next_try: None,
            automation: None,
        };
        // The day's summary was sent and recorded; quiet hours then released a held one, and Hangar stopped.
        s.add_delivery(d("1", "digest")).await.expect("1");
        s.claim_held(ChannelKind::Slack, "day:b1", &["digest"], Some(today)).await.expect("claim");
        s.finish_batch(ChannelKind::Slack, "day:b1", DigestOutcome::Sent, now, true).await.expect("sent");
        s.add_delivery(d("2", "quiet")).await.expect("2");
        s.claim_held(ChannelKind::Slack, "nod:b2", &["quiet"], None).await.expect("claim");
        assert_eq!(s.reset_digesting().await.expect("restart"), 1);
        assert_eq!(s.digest_state("slack").await.expect("state").on, Some(today), "the day stays used up");
        assert_eq!(s.quiet_waiting(ChannelKind::Slack).await.expect("held"), 1, "and the held one waits again, as quiet");
        // A claim of the day that was cut off does reopen it.
        s.add_delivery(d("3", "digest")).await.expect("3");
        s.claim_held(ChannelKind::Slack, "day:b3", &["digest"], Some(today)).await.expect("claim");
        s.reset_digesting().await.expect("restart");
        assert_eq!(s.digest_state("slack").await.expect("state").on, None);
        // The same on a failed send: only a batch of the day reopens it.
        s.claim_held(ChannelKind::Slack, "nod:b4", &["quiet"], None).await.expect("claim");
        s.finish_batch(ChannelKind::Slack, "nod:b4", DigestOutcome::Retry(now), now, false).await.expect("retry");
        assert_eq!(s.quiet_waiting(ChannelKind::Slack).await.expect("held"), 1);
    }
}
