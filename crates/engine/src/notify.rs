//! Getting the owner's attention: desktop notifications (macOS through
//! `osascript`, Linux over the session D-Bus in `notify_dbus`), and the
//! platform-independent message they are built from, so it is tested everywhere.

use std::fmt::Debug;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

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

/// Something that can tell the owner about an event.
#[async_trait]
pub trait Notifier: Send + Sync + Debug {
    fn notify(&self, title: &str, body: &str);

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
    /// None: notification actions (approving from the notification) are out of scope.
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
}

/// Records notifications instead of showing them (tests, or notifications off).
#[derive(Debug, Default, Clone)]
pub struct RecordingNotifier {
    pub sent: Arc<Mutex<Vec<(String, String)>>>,
    /// Stands in for a desktop that shows what it is given (the default does not, like `notifications: false`).
    pub shows: bool,
}

impl RecordingNotifier {
    /// A recorder that reports the desktop as able to show notifications, so what it records counts as shown.
    pub fn showing() -> Self {
        Self { shows: true, ..Self::default() }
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
}

#[cfg(test)]
mod tests {
    use super::{
        DesktopCall, DesktopStatus, MacNotifier, Notifier, RecordingNotifier, applescript_string, notification_script, plain_text,
        run_script,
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

    #[tokio::test]
    async fn the_platform_notifier_never_fails_without_a_desktop() {
        let n = super::platform_notifier(&crate::Clock::system());
        n.notify("t", "b");
        let _ = n.desktop_status().await;
    }
}
