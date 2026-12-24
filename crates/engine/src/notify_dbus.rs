//! Desktop notifications on Linux: `org.freedesktop.Notifications` over the session
//! D-Bus, in process (#51). The event text travels as D-Bus arguments, never on a
//! command line where `ps` shows it (#40 Z4-F05), so `notify-send` is not used.
//!
//! Best effort and never in the way: a notification is sent from its own task, every
//! step has a timeout, and a missing bus or service only makes `desktop_status` say why
//! (logged once). Without a session (SSH, a server, a service started outside a desktop
//! session) nothing is attempted, and alerts still reach Telegram, Slack and the others.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use tokio::sync::broadcast;
use zbus::Connection;
use zbus::Variant;
use zbus::{MatchRule, MessageStream};

use crate::clock::{Clock, Mono};
use crate::notify::{ActionsStatus, DesktopCall, DesktopEvent, DesktopOffer, DesktopStatus, Notifier, Shown};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";

/// How long connecting, or the service answering one call, may take.
const TIMEOUT: Duration = Duration::from_secs(5);

/// How long a failure is the answer before the service is tried again: a service that hangs
/// costs one wait per minute, not one per alert or per Health look.
const RETRY_AFTER: Duration = Duration::from_secs(60);

/// At most this many notifications wait to be sent; more are dropped (best effort), so a burst
/// of alerts while the service hangs holds a bounded amount of memory.
const MAX_PENDING: usize = 16;

/// Where the session bus is, as the D-Bus specification has it: `DBUS_SESSION_BUS_ADDRESS`,
/// else the user's runtime folder's `bus` socket (`exists` says whether a path does).
fn session_address(var: impl Fn(&str) -> Option<String>, exists: impl Fn(&str) -> bool) -> Option<String> {
    if let Some(a) = var("DBUS_SESSION_BUS_ADDRESS").filter(|a| !a.trim().is_empty()) {
        return Some(a);
    }
    let path = format!("{}/bus", var("XDG_RUNTIME_DIR").filter(|d| d.starts_with('/'))?);
    exists(&path).then(|| format!("unix:path={path}"))
}

/// Why there is no session bus to notify through. WSL has no desktop session (and so no session bus) of its own:
/// the reason is said in those words there (#81).
fn no_bus_why(wsl: hangar_core::wsl::Wsl) -> String {
    if wsl.is_wsl() {
        "WSL has no desktop session bus, so desktop notifications are unavailable here: alerts reach your chats only".into()
    } else {
        "no session bus (no desktop session): alerts reach your chats only".into()
    }
}

/// Why a notification did not go out.
#[derive(Debug, PartialEq, Eq)]
enum SendError {
    NoBus,
    TimedOut,
    Failed(String),
    /// The last try failed less than [`RETRY_AFTER`] ago: why, as it said then.
    Recent(String),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoBus => f.write_str(&no_bus_why(hangar_core::wsl::detect())),
            Self::TimedOut => f.write_str("the notification service did not answer in time"),
            Self::Failed(e) => write!(f, "no notification service answered: {e}"),
            Self::Recent(why) => f.write_str(why),
        }
    }
}

/// Why a session whose listener ended is not used.
fn bus_closed() -> SendError {
    SendError::Failed("the bus closed the connection".into())
}

/// A connection to the bus and what the service said about itself.
#[derive(Debug, Clone)]
struct Session {
    conn: Connection,
    /// The server renders the body as markup (so event text is escaped).
    markup: bool,
    /// The server shows the body (the text of a draft), and takes actions (buttons).
    body: bool,
    actions: bool,
    /// The unique name that owned the service when this session read its capabilities (none: nobody did). What
    /// it said about itself is that owner's; when the name changes hands the session is opened again.
    owner: Option<String>,
    /// When it was opened: a listener that ended soon after is the bus closing connections, one that lived long is not.
    opened: Mono,
    /// The task that reads the service's signals, ended when the last copy of this session is dropped.
    _watch: Arc<Watch>,
}

/// Records when the listener task ended, whichever way: it is dropped with the task's future (the stream ended, an abort, or
/// a panic unwinding), so a quick death is never mistaken for a long life for want of a record.
struct EndGuard {
    at: Arc<std::sync::Mutex<Option<Mono>>>,
    clock: Clock,
}

impl Drop for EndGuard {
    fn drop(&mut self) {
        if let Ok(mut at) = self.at.lock() {
            at.get_or_insert(self.clock.mono());
        }
    }
}

