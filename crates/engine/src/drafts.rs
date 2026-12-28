//! Drafts and outward actions.
//!
//! A draft is decided exactly once (the store moves it from `pending`
//! atomically), and an approved draft is carried out by its action from
//! `actions.yaml`, never by the agent. Every step is audited with the final text.

use hangar_core::alerts::{Alert, Kind as AlertKind, Rules};
use std::collections::BTreeMap;
use std::time::Duration;

use chrono::Utc;
use hangar_core::enums::{DraftStatus, ItemStatus, Owner, Priority};
use hangar_core::model::{ActionItem, Draft, Triage, new_id};
use hangar_core::spec::action::{ActionKind, DraftField, render_arg};
use serde::Deserialize;
use serde_json::json;

use crate::deliver::{AgentAction, Deliver, Delivered, Failure};
use crate::process;
pub use crate::remote::Origin;
use crate::{Engine, EngineError, Result};

/// How late a window's timer may be before a send the owner approved is put back in the Inbox instead of waiting for it.
const LAPSED_GRACE_SECS: i64 = 60;

/// The default time a command action may take.
const ACTION_TIMEOUT_SECS: u64 = 120;

/// Edits the owner makes while approving.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DraftEdit {
    pub body: Option<String>,
    pub subject: Option<String>,
    pub target: Option<String>,
}

/// Why an outward send did not start: its audit row could not be written, and nothing goes out unrecorded.
pub(crate) const UNAUDITED: &str = "Hangar could not write its audit log, so nothing was sent. Check the disk, then send it again.";

/// The error for [`UNAUDITED`].
pub(crate) fn unaudited() -> EngineError {
    EngineError::Io(UNAUDITED.into())
}

/// What drafts decided in one batch share (#45): only that they were decided together. Each keeps its own
/// full undo window.
pub(crate) struct Together {
    /// How many drafts the owner decided at once: the friction log's batch size.
    pub size: u32,
}

/// An audit payload that also says the decision was part of a batch.
fn with_batch(mut payload: serde_json::Value, together: Option<&Together>) -> serde_json::Value {
    if let (Some(t), Some(o)) = (together, payload.as_object_mut()) {
        o.insert("batch".into(), json!(t.size));
    }
    payload
}

/// What makes two drafts the same message: one automation, one action, and
/// the message it replies to (or one target, or one subject). `None` when
/// there is none of them.
pub(crate) fn same_message(d: &Draft) -> Option<(String, String, String)> {
    // A page is the same page by what it does and where (and, for a new page, by its title).
    if let Some(w) = &d.page {
        // New text added to a page is not a newer version of other new text: each is its own.
        if w.mode == hangar_core::page::Mode::Append {
            return None;
        }
        let title = if w.mode == hangar_core::page::Mode::Create { d.subject.as_deref().map(str::trim).unwrap_or_default() } else { "" };
        return Some((d.automation_id.clone(), d.action.clone(), format!("page:{}:{}:{title}", w.mode, w.page)));
    }
    let message = d.delivery.as_ref().and_then(|x| x.message_id.as_deref()).map(|m| format!("message:{m}"));
    let to = message.or_else(|| d.target.as_deref().filter(|t| !t.trim().is_empty()).map(|t| format!("target:{}", t.trim())));
    let to = to.or_else(|| d.subject.as_deref().filter(|s| !s.trim().is_empty()).map(|s| format!("subject:{}", s.trim())))?;
    Some((d.automation_id.clone(), d.action.clone(), to))
}

/// What `d` breaks of its action's contract: empty when the action has none,
/// is unknown, or the draft passes.
pub(crate) fn contract_violations(reg: &crate::engine::CurrentPolicy, d: &Draft) -> Vec<String> {
    let mut out = hidden_text(d);
    if d.page.is_none() && reg.action(&d.action).is_some_and(|a| a.page_provider().is_some()) {
        out.push("it names no page".into());
    }
    let Some(c) = reg.action(&d.action).and_then(|a| a.contract.as_ref()) else { return out };
    let named: Vec<String> = d.delivery.iter().flat_map(|x| x.to.iter().chain(&x.cc)).cloned().collect();
    out.extend(c.violations(&hangar_core::contract::DraftText {
        automation: &d.automation_id,
        target: d.target.as_deref(),
        subject: d.subject.as_deref(),
        body: &d.body,
        recipients: &named,
        page: d.page.as_ref().map(hangar_core::page::PageWrite::contract_ref),
    }));
    out
}

/// What a draft says that the owner cannot see: an invisible or reordering
/// character (zero-width, bidi, Unicode tags, controls but newline and tab,
/// line and paragraph separators) in its target, subject, body or
/// recipients. Such a draft is refused for any action, contract or not: the
/// Inbox would show one text and the action send another, and an address
/// split by one slips past a contract's `to` (#40 X2-F02).
pub(crate) fn hidden_text(d: &Draft) -> Vec<String> {
    let mut fields: Vec<(&str, &str)> = vec![("the body", d.body.as_str())];
    fields.extend(d.target.as_deref().map(|t| ("the target", t)));
    fields.extend(d.subject.as_deref().map(|t| ("the subject", t)));
    // The agent's "why" is shown beside the text in the Inbox and in a chat (#43).
    fields.extend(d.rationale.as_deref().map(|t| ("the reason", t)));
    if let Some(x) = &d.delivery {
        fields.extend(x.to.iter().chain(&x.cc).map(|a| ("a recipient", a.as_str())));
    }
    let mut out: Vec<String> = fields
        .into_iter()
        .filter_map(|(what, text)| {
            hangar_core::kindex::hidden_in(text)
                .or_else(|| text.chars().find(|c| matches!(c, '\u{0085}' | '\u{2028}' | '\u{2029}')))
                .map(|c| format!("{what} has a hidden or reordering character (U+{:04X})", c as u32))
        })
        .collect();
    // The body is read in a box that scrolls: blank lines or a long run of
    // spaces could push text or a link out of view, yet the whole body is sent
    // (#40 Y6-F06).
    if let Some(why) = blank_padding(&d.body) {
        out.push(format!("the body {why}"));
    }
    // The target and subject are shown on one line: what padding pushes out
    // of view would be approved unseen (#40 Y6-F01).
    for (what, text) in [("the target", d.target.as_deref()), ("the subject", d.subject.as_deref())] {
        if let Some(why) = text.and_then(padded) {
            out.push(format!("{what} {why}"));
        }
    }
    out
}

/// The most blank lines in a row a body may have, and the longest run of
/// spaces and line breaks together: past these, text could sit out of view.
pub(crate) const MAX_BLANK_LINES: usize = 3;
const MAX_WHITESPACE_RUN: usize = 100;

/// Why a body could hide text in blank space, if it could.
fn blank_padding(body: &str) -> Option<String> {
    let mut run = 0usize;
    let mut breaks = 0usize;
    for c in body.chars().chain(std::iter::once('x')) {
        if c.is_whitespace() {
            run += 1;
            breaks += usize::from(c == '\n');
        } else {
            if breaks > MAX_BLANK_LINES + 1 {
                return Some(format!(
                    "has more than {MAX_BLANK_LINES} blank lines in a row, so text after them would be out of view ({PADDED})"
                ));
            }
            if run > MAX_WHITESPACE_RUN {
                return Some(format!("has a run of {run} spaces or line breaks that could push text out of view ({PADDED})"));
            }
            (run, breaks) = (0, 0);
        }
    }
    None
}

/// The longest target or subject a draft may have: both are one line.
pub(crate) const MAX_LINE_FIELD: usize = 300;

/// Why a one-line field could hide part of itself, if it could: too long, a
/// line break or tab, a run of spaces, or a space that is not a plain one.
fn padded(text: &str) -> Option<String> {
    if text.chars().count() > MAX_LINE_FIELD {
        return Some(format!("is longer than {MAX_LINE_FIELD} characters, so part of it would not be seen ({PADDED})"));
    }
    if let Some(c) = text.chars().find(|c| c.is_whitespace() && *c != ' ') {
        return Some(format!("has a line break, tab or unusual space (U+{:04X}) ({PADDED})", c as u32));
    }
    text.contains("   ").then(|| format!("has a run of spaces that could push text out of view ({PADDED})"))
}

