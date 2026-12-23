//! Getting the owner's attention: desktop notifications (macOS through
//! `osascript`, Linux over the session D-Bus in `notify_dbus`), and the
//! platform-independent message they are built from, so it is tested everywhere.

use std::fmt::Debug;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tokio::sync::broadcast;

/// Whether the desktop can show Hangar's notifications, for the health check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopStatus {
    /// This notifier does not show desktop notifications (tests, or `notifications: false`): nothing to report.
    Off,
    /// Alerts show as desktop notifications.
    Available,
    /// Not known yet: the service is being asked, in the background.
    Checking,
    /// They cannot: why (no session bus, no notification service). Alerts still reach chats.
    Unavailable(String),
}

/// Whether the desktop's notifications can carry decision buttons now (#72).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionsStatus {
    /// This notifier shows no desktop notifications (tests, or `notifications: false`): nothing to say.
    Off,
    /// macOS: a notification from a script cannot carry buttons; it opens the Inbox.
    Unsupported,
    /// Not known yet: the service is being asked, in the background.
    Checking,
    /// There is no session bus or no notification service: why.
    Unavailable(String),
    /// The service answers but cannot show buttons or the draft's text: why.
    NoActions(String),
    /// Buttons work. `owner` is the bus name that owns the notification service now (its unique name),
    /// the only sender whose signals count.
    Available { owner: String },
}

/// A notification that carries a draft with decision buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopOffer {
    pub summary: String,
    pub body: String,
    /// `(action key, label)`, in the order shown. The key of Approve and Reject carries the one-time token.
    pub buttons: Vec<(String, String)>,
}

/// A notification the service accepted: its id, and the bus name that owned the service when it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub id: u32,
    pub owner: String,
}

/// What the notification service reported, already checked to come from the service that owns
/// `org.freedesktop.Notifications` (`owner` is its bus name): the notifier drops everything else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopEvent {
    /// A button (or the notification itself, `default`) was used.
    Action { id: u32, key: String, owner: String },
    /// The notification was closed: why, as the service numbers it (2: dismissed by the user).
    Closed { id: u32, reason: u32, owner: String },
}

impl DesktopEvent {
    /// The notification it is about.
    pub fn id(&self) -> u32 {
        match self {
            DesktopEvent::Action { id, .. } | DesktopEvent::Closed { id, .. } => *id,
        }
    }
}

/// Something that can tell the owner about an event.
#[async_trait]
pub trait Notifier: Send + Sync + Debug {
    fn notify(&self, title: &str, body: &str);

    /// Whether a notification with buttons can be shown now. Never blocks for long.
    async fn actions_status(&self) -> ActionsStatus {
        ActionsStatus::Off
    }

    /// Show a draft with its buttons.
    async fn show_offer(&self, _offer: &DesktopOffer) -> Result<Shown, String> {
        Err("this notifier cannot carry buttons".into())
    }

    /// Take a notification away (a decision was made elsewhere). Best effort.
    async fn close_notification(&self, _id: u32) {}

    /// The program that answers as the notification service (its executable), for the Alerts card: a same-user
    /// process can claim the name when no daemon holds it. Best effort; none when it cannot be told.
    async fn service_program(&self) -> Option<String> {
        None
    }

    /// Open Hangar's own link (the Inbox) in the owner's browser. Best effort.
    fn open_link(&self, _url: &str) {}

    /// What the notification service reports. A notifier without buttons has none: the receiver is closed.
    fn events(&self) -> broadcast::Receiver<DesktopEvent> {
        broadcast::channel(1).1
    }

    /// Whether `notify` can reach the desktop now. Never blocks for long: a slow service is "unavailable".
    async fn desktop_status(&self) -> DesktopStatus {
        DesktopStatus::Off
    }
}

/// The longest title or body, in characters, that goes to the desktop.
const MAX_TEXT: usize = 240;

/// Event text as one line of plain text for a notification: line breaks and tabs become
/// spaces, other control characters are dropped, and it is cut at [`MAX_TEXT`] characters.
pub(crate) fn plain_text(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\n' | '\r' | '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .take(MAX_TEXT)
        .collect()
}

