//! Alerts (#26): every notification Hangar raises becomes one typed alert.
//! This Mac gets the full title and body (never stored or sent on); the
//! alert itself keeps only Hangar's own words (`hangar_core::alerts::outward`),
//! and each channel the owner set up gets that text for the kinds routed to
//! it.
//!
//! Sending is Hangar's own `curl`, outside any sandbox, with remote
//! knowledge's hardening: the host is resolved and must be public, the
//! address is pinned, the environment is cleared (no proxy), `https` only, no
//! redirects. The URL and body go in a 0600 config file in a private scratch
//! folder, never in a process's arguments. Only the HTTP status is kept.
//! Settings and secrets live in `state/alerts.json` (0600), written only
//! from the page.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use hangar_core::alerts::{self as core, Alert, Channel, ChannelKind, Kind, Kind as AlertKind, Secret};
use hangar_core::model::new_id;
use hangar_store::{AlertRow, ChannelStatus, Delivery};
use serde::Serialize;
use serde_json::json;

use crate::process;
use crate::{Engine, EngineError, Result};

/// The settings file, under `state/`.
pub const FILE: &str = "alerts.json";
/// Attempts per delivery, and the waits between them.
const ATTEMPTS: u32 = 3;
const BACKOFF: [u64; 3] = [5, 30, 120];

/// One channel's claim in a pass of [`Engine::send_digests_at`]: its batch, and the rows still worth saying.
struct Claim {
    ch: ChannelKind,
    c: Channel,
    st: hangar_store::DigestState,
    batch: String,
    rows: Vec<hangar_store::HeldRow>,
    /// The period whose "you are back" message this claim carries (#71): it is the one message of this pass.
    back: Option<String>,
}

/// What this Mac has held that is due: each bucket is (every id read, the rows that still apply).
#[derive(Default)]
struct MacHeld {
    summary: (Vec<String>, Vec<AlertRow>),
    low: (Vec<String>, Vec<AlertRow>),
    quiet: (Vec<String>, Vec<AlertRow>),
    summary_due: bool,
    low_due: bool,
    at: Option<chrono::NaiveTime>,
    summary_at: Option<chrono::DateTime<Utc>>,
    low_at: Option<chrono::DateTime<Utc>>,
}

impl MacHeld {
    /// The rows the digest counts: the summary's and the low ones.
    fn digest_rows(&self) -> impl Iterator<Item = &AlertRow> {
        self.summary.1.iter().chain(self.low.1.iter())
    }
}

/// One request a sender makes: the host to pin, the address and a JSON body.
#[derive(Debug, Clone, PartialEq)]
pub struct SendRequest {
    pub host: String,
    pub url: String,
    pub body: String,
}

/// What sends alerts out: `curl` in Hangar, a recorder in tests.
pub trait AlertSender: Send + Sync + std::fmt::Debug {
    /// The HTTP status, or why nothing answered.
    fn send(&self, r: SendRequest) -> Pin<Box<dyn Future<Output = std::result::Result<u16, String>> + Send + '_>>;
}

/// Records what it was asked to send and answers `code` (tests).
#[derive(Debug, Clone, Default)]
pub struct RecordingSender {
    pub sent: Arc<Mutex<Vec<SendRequest>>>,
    pub code: Arc<Mutex<u16>>,
}

impl RecordingSender {
    pub fn answering(code: u16) -> Self {
        RecordingSender { sent: Arc::default(), code: Arc::new(Mutex::new(code)) }
    }

    pub fn requests(&self) -> Vec<SendRequest> {
        self.sent.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl AlertSender for RecordingSender {
    fn send(&self, r: SendRequest) -> Pin<Box<dyn Future<Output = std::result::Result<u16, String>> + Send + '_>> {
        Box::pin(async move {
            if let Ok(mut s) = self.sent.lock() {
                s.push(r);
            }
            Ok(self.code.lock().map(|c| *c).unwrap_or(200))
        })
    }
}

/// Hangar's own `curl`, hardened as remote knowledge fetches are.
pub struct CurlSender {
    pub scratch: PathBuf,
    pub resolve: crate::kremote::Resolver,
    /// The program: `curl` on `PATH` (a test points it at a stand-in).
    pub curl: PathBuf,
}

impl std::fmt::Debug for CurlSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CurlSender").field("scratch", &self.scratch).finish()
    }
}

/// A value inside a curl config file's double quotes.
pub(crate) fn quoted(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Removes a request's private folder (its URL and token) however the request
/// ends, a cancelled one included: the guard drops with the future.
struct ScratchGuard(PathBuf);

impl Drop for ScratchGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Request folders older than this, found at startup, were left by a Hangar that
/// stopped mid-request.
const STALE_SCRATCH: Duration = Duration::from_secs(300);

/// One request of `curl`: where, what to say, an optional header, how long
/// it may take, and whether the answer's body is wanted (chat replies are;
/// an alert's is not).
pub(crate) struct CurlJob {
    pub host: String,
    pub url: String,
    pub body: String,
    pub header: Option<String>,
    pub max_time: u64,
    pub keep_body: bool,
}

impl AlertSender for CurlSender {
    fn send(&self, r: SendRequest) -> Pin<Box<dyn Future<Output = std::result::Result<u16, String>> + Send + '_>> {
        Box::pin(async move {
            let job = CurlJob { host: r.host, url: r.url, body: r.body, header: None, max_time: 10, keep_body: false };
            self.run(job).await.map(|(code, _)| code)
        })
    }
}

/// What a [`CurlJob`] comes to: the status and body, or why nothing answered.
pub(crate) type CurlAnswer<'a> = Pin<Box<dyn Future<Output = std::result::Result<(u16, String), String>> + Send + 'a>>;

/// Bytes of an answer kept (a long poll's updates fit well inside).
const ANSWER_CAP: u64 = 1 << 20;

impl CurlSender {
    /// Run `job`: the HTTP status and the answer's body (empty unless asked
    /// for), or why nothing answered.
    pub(crate) fn run(&self, r: CurlJob) -> CurlAnswer<'_> {
        Box::pin(async move {
            let host = r.host.clone();
            let resolve = self.resolve.clone();
            let addrs: Vec<std::net::IpAddr> =
                tokio::time::timeout(Duration::from_secs(10), tokio::task::spawn_blocking(move || (resolve.0)(&host)))
                    .await
                    .map_err(|_| "the host did not resolve in time".to_string())?
                    .map_err(|_| "the host could not be resolved".to_string())?
                    .map_err(|_| "the host does not resolve".to_string())?;
            if addrs.is_empty() || addrs.iter().any(|a| !hangar_core::kindex::public_ip(*a)) {
                return Err("the host does not resolve to a public address".into());
            }
            let program = process::locate(&self.curl).ok_or("curl was not found")?;
            let dir = self.scratch.join(new_id());
            hangar_confine::private_dir(&dir).map_err(|_| "no private folder for the request".to_string())?;
            let _guard = ScratchGuard(dir.clone());
            let body = dir.join("body.json");
            let config = dir.join("request.conf");
            let pins = addrs
                .iter()
                .map(|a| match a {
                    std::net::IpAddr::V6(v) => format!("[{v}]"),
                    std::net::IpAddr::V4(v) => v.to_string(),
                })
                .collect::<Vec<_>>()
                .join(",");
            let answer = dir.join("answer");
            let mut text = format!(
                "url = \"{}\"\nheader = \"Content-Type: application/json\"\ndata-binary = \"@{}\"\nresolve = \"{}:443:{pins}\"\n",
                quoted(&r.url),
                quoted(&body.display().to_string()),
                quoted(&r.host)
            );
            if let Some(h) = &r.header {
                text.push_str(&format!("header = \"{}\"\n", quoted(h)));
            }
            let written = crate::authority::write_private(&body, &r.body).and_then(|_| crate::authority::write_private(&config, &text));
            if written.is_err() {
                return Err("the request could not be written".into());
            }
            let sink = if r.keep_body { answer.display().to_string() } else { "/dev/null".to_string() };
            let max_time = r.max_time.to_string();
            let args: Vec<String> = [
                "-q",
                "--globoff",
                "--silent",
                "--proto",
                "=https",
                "--max-redirs",
                "0",
                "--connect-timeout",
                "8",
                "--max-time",
                max_time.as_str(),
                "--output",
                sink.as_str(),
                "--write-out",
                "%{http_code}",
                "-K",
            ]
            .iter()
            .map(|s| (*s).to_string())
            .chain([config.display().to_string()])
            .collect();
            let env = vec![
                ("PATH".to_string(), hangar_core::secrets::path_var().unwrap_or_default()),
                ("HOME".to_string(), dir.display().to_string()),
                ("LANG".to_string(), "C".to_string()),
            ];
            let spec = process::Spec {
                program,
                args,
                cwd: Some(dir.clone()),
                env: Default::default(),
                clear_env: Some(env),
                stdin: None,
                timeout: Duration::from_secs(r.max_time + 10),
            };
            let out = process::run_capped(spec, 4096).await;
            let body = if r.keep_body {
                use std::io::Read;
                let mut text = String::new();
                if let Ok(f) = std::fs::File::open(&answer) {
                    let _ = f.take(ANSWER_CAP).read_to_string(&mut text);
                }
                text
            } else {
                String::new()
            };
            let out = out.map_err(|_| "curl could not run".to_string())?;
            // Only the status: curl's stderr can hold the address, and with it a token.
            let code = String::from_utf8_lossy(&out.stdout).trim().parse::<u16>().ok().filter(|c| *c != 0);
            code.map(|c| (c, body)).ok_or_else(|| "nothing answered".to_string())
        })
    }
}

