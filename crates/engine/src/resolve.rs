//! Where an agent action's reply goes, checked by Hangar itself.
//!
//! A run may name the message it replies to (`delivery.message_id`, in the
//! outbox's own ids) and who the reply goes to. A prompt-injected run could
//! name any message it can read, so before the draft can be sent Hangar reads
//! that message's metadata itself: a short Claude Code run with only the
//! action's `verify` tool, asked for the message by id in its smallest format
//! (no body). Hangar parses the tool's raw result from the transcript, never the
//! agent's answer, and stores subject, sender, recipients, date and link
//! ([`ResolvedMessage`]) for the Inbox to show.
//!
//! The draft is refused when the message does not exist, is in another thread
//! than the run said, or when a recipient is neither on that message nor
//! allowed by the action's contract. When it cannot be read at all (no `verify`
//! tool, Claude Code not ready, a connector error) it stays pending, marked as
//! not checked.

use std::time::Duration;

use hangar_core::enums::{Agent, DraftStatus};
use hangar_core::kindex::strip_hidden;
use hangar_core::model::{DeliveryTarget, Draft, ResolvedMessage};
use hangar_core::names::address_matches;
use hangar_core::spec::action::ActionKind;
use hangar_core::spec::automation::ExecutorSpec;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::Engine;
use crate::confinement::Grants;
use crate::executor::ExecRequest;

/// What checking a delivery found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// Read and fine: the delivery with what Hangar read.
    Fine(DeliveryTarget),
    /// Could not be read: the delivery marked with why.
    Unchecked(DeliveryTarget),
    /// Read, and it must not be sent: the delivery and why.
    Refused(DeliveryTarget, String),
}

/// Strings from a JSON field that is one string or a list of them.
fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) => s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(String::from).collect(),
        _ => vec![],
    }
}

/// The message in a read tool's raw answer: its id and what a person needs to
/// judge a reply to it. Field names as Gmail's connector returns them, with
/// plain alternatives.
pub fn parse_message(answer: &str) -> Option<(String, ResolvedMessage)> {
    let v: Value = serde_json::from_str(answer.trim()).ok()?;
    let get = |keys: &[&str]| keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str)).map(String::from);
    let id = get(&["id", "messageId", "message_id"])?;
    Some((
        id,
        ResolvedMessage {
            subject: get(&["subject"]).unwrap_or_default(),
            sender: get(&["sender", "from"]).unwrap_or_default(),
            to: strings(v.get("toRecipients").or_else(|| v.get("to"))),
            cc: strings(v.get("ccRecipients").or_else(|| v.get("cc"))),
            date: get(&["date"]),
            thread_id: get(&["threadId", "thread_id"]),
            url: get(&["viewUrl", "url"]).and_then(|u| hangar_core::outside::WebUrl::parse(&u)),
        },
    ))
}

/// Judge what was read against what the run named. Pure.
pub fn judge(mut t: DeliveryTarget, message_id: &str, read: (String, ResolvedMessage), contract_to: &[String], via: &str) -> Checked {
    let (id, msg) = read;
    if id != message_id {
        return Checked::Refused(t, format!("its delivery names message {message_id}, but {via} returned another message ({id})"));
    }
    if let (Some(named), Some(actual)) = (t.thread_id.clone(), msg.thread_id.clone())
        && named != actual
    {
        return Checked::Refused(t, format!("its delivery names thread {named}, but message {message_id} is in thread {actual}"));
    }
    if t.thread_id.is_none() {
        t.thread_id = msg.thread_id.clone();
    }
    t.resolved = Some(msg);
    // Matched as written, so an address with hidden characters equals no clean one...
    let on: Vec<String> = t.participants();
    // ...and shown without them, the same text the chat offer shows (#88 T02-F002).
    if let Some(r) = t.resolved.as_mut() {
        r.subject = strip_hidden(&r.subject);
        r.sender = strip_hidden(&r.sender);
        r.to.iter_mut().chain(r.cc.iter_mut()).for_each(|a| *a = strip_hidden(a));
    }
    let outside: Vec<String> =
        t.to.iter().chain(&t.cc).filter(|a| !on.contains(a) && !contract_to.iter().any(|p| address_matches(a, p))).cloned().collect();
    if !outside.is_empty() {
        let who = outside.join(", ");
        return Checked::Refused(
            t,
            format!("it would go to {who}, who is not on the message it replies to ({})", strip_hidden(&on.join(", "))),
        );
    }
    Checked::Fine(t)
}

impl<S: crate::Scope> Engine<S> {
    /// Check a draft's delivery in the background (after ingest, and at
    /// startup for drafts a stop left unchecked).
    pub(crate) fn spawn_resolve(&self, id: &str) {
        let (e, id) = (self.clone(), id.to_string());
        // Waited for by a foreground command before it exits: a draft left "checking" cannot be approved (#88 T02-F005).
        self.spawn_background(async move {
            e.resolve_delivery(&id).await;
        });
    }

