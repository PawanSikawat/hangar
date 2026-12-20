//! Getting the owner's attention.

use std::fmt::Debug;
use std::sync::{Arc, Mutex};

/// Something that can tell the owner about an event.
pub trait Notifier: Send + Sync + Debug {
    fn notify(&self, title: &str, body: &str);
}

/// macOS notifications through `osascript`. Best effort: failures are logged.
#[derive(Debug, Default, Clone, Copy)]
pub struct MacNotifier;

/// Quote text for an AppleScript string literal.
fn applescript_string(s: &str) -> String {
    let escaped: String = s
        .chars()
        .take(240)
        .flat_map(|c| match c {
            '"' => vec!['\\', '"'],
            '\\' => vec!['\\', '\\'],
            '\n' | '\r' => vec![' '],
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
}

/// Records notifications instead of showing them (tests, or notifications off).
#[derive(Debug, Default, Clone)]
pub struct RecordingNotifier {
    pub sent: Arc<Mutex<Vec<(String, String)>>>,
}

impl Notifier for RecordingNotifier {
    fn notify(&self, title: &str, body: &str) {
        if let Ok(mut s) = self.sent.lock() {
            s.push((title.into(), body.into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{applescript_string, notification_script, run_script};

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
}
