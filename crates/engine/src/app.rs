//! The menu bar app's side of Hangar (#91): what it may ask (counts), the capture shortcut it listens
//! for, and the line of Verify safety that says a run cannot get the app's way in.
//!
//! The app is a thin client of the loopback API with a session of its own (`authority::Scope::App`).
//! What that session may call is a fixed list in `hangar_server::guard`; this module holds what those
//! calls answer, so the menu bar's count and the console's badge come from the same function.

use hangar_core::enums::Agent;
use hangar_core::spec::settings::{DEFAULT_CAPTURE_HOTKEY, hotkey_problem};
use serde::Serialize;
use serde_json::json;

use crate::overview::AwayBrief;
use crate::{Engine, EngineError, Result};

/// What `GET /api/app/status` answers: only counts and switches, never text of an item or a draft.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AppStatus {
    pub version: &'static str,
    /// The Inbox's "Waiting for me" (the same number as the console's badge).
    pub waiting: usize,
    /// Of those, the critical ones.
    pub critical: usize,
    /// Everything paused (schedules and event sources).
    pub paused: bool,
    /// Away mode while it is on.
    pub away: Option<AwayBrief>,
    pub capture_hotkey: String,
}

impl<S: crate::Scope> Engine<S> {
    /// The menu bar app's numbers. Asking is how the app is known to be there: the moment is kept for Settings.
    pub async fn app_status(&self, from_app: bool) -> Result<AppStatus> {
        if from_app && let Ok(mut seen) = self.inner.app_seen.lock() {
            *seen = Some(self.now());
        }
        let (waiting, critical, paused) = self.inbox_counts().await?;
        Ok(AppStatus {
            version: env!("CARGO_PKG_VERSION"),
            waiting,
            critical,
            paused,
            away: self.away_on(self.now()).map(|a| AwayBrief { episode: a.episode, until: a.until, critical_through: a.critical_through }),
            capture_hotkey: self.registry().settings.capture_hotkey.clone(),
        })
    }

    /// The AI tools that failed Verify safety's `app-channel` line (a run could mint the menu bar app's session) and have
    /// not passed it since. While any did, the app's session is refused and `hangar app connect` mints none. The gate
    /// goes by the flag alone: it stays shut across the tool's upgrades, a changed machine, a re-check that only warned and
    /// a tool that cannot be found right now. A flag that cannot be read (a store error, a value that is not a yes or a no)
    /// counts as set. Only a recorded pass, or the owner's `hangar app clear-gate <tool>`, opens it. A tool never checked,
    /// or whose check could not run, does not block: the required `net-loopback` line already keeps a run off the API.
    pub async fn app_channel_failed(&self) -> Vec<String> {
        let mut out = Vec::new();
        for agent in Agent::ALL {
            let flag = self.store().app_value_raw(&crate::agents::app_channel_key(*agent)).await;
            if flag.map_or(true, |raw| flag_set(raw.as_deref())) {
                out.push(agent.name().to_string());
            }
        }
        out
    }
}

/// What Settings and Health show of the menu bar app (#91).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MenuBarView {
    /// This machine can have the app at all (it is a Mac and Hangar looks in the applications folder).
    pub supported: bool,
    /// `Hangar.app` is there and is Hangar's.
    pub installed: bool,
    /// A folder of that name that is another app's (its bundle id), which `hangar app install` will not replace.
    pub other_app: Option<String>,
    pub version: Option<String>,
    pub hangar_version: &'static str,
    /// Installed, and not the version of this Hangar.
    pub outdated: bool,
    /// When the app last asked for its numbers (since this Hangar started).
    pub last_seen: Option<chrono::DateTime<chrono::Utc>>,
    pub hotkey: String,
    /// What is wrong with the `capture_hotkey` in the file, if anything.
    pub hotkey_problem: Option<String>,
}

/// Whether the stored text of a gate flag says it is set: only no row, `null` and `false` say it is not; a damaged row is
/// read as set (a gate that cannot be read stays shut).
pub fn flag_set(raw: Option<&str>) -> bool {
    !matches!(raw.map(str::trim), None | Some("null") | Some("false"))
}

/// The text of an `Info.plist`: as written when it is XML; a binary one (`bplist`, which some tools save) is read through
/// `plutil -convert xml1`, which macOS has.
fn read_plist(path: &std::path::Path) -> Option<String> {
    read_plist_with(path, plutil_to_xml)
}