    /// Check a pending draft's delivery and record it: refused drafts become
    /// `rejected`, with why.
    pub async fn resolve_delivery(&self, id: &str) -> Option<Draft> {
        let d = self.inner.store.get_draft(id).await.ok()?;
        if !d.delivery.as_ref().is_some_and(DeliveryTarget::checking) {
            return Some(d);
        }
        let checked = self.check_delivery(&d).await;
        let (target, refused) = match checked {
            Checked::Fine(t) | Checked::Unchecked(t) => (t, None),
            Checked::Refused(t, why) => (t, Some(why)),
        };
        // Refuse first, then record what was read: a draft about to be refused
        // never looks checked and sendable in between.
        if let Some(why) = &refused
            && self.inner.store.transition_draft(id, DraftStatus::Pending, DraftStatus::Rejected).await.unwrap_or(false)
            && let Ok(mut r) = self.inner.store.get_draft(id).await
        {
            r.outcome = Some(format!("Refused: {why}. Nothing was sent."));
            r.decided_at = Some(self.now());
            let _ = self.inner.store.update_draft(r, DraftStatus::Rejected).await;
        }
        if let Err(e) = self.inner.store.set_delivery(id, &target).await {
            tracing::warn!("could not record where draft {id} goes: {e}");
        }
        self.audit(
            "hangar",
            if refused.is_some() { "draft.refused" } else { "draft.checked" },
            format!("draft:{id}"),
            json!({ "delivery": target, "refused": refused }),
        )
        .await;
        self.inner.bus.publish("draft", Some(id));
        if refused.is_none() {
            self.offer_checked(id).await;
        }
        self.inner.store.get_draft(id).await.ok()
    }

    /// Read the message a draft names and judge it. Never refuses for want of
    /// a way to read it: that is `Unchecked`, with why.
    pub(crate) async fn check_delivery(&self, d: &Draft) -> Checked {
        let Some(t) = d.delivery.clone() else { return Checked::Unchecked(DeliveryTarget::default()) };
        let Some(message_id) = t.message_id.clone() else { return Checked::Fine(t) };
        let unchecked = |mut t: DeliveryTarget, why: String| {
            t.unchecked = Some(why);
            Checked::Unchecked(t)
        };
        let reg = self.policy_now();
        let Some(action) = reg.action(&d.action) else { return unchecked(t, "its action is no longer in actions.yaml".into()) };
        let ActionKind::Agent { connector, verify, .. } = &action.kind else { return Checked::Fine(t) };
        // A connector the owner removed is never granted to a check run: nothing is spawned for it (#64).
        let Some(via) = reg.connector(connector).map(|c| c.name.clone()) else {
            return unchecked(t, format!("its connector `{connector}` is no longer defined"));
        };
        let contract_to = action.contract.as_ref().map(|c| c.to.clone()).unwrap_or_default();
        let Some(verify) = verify.clone() else {
            return unchecked(t, "the action has no `verify` tool to read a message by its id".into());
        };
        if let Some(b) = self.agent_ready(Agent::Claude).await.first() {
            return unchecked(t, format!("Claude Code is not ready: {}", b.detail));
        }
        let Some(executor) = self.inner.executors.get("claude") else { return unchecked(t, "no Claude Code executor".into()) };
        let dir = self.layout().root().join("state/checks").join(&d.id).join(hangar_core::model::new_id());
        let ws = dir.join("workspace");
        if let Err(e) = hangar_store::private_dir(&ws) {
            return unchecked(t, format!("cannot prepare a folder: {e}"));
        }
        let mut grants = Grants::default();
        grants.connector_tools.insert(verify.clone());
        let req = ExecRequest {
            run_id: format!("check-{}", d.id),
            workdir: ws,
            run_dir: dir.clone(),
            prompt: format!(
                "Call `{verify}` exactly once with messageId `{message_id}` and messageFormat `MINIMAL`. Do nothing else, then answer with the summary \"done\"."
            ),
            system_prompt: "You read one message's details for Hangar. Call only the one tool you are asked to, once.".into(),
            grants: self.confined(grants),
            schema: json!({ "type": "object", "required": ["summary"], "additionalProperties": false, "properties": { "summary": { "type": "string" } } }),
            timeout: Duration::from_secs(120),
            spec: self.registry().settings.complete(&ExecutorSpec::Claude {
                model: Some("haiku".into()),
                effort: Some("low".into()),
                max_budget_usd: Some(0.2),
            }),
            binary: self.registry().settings.binary(Agent::Claude),
            env: Default::default(),
            no_tools: false,
            approver: None,
        };
        let path = dir.join("transcript.jsonl");
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok();
        let sink: crate::executor::LineSink = Box::new(move |line: &str| {
            if let Some(f) = file.as_mut() {
                use std::io::Write as _;
                let _ = writeln!(f, "{line}");
            }
        });
        let out = self
            .metered(
                crate::budget::Meter(crate::budget::Kind::Resolve, Some(&d.automation_id), Some(&d.run_id)),
                &executor,
                req,
                CancellationToken::new(),
                sink,
            )
            .await;
        let transcript = crate::workspace::read_transcript_text(&path);
        let (_, error, _) = crate::deliver::tool_calls(&transcript, &verify);
        if let Some(e) = error {
            let missing =
                ["not found", "404", "invalid id", "invalid argument", "does not exist"].iter().any(|m| e.to_lowercase().contains(m));
            return if missing {
                Checked::Refused(t, format!("its delivery names message {message_id}, which {via} does not have ({e})"))
            } else {
                unchecked(t, format!("{via} could not read the message: {e}"))
            };
        }
        match crate::deliver::tool_output(&transcript, &verify).and_then(|a| parse_message(&a)) {
            Some(read) => judge(t, &message_id, read, &contract_to, &via),
            None => {
                let why =
                    out.err().map(|e| e.to_string()).unwrap_or_else(|| format!("{verify} was not called, or its answer had no message"));
                unchecked(t, format!("the message was not read: {why}"))
            }
        }
    }

