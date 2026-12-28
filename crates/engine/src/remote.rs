//! Deciding a draft from Telegram or Slack (#43).
//!
//! A draft that is waiting for the owner can be offered in a chat with two
//! buttons, Approve and Reject, if the owner turned that on for the channel.
//! Every guarantee of the Inbox holds, and is checked here rather than
//! trusted:
//!
//! - **One decision per text.** Each button carries a one-time token bound to
//!   the draft, a hash of the exact text and recipients shown, and an expiry
//!   (24 hours). The press goes through the same gate as the Inbox
//!   ([`Engine::decide_draft_via`], [`Engine::reject_draft_via`]), which
//!   compares the hash again where the draft is claimed and refuses a draft that
//!   changed, was decided elsewhere, or a token that is used or expired.
//! - **Only the owner.** Every press is checked against the owner's account id
//!   (and the chat the offer was posted in) before the token is touched, so a
//!   stranger can neither decide nor burn a button. Refusals are audited.
//! - **Never offered** for a held automation, a flagged case, a draft over its
//!   contract, an action marked `never_remote` or one that sends with a
//!   `destructive` tool, or text too long to read in the chat (those can only
//!   be rejected or opened). The same check runs again at the press.
//! - **A decision anywhere closes the others**: every open message of the
//!   draft is edited to say what happened and where.
//! - **Nothing is decided by a timeout or a lost connection.** A connection that
//!   fails is retried with backoff; the Inbox keeps working.
//!
//! - **One notification per alert and channel, as one record (#68).** The offer (a message with buttons) and the plain
//!   alert are two forms of one notification, and its record is one row of `alert_deliveries` (`hangar_store::delivery`
//!   has the states and every transition). The caller that claims the row, by an insert on its unique slot or a
//!   compare-and-set from the state it found, owns finishing it: it posts the offer, or, when the post fails, delivers the
//!   plain alert under the same claim ([`Offering`]). A caller that loses the claim delivers and settles nothing. A claim whose
//!   holder died is finished by [`Engine::remote_upkeep`] (at start-up and on every tick) once its lease is out, by
//!   compare-and-set, whichever process sweeps. `remote_offers` keeps only what a posted message needs: its buttons'
//!   tokens, expiry and decision, and the one live set of buttons per draft and channel.
//!
//! Connections are outbound only (`chat.rs`): Telegram `getUpdates` long
//! polling and Slack Socket Mode.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::{SinkExt, StreamExt};
use hangar_core::alerts::{Channel, ChannelKind, Interactive, Kind as AlertKind, Secret};
use hangar_core::enums::DraftStatus;
use hangar_core::model::Draft;
use hangar_core::remote::{self, Refusal, Verb, Via};
use hangar_core::spec::action::ActionKind;
use hangar_store::{Delivery, Offer, TokenUse};
use serde::Serialize;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use crate::chat::ChatCall;
use crate::deliver::Deliver;
use crate::drafts::DraftEdit;
use crate::{Engine, EngineError, Result};

mod reply;
pub use reply::Said;

/// A Socket Mode connection that stays silent this long is dropped and
/// opened again (Slack pings far more often).
const SILENCE: Duration = Duration::from_secs(120);

/// Offers older than this are forgotten.
const KEEP_OFFERS_DAYS: i64 = 30;

/// Where a decision was made, and what it must still match.
#[derive(Debug, Clone)]
pub struct Origin {
    pub via: Via,
    /// The `seen` of what the owner was shown ([`hangar_core::seen::draft`]): the gate
    /// refuses the decision if the draft is no longer that.
    pub expect: Option<String>,
}

impl Origin {
    /// A decision in the Inbox: nothing was shown in a message to match.
    pub fn inbox() -> Origin {
        Origin { via: Via::Inbox, expect: None }
    }

    /// A countdown nobody stopped (#75): the send is Hangar's, against the text the countdown started on.
    pub fn countdown(seen: String) -> Origin {
        Origin { via: Via::Countdown, expect: Some(seen) }
    }
}

/// A button pressed in a chat, as the connection saw it.
#[derive(Debug, Clone, PartialEq)]
pub struct Press {
    pub channel: ChannelKind,
    /// The account that pressed it (Telegram user id, Slack member id).
    pub from: String,
    /// The chat or channel the message is in.
    pub chat: String,
    /// The button's payload.
    pub data: String,
}

/// What a press came to, in words for the chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub ok: bool,
    pub text: String,
}

fn refused(text: &str) -> Outcome {
    Outcome { ok: false, text: text.to_string() }
}

/// A channel's connection, as the Alerts page shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ListenerStatus {
    /// `connecting`, `listening` or `paused` (it failed; it will retry).
    pub state: &'static str,
    pub since: DateTime<Utc>,
    /// Why it is paused (never a token).
    pub error: Option<String>,
    pub retry_secs: Option<u64>,
    /// The last press from the owner.
    pub last_press: Option<DateTime<Utc>>,
    /// The last message of any kind the connection heard in a chat (#80): replies are heard only when the channel delivers
    /// message events, so the page says "not heard yet" until one has come.
    pub last_reply: Option<DateTime<Utc>>,
    /// The last reply from the owner that Hangar read (#80): a snooze, a why, a reject, help; not a button press.
    pub last_owner_reply: Option<DateTime<Utc>>,
    /// The last time the connection demonstrably worked: a poll Telegram answered, a frame Slack's socket delivered. A
    /// `listening` state with no recent one is a connection that may have died silently, so a Stop pressed on it may not
    /// be read (#88 review, countdown2-1).
    pub last_ok: Option<DateTime<Utc>>,
    /// The same moment on the monotonic clock, which is what freshness is judged on: a wall clock stepped back must not
    /// keep a dead connection live (#88 review, count3-2). Never shown.
    #[serde(skip)]
    pub last_ok_mono: Option<crate::clock::Mono>,
}

/// A channel's interactivity as the page shows it: masked, with its connection.
#[derive(Debug, Clone, Serialize)]
pub struct InteractiveView {
    pub masked: String,
    pub status: Option<ListenerStatus>,
    /// What a Slack app must send for replies to be heard in the configured conversation: the bot event and the scope (#80). `None` for Telegram, which needs nothing.
    pub replies_setup: Option<Vec<hangar_core::reply::SlackEvents>>,
}

/// What the Inbox shows about a draft and the chats.
#[derive(Debug, Clone, Serialize)]
pub struct RemoteDraftView {
    /// Why no chat is offered this draft, when a chat is set up and would be.
    pub inbox_only: Option<String>,
    /// Where it was decided, when that was a chat.
    pub decided_via: Option<Via>,
    /// How it was decided there, when not by a button: `reply` (#80).
    pub decided_by: Option<String>,
    /// The chats it is offered in right now.
    pub offered_on: Vec<ChannelKind>,
}

/// What [`Engine::offer_remote`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Offered {
    /// The notification is taken care of: offered now or already, or the plain alert was delivered here.
    Handled,
    /// Nothing was claimed: the draft must not be, or cannot be, offered there. The caller falls back.
    Not,
    /// Another caller holds the claim and answers for it. The caller delivers and drops nothing: a held
    /// row it is releasing stays where it is.
    Lost,
    /// The channel was set up differently while the post was made (a new bot): the message was retired with
    /// the credentials it was posted with, and the offer is made again under the new ones.
    Changed,
}

/// What [`Engine::offer_gate`] found.
pub(crate) enum Gate {
    /// Not to be offered (now, or at all).
    Not,
    /// Offered already, by a message that can still be answered.
    Already,
    /// To be offered: the draft.
    Go(Box<Draft>),
}

/// What [`Engine::post_offer`] did.
enum Posted {
    /// Posted, and its message reference kept.
    Sent,
    /// Another caller holds the claim: nothing was posted.
    Lost,
    /// Posted, but the channel was set up differently meanwhile: retired, to be offered again.
    Changed,
}

/// Who is offering a draft, and so which row of the one record the offer is made on and what the caller does when the
/// offer cannot be made.
#[derive(Clone, Copy)]
pub(crate) enum Offering<'a> {
    /// The approval alert being raised: its row is made here, and its plain message is delivered here by its route when
    /// the post fails.
    Alert { id: &'a str, alert: &'a hangar_core::alerts::Alert, route: hangar_core::alerts::Route },
    /// The delivery check (no alert in hand): the draft's recorded approval alert. Its row is made if it has none, or a
    /// plain or folded message already given is upgraded to this offer (a failed upgrade gives the row back, delivering
    /// nothing more).
    Check,
    /// A held row the digest pass has claimed (`digesting`, under the pass's `token`), released as this offer; a failed post
    /// leaves it in the pass's folded message.
    Release { row: &'a str, token: &'a str },
    /// A fresh message for a draft with no first notification in question (buttons about to expire, a snooze coming back, a
    /// reply that failed to snooze): only the buttons' claim is made.
    Renewal,
}

/// The row of the one record an offer is made on, held by this call.
struct Held {
    id: String,
    /// This claim's own token: only it moves the row.
    token: String,
    alert_id: String,
    /// The state the row was claimed from, when it was one that gives back; `None` for a row made by this claim.
    was: Option<String>,
}

/// What claiming the notification found.
enum Found {
    Mine(Held),
    /// No row is involved: only the buttons.
    Renewal,
    /// Another caller holds the row, or a first notification is being made.
    Lost,
    /// The row says it is offered already.
    Done,
    /// There is no alert to make a notification of.
    Not,
}

/// A claim that moved nothing was lost to another path (a sweep, a removed channel): said in the log with the row, the alert and the
/// channel, never with a token or a text.
fn warn_if_lost<E: std::fmt::Display>(moved: std::result::Result<bool, E>, what: &str, h: &Held, channel: ChannelKind) {
    match moved {
        Ok(true) => {}
        Ok(false) => tracing::warn!("a claim on row {} (alert {}, {channel}) was lost before it could {what}", h.id, h.alert_id),
        Err(e) => tracing::warn!("a claim on row {} (alert {}, {channel}) could not {what}: {e}", h.id, h.alert_id),
    }
}

/// How many presses are handled at once; one more is told Hangar is busy.
const PRESS_SLOTS: usize = 8;

/// Refusals from one presser that are written to the audit log: the first,
/// then (after this long) one that counts what was left out.
const REFUSAL_WINDOW: Duration = Duration::from_secs(60);
/// Pressers remembered for that; past it the table starts over.
const REFUSAL_TABLE: usize = 256;

/// The connections' bookkeeping.
#[derive(Debug)]
pub(crate) struct ChatState {
    /// Presses being handled, so a slow one never stops the connection reading.
    pub press_slots: std::sync::Arc<tokio::sync::Semaphore>,
    /// Chat edits of one draft, in order: a counter taken when each is queued, and per draft the last one
    /// applied, so the last edit sent is always the latest state of the draft.
    pub edit_seq: std::sync::atomic::AtomicU64,
    pub edit_locks: Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<Option<u64>>>>>,
    /// A service's own "try again in N seconds" (Telegram's `retry_after`), honoured by the next wait.
    pub retry_after: Mutex<Option<Duration>>,
    /// Per refused presser: when its last refusal was audited and how many were left out since.
    pub refusals: Mutex<HashMap<String, (crate::Mono, u32)>>,
    /// How many "busy" answers to replies may be in flight at once, so a flood of replies cannot flood the chat.
    pub busy_slots: std::sync::Arc<tokio::sync::Semaphore>,
    /// The deliveries of messages heard lately (`telegram:<update_id>`, `slack:<event_id>`), so one that a service delivers
    /// twice (Telegram after a reconnect, Slack's retry) is read once (#80).
    pub recent: Mutex<std::collections::VecDeque<String>>,
    pub status: Mutex<HashMap<ChannelKind, ListenerStatus>>,
    /// The last press on a desktop notification (#72), and whether its listener is running.
    pub desktop_press: Mutex<Option<DateTime<Utc>>>,
    pub desktop_started: std::sync::atomic::AtomicBool,
    /// Running listeners: a fingerprint of what they were started with.
    pub running: Mutex<HashMap<ChannelKind, (String, CancellationToken)>>,
    pub started: std::sync::atomic::AtomicBool,
    pub wake: tokio::sync::Notify,
}

impl Default for ChatState {
    fn default() -> Self {
        ChatState {
            press_slots: std::sync::Arc::new(tokio::sync::Semaphore::new(PRESS_SLOTS)),
            edit_seq: std::sync::atomic::AtomicU64::new(0),
            edit_locks: Mutex::new(HashMap::new()),
            retry_after: Mutex::new(None),
            refusals: Mutex::new(HashMap::new()),
            busy_slots: std::sync::Arc::new(tokio::sync::Semaphore::new(4)),
            recent: Mutex::new(std::collections::VecDeque::new()),
            status: Mutex::new(HashMap::new()),
            desktop_press: Mutex::new(None),
            desktop_started: std::sync::atomic::AtomicBool::new(false),
            running: Mutex::new(HashMap::new()),
            started: std::sync::atomic::AtomicBool::new(false),
            wake: tokio::sync::Notify::new(),
        }
    }
}

/// A Telegram chat id that is one person's chat: a positive number. A group
/// (negative) or a channel (`@name`) has members the owner does not control.
pub(crate) fn telegram_chat_ok(chat: &str) -> bool {
    !chat.is_empty() && chat.len() <= 15 && !chat.starts_with('0') && chat.chars().all(|c| c.is_ascii_digit())
}

/// Whether a channel carries decisions: it is set up for them and its chat is not one other people read (a setting saved
/// before shared Slack channels were refused stops carrying them, and its plain alerts go on).
fn decides_in_chat(c: &Channel) -> bool {
    c.interactive.as_ref().is_some_and(|i| !i.in_shared_channel())
}

/// How many updates one `getUpdates` asks for.
const POLL_PAGE: u32 = 10;

