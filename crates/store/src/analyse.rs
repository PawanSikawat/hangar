//! Analyse records (#4, #14): signals (evidence from the owner's decisions)
//! and proposals (changes Hangar suggests). Statuses change only by
//! compare-and-set.

use chrono::{DateTime, Utc};
use hangar_core::analyse::{Proposal, ProposalStatus, Signal, SignalKind};
use rusqlite::{OptionalExtension, Row, params, params_from_iter};

use crate::codec::{json, placeholders, to_json, vocab};
use crate::{Result, Store};

const SIGNAL_COLUMNS: &str = "id, element, facet, kind, run_id, draft_id, before, after, detail, at, used_by";
const PROPOSAL_COLUMNS: &str = "id, element, facet, file, rule, rationale, expected, evidence, risk, status, reason, created_at, decided_at, snooze_until, accepted_at, applied_by";

fn signal(r: &Row<'_>) -> rusqlite::Result<Signal> {
    Ok(Signal {
        id: r.get("id")?,
        element: r.get("element")?,
        facet: r.get("facet")?,
        kind: vocab(r, "kind")?,
        run_id: r.get("run_id")?,
        draft_id: r.get("draft_id")?,
        before: r.get("before")?,
        after: r.get("after")?,
        detail: r.get("detail")?,
        at: r.get("at")?,
        used_by: r.get("used_by")?,
    })
}

fn proposal(r: &Row<'_>) -> rusqlite::Result<Proposal> {
    Ok(Proposal {
        id: r.get("id")?,
        element: r.get("element")?,
        facet: r.get("facet")?,
        file: r.get("file")?,
        rule: r.get("rule")?,
        rationale: r.get("rationale")?,
        expected: r.get("expected")?,
        evidence: json(r, "evidence")?,
        risk: vocab(r, "risk")?,
        status: vocab(r, "status")?,
        reason: r.get("reason")?,
        created_at: r.get("created_at")?,
        decided_at: r.get("decided_at")?,
        snooze_until: r.get("snooze_until")?,
        accepted_at: r.get("accepted_at")?,
        applied_by: r.get("applied_by")?,
    })
}

impl Store {
    pub async fn add_signal(&self, s: Signal) -> Result<()> {
        self.call(move |c| {
            c.execute(
                &format!("INSERT INTO signals ({SIGNAL_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"),
                params![s.id, s.element, s.facet, s.kind.as_str(), s.run_id, s.draft_id, s.before, s.after, s.detail, s.at, s.used_by],
            )?;
            Ok(())
        })
        .await
    }

