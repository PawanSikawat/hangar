//! Short replies to a draft's chat message (#80): snooze, why, reject with a reason.
//!
//! A reply is a way to say something about a draft, never a way to approve one. The grammar is
//! `hangar_core::reply`: a fixed parser with no approve verb. This file decides whether a reply acts at all, in this order,
//! each step before the next can have any effect:
//!
//! 1. the channel is set up to decide, and the message is a reply to an offer Hangar posted in this chat;
//! 2. it is from the owner's own account, and in the chat that was offered in (the buttons' rule, [`Engine::remote_press`]);
//! 3. that offer is live: open, not expired, made under this configuration of the chat;
//! 4. only then is the text read; and what it asks is done through the same gate as the button: the draft is still waiting,
//!    unchanged since it was shown (`offer.text_hash`) and, for a decision, still allowed in a chat.
//!
//! A message that is not a reply to an offer is never read at all. A stranger's reply is refused without a word in the chat
//! (an audit line only); the owner's own refusals (used, expired, changed) are answered in one line, as a button's are.

use chrono::Local;
use hangar_core::alerts::{Channel, ChannelKind};
use hangar_core::enums::DraftStatus;
use hangar_core::friction::Kind as FrictionKind;
use hangar_core::remote::Via;
use hangar_core::reply::{self, Reply};
use hangar_store::Offer;
use serde_json::{Value, json};

use super::{Origin, cut, plain};
use crate::Engine;
use crate::snooze::SnoozeFor;

/// A message in a chat, as the connection saw it: only a reply to an offer's message can be a command.
#[derive(Debug, Clone, PartialEq)]
pub struct Said {
    pub channel: ChannelKind,
    /// The account that wrote it (Telegram user id, Slack member id).
    pub from: String,
    /// The chat or channel it is in.
    pub chat: String,
    /// The message it replies to (Telegram's `reply_to_message.message_id`, Slack's `thread_ts`); empty when it is not a
    /// reply, and then nothing reads it.
    pub reply_to: String,
    /// This message's own id (Telegram's `message_id`), which the answer replies to; Slack answers in the thread.
    pub id: String,
    pub text: String,
}

/// The run's summary as chat text. It is the agent's own words; [`reply::why_text`] cleans and quotes it before it is shown.
#[allow(clippy::disallowed_methods)] // shown only quoted, defanged and cut, by `reply::why_text`
fn summary_of(run: &hangar_core::model::Run) -> Option<String> {
    run.summary.as_ref().map(|s| s.inspect_unchecked().clone())
}

/// What an owner is told of a refused snooze: Hangar's own reason, never the detail of a storage error.
fn why_not(e: &crate::EngineError) -> &str {
    match e {
        crate::EngineError::Conflict(m) | crate::EngineError::Invalid(m) => m,
        _ => "Hangar could not record it. Use the Inbox.",
    }
}