/// A channel as the page shows it: never its secret.
#[derive(Debug, Clone, Serialize)]
pub struct ChannelView {
    pub channel: ChannelKind,
    pub configured: bool,
    pub masked: Option<String>,
    pub kinds: Vec<Kind>,
    pub status: ChannelStatus,
    /// At once, or a daily summary (#31).
    pub when: core::When,
    /// Alerts waiting for its next summary.
    pub waiting: usize,
    /// When its last summary went.
    pub digest_at: Option<chrono::DateTime<Utc>>,
    /// Deciding drafts from this chat (#43): masked, with its connection; none when off.
    pub interactive: Option<crate::remote::InteractiveView>,
    /// Its quiet hours (#50), and the alerts they hold now.
    pub quiet: core::Quiet,
    pub quiet_waiting: usize,
}

/// The Alerts page.
#[derive(Debug, Clone, Serialize)]
pub struct AlertsView {
    /// Why the settings file cannot be read, when it cannot.
    pub problem: Option<String>,
    pub channels: Vec<ChannelView>,
    pub macos_muted: Vec<Kind>,
    /// When this Mac shows alerts (#31), and what waits for its summary.
    pub macos_when: core::When,
    pub macos_waiting: usize,
    /// This Mac's quiet hours (#50), the alerts they hold now, and the one digest's time.
    pub macos_quiet: core::Quiet,
    pub macos_quiet_waiting: usize,
    pub digest_at: Option<String>,
    pub notifications: bool,
    /// Deciding a draft from the desktop notification (#72): the owner's switch and what this machine can do.
    pub desktop_decide: crate::desktop::DesktopDecideView,
    pub kinds: Vec<(Kind, &'static str)>,
    /// Something the last change did that the owner should be told (#43), set by the route that made it.
    pub note: Option<String>,
}

impl<S: crate::Scope> Engine<S> {
    pub(crate) fn alerts_path(&self) -> PathBuf {
        self.layout().root().join(hangar_core::layout::STATE_DIR).join(FILE)
    }