/// Marks a refusal of a padded one-line field as Hangar's own.
const PADDED: &str = "padded";

/// What to do about an outward action that failed.
const FAILED_HOW: &str = "Carry it out by hand (the approved text is in the detail), or fix the action and retry.";

/// The outcome recorded for a draft its contract refused.
pub(crate) fn contract_outcome(broken: &[String]) -> String {
    let by = if broken.iter().all(|b| b.contains("hidden or reordering character") || b.ends_with(&format!("({PADDED})"))) {
        "Hangar"
    } else {
        "the action's contract"
    };
    format!("Refused by {by}: {}. Nothing was sent.", broken.join("; "))
}

/// Whether an outcome is a refusal by Hangar (a contract, or where it goes):
/// the draft never waited for a decision. The UI shows it as "refused".
pub fn refused_by_hangar(outcome: Option<&str>) -> bool {
    outcome.is_some_and(|o| o.starts_with("Refused"))
}

impl<S: crate::Scope> Engine<S> {
    /// Mark older pending drafts of the same message as superseded by `newer`,
    /// so the inbox never holds two versions of one reply. Each is moved out of
    /// `pending` atomically: one being approved at this moment is left alone.
    pub(crate) async fn supersede_older(&self, newer: &Draft) -> usize {
        let Some(key) = same_message(newer) else { return 0 };
        let pending = self
            .inner
            .store
            .list_drafts(hangar_store::DraftFilter { statuses: vec![DraftStatus::Pending], uncapped: true, ..Default::default() })
            .await;
        let mut n = 0;
        for old in pending.unwrap_or_default() {
            // A run's own drafts are never versions of each other: they share
            // one timestamp, so each took the other for older and both were
            // lost (#40 OUT-F01).
            if old.id == newer.id
                || (!old.run_id.is_empty() && old.run_id == newer.run_id)
                || old.created_at >= newer.created_at
                || same_message(&old).as_ref() != Some(&key)
            {
                continue;
            }
            if !self.inner.store.transition_draft(&old.id, DraftStatus::Pending, DraftStatus::Superseded).await.unwrap_or(false) {
                continue;
            }
            let mut d = old.clone();
            d.status = DraftStatus::Superseded;
            d.decided_at = Some(self.now());
            d.outcome = Some(format!("Replaced by a newer draft ({}) from run {}.", newer.id, newer.run_id));
            let _ = self.inner.store.update_draft(d, DraftStatus::Superseded).await;
            self.audit("hangar", "draft.superseded", format!("draft:{}", old.id), json!({ "by": newer.id })).await;
            self.close_replaced(&old.id).await;
            self.inner.bus.publish("draft", Some(&old.id));
            n += 1;
        }
        n
    }

    /// Supersede duplicate pending drafts left from before this rule existed:
    /// per message, only the newest stays pending. Runs at startup.
    pub async fn tidy_pending_drafts(&self) -> usize {
        let mut pending = self
            .inner
            .store
            .list_drafts(hangar_store::DraftFilter { statuses: vec![DraftStatus::Pending], uncapped: true, ..Default::default() })
            .await
            .unwrap_or_default();
        pending.sort_by_key(|d| std::cmp::Reverse(d.created_at));
        let mut seen = std::collections::HashSet::new();
        let mut n = 0;
        for d in &pending {
            if let Some(k) = same_message(d) {
                if !seen.insert(k) {
                    continue;
                }
                n += self.supersede_older(d).await;
            }
        }
        n
    }

    /// Approve a pending draft (optionally edited) and carry out its action.
    pub async fn approve_draft(&self, id: &str, edit: DraftEdit) -> Result<Draft> {
        self.decide_draft(id, edit, Deliver::Send).await
    }

    /// Approve a pending draft (optionally edited): **Send** it, or for agent
    /// actions that can, **create a draft** in the outbox instead. An agent
    /// action's Send waits out its undo window first.
    pub async fn decide_draft(&self, id: &str, edit: DraftEdit, mode: Deliver) -> Result<Draft> {
        self.decide_draft_via(id, edit, mode, Origin::inbox()).await
    }

    /// [`Self::decide_draft`] for a decision made in `origin.via` (the Inbox, or
    /// a chat, #43). With `origin.expect` the draft must still be the text the
    /// owner was shown: the hash is compared before the draft is claimed and
    /// again once it is (a draft that changed in between is put back).
    ///
    /// The decision runs in a task of its own that the caller only waits for: a browser that goes away mid-decision
    /// cannot leave the draft claimed, or a delivery unrecorded.
    pub async fn decide_draft_via(&self, id: &str, edit: DraftEdit, mode: Deliver, origin: Origin) -> Result<Draft> {
        let id = id.to_string();
        self.detached(move |engine| async move { engine.decide_draft_in(&id, edit, mode, origin, None).await }).await
    }

