//! `seen`: one fingerprint per decidable item (#62), the same mechanism for every decision.
//!
//! Every item the owner can decide (a draft, a need, a suggestion, a proposal, a run waiting for a
//! look) carries a `seen`: a stable digest of exactly what the owner is shown and what the decision
//! depends on. Every decision sends back the `seen` of what was drawn, and the engine compares it with
//! the item's current one before deciding, so a decision is only ever made on the item as it was seen.
//!
//! Pure: the facts in, a digest out. One function per kind, hashing the fields the page renders; a
//! field the page does not show (an id, a timestamp, bookkeeping) is not in the digest, so it cannot
//! refuse a decision the owner could not have known about.
//!
//! Values are length-prefixed and every digest starts with its kind, so no value can pose as the start
//! of the next field and no kind's digest can equal another's.

use sha2::{Digest, Sha256};

use crate::contract::RuleCheck;
use crate::model::Draft;
use crate::needs::Need;
use crate::question::Question;

/// What the engine says when a decision's `seen` no longer matches the item.
pub const CHANGED: &str = "this changed since you looked: look at it again";

/// What the engine says when a decision came without one.
pub const MISSING: &str = "a decision must say what it was made on (`seen`): load the item again";

/// A digest being built, field by field.
struct Print(Sha256);

impl Print {
    fn new(kind: &str) -> Print {
        let mut p = Print(Sha256::new());
        p.text("kind", kind);
        p
    }

    fn text(&mut self, name: &str, value: &str) -> &mut Print {
        self.0.update(name.as_bytes());
        self.0.update((value.len() as u64).to_le_bytes());
        self.0.update(value.as_bytes());
        self
    }

    fn opt(&mut self, name: &str, value: Option<&str>) -> &mut Print {
        self.text(name, value.unwrap_or(""))
    }

    fn flag(&mut self, name: &str, value: bool) -> &mut Print {
        self.text(name, if value { "1" } else { "0" })
    }

    fn list<S: AsRef<str>>(&mut self, name: &str, values: &[S]) -> &mut Print {
        self.text(&format!("{name}#"), &values.len().to_string());
        for (i, v) in values.iter().enumerate() {
            self.text(&format!("{name}{i}"), v.as_ref());
        }
        self
    }

    /// A question: what is asked, what each choice does and the one recommended, with its reason.
    fn question(&mut self, q: Option<&Question>) -> &mut Print {
        let Some(q) = q else { return self.text("question", "") };
        self.text("question", q.kind.as_str());
        for (i, c) in q.choices.iter().enumerate() {
            self.text(&format!("q{i}.id"), c.id);
            self.text(&format!("q{i}.label"), &c.label);
            self.text(&format!("q{i}.effect"), &c.effect);
            self.flag(&format!("q{i}.widens"), c.widens);
        }
        self.opt("q.recommended", q.recommended);
        self.opt("q.reason", q.reason.as_deref())
    }

