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

impl Notifier for MacNotifier {
    fn notify(&self, title: &str, body: &str) {
        if !cfg!(target_os = "macos") {
            return;
        }
        let script =
            format!("display notification {} with title \"Hangar\" subtitle {}", applescript_string(body), applescript_string(title));
        tokio::spawn(async move {
            match tokio::process::Command::new("osascript").arg("-e").arg(script).output().await {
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
    use super::applescript_string;

    #[test]
    fn applescript_strings_cannot_break_out() {
        assert_eq!(applescript_string(r#"say "hi" \ bye"#), r#""say \"hi\" \\ bye""#);
        assert_eq!(applescript_string("a\nb"), "\"a b\"");
    }
}