/// Escape `&`, `<` and `>` for a notification server that renders the body as markup.
fn escape_markup(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The arguments of `org.freedesktop.Notifications.Notify`, in order. Built here, away from
/// any D-Bus code, so what goes over the wire is tested on every platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopCall {
    pub app_name: &'static str,
    /// 0: a new notification, never a replacement.
    pub replaces_id: u32,
    pub icon: &'static str,
    pub summary: String,
    pub body: String,
    /// Notification actions as the service takes them: key, label, key, label. Empty: none.
    pub actions: Vec<String>,
    /// None: no hints.
    pub hints: Vec<(&'static str, String)>,
    /// -1: the server's own default.
    pub expire_timeout: i32,
}

impl DesktopCall {
    /// The call for an alert: the title is the summary and the text the body, as on macOS
    /// (title and text). `markup` is whether the server renders the body as markup, in
    /// which case the text is escaped so event text cannot style or link itself.
    pub fn new(title: &str, body: &str, markup: bool) -> Self {
        let body = plain_text(body);
        Self {
            app_name: "Hangar",
            replaces_id: 0,
            icon: "dialog-information",
            summary: plain_text(title),
            body: if markup { escape_markup(&body) } else { body },
            actions: Vec::new(),
            hints: Vec::new(),
            expire_timeout: -1,
        }
    }
}

impl DesktopCall {
    /// The call for a draft with buttons (#72): the text keeps its line breaks (the draft is shown as
    /// the chats show it), with the same control-character and markup handling as an alert.
    pub fn offer(o: &DesktopOffer, markup: bool) -> Self {
        let body: String = o.body.chars().filter(|c| matches!(c, '\n' | '\t') || !c.is_control()).collect();
        Self {
            summary: plain_text(&o.summary),
            body: if markup { escape_markup(&body) } else { body },
            actions: o.buttons.iter().flat_map(|(k, l)| [k.clone(), l.clone()]).collect(),
            ..Self::new("", "", false)
        }
    }
}

/// Run `program url` detached, for the Open button. Only Hangar's own link is passed.
#[cfg(target_os = "linux")]
pub(crate) fn open_url(program: &std::path::Path, url: &str) -> std::io::Result<()> {
    use std::process::Stdio;
    let mut child =
        std::process::Command::new(program).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    // Reaped in the background so it never lingers as a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// The notifier for this platform: the session D-Bus on Linux, `osascript` on macOS, nothing elsewhere.
pub fn platform_notifier(clock: &crate::Clock) -> Arc<dyn Notifier> {
    #[cfg(target_os = "linux")]
    {
        Arc::new(crate::notify_dbus::LinuxNotifier::from_env(clock))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = clock;
        Arc::new(MacNotifier)
    }
}

/// macOS notifications through `osascript`. Best effort: failures are logged.
#[derive(Debug, Default, Clone, Copy)]
pub struct MacNotifier;

/// Quote text for an AppleScript string literal.
fn applescript_string(s: &str) -> String {
    let escaped: String = plain_text(s)
        .chars()
        .flat_map(|c| match c {
            '"' => vec!['\\', '"'],
            '\\' => vec!['\\', '\\'],
            c => vec![c],
        })
        .collect();
    format!("\"{escaped}\"")
}

/// The AppleScript that shows a notification.
fn notification_script(title: &str, body: &str) -> String {
    format!("display notification {} with title \"Hangar\" subtitle {}", applescript_string(body), applescript_string(title))
}

/// Run `program -` with the script on its stdin. Event text (run titles, mail
/// subjects) never goes on a command line, where `ps` shows it (#40 Z4-F05).
async fn run_script(program: &std::path::Path, script: String) -> std::io::Result<std::process::Output> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    let mut child =
        tokio::process::Command::new(program).arg("-").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(script.as_bytes()).await?;
    }
    child.wait_with_output().await
}

#[async_trait]
impl Notifier for MacNotifier {
    fn notify(&self, title: &str, body: &str) {
        if !cfg!(target_os = "macos") {
            return;
        }
        let script = notification_script(title, body);
        tokio::spawn(async move {
            match run_script(std::path::Path::new("osascript"), script).await {
                Ok(o) if o.status.success() => {}
                Ok(o) => tracing::debug!("notification failed: {}", String::from_utf8_lossy(&o.stderr)),
                Err(e) => tracing::debug!("notification failed: {e}"),
            }
        });
    }

    async fn desktop_status(&self) -> DesktopStatus {
        if cfg!(target_os = "macos") { DesktopStatus::Available } else { DesktopStatus::Off }
    }

