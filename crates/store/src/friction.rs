//! The friction log's table (#41): append-only events with no text column.
//!
//! Writes are best effort for the caller (the engine drops events when one
//! fails); this module only reports. It does no I/O but SQLite, and nothing
//! here can reach a network.

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use hangar_core::friction::{Bucket, Event, How, Kind, MAX_EVENTS, RETENTION_DAYS, Tag};
use rusqlite::{Row, params};

use crate::{Result, Store, empty_log};

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn tag(r: &Row<'_>, i: usize) -> rusqlite::Result<Option<Tag>> {
    Ok(r.get::<_, Option<String>>(i)?.and_then(|s| Tag::new(&s).ok()))
}

/// One row as an event; a row that is not valid (edited by hand) is skipped, never fatal.
fn event(r: &Row<'_>) -> rusqlite::Result<Option<Event>> {
    let (session, kind, at): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(12)?);
    let (Ok(session), Ok(kind), Ok(at)) = (Tag::new(&session), kind.parse::<Kind>(), DateTime::parse_from_rfc3339(&at)) else {
        return Ok(None);
    };
    Ok(Some(Event {
        session,
        kind,
        element: tag(r, 2)?,
        entity: tag(r, 3)?,
        automation: tag(r, 4)?,
        action: tag(r, 5)?,
        how: r.get::<_, Option<String>>(6)?.and_then(|s| s.parse::<How>().ok()),
        bucket: r.get::<_, Option<String>>(7)?.and_then(|s| s.parse::<Bucket>().ok()),
        count: r.get::<_, Option<i64>>(8)?.and_then(|n| u32::try_from(n).ok()),
        duration_ms: r.get::<_, Option<i64>>(9)?.and_then(|n| u64::try_from(n).ok()),
        flag: r.get::<_, Option<i64>>(10)?.map(|n| n != 0),
        mono_ms: r.get::<_, i64>(11)?.max(0) as u64,
        at: at.with_timezone(&Utc),
    }))
}

/// The part of an event that judging a habit reads (#76).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Light {
    pub kind: Kind,
    pub element: Option<Tag>,
    pub flag: Option<bool>,
    pub at: DateTime<Utc>,
}

const COLUMNS: &str = "session, kind, element, entity, automation, action, how, bucket, count, duration_ms, flag, mono_ms, at";