/// The `update_id` an answer that was cut off starts with (Telegram writes it first in each update), when it got that far.
fn first_update_id(body: &str) -> Option<i64> {
    let at = body.find("\"update_id\":")? + "\"update_id\":".len();
    let digits: String = body[at..].chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The wait after a failed connection: doubled up to `max`, and back to
/// `first` only when the connection had stayed up long enough to count as
/// working (so one that drops at once is not redialled every `first`).
pub(crate) fn next_wait(current: Duration, first: Duration, max: Duration, stable: bool) -> Duration {
    if stable { first } else { (current * 2).min(max) }
}

/// `d` within a quarter either way, so many Hangars never retry in step.
pub(crate) fn jittered(d: Duration) -> Duration {
    let n = u64::from(uuid_byte()) * 500 / 255; // 0..=500
    d.mul_f64((750 + n) as f64 / 1000.0)
}

fn uuid_byte() -> u8 {
    u8::from_str_radix(&hangar_core::remote::new_token()[..2], 16).unwrap_or(128)
}

/// A short, plain id for an audit row: whatever the chat said, cut and cleaned.
fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).take(32).collect()
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max - 1).collect::<String>() + "…" }
}

/// A chat service's answer: JSON with `ok: true` on success.
/// A Telegram message asks for no link preview (the current option and the legacy one): Telegram's servers
/// fetch a linked page to build one, which no one approved.
fn no_previews_telegram(body: &mut Value) {
    body["link_preview_options"] = json!({ "is_disabled": true });
    body["disable_web_page_preview"] = json!(true);
}

/// A Slack message asks to unfurl neither links nor media, for the same reason.
fn no_unfurl_slack(body: &mut Value) {
    body["unfurl_links"] = json!(false);
    body["unfurl_media"] = json!(false);
}

fn api_ok(reply: &crate::chat::ChatReply) -> std::result::Result<Value, (String, Option<u64>)> {
    let v: Value = serde_json::from_str(&reply.body).map_err(|_| (format!("HTTP {} and no JSON answer", reply.status), None))?;
    if reply.status == 200 && v["ok"] == Value::Bool(true) {
        return Ok(v);
    }
    let retry = v["parameters"]["retry_after"].as_u64();
    // Telegram says why in `description`, Slack in `error`: plain words, never the token.
    let why = v["description"].as_str().or(v["error"].as_str()).map(|w| cut(w, 120)).unwrap_or_default();
    Err((format!("HTTP {}{}", reply.status, if why.is_empty() { String::new() } else { format!(": {why}") }), retry))
}

impl<S: crate::Scope> Engine<S> {
    /// Why `d` is never offered in a chat, or `None` when it may be. Failing
    /// to read the hold fails closed.
    pub async fn remote_refusal(&self, d: &Draft) -> Option<Refusal> {
        let reg = self.policy_now();
        let action = reg.action(&d.action);
        let connector = action.and_then(|a| match &a.kind {
            ActionKind::Agent { connector, .. } | ActionKind::Page { connector, .. } => reg.connector(connector),
            _ => None,
        });
        if let Some(r) = remote::action_refusal(action, connector).or_else(|| remote::draft_refusal(d)) {
            return Some(r);
        }
        let Ok(run) = self.inner.store.get_run(&d.run_id).await else { return Some(Refusal::Held) };
        if run.is_eval() || self.held(&run).await {
            return Some(Refusal::Held);
        }
        if !crate::drafts::contract_violations(&reg, d).is_empty() {
            return Some(Refusal::Contract);
        }
        if d.delivery.as_ref().is_some_and(|x| x.checking() || x.unchecked.is_some())
            || d.page.as_ref().is_some_and(|w| !w.approvable() || w.unchecked.is_some())
        {
            return Some(Refusal::Unchecked);
        }
        None
    }

    /// The channels set up to carry decisions.
    fn interactive_channels(&self) -> Vec<(ChannelKind, Channel)> {
        let Ok(s) = self.alert_settings() else { return vec![] };
        s.channels.into_iter().filter(|(_, c)| decides_in_chat(c)).collect()
    }

    /// What the Inbox shows about `d`.
    pub async fn remote_view(&self, d: &Draft) -> RemoteDraftView {
        let store = &self.inner.store;
        let offers = store.offers_for(&d.id).await.unwrap_or_default();
        // Only offers whose buttons can still be answered: not those of a changed bot, another chat or past their expiry.
        let now = self.now();
        let settings = self.alert_settings().ok();
        let offered_on = offers
            .iter()
            .filter(|o| {
                settings
                    .as_ref()
                    .and_then(|s| s.channels.get(&o.channel))
                    .is_some_and(|ch| o.is_live(o.channel, &self.chat_target(ch), &self.chat_config(ch), now))
            })
            .map(|o| o.channel)
            .collect();
        let decided_via = store.decided_via(&d.id).await.ok().flatten();
        let decided_by = store.decided_by(&d.id).await.ok().flatten();
        // Buttons are offered somewhere: a chat is set up for them, or the desktop notification carries them (#72).
        let buttons = !self.interactive_channels().is_empty() || self.alert_settings().is_ok_and(|s| s.macos_decide);
        let inbox_only =
            if d.status == DraftStatus::Pending && buttons { self.remote_refusal(d).await.map(|r| r.reason().to_string()) } else { None };
        RemoteDraftView { inbox_only, decided_via, decided_by, offered_on }
    }

    // ---- the chat APIs --------------------------------------------------------------

    async fn chat_post(&self, url: String, bearer: Option<String>, body: Value, max_time: u64) -> std::result::Result<Value, String> {
        let reply = self.chat_call(url, bearer, body, max_time).await?;
        self.chat_answer(&reply)
    }

    /// One call, answer not yet read.
    async fn chat_call(
        &self,
        url: String,
        bearer: Option<String>,
        body: Value,
        max_time: u64,
    ) -> std::result::Result<crate::chat::ChatReply, String> {
        self.inner.chat.http.post(ChatCall { url, bearer, body: body.to_string(), max_time }).await
    }

    /// The JSON of an answer that says `ok`, or why not (a "retry in N seconds" is remembered for the next wait).
    fn chat_answer(&self, reply: &crate::chat::ChatReply) -> std::result::Result<Value, String> {
        api_ok(reply).map_err(|(why, retry)| {
            // "Too many requests, retry in N seconds": the next wait is at least that (never more than an hour).
            if let (Some(secs), Ok(mut r)) = (retry, self.inner.chat_state.retry_after.lock()) {
                *r = Some(Duration::from_secs(secs.min(3600)));
            }
            why
        })
    }

    fn telegram_url(&self, token: &str, method: &str) -> String {
        format!("{}/bot{token}/{method}", self.inner.chat.telegram)
    }

    /// Post `text` with its buttons; the message's reference (Telegram's
    /// `message_id`, Slack's `ts`).
    async fn chat_send(
        &self,
        ch: &Channel,
        m: &remote::Message,
        approve: Option<&str>,
        reject: &str,
        stop: Option<&str>,
        link: &str,
    ) -> std::result::Result<String, String> {
        match (&ch.secret, &ch.interactive) {
            (Secret::Telegram { token, chat }, Some(Interactive::Telegram { .. })) => {
                let mut row = vec![];
                if let Some(s) = stop {
                    row.push(json!({ "text": "Stop", "callback_data": s }));
                }
                if let Some(a) = approve {
                    row.push(json!({ "text": "Approve", "callback_data": a }));
                }
                row.push(json!({ "text": "Reject", "callback_data": reject }));
                let mut body = json!({ "chat_id": chat, "text": m.text, "reply_markup": { "inline_keyboard": [row] } });
                no_previews_telegram(&mut body);
                let v = self.chat_post(self.telegram_url(token, "sendMessage"), None, body, 15).await?;
                v["result"]["message_id"].as_i64().map(|n| n.to_string()).ok_or_else(|| "Telegram did not name the message".to_string())
            }
            (_, Some(Interactive::Slack { bot_token, channel, .. })) => {
                let mut buttons = vec![];
                if let Some(s) = stop {
                    buttons.push(json!({ "type": "button", "action_id": "hangar_stop", "style": "danger", "value": s, "text": { "type": "plain_text", "text": "Stop" } }));
                }
                if let Some(a) = approve {
                    buttons.push(json!({ "type": "button", "action_id": "hangar_approve", "style": "primary", "value": a, "text": { "type": "plain_text", "text": "Approve" } }));
                }
                buttons.push(json!({ "type": "button", "action_id": "hangar_reject", "value": reject, "text": { "type": "plain_text", "text": "Reject" } }));
                buttons.push(json!({ "type": "button", "action_id": "hangar_open", "url": link, "text": { "type": "plain_text", "text": "Open in Hangar" } }));
                let mut body = json!({
                    "channel": channel,
                    "text": remote::slack_text(m),
                    "blocks": [
                        { "type": "section", "text": { "type": "plain_text", "text": m.text, "emoji": false } },
                        { "type": "actions", "elements": buttons },
                    ],
                });
                no_unfurl_slack(&mut body);
                let v =
                    self.chat_post(format!("{}/api/chat.postMessage", self.inner.chat.slack), Some(bot_token.clone()), body, 15).await?;
                v["ts"].as_str().map(str::to_string).ok_or_else(|| "Slack did not name the message".to_string())
            }
            _ => Err("this channel cannot carry decisions".into()),
        }
    }

    /// Replace a message's text and take its buttons away.
    ///
    /// Edits carry agent-written text (a subject, a refusal that names a link or a recipient), so the text is defanged here,
    /// in the one place every edit passes, and asks for no preview.
    pub(crate) async fn chat_edit(&self, ch: &Channel, offer: &Offer, text: &str) -> std::result::Result<(), String> {
        self.chat_edit_linked(ch, offer, text, None).await
    }

    /// [`Self::chat_edit`] with Hangar's own way to the draft (`link`, built by Hangar from its configured base) put after
    /// the defanged text, so the one link a closed message offers stays usable while everything an agent wrote is defanged.
    pub(crate) async fn chat_edit_linked(
        &self,
        ch: &Channel,
        offer: &Offer,
        text: &str,
        link: Option<&str>,
    ) -> std::result::Result<(), String> {
        if offer.message_ref.is_empty() {
            return Ok(());
        }
        let mut text = remote::defanged(text);
        if let Some(l) = link {
            text.push_str("\n\nOpen in Hangar: ");
            text.push_str(l);
        }
        let text = &text;
        match (&ch.secret, &ch.interactive) {
            (Secret::Telegram { token, .. }, Some(Interactive::Telegram { .. })) => {
                let mut body = json!({ "chat_id": offer.chat, "message_id": offer.message_ref.parse::<i64>().unwrap_or(0), "text": text });
                no_previews_telegram(&mut body);
                self.chat_post(self.telegram_url(token, "editMessageText"), None, body, 15).await.map(|_| ())
            }
            (_, Some(Interactive::Slack { bot_token, .. })) => {
                let mut body = json!({ "channel": offer.chat, "ts": offer.message_ref, "text": remote::slack_text(&remote::Message { text: text.to_string(), truncated: false }), "blocks": [] });
                no_unfurl_slack(&mut body);
                self.chat_post(format!("{}/api/chat.update", self.inner.chat.slack), Some(bot_token.clone()), body, 15).await.map(|_| ())
            }
            _ => Err("this channel cannot carry decisions".into()),
        }
    }

    // ---- offering --------------------------------------------------------------------

    /// Offer a waiting draft in `channel`: see [`Offered`].
    ///
    /// Whoever claims the row owns the outcome: a caller that loses the claim returns [`Offered::Lost`] and
    /// delivers nothing, so the holder, the only one that knows its post failed, is the one that falls back. One
    /// function does claim, post and fallback, so no caller can discard the failure.
    pub(crate) async fn offer_remote(
        &self,
        draft_id: &str,
        channel: ChannelKind,
        at: chrono::DateTime<Utc>,
        origin: Offering<'_>,
    ) -> Result<Offered> {
        // A bot swapped while the post was made retires that message and makes the offer again, under the new bot,
        // on the same claim; twice at most.
        let mut held: Option<Held> = None;
        let mut last = Ok(Offered::Not);
        for _ in 0..2 {
            last = self.offer_remote_once(draft_id, channel, at, origin, &mut held).await;
            if !matches!(last, Ok(Offered::Changed)) {
                break;
            }
        }
        // However the call ended (a second try that finds the draft decided, snoozed or no longer offered here, an error), a row
        // it still holds is finished here by its claimer, never left `offering` for the sweep.
        if let Some(h) = held.take() {
            self.finish_leftover(h, draft_id, channel, origin).await;
            if !matches!(last, Err(_) | Ok(Offered::Handled | Offered::Lost)) {
                last = Ok(if matches!(origin, Offering::Alert { .. } | Offering::Check) { Offered::Handled } else { Offered::Not });
            }
        }
        match last {
            Ok(Offered::Changed) => Ok(Offered::Not),
            other => other,
        }
    }

    /// Whether nothing waits for the owner on this draft any more: it is decided, or gone. A read that failed says nothing about it,
    /// so it counts as waiting (and is logged): a notification is dropped only on what the record says, never on an error.
    pub(crate) async fn draft_settled(&self, draft_id: &str) -> bool {
        match self.inner.store.get_draft(draft_id).await {
            Ok(d) => d.status != DraftStatus::Pending,
            Err(hangar_store::StoreError::NotFound(_)) => true,
            Err(e) => {
                tracing::warn!("could not read draft {draft_id} to see whether it waits; it is taken to: {e}");
                false
            }
        }
    }

    /// The claimer of a row that no offer was made on: a row it made (a first notification) is `dropped` when the draft is
    /// decided or snoozed (nothing is owed), and otherwise finished as for a refused post; a row it took gives back.
    async fn finish_leftover(&self, h: Held, draft_id: &str, channel: ChannelKind, origin: Offering<'_>) {
        if h.was.is_none()
            && !matches!(origin, Offering::Release { .. })
            && (self.draft_settled(draft_id).await || self.is_snoozed("draft", draft_id).await)
        {
            warn_if_lost(self.inner.store.step(&h.id, &h.token, "offering", "dropped", true).await, "drop", &h, channel);
            return;
        }
        self.finish_unoffered(h, channel, origin).await;
    }