/// Aborts its task when dropped.
#[derive(Debug)]
struct Watch(tokio::task::JoinHandle<()>, Arc<std::sync::Mutex<Option<Mono>>>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What a look at the session found, without waiting.
enum Peek {
    NoBus,
    /// A connection is being opened, or none was tried yet (the look starts a try in the background).
    Checking,
    /// The last try failed: why.
    Failed(String),
    Open(Session),
}

#[derive(Debug)]
struct Inner {
    address: Option<String>,
    timeout: Duration,
    /// What the notification service reports, once checked ([`signal`]).
    events: broadcast::Sender<DesktopEvent>,
    /// What the Open button runs with Hangar's own link.
    opener: std::path::PathBuf,
    /// Where the timeouts count time (a test advances a manual clock).
    clock: Clock,
    session: tokio::sync::Mutex<Option<Session>>,
    /// When the last try failed, and why: the answer until [`RETRY_AFTER`] has passed.
    failed: std::sync::Mutex<Option<(Mono, String)>>,
    /// Notifications queued and not yet sent or given up on.
    pending: AtomicUsize,
    /// The reason it is unavailable has been logged.
    said: AtomicBool,
}

/// Linux desktop notifications. Cheap to clone: the connection is shared and opened on first use.
#[derive(Debug, Clone)]
pub struct LinuxNotifier {
    inner: Arc<Inner>,
}

impl LinuxNotifier {
    /// For the session this process runs in.
    pub fn from_env(clock: &Clock) -> Self {
        let address = session_address(|k| std::env::var(k).ok(), |p| std::path::Path::new(p).exists());
        Self::with(address, TIMEOUT, clock.clone())
    }

    /// For the bus at `address` (`None`: there is none), giving up after `timeout` per step.
    fn with(address: Option<String>, timeout: Duration, clock: Clock) -> Self {
        Self {
            inner: Arc::new(Inner {
                address,
                timeout,
                events: broadcast::channel(64).0,
                opener: "xdg-open".into(),
                clock,
                session: tokio::sync::Mutex::new(None),
                failed: std::sync::Mutex::new(None),
                pending: AtomicUsize::new(0),
                said: AtomicBool::new(false),
            }),
        }
    }

    /// Why the last try failed, if that was less than [`RETRY_AFTER`] ago.
    fn recent_failure(&self) -> Option<String> {
        let failed = self.inner.failed.lock().ok()?;
        let (at, why) = failed.as_ref()?;
        (self.inner.clock.mono().since(*at) < RETRY_AFTER).then(|| why.clone())
    }

    /// A session whose listener has ended is dropped. If the listener died soon after it was opened (it lived less than
    /// [`RETRY_AFTER`]: the bus closing connections), the failure is remembered, so the bus is asked again only after that
    /// wait and a loop of quick deaths does not reconnect on every look. One that lived long says nothing about the bus:
    /// the next look reconnects at once. The end is the moment the listener's stream ended, else (aborted) the look.
    fn note_ended(&self, session: &Session) {
        let ended = session._watch.1.lock().ok().and_then(|at| *at).unwrap_or_else(|| self.inner.clock.mono());
        if ended.since(session.opened) < RETRY_AFTER {
            self.note_at(&bus_closed(), ended);
        }
    }

    /// Remember a failure as of `at`: the wait runs from then, so a death seen late is not waited on for a whole new
    /// [`RETRY_AFTER`], and one seen after that long is not waited on at all. A later failure already remembered stays.
    fn note_at(&self, failure: &SendError, at: Mono) {
        if let Ok(mut failed) = self.inner.failed.lock() {
            if failed.as_ref().is_some_and(|(then, _)| then.since(at) > Duration::ZERO) {
                return;
            }
            *failed = Some((at, failure.to_string()));
        }
    }

    /// Remember a failure (`None`: it works again).
    fn note(&self, failure: Option<&SendError>) {
        if let Ok(mut failed) = self.inner.failed.lock() {
            *failed = failure.map(|e| (self.inner.clock.mono(), e.to_string()));
        }
    }

    /// The open session, connecting first when there is none. A failure is logged once.
    async fn session(&self) -> Result<Session, SendError> {
        let r = self.connect().await;
        if let Err(e) = &r
            && !self.inner.said.swap(true, Ordering::Relaxed)
        {
            tracing::info!("desktop notifications are off: {e}");
        }
        r
    }

    async fn connect(&self) -> Result<Session, SendError> {
        let address = self.inner.address.as_deref().ok_or(SendError::NoBus)?;
        // Checked again once the lock is held: whoever held it may just have failed, and a
        // queued send then gives up at once instead of waiting through its own timeouts.
        if let Some(why) = self.recent_failure() {
            return Err(SendError::Recent(why));
        }
        let mut slot = self.inner.session.lock().await;
        // A session whose listener has ended hears no presses: it is dropped, and the failure remembered so the bus is
        // asked again only after `RETRY_AFTER` (a listener that ends at once would otherwise be reopened by every look).
        if let Some(old) = slot.take_if(|s| s._watch.0.is_finished()) {
            self.note_ended(&old);
        }
        if let Some(s) = slot.as_ref() {
            return Ok(s.clone());
        }
        if let Some(why) = self.recent_failure() {
            return Err(SendError::Recent(why));
        }
        let r = self.open(address).await;
        self.note(r.as_ref().err());
        let session = r?;
        *slot = Some(session.clone());
        Ok(session)
    }

    /// A new connection, and what the service says about itself.
    async fn open(&self, address: &str) -> Result<Session, SendError> {
        let step = |e: zbus::Error| SendError::Failed(e.to_string());
        let build = zbus::connection::Builder::address(address).build();
        let conn = self.inner.clock.timeout(self.inner.timeout, build).await.map_err(|_| SendError::TimedOut)?.map_err(step)?;
        let caps = conn.call_method(Some(SERVICE), PATH, Some(SERVICE), "GetCapabilities", &());
        let reply = self.inner.clock.timeout(self.inner.timeout, caps).await.map_err(|_| SendError::TimedOut)?.map_err(step)?;
        let capabilities: Vec<String> = reply.body().deserialize().map_err(|e| SendError::Failed(e.to_string()))?;
        let has = |c: &str| capabilities.iter().any(|x| x == c);
        let owner = name_owner(&conn, self.inner.timeout, &self.inner.clock).await;
        let opened = self.inner.clock.mono();
        // Listen before anything is shown, so no press can come before the listener is there.
        let watch = self.watch(&conn).await?;
        Ok(Session { conn, markup: has("body-markup"), body: has("body"), actions: has("actions"), owner, opened, _watch: watch })
    }

    /// Start reading the notification service's signals: a task that passes on only what [`signal`] accepts.
    async fn watch(&self, conn: &Connection) -> Result<Arc<Watch>, SendError> {
        let step = |e: zbus::Error| SendError::Failed(e.to_string());
        let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(SERVICE).path(PATH).build().map_err(step)?;
        // `AddMatch` is a call to the bus like the others: it too gives up when its time is up.
        let subscribing = MessageStream::for_match_rule(rule, conn, None);
        let mut stream = self.inner.clock.timeout(self.inner.timeout, subscribing).await.map_err(|_| SendError::TimedOut)?.map_err(step)?;
        let (conn, events, timeout, clock) = (conn.clone(), self.inner.events.clone(), self.inner.timeout, self.inner.clock.clone());
        let ended = Arc::new(std::sync::Mutex::new(None));
        let said = EndGuard { at: ended.clone(), clock: clock.clone() };
        let task = tokio::spawn(async move {
            // Dropped however the task ends: the stream ended, it was aborted, or something in it panicked.
            let _end = said;
            // A message that fails to read is skipped, not the end of the listener.
            while let Some(msg) = stream.next().await {
                let Ok(msg) = msg else { continue };
                if let Some(event) = signal(&conn, &msg, timeout, &clock).await {
                    let _ = events.send(event);
                }
            }
        });
        Ok(Arc::new(Watch(task, ended)))
    }

    /// Show one notification, waiting for the service's id for it.
    async fn send(&self, title: &str, body: &str) -> Result<(), SendError> {
        let session = self.session().await?;
        self.deliver(&session, &DesktopCall::new(title, body, session.markup)).await.map(|_| ())
    }

    /// Hand `call` to the service: the id it gave the notification.
    async fn deliver(&self, session: &Session, call: &DesktopCall) -> Result<u32, SendError> {
        let hints: std::collections::HashMap<&str, Variant<'_>> = call.hints.iter().map(|(k, v)| (*k, Variant::from(v.as_str()))).collect();
        let args = (call.app_name, call.replaces_id, call.icon, &call.summary, &call.body, &call.actions, hints, call.expire_timeout);
        let sent = session.conn.call_method(Some(SERVICE), PATH, Some(SERVICE), "Notify", &args);
        let out = self.inner.clock.timeout(self.inner.timeout, sent).await;
        let failed = match out {
            Ok(Ok(reply)) => return reply.body().deserialize::<u32>().map_err(|e| SendError::Failed(e.to_string())),
            Ok(Err(e)) => SendError::Failed(e.to_string()),
            Err(_) => SendError::TimedOut,
        };
        // A bus that went away is reconnected to, a minute on: a hung service is not waited on
        // again by every alert queued behind this one. Only when the session that failed is the one in the slot: a stale
        // copy's failure must not throw away a newer healthy session or throttle the bus.
        let mut slot = self.inner.session.lock().await;
        if slot.as_ref().is_some_and(|s| Arc::ptr_eq(&s._watch, &session._watch)) {
            *slot = None;
            self.note(Some(&failed));
        }
        Err(failed)
    }
}

#[async_trait]
impl Notifier for LinuxNotifier {
    fn notify(&self, title: &str, body: &str) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        if self.inner.pending.fetch_add(1, Ordering::AcqRel) >= MAX_PENDING {
            self.inner.pending.fetch_sub(1, Ordering::AcqRel);
            tracing::debug!("notification dropped: {MAX_PENDING} are already waiting to be sent");
            return;
        }
        /// Counts the send as done however its task ends.
        struct Done(Arc<Inner>);
        impl Drop for Done {
            fn drop(&mut self) {
                self.0.pending.fetch_sub(1, Ordering::AcqRel);
            }
        }
        let (me, title, body) = (self.clone(), title.to_string(), body.to_string());
        runtime.spawn(async move {
            let _done = Done(me.inner.clone());
            if let Err(e) = me.send(&title, &body).await {
                tracing::debug!("notification failed: {e}");
            }
        });
    }

    /// What is known now, never waiting: a connection being opened, or none tried yet, is
    /// `Checking`, and the first look starts the try in the background (Health and the
    /// scheduler's disk pass must not wait on a service that hangs).
    async fn desktop_status(&self) -> DesktopStatus {
        match self.peek() {
            Peek::NoBus => DesktopStatus::Unavailable(SendError::NoBus.to_string()),
            Peek::Checking => DesktopStatus::Checking,
            Peek::Failed(why) => DesktopStatus::Unavailable(why),
            Peek::Open(_) => DesktopStatus::Available,
        }
    }

    /// Whether this service can show a draft with buttons: it lists `actions` and `body`, and names its owner.
    async fn actions_status(&self) -> ActionsStatus {
        match self.peek() {
            Peek::NoBus => ActionsStatus::Unavailable(SendError::NoBus.to_string()),
            Peek::Checking => ActionsStatus::Checking,
            Peek::Failed(why) => ActionsStatus::Unavailable(why),
            Peek::Open(session) => self.actions_of(&session).await,
        }
    }

    async fn show_offer(&self, offer: &DesktopOffer) -> Result<Shown, String> {
        let session = self.session().await.map_err(|e| e.to_string())?;
        let (session, owner) = self.ready(session).await.map_err(|s| match s {
            ActionsStatus::NoActions(why) | ActionsStatus::Unavailable(why) => why,
            _ => "this notification service cannot carry buttons".to_string(),
        })?;
        let id = self.deliver(&session, &DesktopCall::offer(offer, session.markup)).await.map_err(|e| e.to_string())?;
        Ok(Shown { id, owner })
    }

    /// The program that answers as the notification service: the executable of the process that owns the name
    /// (`GetConnectionUnixProcessID`, then `/proc/<pid>/exe`), cleaned for showing. A same-user process can claim
    /// the name when no daemon holds it, so the owner is shown which program it is talking to.
    async fn service_program(&self) -> Option<String> {
        let Peek::Open(session) = self.peek() else { return None };
        let owner = name_owner(&session.conn, self.inner.timeout, &self.inner.clock).await?;
        let args = (owner.as_str(),);
        let asking = session.conn.call_method(Some(BUS), BUS_PATH, Some(BUS), "GetConnectionUnixProcessID", &args);
        let pid = self.inner.clock.timeout(self.inner.timeout, asking).await.ok()?.ok()?.body().deserialize::<u32>().ok()?;
        let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        Some(crate::notify::plain_text(&exe.display().to_string()))
    }

    async fn close_notification(&self, id: u32) {
        let Ok(session) = self.session().await else { return };
        let args = (id,);
        let closing = session.conn.call_method(Some(SERVICE), PATH, Some(SERVICE), "CloseNotification", &args);
        let _ = self.inner.clock.timeout(self.inner.timeout, closing).await;
    }

    fn open_link(&self, url: &str) {
        if let Err(e) = crate::notify::open_url(&self.inner.opener, url) {
            tracing::debug!("could not open the Inbox: {e}");
        }
    }

    fn events(&self) -> broadcast::Receiver<DesktopEvent> {
        self.inner.events.subscribe()
    }
}

