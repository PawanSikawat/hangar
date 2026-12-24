//! Deciding a draft from the desktop notification (#72).
//!
//! On Linux, where the notification server lists `actions` and `body`, a waiting draft's notification
//! carries Approve, Reject and Open. It is one more way into the gate the chats use (`remote.rs`), not a
//! second gate: the same one-time tokens (stored as hashes, bound to the draft and its `seen`, 24 hours),
//! the same `press_offer`, the same Inbox decision path, the same exclusions (`remote_refusal`).
//!
//! What is different is who may press:
//!
//! - **Only the notification service.** A press is a D-Bus signal (`ActionInvoked`). The notifier
//!   (`notify_dbus::signal`) passes on only a signal whose sender is the unique name that owns
//!   `org.freedesktop.Notifications` at that moment. Here the signal must also name the id of an open offer
//!   Hangar made itself (the id `Notify` returned), and that offer must have been made to the service that
//!   owns the name now (`Offer::config`), or it is ignored.
//! - **Runs cannot reach the session bus** (Verify safety's "session bus" line and `.agents/rules/security.md`).
//! - **Opt in, never in quiet hours, never for a snoozed or held draft** (`macos_decide`, `offer_gate`).
//! - **Approve only when the whole text is shown** (`remote::notice`): too long, or text that had to be
//!   altered to be shown, offers Reject and Open only.
//! - **macOS keeps today's behaviour**: `osascript` cannot add buttons, and a signed helper app is not
//!   shipped. A notification opens the Inbox.

use chrono::{DateTime, Utc};
use hangar_core::alerts::{ChannelKind, Kind as AlertKind};
use hangar_core::remote::{self, Verb, Via};
use hangar_store::Offer;
use serde::Serialize;
use serde_json::json;

use crate::notify::{ActionsStatus, DesktopEvent, DesktopOffer};
use crate::remote::{Gate, Offered, Press};
use crate::{Engine, EngineError, Result};

/// What an offer's `chat` holds for the desktop: there is one notification service, not a chat.
pub(crate) const DESKTOP_CHAT: &str = "desktop";

/// How the Alerts page shows "Approve from notifications".
#[derive(Debug, Clone, Serialize)]
pub struct DesktopDecideView {
    /// The owner's switch.
    pub on: bool,
    /// `available`, `checking`, `no_actions`, `unavailable`, `macos` or `off`.
    pub state: &'static str,
    /// Why, in words, when it is not available.
    pub detail: String,
    /// The last press on a notification.
    pub last_press: Option<DateTime<Utc>>,
    /// The installed AI tools whose current version has no passing "session bus" line in Verify safety: while there
    /// is one, no button is offered (a run that could reach the bus could press Approve), and the switch cannot be
    /// turned on.
    pub verify_first: Vec<String>,
    /// Why, with the switch on and buttons possible, nothing is offered for a waiting draft: its kind is muted on the
    /// desktop, or the desktop shows alerts in a daily summary (a summary has no buttons). The card says so, so
    /// "on" never promises buttons that will not come.
    pub held_back: Option<String>,
    /// The program that answers as the notification service (its executable), when it can be told: with no daemon
    /// holding the name, any program of the owner's can claim it, so the card says which one is answering.
    pub answered_by: Option<String>,
}

/// How long, and how many times, a notification that could not be closed yet (the service is still being
/// asked, or just failed) is tried again.
const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
const CLOSE_TRIES: u32 = 6;

/// An offer's `config` for the notification service whose bus name is `owner`: an offer made to one
/// service is not answerable through another (the service restarted, or another one took the name).
pub(crate) fn desktop_config(owner: &str) -> String {
    remote::token_key(&format!("desktop|{owner}"))
}

/// Why nothing is offered on the desktop for a waiting draft, when the owner's own settings say so.
fn held_back(s: &hangar_core::alerts::Settings) -> Option<String> {
    if s.macos_muted.contains(&AlertKind::Approval) {
        return Some("\"A draft waits\" is muted on this computer (Kinds…), so no notification is shown for a waiting draft".into());
    }
    s.macos_when.at().map(|at| {
        format!(
            "this computer shows alerts in a daily summary at {} (Kinds…), and a summary has no buttons; switch it to \"At once\" to have them",
            at.format("%H:%M")
        )
    })
}