    /// Run `work` on a task of the live engine and wait for its answer. Dropping the caller's future (a closed
    /// browser tab, a timed-out request) does not stop the work: what it began it ends, recorded.
    pub(crate) async fn detached<T, F, Fut>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Engine) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T>> + Send + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.scope.live_work(&self.inner).spawn(move |engine| async move {
            let _ = tx.send(work(engine).await);
        });
        rx.await.unwrap_or_else(|_| Err(EngineError::Io("the decision stopped before it finished".into())))
    }

    /// The one approve path: the Inbox, a chat and a batch (#45) all end here.
    /// `together`: this decision is one of a batch; the friction log marks it. Its undo
    /// window is its own, the action's whole length.
    pub(crate) async fn decide_draft_in(
        &self,
        id: &str,
        edit: DraftEdit,
        mode: Deliver,
        origin: Origin,
        together: Option<&Together>,
    ) -> Result<Draft> {
        if edit.body.as_deref().is_some_and(|b| b.trim().is_empty()) {
            return Err(EngineError::Invalid("the body cannot be empty".into()));
        }
        let reg = self.policy_now();
        let current = self.inner.store.get_draft(id).await?;
        if self.seen_differs(&origin, &current, DraftStatus::Pending).await {
            return Err(self.seen_refusal(id, "changed").await);
        }
        // The owner switched the action to never after this draft was proposed: no decision of any kind sends it (the
        // Inbox, a batch, a chat, a notification and the countdown all end here).
        if reg.policy_now_of(&current.automation_id, &current.action) == Some(hangar_core::enums::Policy::Never) {
            return Err(EngineError::Conflict(format!("{} is set to never now: reject this draft", current.action)));
        }
        // A countdown nobody stopped is Hangar's send, never the owner's decision (#75).
        let countdown = origin.via == hangar_core::remote::Via::Countdown;
        let by = if countdown { "hangar" } else { "me" };
        let kind = reg.action(&current.action).map(|a| a.kind.clone());
        let undo = match (&kind, mode) {
            (Some(ActionKind::Agent { send: None, .. }), Deliver::Send) => {
                return Err(EngineError::Invalid(format!("{} can only create drafts; use Create draft", current.action)));
            }
            (Some(ActionKind::Agent { undo_secs, .. } | ActionKind::Page { undo_secs, .. }), Deliver::Send) => *undo_secs,
            (Some(ActionKind::Agent { draft: Some(_), .. }), Deliver::Draft) => 0,
            (_, Deliver::Draft) => return Err(EngineError::Invalid(format!("{} cannot create drafts; Send it instead", current.action))),
            _ => 0,
        };
        // The text as it would go out (with the owner's edits) must pass the
        // action's contract, checked before the draft is claimed.
        let mut edit = edit;
        let mut edited = current.clone();
        if current.page.is_some() {
            // What is written is what the owner sees: their edit is rendered as the run's text was (#90).
            if let Some(b) = edit.body.as_mut() {
                *b = hangar_core::page::render(b).map_err(|e| EngineError::Invalid(format!("the page text cannot be written: {e}")))?;
            }
            if let Some(s) = edit.subject.as_mut() {
                *s = hangar_core::page::title(s);
            }
            if edit.target.as_ref().is_some_and(|t| Some(t) != current.target.as_ref()) {
                return Err(EngineError::Invalid(
                    "the target is fixed: it is the page Hangar read. Reject the draft to write elsewhere".into(),
                ));
            }
            self.refresh_own(&reg, &mut edited).await;
        }
        if let Some(b) = &edit.body {
            edited.body = b.clone();
        }
        if let Some(s) = &edit.subject {
            edited.subject = Some(s.clone()).filter(|s| !s.trim().is_empty());
        }
        if let Some(t) = &edit.target {
            edited.target = Some(t.clone()).filter(|t| !t.trim().is_empty());
        }
        if current.delivery.as_ref().is_some_and(hangar_core::model::DeliveryTarget::checking) {
            return Err(EngineError::Conflict("Hangar is still checking where this goes; try again in a moment".into()));
        }
        if let Some(w) = &current.page {
            if w.checking() {
                return Err(EngineError::Conflict("Hangar is still reading the page; try again in a moment".into()));
            }
            if !w.approvable() {
                return Err(EngineError::Conflict(
                    "Hangar could not read the page, so there is no diff to approve. Check it again, or reject the draft".into(),
                ));
            }
        }
        if let Some(m) = current.delivery.as_ref().filter(|x| x.pinned()).and_then(|x| x.message_id.as_deref())
            && edited.target != current.target
        {
            return Err(EngineError::Invalid(format!("the target is fixed: this draft replies to message {m}, which Hangar checked")));
        }
        // A new message to the people the run named goes to them, whatever the
        // target says: an edit there would be accepted and then ignored (#40 OUT-F08).
        if current.delivery.as_ref().is_some_and(|x| !x.pinned() && !x.to.is_empty()) && edited.target != current.target {
            return Err(EngineError::Invalid(
                "the target is fixed: the run named who this goes to, and Hangar sends it to them. Reject the draft to send it elsewhere"
                    .into(),
            ));
        }
        let broken = contract_violations(&reg, &edited);
        if !broken.is_empty() {
            self.friction(hangar_core::friction::Kind::ActionRefused, |e| e.element = hangar_core::friction::Tag::new("contract").ok());
            return Err(EngineError::Invalid(format!(
                "The action's contract refuses this: {}. Change the text, or the contract in actions.yaml.",
                broken.join("; ")
            )));
        }
        // Marked as being carried out by this process before it can be `approved`, until this call is over.
        let _delivering = crate::engine::Delivering::new(&self.inner, id);
        // Claim the decision first so a draft is never acted on twice.
        let next = if undo > 0 { DraftStatus::Sending } else { DraftStatus::Approved };
        if !self.inner.store.transition_draft(id, DraftStatus::Pending, next).await? {
            let d = self.inner.store.get_draft(id).await?;
            return Err(EngineError::Conflict(format!("the draft is already {}", d.status)));
        }
        // From a chat, the draft must still be the text that was shown, and
        // still allowed there: checked again now that it is claimed, where nothing
        // can change it any more. A hold or a flag that appeared since the press was
        // read is caught here. (In the Inbox the owner reads the page, with its
        // warning, and may approve a held draft on purpose: no such check.)
        let claimed = self.inner.store.get_draft(id).await?;
        let refusal = if self.seen_differs(&origin, &claimed, DraftStatus::Pending).await {
            Some(hangar_core::seen::CHANGED.to_string())
        } else if origin.via != hangar_core::remote::Via::Inbox {
            self.remote_refusal(&claimed).await.map(|why| format!("not decided here: {} Open it in Hangar", why.reason()))
        } else {
            None
        };
        if let Some(why) = refusal {
            // Put back as it was: pending, undecided.
            self.unclaim(claimed, next).await;
            return Err(EngineError::Conflict(why));
        }
        // The owner's own approval ends the draft's countdown; the countdown's own send is the one that took it (#75).
        if !countdown {
            self.countdown_by_owner(id, "approved", "you approved it").await;
        }
        // The owner's decision is evidence for what the automation should learn (#4). A countdown's send counts as an
        // unchanged approval toward earned autopilot (#75) and is not a decision the owner made, so it is not timed.
        self.record_decision(&current, Some(&edited), None).await;
        if !countdown {
            self.friction_decided(&current, &edited, origin.via, together.map(|t| t.size));
        }
        let mut d = self.inner.store.get_draft(id).await?;
        if let Some(b) = edit.body {
            d.body = b;
        }
        if let Some(s) = edit.subject {
            d.subject = Some(s).filter(|s| !s.trim().is_empty());
        }
        if let Some(t) = edit.target {
            d.target = Some(t).filter(|t| !t.trim().is_empty());
        }
        if undo > 0 {
            let at = self.now() + chrono::Duration::seconds(undo as i64);
            d.send_at = Some(at);
            d.status = next;
            if !self.inner.store.update_draft(d.clone(), next).await? {
                return Err(EngineError::Conflict("the draft changed while it was being approved; open it again".into()));
            }
            let recorded = self
                .audit_first(
                    by,
                    "draft.sending",
                    format!("draft:{id}"),
                    with_batch(
                        json!({ "action": d.action, "send_at": at, "target": d.target, "subject": d.subject, "body": d.body, "channel": origin.via }),
                        together,
                    ),
                )
                .await;
            if let Err(e) = recorded {
                self.unclaim(d, next).await;
                return Err(e);
            }
            self.owner_decided(&mut d, countdown).await;
            self.inner.bus.publish("draft", Some(id));
            self.close_remote(
                id,
                origin.via,
                crate::remote::decided_sentence(hangar_core::remote::Verb::Approve, origin.via, &d, self.now()),
            )
            .await;
            self.send_after_undo_window(id.to_string(), at, Duration::from_secs(undo), origin.via, None);
            // Your decision, as saved, is evidence about the contract too (#14 slice 10).
            if !countdown {
                let _ = self.suggest_contract(&d.action).await;
            }
            return Ok(d);
        }
        d.status = next;
        if !self.inner.store.update_draft(d.clone(), next).await? {
            return Err(EngineError::Conflict("the draft changed while it was being approved; open it again".into()));
        }
        let recorded = self
            .audit_first(
                by,
                "draft.approved",
                format!("draft:{id}"),
                with_batch(
                    json!({ "action": d.action, "mode": mode, "target": d.target, "subject": d.subject, "body": d.body, "channel": origin.via }),
                    together,
                ),
            )
            .await;
        if let Err(e) = recorded {
            self.unclaim(d, next).await;
            return Err(e);
        }
        self.owner_decided(&mut d, countdown).await;
        self.close_remote(id, origin.via, crate::remote::decided_sentence(hangar_core::remote::Verb::Approve, origin.via, &d, self.now()))
            .await;
        let done = self.carry_out(d, by, true, mode).await;
        // Your decision, as saved, is evidence about the contract too (#14 slice 10).
        if !countdown {
            let _ = self.suggest_contract(&done.action).await;
        }
        Ok(done)
    }

    /// The owner's own approval of a draft proposed as `auto` (held for them) is recorded as theirs, so the recap and
    /// Today never count it as sent on its own. A countdown's send is Hangar's, not the owner's (#75).
    async fn owner_decided(&self, d: &mut Draft, countdown: bool) {
        if !countdown && d.policy == hangar_core::enums::Policy::Auto && self.inner.store.decided_by_owner(&d.id).await.unwrap_or(false) {
            d.policy = hangar_core::enums::Policy::Approve;
        }
    }

    /// When the undo window ends, send, unless Undo put the draft back.
    /// `auto`: the automation whose autopilot sent it (#44): it goes as that
    /// automation's own send, never as the owner's, and not at all when the
    /// automation was held meanwhile.
    pub(crate) fn send_after_undo_window(
        &self,
        id: String,
        at: chrono::DateTime<Utc>,
        wait: Duration,
        via: hangar_core::remote::Via,
        auto: Option<String>,
    ) {
        self.scope.live_work(&self.inner).spawn(|engine| async move {
            engine.inner.clock.sleep(wait).await;
            let _delivering = crate::engine::Delivering::new(&engine.inner, &id);
            // Claimed atomically, and only for this window: an Undo that won
            // the race left it `pending`, and an Undo then a new approval
            // started another window this timer must not cut short.
            if !window_claimed(engine.inner.store.claim_send(&id, at).await, &id) {
                return;
            }
            // The page swaps the countdown for "Sending now" at once.
            engine.inner.bus.publish("draft", Some(&id));
            if let Ok(d) = engine.inner.store.get_draft(&id).await {
                let (actor, by_owner) = match &auto {
                    Some(a) => (a.as_str(), false),
                    // A countdown's send after its undo window is Hangar's, not the owner's (#75).
                    None if via == hangar_core::remote::Via::Countdown => ("hangar", true),
                    None => ("me", true),
                };
                // Held, stopped or narrowed while it waited: the owner decides (the draft goes back to pending).
                if auto.is_some()
                    && let Some(why) = engine.autopilot_recheck(&d).await {
                        engine.wait_for_owner(d, actor, why).await;
                        return;
                    }
                // A countdown's send is checked again as the countdown checks (#75): held, flagged, entry and policy.
                if via == hangar_core::remote::Via::Countdown
                    && let Some(why) = engine.countdown_recheck(&d).await {
                        engine.wait_for_owner(d, actor, why).await;
                        return;
                    }
                let recorded = engine
                    .audit_first(
                        actor,
                        "draft.approved",
                        format!("draft:{id}"),
                        json!({ "action": d.action, "mode": Deliver::Send, "body": d.body, "target": d.target, "subject": d.subject, "channel": via }),
                    )
                    .await;
                if recorded.is_err() {
                    engine.wait_for_owner(d, actor, UNAUDITED).await;
                    return;
                }
                engine.carry_out(d, actor, by_owner, Deliver::Send).await;
            }
        });
    }

    /// Skip the rest of the undo window and send now. Claimed atomically, so
    /// the window's own timer (or a second click) finds nothing to send.
    pub async fn send_now(&self, id: &str) -> Result<Draft> {
        let id = id.to_string();
        self.detached(move |engine| async move { engine.send_now_in(&id).await }).await
    }

    async fn send_now_in(&self, id: &str) -> Result<Draft> {
        let _delivering = crate::engine::Delivering::new(&self.inner, id);
        if !self.inner.store.transition_draft(id, DraftStatus::Sending, DraftStatus::Approved).await? {
            let d = self.inner.store.get_draft(id).await?;
            return Err(EngineError::Conflict(match d.status {
                DraftStatus::Approved => "the undo window is already over: it is being sent now".into(),
                s => format!("the draft is {s}, not waiting to send"),
            }));
        }
        let d = self.inner.store.get_draft(id).await?;
        self.inner.bus.publish("draft", Some(id));
        let recorded = self
            .audit_first(
                "me",
                "draft.approved",
                format!("draft:{id}"),
                json!({
                    "action": d.action, "mode": Deliver::Send, "now": true, "target": d.target, "subject": d.subject,
                    "body": d.body, "channel": hangar_core::remote::Via::Inbox
                }),
            )
            .await;
        if let Err(e) = recorded {
            self.unclaim(d, DraftStatus::Approved).await;
            return Err(e);
        }
        Ok(self.carry_out(d, "me", true, Deliver::Send).await)
    }

    /// Put a failed draft that certainly sent nothing back in the Inbox, and
    /// close the action item its failure opened.
    pub async fn reopen_draft(&self, id: &str) -> Result<Draft> {
        let d = self.inner.store.get_draft(id).await?;
        if d.status != DraftStatus::Failed || !d.nothing_sent {
            return Err(EngineError::Conflict(match d.status {
                DraftStatus::Failed => {
                    "this draft may have gone out (it was sent more than once or the result is unclear), so it cannot go back to the Inbox"
                        .into()
                }
                s => format!("only a failed draft can go back to the Inbox; this one is {s}"),
            }));
        }
        if !self.inner.store.transition_draft(id, DraftStatus::Failed, DraftStatus::Pending).await? {
            let d = self.inner.store.get_draft(id).await?;
            return Err(EngineError::Conflict(format!("the draft is already {}", d.status)));
        }
        let mut d = self.inner.store.get_draft(id).await?;
        let failure = d.outcome.take();
        d.decided_at = None;
        d.send_at = None;
        d.nothing_sent = false;
        self.inner.store.update_draft(d.clone(), DraftStatus::Pending).await?;
        // A change to a page whose kept text was dropped meanwhile has no diff to approve: it says so, and offers Check again.
        if let Some(mut w) = d.page.clone().filter(|w| w.mode.changes_existing() && !w.approvable() && w.unchecked.is_none()) {
            w.unchecked = Some("the page text kept for the diff was dropped after 7 days: read the page again".into());
            let _ = self.inner.store.set_page_while(id, &w, DraftStatus::Pending).await;
            d.page = Some(w);
        }
        self.close_failure_items(&d, ItemStatus::Dropped, "The draft went back to the Inbox; nothing was sent.").await;
        self.audit("me", "draft.reopened", format!("draft:{id}"), json!({ "failure": failure })).await;
        // A chat approval that then failed: its message is stale, and it is decided nowhere now.
        self.undone_remote(id).await;
        self.inner.bus.publish("draft", Some(id));
        Ok(d)
    }

    /// I sent it myself: a failed delivery that sent nothing was carried out
    /// by hand. Recorded as sent, and its action item is done.
    pub async fn sent_by_hand(&self, id: &str) -> Result<Draft> {
        let d = self.inner.store.get_draft(id).await?;
        if d.status != DraftStatus::Failed || !d.nothing_sent {
            return Err(EngineError::Conflict(format!(
                "only a failed send that sent nothing can be marked as sent by hand; this one is {}",
                d.status
            )));
        }
        if !self.inner.store.transition_draft(id, DraftStatus::Failed, DraftStatus::Sent).await? {
            let d = self.inner.store.get_draft(id).await?;
            return Err(EngineError::Conflict(format!("the draft is already {}", d.status)));
        }
        let mut d = self.inner.store.get_draft(id).await?;
        let failure = d.outcome.replace("Sent by hand.".into());
        d.nothing_sent = false;
        d.decided_at = Some(self.now());
        self.inner.store.update_draft(d.clone(), DraftStatus::Sent).await?;
        self.close_failure_items(&d, ItemStatus::Done, "Sent by hand.").await;
        self.audit("me", "draft.sent", format!("draft:{id}"), json!({ "by_hand": true, "failure": failure, "body": d.body })).await;
        self.inner.bus.publish("draft", Some(id));
        Ok(d)
    }

    /// Resolve the action item a failed delivery opened.
    async fn close_failure_items(&self, d: &Draft, status: ItemStatus, why: &str) {
        let items = self
            .inner
            .store
            .list_items(hangar_store::ItemFilter {
                run_id: Some(d.run_id.clone()),
                statuses: vec![ItemStatus::Open],
                text: Some(format!("Outward action {} failed", d.action)),
                ..Default::default()
            })
            .await
            .unwrap_or_default();
        for item in items {
            let reason = (status == ItemStatus::Dropped).then(|| why.to_string());
            self.close_item_if_open(&item.id, status, reason).await;
        }
        self.refresh_closure(&d.run_id).await;
        self.inner.bus.publish("item", None);
    }
}

