//! The menu bar app's side of Hangar (#91): what it may ask (counts), the capture shortcut it listens
//! for, and the line of Verify safety that says a run cannot get the app's way in.
//!
//! The app is a thin client of the loopback API with a session of its own (`authority::Scope::App`).
//! What that session may call is a fixed list in `hangar_server::guard`; this module holds what those
//! calls answer, so the menu bar's count and the console's badge come from the same function.

use hangar_confine::probe::APP_CHANNEL_CHECK;
use hangar_core::enums::{Agent, CheckStatus};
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
    /// The menu bar app's numbers.
    pub async fn app_status(&self) -> Result<AppStatus> {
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

    /// The installed AI tools whose current version failed Verify safety's `app-channel` line (a run could mint the
    /// menu bar app's session). While any did, the app's session is refused and `hangar app connect` mints none.
    /// "Not run yet" and "could not run" do not count: the required `net-loopback` line already keeps a run off the
    /// API, so the line is a second proof, not the only one.
    pub async fn app_channel_failed(&self) -> Vec<String> {
        let mut out = Vec::new();
        for agent in Agent::ALL {
            // The records first: only a tool with a failed line is looked at (which may start it to read its version),
            // so the usual answer, none, starts nothing: the app asks on every connect and the guard on every request.
            let failed = self
                .agent_verification(*agent)
                .await
                .filter(|v| v.checks.iter().any(|c| c.id == APP_CHANNEL_CHECK && c.status == CheckStatus::Fail));
            let Some(v) = failed else { continue };
            let info = self.detect_agent(*agent, false).await;
            if info.path.is_some() && info.unrunnable.is_none() && Some(&v.version) == info.version.as_ref() {
                out.push(agent.name().to_string());
            }
        }
        out
    }
}

impl Engine {
    /// Change the menu bar app's capture shortcut: the `capture_hotkey` line of `hangar.yaml` (left out when it is the
    /// default). `off` turns it off. Checked first, so a bad one is told apart from a file that would not load.
    pub async fn set_capture_hotkey(&self, hotkey: &str) -> Result<()> {
        let hotkey = hotkey.trim();
        if let Some(why) = hotkey_problem(hotkey) {
            return Err(EngineError::Invalid(why));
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
