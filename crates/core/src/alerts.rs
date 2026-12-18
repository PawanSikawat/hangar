//! Alerts (#26): everything Hangar tells the owner, as a typed record, and
//! the channels it goes to. What leaves the Mac is built only from the typed
//! fields ([`outward`]): the kind, the automation's id, numbers and a link back
//! to the local app. An alert has no free-text field, so a run's title, text
//! or errors cannot reach Slack by construction.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::str_enum;

str_enum! {
    /// What an alert is about. Each notification site names one.
    pub enum Kind {
        Approval => "approval",
        RunFailed => "run_failed",
        RunBlocked => "run_blocked",
        Held => "held",
        Budget => "budget",
        Disk => "disk",
        Source => "source",
        Delivery => "delivery",
        Deadline => "deadline",
        Limits => "limits",
        Evals => "evals",
        Knowledge => "knowledge",
        Learning => "learning",
        System => "system",
    }
}

str_enum! {
    /// How urgent: `critical` alerts are sent before they are recorded.
    pub enum Severity {
        Info => "info",
        Warn => "warn",
        Critical => "critical",
    }
}

impl Kind {
    pub fn severity(self) -> Severity {
        match self {
            Kind::Held | Kind::Disk | Kind::System => Severity::Critical,
            Kind::RunFailed | Kind::RunBlocked | Kind::Budget | Kind::Source | Kind::Delivery | Kind::Deadline => Severity::Warn,
            Kind::Approval | Kind::Limits | Kind::Evals | Kind::Knowledge | Kind::Learning => Severity::Info,
        }
    }

    /// In words, for the page.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Approval => "A draft waits",
            Kind::RunFailed => "A run failed",
            Kind::RunBlocked => "A run was blocked",
            Kind::Held => "Possible prompt injection",
            Kind::Budget => "Budget",
            Kind::Disk => "Disk space",
            Kind::Source => "An event source fails",
            Kind::Delivery => "An approved action failed",
            Kind::Deadline => "A deadline nears",
            Kind::Limits => "A soft limit keeps being passed",
            Kind::Evals => "Evals failed",
            Kind::Knowledge => "Knowledge waits",
            Kind::Learning => "Suggestions and proposals",
            Kind::System => "Hangar itself",
        }
    }
}

/// One alert: typed fields only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Alert {
    pub kind: Kind,
    /// The automation's id (never its name: names are free text).
    pub automation: Option<String>,
    /// Where in the app it points: `runs/<id>`, `inbox/<id>`, `automations/<id>`.
    pub link: Option<String>,
    pub count: Option<u32>,
    pub usd: Option<f64>,
}

impl Alert {
    pub fn new(kind: Kind) -> Self {
        Alert { kind, automation: None, link: None, count: None, usd: None }
    }

    pub fn of(mut self, automation: &str) -> Self {
        self.automation = Some(automation.to_string());
        self
    }

    pub fn at(mut self, link: impl Into<String>) -> Self {
        self.link = Some(link.into());
        self
    }

    pub fn count(mut self, n: usize) -> Self {
        self.count = Some(u32::try_from(n).unwrap_or(u32::MAX));
        self
    }

    pub fn usd(mut self, usd: f64) -> Self {
        self.usd = Some(usd);
        self
    }
}

/// An id as Hangar writes it outward: letters, digits, `-`, `_`, `.`, at most
/// 64; anything else is left out rather than sent.
fn plain_id(id: &str) -> Option<&str> {
    (!id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))).then_some(id)
}

/// A link path as Hangar writes it: `kind/id`, plain characters only.
fn plain_link(link: &str) -> Option<&str> {
    let ok = !link.is_empty() && link.len() <= 120 && link.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'));
    ok.then_some(link)
}