impl LinuxNotifier {
    /// What is known now, never waiting; the first look starts the connection in the background (Health and
    /// the scheduler must not wait on a service that hangs).
    fn peek(&self) -> Peek {
        if self.inner.address.is_none() {
            return Peek::NoBus;
        }
        let Ok(mut slot) = self.inner.session.try_lock() else { return Peek::Checking };
        if let Some(s) = slot.as_ref() {
            if !s._watch.0.is_finished() {
                return Peek::Open(s.clone());
            }
            // Its listener ended (the bus closed the connection under it): not open any more.
            if let Some(old) = slot.take() {
                self.note_ended(&old);
            }
        }
        drop(slot);
        if let Some(why) = self.recent_failure() {
            return Peek::Failed(why);
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let me = self.clone();
            runtime.spawn(async move {
                let _ = me.session().await;
            });
        }
        Peek::Checking
    }

    async fn actions_of(&self, session: &Session) -> ActionsStatus {
        match self.ready(session.clone()).await {
            Ok((_, owner)) => ActionsStatus::Available { owner },
            Err(status) => status,
        }
    }

    /// The session, as the service that owns the name now: when the name has changed hands since the session read its
    /// capabilities (the notification daemon was replaced), what it said is the old service's, so the session is dropped
    /// and opened again (capabilities, markup and all) before anything is offered. With the owner's name.
    async fn current(&self, session: Session) -> Result<(Session, Option<String>), SendError> {
        let owner = name_owner(&session.conn, self.inner.timeout, &self.inner.clock).await;
        let ended = session._watch.0.is_finished();
        if owner == session.owner && !ended {
            return Ok((session, owner));
        }
        {
            // Only the session the slot holds is dropped, and only that one's quick death is remembered: a copy that
            // ended while the slot already holds a newer, healthy session throttles nothing.
            let mut slot = self.inner.session.lock().await;
            if slot.as_ref().is_some_and(|s| Arc::ptr_eq(&s._watch, &session._watch)) {
                *slot = None;
                if ended {
                    self.note_ended(&session);
                }
            }
        }
        let fresh = self.session().await?;
        let owner = name_owner(&fresh.conn, self.inner.timeout, &self.inner.clock).await;
        Ok((fresh, owner))
    }

    /// A session whose service can carry buttons, and the name that owns it: or why not.
    async fn ready(&self, session: Session) -> Result<(Session, String), ActionsStatus> {
        let (session, owner) = self.current(session).await.map_err(|e| ActionsStatus::Unavailable(e.to_string()))?;
        if !session.actions {
            return Err(ActionsStatus::NoActions("the notification server has no buttons (it does not list `actions`)".into()));
        }
        if !session.body {
            return Err(ActionsStatus::NoActions(
                "the notification server does not show a notification's text (it does not list `body`)".into(),
            ));
        }
        owner.map(|o| (session, o)).ok_or_else(|| ActionsStatus::Unavailable("the notification service did not name its owner".into()))
    }
}

/// The unique bus name that owns `org.freedesktop.Notifications` now, as the bus says.
async fn name_owner(conn: &Connection, timeout: Duration, clock: &Clock) -> Option<String> {
    let args = (SERVICE,);
    let asking = conn.call_method(Some(BUS), BUS_PATH, Some(BUS), "GetNameOwner", &args);
    let reply = clock.timeout(timeout, asking).await.ok()?.ok()?;
    reply.body().deserialize::<String>().ok()
}