    /// What every offer of a waiting draft (a chat's, the desktop notification's) checks first, in one place:
    /// the draft is still waiting, not snoozed (#50: a button minted now would be a second way to decide what
    /// the owner asked not to be asked about), and not in the target's quiet hours (no button is minted
    /// then; a draft held for them is offered fresh, once, when they end). `summary_ok`: a target on a daily
    /// summary is offered too (the chats), or only one that shows it now (the desktop).
    ///
    /// Then [`Gate::Already`] when a message that was posted can still be answered (in this chat, through
    /// this configuration of it, not past its expiry; only a shortcut that spares the message being built:
    /// a claim not posted yet is not one, so a caller that meets it goes on to the claim itself, which is
    /// what decides), and last whether the draft may be offered outside the Inbox at all
    /// ([`Self::remote_refusal`], audited).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn offer_gate(
        &self,
        draft_id: &str,
        channel: ChannelKind,
        when: &hangar_core::alerts::When,
        quiet: &hangar_core::alerts::Quiet,
        summary_ok: bool,
        at: chrono::DateTime<Utc>,
        chat: &str,
        config: &str,
    ) -> Result<Gate> {
        use hangar_core::alerts::{Route, Urgency};
        let store = &self.inner.store;
        let d = store.get_draft(draft_id).await?;
        if d.status != DraftStatus::Pending || self.is_snoozed("draft", draft_id).await {
            return Ok(Gate::Not);
        }
        let route = self.route_for(Urgency::Normal, when, quiet, at);
        if route == Route::Quiet || (!summary_ok && route != Route::Now) {
            return Ok(Gate::Not);
        }
        let now = self.now();
        if store
            .offers_for(draft_id)
            .await?
            .iter()
            .any(|o| o.is_live(channel, chat, config, now) && !o.retiring && !o.message_ref.is_empty())
        {
            return Ok(Gate::Already);
        }
        if let Some(why) = self.remote_refusal(&d).await {
            // A draft still being checked is offered once it has been: not worth a row.
            if why != Refusal::Unchecked {
                self.audit("hangar", "remote.not_offered", format!("draft:{draft_id}"), json!({ "channel": channel, "why": why.reason() }))
                    .await;
            }
            return Ok(Gate::Not);
        }
        Ok(Gate::Go(Box::new(d)))
    }

    async fn offer_remote_once(
        &self,
        draft_id: &str,
        channel: ChannelKind,
        at: chrono::DateTime<Utc>,
        origin: Offering<'_>,
        held: &mut Option<Held>,
    ) -> Result<Offered> {
        let Some(ch) = self.alert_settings()?.channels.get(&channel).cloned().filter(decides_in_chat) else {
            return Ok(Offered::Not);
        };
        // The alert, the delivery check and the release of a held row each offer a draft, whichever comes first, and
        // may run at the same moment, in this process or another one on this home. The decision is the database's: the
        // row of the one record is claimed before anything is posted (an insert on its unique slot, or a compare-and-set
        // from the state it is in), and only the claimer posts. If its post fails it finishes the notification itself.
        let store = &self.inner.store;
        let (chat, config) = (self.chat_target(&ch), self.chat_config(&ch));
        let d = match self.offer_gate(draft_id, channel, &ch.when, &ch.quiet, true, at, &chat, &config).await? {
            Gate::Not => return Ok(Offered::Not),
            Gate::Already => {
                self.settle_as_offered(origin, channel, held.take()).await;
                return Ok(Offered::Handled);
            }
            Gate::Go(d) => *d,
        };
        if held.is_none() {
            match self.claim_notification(&d, channel, origin).await? {
                Found::Mine(h) => *held = Some(h),
                Found::Renewal => {}
                Found::Lost => return Ok(Offered::Lost),
                Found::Done => return Ok(Offered::Handled),
                Found::Not => return Ok(Offered::Not),
            }
        }
        let reg = self.policy_now();
        let name = reg.action(&d.action).map_or(d.action.as_str(), |a| a.name.as_str()).to_string();
        let base = self.alert_base();
        let limit = if channel == ChannelKind::Slack { remote::SLACK_LIMIT } else { remote::TELEGRAM_LIMIT };
        // A draft with a live countdown says what silence does and carries a Stop (#75).
        let mut countdown = store.countdown(draft_id).await?.filter(|c| matches!(c.state.as_str(), "awaiting" | "running" | "paused"));
        // Not started: the delay. Counting or paused (a replacement of a message whose Stop ran low): what is left.
        let (delay, left, resumes);
        let stop_gone = countdown.as_ref().is_some_and(|c| c.state == "paused" && c.paused_for.as_deref() == Some("stop_gone"));
        let note = match countdown.as_ref() {
            None => None,
            Some(c) if c.state == "running" => {
                left = left_words(c.due_at.map_or(0, |due| (due - self.now()).num_seconds().max(1)));
                Some(remote::CountdownNote::In(left.as_str()))
            }
            // Paused for want of a Stop: this very message is the Stop, so it counts again from now. No resume time is named.
            Some(c) if stop_gone => {
                left = left_words(crate::send_after::resume_left(c));
                // The connection that reads a press is down: this message is no Stop that works, and must not say it is.
                if self.chat_reads_presses(channel) {
                    Some(remote::CountdownNote::NoStop(left.as_str()))
                } else {
                    Some(remote::CountdownNote::ConnectionDown(left.as_str()))
                }
            }
            // It is not counting now: a message that says it is would promise a send that is not coming. The resume is said
            // relatively (it is read on a phone, in another zone, maybe days from now).
            Some(c) if c.state == "paused" => {
                left = left_words(crate::send_after::resume_left(c));
                let now = self.now();
                let at = self.countdown_unwatched(now).await.and_then(|u| u.until);
                resumes = at.map(|t| away_words((t - now).num_seconds()));
                Some(remote::CountdownNote::Paused { left: left.as_str(), resumes_in: resumes.as_deref() })
            }
            Some(c) => {
                delay = hangar_core::limits::duration_words(c.delay_secs);
                Some(remote::CountdownNote::After(delay.as_str()))
            }
        };
        let mut m = remote::message_with(&d, &name, &base, limit, note);
        // A message that cuts the text off was only partly read: it carries no Stop and no countdown note, and starts
        // nothing; opening the draft in the Inbox (which shows all of it) does.
        if countdown.is_some() && m.truncated {
            countdown = None;
            m = remote::message(&d, &name, &base, limit);
        }
        // The line that teaches the replies (#80), only on a message that is whole and has room.
        let m = hangar_core::reply::with_hint(m, limit);
        let link = format!("{}/#/inbox/{}", base.trim_end_matches('/'), d.id);
        let chat = self.chat_target(&ch);
        let shown = self.draft_seen(&d).await;
        let row = held.as_ref().map(|h| (h.id.as_str(), h.token.as_str()));
        let result = self.post_offer(&ch, channel, &d.id, shown.clone(), chat, &m, m.truncated, countdown.is_some(), &link, row).await;
        match result {
            // Another message holds the buttons' claim: this claimer finishes its own notification (never lost).
            Ok(Posted::Lost) => match held.take() {
                Some(h) => {
                    self.finish_unoffered(h, channel, origin).await;
                    Ok(if matches!(origin, Offering::Release { .. }) { Offered::Lost } else { Offered::Handled })
                }
                None => Ok(Offered::Lost),
            },
            Ok(Posted::Changed) => Ok(Offered::Changed),
            Ok(Posted::Sent) => {
                held.take();
                // The chat accepted an offer that names the delay and carries Stop, as the draft was then: that is what was shown.
                if countdown.is_some() {
                    self.note_delivered(draft_id, channel.as_str(), Some(&shown)).await;
                }
                self.close_if_decided_meanwhile(draft_id).await;
                self.friction_notification(channel.as_str(), AlertKind::Approval.as_str(), Some(&format!("inbox/{}", d.id)), false, false);
                self.audit(
                    "hangar",
                    "remote.offered",
                    format!("draft:{draft_id}"),
                    json!({ "channel": channel, "truncated": m.truncated }),
                )
                .await;
                Ok(Offered::Handled)
            }
            Err(e) => {
                tracing::warn!("could not offer a draft in {channel}: {e}");
                // The claim, if this call held it, is finished here: the notification is this call's to deliver.
                let finished = match held.take() {
                    Some(h) => {
                        self.finish_unoffered(h, channel, origin).await;
                        true
                    }
                    None => false,
                };
                Ok(if finished && matches!(origin, Offering::Alert { .. } | Offering::Check) { Offered::Handled } else { Offered::Not })
            }
        }
    }

    /// Claim the row of the one record this offer is the notification of, as `origin` says (see [`Offering`]).
    async fn claim_notification(&self, d: &Draft, channel: ChannelKind, origin: Offering<'_>) -> Result<Found> {
        use hangar_store::Slot;
        let store = &self.inner.store;
        let token = self.claim_token();
        let me = token.as_str();
        let fresh = |alert_id: &str, kind: AlertKind, automation: Option<String>| Delivery {
            id: hangar_core::model::new_id(),
            alert_id: alert_id.to_string(),
            channel,
            kind,
            state: "offering".into(),
            attempts: 0,
            code: 0,
            at: self.now(),
            next_try: None,
            automation,
        };
        let won = |r: &Delivery| Found::Mine(Held { id: r.id.clone(), token: token.clone(), alert_id: r.alert_id.clone(), was: None });
        match origin {
            Offering::Renewal => {
                // Never beside a first notification that is still being made: its claimer finishes it.
                if let Some(a) = store.approval_alert_of(&d.id).await?
                    && let Some(n) = store.notification(&a.id, channel).await?
                    && matches!(n.delivery.state.as_str(), "offering" | "pending")
                {
                    return Ok(Found::Lost);
                }
                Ok(Found::Renewal)
            }
            Offering::Alert { id, alert, .. } => {
                Ok(match store.open_slot(fresh(id, alert.kind, alert.automation.clone()), me, false).await? {
                    Slot::Won(r) => won(&r),
                    Slot::Taken(n) if n.delivery.state == "offered" => Found::Done,
                    Slot::Taken(_) => Found::Lost,
                })
            }
            Offering::Check => {
                let Some(a) = store.approval_alert_of(&d.id).await? else { return Ok(Found::Not) };
                match store.notification(&a.id, channel).await? {
                    None => Ok(match store.open_slot(fresh(&a.id, a.kind, a.automation.clone()), me, false).await? {
                        Slot::Won(r) => won(&r),
                        Slot::Taken(n) if n.delivery.state == "offered" => Found::Done,
                        Slot::Taken(_) => Found::Lost,
                    }),
                    Some(n) => {
                        let from = n.delivery.state.as_str();
                        // A plain message given with no offer tried is upgraded by this one; one given after a refused post is not
                        // (the owner was told), and neither is a folded one. A held row, or a plain one that failed, is offered.
                        let upgradable = match from {
                            "sent" => n.unoffered,
                            // A dropped row was never told (a snoozed or lapsed one): a draft that waits again is offered.
                            "failed" | "dropped" | "digest" | "low" | "quiet" => true,
                            _ => false,
                        };
                        match from {
                            // Offered, and no live message says so any more (the gate passed): the buttons are made again.
                            "offered" => Ok(Found::Renewal),
                            _ if upgradable => Ok(if store.take(&n.delivery.id, &[from], "offering", me, None).await? {
                                Found::Mine(Held {
                                    id: n.delivery.id.clone(),
                                    token: token.clone(),
                                    alert_id: a.id,
                                    was: Some(from.to_string()),
                                })
                            } else {
                                Found::Lost
                            }),
                            _ => Ok(Found::Lost),
                        }
                    }
                }
            }
            // The row stays the pass's: its token is the pass's, so the pass's lease renewals reach it.
            Offering::Release { row, token: pass } => Ok(if store.take(row, &["digesting"], "offering", pass, Some(pass)).await? {
                Found::Mine(Held { id: row.to_string(), token: pass.to_string(), alert_id: String::new(), was: Some("digesting".into()) })
            } else {
                Found::Lost
            }),
        }
    }

    /// A live offer carries the draft already: the row it belongs to says so (a claimed one, or a released one leaving the
    /// pass's batch), and nothing is delivered.
    async fn settle_as_offered(&self, origin: Offering<'_>, channel: ChannelKind, held: Option<Held>) {
        let store = &self.inner.store;
        if let Some(h) = held {
            warn_if_lost(store.step(&h.id, &h.token, "offering", "offered", true).await, "settle as offered", &h, channel);
            return;
        }
        match origin {
            Offering::Release { row, token } => {
                let h = Held { id: row.to_string(), token: token.to_string(), alert_id: String::new(), was: None };
                warn_if_lost(store.step(row, token, "digesting", "offered", true).await, "settle as offered", &h, channel);
            }
            // The alert's own row (made by whoever claims it) is not made here: a live offer carries the draft, and a later check
            // finds it through the gate before it looks at a row.
            Offering::Alert { .. } | Offering::Check | Offering::Renewal => {}
        }
    }

    /// The claimer could not post: it finishes the notification under its claim. A row made by this claim is delivered as the
    /// plain alert its route says (the alert's own, or the recorded one); a row it took from a state goes back to it, delivering
    /// nothing; a released row stays in the pass's folded message.
    async fn finish_unoffered(&self, h: Held, channel: ChannelKind, origin: Offering<'_>) {
        let store = &self.inner.store;
        match (origin, &h.was) {
            (Offering::Release { .. }, _) => {
                warn_if_lost(store.step(&h.id, &h.token, "offering", "digesting", false).await, "return to the pass", &h, channel);
            }
            (_, Some(_)) => {
                warn_if_lost(store.give_back(&h.id, &h.token, "offering").await, "give back", &h, channel);
            }
            (Offering::Alert { alert, route, .. }, None) => {
                if let Some(ch) = self.alert_settings().ok().and_then(|s| s.channels.get(&channel).cloned()) {
                    self.finish_plain(&h.id, &h.alert_id, "offering", alert, channel, &ch, route, &h.token).await;
                } else {
                    warn_if_lost(store.step(&h.id, &h.token, "offering", "dropped", true).await, "drop", &h, channel);
                }
            }
            (_, None) => self.finish_from_record(&h.id, &h.alert_id, "offering", channel, &h.token).await,
        }
    }

    /// Finish a claimed row from what is recorded of its alert, when no alert is in hand (the delivery check, the sweep):
    /// its plain message by the route the channel gives it now. A channel that is gone, or an alert that was never
    /// recorded, tells this Mac instead, so the owner is not left unaware. `token` is the claim's.
    pub(crate) async fn finish_from_record(&self, row: &str, alert_id: &str, from: &str, channel: ChannelKind, token: &str) {
        let store = &self.inner.store;
        let ch = self.alert_settings().ok().and_then(|s| s.channels.get(&channel).cloned());
        let alert = store.get_alert(alert_id).await.ok().flatten();
        match (ch, alert) {
            (Some(ch), Some(rec)) => {
                let a = Self::alert_of(&rec);
                let route = self.route_for(hangar_core::alerts::urgency(&a, self.now()), &ch.when, &ch.quiet, self.now());
                self.finish_plain(row, alert_id, from, &a, channel, &ch, route, token).await;
            }
            _ => {
                let _ = store.step(row, token, from, "dropped", true).await;
                self.inner
                    .notifier
                    .notify("A draft waits for you", "Open Hangar to decide it: the message that should have told you did not go out.");
            }
        }
    }

    /// A decision that landed while an offer was being posted closed the offers it found, not this
    /// one: an offer of a draft that is no longer waiting is closed at once, like any other.
    pub(crate) async fn close_if_decided_meanwhile(&self, draft_id: &str) {
        let store = &self.inner.store;
        if store.get_draft(draft_id).await.is_ok_and(|d| d.status != DraftStatus::Pending) {
            let via = store.decided_via(draft_id).await.ok().flatten().unwrap_or(Via::Inbox);
            self.close_remote(draft_id, via, "this was decided while it was being offered here. Open Hangar to see it.".into()).await;
        } else if let Ok(Some(s)) = store.active_snooze(&format!("draft:{draft_id}"), self.now()).await {
            // Snoozed while it was being posted: the snooze could not close a message with no id yet, so it does now.
            self.close_for_snooze(draft_id, s.until, None).await;
        }
    }

    /// Forget what a channel delivered: its bot or chat changed, and the new one's update ids start again (#80).
    pub(crate) fn clear_deliveries(&self, channel: ChannelKind) {
        if let Ok(mut recent) = self.inner.chat_state.recent.lock() {
            recent.retain(|k| !k.starts_with(&format!("{channel}:")));
        }
    }

    /// A channel's connection to the chat changed (its bot, chat or tokens): the
    /// open messages could not be answered any more, so they are closed, saying so,
    /// with the credentials they were posted with.
    pub(crate) async fn retire_offers(&self, channel: ChannelKind, was: &Channel) {
        self.clear_deliveries(channel);
        for o in self.inner.store.close_channel_offers(channel).await.unwrap_or_default() {
            self.edit_or_warn(was, channel, &o, "Hangar: this channel changed, so these buttons no longer work. Open Hangar to decide.")
                .await;
        }
    }

    /// Edit a chat message, saying why in the log (never with a token) where it cannot be: a message can be
    /// edited only by the bot that posted it.
    async fn edit_or_warn(&self, ch: &Channel, channel: ChannelKind, o: &Offer, text: &str) {
        if let Err(e) = self.chat_edit(ch, o, text).await {
            tracing::warn!("could not edit an offer's message in {channel}: {e}");
        }
    }

    /// Whether an offer of this draft that its buttons can still answer is open in a chat set up as it is now.
    pub(crate) async fn has_live_offer(&self, draft_id: &str) -> bool {
        let Ok(offers) = self.inner.store.offers_for(draft_id).await else { return false };
        // Only an offer that carries a Stop counts: a message that cut the text off has none.
        let Ok(with_stop) = self.inner.store.offers_with_stop(draft_id).await else { return false };
        let Ok(settings) = self.alert_settings() else { return false };
        let now = self.now();
        offers.iter().any(|o| {
            with_stop.contains(&o.id)
                && settings
                    .channels
                    .get(&o.channel)
                    .is_some_and(|ch| o.is_live(o.channel, &self.chat_target(ch), &self.chat_config(ch), now))
                && !o.message_ref.is_empty()
        })
    }

    /// A decision was undone: the messages that said it was decided say it was
    /// undone and that the draft waits again, and it is no longer "decided" anywhere.
    pub(crate) async fn undone_remote(&self, draft_id: &str) {
        let Ok(was) = self.inner.store.clear_decided(draft_id).await else { return };
        if was.is_empty() {
            return;
        }
        self.inner.bus.publish("draft", Some(draft_id));
        // The edit goes out in a task of its own (an undo or a start-up never waits on the network), after
        // the "approved" edit of the same draft and never before it.
        self.spawn_edits(draft_id, was, "Hangar: undone in Hangar; the draft waits for you in the Inbox. These buttons stay used.".into());
    }

    /// A draft's delivery has been checked (a reply Hangar reads before it can be
    /// decided): offer it now in every chat set up to carry approvals, unless it
    /// already is. Before that it was not offered, so the plain alert went: this offer upgrades that
    /// notification (one record, [`Offering::Check`]).
    pub async fn offer_checked(&self, draft_id: &str) {
        self.offer_in_chats(draft_id, Offering::Check).await;
    }

    /// A fresh message for a draft that waits again (a countdown was stopped): its earlier messages were closed, so the
    /// buttons are made anew; no first notification is in question ([`Offering::Renewal`]).
    pub async fn offer_fresh(&self, draft_id: &str) {
        self.offer_in_chats(draft_id, Offering::Renewal).await;
    }

    async fn offer_in_chats(&self, draft_id: &str, how: Offering<'_>) {
        for (channel, ch) in self.interactive_channels() {
            if ch.kinds.contains(&AlertKind::Approval) {
                let _ = self.offer_remote(draft_id, channel, self.now(), how).await;
            }
        }
        // The desktop notification too, when the owner turned buttons on there (#72).
        let _ = self.offer_desktop(draft_id, self.now()).await;
    }

    /// A fingerprint of the bot and chat a channel is set up with, kept on each offer made under it: a changed
    /// bot with the same chat makes the old offers' buttons unanswerable, and they must not pass for live. A
    /// hash, never the token.
    fn chat_config(&self, ch: &Channel) -> String {
        let identity = match (&ch.secret, &ch.interactive) {
            (Secret::Telegram { token, chat }, _) => format!("telegram|{token}|{chat}"),
            (_, Some(Interactive::Slack { bot_token, channel, .. })) => format!("slack|{bot_token}|{channel}"),
            _ => String::new(),
        };
        remote::token_key(&identity)
    }

    /// The chat or channel an offer goes to.
    fn chat_target(&self, ch: &Channel) -> String {
        match (&ch.secret, &ch.interactive) {
            (Secret::Telegram { chat, .. }, _) => chat.clone(),
            (_, Some(Interactive::Slack { channel, .. })) => channel.clone(),
            _ => String::new(),
        }
    }

    /// Claim the one open offer of this draft in this channel (a unique index; `Ok(None)` when another
    /// caller holds it, and nothing is posted), post it, and keep the message's reference. A post that
    /// fails releases the claim, so another try can be made; a process that dies between the two leaves
    /// a claim without a message, which is retired after `CLAIM_GRACE_MINUTES`.
    #[allow(clippy::too_many_arguments)]
    async fn post_offer(
        &self,
        ch: &Channel,
        channel: ChannelKind,
        draft_id: &str,
        hash: String,
        chat: String,
        m: &remote::Message,
        no_approve: bool,
        stoppable: bool,
        link: &str,
        row: Option<(&str, &str)>,
    ) -> std::result::Result<Posted, String> {
        let now = self.now();
        // An offer that can no longer be answered would hold the claim: close it first, saying so.
        let config = self.chat_config(ch);
        let stale = self.inner.store.retire_stale_offers(draft_id, channel, &chat, &config, now).await.map_err(|e| e.to_string())?;
        for o in &stale {
            self.edit_or_warn(ch, channel, o, "Hangar: these buttons expired. Open Hangar to decide.").await;
        }
        let (approve, reject, stop) = (remote::new_token(), remote::new_token(), remote::new_token());
        let offer = Offer {
            id: hangar_core::model::new_id(),
            draft_id: draft_id.to_string(),
            channel,
            text_hash: hash,
            chat,
            message_ref: String::new(),
            created_at: now,
            expires_at: now + chrono::Duration::hours(remote::TOKEN_HOURS),
            state: "open".into(),
            decided_via: None,
            config,
            retiring: false,
        };
        let mut tokens = vec![(remote::token_key(&approve), Verb::Approve), (remote::token_key(&reject), Verb::Reject)];
        if stoppable {
            tokens.push((remote::token_key(&stop), Verb::Stop));
        }
        if !self.inner.store.add_offer(offer.clone(), tokens).await.map_err(|e| e.to_string())? {
            return Ok(Posted::Lost);
        }
        // The row names the offer before anything is posted, so a sweeper that takes the row over closes it too.
        if let Some((r, token)) = row {
            let _ = self.inner.store.bind_offer(r, token, &offer.id).await;
        }
        let a = remote::callback_data(Verb::Approve, &approve);
        let r = remote::callback_data(Verb::Reject, &reject);
        let s = remote::callback_data(Verb::Stop, &stop);
        match self.chat_send(ch, m, (!no_approve).then_some(a.as_str()), &r, stoppable.then_some(s.as_str()), link).await {
            Ok(reference) => {
                let _ = self.inner.store.set_offer_message(&offer.id, &reference).await;
                // The channel may have been set up differently while this was posted (a new bot, the same chat): the
                // message went out through the bot this call holds, and only that bot can still edit it. Retire it
                // here, with those credentials, and hand back so a fresh offer is made under the new ones.
                let now_config = self.alert_settings().ok().and_then(|s| s.channels.get(&channel).map(|c| self.chat_config(c)));
                if now_config.as_deref() != Some(offer.config.as_str()) {
                    // Close it first, so its buttons are dead before the edit's network call; a press that got in
                    // first decided the draft and wrote its own text, which this edit must not overwrite.
                    if self.inner.store.finish_offer(&offer.id).await.unwrap_or(false) {
                        let posted = Offer { message_ref: reference, ..offer.clone() };
                        self.edit_or_warn(
                            ch,
                            channel,
                            &posted,
                            "Hangar: this channel changed, so these buttons no longer work. Open Hangar to decide.",
                        )
                        .await;
                    }
                    return Ok(Posted::Changed);
                }
                // Posted, and still the channel's own: the message is the notification.
                if let Some((r, token)) = row
                    && !self.inner.store.offered(r, token, &reference).await.unwrap_or(false)
                {
                    tracing::warn!(
                        "an offer for row {r} in {channel} was posted but its claim was lost: the row was settled by another path"
                    );
                }
                Ok(Posted::Sent)
            }
            Err(e) => {
                let _ = self.inner.store.drop_offer(&offer.id).await;
                Err(e)
            }
        }
    }

    // ---- a press ---------------------------------------------------------------------

    /// Whether a refusal from this presser is written to the audit log now:
    /// the first one, and then (after a minute) one that says how many were
    /// left out, so a stranger pressing in a loop cannot fill the log.
    /// Returns how many were left out before it.
    pub fn refusal_to_audit(&self, key: &str, now: crate::Mono) -> Option<u32> {
        let mut t = self.inner.chat_state.refusals.lock().ok()?;
        if t.len() >= REFUSAL_TABLE && !t.contains_key(key) {
            t.clear();
        }
        match t.get_mut(key) {
            None => {
                t.insert(key.to_string(), (now, 0));
                Some(0)
            }
            Some((at, left_out)) if now.since(*at) >= REFUSAL_WINDOW => {
                let n = *left_out;
                *at = now;
                *left_out = 0;
                Some(n)
            }
            Some((_, left_out)) => {
                *left_out += 1;
                None
            }
        }
    }

    pub(crate) async fn refuse_press(&self, p: &Press, why: &str, text: &str) -> Outcome {
        // Only what a stranger (or a stale listener) can repeat without limit is coalesced; the owner's
        // own refusals (a used button, an expired one) each say something about a draft.
        let key = format!("{}:{why}:{}", p.channel, plain(&p.from));
        let coalesced = matches!(why, "not_owner" | "off");
        let now = self.inner.clock.mono();
        if let Some(left_out) = if coalesced { self.refusal_to_audit(&key, now) } else { Some(0) } {
            let mut detail = json!({ "channel": p.channel, "why": why, "from": plain(&p.from) });
            if left_out > 0 {
                detail["left_out"] = json!(left_out);
            }
            self.audit("hangar", "remote.refused", format!("alerts:{}", p.channel), detail).await;
        }
        refused(text)
    }
}