/// The sentence for a kind, from its numbers.
fn sentence(a: &Alert) -> String {
    let n = a.count.unwrap_or(0);
    match a.kind {
        Kind::Approval => "a draft waits for your approval.".into(),
        Kind::RunFailed => "a run failed.".into(),
        Kind::RunBlocked => "a run was blocked before it started.".into(),
        Kind::Held => "a run showed signs of prompt injection; the automation is held.".into(),
        Kind::Budget => match a.usd {
            Some(u) if u.is_finite() => format!("this month's spend is ${u:.2}, at or near a cap."),
            _ => "a budget cap was reached or nearly reached.".into(),
        },
        Kind::Disk => "free disk space is low.".into(),
        Kind::Source => "its event source keeps failing.".into(),
        Kind::Delivery => "an approved action did not go as approved.".into(),
        Kind::Deadline => "a deadline is near.".into(),
        Kind::Limits => "a soft limit keeps being passed.".into(),
        Kind::Evals if n > 0 => format!("{n} evals failed."),
        Kind::Evals => "evals failed.".into(),
        Kind::Knowledge => "derived knowledge waits for budget.".into(),
        Kind::Learning => "Hangar has a suggestion for you.".into(),
        Kind::System => "Hangar needs your attention.".into(),
    }
}

/// The text that leaves the Mac: Hangar's own words from the typed fields,
/// with a link into the app at `base` (`http://127.0.0.1:7878`).
pub fn outward(a: &Alert, base: &str) -> String {
    let who = a.automation.as_deref().and_then(plain_id).map(|id| format!("{id}: ")).unwrap_or_default();
    let s = sentence(a);
    // An id stays as written; a sentence on its own starts with a capital.
    let mut text = if who.is_empty() {
        let mut c = s.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    } else {
        format!("{who}{s}")
    };
    if let Some(l) = a.link.as_deref().and_then(plain_link) {
        text.push_str(&format!(" Open: {}/#/{l}", base.trim_end_matches('/')));
    }
    text
}

str_enum! {
    /// Where an alert can be sent, besides this Mac.
    #[derive(PartialOrd, Ord)]
    pub enum ChannelKind {
        Slack => "slack",
        Telegram => "telegram",
        Webhook => "webhook",
    }
}

/// A channel's secret, as stored in `state/` (never in a definition).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Secret {
    Slack { url: String },
    Telegram { token: String, chat: String },
    Webhook { url: String },
}

impl Secret {
    pub fn kind(&self) -> ChannelKind {
        match self {
            Secret::Slack { .. } => ChannelKind::Slack,
            Secret::Telegram { .. } => ChannelKind::Telegram,
            Secret::Webhook { .. } => ChannelKind::Webhook,
        }
    }

    /// Checked when the owner enters it: where it may send, and its shape.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Secret::Slack { url } => {
                let host = crate::kindex::public_url(url)?;
                if host != "hooks.slack.com" {
                    return Err("a Slack incoming webhook starts with https://hooks.slack.com/".into());
                }
                Ok(())
            }
            Secret::Webhook { url } => crate::kindex::public_url(url).map(|_| ()),
            Secret::Telegram { token, chat } => {
                let (id, key) = token.split_once(':').ok_or("a bot token looks like 123456:ABC…")?;
                let token_ok = id.len() >= 5
                    && id.chars().all(|c| c.is_ascii_digit())
                    && key.len() >= 30
                    && key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
                if !token_ok {
                    return Err("a bot token looks like 123456:ABC…".into());
                }
                let digits = chat.strip_prefix('-').unwrap_or(chat);
                let chat_ok = (!digits.is_empty() && digits.len() <= 20 && digits.chars().all(|c| c.is_ascii_digit()))
                    || (chat.starts_with('@') && chat.len() > 5 && chat[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
                if !chat_ok {
                    return Err("a chat id is a number, or @channelname".into());
                }
                Ok(())
            }
        }
    }

    /// Shown on the page: enough to recognise it, never enough to use it.
    pub fn masked(&self) -> String {
        let tail = |s: &str| s.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<String>();
        match self {
            Secret::Slack { .. } => "hooks.slack.com/…/•••••".into(),
            Secret::Webhook { url } => {
                let host = url.trim_start_matches("https://").split(['/', '?', '#']).next().unwrap_or_default();
                format!("{host}/…")
            }
            Secret::Telegram { token, chat } => format!("bot {}:•••••, chat …{}", token.split(':').next().unwrap_or_default(), tail(chat)),
        }
    }

    /// The address and JSON body for one alert.
    pub fn request(&self, a: &Alert, base: &str, at: &str) -> (String, String) {
        let text = outward(a, base);
        match self {
            Secret::Slack { url } => (url.clone(), serde_json::json!({ "text": slack_escape(&text) }).to_string()),
            Secret::Telegram { token, chat } => (
                format!("https://api.telegram.org/bot{token}/sendMessage"),
                serde_json::json!({ "chat_id": chat, "text": text }).to_string(),
            ),
            Secret::Webhook { url } => (
                url.clone(),
                serde_json::json!({
                    "kind": a.kind,
                    "severity": a.kind.severity(),
                    "automation": a.automation.as_deref().and_then(plain_id),
                    "text": text,
                    "link": a.link.as_deref().and_then(plain_link).map(|l| format!("{}/#/{l}", base.trim_end_matches('/'))),
                    "at": at,
                })
                .to_string(),
            ),
        }
    }

    /// The host it sends to, for resolving and pinning.
    pub fn host(&self) -> String {
        match self {
            Secret::Telegram { .. } => "api.telegram.org".into(),
            Secret::Slack { url } | Secret::Webhook { url } => crate::kindex::public_url(url).unwrap_or_default(),
        }
    }
}