impl Engine {
    /// A message was seen in a chat. `Some(text)` is the answer to post under it; `None`: say nothing (not a reply to an
    /// offer, the channel is off, or a stranger).
    pub async fn remote_reply(&self, s: Said) -> Option<String> {
        if !matches!(s.channel, ChannelKind::Telegram | ChannelKind::Slack) || s.reply_to.is_empty() {
            return None;
        }
        let ch = self.alert_settings().ok()?.channels.get(&s.channel).cloned()?;
        let cfg = ch.interactive.clone()?;
        let store = &self.inner.store;
        // Only a reply to a message Hangar posted as an offer, in this chat, is anything. A test offer is not a draft.
        let offer = store.offer_by_message(s.channel, &s.chat, &s.reply_to).await.ok().flatten()?;
        if offer.draft_id.starts_with("test-") {
            return None;
        }
        // Who, before the draft or the text is looked at.
        if s.from != cfg.owner() {
            self.refuse_reply(&s, &offer, "not_owner").await;
            return None;
        }
        if s.chat != self.chat_target(&ch) {
            self.refuse_reply(&s, &offer, "wrong_chat").await;
            return None;
        }
        let via = Via::of(s.channel)?;
        // Live: the same offer a button would be answered through.
        let now = self.now();
        if !offer.is_live(s.channel, &s.chat, &self.chat_config(&ch), now) {
            return Some(self.dead_offer(&s, &offer, now).await);
        }
        let asked = reply::parse(&s.text);
        self.friction(FrictionKind::ChatReply, |e| e.element = crate::friction::tag(asked.kind()));
        self.audit("me", "remote.reply", format!("draft:{}", offer.draft_id), json!({ "channel": s.channel, "kind": asked.kind() })).await;
        if let Ok(mut g) = self.inner.chat_state.status.lock()
            && let Some(st) = g.get_mut(&s.channel)
        {
            st.last_owner_reply = Some(now);
        }
        let (reason, snooze) = match &asked {
            Reply::Help => return Some(reply::help_text()),
            Reply::Unknown(u) => return Some(reply::unknown_text(*u)),
            Reply::Reject(reason) => (reason.clone(), None),
            Reply::Snooze(p) => (None, Some(*p)),
            Reply::Why => (None, None),
        };
        let id = offer.draft_id.clone();
        let Ok(d) = store.get_draft(&id).await else {
            return Some(self.stop_offer(Some(&ch), &offer, "That draft no longer exists.").await.text);
        };
        if d.status != DraftStatus::Pending {
            // Decided a moment ago, its message not closed yet: answered as a closed message is, with the way to the draft.
            let text = format!("Already decided: it is {} now.", d.status);
            let link = format!("{}/#/inbox/{}", self.alert_base().trim_end_matches('/'), offer.draft_id);
            return Some(self.stop_offer_linked(Some(&ch), &offer, &text, Some(&link)).await.text);
        }
        if self.draft_seen(&d).await != offer.text_hash {
            self.refuse_reply(&s, &offer, "changed").await;
            let text = "This draft changed after it was shown. Nothing was decided; open it in Hangar.";
            return Some(self.stop_offer(Some(&ch), &offer, text).await.text);
        }
        match asked {
            Reply::Why => {
                // Shown only where a decision may be made: the refusals that keep a draft out of a chat keep its why out too.
                if let Some(why) = self.remote_refusal(&d).await {
                    self.audit(
                        "me",
                        "remote.refused",
                        format!("draft:{id}"),
                        json!({ "channel": s.channel, "why": why.reason(), "by": "reply" }),
                    )
                    .await;
                    return Some(format!("Not shown here: {} Open it in Hangar.", why.reason()));
                }
                // The run's own summary is more than the offer showed: only in the owner's private chat.
                if !reply::private_chat(s.channel, &s.chat, cfg.owner()) {
                    return Some(reply::reason_only(d.rationale.as_deref()));
                }
                let summary = store.get_run(&d.run_id).await.ok().and_then(|r| summary_of(&r));
                Some(reply::why_text(summary.as_deref(), d.rationale.as_deref()))
            }
            Reply::Snooze(_) => {
                // What would refuse the snooze (a passed deadline, a draft no longer waiting) is asked before the offer ends, so a
                // refused snooze leaves the buttons as they were.
                if let Err(e) = self.snooze_precheck(&id).await {
                    return Some(cut(&format!("Not snoozed: {}", why_not(&e)), 180));
                }
                Some(self.snooze_by_reply(&ch, &offer, snooze.unwrap_or("1h"), s.channel).await)
            }
            _ => Some(self.reject_by_reply(&ch, &offer, &s, via, reason).await),
        }
    }

    /// A reply to an offer that cannot be answered any more says why, in one line, and changes nothing.
    async fn dead_offer(&self, s: &Said, offer: &Offer, now: chrono::DateTime<chrono::Utc>) -> String {
        let (why, text) = if offer.state == "open" && offer.expires_at <= now {
            ("expired", "This message expired. Open Hangar to decide; nothing was changed.".to_string())
        } else if offer.state == "open" {
            ("wrong_offer", "This message is from an earlier setup; nothing was changed.".to_string())
        } else {
            match self.inner.store.get_draft(&offer.draft_id).await {
                Ok(d) if d.status != DraftStatus::Pending => {
                    ("used", format!("Already decided: it is {} now. Nothing was changed.", d.status))
                }
                _ => ("used", "This message is closed. Open Hangar to decide; nothing was changed.".to_string()),
            }
        };
        self.refuse_reply(s, offer, why).await;
        // The way to the draft, as the offer has it: a closed message is not the place to decide it.
        format!("{text}\n\nOpen in Hangar: {}/#/inbox/{}", self.alert_base().trim_end_matches('/'), offer.draft_id)
    }