    /// `osascript` cannot add buttons, and a signed helper app is not shipped: a notification opens the Inbox.
    async fn actions_status(&self) -> ActionsStatus {
        if cfg!(target_os = "macos") { ActionsStatus::Unsupported } else { ActionsStatus::Off }
    }
}

/// Records notifications instead of showing them (tests, or notifications off). With
/// [`RecordingNotifier::with_actions`] it also stands in for a notification service with buttons:
/// it records the offers it is given and lets a test report a press.
#[derive(Debug, Clone)]
pub struct RecordingNotifier {
    pub sent: Arc<Mutex<Vec<(String, String)>>>,
    /// The offers shown, with the id each got.
    pub offers: Arc<Mutex<Vec<(u32, DesktopOffer)>>>,
    /// The ids taken away, and the links opened.
    pub closed: Arc<Mutex<Vec<u32>>>,
    pub opened: Arc<Mutex<Vec<String>>>,
    status: Arc<Mutex<ActionsStatus>>,
    /// What `service_program` answers (a test's).
    pub program: Arc<Mutex<Option<String>>>,
    /// Held by a test to keep `show_offer` from answering, while something else happens.
    pub gate: Arc<tokio::sync::Mutex<()>>,
    events: broadcast::Sender<DesktopEvent>,
    /// A test's knobs: the service refuses an offer, or names another owner than the status did.
    refuse: Arc<std::sync::atomic::AtomicBool>,
    shown_owner: Arc<Mutex<Option<String>>>,
    /// Stands in for a desktop that shows what it is given (the default does not, like `notifications: false`).
    pub shows: bool,
}

impl Default for RecordingNotifier {
    fn default() -> Self {
        Self {
            sent: Default::default(),
            offers: Default::default(),
            closed: Default::default(),
            opened: Default::default(),
            status: Arc::new(Mutex::new(ActionsStatus::Off)),
            program: Default::default(),
            gate: Default::default(),
            events: broadcast::channel(64).0,
            refuse: Default::default(),
            shown_owner: Default::default(),
            shows: false,
        }
    }
}

impl RecordingNotifier {
    /// A recorder that reports the desktop as able to show notifications, so what it records counts as shown.
    pub fn showing() -> Self {
        Self { shows: true, ..Self::default() }
    }

    /// One that records into `sent`, shared with other notifiers (two engines on one home).
    pub fn sharing(sent: Arc<Mutex<Vec<(String, String)>>>) -> Self {
        Self { sent, ..Self::default() }
    }

    /// A stand-in for a notification service with buttons, whose bus name is `owner`.
    pub fn with_actions(owner: &str) -> Self {
        let n = Self::default();
        n.set_status(ActionsStatus::Available { owner: owner.into() });
        n
    }

    pub fn set_status(&self, status: ActionsStatus) {
        if let Ok(mut s) = self.status.lock() {
            *s = status;
        }
    }

    /// The service refuses to show an offer (it answers an error).
    pub fn refuse_offers(&self, refuse: bool) {
        self.refuse.store(refuse, std::sync::atomic::Ordering::SeqCst);
    }

    /// The service that takes an offer is `owner`, whatever the status named (it changed in between).
    pub fn shown_by(&self, owner: Option<&str>) {
        if let Ok(mut o) = self.shown_owner.lock() {
            *o = owner.map(str::to_string);
        }
    }

    /// The service reports `event`.
    pub fn emit(&self, event: DesktopEvent) {
        let _ = self.events.send(event);
    }
}

#[async_trait]
impl Notifier for RecordingNotifier {
    fn notify(&self, title: &str, body: &str) {
        if let Ok(mut s) = self.sent.lock() {
            s.push((title.into(), body.into()));
        }
    }

    async fn desktop_status(&self) -> DesktopStatus {
        if self.shows { DesktopStatus::Available } else { DesktopStatus::Off }
    }

