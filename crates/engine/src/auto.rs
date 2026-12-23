//! A Low-risk learned rule Hangar applies itself once the automation's evals
//! all pass with it (`analyse: { auto: low }`, #14 slice 14).
//!
//! When such a rule is proposed, Hangar starts the same check the owner's
//! "Check with evals" starts, as actor `hangar`, only when its cost is
//! bounded and fits the month's budget. At the end of the check it accepts
//! the rule only when every eval ran on both sides and passes with it, none
//! breaks and none is flaky, and nothing changed meanwhile (the rule, the
//! automation's fingerprint, `learned.md`, the hold, the opt-in). Otherwise
//! the proposal waits for the owner, with why. Nothing here runs at startup
//! or retries: a check a restart interrupted leaves the proposal waiting.

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use hangar_core::analyse::{self as core, BY_HANGAR, Outcome, Proposal, ProposalStatus, Risk};
use hangar_core::eval::EvalResult;
use serde::Serialize;
use serde_json::json;

use crate::Engine;

/// Days after the owner reverts a rule Hangar applied during which Hangar
/// applies nothing itself for that automation.
pub const AUTO_PAUSE_DAYS: i64 = 30;

/// What Hangar applying rules itself looks like for one automation, on its
/// Learning card.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AutoView {
    /// Why Hangar applies nothing itself now, though `auto: low` is set.
    pub paused: Option<String>,
}

/// A finished check started by Hangar, as [`Engine::auto_finish`] judges it.
pub(crate) struct Finished<'a> {
    pub automation_id: &'a str,
    pub set_id: &'a str,
    pub proposal_id: &'a str,
    pub rule: &'a str,
    /// `learned.md`'s hash when the check started.
    pub base: &'a str,
    /// The set's fingerprint when the check started.
    pub fingerprint: &'a str,
    pub stopped: Option<&'a str>,
    pub results: &'a [EvalResult],
}

impl<S: crate::Scope> Engine<S> {
    /// Whether an automation lets Hangar apply its own Low-risk rules.
    fn auto_on(&self, automation_id: &str) -> bool {
        self.registry().automations.get(automation_id).is_some_and(|a| a.spec.analyse.auto_low())
    }

    /// Why Hangar applies nothing itself for an automation now, though it is
    /// opted in: an applied rule judged worse, or a rule Hangar applied that
    /// the owner reverted recently.
    pub(crate) async fn auto_paused(&self, automation_id: &str) -> crate::Result<Option<String>> {
        let el = crate::analyse::element(automation_id);
        let proposals = self.inner.store.proposals(Some(&el), &[]).await?;
        let since = self.now() - chrono::Duration::days(AUTO_PAUSE_DAYS);
        if let Some(p) = proposals.iter().find(|p| {
            p.status == ProposalStatus::Reverted && p.applied_by.as_deref() == Some(BY_HANGAR) && p.decided_at.is_some_and(|d| d > since)
        }) {
            let until = p.decided_at.unwrap_or_else(|| self.now()) + chrono::Duration::days(AUTO_PAUSE_DAYS);
            return Ok(Some(format!(
                "you reverted a rule Hangar applied, so it applies nothing itself here until {}",
                until.format("%-d %b %Y")
            )));
        }
        let accepted: Vec<Proposal> = proposals.into_iter().filter(|p| p.status == ProposalStatus::Accepted).collect();
        if self.measured(&el, &accepted).await?.iter().any(|r| r.measure.is_some_and(|m| m.outcome == Outcome::Worse)) {
            return Ok(Some(
                "a learned rule made drafts worse: Hangar applies nothing itself until you revert it or its measure recovers".into(),
            ));
        }
        Ok(None)
    }

    /// The Learning card's line on `auto: low`, when it is set.
    pub(crate) async fn auto_view(&self, automation_id: &str) -> crate::Result<Option<AutoView>> {
        if !self.auto_on(automation_id) {
            return Ok(None);
        }
        Ok(Some(AutoView { paused: self.auto_paused(automation_id).await? }))
    }
}