    fn done(&self) -> String {
        self.0.clone().finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// A draft, as the Inbox and a chat show it: the text (target, subject, body, why), who it goes to and
/// what Hangar read about the message it replies to, the action's contract against the text now,
/// whether its case is flagged, and its state. `contract` is the action's rules against the text
/// ([`crate::contract::Contract::evaluate`]); `flagged` is whether its case is flagged for possible
/// prompt injection.
pub fn draft(d: &Draft, contract: &[RuleCheck], flagged: bool) -> String {
    draft_as(d, d.status, contract, flagged)
}

/// [`draft`] as it would be in `status`: the gate compares a draft it has just claimed against the
/// digest of the state it claimed it from.
pub fn draft_as(d: &Draft, status: crate::enums::DraftStatus, contract: &[RuleCheck], flagged: bool) -> String {
    let mut p = Print::new("draft");
    p.text("automation", &d.automation_id)
        .text("action", &d.action)
        .opt("target", d.target.as_deref())
        .opt("subject", d.subject.as_deref())
        .text("body", &d.body)
        .opt("why", d.rationale.as_deref())
        .text("status", status.as_str())
        .opt("outcome", d.outcome.as_deref())
        .flag("shadow", d.shadow)
        .flag("flagged", flagged);
    if let Some(x) = &d.delivery {
        p.opt("message", x.message_id.as_deref()).opt("thread", x.thread_id.as_deref()).list("to", &x.to).list("cc", &x.cc);
        p.opt("unchecked", x.unchecked.as_deref());
        if let Some(r) = &x.resolved {
            // What the page says the reply answers: its sender, subject and thread.
            p.text("r.sender", &r.sender).text("r.subject", &r.subject).opt("r.thread", r.thread_id.as_deref());
        }
    }
    for (i, c) in contract.iter().enumerate() {
        p.text(&format!("c{i}.rule"), &c.rule).opt(&format!("c{i}.broken"), c.broken.as_deref());
    }
    p.done()
}

/// A need's row: what it says, what it is about, and the question with its recommendation (#46).
pub fn need(n: &Need) -> String {
    let mut p = Print::new("need");
    p.text("key", n.kind.as_str())
        .text("id", &n.key)
        .flag("critical", n.critical)
        .opt("automation", n.automation.as_deref())
        .opt("subject", n.subject.as_deref())
        .text("title", &n.title)
        .text("detail", &n.detail)
        .text("href", &n.href)
        .opt("since", n.since.map(|t| t.to_rfc3339()).as_deref())
        .question(n.question.as_ref());
    p.done()
}

/// A proposed rule, as the Inbox shows it: the rule and why, what it changes and where, its evidence,
/// its risk and state, and the question (which carries the check's verdict counts).
pub fn proposal(p: &crate::analyse::Proposal, question: Option<&Question>) -> String {
    let mut h = Print::new("proposal");
    h.text("id", &p.id)
        .text("element", &p.element)
        .text("facet", &p.facet)
        .text("file", &p.file)
        .text("rule", &p.rule)
        .text("rationale", &p.rationale)
        .text("expected", &p.expected)
        .list("evidence", &p.evidence)
        .text("risk", &format!("{:?}", p.risk))
        .text("status", p.status.as_str())
        .opt("reason", p.reason.as_deref())
        .question(question);
    h.done()
}

/// What a suggested setting shows besides the suggestion itself.
#[derive(Debug)]
pub struct SuggestionFacts<'a> {
    pub name: &'a str,
    pub file: &'a str,
    pub from_words: &'a str,
    pub to_words: &'a str,
    pub question: Option<&'a Question>,
}

/// A suggested setting: the change (from, to, in words and as written), what it is based on, its state,
/// and the question.
pub fn suggestion(s: &crate::tune::Suggestion, f: &SuggestionFacts<'_>) -> String {
    let mut h = Print::new("suggestion");
    h.text("id", &s.id)
        .text("automation", &s.automation_id)
        .text("facet", &s.facet)
        .text("from", &s.from)
        .text("to", &s.to)
        .text("runs", &s.runs.to_string())
        .text("days", &s.days.to_string())
        .opt("cost", s.cost_usd.map(|c| format!("{c:.6}")).as_deref())
        .list("evidence", &s.evidence)
        .text("status", s.status.as_str())
        .opt("reason", s.reason.as_deref())
        .text("name", f.name)
        .text("file", f.file)
        .text("from_words", f.from_words)
        .text("to_words", f.to_words)
        .question(f.question);
    h.done()
}

/// What a run's page shows that a decision on it depends on.
#[derive(Debug)]
pub struct RunFacts<'a> {
    pub id: &'a str,
    pub automation: &'a str,
    pub status: &'a str,
    pub error: Option<&'a str>,
    pub case: Option<&'a str>,
    /// Its signs of injection as the page lists them (JSON), when it has any.
    pub trip: Option<&'a str>,
    pub question: Option<&'a Question>,
}

/// A run that waits for the owner: a hold to look at, or a block to retry.
pub fn run(f: &RunFacts<'_>) -> String {
    let mut h = Print::new("run");
    h.text("id", f.id)
        .text("automation", f.automation)
        .text("status", f.status)
        .opt("error", f.error)
        .opt("case", f.case)
        .opt("trip", f.trip)
        .question(f.question);
    h.done()
}