impl Store {
    /// Append `events`, then keep the log within its age and size limits. Returns how many were added.
    /// A one-time step (`friction_once`, a unique index) that is recorded already is not added again,
    /// and is not counted: the caller learns from the count whether it was the one that recorded it.
    pub async fn add_friction(&self, events: Vec<Event>) -> Result<usize> {
        self.call(move |c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let mut n = 0;
            {
                let mut st = tx.prepare(&format!(
                    "INSERT INTO friction ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) ON CONFLICT DO NOTHING"
                ))?;
                for e in &events {
                    n += st.execute(params![
                        e.session.as_str(),
                        e.kind.as_str(),
                        e.element.as_ref().map(Tag::as_str),
                        e.entity.as_ref().map(Tag::as_str),
                        e.automation.as_ref().map(Tag::as_str),
                        e.action.as_ref().map(Tag::as_str),
                        e.how.map(How::as_str),
                        e.bucket.map(Bucket::as_str),
                        e.count,
                        e.duration_ms.map(|d| i64::try_from(d).unwrap_or(i64::MAX)),
                        e.flag,
                        i64::try_from(e.mono_ms).unwrap_or(i64::MAX),
                        stamp(e.at),
                    ])?;
                }
            }
            // Past the cap the oldest go first (by position: the log is append-only).
            tx.execute("DELETE FROM friction WHERE id <= (SELECT max(id) FROM friction) - ?1", params![MAX_EVENTS as i64])?;
            tx.commit()?;
            Ok(n)
        })
        .await
    }

    /// Remove events older than the retention window. Returns how many went.
    pub async fn prune_friction(&self) -> Result<usize> {
        let now = self.now();
        let before = stamp(now - Duration::days(RETENTION_DAYS));
        self.call(move |c| Ok(c.execute("DELETE FROM friction WHERE at < ?1", params![before])?)).await
    }

    /// Events at or after `since`, oldest first.
    pub async fn friction_since(&self, since: DateTime<Utc>) -> Result<Vec<Event>> {
        self.call(move |c| {
            let mut st = c.prepare(&format!("SELECT {COLUMNS} FROM friction WHERE at >= ?1 ORDER BY at, id"))?;
            let rows = st.query_map(params![stamp(since)], event)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().flatten().collect())
        })
        .await
    }

    /// Only what judging a habit needs of the events of `kinds` at or after `since`, oldest first: the kind, element, flag
    /// and time, no other column (#76).
    pub async fn friction_kinds_since(&self, since: DateTime<Utc>, kinds: &[Kind]) -> Result<Vec<Light>> {
        let kinds: Vec<String> = kinds.iter().map(|k| k.as_str().to_string()).collect();
        self.call(move |c| {
            let marks = kinds.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
            let mut st =
                c.prepare(&format!("SELECT kind, element, flag, at FROM friction WHERE kind IN ({marks}) AND at >= ? ORDER BY at, id"))?;
            let mut args: Vec<rusqlite::types::Value> = kinds.into_iter().map(rusqlite::types::Value::Text).collect();
            args.push(rusqlite::types::Value::Text(stamp(since)));
            let rows = st.query_map(rusqlite::params_from_iter(args), |r| {
                let (kind, at): (String, String) = (r.get(0)?, r.get(3)?);
                let (Ok(kind), Ok(at)) = (kind.parse::<Kind>(), DateTime::parse_from_rfc3339(&at)) else { return Ok(None) };
                Ok(Some(Light { kind, element: tag(r, 1)?, flag: r.get::<_, Option<i64>>(2)?.map(|n| n != 0), at: at.with_timezone(&Utc) }))
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().flatten().collect())
        })
        .await
    }

    /// The times of the events of `kinds` from `from` up to (not including) `to`: nothing else is read (#79).
    pub async fn friction_times_between(&self, from: DateTime<Utc>, to: DateTime<Utc>, kinds: &[Kind]) -> Result<Vec<DateTime<Utc>>> {
        let kinds: Vec<String> = kinds.iter().map(|k| k.as_str().to_string()).collect();
        self.call(move |c| {
            let marks = kinds.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
            let mut st = c.prepare(&format!("SELECT at FROM friction WHERE kind IN ({marks}) AND at >= ? AND at < ? ORDER BY at"))?;
            let mut args: Vec<rusqlite::types::Value> = kinds.into_iter().map(rusqlite::types::Value::Text).collect();
            args.push(rusqlite::types::Value::Text(stamp(from)));
            args.push(rusqlite::types::Value::Text(stamp(to)));
            let rows = st.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(0))?;
            let at = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(at.into_iter().filter_map(|s| DateTime::parse_from_rfc3339(&s).ok()).map(|t| t.with_timezone(&Utc)).collect())
        })
        .await
    }

    /// How many events are kept, and when the oldest happened.
    pub async fn friction_extent(&self) -> Result<(usize, Option<DateTime<Utc>>)> {
        self.call(|c| {
            let (n, first): (i64, Option<String>) =
                c.query_row("SELECT count(*), min(at) FROM friction", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let first = first.and_then(|s| DateTime::parse_from_rfc3339(&s).ok()).map(|t| t.with_timezone(&Utc));
            Ok((n.max(0) as usize, first))
        })
        .await
    }

    /// Whether any event of `kind` is recorded for `entity`.
    pub async fn has_friction(&self, kind: Kind, entity: &str) -> Result<bool> {
        let entity = entity.to_string();
        self.call(move |c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM friction WHERE kind = ?1 AND entity = ?2)",
                params![kind.as_str(), entity],
                |r| r.get(0),
            )?)
        })
        .await
    }

    /// The wall time of the first event of `kind`, if any.
    pub async fn first_friction(&self, kind: Kind) -> Result<Option<DateTime<Utc>>> {
        self.call(move |c| {
            let at: Option<String> = c.query_row("SELECT min(at) FROM friction WHERE kind = ?1", params![kind.as_str()], |r| r.get(0))?;
            Ok(at.and_then(|s| DateTime::parse_from_rfc3339(&s).ok()).map(|t| t.with_timezone(&Utc)))
        })
        .await
    }

    /// Delete every event, and the write-ahead frames that still hold them. Returns how many went.
    pub async fn delete_friction(&self) -> Result<usize> {
        self.call(|c| {
            let n = c.execute("DELETE FROM friction", [])?;
            empty_log(c);
            Ok(n)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(s: &str) -> Tag {
        Tag::new(s).expect("tag")
    }

    fn click(n: u64, at: DateTime<Utc>) -> Event {
        let mut e = Event::new(&tag("s1"), Kind::Click, at);
        e.element = Some(tag("inbox.approve"));
        e.mono_ms = n;
        e
    }

    #[tokio::test]
    async fn events_round_trip_with_every_field() {
        let s = Store::in_memory().expect("store");
        let mut e = Event::new(&tag("s1"), Kind::DraftDecided, Utc::now());
        e.element = Some(tag("inbox.approve"));
        e.entity = Some(tag("d1"));
        e.automation = Some(tag("pr-review"));
        e.action = Some(tag("pr-comment"));
        e.how = Some(How::Edit);
        e.bucket = Some(Bucket::Under50);
        e.count = Some(3);
        e.duration_ms = Some(1234);
        e.flag = Some(false);
        e.mono_ms = 99;
        assert_eq!(s.add_friction(vec![e.clone(), click(1, Utc::now())]).await.expect("add"), 2);
        let got = s.friction_since(Utc::now() - Duration::days(1)).await.expect("read");
        assert_eq!(got.len(), 2);
        let mut want = e;
        want.at = got[0].at;
        assert_eq!(got[0], want);
        assert!(s.has_friction(Kind::DraftDecided, "d1").await.expect("has"));
        assert!(!s.has_friction(Kind::DraftDecided, "other").await.expect("has"));
        assert!(s.first_friction(Kind::Click).await.expect("first").is_some());
        assert!(s.first_friction(Kind::Retry).await.expect("first").is_none());
    }

    #[tokio::test]
    async fn only_the_kinds_asked_for_are_read_and_only_four_columns_of_them() {
        let s = Store::in_memory().expect("store");
        let now = Utc::now();
        let mut n = Event::new(&tag("s1"), Kind::NotificationSent, now);
        n.element = Some(tag("slack.run_failed"));
        n.flag = Some(true);
        n.entity = Some(tag("d1"));
        s.add_friction(vec![n, click(1, now), Event::new(&tag("s1"), Kind::Key, now - Duration::days(3))]).await.expect("add");
        let got = s.friction_kinds_since(now - Duration::days(1), &[Kind::NotificationSent, Kind::Key]).await.expect("read");
        assert_eq!(got.len(), 1, "a click is not asked for, a key is too old");
        assert_eq!(
            (got[0].kind, got[0].flag, got[0].element.as_ref().map(Tag::as_str)),
            (Kind::NotificationSent, Some(true), Some("slack.run_failed"))
        );
        assert!(s.friction_kinds_since(now - Duration::days(1), &[]).await.expect("none").is_empty());
        // The query is a range over the kind and time index.
        let plan: Vec<String> = s
            .call(|c| {
                let mut st = c.prepare("EXPLAIN QUERY PLAN SELECT kind, element, flag, at FROM friction WHERE kind IN ('click', 'key') AND at >= '2026' ORDER BY at, id")?;
                Ok(st.query_map([], |r| r.get::<_, String>(3))?.collect::<rusqlite::Result<_>>()?)
            })
            .await
            .expect("plan");
        assert!(plan.iter().any(|p| p.contains("friction_by_kind")), "{plan:?}");
    }

    #[tokio::test]
    async fn old_events_are_pruned_and_the_size_is_capped() {
        let s = Store::in_memory().expect("store");
        let old = Utc::now() - Duration::days(RETENTION_DAYS + 1);
        s.add_friction(vec![click(1, old), click(2, Utc::now())]).await.expect("add");
        assert_eq!(s.prune_friction().await.expect("prune"), 1);
        assert_eq!(s.friction_extent().await.expect("extent").0, 1);
        // Over the cap the oldest rows go, whatever their age.
        s.call(|c| {
            c.execute("INSERT INTO friction (session, kind, mono_ms, at) SELECT 's', 'click', 0, '2026-12-01T00:00:00.000Z' FROM (WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1) SELECT i FROM n)", params![MAX_EVENTS as i64])?;
            Ok(())
        })
        .await
        .expect("fill");
        s.add_friction(vec![click(3, Utc::now())]).await.expect("add");
        assert_eq!(s.friction_extent().await.expect("extent").0, MAX_EVENTS);
    }

    #[tokio::test]
    async fn delete_all_empties_the_log_and_a_bad_row_is_skipped() {
        let s = Store::in_memory().expect("store");
        s.add_friction(vec![click(1, Utc::now())]).await.expect("add");
        s.call(|c| {
            c.execute("INSERT INTO friction (session, kind, mono_ms, at) VALUES ('s', 'not-a-kind', 0, '2026-12-01T00:00:00.000Z')", [])?;
            Ok(())
        })
        .await
        .expect("bad row");
        assert_eq!(s.friction_since(Utc::now() - Duration::days(400)).await.expect("read").len(), 1, "the bad row is skipped");
        assert_eq!(s.delete_friction().await.expect("delete"), 2);
        assert_eq!(s.friction_extent().await.expect("extent"), (0, None));
    }
}

#[cfg(test)]
mod once_tests {
    use super::*;

    fn ev(kind: Kind, entity: Option<&str>) -> Event {
        let mut e = Event::new(&Tag::new("s").expect("tag"), kind, Utc::now());
        e.entity = entity.and_then(|t| Tag::new(t).ok());
        e
    }

    /// The one-time kinds are unique per entity (and once per home when they have none), whatever else
    /// is in the same batch; every other kind is a log that keeps repeats.
    #[tokio::test]
    async fn a_one_time_step_is_recorded_once_and_the_insert_says_whether_it_was_this_one() {
        let s = Store::in_memory().expect("store");
        assert_eq!(s.add_friction(vec![ev(Kind::NewEnabled, Some("a"))]).await.expect("first"), 1);
        assert_eq!(s.add_friction(vec![ev(Kind::NewEnabled, Some("a"))]).await.expect("again"), 0, "already recorded");
        assert_eq!(s.add_friction(vec![ev(Kind::NewEnabled, Some("b")), ev(Kind::NewFirstRun, Some("a"))]).await.expect("others"), 2);
        assert_eq!(s.add_friction(vec![ev(Kind::SetupFirstGoodTry, None)]).await.expect("home"), 1);
        assert_eq!(s.add_friction(vec![ev(Kind::SetupFirstGoodTry, None), ev(Kind::SetupFirstGoodRun, None)]).await.expect("mixed"), 1);
        assert_eq!(
            s.add_friction(vec![ev(Kind::Click, Some("a")), ev(Kind::Click, Some("a"))]).await.expect("clicks"),
            2,
            "a log keeps repeats"
        );
    }
}