/// The refusal text for turning it on where buttons cannot work, or `None` when it may be turned on.
fn cannot_turn_on(status: &ActionsStatus) -> Option<String> {
    match status {
        ActionsStatus::Available { .. } | ActionsStatus::Checking => None,
        ActionsStatus::Unsupported => Some(
            "macOS notifications cannot carry buttons (osascript cannot add them, and Hangar does not ship a signed helper app): a notification opens the Inbox".into(),
        ),
        ActionsStatus::Off => Some("desktop notifications are off (notifications: false in hangar.yaml)".into()),
        ActionsStatus::Unavailable(why) | ActionsStatus::NoActions(why) => Some(why.clone()),
    }
}

impl<S: crate::Scope> Engine<S> {
    /// The switch and what this machine can do now.
    pub async fn desktop_decide_view(&self) -> DesktopDecideView {
        let on = self.alert_settings().is_ok_and(|s| s.macos_decide);
        let status = self.inner.notifier.actions_status().await;
        // The tools are looked at only where buttons could exist: a machine without them never starts a tool for this.
        let verify_first = if matches!(status, ActionsStatus::Available { .. } | ActionsStatus::Checking) {
            self.desktop_unverified().await
        } else {
            vec![]
        };
        let (state, detail) = match status {
            ActionsStatus::Available { .. } => ("available", "your notification server offers buttons".to_string()),
            ActionsStatus::Checking => ("checking", "asking the notification service".into()),
            ActionsStatus::Unavailable(why) => ("unavailable", why),
            ActionsStatus::NoActions(why) => ("no_actions", why),
            ActionsStatus::Unsupported => ("macos", cannot_turn_on(&ActionsStatus::Unsupported).unwrap_or_default()),
            ActionsStatus::Off => ("off", "desktop notifications are off (notifications: false in hangar.yaml)".into()),
        };
        let last_press = self.inner.chat_state.desktop_press.lock().ok().and_then(|p| *p);
        let answered_by = if state == "available" { self.inner.notifier.service_program().await } else { None };
        let held_back = if on && state == "available" { self.alert_settings().ok().and_then(|s| held_back(&s)) } else { None };
        DesktopDecideView { on, state, detail, last_press, verify_first, held_back, answered_by }
    }

    /// The installed AI tools that have not passed Verify safety's "session bus" line on their current version.
    /// Some notification daemons (dunst, mako) let any bus client invoke a notification's action, and the signal
    /// then comes from the real service: only a run that cannot reach the bus makes a press the owner's. A tool
    /// whose line was never run ("not run yet"), only warned (could not run) or failed counts as not verified, and so
    /// does one whose version cannot be read.
    pub(crate) async fn desktop_unverified(&self) -> Vec<String> {
        let mut out = Vec::new();
        for agent in hangar_core::enums::Agent::ALL {
            let info = self.detect_agent(*agent, false).await;
            if info.path.is_none() || info.unrunnable.is_some() {
                continue; // not installed: nothing of it can run
            }
            let passed = self.agent_verification(*agent).await.is_some_and(|v| {
                Some(&v.version) == info.version.as_ref()
                    && v.probe >= crate::agents::PROBE
                    && v.checks
                        .iter()
                        .any(|c| c.id == hangar_confine::probe::SESSION_BUS_CHECK && c.status == hangar_core::enums::CheckStatus::Pass)
            });
            if !passed {
                out.push(agent.name().to_string());
            }
        }
        out
    }

    /// Buttons stop holding (a tool's new version, a verify that failed or could not run the line): the open
    /// notifications are taken away, so none stays pressable on a machine whose runs may reach the bus.
    pub(crate) async fn desktop_upkeep(&self) {
        if self.alert_settings().is_ok_and(|s| s.macos_decide) && !self.desktop_unverified().await.is_empty() {
            for o in self.inner.store.close_channel_offers(ChannelKind::Desktop).await.unwrap_or_default() {
                self.close_desktop(&o).await;
            }
        }
    }

