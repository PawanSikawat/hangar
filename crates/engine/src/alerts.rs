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
use hangar_core::alerts::{self as core, Alert, Channel, ChannelKind, Kind, Kind as AlertKind, Secret, Severity};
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
                ("PATH".to_string(), std::env::var("PATH").unwrap_or_default()),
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
    pub notifications: bool,
    pub kinds: Vec<(Kind, &'static str)>,
    /// Something the last change did that the owner should be told (#43), set by the route that made it.
    pub note: Option<String>,
}

impl Engine {
    fn alerts_path(&self) -> PathBuf {
        self.layout().root().join(hangar_core::layout::STATE_DIR).join(FILE)
    }

    /// The owner's alert settings: none when the file is missing; an error
    /// when it is there but cannot be read, so nothing writes over it.
    pub fn alert_settings(&self) -> Result<core::Settings> {
        match std::fs::read_to_string(self.alerts_path()) {
            Ok(t) => serde_json::from_str(&t).map_err(|e| {
                EngineError::Invalid(format!("state/{FILE} cannot be read ({e}); alerts go to this Mac only until it is fixed or removed"))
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

    /// Raise an alert: this Mac's notification (unless muted or off) with the
    /// full detail, the record in Hangar's own words, and a delivery to each
    /// channel routed its kind. Never waits on the network.
    pub(crate) fn alert(&self, a: Alert, title: &str, body: &str) {
        let settings = match self.alert_settings() {
            Ok(s) => s,
            Err(e) => {
                // Loud, on this Mac: channels get nothing until it is fixed.
                self.inner.notifier.notify("Alert settings cannot be read", &e.to_string());
                core::Settings::default()
            }
        };
        let shown = !settings.macos_muted.contains(&a.kind);
        // A daily Mac (#31) shows a non-critical alert in its summary instead.
        let mac_summary = shown && settings.macos_when.holds(a.kind);
        if shown && !mac_summary {
            // With `notifications: false` the notifier only records, as before.
            self.inner.notifier.notify(title, body);
        }
        let mac = shown && self.registry().settings.notifications;
        let routed: Vec<(ChannelKind, Channel)> = settings.channels.into_iter().filter(|(_, c)| c.kinds.contains(&a.kind)).collect();
        let e = self.clone();
        let (title, body) = (title.to_string(), body.to_string());
        let task = async move {
            let mut to: Vec<String> = match (mac, mac_summary) {
                (true, true) => vec!["macos (summary)".into()],
                (true, false) => vec!["macos".into()],
                _ => vec![],
            };
            to.extend(routed.iter().map(|(k, c)| if c.when.holds(a.kind) { format!("{k} (summary)") } else { k.as_str().to_string() }));
            let row = AlertRow {
                id: new_id(),
                at: Utc::now(),
                kind: a.kind,
                automation: a.automation.clone(),
                link: a.link.clone(),
                text: core::outward(&a, &e.alert_base()),
                sent_to: to,
            };
            let id = row.id.clone();
            if mac {
                e.friction_notification("macos", a.kind.as_str(), a.link.as_deref(), mac_summary);
            }
            // A waiting draft is offered in the chats set up to decide (#43), in
            // place of the plain alert there; that message is the notification, counted
            // once, by whichever of the two sends it.
            let draft = (a.kind == AlertKind::Approval)
                .then(|| a.link.as_deref().and_then(|l| l.strip_prefix("inbox/")).map(str::to_string))
                .flatten();
            for (channel, ch) in &routed {
                if !(draft.is_some() && ch.interactive.is_some()) {
                    e.friction_notification(channel.as_str(), a.kind.as_str(), a.link.as_deref(), ch.when.holds(a.kind));
                }
            }
            // Recorded first, so a delivery left waiting can be resumed; a
            // record that cannot be written (a full disk) still goes out.
            let saved = e.inner.store.save_alert(row).await.is_ok();
            if !saved && mac_summary {
                // Its summary is built from the record: without one, show it now.
                e.inner.notifier.notify(&title, &body);
            }
            for (channel, ch) in routed {
                if let (Some(d), Some(_)) = (&draft, &ch.interactive) {
                    if e.offer_remote(d, channel).await.unwrap_or(false) {
                        continue;
                    }
                    // Not offered: the plain alert is the notification.
                    e.friction_notification(channel.as_str(), a.kind.as_str(), a.link.as_deref(), ch.when.holds(a.kind));
                }
                if ch.when.holds(a.kind) {
                    e.hold_for_summary(&id, &a, channel).await;
                } else {
                    e.deliver_new(&id, &a, channel, &ch.secret).await;
                }
            }
            e.inner.bus.publish("alert", Some(&id));
        };
        match tokio::runtime::Handle::try_current() {
            Ok(h) => {
                h.spawn(task);
            }
            Err(_) => tracing::warn!("an alert could not be recorded outside the runtime"),
        }
    }

    /// A delivery that waits for the channel's daily summary (#31): no cap,
    /// nothing sent now.
    async fn hold_for_summary(&self, alert_id: &str, a: &Alert, channel: ChannelKind) {
        let d = Delivery {
            id: new_id(),
            alert_id: alert_id.to_string(),
            channel,
            kind: a.kind,
            state: "digest".into(),
            attempts: 0,
            code: 0,
            at: Utc::now(),
            next_try: None,
            automation: a.automation.clone(),
        };
        let _ = self.inner.store.add_delivery(d).await;
    }

    /// One delivery, within the hour's cap for its kind (critical kinds are
    /// never held back); counting and recording happen under one lock, so a
    /// burst cannot slip past the cap.
    async fn deliver_new(&self, alert_id: &str, a: &Alert, channel: ChannelKind, secret: &Secret) {
        let store = &self.inner.store;
        let mut d = Delivery {
            id: new_id(),
            alert_id: alert_id.to_string(),
            channel,
            kind: a.kind,
            state: "pending".into(),
            attempts: 0,
            code: 0,
            at: Utc::now(),
            next_try: None,
            automation: a.automation.clone(),
        };
        {
            let _gate = self.inner.alert_gate.lock().await;
            let since = Utc::now() - chrono::Duration::hours(1);
            let used = store.capped_since(channel, a.kind, since).await.unwrap_or(0);
            if a.kind.severity() != Severity::Critical && used >= core::PER_KIND_HOUR {
                d.state = "suppressed".into();
                let _ = store.add_delivery(d).await;
                return;
            }
            let _ = store.add_delivery(d.clone()).await;
        }
        let held = store.held_back(channel, a.kind).await.unwrap_or(0);
        self.attempt(d, a, secret, held).await;
    }

    /// Send one delivery, with retries; record the outcome and the channel's
    /// status. `held`: the alerts of this kind the cap held back, told here
    /// and marked told only once this one is sent.
    async fn attempt(&self, mut d: Delivery, a: &Alert, secret: &Secret, held: usize) {
        let (url, body) = secret.request(a, &self.alert_base(), &Utc::now().to_rfc3339(), held);
        let req = SendRequest { host: secret.host(), url, body };
        let mut code = 0u16;
        let mut gone = false;
        while d.attempts < ATTEMPTS {
            // A channel removed or replaced meanwhile gets nothing more.
            if d.attempts > 0
                && self.alert_settings().ok().and_then(|s| s.channels.get(&d.channel).map(|c| c.secret.clone())).as_ref() != Some(secret)
            {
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
                tokio::time::sleep(Duration::from_millis(if self.inner.fast_alerts { 1 } else { wait * 1000 })).await;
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
        let _ = self.inner.store.update_delivery(&d.id, state, d.attempts, u32::from(code), None).await;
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
    async fn note_channel(&self, channel: ChannelKind, code: u16) {
        let ok = (200..300).contains(&code);
        let mut st = self.inner.store.channel_status(channel).await.unwrap_or_default();
        st.last_code = Some(u32::from(code));
        if ok {
            st.last_sent = Some(Utc::now());
            st.failing_since = None;
            st.told = false;
        } else {
            st.failing_since = st.failing_since.or(Some(Utc::now()));
            if !st.told {
                st.told = true;
                // Never an alert to itself: this Mac only, once per failing spell.
                self.inner.notifier.notify(
                    &format!("Alerts to {} are failing", channel),
                    &format!(
                        "The last one got {}. Alerts wait on the Alerts page; check the channel there.",
                        if code == 0 { "no answer".to_string() } else { format!("HTTP {code}") }
                    ),
                );
            }
        }
        let _ = self.inner.store.set_channel_status(channel, st).await;
        self.inner.bus.publish("alert", None);
    }

    /// Send `req` with retries, as an alert is: the HTTP status, or 0.
    async fn send_retrying(&self, req: SendRequest) -> u16 {
        let mut code = 0u16;
        for attempt in 1..=ATTEMPTS {
            code = self.inner.alert_sender.send(req.clone()).await.unwrap_or(0);
            let final_refusal = (400..500).contains(&code) && code != 408 && code != 429;
            if (200..300).contains(&code) || final_refusal {
                break;
            }
            if attempt < ATTEMPTS {
                let wait = BACKOFF[(attempt as usize - 1).min(BACKOFF.len() - 1)];
                tokio::time::sleep(Duration::from_millis(if self.inner.fast_alerts { 1 } else { wait * 1000 })).await;
            }
        }
        code
    }

    /// Daily summaries (#31) due at `now`: each daily channel at or after its
    /// time, once per local day; a channel switched to "at once" with alerts
    /// still waiting, at once. Claimed before sending, settled after; a
    /// summary that did not go waits again and is retried after 15 minutes,
    /// then hourly. This Mac's, as one notification. Returns how many went.
    pub async fn send_digests_at(&self, now: chrono::DateTime<chrono::Local>) -> usize {
        let Ok(settings) = self.alert_settings() else { return 0 };
        let store = &self.inner.store;
        let mut channels: std::collections::BTreeSet<ChannelKind> =
            settings.channels.iter().filter(|(_, c)| c.when.at().is_some()).map(|(k, _)| *k).collect();
        channels.extend(store.channels_waiting().await.unwrap_or_default());
        let base = self.alert_base();
        let mut sent = 0;
        for ch in channels {
            // A removed channel's waiting alerts were dropped with it.
            let Some(c) = settings.channels.get(&ch) else { continue };
            let st = store.digest_state(ch.as_str()).await.unwrap_or_default();
            if st.retry.is_some_and(|r| r > now.with_timezone(&Utc)) {
                continue;
            }
            let due = c.when.at().is_none_or(|at| core::digest_due(at, now.naive_local(), st.on));
            if !due {
                continue;
            }
            let batch = new_id();
            let rows = {
                let _gate = self.inner.alert_gate.lock().await;
                store.claim_digest(ch, &batch, now.date_naive()).await.unwrap_or_default()
            };
            if rows.is_empty() {
                continue; // nothing that day: nothing is sent
            }
            let counts = core::digest_counts(&rows);
            let since = st.at.map(|t| hangar_core::why::since_text(&t.with_timezone(&chrono::Local), &now));
            let (url, body) = c.secret.digest_request(&counts, since.as_deref(), &base, &Utc::now().to_rfc3339());
            let code = self.send_retrying(SendRequest { host: c.secret.host(), url, body }).await;
            let ok = (200..300).contains(&code);
            let refused = (400..500).contains(&code) && code != 408 && code != 429;
            let wait = if st.retry.is_some() { chrono::Duration::hours(1) } else { chrono::Duration::minutes(15) };
            let outcome = if ok {
                hangar_store::DigestOutcome::Sent
            } else if refused {
                hangar_store::DigestOutcome::Refused
            } else {
                hangar_store::DigestOutcome::Retry(now.with_timezone(&Utc) + wait)
            };
            let _ = store.finish_digest(ch, &batch, outcome, Utc::now()).await;
            self.note_channel(ch, code).await;
            sent += usize::from(ok);
        }
        // This Mac: daily at its time, or at once when switched back from
        // daily with alerts still held. Recorded only after it is shown, so a
        // stop in between shows it again; it covers alerts up to the moment
        // it was read, never one saved while it was being shown.
        let st = store.digest_state(hangar_store::MAC_CHANNEL).await.unwrap_or_default();
        let due = match settings.macos_when.at() {
            Some(at) => core::digest_due(at, now.naive_local(), st.on),
            None => true,
        };
        if due {
            let until = Utc::now();
            let rows = store.mac_held(st.at, until).await.unwrap_or_default();
            if !rows.is_empty() {
                let counts = core::digest_counts(&rows);
                let since = st.at.map(|t| hangar_core::why::since_text(&t.with_timezone(&chrono::Local), &now));
                let n = rows.len();
                self.inner.notifier.notify(
                    &format!(
                        "Hangar: {n} alert{} {}",
                        if n == 1 { "" } else { "s" },
                        since.map_or("today".to_string(), |s| format!("since {s}"))
                    ),
                    &core::digest_text(&counts, None, &base),
                );
                let _ = store.mac_digest_sent(until, now.date_naive()).await;
                sent += 1;
            } else if settings.macos_when.at().is_some() {
                let _ = store.mac_digest_sent(st.at.unwrap_or(until), now.date_naive()).await;
            }
        }
        if sent > 0 {
            self.inner.bus.publish("alert", None);
        }
        sent
    }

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
                done.0.send_digests_at(chrono::Local::now()).await;
                drop(done);
            });
        }
    }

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

    /// At startup (`serve`): send what a stopped Hangar left waiting.
    pub async fn resume_alerts(&self) -> usize {
        self.sweep_alert_scratch();
        // A summary claimed but not settled when it stopped is sent again.
        let _ = self.inner.store.reset_digesting().await;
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
        let pending = self.inner.store.pending_deliveries().await.unwrap_or_default();
        let mut n = 0;
        for d in pending {
            let row = self.inner.store.get_alert(&d.alert_id).await.ok().flatten();
            let (Some(ch), Some(row)) = (settings.channels.get(&d.channel), row) else {
                let _ = self.inner.store.update_delivery(&d.id, "dropped", d.attempts, d.code, None).await;
                continue;
            };
            let a = Alert { kind: row.kind, automation: row.automation, link: row.link, count: None, usd: None };
            let secret = ch.secret.clone();
            self.attempt(Delivery { attempts: 0, ..d }, &a, &secret, 0).await;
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
        for kind in ChannelKind::ALL {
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
            });
        }
        let mac_at = self.inner.store.digest_state(hangar_store::MAC_CHANNEL).await.ok().and_then(|d| d.at);
        let macos_waiting =
            if matches!(s.macos_when, core::When::Daily(_)) { self.inner.store.mac_waiting(mac_at).await.unwrap_or(0) } else { 0 };
        AlertsView {
            channels,
            macos_when: s.macos_when,
            macos_waiting,
            macos_muted: s.macos_muted,
            notifications: self.registry().settings.notifications,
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
        s.channels.insert(channel, Channel { secret, kinds: kinds.clone(), when, interactive });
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
        let (url, body) = c.secret.test_request(&self.alert_base(), &Utc::now().to_rfc3339());
        let code = self.inner.alert_sender.send(SendRequest { host: c.secret.host(), url, body }).await.unwrap_or(0);
        self.audit("me", "alert.channel.test", format!("alerts:{channel}"), json!({ "code": code })).await;
        if (200..300).contains(&code) {
            // A test that got through is the channel's last send: it is no longer failing.
            let mut st = self.inner.store.channel_status(channel).await.unwrap_or_default();
            st.last_code = Some(u32::from(code));
            st.last_sent = Some(Utc::now());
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