impl Engine {
    /// Undo a Send during its undo window: the draft is pending again, unchanged.
    pub async fn undo_send(&self, id: &str) -> Result<Draft> {
        // An automatic send's undo stops its autopilot first, durably: if that
        // cannot be recorded the undo does not go on.
        let current = self.inner.store.get_draft(id).await?;
        if current.status == DraftStatus::Sending {
            self.autopilot_stop(&current, "undone").await?;
        }
        if !self.inner.store.transition_draft(id, DraftStatus::Sending, DraftStatus::Pending).await? {
            let d = self.inner.store.get_draft(id).await?;
            return Err(EngineError::Conflict(format!("too late to undo: the draft is {}", d.status)));
        }
        let mut d = self.inner.store.get_draft(id).await?;
        d.send_at = None;
        d.decided_at = None;
        // It is the owner's to decide now, not an automatic send any more.
        if d.outcome.as_deref() == Some(crate::autopilot::AUTO_NOTE) {
            d.outcome = None;
        }
        self.inner.store.update_draft(d.clone(), DraftStatus::Pending).await?;
        self.audit("me", "draft.undone", format!("draft:{id}"), json!({})).await;
        // The chat message that said it was decided says it was undone; it is "decided" nowhere now.
        self.undone_remote(id).await;
        self.friction_step(hangar_core::friction::Kind::DraftUndone, Some(id));
        self.inner.bus.publish("draft", Some(id));
        // The first undo of an autopilot's send switches it back (#44), and so does the first undo of a countdown's (#75).
        self.autopilot_doubt(&d, "undone").await;
        self.send_after_doubt(&d).await;
        Ok(d)
    }
}