    /// An element's signals since `since`, newest first.
    pub async fn signals(&self, element: &str, since: DateTime<Utc>) -> Result<Vec<Signal>> {
        let e = element.to_string();
        self.call(move |c| {
            let mut st =
                c.prepare(&format!("SELECT {SIGNAL_COLUMNS} FROM signals WHERE element = ?1 AND at >= ?2 ORDER BY at DESC, id DESC"))?;
            Ok(st.query_map(params![e, since], signal)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Signals by id, in the order asked (unknown ids are skipped).
    pub async fn signals_by_id(&self, ids: &[String]) -> Result<Vec<Signal>> {
        let ids = ids.to_vec();
        self.call(move |c| {
            let mut st = c.prepare(&format!("SELECT {SIGNAL_COLUMNS} FROM signals WHERE id = ?"))?;
            let mut out = Vec::new();
            for id in &ids {
                if let Some(s) = st.query_row([id], signal).optional()? {
                    out.push(s);
                }
            }
            Ok(out)
        })
        .await
    }

    /// An element's unused signals of these kinds, oldest first.
    pub async fn unused_signals(&self, element: &str, kinds: &[SignalKind]) -> Result<Vec<Signal>> {
        let e = element.to_string();
        let kinds: Vec<String> = kinds.iter().map(|k| k.as_str().to_string()).collect();
        self.call(move |c| {
            let sql = format!(
                "SELECT {SIGNAL_COLUMNS} FROM signals WHERE element = ? AND used_by IS NULL AND kind IN ({}) ORDER BY at, id",
                placeholders(kinds.len())
            );
            let mut st = c.prepare(&sql)?;
            let args = std::iter::once(e).chain(kinds);
            Ok(st.query_map(params_from_iter(args), signal)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Mark signals as used by a proposal (`None` releases them), but only
    /// those still unused (or used by that proposal, when releasing).
    pub async fn use_signals(&self, ids: &[String], by: Option<&str>) -> Result<usize> {
        let ids = ids.to_vec();
        let by = by.map(String::from);
        self.call(move |c| {
            let mut n = 0;
            for id in &ids {
                n += match &by {
                    Some(p) => c.execute("UPDATE signals SET used_by = ?2 WHERE id = ?1 AND used_by IS NULL", params![id, p])?,
                    None => c.execute("UPDATE signals SET used_by = NULL WHERE id = ?1", params![id])?,
                };
            }
            Ok(n)
        })
        .await
    }

    pub async fn save_proposal(&self, p: Proposal) -> Result<()> {
        self.call(move |c| {
            c.execute(
                &format!(
                    "INSERT INTO proposals ({PROPOSAL_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"
                ),
                params![
                    p.id,
                    p.element,
                    p.facet,
                    p.file,
                    p.rule,
                    p.rationale,
                    p.expected,
                    to_json(&p.evidence),
                    p.risk.as_str(),
                    p.status.as_str(),
                    p.reason,
                    p.created_at,
                    p.decided_at,
                    p.snooze_until,
                    p.accepted_at,
                    p.applied_by
                ],
            )?;
            // A proposal saved already rejected carries the owner's own words (the engine only
            // ever saves pending ones; the demo and tests record past rejections this way).
            c.execute("UPDATE proposals SET reason_by_owner = 1 WHERE id = ?1 AND status = 'rejected' AND reason IS NOT NULL", params![p.id])?;
            Ok(())
        })
        .await
    }

    pub async fn get_proposal(&self, id: &str) -> Result<Proposal> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row(&format!("SELECT {PROPOSAL_COLUMNS} FROM proposals WHERE id = ?"), [&id], proposal)
                .optional()?
                .ok_or_else(|| crate::StoreError::NotFound(format!("proposal {id}")))
        })
        .await
    }

    /// Proposals, newest first: of one element, and/or in these statuses.
    pub async fn proposals(&self, element: Option<&str>, statuses: &[ProposalStatus]) -> Result<Vec<Proposal>> {
        let e = element.map(String::from);
        let statuses: Vec<String> = statuses.iter().map(|s| s.as_str().to_string()).collect();
        self.call(move |c| {
            let mut sql = format!("SELECT {PROPOSAL_COLUMNS} FROM proposals WHERE 1 = 1");
            let mut args: Vec<String> = Vec::new();
            if let Some(e) = e {
                sql.push_str(" AND element = ?");
                args.push(e);
            }
            if !statuses.is_empty() {
                sql.push_str(&format!(" AND status IN ({})", placeholders(statuses.len())));
                args.extend(statuses);
            }
            sql.push_str(" ORDER BY created_at DESC, id DESC");
            let mut st = c.prepare(&sql)?;
            Ok(st.query_map(params_from_iter(args), proposal)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Move a proposal from one status to another, atomically, recording why
    /// and when (and the snooze end, when snoozing). False if it was not in `from`.
    pub async fn transition_proposal(
        &self,
        id: &str,
        from: ProposalStatus,
        to: ProposalStatus,
        reason: Option<String>,
        snooze_until: Option<DateTime<Utc>>,
    ) -> Result<bool> {
        self.transition_proposal_by(id, from, to, reason, snooze_until, false).await
    }

    /// [`Self::transition_proposal`] saying who wrote `reason`: `by_owner` only for text the
    /// owner typed. Whatever the reason, a transition that brings none leaves the old one
    /// marked as not the owner's, so it is never shown as theirs for a later decision.
    pub async fn transition_proposal_by(
        &self,
        id: &str,
        from: ProposalStatus,
        to: ProposalStatus,
        reason: Option<String>,
        snooze_until: Option<DateTime<Utc>>,
        by_owner: bool,
    ) -> Result<bool> {
        let now = self.now();
        let id = id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE proposals SET status = ?3, reason_by_owner = CASE WHEN ?4 IS NULL THEN 0 ELSE ?7 END, reason = coalesce(?4, reason), decided_at = ?5, snooze_until = ?6 WHERE id = ?1 AND status = ?2",
                params![id, from.as_str(), to.as_str(), reason, now, snooze_until, by_owner],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Mark a proposal accepted now (it was `applying`), atomically, with
    /// who applied it when not the owner.
    pub async fn mark_accepted(&self, id: &str, by: Option<&str>) -> Result<bool> {
        let now = self.now();
        let (id, by) = (id.to_string(), by.map(str::to_string));
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE proposals SET status = 'accepted', decided_at = ?2, accepted_at = ?2, applied_by = coalesce(?3, applied_by) WHERE id = ?1 AND status = 'applying'",
                params![id, now, by],
            )? == 1)
        })
        .await
    }

    /// Start applying a pending proposal only if its rule is still `rule`
    /// (Hangar's own accept after a check: the rule checked, never an edit),
    /// marked as Hangar's so a restart mid-write keeps who applied it.
    pub async fn start_applying_checked(&self, id: &str, rule: &str) -> Result<bool> {
        let now = self.now();
        let (id, rule) = (id.to_string(), rule.to_string());
        self.call(move |c| {
            Ok(c.execute(
                "UPDATE proposals SET status = 'applying', decided_at = ?3, applied_by = 'hangar' WHERE id = ?1 AND status = 'pending' AND rule = ?2",
                params![id, rule, now],
            )? == 1)
        })
        .await
    }

    /// An element's decisions (as written, edited, rejected), each with when
    /// its draft was written (the signal's time when the draft is gone).
    pub async fn decisions(&self, element: &str) -> Result<Vec<(Signal, DateTime<Utc>)>> {
        let e = element.to_string();
        self.call(move |c| {
            let cols: Vec<String> = SIGNAL_COLUMNS.split(", ").map(|x| format!("s.{x}")).collect();
            let sql = format!(
                "SELECT {}, coalesce(d.created_at, s.at) AS written FROM signals s LEFT JOIN drafts d ON d.id = s.draft_id
                 WHERE s.element = ? AND s.kind IN ('draft_as_written', 'draft_edited', 'draft_rejected') ORDER BY written, s.id",
                cols.join(", ")
            );
            let mut st = c.prepare(&sql)?;
            Ok(st.query_map([&e], |r| Ok((signal(r)?, r.get::<_, DateTime<Utc>>("written")?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Claim the one notice that a rule turned out worse: true only for the
    /// call that set the mark (compare-and-set; migration 49).
    pub async fn claim_worse_notice(&self, id: &str) -> Result<bool> {
        let (id, now) = (id.to_string(), Utc::now());
        self.call(move |c| {
            Ok(c.execute("UPDATE proposals SET worse_told_at = ?2 WHERE id = ?1 AND worse_told_at IS NULL", params![id, now])? == 1)
        })
        .await
    }

    /// Change the rule of a pending proposal (the owner edited it).
    pub async fn set_proposal_rule(&self, id: &str, rule: &str) -> Result<bool> {
        let (id, rule) = (id.to_string(), rule.to_string());
        self.call(move |c| Ok(c.execute("UPDATE proposals SET rule = ?2 WHERE id = ?1 AND status = 'pending'", params![id, rule])? == 1))
            .await
    }
}