/// How far off something is, rounded down: minutes under an hour, hours under a day, then days (`3 min`, `9 h`, `3 days`).
fn away_words(secs: i64) -> String {
    // Rounded down (a message must not promise more time than there is); only a time under a minute is rounded up.
    let secs = secs.max(60);
    if secs >= 86_400 {
        let days = secs / 86_400;
        format!("{days} day{}", if days == 1 { "" } else { "s" })
    } else if secs >= 3600 {
        format!("{} h", secs / 3600)
    } else {
        format!("{} min", secs / 60)
    }
}

/// A time left in words for a chat message: whole minutes up to an hour, then hours and the minutes beyond them.
fn left_words(secs: i64) -> String {
    let minutes = (secs.max(1) + 59) / 60;
    let (h, m) = (minutes / 60, minutes % 60);
    match (h, m) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

impl Engine {
    /// A button was pressed in a chat. Checked in this order, each step before
    /// the next can have any effect: the channel is set up; the presser is the
    /// owner and the chat is the one offered in; the token is Hangar's, unused
    /// and in time; the draft is still waiting, unchanged and still allowed
    /// in a chat; then the same gate as the Inbox.
    pub async fn remote_press(&self, p: Press) -> Outcome {
        let Some(via) = Via::of(p.channel) else { return refused("This channel cannot decide drafts.") };
        let Some(ch) = self.alert_settings().ok().and_then(|s| s.channels.get(&p.channel).cloned()) else {
            return self.refuse_press(&p, "off", "Deciding from here is turned off.").await;
        };
        let Some(cfg) = ch.interactive.clone().filter(|i| !i.in_shared_channel()) else {
            return self.refuse_press(&p, "off", "Deciding from here is turned off.").await;
        };
        // Who: the owner's own account, before any token is looked at.
        if p.from != cfg.owner() {
            return self.refuse_press(&p, "not_owner", "Only the owner can decide here.").await;
        }
        if p.chat != self.chat_target(&ch) {
            return self.refuse_press(&p, "wrong_chat", "This is not the chat Hangar offered it in.").await;
        }
        if let Ok(mut s) = self.inner.chat_state.status.lock()
            && let Some(st) = s.get_mut(&p.channel)
        {
            st.last_press = Some(self.now());
        }
        self.press_offer(&p, via, Some(&ch)).await
    }

    /// The part of a press every way of deciding shares (a chat's, the desktop notification's), once the
    /// presser has been checked: the token is Hangar's, unused and in time; the draft is still waiting,
    /// unchanged and still allowed outside the Inbox; then the same gate as the Inbox. `ch` is the chat that
    /// carried it (its message is edited to say what came of it); the desktop notification has none.
    pub(crate) async fn press_offer(&self, p: &Press, via: Via, ch: Option<&Channel>) -> Outcome {
        let Some((_, token)) = remote::parse_callback(&p.data) else {
            return self.refuse_press(p, "bad_button", "Hangar does not know this button.").await;
        };
        let used = match self.inner.store.use_token(&remote::token_key(token), self.now()).await {
            Ok(u) => u,
            Err(e) => {
                tracing::warn!("a button could not be checked: {e}");
                return refused("Hangar could not check this button; use the Inbox.");
            }
        };
        let (offer, verb) = match used {
            TokenUse::Consumed(o, v) => (*o, v),
            TokenUse::Used => {
                return self.refuse_press(p, "used", "Already decided: this button was used or the draft was decided elsewhere.").await;
            }
            TokenUse::Expired => return self.refuse_press(p, "expired", "This button expired. Open Hangar to decide.").await,
            TokenUse::Unknown => return self.refuse_press(p, "unknown", "Hangar does not know this button.").await,
        };
        if offer.channel != p.channel || offer.chat != p.chat {
            return self.refuse_press(p, "wrong_offer", "This button belongs to another chat.").await;
        }
        // A test offer exists only in a chat.
        if let (Some(ch), true) = (ch, offer.draft_id.starts_with("test-")) {
            return self.test_pressed(ch, &offer).await;
        }
        let id = offer.draft_id.clone();
        let store = &self.inner.store;
        let Ok(d) = store.get_draft(&id).await else {
            return self.stop_offer(ch, &offer, "That draft no longer exists.").await;
        };
        if d.status != DraftStatus::Pending {
            let text = format!("Already decided: it is {} now.", d.status);
            return self.stop_offer(ch, &offer, &text).await;
        }
        // Stop (#75) decides nothing: it only keeps a draft waiting, so it asks neither for the text hash nor for the
        // checks that keep a decision out of a chat.
        if verb == Verb::Stop {
            return match self.stop_countdown(&id).await {
                Ok(_) => Outcome { ok: true, text: "Stopped. It waits for you in Hangar.".to_string() },
                Err(EngineError::Conflict(m)) | Err(EngineError::Invalid(m)) => {
                    self.stop_offer(ch, &offer, &cut(&format!("Not stopped: {m}"), 180)).await
                }
                Err(_) => self.stop_offer(ch, &offer, "Not stopped: Hangar could not record it. Use the Inbox.").await,
            };
        }
        if self.draft_seen(&d).await != offer.text_hash {
            self.audit("me", "remote.refused", format!("draft:{id}"), json!({ "channel": p.channel, "why": "changed" })).await;
            return self.stop_offer(ch, &offer, "This draft changed after it was shown. Nothing was decided; open it in Hangar.").await;
        }
        if let Some(why) = self.remote_refusal(&d).await {
            self.audit("me", "remote.refused", format!("draft:{id}"), json!({ "channel": p.channel, "why": why.reason() })).await;
            let text = format!("Not decided here: {} Open it in Hangar.", why.reason());
            return self.stop_offer(ch, &offer, &text).await;
        }
        let origin = Origin { via, expect: Some(offer.text_hash.clone()) };
        let decided = match verb {
            Verb::Approve => {
                let draft_only = matches!(self.policy_now().action(&d.action).map(|a| &a.kind), Some(ActionKind::Agent { send: None, .. }));
                let mode = if draft_only { Deliver::Draft } else { Deliver::Send };
                self.decide_draft_via(&id, DraftEdit::default(), mode, origin).await
            }
            Verb::Reject => self.reject_draft_via(&id, None, origin).await,
            Verb::Stop => Err(EngineError::Invalid("stopping a countdown is not a decision".into())),
        };
        match decided {
            Ok(done) => {
                // `decide`/`reject` closed every open message, this one included.
                let text =
                    if verb == Verb::Approve { format!("Approved.{}", approved_note(&done, self.now())) } else { "Rejected.".to_string() };
                Outcome { ok: true, text }
            }
            Err(EngineError::Conflict(m)) | Err(EngineError::Invalid(m)) => {
                let text = format!("Not decided: {m}");
                self.stop_offer(ch, &offer, &cut(&text, 180)).await
            }
            Err(_) => self.stop_offer(ch, &offer, "Not decided: Hangar could not record it. Use the Inbox.").await,
        }
    }
}

impl<S: crate::Scope> Engine<S> {
    /// End an offer without a decision: its message says why.
    async fn stop_offer(&self, ch: Option<&Channel>, offer: &Offer, text: &str) -> Outcome {
        self.stop_offer_linked(ch, offer, text, None).await
    }

    /// [`Self::stop_offer`], ending with Hangar's own `link` to the draft: kept live in the edit, as in the answer.
    pub(crate) async fn stop_offer_linked(&self, ch: Option<&Channel>, offer: &Offer, text: &str, link: Option<&str>) -> Outcome {
        let _ = self.inner.store.finish_offer(&offer.id).await;
        match ch {
            Some(ch) => {
                let _ = self.chat_edit_linked(ch, offer, &format!("Hangar: {text}"), link).await;
            }
            // The desktop notification is taken away; the reason is told in a notification of its own.
            None => self.close_desktop(offer).await,
        }
        match link {
            Some(l) => refused(&format!("{text}\n\nOpen in Hangar: {l}")),
            None => refused(text),
        }
    }

    async fn test_pressed(&self, ch: &Channel, offer: &Offer) -> Outcome {
        let _ = self.inner.store.finish_offer(&offer.id).await;
        let text = "Test: your press reached Hangar from the right account. Nothing was decided.";
        let _ = self.chat_edit(ch, offer, &format!("Hangar: {text}")).await;
        self.audit("me", "alert.remote.test", format!("alerts:{}", offer.channel), json!({ "pressed": true })).await;
        self.inner.bus.publish("alert", None);
        Outcome { ok: true, text: text.to_string() }
    }

    // ---- a decision elsewhere closes the chat messages ---------------------------------

    /// A draft was decided (in `via`): every open message of it says so.
    /// Where it was decided is recorded now (so an undo straight after always sees it); only the
    /// network edits are sent in the background, in order ([`Self::spawn_edits`]).
    pub(crate) async fn close_remote(&self, draft_id: &str, via: Via, text: String) {
        self.close_remote_by(draft_id, via, None, text).await;
    }

    /// [`Self::close_remote`], writing how it was decided (`reply`) in the same statement as where.
    pub(crate) async fn close_remote_by(&self, draft_id: &str, via: Via, by: Option<&str>, text: String) {
        let Ok(open) = self.inner.store.close_offers_by(draft_id, via, by).await else { return };
        self.spawn_edits(draft_id, open, format!("Hangar: {text}"));
    }

    /// Edit these offers' messages to say `text`, in a task of its own, after any earlier edit of
    /// the same draft has finished and never after a later one: edits of a draft are numbered as
    /// they are queued, run one at a time, and one that a later edit already overtook is dropped.
    pub(crate) fn spawn_edits(&self, draft_id: &str, offers: Vec<Offer>, text: String) {
        if offers.is_empty() {
            return;
        }
        let seq = self.inner.chat_state.edit_seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let Some(lock) = lock_for(&self.inner.chat_state.edit_locks, draft_id) else { return };
        let e = self.clone();
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move {
                let mut last = lock.lock().await;
                if last.is_some_and(|l| l > seq) {
                    return;
                }
                *last = Some(seq);
                let settings = e.alert_settings().ok();
                for o in offers {
                    // The desktop notification is taken away, not edited.
                    if o.channel == ChannelKind::Desktop {
                        e.close_desktop(&o).await;
                    } else if let Some(ch) = settings.as_ref().and_then(|s| s.channels.get(&o.channel))
                        && let Err(err) = e.chat_edit(ch, &o, &text).await
                    {
                        tracing::warn!("could not update a message in {}: {err}", o.channel);
                    }
                }
            });
        }
    }

    /// A draft was replaced by a newer one: its messages say so and stop.
    pub(crate) async fn close_replaced(&self, draft_id: &str) {
        let Ok(open) = self.inner.store.close_offers(draft_id, Via::Inbox).await else { return };
        self.spawn_edits(draft_id, open, "Hangar: replaced by a newer draft. Open Hangar for it.".into());
    }

    /// Expired buttons say so (nothing is decided by the expiry), and old
    /// offers are forgotten. Run from the scheduler's tick.
    pub async fn remote_upkeep(&self) {
        let now = self.now();
        self.replace_expiring_stops(now).await;
        if let Ok(expired) = self.inner.store.expire_offers(now).await {
            let settings = self.alert_settings().ok();
            for o in expired {
                // A desktop notification never carries a Stop (#72), so nothing of a countdown depends on it: it is
                // taken away.
                if o.channel == ChannelKind::Desktop {
                    self.close_desktop(&o).await;
                    continue;
                }
                // A draft whose countdown is still live must not be left with a Stop that has gone dead (#75): its
                // message is replaced by a fresh one, with a new Stop.
                let live = matches!(
                    self.inner.store.countdown(&o.draft_id).await,
                    Ok(Some(c)) if matches!(c.state.as_str(), "awaiting" | "running" | "paused")
                );
                if let Some(ch) = settings.as_ref().and_then(|s| s.channels.get(&o.channel)) {
                    let text = if live {
                        "Hangar: these buttons expired; a fresh message follows."
                    } else {
                        "Hangar: these buttons expired. Open Hangar to decide."
                    };
                    let _ = self.chat_edit(ch, &o, text).await;
                }
                if live {
                    let _ = self.offer_remote(&o.draft_id, o.channel, now, Offering::Renewal).await;
                }
            }
        }
        self.desktop_upkeep().await;
        self.sweep_claims(now).await;
        let _ = self.inner.store.prune_offers(now - chrono::Duration::days(KEEP_OFFERS_DAYS)).await;
    }

    /// An offer whose draft has a live countdown is replaced before its buttons run out, so its Stop is never dead while
    /// the countdown counts (a delay can be a day, as long as an offer lasts): the old message says so and a fresh one is
    /// posted. When no fresh one can be (quiet hours, a failing chat), the countdown pauses by itself until a Stop is live.
    async fn replace_expiring_stops(&self, now: chrono::DateTime<Utc>) {
        let tick = i64::try_from(self.registry().settings.tick_secs).unwrap_or(15);
        let margin = chrono::Duration::minutes(10).max(chrono::Duration::seconds(tick * 4));
        let Ok(expiring) = self.inner.store.open_offers_expiring(now + margin).await else { return };
        for o in expiring {
            // A desktop notification has no Stop to go dead (#72); it is taken away when it expires.
            let live = matches!(
                self.inner.store.countdown(&o.draft_id).await,
                Ok(Some(c)) if matches!(c.state.as_str(), "awaiting" | "running" | "paused")
            );
            if !live {
                continue;
            }
            // The old message keeps answering while the fresh one is posted beside it (it only gives up the claim), and
            // is finished only once the fresh one is there. A post that failed (a failing chat, quiet hours) leaves the
            // old one as it is, so its Stop works until it really expires; the next upkeep tries again.
            if !self.inner.store.retire_offer_for_replacement(&o.id).await.unwrap_or(false) {
                continue;
            }
            let posted = matches!(self.offer_remote(&o.draft_id, o.channel, now, Offering::Renewal).await, Ok(Offered::Handled));
            if posted
                && self.inner.store.finish_offer(&o.id).await.unwrap_or(false)
                && let Some(ch) = self.alert_settings().ok().and_then(|s| s.channels.get(&o.channel).cloned())
            {
                let _ = self.chat_edit(&ch, &o, "Hangar: these buttons are about to expire; a fresh message follows.").await;
            }
        }
    }

    /// Finish what a holder that died left claimed in the one record: every claim past its lease is taken over by a
    /// compare-and-set on who held it and since when (one sweeper wins a row, in whichever process). A plain send is sent
    /// again, an offer that was never posted is finished (its offer closed, then its plain message by the route it has now, or
    /// the row given back to the state it was claimed from), a summary claimed and never settled waits again, and a recap or
    /// a "you are back" message claimed and never settled is due again.
    ///
    /// A claim that is taken is always finished somewhere. The channel is read from the settings whether or not it still
    /// carries decisions, so a chat turned back to plain alerts still gets its plain alert; for a channel that is gone, or an
    /// alert that was never recorded, this Mac is told instead.
    pub(crate) async fn sweep_claims(&self, now: chrono::DateTime<Utc>) {
        let store = &self.inner.store;
        let cutoff = hangar_store::Store::lease_cutoff(now);
        let token = self.claim_token();
        for n in store.take_stale(&["offering"], cutoff, &token, None).await.unwrap_or_default() {
            self.finish_abandoned_offer(n, &token).await;
        }
        self.resend_pending(cutoff, None).await;
        // The buttons of a fresh message whose poster died hold the draft's claim for nothing. It owes no notification (the
        // first one was told), but a draft that still waits is offered again, so it is not left without live buttons.
        for o in store.close_unposted_offers(cutoff).await.unwrap_or_default() {
            if o.channel != ChannelKind::Desktop && !self.draft_settled(&o.draft_id).await {
                let _ = self.offer_remote(&o.draft_id, o.channel, now, Offering::Renewal).await;
            }
        }
        let _ = store.reset_stale_digesting(cutoff).await;
        let _ = store.reset_stale_recaps(cutoff).await;
        let _ = store.reset_stale_away_back(cutoff).await;
    }

    /// The holder of an `offering` row died before it posted (or before it finished): this sweeper owns the row now, under
    /// `token`.
    async fn finish_abandoned_offer(&self, n: hangar_store::Notification, token: &str) {
        let store = &self.inner.store;
        let me = token;
        let row = &n.delivery;
        // Its buttons were never posted: closed, so they hold nothing and their tokens die.
        if let Some(offer) = &n.offer_id {
            let _ = store.finish_offer(offer).await;
        }
        let alert = store.get_alert(&row.alert_id).await.ok().flatten();
        let draft = alert
            .as_ref()
            .and_then(|a| a.link.as_deref())
            .and_then(|l| l.strip_prefix("inbox/"))
            .or_else(|| row.alert_id.strip_prefix("draft:"))
            .map(str::to_string);
        let waiting = match &draft {
            Some(d) => !self.draft_settled(d).await,
            None => false,
        };
        if !waiting {
            // Decided meanwhile (or no draft at all): nothing is waiting for the owner.
            let _ = store.step(&row.id, me, "offering", "dropped", true).await;
        } else if n.was.is_some() {
            let _ = store.give_back(&row.id, me, "offering").await;
        } else {
            self.finish_from_record(&row.id, &row.alert_id, "offering", row.channel, me).await;
        }
    }

    pub(crate) fn spawn_remote_upkeep(&self) {
        // Always: a claim left by a dead holder is finished whether or not a channel still carries decisions.
        let e = self.clone();
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move { e.remote_upkeep().await });
        }
    }

    // ---- setting it up -----------------------------------------------------------------

    /// Turn on deciding from `channel`'s chat for the owner `owner`. For Slack
    /// the tokens and channel are kept when `None`. A draft waiting is an
    /// `approval` alert, so that kind is routed to the channel.
    pub async fn set_alert_interactive(
        &self,
        channel: ChannelKind,
        owner: String,
        bot_token: Option<String>,
        app_token: Option<String>,
        slack_channel: Option<String>,
    ) -> Result<()> {
        let _one = self.inner.edits.lock().await;
        let mut s = self.alert_settings()?;
        let ch = s.channels.get_mut(&channel).ok_or_else(|| EngineError::Invalid(format!("set up {channel} first")))?;
        let was = ch.clone();
        let old = ch.interactive.clone();
        let cfg = match (&ch.secret, channel) {
            (Secret::Telegram { chat, .. }, ChannelKind::Telegram) => {
                // A named channel has members the owner does not control; a number is a chat.
                if !telegram_chat_ok(chat) {
                    return Err(EngineError::Invalid(
                        "approving from Telegram needs a private chat with the bot: set the channel's chat id to your own chat (a positive number)".into(),
                    ));
                }
                // Every offer carries the draft's full text into this chat: it must be the owner's own,
                // which for a private chat with the bot is the owner's user id.
                Interactive::Telegram { owner: owner.clone() }.validate().map_err(EngineError::Invalid)?;
                if *chat != owner {
                    return Err(EngineError::Invalid(
                        "the draft's text is posted into the channel's chat, so it must be yours: the chat id and your Telegram user id must be the same number (a private chat with the bot has your id)".into(),
                    ));
                }
                Interactive::Telegram { owner }
            }
            (_, ChannelKind::Slack) => {
                let (ob, oa, oc) = match old {
                    Some(Interactive::Slack { bot_token, app_token, channel, .. }) => (Some(bot_token), Some(app_token), Some(channel)),
                    _ => (None, None, None),
                };
                Interactive::Slack {
                    owner,
                    bot_token: bot_token.or(ob).unwrap_or_default(),
                    app_token: app_token.or(oa).unwrap_or_default(),
                    channel: slack_channel.or(oc).unwrap_or_default(),
                }
            }
            _ => return Err(EngineError::Invalid(format!("{channel} cannot carry decisions; Telegram and Slack can"))),
        };
        cfg.validate().map_err(EngineError::Invalid)?;
        let owner_id = cfg.owner().to_string();
        ch.interactive = Some(cfg);
        if !ch.kinds.contains(&AlertKind::Approval) {
            ch.kinds.push(AlertKind::Approval);
            ch.kinds.sort_by_key(|k| k.as_str());
        }
        self.save_alert_settings(&s)?;
        // A different owner, bot or channel: what was offered cannot be answered any more.
        if was.interactive.is_some() && was.interactive != s.channels[&channel].interactive {
            self.retire_offers(channel, &was).await;
        }
        self.audit("me", "alert.channel.interactive", format!("alerts:{channel}"), json!({ "enabled": true, "owner": owner_id })).await;
        self.inner.chat_state.wake.notify_one();
        self.inner.bus.publish("alert", None);
        Ok(())
    }

    /// Turn it off again: open messages say so and their buttons are dead.
    pub async fn remove_alert_interactive(&self, channel: ChannelKind) -> Result<()> {
        let _one = self.inner.edits.lock().await;
        let mut s = self.alert_settings()?;
        let ch = s.channels.get_mut(&channel).ok_or_else(|| EngineError::NotFound(format!("{channel} is not set up")))?;
        let was = ch.clone();
        if ch.interactive.take().is_none() {
            return Err(EngineError::NotFound(format!("approving from {channel} is not on")));
        }
        self.save_alert_settings(&s)?;
        // Edited with the credentials just taken out of the settings.
        for o in self.inner.store.close_channel_offers(channel).await.unwrap_or_default() {
            let _ = self.chat_edit(&was, &o, "Hangar: approving from here was turned off. Open Hangar to decide.").await;
        }
        self.audit("me", "alert.channel.interactive", format!("alerts:{channel}"), json!({ "enabled": false })).await;
        self.inner.chat_state.wake.notify_one();
        self.inner.bus.publish("alert", None);
        Ok(())
    }

    /// Post a test offer: pressing Approve checks the chat reaches Hangar from
    /// the owner's account. Nothing is decided.
    pub async fn test_alert_interactive(&self, channel: ChannelKind) -> Result<()> {
        let ch = self
            .alert_settings()?
            .channels
            .get(&channel)
            .cloned()
            .filter(decides_in_chat)
            .ok_or_else(|| EngineError::NotFound(format!("approving from {channel} is not on")))?;
        let id = format!("test-{}", hangar_core::model::new_id());
        let m = remote::Message {
            text: "Hangar: a test offer. Press Approve to check that this chat reaches Hangar from your account. Nothing is decided."
                .into(),
            truncated: false,
        };
        let link = format!("{}/#/alerts", self.alert_base().trim_end_matches('/'));
        let sent = self.post_offer(&ch, channel, &id, String::new(), self.chat_target(&ch), &m, false, false, &link, None).await;
        self.audit("me", "alert.remote.test", format!("alerts:{channel}"), json!({ "sent": sent.is_ok() })).await;
        sent.map(|_| ()).map_err(|e| EngineError::Conflict(format!("the test offer was not posted: {e}")))
    }

    /// The connection's status, for the page.
    pub fn chat_status(&self, channel: ChannelKind) -> Option<ListenerStatus> {
        self.inner.chat_state.status.lock().ok().and_then(|s| s.get(&channel).cloned())
    }

    pub(crate) fn interactive_view(&self, channel: ChannelKind, c: Option<&Channel>) -> Option<InteractiveView> {
        // A setting that carries nothing (a shared Slack channel) shows as off, as it is.
        let i = c.filter(|c| decides_in_chat(c))?.interactive.as_ref()?;
        let replies_setup = match i {
            Interactive::Slack { .. } => Some(hangar_core::reply::slack_setup()),
            Interactive::Telegram { .. } => None,
        };
        Some(InteractiveView { masked: i.masked(), status: self.chat_status(channel), replies_setup })
    }

    // ---- the connections --------------------------------------------------------------

    /// One countdown pass now, as the scheduler's tick makes (and not while everything is paused, as it does not): what a
    /// chat that has just begun listening lets start or resume. The store decides each row once, so a pass beside the
    /// scheduler's is safe.
    fn countdowns_on_listening(&self) {
        let e = self.clone();
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move {
                if !e.inner.store.paused_all().await.unwrap_or(false) {
                    e.pass_countdowns().await;
                }
            });
        }
    }

    fn set_status(&self, channel: ChannelKind, state: &'static str, error: Option<String>, retry: Option<Duration>) {
        if let Ok(mut s) = self.inner.chat_state.status.lock() {
            let keep = s.get(&channel).and_then(|o| o.last_press);
            let keep_reply = s.get(&channel).and_then(|o| o.last_reply);
            let keep_owner_reply = s.get(&channel).and_then(|o| o.last_owner_reply);
            // Only a connection that works moves it: `listening` is set on a good poll or on Slack's hello.
            let (last_ok, last_ok_mono) = if state == "listening" {
                (Some(self.now()), Some(self.inner.clock.mono()))
            } else {
                (s.get(&channel).and_then(|o| o.last_ok), s.get(&channel).and_then(|o| o.last_ok_mono))
            };
            let since = match s.get(&channel) {
                Some(o) if o.state == state => o.since,
                _ => self.now(),
            };
            // A connection that has just begun to read presses: countdowns offered there while it was not (before its
            // first poll, or while it was down) can count now, not a scheduler tick later (#88 low).
            let came_up = state == "listening" && s.get(&channel).is_none_or(|o| o.state != "listening");
            s.insert(
                channel,
                ListenerStatus {
                    state,
                    since,
                    error,
                    retry_secs: retry.map(|d| d.as_secs()),
                    last_press: keep,
                    last_reply: keep_reply,
                    last_owner_reply: keep_owner_reply,
                    last_ok,
                    last_ok_mono,
                },
            );
            drop(s);
            self.inner.bus.publish("alert", None);
            if came_up {
                self.countdowns_on_listening();
            }
        }
    }
}