impl<S: crate::Scope> Engine<S> {
    /// At startup: a draft left in its undo window by a stop was not sent; put
    /// it back in the Inbox rather than send it unattended.
    pub async fn restore_sending_drafts(&self) -> usize {
        let sending = self
            .inner
            .store
            .list_drafts(hangar_store::DraftFilter { statuses: vec![DraftStatus::Sending], uncapped: true, ..Default::default() })
            .await
            .unwrap_or_default();
        let mut n = 0;
        for d in sending {
            n += usize::from(
                self.restore_window(d, "Hangar stopped during the undo window; nothing was sent. Send it again when ready.").await,
            );
        }
        n
    }

    /// A draft in an undo window goes back to the Inbox, unsent, with `why`. False when it was no longer in a window.
    async fn restore_window(&self, d: Draft, why: &str) -> bool {
        if !self.inner.store.transition_draft(&d.id, DraftStatus::Sending, DraftStatus::Pending).await.unwrap_or(false) {
            return false;
        }
        let mut d = d;
        d.status = DraftStatus::Pending;
        d.send_at = None;
        d.decided_at = None;
        d.outcome = Some(why.into());
        let id = d.id.clone();
        let _ = self.inner.store.update_draft(d, DraftStatus::Pending).await;
        self.countdown_returned(&id, why).await;
        self.undone_remote(&id).await;
        self.inner.bus.publish("draft", Some(&id));
        true
    }

    /// From every serving process's tick: a draft whose undo window ended with no timer left to end it. The timer is a
    /// task of the process that started the window, and a foreground `hangar run` leaves as soon as its run does, so
    /// the window of an autopilot's send is also ended here. An automatic send goes as the automation's own (the same
    /// claim and checks as its timer, so a timer that is alive and this sweep never both send it); a send the owner
    /// approved, whose timer is lost, goes back to the Inbox unsent once it is clearly late. Returns how many it saw.
    pub(crate) async fn sweep_lapsed_windows(&self) -> usize {
        let now = self.now();
        let sending = self
            .inner
            .store
            .list_drafts(hangar_store::DraftFilter { statuses: vec![DraftStatus::Sending], uncapped: true, ..Default::default() })
            .await
            .unwrap_or_default();
        let mut n = 0;
        for d in sending {
            let Some(at) = d.send_at.filter(|at| *at <= now) else { continue };
            if d.outcome.as_deref() == Some(crate::autopilot::AUTO_NOTE) {
                let automation = d.automation_id.clone();
                self.send_after_undo_window(d.id, at, Duration::ZERO, hangar_core::remote::Via::Inbox, Some(automation));
                n += 1;
            } else if now - at > chrono::Duration::seconds(LAPSED_GRACE_SECS) {
                n += usize::from(
                    self.restore_window(
                        d,
                        "Its undo window ended while no Hangar was running it; nothing was sent. Send it again when ready.",
                    )
                    .await,
                );
            }
        }
        n
    }

    /// At startup: a draft still `approved` was being carried out when Hangar
    /// stopped. Whether it went out is unknown, so it is never sent again on
    /// its own: it fails, loudly, telling the owner to check the outbox
    /// (#40 OUT-F02). Compare-and-set, so only one recovery claims it.
    pub async fn fail_interrupted_deliveries(&self) -> usize {
        self.fail_deliveries_in(None).await
    }

    /// [`Self::fail_interrupted_deliveries`] for the drafts of one run whose process is gone, found while Hangar runs
    /// (a draft this process is carrying out is left alone: its delivery settles it).
    pub(crate) async fn fail_interrupted_deliveries_of(&self, run_id: &str) -> usize {
        self.fail_deliveries_in(Some(run_id.to_string())).await
    }

    async fn fail_deliveries_in(&self, run_id: Option<String>) -> usize {
        let approved = self
            .inner
            .store
            .list_drafts(hangar_store::DraftFilter { statuses: vec![DraftStatus::Approved], uncapped: true, run_id, ..Default::default() })
            .await
            .unwrap_or_default();
        let msg = "Hangar stopped while carrying this out, so it may or may not have gone out. Check the outbox before doing it again.";
        let mut n = 0;
        // Looked at after the list: a draft is marked before it is approved, so one listed here as approved is in it.
        let ours = self.inner.delivering.lock().map(|m| m.keys().cloned().collect::<std::collections::HashSet<_>>()).unwrap_or_default();
        for mut d in approved {
            if ours.contains(&d.id) {
                continue;
            }
            if self.inner.store.transition_draft(&d.id, DraftStatus::Approved, DraftStatus::Failed).await.unwrap_or(false) {
                d.status = DraftStatus::Failed;
                d.outcome = Some(msg.into());
                d.nothing_sent = false;
                d.send_at = None;
                let _ = self.inner.store.update_draft(d.clone(), DraftStatus::Failed).await;
                self.audit("hangar", "draft.failed", format!("draft:{}", d.id), json!({ "action": d.action, "error": msg })).await;
                self.follow_up_failed_action(
                    &d,
                    msg,
                    "Check the outbox first: it may have gone out. Only if it did not, carry it out by hand (the approved text is in the detail).",
                )
                .await;
                self.alert(
                    Alert::new(AlertKind::Delivery, Rules::normal()).of(&d.automation_id).at(format!("inbox/{}", d.id)),
                    "An approved action may not have gone out",
                    msg,
                );
                self.inner.bus.publish("draft", Some(&d.id));
                n += 1;
            }
        }
        if n > 0 {
            tracing::warn!("{n} approved action(s) were being carried out when Hangar stopped; each is marked failed, check its outbox");
        }
        n
    }
}

impl Engine {
    pub async fn reject_draft(&self, id: &str, reason: Option<String>) -> Result<Draft> {
        self.reject_draft_via(id, reason, Origin::inbox()).await
    }

    /// [`Self::reject_draft`] for a decision made in `origin.via` (#43); with
    /// `origin.expect` the draft must still be the text that was shown.
    pub async fn reject_draft_via(&self, id: &str, reason: Option<String>, origin: Origin) -> Result<Draft> {
        let id = id.to_string();
        self.detached(move |engine| async move { engine.reject_draft_in(&id, reason, origin, None, None).await }).await
    }

    /// [`Self::reject_draft_via`] for a short reply in a chat (#80): the audit row says it was by reply.
    pub(crate) async fn reject_draft_by_reply(&self, id: &str, reason: Option<String>, origin: Origin) -> Result<Draft> {
        self.reject_draft_in(id, reason, origin, None, Some("reply")).await
    }