impl Engine {
    /// After a proposal is saved: with `auto: low` and a Low-risk facet,
    /// start its check; otherwise (or when it cannot start) tell the owner,
    /// when `tell` (a proposal the owner asked for needs no notice).
    pub(crate) async fn after_proposed(&self, p: &Proposal, name: &str, tell: bool) {
        let automation = p.element.strip_prefix("automation:").unwrap_or(&p.element).to_string();
        // A rule that stops findings being raised is never applied by Hangar itself (#78).
        if !self.auto_on(&automation) || core::facet(&p.facet).map(|f| f.risk) != Some(Risk::Low) || p.facet == core::AUTOMATION_FINDINGS.id
        {
            if tell {
                self.alert(
                    Alert::new(AlertKind::Learning, Rules::learning_proposal(&p.id)).of(&automation).at(format!("inbox/{}", p.id)),
                    &format!("Proposed change: {name}"),
                    &p.rule,
                );
            }
            return;
        }
        match self.auto_start(p, &automation).await {
            Ok(()) => self.alert(
                Alert::new(AlertKind::Learning, Rules::learning_proposal(&p.id)).of(&automation).at(format!("inbox/{}", p.id)),
                &format!("Checking a proposed rule: {name}"),
                &format!("Hangar applies it if every eval passes with it (analyse: auto: low). {}", p.rule),
            ),
            Err(why) => {
                self.audit(BY_HANGAR, "proposal.auto_skipped", format!("proposal:{}", p.id), json!({ "why": why })).await;
                self.alert(
                    Alert::new(AlertKind::Learning, Rules::learning_proposal(&p.id)).of(&automation).at(format!("inbox/{}", p.id)),
                    &format!("Proposed change: {name}"),
                    &format!("Hangar did not check it itself: {why}. {}", p.rule),
                );
                self.inner.bus.publish("proposal", Some(&p.id));
            }
        }
    }

    /// Start Hangar's own check of a proposal, or why it does not.
    async fn auto_start(&self, p: &Proposal, automation_id: &str) -> std::result::Result<(), String> {
        if let Some(why) = self.auto_paused(automation_id).await.map_err(|e| e.to_string())? {
            return Err(why);
        }
        let reg = self.registry();
        let files = crate::evals::eval_files(&reg, automation_id);
        if files.is_empty() {
            return Err("it has no evals".into());
        }
        if let Some(f) = files.iter().find(|f| f.spec.is_err()) {
            return Err(format!("its eval {} does not load", f.name));
        }
        let (cap, capped) = self.eval_cap(&reg, automation_id);
        if !capped {
            return Err("its AI tool does not cap what each eval run may cost".into());
        }
        let most = cap * files.len() as f64 * 3.0;
        if let Some(left) = self.month_left(Some(automation_id)).await.map_err(|e| e.to_string())? {
            if left < most {
                return Err(format!("this month's budget has ${left:.2} left and the check may cost up to ${most:.2}"));
            }
        }
        self.check_proposal(&p.id, BY_HANGAR).await.map(|_| ()).map_err(|e| e.to_string())
    }