/// What a signal on the notification interface means, if it counts: it came from the unique name that
/// owns `org.freedesktop.Notifications` now (the bus sets a message's sender; nothing on it can forge
/// that). Anything else, from any other name, is dropped. Whether the id is one Hangar was given by
/// `Notify` is the caller's to check against the offers it made.
async fn signal(conn: &Connection, msg: &zbus::Message, timeout: Duration, clock: &Clock) -> Option<DesktopEvent> {
    let header = msg.header();
    let sender = header.sender()?.to_string();
    let member = header.member()?.to_string();
    if name_owner(conn, timeout, clock).await? != sender {
        return None;
    }
    match member.as_str() {
        "ActionInvoked" => {
            let (id, key): (u32, String) = msg.body().deserialize().ok()?;
            Some(DesktopEvent::Action { id, key, owner: sender })
        }
        "NotificationClosed" => {
            let (id, reason): (u32, u32) = msg.body().deserialize().ok()?;
            Some(DesktopEvent::Closed { id, reason, owner: sender })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use zbus::interface;

    use super::*;

    /// What the stand-in notification service received.
    type Received = Arc<Mutex<Vec<(String, u32, String, String, String, Vec<String>, usize, i32)>>>;

    /// A bus daemon's `Hello`, which a client sends first.
    struct Daemon {
        /// The unique name that owns the notification service; none: nobody does. A test changes it while the
        /// service runs (the daemon was replaced).
        owner: Arc<Mutex<Option<String>>>,
        /// `AddMatch` never answers; `match_seen` says it was asked.
        hang_match: bool,
        match_seen: Arc<std::sync::atomic::AtomicBool>,
        /// The process id the bus reports for a name's connection.
        pid: u32,
    }

    /// The service's unique name in these tests.
    const OWNER: &str = ":1.99";

    #[interface(name = "org.freedesktop.DBus")]
    impl Daemon {
        fn hello(&self) -> String {
            ":1.7".into()
        }

        fn get_name_owner(&self, name: String) -> zbus::fdo::Result<String> {
            match (self.owner.lock().expect("ok").clone(), name.as_str()) {
                (Some(o), SERVICE) => Ok(o),
                _ => Err(zbus::fdo::Error::NameHasNoOwner(format!("{name} has no owner"))),
            }
        }

        #[zbus(name = "GetConnectionUnixProcessID")]
        fn get_connection_unix_process_id(&self, name: String) -> zbus::fdo::Result<u32> {
            match self.owner.lock().expect("ok").as_deref() {
                Some(o) if o == name => Ok(self.pid),
                _ => Err(zbus::fdo::Error::NameHasNoOwner(format!("{name} has no owner"))),
            }
        }

        async fn add_match(&self, _rule: String) {
            self.match_seen.store(true, std::sync::atomic::Ordering::SeqCst);
            if self.hang_match {
                std::future::pending::<()>().await;
            }
        }
    }

    /// A notification service that records each call, with the capabilities it was told to have.
    struct Service {
        received: Received,
        capabilities: Vec<String>,
        /// Never answers `Notify`.
        hang: bool,
        /// Never answers `GetCapabilities`.
        hang_caps: bool,
        /// The ids `CloseNotification` was asked to close.
        closed: Arc<Mutex<Vec<u32>>>,
    }

    #[interface(name = "org.freedesktop.Notifications")]
    impl Service {
        async fn get_capabilities(&self) -> Vec<String> {
            if self.hang_caps {
                std::future::pending::<()>().await;
            }
            self.capabilities.clone()
        }

        #[allow(clippy::too_many_arguments)]
        async fn notify(
            &self,
            app: String,
            replaces: u32,
            icon: String,
            summary: String,
            body: String,
            actions: Vec<String>,
            hints: std::collections::HashMap<String, zbus::OwnedVariant>,
            timeout: i32,
        ) -> u32 {
            self.received.lock().expect("ok").push((app, replaces, icon, summary, body, actions, hints.len(), timeout));
            if self.hang {
                std::future::pending::<()>().await;
            }
            42
        }

        fn close_notification(&self, id: u32) {
            self.closed.lock().expect("ok").push(id);
        }
    }

    /// What [`serve_full`] set up.
    struct Served {
        address: String,
        _dir: tempfile::TempDir,
        received: Received,
        closed: Arc<Mutex<Vec<u32>>>,
        /// The service's end of every client connection, to send signals from.
        conns: Arc<Mutex<Vec<zbus::Connection>>>,
        /// The unique name that owns the service now, and what a client that connects now is told it can do: a test
        /// replaces both, as a replaced daemon would.
        owner: Arc<Mutex<Option<String>>>,
        caps: Arc<Mutex<Vec<String>>>,
        /// The bus was asked to add a match.
        match_seen: Arc<std::sync::atomic::AtomicBool>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Served {
        /// A signal of the notification interface, sent to the client as if `sender` had sent it.
        async fn signal<B>(&self, sender: &str, member: &str, body: &B)
        where
            B: serde::Serialize + zbus::zvariant::DynamicType,
        {
            // No sender at all when `sender` is empty (a message that names nobody).
            let builder = zbus::Message::signal(PATH, SERVICE, member);
            let msg = if sender.is_empty() { builder } else { builder.sender(sender) }.build(body).expect("built");
            let conns = self.conns.lock().expect("ok").clone();
            for c in conns {
                // A connection the client has dropped (a session that was replaced) is gone: that is not the test's failure.
                let _ = c.send(&msg).await;
            }
        }

        async fn action(&self, sender: &str, id: u32, key: &str) {
            self.signal(sender, "ActionInvoked", &(id, key.to_string())).await;
        }
    }

    /// Serve one client on a private socket, as a session bus with a notification service would.
    /// Returns the address, a handle that keeps the connection alive, and the record of calls.
    async fn serve(capabilities: &[&str], hang: bool) -> (String, tempfile::TempDir, Received, tokio::task::JoinHandle<()>) {
        serve_with(capabilities, hang, false).await
    }

    /// [`serve`], with a service that never answers `GetCapabilities` when `hang_caps`.
    async fn serve_with(
        capabilities: &[&str],
        hang: bool,
        hang_caps: bool,
    ) -> (String, tempfile::TempDir, Received, tokio::task::JoinHandle<()>) {
        let s = serve_full(capabilities, hang, hang_caps, Some(OWNER)).await;
        (s.address, s._dir, s.received, s.task)
    }

    /// The whole stand-in: `owner` is the unique name the bus says owns the service (none: nobody).
    async fn serve_full(capabilities: &[&str], hang: bool, hang_caps: bool, owner: Option<&str>) -> Served {
        serve_full_with(capabilities, hang, hang_caps, owner, false).await
    }

    /// [`serve_full`], with a bus whose `AddMatch` never answers when `hang_match`.
    async fn serve_full_with(capabilities: &[&str], hang: bool, hang_caps: bool, owner: Option<&str>, hang_match: bool) -> Served {
        let dir = tempfile::tempdir().expect("ok");
        let path = dir.path().join("bus");
        let listener = tokio::net::UnixListener::bind(&path).expect("ok");
        let received = Received::default();
        let closed = Arc::new(Mutex::new(Vec::new()));
        let conns = Arc::new(Mutex::new(Vec::new()));
        let owner = Arc::new(Mutex::new(owner.map(str::to_string)));
        let caps = Arc::new(Mutex::new(capabilities.iter().map(|c| c.to_string()).collect::<Vec<_>>()));
        let service = Service { received: received.clone(), capabilities: Vec::new(), hang, hang_caps, closed: closed.clone() };
        let match_seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (kept, owned, said, seen) = (conns.clone(), owner.clone(), caps.clone(), match_seen.clone());
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let stream = stream.into_std().expect("ok");
                stream.set_nonblocking(true).expect("ok");
                // A fresh service per client, sharing the record.
                let service = Service {
                    received: service.received.clone(),
                    capabilities: said.lock().expect("ok").clone(),
                    hang: service.hang,
                    hang_caps: service.hang_caps,
                    closed: service.closed.clone(),
                };
                let conn = zbus::connection::Builder::unix_stream(stream)
                    .server(zbus::Guid::generate())
                    .p2p()
                    .serve_at(
                        "/org/freedesktop/DBus",
                        Daemon { owner: owned.clone(), hang_match, match_seen: seen.clone(), pid: std::process::id() },
                    )
                    .serve_at(PATH, service)
                    .build()
                    .await
                    .expect("ok");
                // Keep serving until the test ends.
                kept.lock().expect("ok").push(conn);
            }
        });
        Served { address: format!("unix:path={}", path.display()), _dir: dir, received, closed, conns, owner, caps, match_seen, task }
    }

    /// `f`, which must not wait on the (manual) clock: a regression fails here in seconds
    /// instead of hanging the test.
    async fn at_once<T>(f: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(10), f).await.expect("it waited")
    }

    /// The status once the background look is done (a real clock: the steps answer or fail fast).
    async fn settled_status(n: &LinuxNotifier) -> DesktopStatus {
        for _ in 0..100_000 {
            match n.desktop_status().await {
                DesktopStatus::Checking => tokio::task::yield_now().await,
                other => return other,
            }
        }
        panic!("still checking");
    }

    #[tokio::test]
    async fn the_text_reaches_the_service_as_dbus_arguments() {
        let (address, _dir, received, task) = serve(&["body", "actions"], false).await;
        let n = LinuxNotifier::with(Some(address), Duration::from_secs(10), Clock::system());
        n.send("Failed: Sam's run", "It broke\nbadly\u{7}").await.expect("sent");
        let got = received.lock().expect("ok").clone();
        let want = (
            "Hangar".to_string(),
            0,
            "dialog-information".to_string(),
            "Failed: Sam's run".to_string(),
            "It broke badly".to_string(),
            vec![],
            0,
            -1,
        );
        assert_eq!(got, vec![want]);
        task.abort();
    }

    #[tokio::test]
    async fn a_server_that_renders_markup_gets_the_body_escaped() {
        let (address, _dir, received, task) = serve(&["body", "body-markup"], false).await;
        let n = LinuxNotifier::with(Some(address), Duration::from_secs(10), Clock::system());
        n.send("<b>t</b>", "<a href=\"x\">go</a>").await.expect("sent");
        let got = received.lock().expect("ok").clone();
        assert_eq!(got[0].3, "<b>t</b>");
        assert_eq!(got[0].4, "&lt;a href=\"x\"&gt;go&lt;/a&gt;");
        task.abort();
    }

    #[tokio::test]
    async fn notify_sends_in_the_background_and_a_second_one_reuses_the_connection() {
        let (address, _dir, received, task) = serve(&[], false).await;
        let n = LinuxNotifier::with(Some(address), Duration::from_secs(10), Clock::system());
        assert_eq!(n.desktop_status().await, DesktopStatus::Checking, "the first look starts the check");
        assert_eq!(settled_status(&n).await, DesktopStatus::Available);
        n.notify("one", "first");
        n.notify("two", "second");
        // `notify` only queues the send: nothing has reached the service when it returns.
        assert!(received.lock().expect("ok").is_empty());
        for _ in 0..1_000_000 {
            if received.lock().expect("ok").len() == 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
        let mut titles: Vec<String> = received.lock().expect("ok").iter().map(|r| r.3.clone()).collect();
        titles.sort();
        assert_eq!(titles, ["one", "two"]);
        task.abort();
    }

    /// Nothing is spawned: sending is a D-Bus call in this process. No process but this test's
    /// own has any of the text in its arguments.
    #[tokio::test]
    async fn no_process_carries_the_text_in_its_arguments() {
        let (address, _dir, _received, task) = serve(&[], false).await;
        let n = LinuxNotifier::with(Some(address), Duration::from_secs(10), Clock::system());
        let subject = "unique-subject-text-5f1c";
        n.send(subject, subject).await.expect("sent");
        let out = std::process::Command::new("ps").args(["-eo", "args"]).output().expect("ps");
        let own = std::env::args().collect::<Vec<_>>().join(" ");
        let listing = String::from_utf8_lossy(&out.stdout).replace(&own, "");
        assert!(!listing.contains(subject));
        task.abort();
    }

    #[tokio::test]
    async fn without_a_session_bus_nothing_is_attempted_and_status_says_why() {
        let n = LinuxNotifier::with(None, Duration::from_secs(10), Clock::system());
        assert_eq!(n.send("t", "b").await, Err(SendError::NoBus));
        let DesktopStatus::Unavailable(why) = n.desktop_status().await else { panic!("available") };
        assert!(why.contains("no session bus"), "{why}");
        n.notify("t", "b");
        assert!(n.inner.said.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn a_bus_address_nobody_listens_on_is_unavailable_not_an_error() {
        let n = LinuxNotifier::with(Some("unix:path=/nonexistent/hangar-test-bus".into()), Duration::from_secs(10), Clock::system());
        let DesktopStatus::Unavailable(why) = settled_status(&n).await else { panic!("available") };
        assert!(why.starts_with("no notification service answered"), "{why}");
        let bad = LinuxNotifier::with(Some("not an address".into()), Duration::from_secs(10), Clock::system());
        assert!(matches!(bad.send("t", "b").await, Err(SendError::Failed(_))));
    }

    /// A bus with no notification service on it answers `GetCapabilities` with an error.
    #[tokio::test]
    async fn a_bus_without_the_service_is_unavailable() {
        let dir = tempfile::tempdir().expect("ok");
        let path = dir.path().join("bus");
        let listener = tokio::net::UnixListener::bind(&path).expect("ok");
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let stream = stream.into_std().expect("ok");
                stream.set_nonblocking(true).expect("ok");
                let conn = zbus::connection::Builder::unix_stream(stream)
                    .server(zbus::Guid::generate())
                    .p2p()
                    .serve_at(
                        "/org/freedesktop/DBus",
                        Daemon { owner: Arc::new(Mutex::new(None)), hang_match: false, match_seen: Default::default(), pid: 0 },
                    )
                    .build()
                    .await
                    .expect("ok");
                std::mem::forget(conn);
            }
        });
        let n = LinuxNotifier::with(Some(format!("unix:path={}", path.display())), Duration::from_secs(10), Clock::system());
        let DesktopStatus::Unavailable(why) = settled_status(&n).await else { panic!("available") };
        assert!(why.starts_with("no notification service answered"), "{why}");
        task.abort();
    }

    /// A service that never answers: the send gives up when its time is up.
    #[tokio::test]
    async fn a_service_that_never_answers_times_out() {
        let (address, _dir, received, task) = serve(&[], true).await;
        let clock = Clock::manual();
        let n = LinuxNotifier::with(Some(address), Duration::from_secs(5), clock.clone());
        let sending = {
            let n = n.clone();
            tokio::spawn(async move { n.send("t", "b").await })
        };
        // The service has the call and stays silent; only then does the clock move.
        while received.lock().expect("ok").is_empty() {
            tokio::task::yield_now().await;
        }
        clock.until_timers(1).await;
        clock.advance(Duration::from_secs(5));
        assert_eq!(sending.await.expect("joined"), Err(SendError::TimedOut));
        // The next send starts from a fresh connection.
        assert!(n.inner.session.lock().await.is_none());
        task.abort();
    }

    /// A service that hangs is waited on once a minute: the sends behind a timed-out one give up
    /// at once with its reason, and the service is asked again only when the minute is up.
    #[tokio::test]
    async fn a_hung_service_is_waited_on_once_a_minute() {
        let (address, _dir, received, task) = serve(&[], true).await;
        let clock = Clock::manual();
        let n = LinuxNotifier::with(Some(address), Duration::from_secs(5), clock.clone());
        let first = {
            let n = n.clone();
            tokio::spawn(async move { n.send("t", "b").await })
        };
        while received.lock().expect("ok").is_empty() {
            tokio::task::yield_now().await;
        }
        clock.until_timers(1).await;
        clock.advance(Duration::from_secs(5));
        assert_eq!(first.await.expect("joined"), Err(SendError::TimedOut));
        // No clock moves: a wait here would never end.
        let again = at_once(n.send("t", "b")).await;
        assert_eq!(again, Err(SendError::Recent(SendError::TimedOut.to_string())));
        assert_eq!(at_once(n.desktop_status()).await, DesktopStatus::Unavailable(SendError::TimedOut.to_string()));
        assert_eq!(received.lock().expect("ok").len(), 1, "not asked again within the minute");
        // The failure was noted when the first send timed out; its minute ends a minute after that.
        clock.advance(RETRY_AFTER - Duration::from_millis(1));
        assert!(matches!(at_once(n.send("t", "b")).await, Err(SendError::Recent(_))), "a moment before the minute is up");
        clock.advance(Duration::from_millis(1));
        let retry = {
            let n = n.clone();
            tokio::spawn(async move { n.send("t", "b").await })
        };
        while received.lock().expect("ok").len() < 2 {
            tokio::task::yield_now().await;
        }
        retry.abort();
        task.abort();
    }

    /// Health never waits: while the service is being asked (here it never answers), the status
    /// says so at once; once the try has timed out, it says why, still without waiting.
    #[tokio::test]
    async fn the_status_never_waits_on_a_service_that_hangs() {
        let (address, _dir, _received, task) = serve_with(&[], false, true).await;
        let clock = Clock::manual();
        let n = LinuxNotifier::with(Some(address), Duration::from_secs(5), clock.clone());
        assert_eq!(at_once(n.desktop_status()).await, DesktopStatus::Checking);
        let mut status = DesktopStatus::Checking;
        for _ in 0..4 {
            at_once(clock.until_timers(1)).await;
            assert_eq!(at_once(n.desktop_status()).await, DesktopStatus::Checking, "a try is under way");
            clock.advance(Duration::from_secs(5));
            for _ in 0..1_000 {
                tokio::task::yield_now().await;
            }
            status = at_once(n.desktop_status()).await;
            if status != DesktopStatus::Checking {
                break;
            }
        }
        assert_eq!(status, DesktopStatus::Unavailable(SendError::TimedOut.to_string()));
        assert_eq!(clock.timers_waiting(), 0, "nothing left asking");
        task.abort();
    }

    /// A burst of alerts while the service hangs holds at most [`MAX_PENDING`] sends; the rest
    /// are dropped, and the count goes back to nothing once they time out.
    #[tokio::test]
    async fn a_burst_while_the_service_hangs_is_bounded() {
        let (address, _dir, received, task) = serve(&[], true).await;
        let clock = Clock::manual();
        let n = LinuxNotifier::with(Some(address), Duration::from_secs(5), clock.clone());
        for i in 0..40 {
            n.notify("t", &format!("alert {i}"));
        }
        assert_eq!(n.inner.pending.load(Ordering::Acquire), MAX_PENDING);
        while n.inner.pending.load(Ordering::Acquire) > 0 {
            clock.advance(Duration::from_secs(5));
            tokio::task::yield_now().await;
        }
        assert!(received.lock().expect("ok").len() <= MAX_PENDING, "{}", received.lock().expect("ok").len());
        n.notify("t", "after");
        assert_eq!(n.inner.pending.load(Ordering::Acquire), 1, "room again");
        task.abort();
    }

    #[test]
    fn notify_outside_a_runtime_does_nothing() {
        LinuxNotifier::with(None, Duration::from_secs(1), Clock::system()).notify("t", "b");
    }

    #[test]
    fn the_bus_is_found_as_the_specification_says() {
        let env =
            |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        let yes = |_: &str| true;
        let no = |_: &str| false;
        assert_eq!(session_address(env(&[("DBUS_SESSION_BUS_ADDRESS", "unix:path=/x/bus")]), no).as_deref(), Some("unix:path=/x/bus"));
        assert_eq!(session_address(env(&[("XDG_RUNTIME_DIR", "/run/user/1000")]), yes).as_deref(), Some("unix:path=/run/user/1000/bus"));
        // An empty address falls through; no runtime folder, a relative one or no socket there means no bus.
        assert_eq!(
            session_address(env(&[("DBUS_SESSION_BUS_ADDRESS", " "), ("XDG_RUNTIME_DIR", "/r")]), yes).as_deref(),
            Some("unix:path=/r/bus")
        );
        assert_eq!(session_address(env(&[]), yes), None);
        assert_eq!(session_address(env(&[("XDG_RUNTIME_DIR", "run")]), yes), None);
        assert_eq!(session_address(env(&[("XDG_RUNTIME_DIR", "/run/user/1000")]), no), None);
    }

    /// #81: on WSL the reason says so; anywhere else it is the words it always was.
    #[test]
    fn the_missing_bus_is_explained_on_wsl_and_unchanged_elsewhere() {
        use hangar_core::wsl::Wsl;
        for wsl in [Wsl::V1, Wsl::V2] {
            let why = no_bus_why(wsl);
            assert!(why.contains("WSL has no desktop session bus") && why.contains("alerts reach your chats"), "{why}");
        }
        assert_eq!(no_bus_why(Wsl::No), "no session bus (no desktop session): alerts reach your chats only");
        // The reason Health shows is this one, with a chat channel suggested.
        let row = crate::health::desktop_check(&crate::notify::DesktopStatus::Unavailable(no_bus_why(Wsl::V2))).expect("a row");
        assert!(row.detail.contains("WSL") && row.remedy.expect("remedy").contains("Slack, Telegram"));
    }

    #[test]
    fn errors_read_as_sentences() {
        assert!(SendError::NoBus.to_string().contains("alerts reach your chats"));
        assert!(SendError::TimedOut.to_string().contains("did not answer"));
        assert_eq!(SendError::Failed("x".into()).to_string(), "no notification service answered: x");
        assert_eq!(SendError::Recent("as it said".into()).to_string(), "as it said");
    }

    #[tokio::test]
    async fn from_env_reads_this_process() {
        let n = LinuxNotifier::from_env(&Clock::system());
        // Whatever this machine has, asking never panics or hangs.
        let _ = n.desktop_status().await;
    }

    // ---- buttons (#72) -------------------------------------------------------------------

    fn offer() -> DesktopOffer {
        DesktopOffer {
            summary: "Hangar: approval needed".into(),
            body: "vote proposes: Reply\n┃ +1 <b>ok</b> & more\u{7}".into(),
            buttons: vec![("a.tok1".into(), "Approve".into()), ("r.tok2".into(), "Reject".into()), ("open".into(), "Open".into())],
        }
    }

    async fn next(rx: &mut broadcast::Receiver<DesktopEvent>) -> DesktopEvent {
        tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("an event in time").expect("open")
    }

    /// The buttons exist only where the server lists `actions` and `body`, and the answer names why.
    #[tokio::test]
    async fn buttons_need_a_server_that_lists_actions_and_body_and_the_status_says_why() {
        for (caps, want) in [
            (vec!["body", "actions"], ActionsStatus::Available { owner: OWNER.into() }),
            (vec!["body"], ActionsStatus::NoActions("the notification server has no buttons (it does not list `actions`)".into())),
            (
                vec!["actions"],
                ActionsStatus::NoActions("the notification server does not show a notification's text (it does not list `body`)".into()),
            ),
        ] {
            let s = serve_full(&caps, false, false, Some(OWNER)).await;
            let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), Clock::system());
            let mut status = n.actions_status().await;
            for _ in 0..100_000 {
                if status != ActionsStatus::Checking {
                    break;
                }
                tokio::task::yield_now().await;
                status = n.actions_status().await;
            }
            assert_eq!(status, want, "{caps:?}");
            s.task.abort();
        }
        // No session bus, and a bus without the service.
        let none = LinuxNotifier::with(None, Duration::from_secs(1), Clock::system());
        assert!(matches!(none.actions_status().await, ActionsStatus::Unavailable(w) if w.contains("no session bus")));
        let s = serve_full(&["body", "actions"], false, false, None).await;
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), Clock::system());
        let mut status = n.actions_status().await;
        while status == ActionsStatus::Checking {
            tokio::task::yield_now().await;
            status = n.actions_status().await;
        }
        assert!(matches!(&status, ActionsStatus::Unavailable(w) if w.contains("did not name its owner")), "{status:?}");
        s.task.abort();
        let down = LinuxNotifier::with(Some("unix:path=/nonexistent/hangar-test-bus".into()), Duration::from_secs(10), Clock::system());
        let mut status = down.actions_status().await;
        while status == ActionsStatus::Checking {
            tokio::task::yield_now().await;
            status = down.actions_status().await;
        }
        assert!(matches!(status, ActionsStatus::Unavailable(w) if w.starts_with("no notification service answered")));
    }

    /// The draft is shown with its line breaks, as `Notify` actions (key, label), and the service's id and owner come back.
    #[tokio::test]
    async fn an_offer_reaches_the_service_with_its_text_and_actions_and_names_the_owner() {
        let s = serve_full(&["body", "actions", "body-markup"], false, false, Some(OWNER)).await;
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), Clock::system());
        let shown = n.show_offer(&offer()).await.expect("shown");
        assert_eq!(shown, Shown { id: 42, owner: OWNER.into() });
        let got = s.received.lock().expect("ok").clone();
        assert_eq!(got.len(), 1);
        let (app, replaces, _, summary, body, actions, hints, timeout) = got[0].clone();
        assert_eq!((app.as_str(), replaces, summary.as_str(), hints, timeout), ("Hangar", 0, "Hangar: approval needed", 0, -1));
        // Line breaks kept, a control character dropped, markup escaped (this server renders it).
        assert_eq!(body, "vote proposes: Reply\n┃ +1 &lt;b&gt;ok&lt;/b&gt; &amp; more");
        assert_eq!(actions, ["a.tok1", "Approve", "r.tok2", "Reject", "open", "Open"]);
        // A server without actions is not asked.
        let plain = serve_full(&["body"], false, false, Some(OWNER)).await;
        let n = LinuxNotifier::with(Some(plain.address.clone()), Duration::from_secs(10), Clock::system());
        assert!(n.show_offer(&offer()).await.expect_err("no buttons").contains("no buttons"));
        assert!(plain.received.lock().expect("ok").is_empty());
        // Nor one that names no owner.
        let ownerless = serve_full(&["body", "actions"], false, false, None).await;
        let n = LinuxNotifier::with(Some(ownerless.address.clone()), Duration::from_secs(10), Clock::system());
        assert!(n.show_offer(&offer()).await.is_err());
        // Nor without a bus.
        assert!(LinuxNotifier::with(None, Duration::from_secs(1), Clock::system()).show_offer(&offer()).await.is_err());
        s.task.abort();
        plain.task.abort();
        ownerless.task.abort();
    }

    /// Only a signal from the bus name that owns the service counts. Every other sender is dropped:
    /// the genuine one sent after the forged ones is the first thing that comes out.
    #[tokio::test]
    async fn only_a_signal_from_the_name_that_owns_the_service_is_passed_on() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), Clock::system());
        let mut events = n.events();
        n.send("t", "b").await.expect("the session is open, and listening");

        // From another unique name (an app on the same bus), and from a name that looks like the service's.
        s.action(":1.66", 42, "a.forged").await;
        s.action("", 42, "a.forged-no-sender").await;
        s.action(":1.990", 42, "a.forged-prefix").await;
        s.signal(":1.66", "NotificationClosed", &(42u32, 2u32)).await;
        // Something the service sent that is not a signal Hangar uses, and one with the wrong body.
        s.signal(OWNER, "ActivationToken", &(42u32, "x".to_string())).await;
        s.signal(OWNER, "ActionInvoked", &(1u32, 2u32)).await;
        s.signal(OWNER, "NotificationClosed", &("x".to_string(),)).await;
        // The service itself.
        s.action(OWNER, 42, "a.real").await;
        s.signal(OWNER, "NotificationClosed", &(42u32, 2u32)).await;
        assert_eq!(next(&mut events).await, DesktopEvent::Action { id: 42, key: "a.real".into(), owner: OWNER.into() });
        assert_eq!(next(&mut events).await, DesktopEvent::Closed { id: 42, reason: 2, owner: OWNER.into() });
        assert!(events.try_recv().is_err(), "nothing else got through");
        s.task.abort();
    }

    /// The owner is asked each time: a service that has gone, or whose name another process took, is not believed.
    #[tokio::test]
    async fn a_signal_is_checked_against_who_owns_the_name_now() {
        let s = serve_full(&["body", "actions"], false, false, None).await;
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), Clock::system());
        let mut events = n.events();
        // A session whose service names no owner (it went away after the capabilities were read) is still
        // listening, but the bus says nobody owns the name: nothing counts.
        let session = n.session().await.expect("session");
        s.action(OWNER, 42, "a.real").await;
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(events.try_recv().is_err());
        drop(session);
        s.task.abort();
    }

    #[tokio::test]
    async fn close_notification_asks_the_service_and_open_runs_the_opener_with_only_the_link() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), Clock::system());
        n.close_notification(42).await;
        assert_eq!(*s.closed.lock().expect("ok"), vec![42]);
        // Without a bus nothing is attempted.
        LinuxNotifier::with(None, Duration::from_secs(1), Clock::system()).close_notification(1).await;
        s.task.abort();
        // The opener gets one argument, the link; a missing program is a logged failure, never a panic.
        crate::notify::open_url(std::path::Path::new("true"), "http://127.0.0.1:7878/#/inbox/d1").expect("ran");
        assert!(crate::notify::open_url(std::path::Path::new("/nonexistent/xdg-open"), "x").is_err());
        let mut n = LinuxNotifier::with(None, Duration::from_secs(1), Clock::system());
        Arc::get_mut(&mut n.inner).expect("sole").opener = "true".into();
        n.open_link("http://127.0.0.1:7878/#/inbox/d1");
        Arc::get_mut(&mut n.inner).expect("sole").opener = "/nonexistent/xdg-open".into();
        n.open_link("http://127.0.0.1:7878/#/inbox/d1");
    }

    /// What the service said about itself is its owner's: when the name changes hands (the daemon was replaced), the
    /// session is opened again before anything is offered, so the new daemon's capabilities (and markup) are what count.
    #[tokio::test]
    async fn a_service_replaced_under_the_session_is_asked_again_before_anything_is_offered() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), Clock::system());
        assert_eq!(n.show_offer(&offer()).await.expect("shown").owner, OWNER);
        assert_eq!(s.received.lock().expect("ok")[0].4, "vote proposes: Reply\n┃ +1 <b>ok</b> & more", "no markup here");
        let session = n.session().await.expect("session");
        assert_eq!(session.owner.as_deref(), Some(OWNER));

        // A daemon that renders markup takes the name: the next offer is escaped for it, and says who owns it.
        *s.owner.lock().expect("ok") = Some(":1.100".into());
        *s.caps.lock().expect("ok") = vec!["body".into(), "actions".into(), "body-markup".into()];
        assert_eq!(n.actions_status().await, ActionsStatus::Available { owner: ":1.100".into() });
        let shown = n.show_offer(&offer()).await.expect("shown");
        assert_eq!(shown.owner, ":1.100");
        assert_eq!(s.received.lock().expect("ok")[1].4, "vote proposes: Reply\n┃ +1 &lt;b&gt;ok&lt;/b&gt; &amp; more");

        // One without buttons takes it over: Available is not served from the old session's memory.
        *s.owner.lock().expect("ok") = Some(":1.101".into());
        *s.caps.lock().expect("ok") = vec!["body".into()];
        let status = n.actions_status().await;
        assert!(matches!(&status, ActionsStatus::NoActions(w) if w.contains("no buttons")), "{status:?}");
        assert!(n.show_offer(&offer()).await.is_err());
        assert_eq!(s.received.lock().expect("ok").len(), 2, "nothing was offered to it");
        // And one that names nobody.
        *s.caps.lock().expect("ok") = vec!["body".into(), "actions".into()];
        *s.owner.lock().expect("ok") = None;
        assert!(matches!(n.actions_status().await, ActionsStatus::Unavailable(_)));
        s.task.abort();
    }

    /// `AddMatch` is a call to the bus like the others: a bus that never answers it makes the session fail in time.
    #[tokio::test]
    async fn a_bus_that_never_answers_the_subscription_times_out_like_every_other_step() {
        let s = serve_full_with(&["body", "actions"], false, false, Some(OWNER), true).await;
        let clock = Clock::manual();
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(5), clock.clone());
        let opening = {
            let n = n.clone();
            tokio::spawn(async move { n.session().await.map(|_| ()) })
        };
        // The connection and the capabilities answered; the subscription is the one call left waiting, with its timer.
        while !s.match_seen.load(std::sync::atomic::Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
        at_once(clock.until_timers(1)).await;
        clock.advance(Duration::from_secs(5));
        assert_eq!(at_once(opening).await.expect("joined"), Err(SendError::TimedOut));
        s.task.abort();
    }

    /// The Alerts card says which program answers as the notification service.
    #[tokio::test]
    async fn the_program_answering_as_the_service_is_told_from_the_bus_and_proc() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), Clock::system());
        assert_eq!(LinuxNotifier::with(None, Duration::from_secs(1), Clock::system()).service_program().await, None, "no bus");
        n.session().await.expect("session");
        let me = std::fs::read_link("/proc/self/exe").expect("exe").display().to_string();
        assert_eq!(n.service_program().await.as_deref(), Some(crate::notify::plain_text(&me).as_str()));
        // Nobody owns the name: nothing to say. A pid with no process: nothing either.
        *s.owner.lock().expect("ok") = None;
        assert_eq!(n.service_program().await, None);
        s.task.abort();
    }

    /// A session whose listener has ended hears no presses: it is not reported as available, and the bus is asked
    /// again only after `RETRY_AFTER`, not by every look (a listener that ends at once is not reconnected in a loop).
    #[tokio::test]
    async fn a_session_whose_listener_ended_is_not_available_and_is_opened_again_once_the_wait_is_over() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let clock = Clock::manual();
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), clock.clone());
        let mut events = n.events();
        let session = n.session().await.expect("session");
        assert_eq!(n.actions_status().await, ActionsStatus::Available { owner: OWNER.into() });
        let connections = || s.conns.lock().expect("ok").len();
        assert_eq!(connections(), 1);
        // The listener ends (as it does when the stream ends): the cached session must not be served as open.
        session._watch.0.abort();
        for _ in 0..10_000 {
            if session._watch.0.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(session._watch.0.is_finished());
        drop(session);
        let status = n.actions_status().await;
        assert!(matches!(&status, ActionsStatus::Unavailable(w) if w.contains("the bus closed the connection")), "{status:?}");
        // Within the wait no look, no offer and no send reconnects.
        for _ in 0..5 {
            assert!(matches!(n.actions_status().await, ActionsStatus::Unavailable(_)));
            assert!(matches!(n.desktop_status().await, DesktopStatus::Unavailable(_)));
            assert!(matches!(n.session().await, Err(SendError::Recent(_))));
            assert!(n.show_offer(&offer()).await.is_err());
        }
        clock.advance(RETRY_AFTER - Duration::from_millis(1));
        assert!(matches!(n.actions_status().await, ActionsStatus::Unavailable(_)), "a moment before the wait is over");
        for _ in 0..1_000 {
            tokio::task::yield_now().await;
        }
        assert_eq!(connections(), 1, "not asked again within the wait");
        // Once it is over the next look opens it again, and its listener works.
        clock.advance(Duration::from_millis(1));
        let mut status = n.actions_status().await;
        while status == ActionsStatus::Checking {
            tokio::task::yield_now().await;
            status = n.actions_status().await;
        }
        assert_eq!(status, ActionsStatus::Available { owner: OWNER.into() }, "opened again");
        assert_eq!(connections(), 2);
        s.action(OWNER, 42, "a.real").await;
        assert_eq!(next(&mut events).await, DesktopEvent::Action { id: 42, key: "a.real".into(), owner: OWNER.into() });
        s.task.abort();
    }

    /// Stops a session's listener and waits until it has ended.
    async fn end_listener(session: &Session) {
        session._watch.0.abort();
        for _ in 0..10_000 {
            if session._watch.0.is_finished() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the listener did not end");
    }

    /// A listener that ended long after it was opened says nothing about the bus: the first look reconnects at once, and
    /// a plain notification goes through (nothing is dropped for a minute because a healthy connection was closed once).
    #[tokio::test]
    async fn a_listener_that_ended_long_ago_is_reconnected_at_once_and_a_plain_notification_goes() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let clock = Clock::manual();
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), clock.clone());
        let session = n.session().await.expect("session");
        clock.advance(RETRY_AFTER * 3);
        end_listener(&session).await;
        drop(session);
        // The first look after it: opened again (not "the bus closed the connection"), and a plain notification is sent.
        let mut status = n.actions_status().await;
        assert_ne!(status, ActionsStatus::Unavailable(bus_closed().to_string()), "a healthy bus is not throttled for a minute");
        while status == ActionsStatus::Checking {
            tokio::task::yield_now().await;
            status = n.actions_status().await;
        }
        assert_eq!(status, ActionsStatus::Available { owner: OWNER.into() });
        assert_eq!(s.conns.lock().expect("ok").len(), 2, "reconnected at once");
        // Without a look first: a plain send after another long-ago end goes out on a fresh connection.
        let again = n.session().await.expect("session");
        clock.advance(RETRY_AFTER * 3);
        end_listener(&again).await;
        drop(again);
        n.send("plain", "still goes").await.expect("a plain notification is not dropped");
        assert_eq!(s.received.lock().expect("ok").len(), 1);
        assert_eq!(s.conns.lock().expect("ok").len(), 3);
        s.task.abort();
    }

    /// The wait runs from the death: a quick death seen halfway through it leaves only the other half, not a whole new minute.
    #[tokio::test]
    async fn a_quick_death_seen_late_is_throttled_from_the_death_not_from_the_look() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let clock = Clock::manual();
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), clock.clone());
        let connections = || s.conns.lock().expect("ok").len();
        let session = n.session().await.expect("session");
        end_listener(&session).await;
        drop(session);
        clock.advance(RETRY_AFTER / 2);
        assert!(matches!(n.actions_status().await, ActionsStatus::Unavailable(_)), "half the wait has passed: still waiting");
        clock.advance(RETRY_AFTER / 2 - Duration::from_millis(1));
        assert!(matches!(n.actions_status().await, ActionsStatus::Unavailable(_)), "a moment before the wait since the death is over");
        for _ in 0..1_000 {
            tokio::task::yield_now().await;
        }
        assert_eq!(connections(), 1);
        clock.advance(Duration::from_millis(1));
        n.send("plain", "goes").await.expect("the wait since the death is over: a plain send reconnects and goes");
        assert_eq!(connections(), 2);
        s.task.abort();
    }

    /// A listener that dies right after each open is the bus closing connections: reconnected at most once per `RETRY_AFTER`.
    #[tokio::test]
    async fn a_listener_that_dies_right_after_each_open_is_reconnected_at_most_once_per_wait() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let clock = Clock::manual();
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), clock.clone());
        let connections = || s.conns.lock().expect("ok").len();
        for round in 1..=3usize {
            let session = n.session().await.expect("session");
            assert_eq!(connections(), round);
            end_listener(&session).await;
            drop(session);
            // Quick death: throttled, whatever looks at it.
            for _ in 0..3 {
                assert!(matches!(n.actions_status().await, ActionsStatus::Unavailable(_)));
                assert!(n.send("t", "b").await.is_err());
            }
            for _ in 0..1_000 {
                tokio::task::yield_now().await;
            }
            assert_eq!(connections(), round, "not asked again within the wait");
            clock.advance(RETRY_AFTER);
        }
        s.task.abort();
    }

    /// When the listener's stream really ends (the bus closes the connection), it is judged by when it ended, not by when
    /// anyone looked: one that ended soon after it was opened is throttled for `RETRY_AFTER` from its death (not from the
    /// look, and not at all once that has passed), one that lived long is not.
    #[tokio::test]
    async fn a_listener_whose_stream_ended_is_judged_by_when_it_ended() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let clock = Clock::manual();
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), clock.clone());
        let connections = || s.conns.lock().expect("ok").len();
        // Closed by the bus at once, looked at much later: a quick death all the same.
        let quick = n.session().await.expect("session");
        s.conns.lock().expect("ok").clear();
        for _ in 0..100_000 {
            if quick._watch.0.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(quick._watch.0.is_finished(), "the stream ended when the bus closed the connection");
        clock.advance(RETRY_AFTER * 3);
        drop(quick);
        // The death was quick, but a minute (and more) has passed since it: the wait is over, the look reconnects at
        // once, and a plain notification goes through.
        assert_eq!(connections(), 0);
        n.send("plain", "goes").await.expect("a plain notification is not held up by a death long past");
        assert_eq!(connections(), 1);
        assert_eq!(s.received.lock().expect("ok").len(), 1);
        let mut status = n.actions_status().await;
        while status == ActionsStatus::Checking {
            tokio::task::yield_now().await;
            status = n.actions_status().await;
        }
        assert_eq!(status, ActionsStatus::Available { owner: OWNER.into() });
        // One that lived long, then was closed: the next look reconnects at once.
        clock.advance(RETRY_AFTER * 3);
        let old = n.session().await.expect("session");
        clock.advance(RETRY_AFTER * 3);
        s.conns.lock().expect("ok").clear();
        for _ in 0..100_000 {
            if old._watch.0.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(old._watch.0.is_finished());
        drop(old);
        let mut status = n.actions_status().await;
        assert_ne!(status, ActionsStatus::Unavailable(bus_closed().to_string()));
        while status == ActionsStatus::Checking {
            tokio::task::yield_now().await;
            status = n.actions_status().await;
        }
        assert_eq!(status, ActionsStatus::Available { owner: OWNER.into() });
        s.task.abort();
    }

    /// A copy of a session that has been replaced: the daemon changed hands (the slot was reopened for the new owner), and
    /// then the old connection was closed by the bus, so the old listener's stream ended soon after it opened, while the slot
    /// holds a newer healthy session. Nothing the old copy does may throw the newer one away or throttle the bus.
    async fn stale_beside_newer(s: &Served) -> (LinuxNotifier, Session, Session) {
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), Clock::manual());
        let old = n.session().await.expect("session");
        *s.owner.lock().expect("ok") = Some(":1.100".into());
        assert_eq!(n.actions_status().await, ActionsStatus::Available { owner: ":1.100".into() }, "reopened for the new owner");
        let newer = n.session().await.expect("the newer session");
        assert!(!Arc::ptr_eq(&old._watch, &newer._watch) && !newer._watch.0.is_finished());
        drop(s.conns.lock().expect("ok").remove(0));
        for _ in 0..100_000 {
            if old._watch.0.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(old._watch.0.is_finished(), "the old listener's stream ended when its connection closed");
        assert_eq!(n.recent_failure(), None);
        (n, old, newer)
    }

    /// `current` drops and throttles only the session that is in the slot: an old copy whose listener died quickly while the
    /// slot holds a newer, healthy session throttles nothing, and is answered with the newer one.
    #[tokio::test]
    async fn an_old_sessions_quick_death_does_not_throttle_a_newer_healthy_one() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let (n, old, newer) = stale_beside_newer(&s).await;
        let (got, owner) = n.current(old.clone()).await.expect("answered with the newer session, not a throttled error");
        assert!(Arc::ptr_eq(&got._watch, &newer._watch), "the healthy one in the slot is used");
        assert_eq!(owner.as_deref(), Some(":1.100"));
        assert_eq!(n.recent_failure(), None, "nothing is throttled");
        assert_eq!(s.conns.lock().expect("ok").len(), 1, "only the newer connection is left, and none was opened");
        assert_eq!(n.actions_status().await, ActionsStatus::Available { owner: ":1.100".into() });
        s.task.abort();
    }

    /// A send that fails on a stale copy's dead connection does not discard the newer session in the slot, nor throttle the bus.
    #[tokio::test]
    async fn a_stale_copys_failed_send_leaves_the_newer_session_and_throttles_nothing() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let (n, old, newer) = stale_beside_newer(&s).await;
        let sent = n.deliver(&old, &DesktopCall::new("t", "b", false)).await;
        assert!(sent.is_err(), "the old connection is dead");
        assert_eq!(n.recent_failure(), None, "the bus is not throttled for a stale copy's failure");
        let cached = n.session().await.expect("still the newer session");
        assert!(Arc::ptr_eq(&cached._watch, &newer._watch), "the newer healthy session was not thrown away");
        n.send("plain", "goes").await.expect("a plain notification goes on the newer session");
        assert_eq!(s.conns.lock().expect("ok").len(), 1, "no new connection was needed");
        // The session in the slot failing is another matter: it is dropped and the bus waited on, as before.
        let failing = n.session().await.expect("session");
        s.conns.lock().expect("ok").clear();
        for _ in 0..100_000 {
            if failing._watch.0.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(n.deliver(&failing, &DesktopCall::new("t", "b", false)).await.is_err());
        assert!(n.recent_failure().is_some(), "a failed send on the session in the slot throttles");
        s.task.abort();
    }

    /// The end of the listener task is recorded by a guard inside it, however it ends, so a quick death is never mistaken
    /// for a long life: aborted, ended, or a panic.
    #[tokio::test]
    async fn the_listeners_end_is_recorded_by_a_guard_whether_it_returns_is_aborted_or_panics() {
        let clock = Clock::manual();
        let guard = |at: &Arc<Mutex<Option<Mono>>>| EndGuard { at: at.clone(), clock: clock.clone() };
        // A panic in the task.
        let panicked = Arc::new(Mutex::new(None));
        let g = guard(&panicked);
        clock.advance(Duration::from_secs(7));
        let joined = tokio::spawn(async move {
            let _end = g;
            panic!("the listener task panicked");
        })
        .await;
        assert!(joined.expect_err("it panicked").is_panic());
        assert_eq!(*panicked.lock().expect("ok"), Some(clock.mono()), "the end of a task that panicked was recorded");
        // An abort.
        let aborted = Arc::new(Mutex::new(None));
        let g = guard(&aborted);
        let task = tokio::spawn(async move {
            let _end = g;
            std::future::pending::<()>().await;
        });
        tokio::task::yield_now().await;
        clock.advance(Duration::from_secs(3));
        task.abort();
        let _ = task.await;
        assert_eq!(*aborted.lock().expect("ok"), Some(clock.mono()));
        // The first record stands.
        let g = guard(&aborted);
        clock.advance(Duration::from_secs(60));
        drop(g);
        assert_ne!(*aborted.lock().expect("ok"), Some(clock.mono()), "a later drop does not move the recorded end");
    }

    /// A later failure that is already remembered is not moved earlier by an older one.
    #[tokio::test]
    async fn an_older_failure_does_not_shorten_a_newer_one() {
        let n = LinuxNotifier::with(None, Duration::from_secs(1), Clock::manual());
        let clock = n.inner.clock.clone();
        let early = clock.mono();
        clock.advance(Duration::from_secs(30));
        n.note(Some(&SendError::TimedOut));
        n.note_at(&bus_closed(), early);
        assert_eq!(n.recent_failure(), Some(SendError::TimedOut.to_string()), "the newer failure stands");
        clock.advance(RETRY_AFTER - Duration::from_secs(1));
        assert!(n.recent_failure().is_some());
        clock.advance(Duration::from_secs(1));
        assert_eq!(n.recent_failure(), None);
    }

    /// A session that is replaced stops its listener: signals do not come out twice.
    #[tokio::test]
    async fn the_listener_ends_with_its_session() {
        let s = serve_full(&["body", "actions"], false, false, Some(OWNER)).await;
        let n = LinuxNotifier::with(Some(s.address.clone()), Duration::from_secs(10), Clock::system());
        let session = n.session().await.expect("session");
        let task = session._watch.0.abort_handle();
        assert!(!task.is_finished());
        *n.inner.session.lock().await = None;
        drop(session);
        for _ in 0..10_000 {
            if task.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(task.is_finished());
        s.task.abort();
    }
}
