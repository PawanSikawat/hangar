//! Desktop notifications on Linux: `org.freedesktop.Notifications` over the session
//! D-Bus, in process (#51). The event text travels as D-Bus arguments, never on a
//! command line where `ps` shows it (#40 Z4-F05), so `notify-send` is not used.
//!
//! Best effort and never in the way: a notification is sent from its own task, every
//! step has a timeout, and a missing bus or service only makes `desktop_status` say why
//! (logged once). Without a session (SSH, a server, a service started outside a desktop
//! session) nothing is attempted, and alerts still reach Telegram, Slack and the others.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use zbus::Connection;
use zbus::Variant;

use crate::Clock;
use crate::notify::{DesktopCall, DesktopStatus, Notifier};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// How long connecting, or the service answering one call, may take.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Where the session bus is, as the D-Bus specification has it: `DBUS_SESSION_BUS_ADDRESS`,
/// else the user's runtime folder's `bus` socket (`exists` says whether a path does).
fn session_address(var: impl Fn(&str) -> Option<String>, exists: impl Fn(&str) -> bool) -> Option<String> {
    if let Some(a) = var("DBUS_SESSION_BUS_ADDRESS").filter(|a| !a.trim().is_empty()) {
        return Some(a);
    }
    let path = format!("{}/bus", var("XDG_RUNTIME_DIR").filter(|d| d.starts_with('/'))?);
    exists(&path).then(|| format!("unix:path={path}"))
}

/// Why a notification did not go out.
#[derive(Debug, PartialEq, Eq)]
enum SendError {
    NoBus,
    TimedOut,
    Failed(String),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoBus => f.write_str("no session bus (no desktop session): alerts reach your chats only"),
            Self::TimedOut => f.write_str("the notification service did not answer in time"),
            Self::Failed(e) => write!(f, "no notification service answered: {e}"),
        }
    }
}

/// A connection to the bus and what the service said about itself.
#[derive(Debug, Clone)]
struct Session {
    conn: Connection,
    /// The server renders the body as markup (so event text is escaped).
    markup: bool,
}

#[derive(Debug)]
struct Inner {
    address: Option<String>,
    timeout: Duration,
    /// Where the timeouts count time (a test advances a manual clock).
    clock: Clock,
    session: tokio::sync::Mutex<Option<Session>>,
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
        Self { inner: Arc::new(Inner { address, timeout, clock, session: tokio::sync::Mutex::new(None), said: AtomicBool::new(false) }) }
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
        let mut slot = self.inner.session.lock().await;
        if let Some(s) = slot.as_ref() {
            return Ok(s.clone());
        }
        let step = |e: zbus::Error| SendError::Failed(e.to_string());
        let build = zbus::connection::Builder::address(address).build();
        let conn = self.inner.clock.timeout(self.inner.timeout, build).await.map_err(|_| SendError::TimedOut)?.map_err(step)?;
        let caps = conn.call_method(Some(SERVICE), PATH, Some(SERVICE), "GetCapabilities", &());
        let reply = self.inner.clock.timeout(self.inner.timeout, caps).await.map_err(|_| SendError::TimedOut)?.map_err(step)?;
        let capabilities: Vec<String> = reply.body().deserialize().map_err(|e| SendError::Failed(e.to_string()))?;
        let session = Session { conn, markup: capabilities.iter().any(|c| c == "body-markup") };
        *slot = Some(session.clone());
        Ok(session)
    }

    /// Show one notification, waiting for the service's id for it.
    async fn send(&self, title: &str, body: &str) -> Result<(), SendError> {
        let session = self.session().await?;
        let call = DesktopCall::new(title, body, session.markup);
        let hints: std::collections::HashMap<&str, Variant<'_>> = call.hints.iter().map(|(k, v)| (*k, Variant::from(v.as_str()))).collect();
        let args = (call.app_name, call.replaces_id, call.icon, &call.summary, &call.body, &call.actions, hints, call.expire_timeout);
        let sent = session.conn.call_method(Some(SERVICE), PATH, Some(SERVICE), "Notify", &args);
        let out = self.inner.clock.timeout(self.inner.timeout, sent).await;
        let failed = match out {
            Ok(Ok(_)) => return Ok(()),
            Ok(Err(e)) => SendError::Failed(e.to_string()),
            Err(_) => SendError::TimedOut,
        };
        // A bus that went away is reconnected to on the next notification.
        *self.inner.session.lock().await = None;
        Err(failed)
    }
}