    /// The owner's alert settings: none when the file is missing; an error
    /// when it is there but cannot be read, so nothing writes over it.
    pub fn alert_settings(&self) -> Result<core::Settings> {
        match std::fs::read_to_string(self.alerts_path()) {
            Ok(t) => serde_json::from_str(&t).map_err(|e| {
                EngineError::Invalid(format!(
                    "state/{FILE} cannot be read ({e}); alerts show as desktop notifications only until it is fixed or removed"
                ))
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(core::Settings::default()),
            Err(e) => Err(EngineError::Io(format!("state/{FILE}: {e}"))),
        }
    }

    pub(crate) fn save_alert_settings(&self, s: &core::Settings) -> Result<()> {
        let text = serde_json::to_string_pretty(s).map_err(|e| EngineError::Invalid(e.to_string()))?;
        crate::authority::write_private(&self.alerts_path(), &text).map_err(|e| EngineError::Io(format!("state/{FILE}: {e}")))
    }

    /// The link base for alerts: this app, as it listens.
    pub(crate) fn alert_base(&self) -> String {
        format!("http://{}", self.registry().settings.listen)
    }

    /// Where an alert of `urgency` goes for a target at `now`: its timing, whether it is held (its quiet hours or
    /// away mode, `hold_for`) and whether critical alerts break through. The one place that asks [`core::route`].
    pub(crate) fn route_for(
        &self,
        urgency: core::Urgency,
        when: &core::When,
        quiet: &core::Quiet,
        now: chrono::DateTime<Utc>,
    ) -> core::Route {
        let digest = self.alert_settings().is_ok_and(|s| s.digest_at.is_some());
        let hold = self.hold_for(quiet, now);
        core::route(urgency, when, hold.held, hold.through, digest)
    }

    /// Raise an alert: this Mac's notification (unless muted or off) with the
    /// full detail, the record in Hangar's own words, and a delivery to each
    /// channel routed its kind. Never waits on the network. How urgent it is
    /// (`core::urgency`) and each target's quiet hours decide what goes at once
    /// and what waits: quiet hours hold it, low urgency waits for the digest.
    pub(crate) fn alert(&self, a: Alert, title: &str, body: &str) {
        let settings = match self.alert_settings() {
            Ok(s) => s,
            Err(e) => {
                // Loud, on this Mac: channels get nothing until it is fixed.
                self.inner.notifier.notify("Alert settings cannot be read", &e.to_string());
                core::Settings::default()
            }
        };
        let now = self.now();
        let urgency = core::urgency(&a, now);
        let critical = urgency == core::Urgency::Critical;
        let shown = !settings.macos_muted.contains(&a.kind);
        let mac_route = self.route_for(urgency, &settings.macos_when, &settings.macos_quiet, now);
        // A daily Mac (#31) shows a non-critical alert in its summary instead; quiet hours and low
        // urgency hold it for their own release. With a snooze in play, "at once" waits for the
        // check below, which needs the database.
        let snooze_defer = shown && mac_route == core::Route::Now && self.inner.snoozing.load(std::sync::atomic::Ordering::SeqCst);
        // A waiting draft is shown on the desktop with its buttons (#72) when the owner turned that on: the
        // notification is made where the database can be asked (quiet hours and snoozes are checked there),
        // and falls back to this plain one when it is not offered.
        let draft =
            (a.kind == AlertKind::Approval).then(|| a.link.as_deref().and_then(|l| l.strip_prefix("inbox/")).map(str::to_string)).flatten();
        let buttons = shown && mac_route == core::Route::Now && settings.macos_decide && draft.is_some();
        let defer = snooze_defer || buttons;
        if shown && mac_route == core::Route::Now && !defer {
            // With `notifications: false` the notifier only records, as before.
            self.inner.notifier.notify(title, body);
        }
        let mac = shown && self.registry().settings.notifications;
        let routed: Vec<(ChannelKind, Channel, core::Route)> = settings
            .channels
            .into_iter()
            .filter(|(_, c)| c.kinds.contains(&a.kind))
            .map(|(k, c)| {
                let route = self.route_for(urgency, &c.when, &c.quiet, now);
                (k, c, route)
            })
            .collect();
        let e = self.clone();
        let (title, body) = (title.to_string(), body.to_string());
        let task = async move {
            // A row the owner snoozed is left alone, but a critical alert about it still goes unless
            // they said otherwise: snoozing changes what the list shows and what is routine, never
            // what is urgent.
            let silenced = e.alert_silenced(&a).await;
            if silenced {
                tracing::debug!("an alert about a snoozed row was recorded and not sent");
            } else if let (true, Some(d)) = (buttons, &draft) {
                // In a task of its own: a notification service that is slow to answer (each step may take seconds)
                // never holds up the record or the chats' offers below. When it is not offered the plain
                // notification goes, as before.
                let (e, d, title, body) = (e.clone(), d.clone(), title.clone(), body.clone());
                let engine = e.clone();
                engine.spawn_background(async move {
                    if !matches!(e.offer_desktop(&d, now).await, Ok(crate::remote::Offered::Handled | crate::remote::Offered::Lost)) {
                        e.inner.notifier.notify(&title, &body);
                    }
                });
            } else if defer {
                e.inner.notifier.notify(&title, &body);
            }
            let (mac, routed) = if silenced { (false, Vec::new()) } else { (mac, routed) };
            let mut to: Vec<String> = match (mac, mac_route) {
                (true, core::Route::Now) => vec!["macos".into()],
                (true, core::Route::Summary) => vec!["macos (summary)".into()],
                (true, core::Route::Digest) => vec!["macos (low)".into()],
                (true, core::Route::Quiet) => vec!["macos (quiet)".into()],
                _ => vec![],
            };
            to.extend(routed.iter().map(|(k, _, r)| match r {
                core::Route::Now => k.as_str().to_string(),
                core::Route::Summary => format!("{k} (summary)"),
                core::Route::Digest => format!("{k} (digest)"),
                core::Route::Quiet => format!("{k} (quiet)"),
            }));
            let row = AlertRow {
                id: new_id(),
                at: e.now(),
                kind: a.kind,
                automation: a.automation.clone(),
                link: a.link.clone(),
                text: core::outward(&a, &e.alert_base()),
                sent_to: to,
                rules: a.rules.clone(),
                count: a.count,
            };
            let id = row.id.clone();
            if mac {
                e.friction_notification("macos", a.kind.as_str(), a.link.as_deref(), mac_route != core::Route::Now, critical);
            }
            // A waiting draft is offered in the chats set up to decide (#43), in
            // place of the plain alert there; that message is the notification, counted
            // once, by whichever of the two sends it. Never during quiet hours or for the digest:
            // a button is minted only when it can be answered, and a held one is minted fresh when
            // the hours end (`release_held`), so a draft never has two live buttons.
            let offers = |ch: &Channel, r: core::Route| {
                draft.is_some() && ch.interactive.is_some() && matches!(r, core::Route::Now | core::Route::Summary)
            };
            for (channel, ch, route) in &routed {
                if !offers(ch, *route) {
                    e.friction_notification(channel.as_str(), a.kind.as_str(), a.link.as_deref(), *route != core::Route::Now, critical);
                }
            }
            // Recorded first, so a delivery left waiting can be resumed; a
            // record that cannot be written (a full disk) still goes out.
            let saved = e.inner.store.save_alert(row).await.is_ok();
            if !saved && mac && mac_route != core::Route::Now {
                // Its summary is built from the record: without one, show it now.
                e.inner.notifier.notify(&title, &body);
            }
            for (channel, ch, route) in routed {
                if let (Some(d), true) = (&draft, offers(&ch, route)) {
                    // Offered, or the offer is another caller's to make or to fall back from (the claimer of the
                    // alert's row delivers its plain alert when its post fails).
                    let found = e.offer_remote(d, channel, now, crate::remote::Offering::Alert { id: &id, alert: &a, route }).await;
                    if matches!(found, Ok(crate::remote::Offered::Handled | crate::remote::Offered::Lost)) {
                        continue;
                    }
                    // Not offered at all: the plain alert is the notification, if this call takes the row for it.
                    if e.deliver_route(&id, &a, channel, &ch.secret, route, true).await {
                        e.friction_notification(channel.as_str(), a.kind.as_str(), a.link.as_deref(), route != core::Route::Now, critical);
                        // The delivery check may have finished while this message was being sent: it found the row claimed and left it
                        // (it never waits on a claim). Now that the row is settled the upgrade is asked again, once: it offers if the
                        // draft is checked by now, and does nothing if it is not (the check then finds the settled row itself).
                        let _ = e.offer_remote(d, channel, now, crate::remote::Offering::Check).await;
                    }
                    continue;
                }
                e.deliver_route(&id, &a, channel, &ch.secret, route, false).await;
            }
            e.inner.bus.publish("alert", Some(&id));
        };
        if !self.spawn_background(task) {
            tracing::warn!("an alert could not be recorded outside the runtime");
        }
    }

    /// Send or hold one alert for one channel as its route says: by taking the one row of this alert and channel. True
    /// when this call took it (and so delivers or holds it); false when it was taken already, and nothing is delivered.
    /// `unoffered`: no offer was tried for it (the draft was still being checked), so the delivery check may upgrade it.
    pub(crate) async fn deliver_route(
        &self,
        id: &str,
        a: &Alert,
        channel: ChannelKind,
        secret: &Secret,
        route: core::Route,
        unoffered: bool,
    ) -> bool {
        match route {
            core::Route::Now => self.deliver_new(id, a, channel, secret, unoffered).await,
            core::Route::Summary => self.hold(id, a, channel, "digest").await,
            core::Route::Digest => self.hold(id, a, channel, "low").await,
            core::Route::Quiet => self.hold(id, a, channel, "quiet").await,
        }
    }

    /// A token for one claim of a row: this engine's id and a fresh one, so a sweeper in this very engine is told from the holder it
    /// takes over from, and "this engine's" is still a prefix away.
    pub(crate) fn claim_token(&self) -> String {
        format!("{}:{}", self.inner.holder, new_id())
    }

    /// The row of this alert and channel as a new delivery in `state`.
    fn delivery_of(&self, alert_id: &str, a: &Alert, channel: ChannelKind, state: &str) -> Delivery {
        Delivery {
            id: new_id(),
            alert_id: alert_id.to_string(),
            channel,
            kind: a.kind,
            state: state.into(),
            attempts: 0,
            code: 0,
            at: self.now(),
            next_try: None,
            automation: a.automation.clone(),
        }
    }

    /// A delivery that waits (#31, #50): for the channel's summary (`digest`), for the digest because it
    /// is low urgency (`low`), or for quiet hours to end (`quiet`). No cap, nothing sent now, kept in the
    /// database so a restart loses none. True when this call made the row.
    async fn hold(&self, alert_id: &str, a: &Alert, channel: ChannelKind, state: &str) -> bool {
        matches!(
            self.inner.store.open_slot(self.delivery_of(alert_id, a, channel, state), &self.claim_token(), false).await,
            Ok(hangar_store::Slot::Won(_))
        )
    }

    /// Whether a non-critical delivery of this kind to this channel is held back by the hour's cap. Counting and recording
    /// happen under one lock (the caller holds it), so a burst cannot slip past the cap.
    async fn capped(&self, a: &Alert, channel: ChannelKind) -> bool {
        let since = self.now() - chrono::Duration::hours(1);
        let used = self.inner.store.capped_since(channel, a.kind, since).await.unwrap_or(0);
        core::urgency(a, self.now()) != core::Urgency::Critical && used >= core::PER_KIND_HOUR
    }

    /// One delivery, within the hour's cap for its kind (critical kinds are never held back): the row is made as
    /// `pending` (claimed by this engine) or `suppressed`, and only the call that made it sends. True when it did.
    async fn deliver_new(&self, alert_id: &str, a: &Alert, channel: ChannelKind, secret: &Secret, unoffered: bool) -> bool {
        let store = &self.inner.store;
        let token = self.claim_token();
        let d = {
            let _gate = self.inner.alert_gate.lock().await;
            let state = if self.capped(a, channel).await { "suppressed" } else { "pending" };
            let d = self.delivery_of(alert_id, a, channel, state);
            match store.open_slot(d.clone(), &token, unoffered).await {
                Ok(hangar_store::Slot::Won(_)) if state == "pending" => d,
                Ok(hangar_store::Slot::Won(_)) => return true,
                _ => return false,
            }
        };
        let held = store.held_back(channel, a.kind).await.unwrap_or(0);
        self.attempt(d, a, secret, held, &token).await;
        true
    }

    /// The claimer of a row finishes its plain message (an offer that could not be posted, an abandoned claim): by the
    /// route, as a first delivery would be, under the claim it holds, from `from`. Only the holder moves the row.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn finish_plain(
        &self,
        row: &str,
        alert_id: &str,
        from: &str,
        a: &Alert,
        channel: ChannelKind,
        ch: &Channel,
        route: core::Route,
        me: &str,
    ) {
        let store = &self.inner.store;
        match route {
            core::Route::Now => {
                let _gate = self.inner.alert_gate.lock().await;
                if self.capped(a, channel).await {
                    let _ = store.step(row, me, from, "suppressed", true).await;
                    return;
                }
                if !store.step(row, me, from, "pending", false).await.unwrap_or(false) {
                    return;
                }
            }
            core::Route::Summary | core::Route::Digest | core::Route::Quiet => {
                let to = match route {
                    core::Route::Summary => "digest",
                    core::Route::Digest => "low",
                    _ => "quiet",
                };
                let _ = store.step(row, me, from, to, true).await;
                return;
            }
        };
        let held = store.held_back(channel, a.kind).await.unwrap_or(0);
        let mut d = self.delivery_of(alert_id, a, channel, "pending");
        d.id = row.to_string();
        self.attempt(d, a, &ch.secret, held, me).await;
    }

    /// Send one delivery, with retries; record the outcome and the channel's
    /// status. `held`: the alerts of this kind the cap held back, told here
    /// and marked told only once this one is sent. The row is `pending` under this engine's claim: only this call settles it.
    async fn attempt(&self, mut d: Delivery, a: &Alert, secret: &Secret, held: usize, token: &str) {
        let (url, body) = secret.request(a, &self.alert_base(), &self.now().to_rfc3339(), held);
        let req = SendRequest { host: secret.host(), url, body };
        let mut code = 0u16;
        let mut gone = false;
        while d.attempts < ATTEMPTS {
            // A channel removed or replaced meanwhile gets nothing more. A
            // settings file that cannot be read says nothing about the
            // channels: the retry goes on with the secret it has (#40 Y3-F10).
            if d.attempts > 0 && self.alert_settings().is_ok_and(|s| s.channels.get(&d.channel).map(|c| &c.secret) != Some(secret)) {
                gone = true;
                break;
            }
            d.attempts += 1;
            code = self.inner.alert_sender.send(req.clone()).await.unwrap_or(0);
            // Done: sent, or refused for good (a revoked webhook will not come back).
            let final_refusal = (400..500).contains(&code) && code != 408 && code != 429;
            if (200..300).contains(&code) || final_refusal {
                break;
            }
            if d.attempts < ATTEMPTS {
                let wait = BACKOFF[(d.attempts as usize - 1).min(BACKOFF.len() - 1)];
                self.retry_pause(wait).await;
            }
        }
        // A 2xx means the channel accepted it. A Teams workflow answers 202
        // before it posts, and a later failure there never comes back; the
        // page says so rather than claiming it was seen.
        let ok = (200..300).contains(&code);
        let state = if gone {
            "dropped"
        } else if ok {
            "sent"
        } else {
            "failed"
        };
        let _ = self.inner.store.settle(&d.id, token, state, d.attempts, u32::from(code)).await;
        if gone {
            return;
        }
        if ok && held > 0 {
            let _ = self.inner.store.settle_suppressed(d.channel, d.kind).await;
        }
        self.note_channel(d.channel, code).await;
    }

    /// Record a send's outcome on its channel: last sent, or failing since
    /// (told once per failing spell, on this Mac only).
    pub(crate) async fn note_channel(&self, channel: ChannelKind, code: u16) {
        let ok = (200..300).contains(&code);
        let mut st = self.inner.store.channel_status(channel).await.unwrap_or_default();
        st.last_code = Some(u32::from(code));
        if ok {
            st.last_sent = Some(self.now());
            st.failing_since = None;
            st.told = false;
        } else {
            st.failing_since = st.failing_since.or(Some(self.now()));
            if self.inner.store.claim_channel_told(channel).await.unwrap_or(false) {
                // Never an alert to itself: this Mac only, once per failing spell.
                self.inner.notifier.notify(
                    &format!("Alerts to {} are failing", channel),
                    &format!(
                        "The last one got {}. Alerts wait on the Alerts page; check the channel there.",
                        if code == 0 { "no answer".to_string() } else { format!("HTTP {code}") }
                    ),
                );
            }
            st.told = true;
        }
        let _ = self.inner.store.set_channel_status(channel, st).await;
        self.inner.bus.publish("alert", None);
    }

    /// Send `req` with retries, as an alert is: the HTTP status, or 0.
    pub(crate) async fn send_retrying(&self, req: SendRequest) -> u16 {
        let mut code = 0u16;
        for attempt in 1..=ATTEMPTS {
            code = self.inner.alert_sender.send(req.clone()).await.unwrap_or(0);
            let final_refusal = (400..500).contains(&code) && code != 408 && code != 429;
            if (200..300).contains(&code) || final_refusal {
                break;
            }
            if attempt < ATTEMPTS {
                let wait = BACKOFF[(attempt as usize - 1).min(BACKOFF.len() - 1)];
                self.retry_pause(wait).await;
            }
        }
        code
    }

    /// What waits is sent when it is due at `now` (#31, #50), one message per channel and pass, folded
    /// from everything held for it:
    /// - the digest: each daily channel at its time (the one digest time, when the owner set it, for
    ///   all of them), low urgency alerts at that time too (09:00 unless set), once per local day, the
    ///   same counts for every channel; a channel switched to "at once" with alerts still waiting, at
    ///   once;
    /// - what quiet hours held, as soon as they are over, including after a Hangar that was stopped
    ///   through their end (the first pass after the start).
    ///
    /// Nothing goes while the target's quiet hours run (the digest is never critical). Claimed before
    /// sending, settled after; one that did not go waits again and is retried after 15 minutes, then
    /// hourly. This Mac's, as one notification. Returns how many went.
    pub async fn send_digests_at(&self, now: chrono::DateTime<chrono::Local>) -> usize {
        let Ok(settings) = self.alert_settings() else { return 0 };
        let store = &self.inner.store;
        let now_utc = now.with_timezone(&Utc);
        let digest_at = |own: Option<chrono::NaiveTime>| settings.digest_time().or(own);
        let default_at = chrono::NaiveTime::parse_from_str(core::DEFAULT_DIGEST_AT, "%H:%M").unwrap_or_default();
        let mut channels: std::collections::BTreeSet<ChannelKind> =
            settings.channels.iter().filter(|(_, c)| digest_at(c.when.at()).is_some()).map(|(k, _)| *k).collect();
        channels.extend(store.channels_waiting().await.unwrap_or_default());
        channels.extend(store.channels_low().await.unwrap_or_default());
        channels.extend(store.channels_quiet().await.unwrap_or_default());
        let base = self.alert_base();
        // One token for the whole pass: its claims renew together, and a row it offers stays its own.
        let pass = self.claim_token();
        self.away_upkeep(now_utc).await;
        // After being away every channel has one message to say the owner is back, also with nothing held.
        channels.extend(
            self.back_due(now_utc).await.iter().filter_map(|t| t.parse::<ChannelKind>().ok()).filter(|k| settings.channels.contains_key(k)),
        );
        let mut waiting: Option<usize> = None;

        // Phase 1: claim. Each channel's due rows move to `digesting` under a batch, durably, before anything is
        // sent. Every row is checked against what is true now: a draft decided, expired or snoozed meanwhile, a
        // hold released, a disk with room again no longer needs saying, and is dropped (it is settled with the
        // rest, never left behind).
        let mut claims: Vec<Claim> = Vec::new();
        for ch in channels {
            // A removed channel's waiting alerts were dropped with it.
            let Some(c) = settings.channels.get(&ch) else { continue };
            let st = store.digest_state(ch.as_str()).await.unwrap_or_default();
            // What became critical while held goes out at once: a digest's backoff is about the digest.
            self.promote_critical(ch, c, now_utc).await;
            if st.retry.is_some_and(|r| r > now_utc) {
                continue;
            }
            // Nothing else is sent while the channel is held (its quiet hours or away mode); it all waits, in the
            // database.
            if self.hold_for(&c.quiet, now_utc).held {
                continue;
            }
            // The one message that says the owner is back (#71), claimed in the database before anything is sent.
            let back = self.claim_back(ch.as_str(), now_utc).await;
            let at = digest_at(c.when.at());
            // `claim_day`: the digest is due, so its day is recorded; a channel at once with only
            // old summary rows waiting gets them without using up the day.
            let (mut states, claim_day) = match at {
                Some(at) if core::digest_due(at, now.naive_local(), st.on) => (vec!["digest", "low", "suppressed"], true),
                Some(_) => (vec![], false),
                None if core::digest_due(default_at, now.naive_local(), st.on) => (vec!["digest", "low", "suppressed"], true),
                None => (vec!["digest", "suppressed"], false),
            };
            states.push("quiet");
            // The batch says whether it used up the day, so an undone claim (a restart) reopens the day only
            // when this one did: releasing what quiet hours held never makes a second summary.
            let batch = format!("{}:{}", if claim_day { "day" } else { "nod" }, new_id());
            let rows = {
                let _gate = self.inner.alert_gate.lock().await;
                store.claim_held_by(ch, &batch, &states, claim_day.then(|| now.date_naive()), &pass).await.unwrap_or_default()
            };
            if rows.is_empty() && back.is_none() {
                continue; // nothing that day: nothing is sent
            }
            let mut keep = Vec::with_capacity(rows.len());
            for r in &rows {
                let row = store.get_alert(&r.alert_id).await.ok().flatten();
                if let Some(row) = &row
                    && !self.held_applies(row).await
                {
                    // Not said any more (decided, expired, snoozed): settled as dropped by its claimer, not as told.
                    let _ = store.step(&r.id, &pass, "digesting", "dropped", true).await;
                    continue;
                }
                // A draft that still waits is offered fresh in a chat that can decide, once (`offer_remote` keeps one
                // live offer per draft): that message is its notification, so it is left out of the folded one.
                if r.kind == AlertKind::Approval && c.interactive.is_some() && self.reoffer(row.as_ref(), &r.id, &pass, ch, now_utc).await {
                    continue;
                }
                keep.push(r.clone());
            }
            claims.push(Claim { ch, c: c.clone(), st, batch, rows: keep, back });
        }

        // The pass has claimed everything it will send: its leases start again before the first send.
        let _ = store.touch_held(&pass).await;

        // The Mac's rows are read once, by id, under the same checks.
        let mac = self.read_mac_held(&settings, now).await;

        // Phase 2: one digest. Its counts are exactly the rows this pass claimed (every channel's and the Mac's,
        // each alert once), so nothing already shown and nothing claimed-but-uncounted is in them.
        let mut digest_rows: std::collections::BTreeMap<String, (AlertKind, Option<String>)> = Default::default();
        for cl in &claims {
            for r in cl.rows.iter().filter(|r| r.held_as != "quiet") {
                digest_rows.insert(r.alert_id.clone(), (r.kind, r.automation.clone()));
            }
        }
        for r in mac.digest_rows() {
            digest_rows.insert(r.id.clone(), (r.kind, r.automation.clone()));
        }

        // Phase 3: send and settle, one message per channel. A stop between the send and the settling puts the
        // rows back (`reset_digesting`) and they go again: at least once, never lost, and a message can rarely
        // arrive twice.
        let mut sent = 0;
        for cl in claims {
            let digest = cl.rows.iter().any(|r| r.held_as != "quiet");
            let mut all = digest_rows.clone();
            for r in &cl.rows {
                all.entry(r.alert_id.clone()).or_insert((r.kind, r.automation.clone()));
            }
            // A quiet-only message counts its own rows; a digest counts the one digest's.
            let rows: Vec<(AlertKind, Option<String>)> =
                if digest { all.values().cloned().collect() } else { cl.rows.iter().map(|r| (r.kind, r.automation.clone())).collect() };
            let counts = core::digest_counts(&rows);
            let nothing = cl.rows.is_empty() && cl.back.is_none();
            // Every claim of the pass starts its lease again before each channel's send and after it: a pass over several
            // channels may outlast one lease.
            let _ = store.touch_held(&pass).await;
            let mut code = 200;
            if !nothing {
                let since = cl.st.at.map(|t| hangar_core::why::since_text(&t.with_timezone(&chrono::Local), &now));
                let (url, body) = if cl.back.is_some() {
                    let waiting = match waiting {
                        Some(n) => n,
                        None => *waiting.insert(self.back_waiting().await),
                    };
                    cl.c.secret.back_request(&counts, waiting, &base, &self.now().to_rfc3339())
                } else if digest {
                    cl.c.secret.digest_request(&counts, since.as_deref(), &base, &self.now().to_rfc3339())
                } else {
                    cl.c.secret.quiet_request(&counts, &base, &self.now().to_rfc3339())
                };
                code = self.send_retrying(SendRequest { host: cl.c.secret.host(), url, body }).await;
            }
            let ok = (200..300).contains(&code);
            let refused = (400..500).contains(&code) && code != 408 && code != 429;
            let wait = if cl.st.retry.is_some() { chrono::Duration::hours(1) } else { chrono::Duration::minutes(15) };
            let outcome = if ok {
                hangar_store::DigestOutcome::Sent
            } else if refused {
                hangar_store::DigestOutcome::Refused
            } else {
                hangar_store::DigestOutcome::Retry(now_utc + wait)
            };
            let _ = store.finish_batch(cl.ch, &cl.batch, outcome, self.now(), digest).await;
            let _ = store.touch_held(&pass).await;
            if let Some(episode) = cl.back.as_deref() {
                // Sent (or refused for good), or due again for the next pass when the post failed and the rows are back.
                self.finish_back(episode, cl.ch.as_str(), ok || refused).await;
            }
            if !nothing {
                self.note_channel(cl.ch, code).await;
                if ok {
                    let how = if cl.back.is_some() {
                        "back"
                    } else if digest {
                        "digest"
                    } else {
                        "quiet"
                    };
                    self.friction_folded(cl.ch.as_str(), how, cl.rows.len());
                }
            }
            sent += usize::from(ok && !nothing);
        }
        let mac_counts: Vec<(AlertKind, Option<String>)> = digest_rows.values().cloned().collect();
        sent += self.show_mac_digests(now, &settings, &mac, &mac_counts).await;
        if sent > 0 {
            self.inner.bus.publish("alert", None);
        }
        sent
    }

    /// The alert a stored row was: its kind, its subject and the rules it declared.
    pub(crate) fn alert_of(row: &AlertRow) -> Alert {
        Alert {
            kind: row.kind,
            automation: row.automation.clone(),
            link: row.link.clone(),
            count: row.count,
            usd: None,
            rules: row.rules.clone(),
        }
    }

    /// Whether a held alert has stopped mattering, by the `lapses` rule it declared when it was raised. Release
    /// only reads this; it does not know what any kind of alert is about. A read that fails means it still matters.
    pub(crate) async fn lapsed(&self, rules: &core::Rules) -> bool {
        let store = &self.inner.store;
        match &rules.lapses {
            core::Lapse::Never => false,
            core::Lapse::DraftLeavesPending(id) => {
                store.get_draft(id).await.is_ok_and(|d| d.status != hangar_core::enums::DraftStatus::Pending)
            }
            core::Lapse::SuggestionDecided(id) => {
                store.get_suggestion(id).await.is_ok_and(|s| s.status != hangar_core::tune::SuggestionStatus::Pending)
            }
            core::Lapse::ProposalDecided(id) => store.get_proposal(id).await.is_ok_and(|p| {
                !matches!(p.status, hangar_core::analyse::ProposalStatus::Pending | hangar_core::analyse::ProposalStatus::Snoozed)
            }),
        }
    }

    /// Whether a held alert is still to be said when it is released (#50): it has not lapsed, and a snooze of its item
    /// does not hold it back. Both are read from what the alert declared.
    pub(crate) async fn held_applies(&self, row: &AlertRow) -> bool {
        !self.lapsed(&row.rules).await && !self.alert_silenced(&Self::alert_of(row)).await
    }

    /// An alert that became critical while it was held goes out as critical (#50): its urgency rule is read now, and
    /// when it says critical and the route for this target is "now" (quiet hours let critical through), it is sent at
    /// once, on its own, and its held record is settled. Run before the quiet-hours check, so it also breaks through
    /// hours that have not ended.
    async fn promote_critical(&self, ch: ChannelKind, c: &Channel, now: chrono::DateTime<Utc>) {
        let store = &self.inner.store;
        for (delivery, alert_id) in store.held_alerts(ch).await.unwrap_or_default() {
            let Some(row) = store.get_alert(&alert_id).await.ok().flatten() else { continue };
            let alert = Self::alert_of(&row);
            if core::urgency(&alert, now) != core::Urgency::Critical
                || self.route_for(core::Urgency::Critical, &c.when, &c.quiet, now) != core::Route::Now
                || !self.held_applies(&row).await
            {
                continue;
            }
            // The held row itself is claimed and sent: one record, one send (a stop in between leaves it `pending`, which the
            // start or the sweep sends again; never a second row that the release would send as well).
            let token = self.claim_token();
            if !store.take(&delivery, &["digest", "low", "quiet"], "pending", &token, None).await.unwrap_or(false) {
                continue;
            }
            let mut d = self.delivery_of(&alert_id, &alert, ch, "pending");
            d.id = delivery;
            let held = store.held_back(ch, alert.kind).await.unwrap_or(0);
            self.attempt(d, &alert, &c.secret, held, &token).await;
        }
    }

    /// Offer a draft whose alert quiet hours held, fresh, in the chat (it is still pending, is not snoozed and the
    /// chat can carry the decision), on the row this pass claimed; true when it is offered now or already was.
    async fn reoffer(&self, row: Option<&AlertRow>, delivery: &str, token: &str, channel: ChannelKind, at: chrono::DateTime<Utc>) -> bool {
        let Some(draft) = row.and_then(|r| r.link.as_deref()).and_then(|l| l.strip_prefix("inbox/")) else { return false };
        // A failed post leaves the row in the pass (`false`): the folded message carries it. Lost: the row was not this
        // pass's any more, and stays where it is.
        matches!(
            self.offer_remote(draft, channel, at, crate::remote::Offering::Release { row: delivery, token }).await,
            Ok(crate::remote::Offered::Handled)
        )
    }

    /// This Mac's side of [`Self::promote_critical`]: a held alert whose urgency rule now says critical is shown at once,
    /// on its own, unless this Mac's quiet hours opted out of critical alerts.
    async fn promote_mac_critical(&self, settings: &core::Settings, now: chrono::DateTime<Utc>) {
        let store = &self.inner.store;
        if self.route_for(core::Urgency::Critical, &settings.macos_when, &settings.macos_quiet, now) != core::Route::Now {
            return;
        }
        for tag in ["macos (summary)", "macos (low)", "macos (quiet)"] {
            for row in store.mac_held_tag(tag).await.unwrap_or_default() {
                if core::urgency(&Self::alert_of(&row), now) != core::Urgency::Critical || !self.held_applies(&row).await {
                    continue;
                }
                // Shown first, released after: a stop between shows it again, never loses it.
                self.inner.notifier.notify(row.kind.label(), &row.text);
                let _ = store.mac_release(vec![row.id.clone()], self.now()).await;
            }
        }
    }

    /// The alerts held for this Mac that are due now, by id: its summary's (#31), the digest's low ones and what
    /// its quiet hours held, each checked against what is true now.
    async fn read_mac_held(&self, settings: &core::Settings, now: chrono::DateTime<chrono::Local>) -> MacHeld {
        let store = &self.inner.store;
        let now_utc = now.with_timezone(&Utc);
        let mut mac = MacHeld::default();
        self.promote_mac_critical(settings, now_utc).await;
        if self.hold_for(&settings.macos_quiet, now_utc).held {
            return mac;
        }
        let st = store.digest_state(hangar_store::MAC_CHANNEL).await.unwrap_or_default();
        mac.at = settings.digest_time().filter(|_| settings.macos_when.at().is_some()).or(settings.macos_when.at());
        mac.summary_at = st.at;
        mac.summary_due = match mac.at {
            Some(at) => core::digest_due(at, now.naive_local(), st.on),
            None => true,
        };
        let default_at = chrono::NaiveTime::parse_from_str(core::DEFAULT_DIGEST_AT, "%H:%M").unwrap_or_default();
        let low_state = store.digest_state(hangar_store::MAC_LOW).await.unwrap_or_default();
        mac.low_at = low_state.at;
        mac.low_due = core::digest_due(settings.digest_time().unwrap_or(default_at), now.naive_local(), low_state.on);
        for (tag, due, into) in [("macos (summary)", mac.summary_due, 0), ("macos (low)", mac.low_due, 1), ("macos (quiet)", true, 2)] {
            if !due {
                continue;
            }
            for row in store.mac_held_tag(tag).await.unwrap_or_default() {
                let (read, applies) = (row.id.clone(), self.held_applies(&row).await);
                let bucket = match into {
                    0 => &mut mac.summary,
                    1 => &mut mac.low,
                    _ => &mut mac.quiet,
                };
                bucket.0.push(read);
                if applies {
                    bucket.1.push(row);
                }
            }
        }
        // A draft the hold (quiet hours or away mode) kept is offered fresh on the desktop notification once the
        // hold is over (#72), as in a chat; that notification is its own, so it is left out of the folded one. All at
        // once: a notification service that is slow answers for each draft in the same few seconds, not one after
        // another.
        let offered = futures::future::join_all(mac.quiet.1.iter().map(|r| self.reoffer_desktop(r, now_utc))).await;
        let mut offered = offered.into_iter();
        mac.quiet.1.retain(|_| !offered.next().unwrap_or(false));
        mac
    }

    /// This Mac's side of [`Self::send_digests_at`]: its daily summary and the low-urgency alerts as one
    /// notification (at the one digest time), and what its quiet hours held as another (once they end). Shown
    /// first, then recorded by id: a stop in between shows it again, once; never lost. An alert saved while it was
    /// shown is simply still waiting for the next one.
    async fn show_mac_digests(
        &self,
        now: chrono::DateTime<chrono::Local>,
        settings: &core::Settings,
        mac: &MacHeld,
        counts: &[(AlertKind, Option<String>)],
    ) -> usize {
        let store = &self.inner.store;
        let base = self.alert_base();
        let at = self.now();
        let mut sent = 0;
        // After being away this Mac says once that the owner is back, folding in what its hold kept (#71).
        let now_utc = now.with_timezone(&Utc);
        let back = if self.hold_for(&settings.macos_quiet, now_utc).held { None } else { self.claim_back(crate::away::MAC, now_utc).await };
        let n = mac.summary.1.len() + mac.low.1.len();
        if n > 0 {
            let since = mac.summary_at.map(|t| hangar_core::why::since_text(&t.with_timezone(&chrono::Local), &now));
            self.inner.notifier.notify(
                &format!(
                    "Hangar: {n} alert{} {}",
                    if n == 1 { "" } else { "s" },
                    since.map_or("today".to_string(), |s| format!("since {s}"))
                ),
                &core::digest_text(&core::digest_counts(counts), None, &base),
            );
            self.friction_folded("macos", "digest", n);
            sent += 1;
        }
        if mac.summary_due && (!mac.summary.0.is_empty() || mac.at.is_some()) {
            let when = if mac.summary.0.is_empty() { mac.summary_at.unwrap_or(at) } else { at };
            let _ = store.mac_shown(hangar_store::MAC_CHANNEL, mac.summary.0.clone(), when, Some(now.date_naive())).await;
        }
        if mac.low_due {
            let when = if mac.low.0.is_empty() { mac.low_at.unwrap_or(at) } else { at };
            let _ = store.mac_shown(hangar_store::MAC_LOW, mac.low.0.clone(), when, Some(now.date_naive())).await;
        }
        let own = core::digest_counts(&mac.quiet.1.iter().map(|r| (r.kind, r.automation.clone())).collect::<Vec<_>>());
        let k = mac.quiet.1.len();
        if let Some(episode) = &back {
            let waiting = self.back_waiting().await;
            self.inner.notifier.notify("Hangar: welcome back", &core::back_text(&own, waiting, &base));
            // Shown, then marked: a stop in between shows it again at the next start, never not at all.
            self.finish_back(episode, crate::away::MAC, true).await;
            self.friction_folded("macos", "back", k);
            sent += 1;
        } else if !mac.quiet.1.is_empty() {
            self.inner.notifier.notify(
                &format!("Hangar: {k} alert{} held during quiet hours", if k == 1 { "" } else { "s" }),
                &core::quiet_text(&own, &base),
            );
            self.friction_folded("macos", "quiet", k);
            sent += 1;
        }
        if !mac.quiet.0.is_empty() {
            let _ = store.mac_shown(hangar_store::MAC_QUIET, mac.quiet.0.clone(), at, None).await;
        }
        sent
    }
}

impl<S: crate::Scope> Engine<S> {
    /// The pause before sending an alert again after `secs` seconds; none when the sender is a test's.
    async fn retry_pause(&self, secs: u64) {
        if self.inner.fast_alerts {
            tokio::task::yield_now().await;
        } else {
            self.inner.clock.sleep(Duration::from_secs(secs)).await;
        }
    }
}

impl Engine {
    /// From `tick`: the day's summaries, at most one pass at a time, never
    /// holding up the scheduler.
    pub(crate) fn spawn_digests(&self) {
        if self.inner.digesting.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        /// Clears the flag however the pass ends, a panic included.
        struct Done(Engine);
        impl Drop for Done {
            fn drop(&mut self) {
                self.0.inner.digesting.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let done = Done(self.clone());
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move {
                done.0.send_digests_at(done.0.clock().local()).await;
                done.0.send_recap_at(done.0.clock().local()).await;
                done.0.return_snoozes(done.0.now()).await;
                drop(done);
            });
        }
    }
}

impl<S: crate::Scope> Engine<S> {
    /// Remove request folders (each holds a URL and a token) that a stopped
    /// Hangar left behind: those not touched for five minutes. Returns how many.
    pub fn sweep_alert_scratch(&self) -> usize {
        let dir = self.layout().root().join(hangar_core::layout::STATE_DIR).join("scratch").join("alerts");
        let Ok(entries) = std::fs::read_dir(&dir) else { return 0 };
        let mut n = 0;
        for e in entries.flatten() {
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= STALE_SCRATCH);
            if old && std::fs::remove_dir_all(e.path()).is_ok() {
                n += 1;
            }
        }
        n
    }