    /// The owner's switch. On only where this machine can carry buttons; off closes the open ones.
    pub async fn set_desktop_decide(&self, on: bool) -> Result<()> {
        if on && let Some(why) = cannot_turn_on(&self.inner.notifier.actions_status().await) {
            return Err(EngineError::Invalid(format!("approving from notifications is not available here: {why}")));
        }
        let unverified = if on { self.desktop_unverified().await } else { vec![] };
        if !unverified.is_empty() {
            return Err(EngineError::Invalid(format!(
                "approving from notifications needs Verify safety's session bus line to have passed: verify {} again first",
                unverified.join(" and ")
            )));
        }
        let _one = self.inner.edits.lock().await;
        let mut s = self.alert_settings()?;
        s.macos_decide = on;
        self.save_alert_settings(&s)?;
        if !on {
            for o in self.inner.store.close_channel_offers(ChannelKind::Desktop).await.unwrap_or_default() {
                self.close_desktop(&o).await;
            }
        }
        self.audit("me", "alert.macos.decide", "alerts:macos".into(), json!({ "enabled": on })).await;
        self.inner.bus.publish("alert", None);
        Ok(())
    }

    /// A draft whose alert a hold (quiet hours, away mode) kept, offered fresh with its buttons now that it is over, once
    /// (`offer_desktop` keeps one live offer per draft). True when it is offered, or already was: then it is not also
    /// in the folded notification.
    pub(crate) async fn reoffer_desktop(&self, row: &hangar_store::AlertRow, at: DateTime<Utc>) -> bool {
        let Some(draft) = row.link.as_deref().and_then(|l| l.strip_prefix("inbox/")).filter(|_| row.kind == AlertKind::Approval) else {
            return false;
        };
        let open = |offers: Vec<Offer>| offers.iter().any(|o| o.channel == ChannelKind::Desktop && o.state == "open");
        let had = open(self.inner.store.offers_for(draft).await.unwrap_or_default());
        let handled = matches!(self.offer_desktop(draft, at).await, Ok(Offered::Handled));
        // A new notification went out (the held one was counted as held when it was raised): counted here and not in
        // `offer_desktop`, so an offer made at once is not counted twice.
        if handled && !had {
            self.friction_notification("macos", AlertKind::Approval.as_str(), row.link.as_deref(), false, false);
        }
        handled
    }

    /// Take an offer's notification away, if the service that has it is the one that owns the name now: a notification
    /// id means something only to the service that issued it, and another one's must not be closed by it. While the
    /// service is still being asked (or has just failed) the close is tried again, a few times, in the background.
    pub(crate) async fn close_desktop(&self, offer: &Offer) {
        if self.try_close(offer).await == Some(false) {
            let (e, offer) = (self.clone(), offer.clone());
            tokio::spawn(async move {
                for _ in 0..CLOSE_TRIES {
                    e.inner.clock.sleep(CLOSE_WAIT).await;
                    if e.try_close(&offer).await != Some(false) {
                        return;
                    }
                }
            });
        }
    }

    /// One try at closing: `Some(true)` done (or nothing to do for another service's id), `Some(false)` the service
    /// could not be asked yet, `None` it never will be (no buttons on this machine).
    async fn try_close(&self, offer: &Offer) -> Option<bool> {
        match self.inner.notifier.actions_status().await {
            ActionsStatus::Available { owner } => {
                if let (Ok(id), true) = (offer.message_ref.parse::<u32>(), desktop_config(&owner) == offer.config) {
                    self.inner.notifier.close_notification(id).await;
                }
                Some(true)
            }
            ActionsStatus::Checking | ActionsStatus::Unavailable(_) => Some(false),
            _ => None,
        }
    }