#[async_trait]
impl Notifier for LinuxNotifier {
    fn notify(&self, title: &str, body: &str) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        let (me, title, body) = (self.clone(), title.to_string(), body.to_string());
        runtime.spawn(async move {
            if let Err(e) = me.send(&title, &body).await {
                tracing::debug!("notification failed: {e}");
            }
        });
    }

    async fn desktop_status(&self) -> DesktopStatus {
        match self.session().await {
            Ok(_) => DesktopStatus::Available,
            Err(e) => DesktopStatus::Unavailable(e.to_string()),
        }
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
    struct Daemon;

    #[interface(name = "org.freedesktop.DBus")]
    impl Daemon {
        fn hello(&self) -> String {
            ":1.7".into()
        }
    }

    /// A notification service that records each call, with the capabilities it was told to have.
    struct Service {
        received: Received,
        capabilities: Vec<String>,
        /// Never answers `Notify`.
        hang: bool,
    }

    #[interface(name = "org.freedesktop.Notifications")]
    impl Service {
        fn get_capabilities(&self) -> Vec<String> {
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
    }

    /// Serve one client on a private socket, as a session bus with a notification service would.
    /// Returns the address, a handle that keeps the connection alive, and the record of calls.
    async fn serve(capabilities: &[&str], hang: bool) -> (String, tempfile::TempDir, Received, tokio::task::JoinHandle<()>) {
        let dir = tempfile::tempdir().expect("ok");
        let path = dir.path().join("bus");
        let listener = tokio::net::UnixListener::bind(&path).expect("ok");
        let received = Received::default();
        let service = Service { received: received.clone(), capabilities: capabilities.iter().map(|c| c.to_string()).collect(), hang };
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let stream = stream.into_std().expect("ok");
                stream.set_nonblocking(true).expect("ok");
                // A fresh service per client, sharing the record.
                let service =
                    Service { received: service.received.clone(), capabilities: service.capabilities.clone(), hang: service.hang };
                let conn = zbus::connection::Builder::unix_stream(stream)
                    .server(zbus::Guid::generate())
                    .p2p()
                    .serve_at("/org/freedesktop/DBus", Daemon)
                    .serve_at(PATH, service)
                    .build()
                    .await
                    .expect("ok");
                // Keep serving until the test ends.
                std::mem::forget(conn);
            }
        });
        (format!("unix:path={}", path.display()), dir, received, task)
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
        assert_eq!(n.desktop_status().await, DesktopStatus::Available);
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
        let DesktopStatus::Unavailable(why) = n.desktop_status().await else { panic!("available") };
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
                    .serve_at("/org/freedesktop/DBus", Daemon)
                    .build()
                    .await
                    .expect("ok");
                std::mem::forget(conn);
            }
        });
        let n = LinuxNotifier::with(Some(format!("unix:path={}", path.display())), Duration::from_secs(10), Clock::system());
        let DesktopStatus::Unavailable(why) = n.desktop_status().await else { panic!("available") };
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

    #[test]
    fn errors_read_as_sentences() {
        assert!(SendError::NoBus.to_string().contains("alerts reach your chats"));
        assert!(SendError::TimedOut.to_string().contains("did not answer"));
        assert_eq!(SendError::Failed("x".into()).to_string(), "no notification service answered: x");
    }

    #[tokio::test]
    async fn from_env_reads_this_process() {
        let n = LinuxNotifier::from_env(&Clock::system());
        // Whatever this machine has, asking never panics or hangs.
        let _ = n.desktop_status().await;
    }
}