    /// The end of a check Hangar started: apply the rule when it may, or
    /// leave it waiting for the owner with why.
    pub(crate) async fn auto_finish(&self, f: Finished<'_>) {
        self.stale_skipped_proposals().await;
        let held = match self.auto_refusal(&f).await {
            None => self.auto_apply(&f).await.err(),
            why => why,
        };
        let Some(why) = held else { return };
        self.audit(BY_HANGAR, "proposal.auto_held", format!("proposal:{}", f.proposal_id), json!({ "set": f.set_id, "why": why })).await;
        // A word for a rule still waiting, or one Hangar failed to write;
        // none when the owner decided meanwhile.
        let name = self.automation_name(f.automation_id);
        match self.inner.store.get_proposal(f.proposal_id).await {
            Ok(p) if p.status == ProposalStatus::Pending => {
                self.alert(
                    Alert::new(AlertKind::Learning, Rules::low()).of(f.automation_id).at(format!("automations/{}", f.automation_id)),
                    &format!("A proposed rule waits for you: {name}"),
                    &format!("Hangar did not apply it: {why}."),
                );
            }
            Ok(p) if p.applied_by.as_deref() == Some(BY_HANGAR) => {
                self.alert(
                    Alert::new(AlertKind::Learning, Rules::low()).of(f.automation_id).at(format!("automations/{}", f.automation_id)),
                    &format!("Hangar could not apply a learned rule: {name}"),
                    &format!("Nothing was written: {why}."),
                );
            }
            _ => {}
        }
        self.inner.bus.publish("proposal", Some(f.proposal_id));
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Why a finished check does not let Hangar apply its rule.
    async fn auto_refusal(&self, f: &Finished<'_>) -> Option<String> {
        if let Some(why) = f.stopped {
            return Some(format!("the check stopped: {why}"));
        }
        let evals = crate::evals::eval_files(&self.registry(), f.automation_id).len();
        if let Some(why) = hangar_core::eval::auto_apply_refusal(f.results, evals) {
            return Some(why);
        }
        let now = self.eval_fingerprint(f.automation_id).await.ok();
        let rule_hash = &crate::evals::sha256(f.rule.as_bytes())[..16];
        if now.map(|n| format!("{n}+{rule_hash}")).as_deref() != Some(f.fingerprint) {
            return Some("the automation changed while its evals ran".into());
        }
        if self.learned_hash(f.automation_id) != f.base {
            return Some("learned.md changed while its evals ran".into());
        }
        if let Err(e) = self.refuse_if_held(f.automation_id).await {
            return Some(e.to_string());
        }
        if !self.auto_on(f.automation_id) {
            return Some("analyse: auto: low is no longer set".into());
        }
        match self.auto_paused(f.automation_id).await {
            Ok(None) => None,
            Ok(Some(why)) => Some(why),
            Err(e) => Some(e.to_string()),
        }
    }
}

impl Engine {
    /// Accept the rule exactly as checked, as Hangar.
    async fn auto_apply(&self, f: &Finished<'_>) -> std::result::Result<(), String> {
        if !self.inner.store.start_applying_checked(f.proposal_id, f.rule).await.map_err(|e| e.to_string())? {
            return Err("it is no longer waiting with the rule as checked".into());
        }
        self.write_accepted(f.proposal_id, f.automation_id, BY_HANGAR, Some(f.set_id)).await.map_err(|e| e.to_string())?;
        self.alert(
            Alert::new(AlertKind::Learning, Rules::low()).of(f.automation_id).at(format!("automations/{}", f.automation_id)),
            &format!("Applied a learned rule: {}", self.automation_name(f.automation_id)),
            &format!("Its {} evals all pass with it (analyse: auto: low). Revert it from the Learning card. {}", f.results.len(), f.rule),
        );
        Ok(())
    }
}

impl<S: crate::Scope> Engine<S> {
    pub(crate) fn automation_name(&self, automation_id: &str) -> String {
        self.registry().automations.get(automation_id).map_or_else(|| automation_id.to_string(), |a| a.spec.name.clone())
    }

