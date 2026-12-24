//! What the owner answered to Hangar's suggestions (#14 slice 17), read from
//! the proposals and suggestions tables, and offers to stop suggesting a
//! family on one element. Offers move by compare-and-set; one open offer per
//! element and family (a unique index).

use chrono::{DateTime, Utc};
use hangar_core::analyse::ProposalStatus;
use hangar_core::answers::{Decision, SkipOffer, SkipStatus, of_proposal, of_suggestion};
use hangar_core::tune::SuggestionStatus;
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{json, to_json, vocab};
use crate::{Result, Store};

const COLUMNS: &str = "id, element, family, words, status, upto, reason, created_at, decided_at";

fn offer(r: &Row<'_>) -> rusqlite::Result<SkipOffer> {
    Ok(SkipOffer {
        id: r.get("id")?,
        element: r.get("element")?,
        family: r.get("family")?,
        words: json(r, "words")?,
        status: vocab(r, "status")?,
        upto: r.get("upto")?,
        reason: r.get("reason")?,
        created_at: r.get("created_at")?,
        decided_at: r.get("decided_at")?,
    })
}

/// `automation:<id>` for a suggestion's plain automation id; `action:<id>` stays.
fn element_of(id: &str) -> String {
    if id.starts_with("action:") || id.starts_with("automation:") || id.starts_with("home:") {
        id.to_string()
    } else {
        format!("automation:{id}")
    }
}

impl Store {
    /// Every proposal and suggestion offered since `since`, as the owner's answers.
    pub async fn answers(&self, since: DateTime<Utc>) -> Result<Vec<Decision>> {
        self.call(move |c| {
            let mut out = Vec::new();
            let mut q = c.prepare(
                "SELECT element, facet, status, applied_by, reason, reason_by_owner, created_at, decided_at, accepted_at FROM proposals WHERE COALESCE(accepted_at, decided_at, created_at) >= ?1",
            )?;
            let rows = q.query_map([since], |r| {
                let status: ProposalStatus = vocab(r, "status")?;
                let by_hangar = r.get::<_, Option<String>>("applied_by")?.is_some();
                let answer = of_proposal(status, by_hangar);
                let created: DateTime<Utc> = r.get("created_at")?;
                let decided: Option<DateTime<Utc>> = r.get("decided_at")?;
                let accepted: Option<DateTime<Utc>> = r.get("accepted_at")?;
                let at = if status == ProposalStatus::Accepted { accepted.or(decided) } else { decided }.unwrap_or(created);
                Ok(Decision {
                    element: r.get("element")?,
                    facet: r.get("facet")?,
                    answer,
                    at,
                    // Only text the owner typed is theirs; the rest is a note Hangar wrote.
                    reason: if r.get::<_, bool>("reason_by_owner")? { r.get("reason")? } else { None },
                    counts: !(by_hangar && status == ProposalStatus::Reverted),
                })
            })?;
            for d in rows {
                out.push(d?);
            }
            let mut q = c.prepare("SELECT automation_id, facet, status, reason, created_at, decided_at FROM suggestions WHERE COALESCE(decided_at, created_at) >= ?1")?;
            let rows = q.query_map([since], |r| {
                let status: SuggestionStatus = vocab(r, "status")?;
                let created: DateTime<Utc> = r.get("created_at")?;
                let decided: Option<DateTime<Utc>> = r.get("decided_at")?;
                Ok(Decision {
                    element: element_of(&r.get::<_, String>("automation_id")?),
                    facet: r.get("facet")?,
                    answer: of_suggestion(status),
                    at: decided.unwrap_or(created),
                    // The owner types no reason on a suggestion: what it holds is Hangar's own note.
                    reason: None,
                    counts: true,
                })
            })?;
            for d in rows {
                out.push(d?);
            }
            Ok(out)
        })
        .await
    }

    /// Save a new offer; `false` when one is already open for its element and family.
    pub async fn save_skip_offer(&self, o: SkipOffer) -> Result<bool> {
        self.call(move |c| {
            let n = c.execute(
                &format!("INSERT OR IGNORE INTO skip_offers ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"),
                params![o.id, o.element, o.family, to_json(&o.words), o.status.as_str(), o.upto, o.reason, o.created_at, o.decided_at],
            )?;
            Ok(n == 1)
        })
        .await
    }

    pub async fn get_skip_offer(&self, id: &str) -> Result<SkipOffer> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row(&format!("SELECT {COLUMNS} FROM skip_offers WHERE id = ?"), [&id], offer)
                .optional()?
                .ok_or_else(|| crate::StoreError::NotFound(format!("offer {id}")))
        })
        .await
    }

    /// The offers on one element (or every element with `None`), newest first.
    pub async fn skip_offers(&self, element: Option<&str>) -> Result<Vec<SkipOffer>> {
        let element = element.map(String::from);
        self.call(move |c| {
            let mut q = c.prepare(&format!(
                "SELECT {COLUMNS} FROM skip_offers WHERE ?1 IS NULL OR element = ?1 ORDER BY created_at DESC, id DESC"
            ))?;
            let rows = q.query_map([element], offer)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Move an offer from `from` to `to` (compare-and-set); `false` when it was not in `from`.
    pub async fn transition_skip_offer(&self, id: &str, from: SkipStatus, to: SkipStatus, reason: Option<String>) -> Result<bool> {
        let now = self.now();
        let id = id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE skip_offers SET status = ?3, reason = COALESCE(?4, reason), decided_at = ?5 WHERE id = ?1 AND status = ?2",
                params![id, from.as_str(), to.as_str(), reason, now],
            )?;
            Ok(n == 1)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(id: &str, element: &str) -> SkipOffer {
        SkipOffer {
            id: id.into(),
            element: element.into(),
            family: "action.contract".into(),
            words: vec!["action.contract".into()],
            status: SkipStatus::Pending,
            upto: Utc::now(),
            reason: None,
            created_at: Utc::now(),
            decided_at: None,
        }
    }

    #[tokio::test]
    async fn one_open_offer_per_element_and_family_moved_by_compare_and_set() {
        let s = Store::in_memory().expect("store");
        assert!(s.save_skip_offer(o("a", "action:note")).await.expect("save"));
        assert!(!s.save_skip_offer(o("b", "action:note")).await.expect("save"), "one open offer");
        assert!(s.save_skip_offer(o("c", "action:other")).await.expect("save"));
        assert!(s.transition_skip_offer("a", SkipStatus::Pending, SkipStatus::Kept, None).await.expect("kept"));
        assert!(!s.transition_skip_offer("a", SkipStatus::Pending, SkipStatus::Applying, None).await.expect("not pending"));
        assert!(s.save_skip_offer(o("b", "action:note")).await.expect("save"), "a kept offer is closed");
        let got = s.get_skip_offer("a").await.expect("get");
        assert_eq!((got.status, got.words.len()), (SkipStatus::Kept, 1));
        assert!(got.decided_at.is_some());
        assert_eq!(s.skip_offers(Some("action:note")).await.expect("list").len(), 2);
        assert_eq!(s.skip_offers(None).await.expect("list").len(), 3);
        assert!(s.get_skip_offer("zzz").await.is_err());
    }

    #[test]
    fn suggestion_ids_become_elements() {
        assert_eq!(element_of("vote"), "automation:vote");
        assert_eq!(element_of("action:note"), "action:note");
        assert_eq!(element_of("automation:vote"), "automation:vote");
    }
}