    /// At startup (`serve`), before the scheduler starts: put back what a stopped Hangar had claimed. Awaited before any
    /// pass can run, so a pass never holds a row this flips back (the resets would otherwise race the scheduler's first
    /// digest pass).
    pub async fn prepare_alerts(&self) {
        self.sweep_alert_scratch();
        self.load_snoozing().await;
        // A summary claimed but not settled when it stopped is sent again.
        let _ = self.inner.store.reset_digesting().await;
        // A "you are back" message a stopped process was sending may or may not have gone: it is sent again (#71).
        let _ = self.inner.store.reset_away_back().await;
        // A recap a stopped process was sending may or may not have gone: it is tried again.
        self.reset_recaps().await;
        // The pre-#68 copies of the delivery tables go once they are 30 days old.
        let _ = self.inner.store.drop_expired_copies().await;
    }

    /// [`Self::prepare_alerts`], then send what is waiting: the whole of a start, for a caller that has no scheduler
    /// to order it against.
    pub async fn resume_alerts(&self) -> usize {
        self.prepare_alerts().await;
        self.send_pending_alerts().await
    }

    /// Send what a stopped Hangar left waiting for a channel: every plain send claimed and never settled, except one this engine is
    /// making now (its token starts with this engine's id, so a resumer never takes it and sends it twice).
    ///
    /// The resets of [`Self::prepare_alerts`] and this one take claims whatever their age, which is safe because they run at a
    /// start, before the scheduler's first pass and under the home's lock, so no live claim of this home's server exists. The one
    /// narrow case it does not close: a foreground command (`hangar run`) on the same home that holds a `pending` claim at the very
    /// moment `serve` starts has that send taken over and made again (at-least-once, never lost); every later sweep takes only
    /// claims past their lease.
    pub async fn send_pending_alerts(&self) -> usize {
        self.resend_pending(self.now() + chrono::Duration::hours(1), Some(&format!("{}:", self.inner.holder))).await
    }