    /// One audit line for a refused reply: the channel, the reason and who, never the text of the reply. A stranger's
    /// repeats are counted, as a stranger's presses are.
    async fn refuse_reply(&self, s: &Said, offer: &Offer, why: &str) {
        let key = format!("reply:{}:{why}:{}", s.channel, plain(&s.from));
        let now = self.inner.clock.mono();
        let coalesced = matches!(why, "not_owner" | "wrong_chat");
        if let Some(left_out) = if coalesced { self.refusal_to_audit(&key, now) } else { Some(0) } {
            let mut detail = json!({ "channel": s.channel, "why": why, "by": "reply", "from": plain(&s.from) });
            if left_out > 0 {
                detail["left_out"] = json!(left_out);
            }
            self.audit("hangar", "remote.refused", format!("draft:{}", offer.draft_id), detail).await;
        }
    }

    /// `snooze <when>`: this offer ends (once, by the database), the draft leaves the Inbox until then, the message says so.
    async fn snooze_by_reply(&self, ch: &Channel, offer: &Offer, preset: &str, channel: ChannelKind) -> String {
        // The offer is ended first and by its own compare-and-set: of two replies (or a reply and a press) one wins.
        if !self.inner.store.finish_offer(&offer.id).await.unwrap_or(false) {
            return "Already decided: this message was used, or the draft was decided elsewhere.".to_string();
        }
        let done = self.snooze_in("draft", &offer.draft_id, SnoozeFor::Preset(preset.into()), false, Some(channel.as_str())).await;
        match done {
            Ok(o) => {
                let when = o.until.with_timezone(&Local).format("%a %-d %b %H:%M").to_string();
                let cut_short = o.clamped.map_or(String::new(), |c| format!(" {c}"));
                let _ = self
                    .chat_edit(ch, offer, &format!("Hangar: snoozed until {when}, from {}.", Via::of(channel).map_or("chat", Via::label)))
                    .await;
                format!("Snoozed until {when}. It comes back here then, with fresh buttons.{cut_short}")
            }
            Err(e) => {
                // The offer was ended for the snooze, and the snooze did not happen: a fresh message with live buttons
                // takes its place, so the draft is not left with none.
                let text = cut(&format!("Not snoozed: {}", why_not(&e)), 160);
                // The fresh message is made first, so what is promised is what happened: a post that could not be made says to
                // open Hangar instead of promising one that is not coming.
                let before = self.inner.store.offers_for(&offer.draft_id).await.map_or(0, |o| o.len());
                let handled = matches!(
                    self.offer_remote(&offer.draft_id, channel, self.now(), super::Offering::Renewal).await,
                    Ok(super::Offered::Handled)
                );
                let after = self.inner.store.offers_for(&offer.draft_id).await.map_or(0, |o| o.len());
                let tail = match (handled, after > before) {
                    (true, true) => "A fresh message follows.",
                    // Another message of the draft still has its buttons: nothing new was made, and it is not promised.
                    (true, false) => "Its buttons are still live in another message.",
                    (false, _) => "Open Hangar to decide it.",
                };
                let _ = self.chat_edit(ch, offer, &format!("Hangar: {text} {tail}")).await;
                format!("{text} {tail}")
            }
        }
    }