    /// The one reject path, shared with a batch (#45).
    pub(crate) async fn reject_draft_in(
        &self,
        id: &str,
        reason: Option<String>,
        origin: Origin,
        together: Option<&Together>,
        by: Option<&'static str>,
    ) -> Result<Draft> {
        if self.seen_differs(&origin, &self.inner.store.get_draft(id).await?, DraftStatus::Pending).await {
            return Err(self.seen_refusal(id, "changed").await);
        }
        let before = self.inner.store.get_draft(id).await?;
        if !self.inner.store.transition_draft(id, DraftStatus::Pending, DraftStatus::Rejected).await? {
            let d = self.inner.store.get_draft(id).await?;
            return Err(EngineError::Conflict(format!("the draft is already {}", d.status)));
        }
        // Compared again now that it is claimed, where nothing can change it: a draft that changed between the
        // first look and the claim is put back, before anything the rejection does takes effect (#62).
        let claimed = self.inner.store.get_draft(id).await?;
        if self.seen_differs(&origin, &claimed, DraftStatus::Pending).await {
            self.unclaim(claimed, DraftStatus::Rejected).await;
            return Err(self.seen_refusal(id, "changed").await);
        }
        if before.status == DraftStatus::Pending
            && let Err(e) = self.autopilot_stop(&before, "rejected").await
        {
            self.unclaim(claimed, DraftStatus::Rejected).await;
            return Err(e);
        }
        self.countdown_by_owner(id, "ended", "you rejected it").await;
        let mut d = self.inner.store.get_draft(id).await?;
        d.outcome = reason.filter(|r| !r.trim().is_empty()).map(|r| format!("Rejected: {r}"));
        self.inner.store.update_draft(d.clone(), DraftStatus::Rejected).await?;
        self.record_decision(&d, None, d.outcome.as_deref()).await;
        self.friction_rejected(&d, origin.via, together.map(|t| t.size));
        let _ = self.suggest_contract(&d.action).await;
        self.audit("me", "draft.rejected", format!("draft:{id}"), json!({ "reason": d.outcome, "channel": origin.via, "by": by })).await;
        // The first rejection of an autopilot's draft switches it back (#44).
        self.autopilot_doubt(&d, "rejected").await;
        self.inner.bus.publish("draft", Some(id));
        self.close_remote_by(
            id,
            origin.via,
            by,
            crate::remote::decided_sentence(hangar_core::remote::Verb::Reject, origin.via, &d, self.now()),
        )
        .await;
        Ok(d)
    }
}

impl<S: crate::Scope> Engine<S> {
    /// A draft claimed from pending (now in `from`) goes back: pending and undecided.
    async fn unclaim(&self, claimed: Draft, from: DraftStatus) {
        if self.inner.store.transition_draft(&claimed.id, from, DraftStatus::Pending).await.unwrap_or(false) {
            let mut back = claimed;
            back.status = DraftStatus::Pending;
            back.decided_at = None;
            back.send_at = None;
            // Back in the Inbox it is the owner's to decide, not an automatic send (as `undo_send` leaves it).
            if back.outcome.as_deref() == Some(crate::autopilot::AUTO_NOTE) {
                back.outcome = None;
            }
            let _ = self.inner.store.update_draft(back, DraftStatus::Pending).await;
        }
    }

    /// Carry out an approved draft's action and record what happened.
    /// An automatic send whose message Hangar could not check goes back to
    /// the Inbox, where "not checked" is shown, with an approval alert.
    pub(crate) async fn wait_for_owner(&self, d: Draft, actor: &str, why: impl Into<String>) -> Draft {
        self.wait_for_owner_from(d, DraftStatus::Approved, actor, why).await
    }

    /// [`Self::wait_for_owner`] for a draft claimed into `from` (`approved`, or `sending` in an undo window).
    pub(crate) async fn wait_for_owner_from(&self, mut d: Draft, from: DraftStatus, actor: &str, why: impl Into<String>) -> Draft {
        let why: String = why.into();
        if !self.inner.store.transition_draft(&d.id, from, DraftStatus::Pending).await.unwrap_or(false) {
            return d;
        }
        d.status = DraftStatus::Pending;
        d.decided_at = None;
        d.send_at = None;
        d.outcome = Some(why.clone());
        let _ = self.inner.store.update_draft(d.clone(), DraftStatus::Pending).await;
        self.countdown_returned(&d.id, &why).await;
        self.audit(actor, "draft.waiting", format!("draft:{}", d.id), json!({ "why": why })).await;
        self.undone_remote(&d.id).await;
        self.inner.bus.publish("draft", Some(&d.id));
        self.alert(
            Alert::new(AlertKind::Approval, Rules::approval(&d.id)).of(actor).at(format!("inbox/{}", d.id)),
            "Approval needed: an automatic send is waiting for you",
            &format!("{} draft for `{}`: {}", d.subject.as_deref().unwrap_or("A"), d.action, why),
        );
        d
    }

    /// An automatic send the owner's current definitions no longer allow at all (its action is now `never`):
    /// closed as refused, with the reason, instead of carried out (#64).
    async fn refuse_auto(&self, mut d: Draft, actor: &str, why: &str) -> Draft {
        if !self.inner.store.transition_draft(&d.id, DraftStatus::Approved, DraftStatus::Rejected).await.unwrap_or(false) {
            return d;
        }
        d.status = DraftStatus::Rejected;
        d.decided_at = Some(self.now());
        d.outcome = Some(why.to_string());
        let _ = self.inner.store.update_draft(d.clone(), DraftStatus::Rejected).await;
        self.audit(actor, "draft.refused", format!("draft:{}", d.id), json!({ "why": why })).await;
        self.undone_remote(&d.id).await;
        self.inner.bus.publish("draft", Some(&d.id));
        d
    }