    /// Send again the plain messages claimed before `cutoff` and never settled, except claims whose token starts with
    /// `not_held_by` (the engine's id and the colon that ends it, so one id is never taken for the start of another): each row is taken over by a compare-and-set on its holder and claim time, so of two senders only one sends it.
    pub(crate) async fn resend_pending(&self, cutoff: chrono::DateTime<Utc>, not_held_by: Option<&str>) -> usize {
        // A settings file that cannot be read says nothing about the channels:
        // what waits stays waiting for the next start, instead of being
        // dropped as if its channel were gone (#40 Y3-F10).
        let settings = match self.alert_settings() {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("alerts waiting for a channel stay waiting: {e}");
                return 0;
            }
        };
        let store = &self.inner.store;
        let token = self.claim_token();
        let pending = store.take_stale(&["pending"], cutoff, &token, not_held_by).await.unwrap_or_default();
        let mut n = 0;
        for taken in pending {
            let d = taken.delivery;
            let row = store.get_alert(&d.alert_id).await.ok().flatten();
            let (Some(ch), Some(row)) = (settings.channels.get(&d.channel), row) else {
                let _ = store.settle(&d.id, &token, "dropped", d.attempts, d.code).await;
                continue;
            };
            let a = Alert { kind: row.kind, automation: row.automation, link: row.link, count: row.count, usd: None, rules: row.rules };
            let secret = ch.secret.clone();
            self.attempt(Delivery { attempts: 0, ..d }, &a, &secret, 0, &token).await;
            n += 1;
        }
        n
    }