    /// The latest word on Hangar's own check of a proposal: why it did not
    /// start, or why it did not apply the rule. Only while it is current: a
    /// check run since (the owner's Check again) replaces it.
    pub(crate) async fn auto_note(&self, proposal_id: &str) -> Option<String> {
        let audit = self
            .inner
            .store
            .list_audit(hangar_store::AuditFilter { subject: Some(format!("proposal:{proposal_id}")), ..Default::default() })
            .await
            .ok()?;
        let e = audit.iter().filter(|e| e.action == "proposal.auto_skipped" || e.action == "proposal.auto_held").max_by_key(|e| e.at)?;
        let latest = self.inner.store.proposal_eval_sets(proposal_id).await.ok()?.into_iter().next();
        let current = match (&latest, e.detail.get("set").and_then(|v| v.as_str())) {
            (None, _) => true,
            (Some(l), Some(set)) => l.id == set,
            (Some(_), None) => false,
        };
        let why = e.detail.get("why").and_then(|v| v.as_str()).filter(|_| current)?;
        Some(if e.action == "proposal.auto_held" {
            format!("Hangar did not apply it: {why}")
        } else {
            format!("Hangar did not check it itself: {why}")
        })
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use std::path::Path;
    use std::sync::Arc;

    use hangar_core::analyse::Proposal;
    use hangar_core::eval::{EvalResult, Observed, Verdict};

    use super::*;
    use crate::notify::RecordingNotifier;

    const RULE: &str = "Name the checks you ran, then the vote.";

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn engine(r: &Path, notes: &RecordingNotifier) -> Engine {
        write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
        write(r, "automations/vote/automation.yaml", "name: Vote\nanalyse: { auto: low }\n");
        write(r, "automations/vote/evals/a.yaml", "inputs: {}\n");
        Engine::builder(r)
            .store(hangar_store::Store::in_memory().expect("store"))
            .notifier(Arc::new(notes.clone()))
            .build()
            .expect("engine")
    }

    async fn pending(e: &Engine) -> String {
        let p = Proposal {
            id: hangar_core::model::new_id(),
            element: "automation:vote".into(),
            facet: "guideline.text".into(),
            file: "automations/vote/guidelines/learned.md".into(),
            rule: RULE.into(),
            rationale: String::new(),
            expected: String::new(),
            evidence: vec![],
            risk: Risk::Low,
            status: ProposalStatus::Pending,
            reason: None,
            created_at: Utc::now(),
            decided_at: None,
            snooze_until: None,
            accepted_at: None,
            applied_by: None,
        };
        let id = p.id.clone();
        e.inner.store.save_proposal(p).await.expect("saved");
        id
    }

    fn clean() -> Vec<EvalResult> {
        let arm = EvalResult {
            name: "a".into(),
            file_hash: String::new(),
            run_id: Some("r".into()),
            passed: true,
            checks: vec![],
            observed: Observed::default(),
            problem: None,
            control: None,
            verdict: None,
            repeat: None,
        };
        vec![EvalResult { control: Some(Box::new(arm.clone())), verdict: Some(Verdict::Same), ..arm }]
    }

    async fn print(e: &Engine) -> String {
        format!("{}+{}", e.eval_fingerprint("vote").await.expect("print"), &crate::evals::sha256(RULE.as_bytes())[..16])
    }

    #[tokio::test]
    async fn hangar_applies_only_what_is_unchanged_since_the_check_began() {
        let home = tempfile::tempdir().expect("tempdir");
        let notes = RecordingNotifier::default();
        let e = engine(home.path(), &notes);
        let pid = pending(&e).await;
        let (fp, base, results) = (print(&e).await, e.learned_hash("vote"), clean());
        let finished = |fingerprint: &str, base: &str, stopped: Option<&str>| -> (String, String, Option<String>) {
            (fingerprint.to_string(), base.to_string(), stopped.map(str::to_string))
        };
        let judge = |(fingerprint, base, stopped): (String, String, Option<String>)| {
            let (e, pid, results) = (&e, pid.clone(), results.clone());
            async move {
                e.auto_refusal(&Finished {
                    automation_id: "vote",
                    set_id: "s",
                    proposal_id: &pid,
                    rule: RULE,
                    base: &base,
                    fingerprint: &fingerprint,
                    stopped: stopped.as_deref(),
                    results: &results,
                })
                .await
            }
        };
        assert_eq!(judge(finished(&fp, &base, None)).await, None);
        assert_eq!(judge(finished(&fp, &base, Some("x"))).await.as_deref(), Some("the check stopped: x"));
        assert_eq!(judge(finished("other", &base, None)).await.as_deref(), Some("the automation changed while its evals ran"));
        assert_eq!(judge(finished(&fp, "other", None)).await.as_deref(), Some("learned.md changed while its evals ran"));
        e.inner.store.trip("vote", "r1").await.expect("held");
        assert!(judge(finished(&fp, &base, None)).await.is_some_and(|w| w.contains("is held")));
        // Held: Hangar's own check does not start either, and says why.
        let p = e.inner.store.get_proposal(&pid).await.expect("p");
        assert!(e.auto_start(&p, "vote").await.is_err_and(|w| w.contains("is held")));
        e.inner.store.release_trip("vote", None).await.expect("released");
        // The opt-in removed meanwhile (the print ignores `analyse:`).
        write(home.path(), "automations/vote/automation.yaml", "name: Vote\n");
        e.reload();
        assert_eq!(print(&e).await, fp);
        assert_eq!(judge(finished(&fp, &base, None)).await.as_deref(), Some("analyse: auto: low is no longer set"));
        // Back on, but the owner reverted a rule Hangar applied meanwhile.
        write(home.path(), "automations/vote/automation.yaml", "name: Vote\nanalyse: { auto: low }\n");
        e.reload();
        let reverted = Proposal {
            id: hangar_core::model::new_id(),
            status: ProposalStatus::Reverted,
            applied_by: Some(BY_HANGAR.into()),
            decided_at: Some(Utc::now()),
            ..e.inner.store.get_proposal(&pid).await.expect("p")
        };
        e.inner.store.save_proposal(reverted).await.expect("saved");
        assert!(judge(finished(&fp, &base, None)).await.is_some_and(|w| w.starts_with("you reverted a rule Hangar applied")));
    }

    #[tokio::test]
    async fn the_rule_applied_is_the_rule_checked() {
        let home = tempfile::tempdir().expect("tempdir");
        let notes = RecordingNotifier::default();
        let e = engine(home.path(), &notes);
        let results = clean();
        let run = |pid: String, fp: String, base: String| {
            let (e, results) = (&e, results.clone());
            async move {
                e.auto_finish(Finished {
                    automation_id: "vote",
                    set_id: "s",
                    proposal_id: &pid,
                    rule: RULE,
                    base: &base,
                    fingerprint: &fp,
                    stopped: None,
                    results: &results,
                })
                .await;
            }
        };
        // The owner edited the rule after the last eval: nothing is applied.
        let pid = pending(&e).await;
        assert!(e.inner.store.set_proposal_rule(&pid, "Say what you checked, then vote.").await.expect("edited"));
        run(pid.clone(), print(&e).await, e.learned_hash("vote")).await;
        let p = e.inner.store.get_proposal(&pid).await.expect("p");
        assert_eq!((p.status, p.applied_by), (ProposalStatus::Pending, None));
        assert_eq!(e.auto_note(&pid).await.as_deref(), Some("Hangar did not apply it: it is no longer waiting with the rule as checked"));
        // The line is already there (the owner wrote it): stale, and the owner is told.
        e.reject_proposal(&pid, None).await.expect("out of the way");
        write(home.path(), "automations/vote/guidelines/learned.md", &format!("# Learned\n\n- {RULE}\n"));
        e.reload();
        let pid = pending(&e).await;
        run(pid.clone(), print(&e).await, e.learned_hash("vote")).await;
        let p = e.inner.store.get_proposal(&pid).await.expect("p");
        assert_eq!((p.status, p.applied_by.as_deref()), (ProposalStatus::Stale, Some("hangar")));
        let told = notes.sent.lock().map(|s| s.clone()).unwrap_or_default();
        assert!(
            told.last().is_some_and(|(t, b)| t == "Hangar could not apply a learned rule: Vote" && b.starts_with("Nothing was written:")),
            "{told:?}"
        );
    }
}