/// [`read_plist`] with the converter given: a binary list is converted at most once for as long as the file is as it was.
fn read_plist_with(path: &std::path::Path, convert: impl Fn(&std::path::Path) -> Option<String>) -> Option<String> {
    use std::sync::{Mutex, OnceLock};
    type Converted = Vec<(std::path::PathBuf, std::time::SystemTime, u64, String)>;
    static CACHE: OnceLock<Mutex<Converted>> = OnceLock::new();
    let bytes = std::fs::read(path).ok()?;
    if !bytes.starts_with(b"bplist") {
        return String::from_utf8(bytes).ok();
    }
    let meta = std::fs::metadata(path).ok()?;
    let (mtime, len) = (meta.modified().ok()?, meta.len());
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    if let Some((_, _, _, text)) = cache.lock().ok()?.iter().find(|(p, t, l, _)| p == path && *t == mtime && *l == len) {
        return Some(text.clone());
    }
    let text = convert(path)?;
    let mut cached = cache.lock().ok()?;
    cached.retain(|(p, ..)| p != path);
    cached.push((path.to_path_buf(), mtime, len, text.clone()));
    Some(text)
}

/// `plutil -convert xml1` of a property list (macOS), for at most two seconds.
fn plutil_to_xml(path: &std::path::Path) -> Option<String> {
    run_text(
        "/usr/bin/plutil",
        &["-convert".as_ref(), "xml1".as_ref(), "-o".as_ref(), "-".as_ref(), path.as_os_str()],
        std::time::Duration::from_secs(2),
    )
}