impl Engine {
    /// Start the connections of every channel set up to decide, and keep them
    /// in step with the settings, until Hangar stops. Called once by `serve`.
    pub fn spawn_chat(&self) {
        if self.inner.chat_state.started.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        self.spawn_desktop();
        let e = self.clone();
        tokio::spawn(async move {
            while !e.inner.stopping.load(std::sync::atomic::Ordering::SeqCst) {
                e.chat_reconcile();
                tokio::select! {
                    _ = e.inner.chat_state.wake.notified() => {}
                    _ = e.inner.clock.sleep(Duration::from_secs(5)) => {}
                }
            }
            e.chat_reconcile_stop();
        });
    }
}

impl<S: crate::Scope> Engine<S> {
    fn chat_reconcile_stop(&self) {
        if let Ok(mut r) = self.inner.chat_state.running.lock() {
            for (_, (_, c)) in r.drain() {
                c.cancel();
            }
        }
    }
}

impl Engine {
    /// Start, replace or stop a connection per channel to match the settings.
    pub(crate) fn chat_reconcile(&self) {
        let want: HashMap<ChannelKind, Channel> = self.interactive_channels().into_iter().collect();
        let Ok(mut running) = self.inner.chat_state.running.lock() else { return };
        for (k, (_, cancel)) in running.iter() {
            if !want.contains_key(k) {
                cancel.cancel();
            }
        }
        running.retain(|k, _| want.contains_key(k));
        if let Ok(mut s) = self.inner.chat_state.status.lock() {
            s.retain(|k, _| want.contains_key(k));
        }
        for (channel, ch) in want {
            let print = remote::token_key(&serde_json::to_string(&(&ch.secret, &ch.interactive)).unwrap_or_default());
            if running.get(&channel).is_some_and(|(p, c)| *p == print && !c.is_cancelled()) {
                continue;
            }
            // Its bot or chat changed: what its predecessor delivered says nothing about what this one will (update ids start again).
            self.clear_deliveries(channel);
            if let Some((_, old)) = running.remove(&channel) {
                old.cancel();
            }
            let cancel = CancellationToken::new();
            running.insert(channel, (print, cancel.clone()));
            let e = self.clone();
            tokio::spawn(async move { e.listen(channel, ch, cancel).await });
        }
    }