    /// Show a waiting draft with its buttons on the desktop notification. [`Offered::Handled`]: it is shown, or was
    /// already; [`Offered::Not`]: nothing was shown and the caller shows the plain notification; [`Offered::Lost`]:
    /// another caller holds the claim and shows it.
    pub(crate) async fn offer_desktop(&self, draft_id: &str, at: DateTime<Utc>) -> Result<Offered> {
        let s = self.alert_settings()?;
        // Opt in, and not a kind the owner turned off on the desktop.
        if !s.macos_decide || s.macos_muted.contains(&AlertKind::Approval) {
            return Ok(Offered::Not);
        }
        let ActionsStatus::Available { owner } = self.inner.notifier.actions_status().await else { return Ok(Offered::Not) };
        // Only where no run can reach the bus, as Verify safety has shown for every installed tool.
        if !self.desktop_unverified().await.is_empty() {
            return Ok(Offered::Not);
        }
        let config = desktop_config(&owner);
        let d =
            match self.offer_gate(draft_id, ChannelKind::Desktop, &s.macos_when, &s.macos_quiet, false, at, DESKTOP_CHAT, &config).await? {
                Gate::Not => return Ok(Offered::Not),
                Gate::Already => return Ok(Offered::Handled),
                Gate::Go(d) => *d,
            };
        let store = &self.inner.store;
        let reg = self.policy_now();
        let name = reg.action(&d.action).map_or(d.action.as_str(), |a| a.name.as_str()).to_string();
        let notice = remote::notice(&d, &name, &self.alert_base());
        let now = self.now();
        // An offer that can no longer be answered would hold the claim: its notification is taken away first.
        for o in store.retire_stale_offers(draft_id, ChannelKind::Desktop, DESKTOP_CHAT, &config, now).await? {
            self.close_desktop(&o).await;
        }
        let (approve, reject) = (remote::new_token(), remote::new_token());
        let offer = Offer {
            id: hangar_core::model::new_id(),
            draft_id: draft_id.to_string(),
            channel: ChannelKind::Desktop,
            text_hash: self.draft_seen(&d).await,
            chat: DESKTOP_CHAT.to_string(),
            message_ref: String::new(),
            created_at: now,
            expires_at: now + chrono::Duration::hours(remote::TOKEN_HOURS),
            state: "open".into(),
            decided_via: None,
            config: config.clone(),
            retiring: false,
        };
        // Approve exists only when everything the owner decides on is in the notification.
        let mut tokens = vec![(remote::token_key(&reject), Verb::Reject)];
        let mut buttons = vec![("r".to_string(), "Reject")];
        if notice.approvable {
            tokens.push((remote::token_key(&approve), Verb::Approve));
            buttons.insert(0, ("a".to_string(), "Approve"));
        }
        if !store.add_offer(offer.clone(), tokens).await? {
            return Ok(Offered::Lost);
        }
        let key =
            |v: &str| if v == "a" { remote::callback_data(Verb::Approve, &approve) } else { remote::callback_data(Verb::Reject, &reject) };
        let mut shown: Vec<(String, String)> = buttons.into_iter().map(|(v, label)| (key(&v), label.to_string())).collect();
        // Open decides nothing: no token. The notification itself opens the Inbox too (`default`).
        shown.push(("open".into(), "Open".into()));
        shown.push(("default".into(), "Open".into()));
        let call = DesktopOffer { summary: notice.summary, body: notice.body, buttons: shown };
        match self.inner.notifier.show_offer(&call).await {
            Ok(got) => {
                let _ = store.set_offer_message(&offer.id, &got.id.to_string()).await;
                // The service that took it is not the one asked about (it changed in between): these buttons
                // could not be answered by the service that owns the name now.
                if desktop_config(&got.owner) != config {
                    if store.finish_offer(&offer.id).await.unwrap_or(false) {
                        self.inner.notifier.close_notification(got.id).await;
                    }
                    return Ok(Offered::Not);
                }
                // Turned off, or no longer verified, while the service was answering: the switch closed the offers that
                // had a message, and this one had none yet, so it is closed here, with its notification.
                if !self.alert_settings().is_ok_and(|s| s.macos_decide) || !self.desktop_unverified().await.is_empty() {
                    let _ = store.finish_offer(&offer.id).await;
                    self.inner.notifier.close_notification(got.id).await;
                    return Ok(Offered::Not);
                }
                // A decision that landed while it was being shown closed the offer (it had no message yet, so nothing
                // was taken away): the notification is closed here, by the id the service just gave it.
                let closed = store.offers_for(draft_id).await?.iter().any(|o| o.id == offer.id && o.state != "open");
                if closed {
                    self.inner.notifier.close_notification(got.id).await;
                }
                self.close_if_decided_meanwhile(draft_id).await;
                self.audit(
                    "hangar",
                    "remote.offered",
                    format!("draft:{draft_id}"),
                    json!({ "channel": ChannelKind::Desktop, "truncated": !notice.approvable }),
                )
                .await;
                Ok(Offered::Handled)
            }
            Err(e) => {
                tracing::warn!("could not show a draft with buttons: {e}");
                let _ = store.drop_offer(&offer.id).await;
                Ok(Offered::Not)
            }
        }
    }
}

