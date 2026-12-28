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
        let o = self.overview().await?;
        Ok(AppStatus {
            version: env!("CARGO_PKG_VERSION"),
            waiting: o.inbox,
            critical: o.waiting_critical,
            paused: o.paused_all,
            away: o.away,
            capture_hotkey: self.registry().settings.capture_hotkey.clone(),
        })
    }

    /// The installed AI tools that failed Verify safety's `app-channel` line (a run could mint the menu bar app's session)
    /// and have not passed it since. While any did, the app's session is refused and `hangar app connect` mints none. The
    /// gate stays shut across the tool's upgrades, a changed machine and a re-check that only warned ("could not run"):
    /// only a recorded pass opens it. A tool that was never checked, or whose check could not run, does not block: the
    /// required `net-loopback` line already keeps a run off the API, so this line is a second proof, not the only one.
    pub async fn app_channel_failed(&self) -> Vec<String> {
        let mut out = Vec::new();
        for agent in Agent::ALL {
            // The flags first: only a tool that failed is looked at (which may start it), so the usual answer, none,
            // starts nothing: the app asks on every connect and the guard on every request.
            let failed = self
                .store()
                .app_value(&crate::agents::app_channel_key(*agent))
                .await
                .ok()
                .flatten()
                .is_some_and(|v| v.as_bool() == Some(true));
            if !failed {
                continue;
            }
            let info = self.detect_agent(*agent, false).await;
            if info.path.is_some() && info.unrunnable.is_none() {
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
        let Ok(xml) = std::fs::read_to_string(dir.join("Hangar.app/Contents/Info.plist")) else { return v };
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
                |t| {
                    // Nothing to remove from a file that has no such line: an empty one stays empty.
                    if line.is_none() && !t.lines().any(|l| l.starts_with("capture_hotkey:")) {
                        return Ok(t.to_string());
                    }
                    Ok(hangar_core::tag_edit::set_top_entry(t, "capture_hotkey", line.as_deref(), &[]))
                },
                "this setting",
            )
            .await?;
        self.audit("me", "settings.capture_hotkey", "settings".into(), json!({ "hotkey": hotkey, "file": rel })).await;
        Ok(())
    }
}