    /// The Alerts page: channels (masked), the mutes, the kinds.
    pub async fn alerts_view(&self) -> AlertsView {
        let (s, problem) = match self.alert_settings() {
            Ok(s) => (s, None),
            Err(e) => (core::Settings::default(), Some(e.to_string())),
        };
        let mut channels = Vec::new();
        let targets: Vec<ChannelKind> = ChannelKind::targets().collect();
        for kind in &targets {
            let c = s.channels.get(kind);
            channels.push(ChannelView {
                channel: *kind,
                configured: c.is_some(),
                masked: c.map(|c| c.secret.masked()),
                kinds: c.map(|c| c.kinds.clone()).unwrap_or_default(),
                status: self.inner.store.channel_status(*kind).await.unwrap_or_default(),
                when: c.map(|c| c.when.clone()).unwrap_or_default(),
                waiting: self.inner.store.digest_waiting(*kind).await.unwrap_or(0),
                digest_at: self.inner.store.digest_state(kind.as_str()).await.ok().and_then(|d| d.at),
                interactive: self.interactive_view(*kind, c),
                quiet: c.map(|c| c.quiet.clone()).unwrap_or_default(),
                quiet_waiting: self.inner.store.quiet_waiting(*kind).await.unwrap_or(0),
            });
        }
        let macos_waiting = if matches!(s.macos_when, core::When::Daily(_)) {
            self.inner.store.mac_waiting_tag("macos (summary)").await.unwrap_or(0)
        } else {
            0
        };
        let macos_quiet_waiting = self.inner.store.mac_waiting_tag("macos (quiet)").await.unwrap_or(0);
        AlertsView {
            channels,
            macos_when: s.macos_when,
            macos_waiting,
            macos_quiet: s.macos_quiet,
            macos_quiet_waiting,
            digest_at: s.digest_at,
            macos_muted: s.macos_muted,
            notifications: self.registry().settings.notifications,
            desktop_decide: self.desktop_decide_view().await,
            problem,
            note: None,
            kinds: Kind::ALL.iter().map(|k| (*k, k.label())).collect(),
        }
    }