impl Engine {
    /// The notifier reported something about a notification (already from the service that owns the name).
    /// Only an offer Hangar made, to that service, counts.
    pub(crate) async fn desktop_event(&self, event: DesktopEvent) {
        let (id, owner) = match &event {
            DesktopEvent::Action { id, owner, .. } | DesktopEvent::Closed { id, owner, .. } => (*id, owner.clone()),
        };
        let Ok(Some(offer)) = self.inner.store.open_offer_by_ref(ChannelKind::Desktop, &id.to_string()).await else { return };
        if offer.config != desktop_config(&owner) {
            // An offer made to a service that no longer owns the name: a notification that is not ours any more.
            self.audit(
                "hangar",
                "remote.refused",
                format!("draft:{}", offer.draft_id),
                json!({ "channel": ChannelKind::Desktop, "why": "wrong_service" }),
            )
            .await;
            return;
        }
        match event {
            // The owner dismissed it (2): its buttons are gone, so its tokens are too. A close the service made
            // because the notification expired (1) leaves it in the notification centre, where its buttons still
            // work, so it stays open until its own expiry; one we asked for (3) is already closed.
            DesktopEvent::Closed { reason: 2, .. } => {
                let _ = self.inner.store.finish_offer(&offer.id).await;
            }
            DesktopEvent::Closed { .. } => {}
            DesktopEvent::Action { key, owner, .. } => self.desktop_action(&offer, &key, &owner).await,
        }
    }

    async fn desktop_action(&self, offer: &Offer, key: &str, owner: &str) {
        if matches!(key, "open" | "default") {
            let link = format!("{}/#/inbox/{}", self.alert_base().trim_end_matches('/'), offer.draft_id);
            self.inner.notifier.open_link(&link);
            return;
        }
        if let Ok(mut p) = self.inner.chat_state.desktop_press.lock() {
            *p = Some(self.now());
        }
        // A press counts only while every installed tool has shown it cannot reach the bus.
        let unverified = self.desktop_unverified().await;
        let press = Press { channel: ChannelKind::Desktop, from: owner.to_string(), chat: DESKTOP_CHAT.to_string(), data: key.to_string() };
        let out = if !unverified.is_empty() {
            let text = format!(
                "Not decided: verify {} again first (Verify safety's session bus line). Open Hangar to decide.",
                unverified.join(" and ")
            );
            self.refuse_press(&press, "unverified", &text).await
        } else if self.alert_settings().is_ok_and(|s| s.macos_decide) {
            self.press_offer(&press, Via::Desktop, None).await
        } else {
            self.refuse_press(&press, "off", "Deciding from notifications is turned off.").await
        };
        // The owner pressed it: the answer is a notification of its own, whatever it was.
        self.inner.notifier.notify(if out.ok { "Hangar: decided" } else { "Hangar: not decided" }, &out.text);
        self.inner.bus.publish("alert", None);
    }

    /// Listen to the notification service for presses, until Hangar stops. Called with [`Engine::spawn_chat`].
    pub(crate) fn spawn_desktop(&self) {
        if self.inner.chat_state.desktop_started.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let mut events = self.inner.notifier.events();
        let e = self.clone();
        tokio::spawn(async move {
            // A look at the service opens its session, and with it the listener.
            let _ = e.inner.notifier.actions_status().await;
            // What is reported about one notification is handled in the order it came, each after the one
            // before: a server that closes a notification right after its button was pressed must not close
            // the offer before the press has used its token.
            let mut chain: std::collections::HashMap<u32, tokio::task::JoinHandle<()>> = std::collections::HashMap::new();
            loop {
                match events.recv().await {
                    Ok(event) => {
                        let previous = chain.remove(&event.id());
                        chain.retain(|_, h| !h.is_finished());
                        // A press takes one of the slots (a flood of them is told to wait); a close needs none.
                        let permit = matches!(event, DesktopEvent::Action { .. })
                            .then(|| e.inner.chat_state.press_slots.clone().try_acquire_owned());
                        let (id, e) = (event.id(), e.clone());
                        let handle = tokio::spawn(async move {
                            if let Some(previous) = previous {
                                let _ = previous.await;
                            }
                            match permit {
                                Some(Err(_)) => {
                                    e.inner.notifier.notify("Hangar is busy", "Another press is being handled; try again in a moment.")
                                }
                                _ => e.desktop_event(event).await,
                            }
                        });
                        chain.insert(id, handle);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
}