    async fn actions_status(&self) -> ActionsStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or(ActionsStatus::Off)
    }

    async fn service_program(&self) -> Option<String> {
        self.program.lock().ok().and_then(|p| p.clone())
    }

    async fn show_offer(&self, offer: &DesktopOffer) -> Result<Shown, String> {
        let ActionsStatus::Available { owner } = self.actions_status().await else { return Err("no buttons here".into()) };
        let _answering = self.gate.lock().await;
        if self.refuse.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("the service refused".into());
        }
        let owner = self.shown_owner.lock().ok().and_then(|o| o.clone()).unwrap_or(owner);
        let mut offers = self.offers.lock().map_err(|e| e.to_string())?;
        let id = offers.len() as u32 + 1;
        offers.push((id, offer.clone()));
        Ok(Shown { id, owner })
    }

    async fn close_notification(&self, id: u32) {
        if let Ok(mut c) = self.closed.lock() {
            c.push(id);
        }
    }

    fn open_link(&self, url: &str) {
        if let Ok(mut o) = self.opened.lock() {
            o.push(url.into());
        }
    }

    fn events(&self) -> broadcast::Receiver<DesktopEvent> {
        self.events.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ActionsStatus, DesktopCall, DesktopEvent, DesktopOffer, DesktopStatus, MacNotifier, Notifier, RecordingNotifier, Shown,
        applescript_string, notification_script, plain_text, run_script,
    };

    #[test]
    fn applescript_strings_cannot_break_out() {
        assert_eq!(applescript_string(r#"say "hi" \ bye"#), r#""say \"hi\" \\ bye""#);
        assert_eq!(applescript_string("a\nb"), "\"a b\"");
    }

    #[test]
    fn the_script_carries_the_text() {
        let script = notification_script("Failed: Sam's run", "body text");
        assert_eq!(script, "display notification \"body text\" with title \"Hangar\" subtitle \"Failed: Sam's run\"");
    }

    /// The text reaches the program on stdin, and its argument list holds none of it.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_script_goes_on_stdin_not_on_the_command_line() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("hangar-notify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("ok");
        let program = dir.join("fake-osascript");
        std::fs::write(&program, "#!/bin/sh\necho \"$@\" > \"$0.args\"\ncat > \"$0.stdin\"\n").expect("ok");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("ok");
        let script = notification_script("Secret subject", "Secret body");
        let out = run_script(&program, script.clone()).await.expect("ok");
        assert!(out.status.success());
        let args = std::fs::read_to_string(dir.join("fake-osascript.args")).expect("ok");
        assert_eq!(args.trim(), "-");
        assert_eq!(std::fs::read_to_string(dir.join("fake-osascript.stdin")).expect("ok"), script);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_missing_program_is_an_error() {
        assert!(run_script(std::path::Path::new("/nonexistent/osascript"), "x".into()).await.is_err());
    }

    #[test]
    fn plain_text_is_one_short_line_without_control_characters() {
        assert_eq!(plain_text("a\nb\r\nc\td"), "a b  c d");
        assert_eq!(plain_text("x\u{1b}[31my\u{7}\u{0}z"), "x[31myz");
        assert_eq!(plain_text(&"é".repeat(500)).chars().count(), 240);
    }

    #[test]
    fn the_desktop_call_carries_title_and_text_and_nothing_else() {
        let call = DesktopCall::new("Failed: Sam's run", "The body\nof it", false);
        assert_eq!(call.app_name, "Hangar");
        assert_eq!(call.replaces_id, 0);
        assert_eq!(call.icon, "dialog-information");
        assert_eq!(call.summary, "Failed: Sam's run");
        assert_eq!(call.body, "The body of it");
        assert!(call.actions.is_empty());
        assert!(call.hints.is_empty());
        assert_eq!(call.expire_timeout, -1);
    }

    #[test]
    fn markup_in_event_text_is_escaped_only_when_the_server_renders_markup() {
        let evil = "<a href=\"http://evil\">pay</a> & <b>bold</b>";
        assert_eq!(DesktopCall::new("t", evil, true).body, "&lt;a href=\"http://evil\"&gt;pay&lt;/a&gt; &amp; &lt;b&gt;bold&lt;/b&gt;");
        assert_eq!(DesktopCall::new("t", evil, false).body, evil);
        // The summary is plain text on every server.
        assert_eq!(DesktopCall::new("<b>x</b>", "b", true).summary, "<b>x</b>");
    }

    #[test]
    fn the_desktop_call_cuts_long_text() {
        let call = DesktopCall::new(&"t".repeat(300), &"b".repeat(300), true);
        assert_eq!((call.summary.len(), call.body.len()), (240, 240));
    }

    #[tokio::test]
    async fn only_the_real_notifiers_report_on_the_desktop() {
        assert_eq!(RecordingNotifier::default().desktop_status().await, DesktopStatus::Off);
        let mac = MacNotifier.desktop_status().await;
        assert_eq!(mac, if cfg!(target_os = "macos") { DesktopStatus::Available } else { DesktopStatus::Off });
    }

    #[test]
    fn an_offer_call_keeps_its_line_breaks_drops_control_characters_and_pairs_the_actions() {
        let o = DesktopOffer {
            summary: "Hangar: approval needed\nnow".into(),
            body: "a\n┃ b\tc\u{7}<d>".into(),
            buttons: vec![("a.t".into(), "Approve".into()), ("open".into(), "Open".into())],
        };
        let c = DesktopCall::offer(&o, false);
        assert_eq!((c.summary.as_str(), c.body.as_str()), ("Hangar: approval needed now", "a\n┃ b\tc<d>"));
        assert_eq!(c.actions, ["a.t", "Approve", "open", "Open"]);
        assert_eq!((c.app_name, c.replaces_id, c.expire_timeout), ("Hangar", 0, -1));
        assert_eq!(DesktopCall::offer(&o, true).body, "a\n┃ b\tc&lt;d&gt;");
    }

    /// Without buttons (macOS, or a notifier that shows nothing): no status to speak of, no offers, no events.
    #[tokio::test]
    async fn a_notifier_without_buttons_says_so_and_refuses_an_offer() {
        let mac = MacNotifier.actions_status().await;
        assert_eq!(mac, if cfg!(target_os = "macos") { ActionsStatus::Unsupported } else { ActionsStatus::Off });
        let offer = DesktopOffer { summary: "s".into(), body: "b".into(), buttons: vec![] };
        assert!(MacNotifier.show_offer(&offer).await.is_err(), "osascript cannot add buttons");
        MacNotifier.close_notification(1).await;
        MacNotifier.open_link("http://127.0.0.1:7878/");
        assert!(matches!(MacNotifier.events().recv().await, Err(tokio::sync::broadcast::error::RecvError::Closed)));
        assert_eq!(RecordingNotifier::default().actions_status().await, ActionsStatus::Off);
        assert!(RecordingNotifier::default().show_offer(&offer).await.is_err());
    }

    #[tokio::test]
    async fn the_recording_notifier_stands_in_for_a_service_with_buttons() {
        let n = RecordingNotifier::with_actions(":1.5");
        let mut events = n.events();
        let offer = DesktopOffer { summary: "s".into(), body: "b".into(), buttons: vec![("r.t".into(), "Reject".into())] };
        assert_eq!(n.show_offer(&offer).await, Ok(Shown { id: 1, owner: ":1.5".into() }));
        assert_eq!(n.show_offer(&offer).await.map(|s| s.id), Ok(2));
        n.shown_by(Some(":1.9"));
        assert_eq!(n.show_offer(&offer).await.map(|s| s.owner), Ok(":1.9".to_string()));
        n.refuse_offers(true);
        assert!(n.show_offer(&offer).await.is_err());
        n.close_notification(2).await;
        n.open_link("http://h/");
        n.emit(DesktopEvent::Closed { id: 1, reason: 2, owner: ":1.5".into() });
        assert_eq!(events.recv().await, Ok(DesktopEvent::Closed { id: 1, reason: 2, owner: ":1.5".into() }));
        assert_eq!((n.closed.lock().expect("ok").clone(), n.opened.lock().expect("ok").clone()), (vec![2], vec!["http://h/".to_string()]));
        let shared = RecordingNotifier::sharing(n.sent.clone());
        shared.notify("t", "b");
        assert_eq!(n.sent.lock().expect("ok").len(), 1, "one record, two notifiers");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_opener_gets_the_link_alone_and_a_missing_program_is_an_error() {
        assert!(super::open_url(std::path::Path::new("true"), "http://127.0.0.1:7878/").is_ok());
        assert!(super::open_url(std::path::Path::new("/nonexistent/xdg-open"), "x").is_err());
    }

    #[tokio::test]
    async fn the_platform_notifier_never_fails_without_a_desktop() {
        let n = super::platform_notifier(&crate::Clock::system());
        n.notify("t", "b");
        let _ = n.desktop_status().await;
    }
}