    /// Set up or change a channel. A secret of `None` keeps the stored one
    /// (changing its kinds only).
    pub async fn set_alert_channel(&self, channel: ChannelKind, secret: Option<Secret>, kinds: Vec<Kind>) -> Result<()> {
        self.set_alert_channel_with(channel, secret, kinds, None).await.map(|_| ())
    }

    /// [`Self::set_alert_channel`], with its timing (#31) in the same write. Returns
    /// a note when the change turned off deciding from the chat (#43), because
    /// the new address is not a private chat the owner alone is in.
    pub async fn set_alert_channel_with(
        &self,
        channel: ChannelKind,
        secret: Option<Secret>,
        kinds: Vec<Kind>,
        when: Option<core::When>,
    ) -> Result<Option<String>> {
        if let Some(w) = &when {
            w.validate().map_err(EngineError::Invalid)?;
        }
        let _one = self.inner.edits.lock().await;
        let mut s = self.alert_settings()?;
        let secret = match (secret, s.channels.get(&channel)) {
            (Some(sec), _) => {
                if sec.kind() != channel {
                    return Err(EngineError::Invalid(format!("that is not a {channel} channel")));
                }
                sec.validate().map_err(EngineError::Invalid)?;
                sec
            }
            (None, Some(c)) => c.secret.clone(),
            (None, None) => return Err(EngineError::Invalid(format!("{channel} is not set up yet"))),
        };
        let mut kinds = kinds;
        kinds.sort_by_key(|k| k.as_str());
        kinds.dedup();
        // Its timing (#31) is kept unless given.
        let when = when.unwrap_or_else(|| s.channels.get(&channel).map(|c| c.when.clone()).unwrap_or_default());
        // Deciding from the chat (#43) is kept when the secret or kinds change.
        // ...unless the new secret points Telegram at a group or a channel, which
        // has members the owner does not control: then it is turned off, and said.
        let old = s.channels.get(&channel).cloned();
        let mut interactive = old.as_ref().and_then(|c| c.interactive.clone());
        let mut note = None;
        if let (Some(core::Interactive::Telegram { owner }), Secret::Telegram { chat, .. }) = (&interactive, &secret)
            && (!crate::remote::telegram_chat_ok(chat) || chat != owner)
        {
            interactive = None;
            note = Some("Approving from Telegram was turned off: the chat is no longer your own private chat (its id must be your Telegram user id). Turn it on again once it is.".to_string());
        }
        let changed = old.as_ref().is_some_and(|o| o.secret != secret);
        let quiet = old.as_ref().map(|c| c.quiet.clone()).unwrap_or_default();
        s.channels.insert(channel, Channel { secret, kinds: kinds.clone(), when, interactive, quiet });
        self.save_alert_settings(&s)?;
        // A different bot or chat: what was offered cannot be answered any more. Its open
        // messages say so, with the credentials they were posted with.
        if let Some(was) = &old
            && (changed || note.is_some())
        {
            self.retire_offers(channel, was).await;
            self.inner.chat_state.wake.notify_one();
        }
        if let Some(why) = &note {
            self.audit("me", "alert.channel.interactive", format!("alerts:{channel}"), json!({ "enabled": false, "why": why })).await;
        }
        self.audit("me", "alert.channel.set", format!("alerts:{channel}"), json!({ "kinds": kinds, "when": s.channels[&channel].when }))
            .await;
        self.inner.bus.publish("alert", None);
        Ok(note)
    }