    /// One channel's connection, for as long as it is wanted: sessions one
    /// after another, a failed one waiting with backoff.
    async fn listen(&self, channel: ChannelKind, ch: Channel, cancel: CancellationToken) {
        let kit = self.inner.chat.clone();
        let mut wait = kit.backoff_first;
        let mut offset = 0i64;
        loop {
            self.set_status(channel, "connecting", None, None);
            let started = self.inner.clock.mono();
            let session = async {
                match (&ch.secret, &ch.interactive) {
                    (Secret::Telegram { token, .. }, Some(Interactive::Telegram { .. })) => {
                        self.telegram_session(token, &cancel, &mut offset).await
                    }
                    (_, Some(Interactive::Slack { app_token, .. })) => self.slack_session(app_token, &cancel).await,
                    _ => Err("not set up to decide".to_string()),
                }
            };
            let result = tokio::select! {
                _ = cancel.cancelled() => break,
                r = session => r,
            };
            if cancel.is_cancelled() {
                break;
            }
            // Working again only once a connection has stayed up for a while.
            let stable = self.inner.clock.mono().since(started) >= kit.stable_after;
            let why = result.err().unwrap_or_else(|| "the connection ended".to_string());
            let told = self.inner.chat_state.retry_after.lock().ok().and_then(|mut r| r.take());
            let pause = jittered(wait).max(told.unwrap_or_default());
            self.set_status(channel, "paused", Some(why), Some(pause));
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = self.inner.clock.sleep(pause) => {}
            }
            wait = next_wait(wait, kit.backoff_first, kit.backoff_max, stable);
        }
        if let Ok(mut s) = self.inner.chat_state.status.lock()
            && !self.interactive_channels().iter().any(|(k, _)| *k == channel)
        {
            s.remove(&channel);
        }
    }

    /// Handle a press in a task of its own, so a slow one (a message that will
    /// not edit) never stops the connection from reading, acknowledging or
    /// polling. At most [`PRESS_SLOTS`] at once; one more is told Hangar is busy.
    /// `after` gets the outcome (Telegram answers the button with it).
    fn spawn_press<F, Fut>(&self, press: Press, after: F)
    where
        F: FnOnce(Engine, Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let e = self.clone();
        let permit = self.inner.chat_state.press_slots.clone().try_acquire_owned();
        tokio::spawn(async move {
            match permit {
                Ok(_held) => {
                    let outcome = e.remote_press(press).await;
                    after(e, outcome).await;
                }
                Err(_) => after(e, refused("Hangar is busy with other presses; try again in a moment.")).await,
            }
        });
    }

    /// Whether this delivery is the first: a service can deliver the same update twice, and a reply is read once. The newest
    /// few hundred are remembered.
    /// A delivery whose answer could not be posted is forgotten, so its redelivery is read again.
    fn forget_delivery(&self, key: &str) {
        if let Ok(mut recent) = self.inner.chat_state.recent.lock() {
            recent.retain(|k| k != key);
        }
    }

    fn first_delivery(&self, key: String) -> bool {
        let Ok(mut recent) = self.inner.chat_state.recent.lock() else { return true };
        if recent.contains(&key) {
            return false;
        }
        if recent.len() >= 512 {
            recent.pop_front();
        }
        recent.push_back(key);
        true
    }

    /// The connection of `channel` delivered something just now (a frame of any kind): it works.
    fn alive(&self, channel: ChannelKind) {
        if let Ok(mut s) = self.inner.chat_state.status.lock()
            && let Some(st) = s.get_mut(&channel)
            && st.state == "listening"
        {
            st.last_ok = Some(self.now());
            st.last_ok_mono = Some(self.inner.clock.mono());
        }
    }

    /// A message was heard on `channel` (any message: it proves the channel delivers them).
    fn heard(&self, channel: ChannelKind) {
        if let Ok(mut s) = self.inner.chat_state.status.lock()
            && let Some(st) = s.get_mut(&channel)
        {
            st.last_reply = Some(self.now());
        }
    }

    /// A message that replies to something: the owner's, in the offered chat, takes a slot and is handled in a task of its own;
    /// anyone else's is refused here, in the connection's own loop (one lookup and at most one audit line), so strangers
    /// can never use up the slots a press needs.
    async fn route_reply(&self, said: Said, key: Option<String>) {
        let mine = self
            .alert_settings()
            .ok()
            .and_then(|s| s.channels.get(&said.channel).cloned())
            .is_some_and(|ch| ch.interactive.as_ref().is_some_and(|i| i.owner() == said.from) && self.chat_target(&ch) == said.chat);
        if mine {
            self.spawn_reply(said, key);
        } else {
            let _ = self.remote_reply(said).await;
        }
    }

    /// Say what a Slack press came to, in the offer's thread. Only the owner's press in the offered chat is answered (a
    /// stranger's is audited, never answered), and a message that cannot be said leaves the press as it was.
    async fn answer_slack_press(&self, said: reply::Said, outcome: Outcome) {
        if said.reply_to.is_empty() {
            return;
        }
        let ch = self.alert_settings().ok().and_then(|s| s.channels.get(&said.channel).cloned());
        let Some(ch) = ch.filter(|c| {
            decides_in_chat(c) && c.interactive.as_ref().is_some_and(|i| i.owner() == said.from) && self.chat_target(c) == said.chat
        }) else {
            return;
        };
        if let Err(err) = self.say_in_reply(&ch, &said, &outcome.text).await {
            tracing::warn!("could not answer a press in {}: {err}", said.channel);
        }
    }

    /// Handle a reply in a task of its own, in the same slots as presses. Only the owner's replies get here (strangers are
    /// refused by `route_reply`); when every slot is taken the owner is told Hangar is busy.
    fn spawn_reply(&self, said: Said, key: Option<String>) {
        let e = self.clone();
        let Ok(permit) = self.inner.chat_state.press_slots.clone().try_acquire_owned() else {
            // Not read: its delivery is forgotten, so a redelivery is. The owner is told Hangar is busy only for a reply to a live
            // offer (anything else gets no word), and only while few such answers are being sent.
            if let Some(k) = &key {
                self.forget_delivery(k);
            }
            let Ok(busy) = self.inner.chat_state.busy_slots.clone().try_acquire_owned() else { return };
            tokio::spawn(async move {
                let _busy = busy;
                let ch = e.alert_settings().ok().and_then(|s| s.channels.get(&said.channel).cloned());
                let offer = e.inner.store.offer_by_message(said.channel, &said.chat, &said.reply_to).await.ok().flatten();
                if let (Some(ch), Some(o)) = (ch, offer)
                    && !o.draft_id.starts_with("test-")
                    && o.is_live(said.channel, &said.chat, &e.chat_config(&ch), e.now())
                {
                    let _ = e.say_in_reply(&ch, &said, "Hangar is busy with other replies and presses; try again in a moment.").await;
                }
            });
            return;
        };
        tokio::spawn(async move {
            let _held = permit;
            let Some(text) = e.remote_reply(said.clone()).await else { return };
            let ch = e.alert_settings().ok().and_then(|s| s.channels.get(&said.channel).cloned());
            if let Some(ch) = ch
                && let Err(err) = e.say_in_reply(&ch, &said, &text).await
            {
                tracing::warn!("could not answer a reply in {}: {err}", said.channel);
                // It was acted on, but the owner never heard: a redelivery is read again (and told, by the closed message).
                if let Some(k) = &key {
                    e.forget_delivery(k);
                }
            }
        });
    }

    /// Telegram: ask for button presses (long polling) until it fails. Updates are asked for in small pages, so one answer stays
    /// far under what a call may read. An answer that was cut (it does not parse) is asked again for a single update, and one
    /// that is too big to read alone is passed over, so what anyone else sends the bot can never hold up the owner's presses.
    async fn telegram_session(&self, token: &str, cancel: &CancellationToken, offset: &mut i64) -> std::result::Result<(), String> {
        let kit = &self.inner.chat;
        let mut limit = POLL_PAGE;
        loop {
            let body =
                json!({ "offset": *offset, "timeout": kit.poll_secs, "limit": limit, "allowed_updates": ["callback_query", "message"] });
            let reply = tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                r = self.chat_call(self.telegram_url(token, "getUpdates"), None, body, kit.poll_secs + 10) => r?,
            };
            if reply.status == 200 && serde_json::from_str::<Value>(&reply.body).is_err() {
                if limit > 1 {
                    limit = 1;
                    continue;
                }
                if let Some(n) = first_update_id(&reply.body) {
                    *offset = (*offset).max(n + 1);
                    limit = POLL_PAGE;
                    continue;
                }
            }
            limit = POLL_PAGE;
            let v = self.chat_answer(&reply)?;
            self.set_status(ChannelKind::Telegram, "listening", None, None);
            for u in v["result"].as_array().into_iter().flatten() {
                if let Some(n) = u["update_id"].as_i64() {
                    *offset = (*offset).max(n + 1);
                }
                // A message (#80): heard, and read only when it is a reply to an offer.
                if u["message"].is_object() {
                    // A delivery seen before (after a reconnect) is not read again.
                    let key = u["update_id"].as_i64().map(|n| format!("telegram:{n}"));
                    if key.clone().is_none_or(|k| self.first_delivery(k)) {
                        if telegram_human(&u["message"]) {
                            self.heard(ChannelKind::Telegram);
                        }
                        if let Some(said) = telegram_said(&u["message"]) {
                            self.route_reply(said, key).await;
                        }
                    }
                    continue;
                }
                let cq = &u["callback_query"];
                let (Some(id), Some(data)) = (cq["id"].as_str(), cq["data"].as_str()) else { continue };
                let press = Press {
                    channel: ChannelKind::Telegram,
                    from: cq["from"]["id"].as_i64().map(|n| n.to_string()).unwrap_or_default(),
                    chat: cq["message"]["chat"]["id"].as_i64().map(|n| n.to_string()).unwrap_or_default(),
                    data: data.to_string(),
                };
                let (id, token) = (id.to_string(), token.to_string());
                self.spawn_press(press, move |e, outcome| async move {
                    let answer = json!({ "callback_query_id": id, "text": cut(&outcome.text, 190) });
                    let _ = e.chat_post(e.telegram_url(&token, "answerCallbackQuery"), None, answer, 10).await;
                });
            }
        }
    }

    /// Slack: open Socket Mode and handle button presses until it drops.
    async fn slack_session(&self, app_token: &str, cancel: &CancellationToken) -> std::result::Result<(), String> {
        let kit = &self.inner.chat;
        let v = self.chat_post(format!("{}/api/apps.connections.open", kit.slack), Some(app_token.to_string()), json!({}), 15).await?;
        let url = v["url"].as_str().ok_or("Slack gave no socket address")?.to_string();
        let mut ws = kit.dialer.dial(&url).await?;
        loop {
            let next = tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                n = tokio::time::timeout(SILENCE, ws.next()) => n.map_err(|_| "the connection went silent".to_string())?,
            };
            let msg = match next {
                Some(Ok(m)) => m,
                Some(Err(e)) => return Err(format!("the connection failed: {e}")),
                None => return Err("the connection closed".into()),
            };
            // Whatever Slack sent, pings included, shows the socket works.
            self.alive(ChannelKind::Slack);
            let text = match msg {
                Message::Text(t) => t,
                Message::Close(_) => return Err("Slack closed the connection".into()),
                _ => continue,
            };
            let Ok(env) = serde_json::from_str::<Value>(text.as_str()) else { continue };
            match env["type"].as_str() {
                Some("hello") => self.set_status(ChannelKind::Slack, "listening", None, None),
                // Slack asks for a new connection, which is not a failure.
                Some("disconnect") => return Ok(()),
                _ => {}
            }
            // Every envelope is acknowledged first, within Slack's three seconds.
            if let Some(eid) = env["envelope_id"].as_str() {
                ws.send(Message::text(json!({ "envelope_id": eid }).to_string()))
                    .await
                    .map_err(|e| format!("the connection failed: {e}"))?;
            }
            if env["type"] == "interactive" && env["payload"]["type"] == "block_actions" {
                let pl = &env["payload"];
                for a in pl["actions"].as_array().into_iter().flatten() {
                    if a["action_id"].as_str().is_none_or(|id| id == "hangar_open") {
                        continue;
                    }
                    let press = Press {
                        channel: ChannelKind::Slack,
                        from: pl["user"]["id"].as_str().unwrap_or_default().to_string(),
                        chat: pl["channel"]["id"].as_str().unwrap_or_default().to_string(),
                        data: a["value"].as_str().unwrap_or_default().to_string(),
                    };
                    // Whatever the press came to is said under the offer, as a Telegram press is answered.
                    let said = reply::Said {
                        channel: ChannelKind::Slack,
                        from: press.from.clone(),
                        chat: press.chat.clone(),
                        reply_to: pl["message"]["ts"].as_str().or(pl["container"]["message_ts"].as_str()).unwrap_or_default().to_string(),
                        id: String::new(),
                        text: String::new(),
                    };
                    self.spawn_press(press, move |e, outcome| async move { e.answer_slack_press(said, outcome).await });
                }
            }
            // A message in the chat (#80): heard, and read only when it is a reply in an offer's thread.
            if env["type"] == "events_api" && env["payload"]["event"]["type"] == "message" {
                let ev = &env["payload"]["event"];
                // Slack retries an event it thinks was missed, with the same id.
                let key = env["payload"]["event_id"].as_str().map(|id| format!("slack:{id}"));
                if key.clone().is_none_or(|k| self.first_delivery(k)) {
                    if slack_human(ev) {
                        self.heard(ChannelKind::Slack);
                    }
                    if let Some(said) = slack_said(ev) {
                        self.route_reply(said, key).await;
                    }
                }
            }
        }
    }
}