    /// `reject` and `reject: <reason>`: the Reject button's own path (the gate, the seen text, the refusals that keep a
    /// decision out of a chat), with the owner's words kept as the rejection's reason. The reason is stored, never followed.
    async fn reject_by_reply(&self, ch: &Channel, offer: &Offer, s: &Said, via: Via, reason: Option<String>) -> String {
        let id = &offer.draft_id;
        let Ok(d) = self.inner.store.get_draft(id).await else {
            return self.stop_offer(Some(ch), offer, "That draft no longer exists.").await.text;
        };
        if let Some(why) = self.remote_refusal(&d).await {
            self.audit("me", "remote.refused", format!("draft:{id}"), json!({ "channel": s.channel, "why": why.reason(), "by": "reply" }))
                .await;
            let text = format!("Not decided here: {} Open it in Hangar.", why.reason());
            return self.stop_offer(Some(ch), offer, &text).await.text;
        }
        let origin = Origin { via, expect: Some(offer.text_hash.clone()) };
        match self.reject_draft_by_reply(id, reason.clone(), origin).await {
            // `reject_draft_via` closed every open message of the draft, this one included, and edited them.
            Ok(_) => match reason.filter(|r| !r.trim().is_empty()) {
                Some(r) => format!("Rejected from {}. Your reason is kept:\n{}", via.label(), hangar_core::remote::quoted(&r)),
                None => format!("Rejected from {}, with no reason.", via.label()),
            },
            Err(e) => self.stop_offer(Some(ch), offer, &cut(&format!("Not decided: {}", why_not(&e)), 180)).await.text,
        }
    }

    /// Post `text` as the answer to a reply: under the owner's message in Telegram, in the offer's thread in Slack.
    /// The text is the owner's own words and Hangar's (agent text reaches a chat only through the offer and `chat_edit`, both
    /// defanged); the message asks for no preview, as every message Hangar sends or edits.
    pub(crate) async fn say_in_reply(&self, ch: &Channel, s: &Said, text: &str) -> Result<(), String> {
        use hangar_core::alerts::{Interactive, Secret};
        match (&ch.secret, &ch.interactive) {
            (Secret::Telegram { token, chat }, Some(Interactive::Telegram { .. })) => {
                let mut body = json!({ "chat_id": chat, "text": cut(text, hangar_core::remote::TELEGRAM_LIMIT) });
                if let Ok(n) = s.id.parse::<i64>() {
                    body["reply_parameters"] = json!({ "message_id": n });
                }
                super::no_previews_telegram(&mut body);
                self.chat_post(self.telegram_url(token, "sendMessage"), None, body, 15).await.map(|_: Value| ())
            }
            (_, Some(Interactive::Slack { bot_token, channel, .. })) => {
                let mut body = json!({ "channel": channel, "thread_ts": s.reply_to, "text": hangar_core::alerts::slack_escape(&cut(text, hangar_core::remote::SLACK_LIMIT)) });
                super::no_unfurl_slack(&mut body);
                self.chat_post(format!("{}/api/chat.postMessage", self.inner.chat.slack), Some(bot_token.clone()), body, 15)
                    .await
                    .map(|_: Value| ())
            }
            _ => Err("this channel cannot carry decisions".into()),
        }
    }
}

/// The first failed post is tried again after this long, then twice as long, up to [`REOFFER_BACKOFF_MAX`].
const REOFFER_BACKOFF_FIRST: chrono::Duration = chrono::Duration::minutes(1);
const REOFFER_BACKOFF_MAX: chrono::Duration = chrono::Duration::hours(1);