    /// Remove a channel and drop what waited for it.
    pub async fn remove_alert_channel(&self, channel: ChannelKind) -> Result<()> {
        let _one = self.inner.edits.lock().await;
        let mut s = self.alert_settings()?;
        let Some(was) = s.channels.remove(&channel) else {
            return Err(EngineError::NotFound(format!("{channel} is not set up")));
        };
        self.save_alert_settings(&s)?;
        self.inner.store.forget_channel(channel).await?;
        // Its open chat messages say so (with the credentials just removed) and their buttons are dead.
        self.retire_offers(channel, &was).await;
        self.inner.chat_state.wake.notify_one();
        self.audit("me", "alert.channel.removed", format!("alerts:{channel}"), json!({})).await;
        self.inner.bus.publish("alert", None);
        Ok(())
    }

    /// Send a fixed test message to a channel, through the same path.
    pub async fn test_alert_channel(&self, channel: ChannelKind) -> Result<u16> {
        let s = self.alert_settings()?;
        let c = s.channels.get(&channel).ok_or_else(|| EngineError::NotFound(format!("{channel} is not set up")))?;
        let (url, body) = c.secret.test_request(&self.alert_base(), &self.now().to_rfc3339());
        let code = self.inner.alert_sender.send(SendRequest { host: c.secret.host(), url, body }).await.unwrap_or(0);
        self.audit("me", "alert.channel.test", format!("alerts:{channel}"), json!({ "code": code })).await;
        if (200..300).contains(&code) {
            // A test that got through is the channel's last send: it is no longer failing.
            let mut st = self.inner.store.channel_status(channel).await.unwrap_or_default();
            st.last_code = Some(u32::from(code));
            st.last_sent = Some(self.now());
            st.failing_since = None;
            st.told = false;
            let _ = self.inner.store.set_channel_status(channel, st).await;
            self.inner.bus.publish("alert", None);
            Ok(code)
        } else {
            Err(EngineError::Conflict(if code == 0 { "nothing answered".into() } else { format!("the channel answered HTTP {code}") }))
        }
    }

    /// Kinds this Mac's notifications leave out.
    /// When a channel (or this Mac, `None`) gets alerts (#31). A channel
    /// switched to "at once" sends what waits on the next tick, as one summary.
    pub async fn set_alert_when(&self, channel: Option<ChannelKind>, when: core::When) -> Result<()> {
        when.validate().map_err(EngineError::Invalid)?;
        let _one = self.inner.edits.lock().await;
        let mut s = self.alert_settings()?;
        match channel {
            Some(ch) => s.channels.get_mut(&ch).ok_or_else(|| EngineError::NotFound(format!("{ch} is not set up")))?.when = when.clone(),
            None => s.macos_when = when.clone(),
        }
        self.save_alert_settings(&s)?;
        let subject = channel.map_or("macos".to_string(), |c| c.as_str().to_string());
        self.audit("me", "alert.channel.when", format!("alerts:{subject}"), json!({ "when": when })).await;
        self.inner.bus.publish("alert", None);
        Ok(())
    }

    /// Quiet hours for a channel (or this Mac, `None`), or none when `quiet` has no days (#50). Whether
    /// critical alerts break through is in it, and is the owner's explicit word.
    pub async fn set_alert_quiet(&self, channel: Option<ChannelKind>, quiet: core::Quiet) -> Result<()> {
        if quiet.is_on() || !quiet.days.is_empty() {
            quiet.validate().map_err(EngineError::Invalid)?;
        }
        let _one = self.inner.edits.lock().await;
        let mut s = self.alert_settings()?;
        match channel {
            Some(ch) => s.channels.get_mut(&ch).ok_or_else(|| EngineError::NotFound(format!("{ch} is not set up")))?.quiet = quiet.clone(),
            None => s.macos_quiet = quiet.clone(),
        }
        self.save_alert_settings(&s)?;
        let subject = channel.map_or("macos".to_string(), |c| c.as_str().to_string());
        self.audit("me", "alert.channel.quiet", format!("alerts:{subject}"), json!({ "quiet": quiet })).await;
        self.inner.bus.publish("alert", None);
        Ok(())
    }

    /// The one digest's time of day, for every channel and this Mac (#50); `None` goes back to
    /// 09:00 for low alerts and each daily channel's own time.
    pub async fn set_digest_at(&self, at: Option<String>) -> Result<()> {
        if let Some(t) = &at {
            core::When::Daily(t.clone()).validate().map_err(EngineError::Invalid)?;
        }
        let _one = self.inner.edits.lock().await;
        let mut s = self.alert_settings()?;
        s.digest_at = at.clone();
        self.save_alert_settings(&s)?;
        self.audit("me", "alert.digest.at", "alerts:digest".into(), json!({ "at": at })).await;
        self.inner.bus.publish("alert", None);
        Ok(())
    }

    pub async fn set_macos_muted(&self, muted: Vec<Kind>) -> Result<()> {
        let _one = self.inner.edits.lock().await;
        let mut s = self.alert_settings()?;
        s.macos_muted = muted;
        self.save_alert_settings(&s)?;
        self.audit("me", "alert.macos.muted", "alerts:macos".into(), json!({ "muted": s.macos_muted })).await;
        self.inner.bus.publish("alert", None);
        Ok(())
    }
}