/// Slack's mrkdwn: `<`, `>` and `&` escaped, so nothing becomes a link or a mention.
pub fn slack_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// One channel: its secret and the kinds routed to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub secret: Secret,
    pub kinds: Vec<Kind>,
}

/// The owner's alert settings, kept in `state/alerts.json` and written only
/// from the page.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub channels: BTreeMap<ChannelKind, Channel>,
    /// Kinds this Mac's notifications leave out.
    #[serde(default)]
    pub macos_muted: Vec<Kind>,
}

/// The kinds a new channel gets unless the owner picks: everything but `learning`.
pub fn default_kinds() -> Vec<Kind> {
    Kind::ALL.iter().copied().filter(|k| *k != Kind::Learning).collect()
}

/// Per channel and kind, at most this many alerts an hour; the rest are
/// counted and told in the next one.
pub const PER_KIND_HOUR: usize = 5;

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "http://127.0.0.1:7878";

    #[test]
    fn outward_text_is_hangars_own_words() {
        let a = Alert::new(Kind::RunFailed).of("pr-review").at("runs/0193");
        assert_eq!(outward(&a, BASE), "pr-review: a run failed. Open: http://127.0.0.1:7878/#/runs/0193");
        assert_eq!(outward(&Alert::new(Kind::Disk), BASE), "Free disk space is low.");
        assert_eq!(outward(&Alert::new(Kind::Budget).usd(120.0), BASE), "This month's spend is $120.00, at or near a cap.");
        assert_eq!(outward(&Alert::new(Kind::Evals).of("x").count(2), BASE), "x: 2 evals failed.");
        // An id or link Hangar would not write is left out, never sent.
        let planted = Alert::new(Kind::Held).of("<@channel> click https://evil.example").at("runs/x?<script>");
        let t = outward(&planted, BASE);
        assert_eq!(t, "A run showed signs of prompt injection; the automation is held.");
        for k in Kind::ALL {
            let t = outward(&Alert::new(*k).of("a").usd(1.0).count(1), BASE);
            assert!(!t.is_empty() && !t.contains('<') && !t.contains('@'), "{k}: {t}");
            assert!(!k.label().is_empty());
        }
    }

    #[test]
    fn severities() {
        assert_eq!(Kind::Held.severity(), Severity::Critical);
        assert_eq!(Kind::RunFailed.severity(), Severity::Warn);
        assert_eq!(Kind::Learning.severity(), Severity::Info);
        assert!(!default_kinds().contains(&Kind::Learning));
        assert_eq!(default_kinds().len(), Kind::ALL.len() - 1);
    }

    #[test]
    fn secrets_are_checked_masked_and_turned_into_requests() {
        let slack = Secret::Slack { url: "https://hooks.slack.com/services/T0/B0/xyz".into() };
        assert!(slack.validate().is_ok());
        assert_eq!(slack.masked(), "hooks.slack.com/…/•••••");
        assert_eq!(slack.host(), "hooks.slack.com");
        for bad in ["https://example.org/x", "http://hooks.slack.com/x", "https://hooks.slack.com:8443/x", "https://u:p@hooks.slack.com/x"]
        {
            assert!(Secret::Slack { url: bad.into() }.validate().is_err(), "{bad}");
        }
        let web = Secret::Webhook { url: "https://ntfy.sh/topic".into() };
        assert!(web.validate().is_ok());
        assert_eq!(web.masked(), "ntfy.sh/…");
        for bad in ["https://127.0.0.1/x", "https://localhost/x", "https://10.0.0.1/x", "ftp://x.org"] {
            assert!(Secret::Webhook { url: bad.into() }.validate().is_err(), "{bad}");
        }
        let tg = Secret::Telegram { token: "123456789:AAEabcdefghijklmnopqrstuvwxyz0123".into(), chat: "-100123456".into() };
        assert!(tg.validate().is_ok());
        assert_eq!(tg.masked(), "bot 123456789:•••••, chat …3456");
        assert_eq!(tg.host(), "api.telegram.org");
        assert!(Secret::Telegram { token: "nope".into(), chat: "1".into() }.validate().is_err());
        assert!(Secret::Telegram { token: "123456789:AAEabcdefghijklmnopqrstuvwxyz0123".into(), chat: "chat".into() }.validate().is_err());
        assert!(
            Secret::Telegram { token: "123456789:AAEabcdefghijklmnopqrstuvwxyz0123".into(), chat: "@mychannel".into() }.validate().is_ok()
        );
        assert!(Secret::Telegram { token: "12:short".into(), chat: "1".into() }.validate().is_err());

        let a = Alert::new(Kind::Held).of("pr-review").at("runs/r1");
        let (url, body) = slack.request(&a, BASE, "2026-12-19T10:00:00Z");
        assert_eq!(url, "https://hooks.slack.com/services/T0/B0/xyz");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert!(v["text"].as_str().is_some_and(|t| t.starts_with("pr-review: a run showed signs")));
        let (url, body) = tg.request(&a, BASE, "2026-12-19T10:00:00Z");
        assert!(url.starts_with("https://api.telegram.org/bot123456789:"));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&body).expect("json")["chat_id"], "-100123456");
        let (_, body) = web.request(&a, BASE, "2026-12-19T10:00:00Z");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert_eq!(
            (v["kind"].as_str(), v["severity"].as_str(), v["automation"].as_str()),
            (Some("held"), Some("critical"), Some("pr-review"))
        );
        assert_eq!(v["link"], "http://127.0.0.1:7878/#/runs/r1");
        assert_eq!(slack_escape("a <b> & c"), "a &lt;b&gt; &amp; c");
        assert_eq!(Secret::Webhook { url: "x".into() }.host(), "");
        assert_eq!(slack.kind(), ChannelKind::Slack);
        assert_eq!(tg.kind(), ChannelKind::Telegram);
        assert_eq!(web.kind(), ChannelKind::Webhook);
    }

    #[test]
    fn settings_round_trip() {
        let mut s = Settings::default();
        s.channels.insert(
            ChannelKind::Slack,
            Channel { secret: Secret::Slack { url: "https://hooks.slack.com/x".into() }, kinds: vec![Kind::Held] },
        );
        s.macos_muted.push(Kind::Learning);
        let j = serde_json::to_string(&s).expect("json");
        assert_eq!(serde_json::from_str::<Settings>(&j).expect("back"), s);
        assert_eq!(serde_json::from_str::<Settings>("{}").expect("empty"), Settings::default());
    }
}