/// Whether a Telegram `message` is a person writing (#80): it has a sender who is not a bot, and some text or a caption. A channel
/// post (no sender) and a service message (someone joined) are neither.
fn telegram_human(m: &Value) -> bool {
    m["from"].is_object() && m["from"]["is_bot"] != true && (m["text"].is_string() || m["caption"].is_string())
}

/// Whether a Slack `message` event is a person writing: no subtype but a plain one, and no bot id on it or, for an edit
/// (`message_changed`), on the message inside it. Hangar's own posts and edits come back as events too.
fn slack_human(ev: &Value) -> bool {
    let plain = ev["subtype"].is_null() || matches!(ev["subtype"].as_str(), Some("file_share" | "thread_broadcast"));
    let bot = |v: &Value| v.get("bot_id").is_some_and(|b| !b.is_null());
    plain && !bot(ev) && !bot(&ev["message"])
}

/// A Telegram `message` as what was said, when it is a reply to another message (#80).
fn telegram_said(m: &Value) -> Option<Said> {
    // A forwarded message, or one sent through another bot, is not something the owner typed as a reply.
    if ["forward_origin", "forward_date", "via_bot"].iter().any(|k| m.get(k).is_some_and(|v| !v.is_null()))
        || m["is_automatic_forward"] == true
    {
        return None;
    }
    let reply_to = m["reply_to_message"]["message_id"].as_i64()?;
    Some(Said {
        channel: ChannelKind::Telegram,
        from: m["from"]["id"].as_i64().map(|n| n.to_string()).unwrap_or_default(),
        chat: m["chat"]["id"].as_i64().map(|n| n.to_string()).unwrap_or_default(),
        reply_to: reply_to.to_string(),
        id: m["message_id"].as_i64().map(|n| n.to_string()).unwrap_or_default(),
        text: m["text"].as_str().unwrap_or_default().to_string(),
    })
}