impl<S: crate::Scope> Engine<S> {
    /// A draft whose snooze closed its chat messages (a snooze from the Inbox, or a reply in a chat: #80, #85) promised that
    /// it comes back with fresh buttons: once the snooze has ended it is offered again in each chat whose live message the
    /// snooze closed (`snoozes.reoffer_on`), through the one gate every offer passes. Each chat settles once
    /// (`reoffer_on` shrinks, then `reoffered_at` is set; both survive a restart):
    ///
    /// - offered (or already offered), or refused for anything but the time (a held run, the action or contract, the draft no
    ///   longer waiting, the channel off): settled, and the draft stays in the Inbox. The refusal is audited once, here;
    /// - quiet hours or away time hold it: not settled, asked again on the next pass, so it comes when they end;
    /// - the chat refused the post: tried again after 1 minute, then 2, doubling to an hour (the tries are counted on the row),
    ///   and given up with the snooze row's own seven days.
    pub(crate) async fn reoffer_returned(&self, now: chrono::DateTime<chrono::Utc>) {
        use hangar_core::alerts::{Route, Urgency};
        let store = &self.inner.store;
        for s in store.ended_snoozes(now).await.unwrap_or_default() {
            let Some(id) = s.key.strip_prefix("draft:") else { continue };
            if s.returned_at.is_none() {
                continue;
            }
            let state = store.reoffer_state(&s.key).await.unwrap_or_default();
            if state.settled_at.is_some() || state.after.is_some_and(|t| t > now) {
                continue;
            }
            let waiting = !self.draft_settled(id).await;
            if state.on.is_empty() || !waiting || now - s.until > chrono::Duration::days(hangar_store::KEEP_RETURNED_DAYS) {
                let _ = store.settle_reoffer(&s, now).await;
                continue;
            }
            for name in &state.on {
                let settle = || async {
                    let _ = store.settle_reoffer_channel(&s, name, now).await;
                };
                let Ok(channel) = name.parse::<ChannelKind>() else {
                    settle().await;
                    continue;
                };
                let ch = self.alert_settings().ok().and_then(|x| x.channels.get(&channel).cloned()).filter(|c| c.interactive.is_some());
                let offered =
                    store.offers_for(id).await.unwrap_or_default().iter().any(|o| o.channel == channel && o.created_at >= s.until);
                let Some(ch) = ch.filter(|_| !offered) else {
                    settle().await;
                    continue;
                };
                // The time alone holds it: asked again later, nothing recorded.
                if self.route_for(Urgency::Normal, &ch.when, &ch.quiet, now) == Route::Quiet {
                    continue;
                }
                let (chat, config) = (self.chat_target(&ch), self.chat_config(&ch));
                match self.offer_gate(id, channel, &ch.when, &ch.quiet, true, now, &chat, &config).await {
                    Ok(super::Gate::Go(_)) => {}
                    // Refused for a reason that will not pass by waiting (the gate audited it), or already offered.
                    Ok(gate) => {
                        // Except a draft Hangar is still checking: it is offered by the check that finishes (`offer_checked`).
                        // Nor one snoozed again since the pass began: that is a new snooze, with its own re-offer.
                        let unchecked = matches!(gate, super::Gate::Not)
                            && (self.is_snoozed("draft", id).await
                                || match store.get_draft(id).await {
                                    Ok(d) => self.remote_refusal(&d).await == Some(hangar_core::remote::Refusal::Unchecked),
                                    Err(_) => false,
                                });
                        if !unchecked {
                            settle().await;
                        }
                        continue;
                    }
                    Err(_) => continue,
                }
                match self.offer_remote(id, channel, now, super::Offering::Renewal).await {
                    Ok(super::Offered::Handled) => settle().await,
                    // Another caller holds the claim: its post (or its failure) is its own; the next pass sees the offer.
                    Ok(super::Offered::Lost | super::Offered::Changed) | Err(_) => {}
                    // The post failed at the chat: backoff, counted on the row.
                    Ok(super::Offered::Not) => {
                        let tries = state.tries + 1;
                        let wait = (REOFFER_BACKOFF_FIRST * 2_i32.saturating_pow(tries.saturating_sub(1).min(10))).min(REOFFER_BACKOFF_MAX);
                        let _ = store.fail_reoffer(&s, tries, now + wait).await;
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::why_not;
    use crate::EngineError;

    #[test]
    fn a_refusal_is_told_in_hangars_own_words_and_a_storage_error_never_is() {
        assert_eq!(why_not(&EngineError::Conflict("the draft is already sent".into())), "the draft is already sent");
        assert_eq!(why_not(&EngineError::Invalid("not a snooze".into())), "not a snooze");
        assert_eq!(why_not(&EngineError::Io("disk detail /secret/path".into())), "Hangar could not record it. Use the Inbox.");
        assert_eq!(why_not(&EngineError::NotFound("draft x".into())), "Hangar could not record it. Use the Inbox.");
    }
}