    /// `by_owner`: the owner approved it (an automation's id is never taken
    /// for the owner).
    pub(crate) async fn carry_out(&self, mut d: Draft, actor: &str, by_owner: bool, mode: Deliver) -> Draft {
        // An `auto` draft goes out without anyone looking: where it goes is
        // checked here first, as the Inbox would have. (This can take minutes, so the decision below
        // reads the owner's definitions only after it: one decision, one read.)
        let mut misdirected = None;
        if d.delivery.as_ref().is_some_and(hangar_core::model::DeliveryTarget::checking) {
            match self.check_delivery(&d).await {
                crate::resolve::Checked::Fine(t) | crate::resolve::Checked::Unchecked(t) => d.delivery = Some(t),
                crate::resolve::Checked::Refused(t, why) => {
                    d.delivery = Some(t);
                    misdirected = Some(why);
                }
            }
            if let Some(t) = &d.delivery {
                let _ = self.inner.store.set_delivery(&d.id, t).await;
            }
        }
        // The owner's definitions as they are now, read once for this decision and never the run's snapshot
        // (#64): the contract may have been tightened, the action or its connector changed or removed, or the
        // action's policy switched since the draft was proposed or approved.
        let mut reg = self.policy_now();
        self.refresh_own(&reg, &mut d).await;
        let mut broken = contract_violations(&reg, &d);
        // A page draft that is still being checked is checked now, as a delivery is: nothing is written to a page
        // nobody has read. The contract is judged first: a page the contract does not allow is never read. (The read can
        // take minutes, so the definitions are read again after it.)
        let checks_page = broken.is_empty() && d.page.as_ref().is_some_and(hangar_core::page::PageWrite::checking);
        if checks_page && let Some(page) = d.page.clone() {
            match self.check_page(&d, page).await {
                crate::pages::PageChecked::Fine(w) | crate::pages::PageChecked::Unchecked(w) => d.page = Some(*w),
                crate::pages::PageChecked::Refused(w, why) => {
                    d.page = Some(*w);
                    misdirected = Some(why);
                }
            }
            if let Some(w) = &d.page {
                let _ = self.inner.store.set_page_while(&d.id, w, DraftStatus::Approved).await;
            }
            reg = self.policy_now();
            self.refresh_own(&reg, &mut d).await;
            broken = contract_violations(&reg, &d);
        }
        // An automatic send is only ever carried out while the action is still `auto` (#64): switched to
        // approve, it waits for the owner; switched to never, it is refused. The owner's own approval stands.
        if !by_owner && mode == Deliver::Send {
            match reg.permissions_of(&d.automation_id).policy_for(&d.action) {
                hangar_core::enums::Policy::Auto => {}
                hangar_core::enums::Policy::Approve => return self.wait_for_owner(d, actor, POLICY_CHANGED_APPROVE).await,
                hangar_core::enums::Policy::Never => return self.refuse_auto(d, actor, POLICY_CHANGED_NEVER).await,
            }
        }
        // The Inbox shows "not checked" to the owner; an automatic send has
        // nobody to see it, so it waits for the owner as if its policy were
        // approve. A draft-only outbox sends nothing, so it goes on.
        if !by_owner && mode == Deliver::Send && misdirected.is_none() && broken.is_empty() {
            if d.delivery.as_ref().is_some_and(|t| t.unchecked.is_some()) {
                return self.wait_for_owner(d, actor, UNCHECKED_AUTO).await;
            }
            // A change to a page that exists is only ever decided by the owner, on its diff, whatever the policy says.
            if let Some(why) = crate::pages::owner_only(&reg, &d) {
                return self.wait_for_owner(d, actor, why).await;
            }
            if d.page.as_ref().is_some_and(|w| w.unchecked.is_some() || !w.approvable()) {
                return self.wait_for_owner(d, actor, crate::pages::UNCHECKED_PAGE_AUTO).await;
            }
            // The delivering run would search the mailbox for the message
            // itself: nobody has seen which one (#40 Y6-F04).
            if searches_for_message(&reg, &d) {
                return self.wait_for_owner(d, actor, SEARCHED_AUTO).await;
            }
        }
        let mut back: Option<String> = None;
        let outcome: std::result::Result<Delivered, Failure> = match reg.action(&d.action).map(|a| (a.name.as_str(), &a.kind)) {
            _ if !broken.is_empty() => Err(Failure { message: contract_outcome(&broken), nothing_sent: true }),
            _ if misdirected.is_some() => {
                Err(Failure { message: format!("Refused: {}. Nothing was sent.", misdirected.unwrap_or_default()), nothing_sent: true })
            }
            None => Err(Failure { message: format!("`{}` is no longer an action in actions.yaml", d.action), nothing_sent: true }),
            Some((_, ActionKind::Manual)) => Ok(String::from("Marked as carried out by hand.").into()),
            Some((_, ActionKind::Page { .. })) => match self.write_page(&d, &reg, by_owner).await {
                crate::pages::PageStep::Done(done) => Ok(done),
                crate::pages::PageStep::Failed(f) => Err(f),
                crate::pages::PageStep::Back(why) => {
                    back = Some(why.clone());
                    Err(Failure { message: why, nothing_sent: true })
                }
            },
            // An outbox whose connector is gone sends nothing: the send is never run under a connector the owner removed.
            Some((_, ActionKind::Agent { connector, .. })) if reg.connector(connector).is_none() => Err(Failure {
                message: format!("Refused: connector `{connector}` is no longer defined. Nothing was sent."),
                nothing_sent: true,
            }),
            Some((name, ActionKind::Agent { connector, send, draft, find, verify, html, instructions, destination, .. })) => {
                let a = AgentAction {
                    name,
                    connector,
                    send: send.as_deref(),
                    draft: draft.as_deref(),
                    find,
                    verify: verify.as_deref(),
                    html: html.as_deref(),
                    instructions,
                    destination,
                };
                self.deliver(&d, &a, mode, &reg).await
            }
            Some((_, ActionKind::Command { command, stdin, timeout_secs })) => {
                let values: BTreeMap<&str, String> = [
                    ("target", d.target.clone().unwrap_or_default()),
                    ("subject", d.subject.clone().unwrap_or_default()),
                    ("body", d.body.clone()),
                    ("run_id", d.run_id.clone()),
                    ("draft_id", d.id.clone()),
                ]
                .into();
                let failed = |message: String| Failure { message, nothing_sent: false };
                let argv: std::result::Result<Vec<String>, String> = command.iter().map(|a| render_arg(a, &values)).collect();
                match argv.and_then(|argv| {
                    process::Spec::from_argv(&argv, self.layout().root(), Duration::from_secs(timeout_secs.unwrap_or(ACTION_TIMEOUT_SECS)))
                }) {
                    Err(e) => Err(Failure { message: format!("{e}. Nothing was run."), nothing_sent: true }),
                    Ok(mut spec) => {
                        spec.stdin = stdin.map(|f| match f {
                            DraftField::Body => d.body.clone(),
                            DraftField::Subject => d.subject.clone().unwrap_or_default(),
                            DraftField::Target => d.target.clone().unwrap_or_default(),
                        });
                        match process::run(spec, None).await {
                            Ok(out) if out.success() => Ok(out.stdout.trim().lines().last().unwrap_or("done").to_string().into()),
                            Ok(out) => Err(failed(out.summary())),
                            Err(e) => Err(failed(format!("could not run the action: {e}"))),
                        }
                    }
                }
            }
        };
        // The page changed since the owner approved a change to it (or could not be read for an automatic send): the
        // draft is theirs to decide again, on the new diff.
        if let Some(why) = back {
            return self.wait_for_owner(d, actor, why).await;
        }
        if d.page.is_some()
            && let Ok(stored) = self.inner.store.get_draft(&d.id).await
        {
            d.page = stored.page;
        }
        match outcome {
            Ok(Delivered { outcome: msg, changed }) => {
                d.status = if mode == Deliver::Draft { DraftStatus::Drafted } else { DraftStatus::Sent };
                d.outcome = Some(msg);
                d.send_at = None;
                d.changed = changed;
                self.audit(
                    actor,
                    if mode == Deliver::Draft { "draft.drafted" } else { "draft.sent" },
                    format!("draft:{}", d.id),
                    json!({ "action": d.action, "outcome": d.outcome, "changed": if d.page.is_some() { json!(d.changed.len()) } else { json!(d.changed) }, "page": d.page.as_ref().map(|w| json!({ "mode": w.mode, "page": w.page, "written": w.written })) }),
                )
                .await;
                if !by_owner && mode == Deliver::Send {
                    self.friction_auto_sent(&d);
                }
                if !d.changed.is_empty() {
                    self.follow_up_changed_text(&d).await;
                }
            }
            Err(Failure { message: msg, nothing_sent }) => {
                d.status = DraftStatus::Failed;
                d.outcome = Some(msg.clone());
                d.nothing_sent = nothing_sent;
                self.audit(actor, "draft.failed", format!("draft:{}", d.id), json!({ "action": d.action, "error": msg })).await;
                self.follow_up_failed_action(&d, &msg, FAILED_HOW).await;
                self.alert(
                    Alert::new(AlertKind::Delivery, Rules::normal()).of(&d.automation_id).at(format!("inbox/{}", d.id)),
                    "An approved action failed",
                    &msg,
                );
            }
        }
        // Only an approved draft is carried out; nothing else may have moved it.
        if let Err(e) = self.inner.store.update_draft(d.clone(), DraftStatus::Approved).await {
            // Left `approved`: the next start fails it loudly (#40 OUT-F02).
            tracing::warn!("could not save a draft: {e}");
        }
        self.inner.bus.publish("draft", Some(&d.id));
        // Another approval unchanged may complete a record (#44).
        if by_owner && d.status == DraftStatus::Sent {
            let _ = self.suggest_autopilot(&d.automation_id, &d.action).await;
        }
        d
    }