/// A Slack `message` event as what was said, when it is a human's reply in a thread (#80): no subtype (an edit, a join, a
/// bot's post), no bot, and a thread that is not its own start. A message that is not in a thread is not a reply.
fn slack_said(ev: &Value) -> Option<Said> {
    let (ts, thread) = (ev["ts"].as_str()?, ev["thread_ts"].as_str()?);
    if ts == thread || ev.get("subtype").is_some_and(|s| !s.is_null()) || ev.get("bot_id").is_some_and(|b| !b.is_null()) {
        return None;
    }
    Some(Said {
        channel: ChannelKind::Slack,
        from: ev["user"].as_str().unwrap_or_default().to_string(),
        chat: ev["channel"].as_str().unwrap_or_default().to_string(),
        reply_to: thread.to_string(),
        id: ts.to_string(),
        // As typed: Slack's entities and link brackets decoded before the parser reads it (and before a reason is stored).
        text: hangar_core::reply::slack_plain(ev["text"].as_str().unwrap_or_default()),
    })
}

/// What an approval means for the sender, in a few words: the undo window.
fn approved_note(d: &Draft, now: chrono::DateTime<Utc>) -> String {
    match (d.status, d.send_at) {
        (DraftStatus::Sending, Some(at)) => {
            let secs = (at - now).num_seconds().max(0);
            format!(" It goes out in {secs} s unless you undo it in Hangar.")
        }
        _ => String::new(),
    }
}

/// The sentence a closed message gets for a decision made in `via`.
/// The lock for `key` in a map of per-draft locks, made on first use. Locks nobody holds or waits for
/// are dropped once the map grows past a bound, so it never grows without end; one in use is never
/// dropped, so two callers never get different locks for one key.
fn lock_for<T: Default>(
    map: &Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<T>>>>,
    key: &str,
) -> Option<std::sync::Arc<tokio::sync::Mutex<T>>> {
    let mut m = map.lock().ok()?;
    if m.len() > 1024 {
        m.retain(|_, l| std::sync::Arc::strong_count(l) > 1);
    }
    Some(m.entry(key.to_string()).or_default().clone())
}

pub(crate) fn decided_sentence(verb: Verb, via: Via, d: &Draft, now: chrono::DateTime<Utc>) -> String {
    let subject = cut(d.subject.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(&d.action), 80);
    match verb {
        Verb::Approve if via == Via::Countdown => format!("{subject}: sent, nobody stopped it.{}", approved_note(d, now)),
        Verb::Approve => format!("{subject}: approved in {}.{}", via.label(), approved_note(d, now)),
        Verb::Reject => format!("{subject}: rejected in {}.", via.label()),
        Verb::Stop => format!("{subject}: stopped. It waits for you."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_answer_still_says_which_update_it_began_with() {
        assert_eq!(first_update_id(r#"{"ok":true,"result":[{"update_id":4711,"message":{"text":"aaa"#), Some(4711));
        assert_eq!(first_update_id(r#"{"ok":true,"result":[{"upda"#), None);
        assert_eq!(first_update_id(r#"{"ok":true,"result":[{"update_id":"#), None);
        // Text the sender wrote is escaped, so it cannot pass for the field.
        assert_eq!(first_update_id(r#"{"text":"\"update_id\":9"#), None);
    }

    #[test]
    fn how_far_off_a_resume_is_reads_in_minutes_hours_or_days() {
        // Rounded down, so a message never promises more time than there is: 55 min is not "1 h", 1.5 h is not "2 h", 23 h is
        // not "1 day" and 1.5 days is not "2 days" (only under a minute is it rounded up, to the one minute it says).
        assert_eq!(
            [10, 90, 3299, 3300, 3599, 3600, 5400, 32_400, 82_800, 86_399, 86_400, 129_600, 299_200, 90 * 86_400].map(away_words),
            ["1 min", "1 min", "54 min", "55 min", "59 min", "1 h", "1 h", "9 h", "23 h", "23 h", "1 day", "1 day", "3 days", "90 days"]
        );
    }

    #[test]
    fn a_time_left_reads_in_whole_minutes_then_hours() {
        assert_eq!([1, 61, 300, 3600, 3660, 86_000].map(left_words), ["1 min", "2 min", "5 min", "1 h", "1 h 1 min", "23 h 54 min"]);
    }

    #[test]
    fn the_wait_doubles_until_a_connection_has_stayed_up_and_never_passes_the_most() {
        let (first, max) = (Duration::from_secs(2), Duration::from_secs(300));
        let mut w = first;
        let mut seen = vec![];
        for _ in 0..10 {
            w = next_wait(w, first, max, false);
            seen.push(w.as_secs());
        }
        assert_eq!(seen, [4, 8, 16, 32, 64, 128, 256, 300, 300, 300], "a socket that drops at once keeps backing off");
        assert_eq!(next_wait(w, first, max, true), first, "one that stayed up starts over");
    }

    #[test]
    fn jitter_stays_within_a_quarter_either_way_and_is_not_constant() {
        let base = Duration::from_secs(100);
        let all: Vec<Duration> = (0..200).map(|_| jittered(base)).collect();
        assert!(all.iter().all(|d| *d >= Duration::from_secs(75) && *d <= Duration::from_secs(125)), "{all:?}");
        let mut distinct = all.clone();
        distinct.sort();
        distinct.dedup();
        assert!(distinct.len() > 20, "not the same wait every time");
    }

    #[test]
    fn a_service_that_says_when_to_retry_is_read_and_a_plain_failure_names_its_reason() {
        let reply = |status: u16, body: &str| crate::chat::ChatReply { status, body: body.into() };
        let limited =
            api_ok(&reply(429, r#"{"ok":false,"description":"Too Many Requests","parameters":{"retry_after":7}}"#)).expect_err("limited");
        assert_eq!(limited, ("HTTP 429: Too Many Requests".to_string(), Some(7)));
        assert_eq!(api_ok(&reply(500, "<html>")).expect_err("not json").1, None);
        assert!(api_ok(&reply(200, r#"{"ok":true}"#)).is_ok());
    }

    // ---- every path that sends a chat-decided draft back to Pending forgets where it was decided ----

    async fn engine_with_decided(status: DraftStatus, automation: &str) -> (tempfile::TempDir, Engine, Draft) {
        let t = tempfile::tempdir().expect("tempdir");
        std::fs::write(t.path().join("hangar.yaml"), "notifications: false\n").expect("settings");
        let e = Engine::builder(t.path()).store(hangar_store::Store::in_memory().expect("store")).build().expect("engine");
        let now = Utc::now();
        let d = Draft {
            id: "d1".into(),
            run_id: "r1".into(),
            automation_id: automation.into(),
            action: "reply".into(),
            target: None,
            subject: None,
            body: "text".into(),
            rationale: None,
            policy: hangar_core::enums::Policy::Approve,
            status,
            outcome: None,
            created_at: now,
            decided_at: Some(now),
            send_at: Some(now),
            nothing_sent: false,
            changed: vec![],
            delivery: None,
            shadow: false,
            page: None,
        };
        let run = hangar_core::model::Run {
            id: "r1".into(),
            automation_id: automation.into(),
            case_id: None,
            trigger: hangar_core::enums::TriggerKind::Manual,
            title: "A run".into(),
            status: hangar_core::enums::RunStatus::Succeeded,
            closure: hangar_core::enums::Closure::Open,
            summary: None,
            error: None,
            inputs: json!(null),
            event: None,
            findings: vec![],
            cost_usd: None,
            agent: None,
            model: None,
            tokens: None,
            steps: vec![],
            deadline: None,
            context: Default::default(),
            kind: hangar_core::model::RunKind::Real,
            eval: None,
            stop: None,
            created_at: now,
            started_at: None,
            finished_at: None,
        };
        e.store().save_run(run).await.expect("run");
        e.store().save_draft(d.clone()).await.expect("draft");
        let offer = Offer {
            id: "o1".into(),
            draft_id: d.id.clone(),
            channel: ChannelKind::Telegram,
            text_hash: "h".into(),
            chat: "1".into(),
            message_ref: "1".into(),
            created_at: now,
            expires_at: now + chrono::Duration::hours(24),
            state: "open".into(),
            decided_via: None,
            config: "c".into(),
            retiring: false,
        };
        e.store().add_offer(offer, vec![]).await.expect("offer");
        e.store().close_offers(&d.id, Via::Telegram).await.expect("decided in Telegram");
        assert_eq!(e.store().decided_via(&d.id).await.expect("via"), Some(Via::Telegram));
        (t, e, d)
    }

    #[test]
    fn per_draft_locks_are_shared_while_in_use_and_dropped_once_unused() {
        let map: Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>> = Mutex::new(HashMap::new());
        let held = lock_for(&map, "d0").expect("lock");
        assert!(std::sync::Arc::ptr_eq(&held, &lock_for(&map, "d0").expect("lock")), "one lock per key");
        for i in 1..=1025 {
            lock_for(&map, &format!("d{i}"));
        }
        // Past the bound: the next call drops every lock nobody holds, and keeps the one in use.
        lock_for(&map, "next");
        let m = map.lock().expect("map");
        assert!(m.contains_key("d0") && m.len() < 10, "{} kept", m.len());
    }

    /// A channel that does not carry decisions (or is not there) is never offered a draft, and nothing is claimed.
    #[tokio::test]
    async fn a_channel_without_decisions_is_not_offered_and_claims_nothing() {
        let (_t, e, d) = engine_with_decided(DraftStatus::Pending, "vote").await;
        let found = e.offer_remote(&d.id, ChannelKind::Telegram, Utc::now(), Offering::Renewal).await.expect("answers");
        assert_eq!(found, Offered::Not);
        assert!(e.store().offers_for(&d.id).await.expect("offers").iter().all(|o| o.id == "o1"), "no claim was made");
    }

    #[tokio::test]
    async fn an_offer_posted_while_its_draft_was_decided_is_closed_at_once() {
        let (_t, e, d) = engine_with_decided(DraftStatus::Sending, "vote").await;
        let now = Utc::now();
        let late = Offer {
            id: "o2".into(),
            draft_id: d.id.clone(),
            channel: ChannelKind::Slack,
            text_hash: "h".into(),
            chat: "C1".into(),
            message_ref: "2".into(),
            created_at: now,
            expires_at: now + chrono::Duration::hours(24),
            state: "open".into(),
            decided_via: None,
            config: "c".into(),
            retiring: false,
        };
        e.store().add_offer(late, vec![]).await.expect("offer");
        e.close_if_decided_meanwhile(&d.id).await;
        let offers = e.store().offers_for(&d.id).await.expect("offers");
        assert!(offers.iter().all(|o| o.state == "closed"), "{offers:?}");
        assert_eq!(e.store().decided_via(&d.id).await.expect("via"), Some(Via::Telegram), "where it was decided is kept");

        // A draft still waiting keeps its offer.
        let (_t2, e2, d2) = engine_with_decided(DraftStatus::Pending, "vote").await;
        let open = Offer {
            id: "o3".into(),
            draft_id: d2.id.clone(),
            state: "open".into(),
            ..e.store().offers_for(&d.id).await.expect("offers")[0].clone()
        };
        e2.store().add_offer(open, vec![]).await.expect("offer");
        e2.close_if_decided_meanwhile(&d2.id).await;
        assert!(e2.store().offers_for(&d2.id).await.expect("offers").iter().any(|o| o.id == "o3" && o.state == "open"));
    }

    #[tokio::test]
    async fn a_restart_a_hold_and_waiting_for_the_owner_each_forget_where_a_draft_was_decided() {
        // A start-up finds the draft in its undo window.
        let (_t, e, d) = engine_with_decided(DraftStatus::Sending, "vote").await;
        assert_eq!(e.restore_sending_drafts().await, 1);
        assert_eq!(e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
        assert_eq!(e.store().decided_via(&d.id).await.expect("via"), None, "after a restart");

        // The automation is held while the draft waits out its undo window.
        let (_t, e, d) = engine_with_decided(DraftStatus::Sending, "vote").await;
        e.hold_sending("vote").await;
        assert_eq!(e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
        assert_eq!(e.store().decided_via(&d.id).await.expect("via"), None, "after a hold");

        // An automatic send could not be checked and waits for the owner.
        let (_t, e, d) = engine_with_decided(DraftStatus::Approved, "vote").await;
        let back = e.wait_for_owner(d.clone(), "vote", "not checked").await;
        assert_eq!(back.status, DraftStatus::Pending);
        assert_eq!(e.store().decided_via(&d.id).await.expect("via"), None, "after waiting for the owner");
    }
}