/// What `program` prints, when it ends well within `limit`; `None` when it cannot start, fails or runs too long (it is killed).
fn run_text(program: &str, args: &[&std::ffi::OsStr], limit: std::time::Duration) -> Option<String> {
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + limit;
    while child.try_wait().ok()?.is_none() {
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let out = child.wait_with_output().ok().filter(|o| o.status.success())?;
    String::from_utf8(out.stdout).ok()
}

/// The value of `<key>name</key><string>…</string>` in an XML property list, unescaped.
pub fn plist_string(xml: &str, name: &str) -> Option<String> {
    let after = xml.split_once(&format!("<key>{name}</key>"))?.1;
    let rest = after.trim_start().strip_prefix("<string>")?;
    let value = rest.split_once("</string>")?.0;
    Some(value.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#64;", "@").replace("&amp;", "&"))
}

impl<S: crate::Scope> Engine<S> {
    /// The menu bar app as Settings and Health show it: read from the bundle's `Info.plist`, never run.
    pub fn menubar_view(&self) -> MenuBarView {
        let hotkey = self.registry().settings.capture_hotkey.clone();
        let mut v = MenuBarView {
            supported: self.inner.applications.is_some(),
            installed: false,
            other_app: None,
            version: None,
            hangar_version: env!("CARGO_PKG_VERSION"),
            outdated: false,
            last_seen: self.inner.app_seen.lock().ok().and_then(|s| *s),
            hotkey_problem: hotkey_problem(&hotkey),
            hotkey,
        };
        let Some(dir) = &self.inner.applications else { return v };
        let Some(xml) = read_plist(&dir.join("Hangar.app/Contents/Info.plist")) else { return v };
        match plist_string(&xml, "CFBundleIdentifier") {
            Some(id) if id == "io.github.pawansikawat.hangar" => {
                v.installed = true;
                v.version = plist_string(&xml, "CFBundleShortVersionString");
                v.outdated = v.version.as_deref() != Some(v.hangar_version);
            }
            other => v.other_app = Some(other.unwrap_or_else(|| "unknown".into())),
        }
        v
    }
}

impl Engine {
    /// The owner's way out of a gate that a tool can never clear on its own (its sandbox hides the program, say): the flag
    /// is removed and the audit log says so. Only the command line reaches this, never the app's session.
    pub async fn clear_app_channel_gate(&self, agent: Agent) -> Result<bool> {
        let key = crate::agents::app_channel_key(agent);
        let was =
            !matches!(self.store().app_value(&key).await?, None | Some(serde_json::Value::Null) | Some(serde_json::Value::Bool(false)));
        self.store().set_app_value(&key, &serde_json::Value::Null).await?;
        self.audit("me", "auth.app_gate_cleared", "session".into(), json!({ "tool": agent.as_str(), "was_set": was })).await;
        Ok(was)
    }

    /// Say in the audit log that the menu bar app got a session (`hangar app connect`) or that it was removed.
    pub async fn note_app_session(&self, action: &str, label: &str) {
        self.audit("me", action, "session".into(), json!({ "label": label })).await;
    }

    /// Change the menu bar app's capture shortcut: the `capture_hotkey` line of `hangar.yaml` (left out when it is the
    /// default). `off` turns it off. Checked first, so a bad one is told apart from a file that would not load.
    pub async fn set_capture_hotkey(&self, hotkey: &str) -> Result<()> {
        let hotkey = hotkey.trim();
        if let Some(why) = hotkey_problem(hotkey) {
            return Err(EngineError::Invalid(why));
        }
        // Unchanged: no write, no audit entry.
        if self.registry().settings.capture_hotkey == hotkey {
            return Ok(());
        }
        let line = (hotkey != DEFAULT_CAPTURE_HOTKEY).then(|| format!("capture_hotkey: {hotkey}"));
        let rel = self
            .edit_definition(
                &self.layout().settings(),
                |t| Ok(hangar_core::tag_edit::set_top_entry(t, "capture_hotkey", line.as_deref(), &[])),
                "this setting",
            )
            .await?;
        self.audit("me", "settings.capture_hotkey", "settings".into(), json!({ "hotkey": hotkey, "file": rel })).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{flag_set, plutil_to_xml, read_plist_with, run_text};
    use std::ffi::OsStr;
    use std::time::Duration;

    #[test]
    fn a_gate_flag_is_set_unless_it_plainly_says_it_is_not() {
        for open in [None, Some("null"), Some("false"), Some(" false\n")] {
            assert!(!flag_set(open), "{open:?}");
        }
        for shut in [Some("true"), Some("garbage"), Some(""), Some("{"), Some("\"false\""), Some("0")] {
            assert!(flag_set(shut), "{shut:?}");
        }
    }

    #[test]
    fn a_program_is_read_only_when_it_ends_well_in_time() {
        let limit = Duration::from_secs(5);
        assert_eq!(run_text("echo", &[OsStr::new("hi")], limit).as_deref(), Some("hi\n"));
        assert_eq!(run_text("false", &[], limit), None, "a failure says nothing");
        assert_eq!(run_text("/no/such/program", &[], limit), None);
        // Too slow: stopped, not waited for.
        let started = std::time::Instant::now();
        assert_eq!(run_text("sleep", &[OsStr::new("30")], Duration::from_millis(50)), None);
        assert!(started.elapsed() < Duration::from_secs(10));
        // The macOS converter on a file that is no property list (or on a system without it) says nothing.
        assert_eq!(plutil_to_xml(std::path::Path::new("/no/such/file")), None);
    }

    #[test]
    fn a_binary_plist_is_converted_once_while_the_file_is_as_it_was() {
        let t = tempfile::tempdir().expect("tempdir");
        let path = t.path().join("Info.plist");
        let calls = std::cell::Cell::new(0);
        let convert = |_: &std::path::Path| {
            calls.set(calls.get() + 1);
            Some(format!("<plist>{}</plist>", calls.get()))
        };
        // Text is read as it is, never converted.
        std::fs::write(&path, "<plist>text</plist>").expect("w");
        assert_eq!(read_plist_with(&path, convert).as_deref(), Some("<plist>text</plist>"));
        assert_eq!(calls.get(), 0);
        std::fs::write(&path, b"bplist00 first").expect("w");
        assert_eq!(read_plist_with(&path, convert).as_deref(), Some("<plist>1</plist>"));
        assert_eq!(read_plist_with(&path, convert).as_deref(), Some("<plist>1</plist>"), "kept while the file is as it was");
        assert_eq!(calls.get(), 1);
        std::fs::write(&path, b"bplist00 a longer second one").expect("w");
        assert_eq!(read_plist_with(&path, convert).as_deref(), Some("<plist>2</plist>"), "converted again once it changed");
        // A converter that fails: nothing, and nothing kept.
        std::fs::write(&path, b"bplist00 third, different").expect("w");
        assert_eq!(read_plist_with(&path, |_| None), None);
        assert_eq!(read_plist_with(&t.path().join("missing"), convert), None);
    }
}