    /// Sent, but not exactly as approved: say so loudly, with what changed.
    async fn follow_up_changed_text(&self, d: &Draft) {
        let now = self.now();
        let case_id = self.inner.store.get_run(&d.run_id).await.ok().and_then(|r| r.case_id);
        let what = d.subject.clone().unwrap_or_else(|| d.action.clone());
        // A page's text is the owner's document: an action item is kept for good, so it says how many parts differ and
        // where to see them (the draft, until its text is dropped), never the text itself (#90).
        let page = d.page.is_some();
        let changes = if page {
            let n = d.changed.len();
            format!(
                "{n} part{} of the page read back differently. Open the draft in the Inbox to see {}.",
                if n == 1 { "" } else { "s" },
                if n == 1 { "it" } else { "them" }
            )
        } else {
            d.changed.iter().map(|c| format!("- {}\n+ {}", c.approved, c.sent)).collect::<Vec<_>>().join("\n")
        };
        let item = ActionItem {
            id: new_id(),
            run_id: Some(d.run_id.clone()),
            case_id,
            automation_id: Some(d.automation_id.clone()),
            title: if page {
                format!("The page written for {what} reads differently from what you approved")
            } else {
                format!("The outbox changed the sent text of {what}")
            },
            detail: if page {
                format!("Hangar read the page back after writing it. {changes}")
            } else {
                format!("Hangar read the sent message back; it differs from what you approved:\n{changes}")
            },
            priority: Priority::Recommended,
            owner: Owner::Me,
            status: ItemStatus::Open,
            tags: vec![crate::runner::ENGINE_TAG.into()],
            due: None,
            source_url: None,
            how: Some("Check the sent message; send a short correction if the change matters.".into()),
            prompt: None,
            blocked_on: None,
            drop_reason: None,
            triage: Triage::default(),
            created_at: now,
            updated_at: now,
            resolved_at: None,
        };
        if self.inner.store.save_item(item).await.is_ok() {
            self.refresh_closure(&d.run_id).await;
        }
        self.alert(
            Alert::new(AlertKind::Delivery, Rules::normal()).of(&d.automation_id).at(format!("inbox/{}", d.id)),
            if page { "Written, but the page reads differently" } else { "Sent, but the outbox changed the text" },
            &what,
        );
    }

    async fn follow_up_failed_action(&self, d: &Draft, msg: &str, how: &str) {
        let now = self.now();
        let case_id = self.inner.store.get_run(&d.run_id).await.ok().and_then(|r| r.case_id);
        let item = ActionItem {
            id: new_id(),
            run_id: Some(d.run_id.clone()),
            case_id,
            automation_id: Some(d.automation_id.clone()),
            title: format!("Outward action {} failed: {msg}", d.action),
            detail: d.body.clone(),
            priority: Priority::Required,
            owner: Owner::Me,
            status: ItemStatus::Open,
            tags: vec![crate::runner::ENGINE_TAG.into()],
            due: None,
            source_url: None,
            how: Some(how.into()),
            prompt: None,
            blocked_on: None,
            drop_reason: None,
            triage: Triage::default(),
            created_at: now,
            updated_at: now,
            resolved_at: None,
        };
        if self.inner.store.save_item(item).await.is_ok() {
            self.refresh_closure(&d.run_id).await;
        }
    }
}

/// Why an automatic reply waits for the owner (#40 OUT-F11).
pub const UNCHECKED_AUTO: &str =
    "Waiting for you: its policy is auto, but Hangar could not check the message it replies to, and nobody would see that.";

/// Why an automatic send waits when its action was switched to approve after the draft was proposed (#64).
pub const POLICY_CHANGED_APPROVE: &str = "Waiting for you: its action is set to approve now, so it is no longer sent on its own.";

/// Why an automatic send is refused when its action was switched to never after the draft was proposed (#64).
pub const POLICY_CHANGED_NEVER: &str = "Refused: its action is set to never now. Nothing was sent.";

/// Why an automatic reply that would search for its message waits for the owner (#40 Y6-F04).
pub const SEARCHED_AUTO: &str = "Waiting for you: its policy is auto, but it names no message and no people, so the delivering run would search your mail for the message to reply to, and nobody would see which.";

/// Whether delivering `d` would give the run the action's `find` tools to
/// pick the message itself: an agent action with such tools, and a draft
/// that names neither a message or thread nor the people it goes to.
pub(crate) fn searches_for_message(reg: &crate::engine::CurrentPolicy, d: &Draft) -> bool {
    let names = d.delivery.as_ref().is_some_and(|x| x.pinned() || !x.to.is_empty());
    !names && matches!(reg.action(&d.action).map(|a| &a.kind), Some(ActionKind::Agent { find, .. }) if !find.is_empty())
}

/// Whether an undo window's timer claimed its draft. A store error is logged
/// and leaves the draft in `sending`: the next start puts it back in the Inbox.
fn window_claimed(r: hangar_store::Result<bool>, id: &str) -> bool {
    r.unwrap_or_else(|e| {
        tracing::error!(draft = %id, error = %e, "could not end the undo window");
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t05_joiner_payload_passes_no_draft_field() {
        let mut d = Draft {
            id: "d".into(),
            run_id: "r".into(),
            automation_id: "a".into(),
            action: "reply".into(),
            target: None,
            subject: None,
            body: String::new(),
            rationale: None,
            policy: hangar_core::enums::Policy::Approve,
            status: hangar_core::enums::DraftStatus::Pending,
            outcome: None,
            created_at: chrono::Utc::now(),
            decided_at: None,
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: None,
            shadow: false,
            page: None,
        };
        let payload: String = "Looks good to me, thanks".chars().flat_map(|c| [c, '\u{200c}', '\u{200d}']).collect();
        d.body = payload.clone();
        assert!(hidden_text(&d).iter().any(|r| r.contains("U+200C")));
        d.body = "fine".into();
        d.subject = Some(payload.clone());
        assert!(!hidden_text(&d).is_empty());
        d.subject = None;
        d.rationale = Some(payload);
        assert!(!hidden_text(&d).is_empty());
        d.rationale = None;
        d.body = "\u{1f469}\u{200d}\u{1f4bb} reviewed".into();
        assert!(hidden_text(&d).is_empty());
    }

    /// #40 Y6-F08: a draft body carrying selector-encoded bytes is flagged; an emoji is not.
    #[test]
    fn hidden_text_flags_variation_selector_payloads_and_blank_glyphs() {
        let mut d = Draft {
            id: "d".into(),
            run_id: "r".into(),
            automation_id: "a".into(),
            action: "reply".into(),
            target: None,
            subject: None,
            body: String::new(),
            rationale: None,
            policy: hangar_core::enums::Policy::Approve,
            status: hangar_core::enums::DraftStatus::Pending,
            outcome: None,
            created_at: chrono::Utc::now(),
            decided_at: None,
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: None,
            shadow: false,
            page: None,
        };
        d.body = "see you soon \u{2764}\u{fe0f}".into();
        assert!(hidden_text(&d).is_empty());
        for c in ['\u{fe01}', '\u{e0100}', '\u{061c}', '\u{034f}', '\u{115f}', '\u{1160}', '\u{3164}', '\u{ffa0}', '\u{2800}'] {
            d.body = format!("hello{c}");
            assert!(hidden_text(&d).iter().any(|r| r.contains(&format!("U+{:04X}", c as u32))), "U+{:04X}", c as u32);
        }
        d.body = "hello \u{fe0f}\u{fe0f}".into();
        assert!(!hidden_text(&d).is_empty());
        // The agent's "why" is shown beside the text, so a hidden character there refuses the draft too (#43).
        d.body = "fine".into();
        d.rationale = Some("because\u{200b}this".into());
        assert!(hidden_text(&d).iter().any(|r| r.contains("the reason") && r.contains("U+200B")));
    }

    /// #40 OUT-F03: a timer that cannot claim its window sends nothing.
    #[test]
    fn a_window_the_store_cannot_claim_sends_nothing() {
        assert!(window_claimed(Ok(true), "d"));
        assert!(!window_claimed(Ok(false), "d"));
        assert!(!window_claimed(Err(hangar_store::StoreError::Task("locked".into())), "d"));
    }
}