/// An exact change to a file (a grant, a fix): the file and the changed lines. What the dialog shows
/// is what is written, so this is what a decision on it is made on.
pub fn change(file: &str, diff: &str) -> String {
    let mut h = Print::new("change");
    h.text("file", file).text("diff", diff);
    h.done()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enums::DraftStatus;
    use crate::model::{DeliveryTarget, ResolvedMessage};

    fn d() -> Draft {
        Draft {
            id: "d1".into(),
            run_id: "r1".into(),
            automation_id: "vote".into(),
            action: "reply".into(),
            target: Some("dev@example.org".into()),
            subject: Some("Re: plan".into()),
            body: "Looks good to me.".into(),
            rationale: Some("You asked to weigh in.".into()),
            policy: crate::enums::Policy::Approve,
            status: DraftStatus::Pending,
            outcome: None,
            created_at: chrono::Utc::now(),
            decided_at: None,
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: Some(DeliveryTarget {
                message_id: Some("m1".into()),
                to: vec!["dev@example.org".into()],
                resolved: Some(ResolvedMessage { subject: "plan".into(), sender: "rm@example.org".into(), ..Default::default() }),
                ..Default::default()
            }),
            shadow: false,
        }
    }

    fn all_different(hashes: Vec<String>) {
        let n = hashes.len();
        let mut h = hashes;
        h.sort();
        h.dedup();
        assert_eq!(h.len(), n, "every change gives a different digest");
    }

    #[test]
    fn a_draft_digest_changes_with_everything_the_inbox_shows() {
        let base = d();
        let check = vec![RuleCheck { rule: "no links".into(), broken: None }];
        let b = draft(&base, &check, false);
        assert_eq!(b, draft(&base.clone(), &check, false), "stable");
        assert_eq!(b.len(), 64);
        let edits: Vec<fn(&mut Draft)> = vec![
            |d| d.body.push('!'),
            |d| d.subject = Some("Re: other".into()),
            |d| d.target = Some("x".into()),
            |d| d.action = "other".into(),
            |d| d.automation_id = "other".into(),
            |d| d.rationale = Some("else".into()),
            |d| d.status = DraftStatus::Rejected,
            |d| d.outcome = Some("Hangar refused it".into()),
            |d| d.shadow = true,
            |d| d.delivery.as_mut().expect("d").to = vec!["evil@example.org".into()],
            |d| d.delivery.as_mut().expect("d").cc = vec!["dev@example.org".into()],
            |d| d.delivery.as_mut().expect("d").message_id = Some("m2".into()),
            |d| d.delivery.as_mut().expect("d").thread_id = Some("t2".into()),
            |d| d.delivery.as_mut().expect("d").unchecked = Some("not read".into()),
            |d| d.delivery.as_mut().expect("d").resolved.as_mut().expect("r").sender = "evil@example.org".into(),
            |d| d.delivery.as_mut().expect("d").resolved.as_mut().expect("r").subject = "other".into(),
            |d| d.delivery.as_mut().expect("d").resolved.as_mut().expect("r").thread_id = Some("t9".into()),
            |d| d.delivery = None,
        ];
        let mut hashes = vec![b.clone()];
        for e in edits {
            let mut x = base.clone();
            e(&mut x);
            hashes.push(draft(&x, &check, false));
        }
        hashes.push(draft(&base, &check, true));
        hashes.push(draft(&base, &[], false));
        hashes.push(draft(&base, &[RuleCheck { rule: "no links".into(), broken: Some("has one".into()) }], false));
        hashes.push(draft(&base, &[RuleCheck { rule: "other".into(), broken: None }], false));
        all_different(hashes);
    }

    #[test]
    fn a_draft_digest_ignores_what_the_inbox_does_not_show() {
        let base = d();
        let b = draft(&base, &[], false);
        let mut x = base.clone();
        x.id = "other-id".into();
        x.run_id = "other-run".into();
        x.created_at += chrono::Duration::days(3);
        x.decided_at = Some(chrono::Utc::now());
        x.send_at = Some(chrono::Utc::now());
        x.nothing_sent = true;
        x.policy = crate::enums::Policy::Auto;
        assert_eq!(draft(&x, &[], false), b);
        // A claimed draft is compared as the state it was claimed from.
        let mut claimed = base.clone();
        claimed.status = DraftStatus::Approved;
        assert_eq!(draft_as(&claimed, DraftStatus::Pending, &[], false), b);
        assert_ne!(draft(&claimed, &[], false), b);
    }

    #[test]
    fn a_value_cannot_pose_as_the_start_of_the_next_field() {
        let (mut a, mut b) = (d(), d());
        (a.subject, a.body) = (Some("ab".into()), "c".into());
        (b.subject, b.body) = (Some("a".into()), "bc".into());
        assert_ne!(draft(&a, &[], false), draft(&b, &[], false));
        let (mut a, mut b) = (d(), d());
        a.delivery.as_mut().expect("d").to = vec!["a".into(), "b".into()];
        b.delivery.as_mut().expect("d").to = vec!["ab".into()];
        assert_ne!(draft(&a, &[], false), draft(&b, &[], false));
    }

    fn q(recommended: Option<&'static str>, reason: &str) -> Question {
        use crate::question::{Choice, QuestionKind};
        Question {
            kind: QuestionKind::Proposal,
            choices: vec![
                Choice { id: "accept", label: "Accept".into(), effect: "Adds it.".into(), widens: false },
                Choice { id: "reject", label: "Reject".into(), effect: "Drops it.".into(), widens: false },
            ],
            recommended,
            reason: recommended.map(|_| reason.into()),
        }
    }

    fn n() -> Need {
        Need {
            kind: crate::needs::NeedKind::Health,
            key: "health:a".into(),
            critical: false,
            automation: Some("a".into()),
            subject: Some("a".into()),
            title: "a fails".into(),
            detail: "one check".into(),
            href: "#/health".into(),
            since: None,
            question: Some(q(Some("accept"), "because")),
        }
    }

    #[test]
    fn a_need_digest_changes_with_the_row_and_its_question_only() {
        let base = n();
        let b = need(&base);
        assert_eq!(b, need(&base.clone()));
        let edits: Vec<fn(&mut Need)> = vec![
            |n| n.kind = crate::needs::NeedKind::Channel,
            |n| n.key = "health:b".into(),
            |n| n.critical = true,
            |n| n.automation = None,
            |n| n.subject = Some("b".into()),
            |n| n.title.push('!'),
            |n| n.detail.push('!'),
            |n| n.href = "#/other".into(),
            |n| n.since = Some(chrono::Utc::now()),
            |n| n.question = None,
            |n| n.question = Some(q(Some("reject"), "because")),
            |n| n.question = Some(q(Some("accept"), "another reason")),
            |n| n.question = Some(q(None, "")),
            |n| n.question.as_mut().expect("q").choices[0].effect = "Adds it twice.".into(),
            |n| n.question.as_mut().expect("q").choices[0].label = "Take it".into(),
            |n| n.question.as_mut().expect("q").choices[1].widens = true,
            |n| n.question.as_mut().expect("q").choices.pop().map(drop).unwrap_or_default(),
            |n| n.question.as_mut().expect("q").kind = crate::question::QuestionKind::Suggestion,
        ];
        let mut hashes = vec![b];
        for e in edits {
            let mut x = base.clone();
            e(&mut x);
            hashes.push(need(&x));
        }
        all_different(hashes);
    }

    fn proposal_of() -> crate::analyse::Proposal {
        crate::analyse::Proposal {
            id: "p1".into(),
            element: "automation:vote".into(),
            facet: "guideline".into(),
            file: "automations/vote/learned.md".into(),
            rule: "Be brief.".into(),
            rationale: "You cut it.".into(),
            expected: "Fewer edits.".into(),
            evidence: vec!["s1".into()],
            risk: crate::analyse::Risk::Low,
            status: crate::analyse::ProposalStatus::Pending,
            reason: None,
            created_at: chrono::Utc::now(),
            decided_at: None,
            snooze_until: None,
            accepted_at: None,
            applied_by: None,
        }
    }

    #[test]
    fn a_proposal_digest_changes_with_the_rule_and_its_check_not_with_bookkeeping() {
        let base = proposal_of();
        let qn = q(Some("accept"), "0 of 3 evals break");
        let b = proposal(&base, Some(&qn));
        let edits: Vec<fn(&mut crate::analyse::Proposal)> = vec![
            |p| p.id = "p2".into(),
            |p| p.element = "automation:other".into(),
            |p| p.facet = "other".into(),
            |p| p.file = "other.md".into(),
            |p| p.rule = "Be briefer.".into(),
            |p| p.rationale = "else".into(),
            |p| p.expected = "else".into(),
            |p| p.evidence.push("s2".into()),
            |p| p.risk = crate::analyse::Risk::Security,
            |p| p.status = crate::analyse::ProposalStatus::Snoozed,
            |p| p.reason = Some("why".into()),
        ];
        let mut hashes = vec![b.clone(), proposal(&base, None), proposal(&base, Some(&q(Some("accept"), "1 of 3 evals break")))];
        for e in edits {
            let mut x = base.clone();
            e(&mut x);
            hashes.push(proposal(&x, Some(&qn)));
        }
        all_different(hashes);
        let mut x = base.clone();
        x.created_at += chrono::Duration::days(1);
        x.decided_at = Some(chrono::Utc::now());
        x.snooze_until = Some(chrono::Utc::now());
        x.accepted_at = Some(chrono::Utc::now());
        x.applied_by = Some("hangar".into());
        assert_eq!(proposal(&x, Some(&qn)), b, "what the Inbox does not show does not change it");
    }

    #[test]
    fn a_suggestion_digest_changes_with_the_change_and_what_it_says() {
        use crate::tune::{Suggestion, SuggestionStatus};
        let s = Suggestion {
            id: "s1".into(),
            automation_id: "vote".into(),
            facet: "trigger.schedule".into(),
            from: "0 * * * *".into(),
            to: "0 */6 * * *".into(),
            runs: 5,
            evidence: vec!["r1".into()],
            days: 3,
            cost_usd: Some(0.5),
            status: SuggestionStatus::Pending,
            reason: None,
            created_at: chrono::Utc::now(),
            decided_at: None,
        };
        let qn = q(Some("accept"), "r");
        fn f(qq: Option<&Question>) -> SuggestionFacts<'_> {
            SuggestionFacts { name: "Vote", file: "a.yaml", from_words: "hourly", to_words: "every 6 hours", question: qq }
        }
        let b = suggestion(&s, &f(Some(&qn)));
        let edits: Vec<fn(&mut Suggestion)> = vec![
            |s| s.id = "s2".into(),
            |s| s.automation_id = "o".into(),
            |s| s.facet = "o".into(),
            |s| s.from = "o".into(),
            |s| s.to = "o".into(),
            |s| s.runs = 6,
            |s| s.days = 4,
            |s| s.cost_usd = None,
            |s| s.evidence.push("r2".into()),
            |s| s.status = SuggestionStatus::Applied,
            |s| s.reason = Some("r".into()),
        ];
        let mut hashes = vec![b.clone(), suggestion(&s, &f(None))];
        for e in edits {
            let mut x = s.clone();
            e(&mut x);
            hashes.push(suggestion(&x, &f(Some(&qn))));
        }
        let mut other = f(Some(&qn));
        other.name = "Other";
        hashes.push(suggestion(&s, &other));
        let mut other = f(Some(&qn));
        other.file = "b.yaml";
        hashes.push(suggestion(&s, &other));
        let mut other = f(Some(&qn));
        other.from_words = "daily";
        hashes.push(suggestion(&s, &other));
        let mut other = f(Some(&qn));
        other.to_words = "never";
        hashes.push(suggestion(&s, &other));
        all_different(hashes);
        let mut x = s.clone();
        x.created_at += chrono::Duration::days(2);
        x.decided_at = Some(chrono::Utc::now());
        assert_eq!(suggestion(&x, &f(Some(&qn))), b);
    }

    #[test]
    fn a_run_and_a_change_digest_cover_what_is_shown() {
        let qn = q(Some("accept"), "r");
        let base =
            || RunFacts { id: "r1", automation: "a", status: "blocked", error: Some("e"), case: None, trip: None, question: Some(&qn) };
        let b = run(&base());
        let mut hashes = vec![b.clone()];
        let mut x = base();
        x.id = "r2";
        hashes.push(run(&x));
        let mut x = base();
        x.automation = "b";
        hashes.push(run(&x));
        let mut x = base();
        x.status = "failed";
        hashes.push(run(&x));
        let mut x = base();
        x.error = None;
        hashes.push(run(&x));
        let mut x = base();
        x.case = Some("c");
        hashes.push(run(&x));
        let mut x = base();
        x.trip = Some("[]");
        hashes.push(run(&x));
        let mut x = base();
        x.question = None;
        hashes.push(run(&x));
        all_different(hashes);
        all_different(vec![change("a.yaml", "+x"), change("b.yaml", "+x"), change("a.yaml", "+y"), change("a.yaml", "")]);
        assert_ne!(change("a", "b"), run(&base()), "kinds never collide");
    }
}
