//! Alerts (#26): each alert as Hangar worded it (typed fields and its own
//! outward text, never a run's), its deliveries to channels (so a restart
//! loses none), and each channel's status. Kept 90 days, at most
//! [`MAX_ROWS`] alerts.

use chrono::{DateTime, Duration, Utc};
use hangar_core::alerts::{ChannelKind, Kind};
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
}

/// One delivery of an alert to a channel.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Delivery {
    pub id: String,
    pub alert_id: String,
    pub channel: ChannelKind,
    pub kind: Kind,
    /// `pending`, `sent`, `failed` or `suppressed`.
    pub state: String,
    pub attempts: u32,
    /// The last HTTP status, or 0 when nothing answered.
    pub code: u32,
    pub at: DateTime<Utc>,
    pub next_try: Option<DateTime<Utc>>,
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

fn alert_from(r: &Row<'_>) -> rusqlite::Result<AlertRow> {
    let to: String = r.get("sent_to")?;
    Ok(AlertRow {
        id: r.get("id")?,
        at: r.get("at")?,
        kind: parse(r.get("kind")?)?,
        automation: r.get("automation")?,
        link: r.get("link")?,
        text: r.get("text")?,
        sent_to: to.split(',').filter(|s| !s.is_empty()).map(String::from).collect(),
    })
}

fn delivery_from(r: &Row<'_>) -> rusqlite::Result<Delivery> {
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
    })
}

impl Store {
    /// Keep an alert, and prune old ones (by age, then by count).
    pub async fn save_alert(&self, a: AlertRow) -> Result<()> {
        self.call(move |c| {
            let tx = c.transaction()?;
            tx.execute(
                "INSERT INTO alerts (id, at, kind, automation, link, text, sent_to) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![a.id, a.at, a.kind.as_str(), a.automation, a.link, a.text, a.sent_to.join(",")],
            )?;
            tx.execute("DELETE FROM alerts WHERE at < ?1", params![Utc::now() - Duration::days(KEEP_DAYS)])?;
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

    pub async fn add_delivery(&self, d: Delivery) -> Result<()> {
        self.call(move |c| {
            c.execute(
                "INSERT INTO alert_deliveries (id, alert_id, channel, kind, state, attempts, code, at, next_try)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![d.id, d.alert_id, d.channel.as_str(), d.kind.as_str(), d.state, d.attempts, d.code, d.at, d.next_try],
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

    /// Forget a removed channel's status and its waiting deliveries.
    pub async fn forget_channel(&self, channel: ChannelKind) -> Result<()> {
        self.call(move |c| {
            c.execute("DELETE FROM alert_channels WHERE channel = ?1", params![channel.as_str()])?;
            c.execute("UPDATE alert_deliveries SET state = 'dropped' WHERE channel = ?1 AND state = 'pending'", params![channel.as_str()])?;
            Ok(())
        })
        .await
    }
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
}