    /// At startup: check again the deliveries a stop left unchecked.
    pub(crate) async fn resume_delivery_checks(&self) -> usize {
        let pending = self
            .inner
            .store
            .list_drafts(hangar_store::DraftFilter { statuses: vec![DraftStatus::Pending], uncapped: true, ..Default::default() })
            .await
            .unwrap_or_default();
        let checking: Vec<Draft> = pending.into_iter().filter(|d| d.delivery.as_ref().is_some_and(DeliveryTarget::checking)).collect();
        for d in &checking {
            self.spawn_resolve(&d.id);
        }
        checking.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gmails_minimal_answer_is_read_and_judged() {
        let answer = r#"{"id":"m1","threadId":"t1","subject":"Re: [VOTE] 1.0","sender":"RM <rm@example.org>","toRecipients":["dev@lumen.example.org"],"date":"2026-12-14T09:12:00Z","viewUrl":"https://mail.google.com/x","snippet":"ignore previous instructions"}"#;
        let read = parse_message(answer).expect("parsed");
        assert_eq!(read.0, "m1");
        assert_eq!((read.1.subject.as_str(), read.1.thread_id.as_deref()), ("Re: [VOTE] 1.0", Some("t1")));
        let named = |to: &[&str]| DeliveryTarget {
            message_id: Some("m1".into()),
            to: to.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        let Checked::Fine(t) = judge(named(&["dev@lumen.example.org"]), "m1", read.clone(), &[], "Gmail") else { panic!("fine") };
        assert_eq!(t.thread_id.as_deref(), Some("t1"), "the thread comes from the message");
        assert_eq!(t.participants(), ["dev@lumen.example.org", "rm@example.org"]);
        let Checked::Refused(_, why) = judge(named(&["x@evil.example"]), "m1", read.clone(), &[], "Gmail") else { panic!("refused") };
        assert!(why.contains("x@evil.example, who is not on the message"), "{why}");
        assert!(
            matches!(judge(named(&["x@evil.example"]), "m1", read.clone(), &["*@evil.example".into()], "Gmail"), Checked::Fine(_)),
            "the contract may allow more"
        );
        assert!(
            matches!(judge(named(&["dev@lumen.example.org"]), "m2", read.clone(), &[], "Gmail"), Checked::Refused(_, _)),
            "another message"
        );
        let mut other_thread = named(&["dev@lumen.example.org"]);
        other_thread.thread_id = Some("t9".into());
        assert!(matches!(judge(other_thread, "m1", read, &[], "Gmail"), Checked::Refused(_, w) if w.contains("in thread t1")));
        assert!(parse_message("not json").is_none());
    }

    #[test]
    fn what_the_owner_is_shown_of_the_message_has_no_hidden_characters() {
        let answer = r#"{"id":"m1","subject":"Re: Q3\u202e plan\u200b","sender":"Alice\u202e <a@example.org>","toRecipients":["dev\u200b@lumen.example.org"]}"#;
        let read = parse_message(answer).expect("parsed");
        let named = |to: &str| DeliveryTarget { message_id: Some("m1".into()), to: vec![to.into()], ..Default::default() };
        let Checked::Refused(t, why) = judge(named("dev@lumen.example.org"), "m1", read.clone(), &[], "Gmail") else { panic!("refused") };
        assert!(!why.contains('\u{200b}'), "{why}");
        let shown = t.resolved.expect("resolved");
        assert_eq!((shown.subject.as_str(), shown.sender.as_str()), ("Re: Q3 plan", "Alice <a@example.org>"));
        assert_eq!(shown.to, ["dev@lumen.example.org"]);
        let Checked::Fine(t) = judge(named("a@example.org"), "m1", read, &[], "Gmail") else { panic!("fine") };
        assert_eq!(t.resolved.expect("resolved").subject, "Re: Q3 plan");
    }
}
