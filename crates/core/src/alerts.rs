//! Alerts (#26): everything Hangar tells the owner, as a typed record, and
//! the channels it goes to. What leaves the Mac is built only from the typed
//! fields ([`outward`]): the kind, the automation's id, numbers and a link back
//! to the local app. An alert has no free-text field, so a run's title, text
//! or errors cannot reach Slack by construction.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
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
        /// The weekly recap (#79): sent where the owner picks it, never routed by a channel's kinds.
        Recap => "recap",
    }
}

str_enum! {
    /// How an alert is shown and coloured: `critical` alerts are sent before they are recorded.
    /// Derived from [`Urgency`], never chosen on its own.
    pub enum Severity {
        Info => "info",
        Warn => "warn",
        Critical => "critical",
    }
}

str_enum! {
    /// How much an alert is worth interrupting for (#50). The one answer to "is this worth it":
    /// every way of telling the owner (this Mac, each channel, the digest) asks [`urgency`].
    pub enum Urgency {
        /// A held automation, low disk, a draft whose deadline passes within the hour: sent at once,
        /// through quiet hours unless the owner says otherwise.
        Critical => "critical",
        /// New drafts, failed runs: sent at once outside quiet hours, held for them.
        Normal => "normal",
        /// Suggestions and the like: only in the digest.
        Low => "low",
    }
}

impl Urgency {
    /// The colour and webhook severity that go with it.
    pub fn severity(self) -> Severity {
        match self {
            Urgency::Critical => Severity::Critical,
            Urgency::Normal => Severity::Warn,
            Urgency::Low => Severity::Info,
        }
    }
}

/// A deadline this close (minutes) makes its alert critical.
pub const CRITICAL_MINUTES: u32 = 60;

impl Kind {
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
            Kind::Recap => "Weekly recap",
        }
    }
}

/// When a held alert stops mattering (#50). Declared by the code that raises the alert, because only it knows
/// what the alert is about; release only reads it. A read that fails means "still matters".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "when", content = "id", rename_all = "snake_case")]
pub enum Lapse {
    /// Always delivered: something happened, and it stays true (a failed delivery, a hold, a disk).
    Never,
    /// A draft waits: it stops mattering once the draft is no longer pending.
    DraftLeavesPending(String),
    /// A suggestion waits: it stops mattering once it is decided.
    SuggestionDecided(String),
    /// A proposed change waits: it stops mattering once it is decided.
    ProposalDecided(String),
}

/// How urgent an alert is, as a rule, not a frozen answer: a held alert can become critical while it waits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "rule", rename_all = "snake_case")]
pub enum UrgencyRule {
    /// The same whenever it is asked.
    Fixed { level: Urgency },
    /// Normal until `at` is within `minutes`, critical from then on (a draft's deadline).
    CriticalWithin { at: DateTime<Utc>, minutes: u32 },
}

impl UrgencyRule {
    /// The urgency at `now`.
    pub fn at(&self, now: DateTime<Utc>) -> Urgency {
        match self {
            UrgencyRule::Fixed { level } => *level,
            UrgencyRule::CriticalWithin { at, minutes } if *at - now <= chrono::Duration::minutes(i64::from(*minutes)) => Urgency::Critical,
            UrgencyRule::CriticalWithin { .. } => Urgency::Normal,
        }
    }
}

/// The item an alert is about, as a snooze names it (`draft:<id>`, `suggestion:<id>`, `need:<key>`), and for a need
/// the cause (a hold's run) a snooze must have been set on to cover it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    pub key: String,
    pub cause: Option<String>,
}

/// What an alert declares about itself when it is raised (#50), kept with it. Hangar's cleanup, the digest and
/// the release of what quiet hours held only read these: nothing decides them centrally afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    pub urgency: UrgencyRule,
    pub lapses: Lapse,
    /// The item it is about, when it is about one (a draft, a suggestion, a need): what a snooze is looked up by.
    #[serde(default)]
    pub about: Option<About>,
    /// Whether a snooze of the item it is about may hold it back. A critical alert is held back only when the
    /// owner's snooze said so (`silence_critical`), whatever this says.
    pub snooze_may_silence: bool,
}

impl Rules {
    /// What an alert stored before these rules existed (or without them) is: normal, never lapses, never held
    /// back by a snooze. It is always delivered.
    pub fn legacy() -> Rules {
        Rules { urgency: UrgencyRule::Fixed { level: Urgency::Normal }, lapses: Lapse::Never, snooze_may_silence: false, about: None }
    }

    /// Critical, always delivered, never held back by a snooze (a hold, low disk, Hangar itself).
    pub fn critical() -> Rules {
        Rules { urgency: UrgencyRule::Fixed { level: Urgency::Critical }, lapses: Lapse::Never, snooze_may_silence: false, about: None }
    }

    /// Normal, always delivered; a snooze of its item may hold it back.
    pub fn normal() -> Rules {
        Rules { urgency: UrgencyRule::Fixed { level: Urgency::Normal }, lapses: Lapse::Never, snooze_may_silence: true, about: None }
    }

    /// Low (digest only), always delivered when it comes to it.
    pub fn low() -> Rules {
        Rules { urgency: UrgencyRule::Fixed { level: Urgency::Low }, lapses: Lapse::Never, snooze_may_silence: true, about: None }
    }

    /// A draft waits: normal, and it lapses once the draft is no longer pending.
    pub fn approval(draft_id: &str) -> Rules {
        Rules {
            lapses: Lapse::DraftLeavesPending(draft_id.to_string()),
            about: Some(About { key: format!("draft:{draft_id}"), cause: None }),
            ..Rules::normal()
        }
    }

    /// A suggestion waits: low, and it lapses once it is decided.
    pub fn learning_suggestion(id: &str) -> Rules {
        Rules {
            lapses: Lapse::SuggestionDecided(id.to_string()),
            about: Some(About { key: format!("suggestion:{id}"), cause: None }),
            ..Rules::low()
        }
    }

    /// A proposed change waits: low, and it lapses once it is decided.
    pub fn learning_proposal(id: &str) -> Rules {
        Rules { lapses: Lapse::ProposalDecided(id.to_string()), ..Rules::low() }
    }

    /// A deadline at `at`: normal, critical once it is within [`CRITICAL_MINUTES`].
    pub fn deadline(at: DateTime<Utc>) -> Rules {
        Rules { urgency: UrgencyRule::CriticalWithin { at, minutes: CRITICAL_MINUTES }, ..Rules::normal() }
    }

    /// It is about the need `key` (`held:<automation>`, `disk`), set on `cause` (a hold's run) when it has one.
    pub fn about_need(mut self, key: &str, cause: Option<&str>) -> Rules {
        self.about = Some(About { key: format!("need:{key}"), cause: cause.map(str::to_string) });
        self
    }

    /// As kept in the database.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// As read from the database; text that is missing or not rules is [`Rules::legacy`].
    pub fn from_json(text: Option<&str>) -> Rules {
        text.and_then(|t| serde_json::from_str(t).ok()).unwrap_or_else(Rules::legacy)
    }
}

/// One alert: typed fields only, and the rules it declares.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Alert {
    pub kind: Kind,
    /// The automation's id (never its name: names are free text).
    pub automation: Option<String>,
    /// Where in the app it points: `runs/<id>`, `inbox/<id>`, `automations/<id>`.
    pub link: Option<String>,
    pub count: Option<u32>,
    pub usd: Option<f64>,
    #[serde(default = "Rules::legacy")]
    pub rules: Rules,
}

/// The one urgency function (#50): what this alert is worth interrupting for at `now`, by the rule it declared.
pub fn urgency(a: &Alert, now: DateTime<Utc>) -> Urgency {
    a.rules.urgency.at(now)
}

/// Where one alert goes for one target (this Mac or a channel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Sent now.
    Now,
    /// Waits for the channel's own daily summary (#31).
    Summary,
    /// Waits for the one digest (low urgency).
    Digest,
    /// Held by quiet hours, delivered folded when they end.
    Quiet,
}

/// Where an alert of `urgency` goes for a target that gets alerts `when`, whose quiet hours are
/// `quiet` now and let critical alerts `through` or not. `digest`: the owner has set the one digest
/// (`Settings::digest_at`); until they do there is nothing for a low alert to wait for, so it is
/// routed like a normal one rather than held back unannounced.
pub fn route(urgency: Urgency, when: &When, quiet: bool, through: bool, digest: bool) -> Route {
    match urgency {
        Urgency::Critical if quiet && !through => Route::Quiet,
        Urgency::Critical => Route::Now,
        Urgency::Low if digest && matches!(when, When::Daily(_)) => Route::Summary,
        Urgency::Low if digest => Route::Digest,
        Urgency::Low => route(Urgency::Normal, when, quiet, through, digest),
        Urgency::Normal if quiet => Route::Quiet,
        Urgency::Normal if matches!(when, When::Daily(_)) => Route::Summary,
        Urgency::Normal => Route::Now,
    }
}

impl Alert {
    /// The one way to make an alert: its kind and the rules it declares, chosen by the code that knows what it is
    /// about. There is no default, so a new alert cannot be raised without choosing.
    pub fn new(kind: Kind, rules: Rules) -> Self {
        Alert { kind, automation: None, link: None, count: None, usd: None, rules }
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
        Kind::RunFailed if n > 0 => format!("a run failed after {n} automatic {}.", if n == 1 { "retry" } else { "retries" }),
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
        Kind::Recap => "your weekly recap is ready.".into(),
    }
}

/// The text that leaves the Mac: Hangar's own words from the typed fields,
/// with a link into the app at `base` (`http://127.0.0.1:7878`).
pub fn outward(a: &Alert, base: &str) -> String {
    outward_with(a, base, 0)
}

/// [`outward`], telling how many alerts of this kind the hourly cap held
/// back before this one (`held`), so every channel says it the same way.
pub fn outward_with(a: &Alert, base: &str, held: usize) -> String {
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
    if held > 0 {
        text.push_str(&format!(" ({held} more of this kind were not sent this hour; see Hangar.)"));
    }
    text
}

str_enum! {
    /// Where an alert can be sent, besides this Mac, and (as `Desktop`, never a target of alerts)
    /// where an offer of a draft was made: on the desktop notification itself (#72).
    #[derive(PartialOrd, Ord)]
    pub enum ChannelKind {
        Slack => "slack",
        Teams => "teams",
        Telegram => "telegram",
        Webhook => "webhook",
        Desktop => "desktop",
    }
}

impl ChannelKind {
    /// The channels an owner sets up and alerts are sent to: every kind but [`ChannelKind::Desktop`].
    pub fn targets() -> impl Iterator<Item = ChannelKind> {
        Self::ALL.iter().copied().filter(|k| *k != ChannelKind::Desktop)
    }

    /// Whether an offer made here carries a Stop that keeps a countdown (#75) alive: a chat that can answer a button
    /// does (Telegram, Slack). The desktop notification (#72) carries Approve and Reject only, and Teams and webhooks
    /// are plain alerts. Written without a wildcard on purpose: a channel added later does not compile until someone
    /// decides whether it can carry a Stop.
    pub fn carries_stop(self) -> bool {
        match self {
            ChannelKind::Telegram | ChannelKind::Slack => true,
            ChannelKind::Teams | ChannelKind::Webhook | ChannelKind::Desktop => false,
        }
    }
}

/// A channel's secret, as stored in `state/` (never in a definition).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Secret {
    Slack { url: String },
    Teams { url: String },
    Telegram { token: String, chat: String },
    Webhook { url: String },
}

impl Secret {
    pub fn kind(&self) -> ChannelKind {
        match self {
            Secret::Slack { .. } => ChannelKind::Slack,
            Secret::Teams { .. } => ChannelKind::Teams,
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
            Secret::Teams { url } => {
                let host = crate::kindex::public_url(url)?;
                if host.ends_with(".webhook.office.com") || host == "outlook.office.com" || host == "outlook.office365.com" {
                    return Err("Office 365 connector webhooks are being retired by Microsoft; make a workflow instead (in the channel: Workflows → \"Post to a channel when a webhook request is received\")".into());
                }
                if teams_suffix(&host).is_none() {
                    return Err("a Teams workflow URL is on logic.azure.com or api.powerplatform.com (government and other national clouds are not supported)".into());
                }
                // The path is what follows the authority, up to a query or fragment;
                // a `/workflows/` in either of those does not count.
                let rest = url.split_once("://").map(|(_, r)| r).unwrap_or_default();
                let after = &rest[rest.find(['/', '?', '#']).unwrap_or(rest.len())..];
                let path = if after.starts_with('/') { after.split(['?', '#']).next().unwrap_or_default() } else { "" };
                if !path.contains("/workflows/") {
                    return Err("a Teams workflow URL has /workflows/ in its path".into());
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
            Secret::Teams { url } => {
                let host = crate::kindex::public_url(url).unwrap_or_default();
                format!("{}/…/•••••", teams_suffix(&host).unwrap_or("teams"))
            }
            Secret::Webhook { url } => {
                let host = url.trim_start_matches("https://").split(['/', '?', '#']).next().unwrap_or_default();
                format!("{host}/…")
            }
            Secret::Telegram { token, chat } => format!("bot {}:•••••, chat …{}", token.split(':').next().unwrap_or_default(), tail(chat)),
        }
    }

    /// The address and JSON body for one alert.
    pub fn request(&self, a: &Alert, base: &str, at: &str, held: usize) -> (String, String) {
        self.build(a, outward_with(a, base, held), Heading::Kind, None, base, at)
    }

    /// The message Test sends: fixed words, and a link to the Alerts page.
    pub fn test_request(&self, base: &str, at: &str) -> (String, String) {
        let a = Alert::new(Kind::System, Rules::normal()).at("alerts");
        let text = format!("A test from Hangar: alerts reach this channel. Open: {}/#/alerts", base.trim_end_matches('/'));
        self.build(&a, text, Heading::Test, None, base, at)
    }

    /// A daily summary (#31): its text (`digest_text`) and, for a webhook, the counts.
    pub fn digest_request(&self, counts: &[DigestCount], since: Option<&str>, base: &str, at: &str) -> (String, String) {
        let a = Alert::new(Kind::System, Rules::normal()).at("alerts");
        self.build(&a, digest_text(counts, since, base), Heading::Summary, Some(counts), base, at)
    }

    /// What quiet hours held, folded into one message (#50): its text (`quiet_text`) and counts.
    pub fn quiet_request(&self, counts: &[DigestCount], base: &str, at: &str) -> (String, String) {
        let a = Alert::new(Kind::System, Rules::normal()).at("alerts");
        self.build(&a, quiet_text(counts, base), Heading::Quiet, Some(counts), base, at)
    }

    /// The one folded message that says the owner is back (#71): what was held, how much waits, a link to Today.
    pub fn back_request(&self, counts: &[DigestCount], waiting: usize, base: &str, at: &str) -> (String, String) {
        let a = Alert::new(Kind::System, Rules::normal()).at("today");
        self.build(&a, back_text(counts, waiting, base), Heading::Back, Some(counts), base, at)
    }

    /// The weekly recap (#79): four counts, one fixed sentence and a link (`recap::text`), and for a webhook the counts.
    pub fn recap_request(&self, c: &crate::recap::Counts, change_waits: bool, base: &str, at: &str) -> (String, String) {
        let text = crate::recap::text(c, change_waits, base);
        if let Secret::Webhook { url } = self {
            let link = format!("{}/#/{}", base.trim_end_matches('/'), crate::recap::LINK);
            let body = serde_json::json!({ "kind": "recap", "severity": "info", "text": text, "counts": c, "link": link, "at": at });
            return (url.clone(), body.to_string());
        }
        let a = Alert::new(Kind::System, Rules::low()).at(crate::recap::LINK);
        self.build(&a, text, Heading::Recap, None, base, at)
    }

    fn build(&self, a: &Alert, text: String, heading: Heading, counts: Option<&[DigestCount]>, base: &str, at: &str) -> (String, String) {
        match self {
            Secret::Slack { url } => (url.clone(), serde_json::json!({ "text": slack_escape(&text) }).to_string()),
            Secret::Teams { url } => (url.clone(), teams_card(a, heading, &text).to_string()),
            Secret::Telegram { token, chat } => (
                format!("https://api.telegram.org/bot{token}/sendMessage"),
                serde_json::json!({ "chat_id": chat, "text": text }).to_string(),
            ),
            Secret::Webhook { url } if matches!(heading, Heading::Summary | Heading::Quiet | Heading::Back) => (
                url.clone(),
                serde_json::json!({
                    "kind": match heading { Heading::Quiet => "quiet", Heading::Back => "back", _ => "digest" },
                    "severity": "info",
                    "text": text,
                    "counts": counts.unwrap_or_default(),
                    "link": format!("{}/#/{}", base.trim_end_matches('/'), if heading == Heading::Back { "today" } else { "alerts" }),
                    "at": at,
                })
                .to_string(),
            ),
            Secret::Webhook { url } => (
                url.clone(),
                serde_json::json!({
                    "kind": a.kind,
                    "severity": urgency(a, Utc::now()).severity(),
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
            Secret::Slack { url } | Secret::Teams { url } | Secret::Webhook { url } => crate::kindex::public_url(url).unwrap_or_default(),
        }
    }
}

/// The hosts Teams workflows answer on, as the page shows them; `None` for
/// any other host. A suffix matches only at a label boundary.
fn teams_suffix(host: &str) -> Option<&'static str> {
    ["logic.azure.com", "api.powerplatform.com"]
        .into_iter()
        .find(|s| host.strip_suffix(s).is_some_and(|rest| rest.ends_with('.') && rest.len() > 1))
}

/// A Teams workflow's message: an Adaptive Card with the kind's label as
/// its heading (coloured by severity; plain for Test) and the outward text,
/// nothing else. TextBlocks render a Markdown subset: the text holds no `[`,
/// `(`, `<`, `*` or `@`, so no link, mention or bold can form, and ids
/// (definition ids start with a letter or digit) put `_` only inside a word,
/// where Markdown does not italicise.
fn teams_card(a: &Alert, heading: Heading, text: &str) -> serde_json::Value {
    let (title, plain) = match heading {
        Heading::Kind => (a.kind.label(), false),
        Heading::Test => ("Test", true),
        Heading::Summary => ("Daily summary", true),
        Heading::Quiet => ("Held during quiet hours", true),
        Heading::Back => ("Welcome back", true),
        Heading::Recap => ("Weekly recap", true),
    };
    let heading = title;
    let color = match urgency(a, Utc::now()).severity() {
        _ if plain => "Default",
        Severity::Critical => "Attention",
        Severity::Warn => "Warning",
        Severity::Info => "Default",
    };
    serde_json::json!({
        "type": "message",
        "attachments": [{
            "contentType": "application/vnd.microsoft.card.adaptive",
            "contentUrl": null,
            "content": {
                "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                "type": "AdaptiveCard",
                "version": "1.4",
                "body": [
                    { "type": "TextBlock", "text": format!("Hangar · {heading}"), "weight": "Bolder", "color": color, "wrap": true },
                    { "type": "TextBlock", "text": text, "wrap": true },
                ],
            },
        }],
    })
}

/// What a message is headed with: the alert's kind, a test, or a summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heading {
    Kind,
    Test,
    Summary,
    /// What quiet hours held (#50).
    Quiet,
    /// The owner is back from being away (#71).
    Back,
    /// The weekly recap (#79).
    Recap,
}

/// When a channel (or this Mac) gets alerts (#31): each at once, or the
/// non-critical ones in one summary a day at a local time (`HH:MM`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    #[default]
    Now,
    Daily(String),
}

impl When {
    /// Checked when the owner sets it.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            When::Now => Ok(()),
            When::Daily(_) => self.at().map(|_| ()).ok_or_else(|| "a daily time looks like 09:00 (24-hour, local)".into()),
        }
    }

    /// The daily time, if it is one.
    pub fn at(&self) -> Option<chrono::NaiveTime> {
        match self {
            When::Now => None,
            When::Daily(t) => (t.len() == 5).then(|| chrono::NaiveTime::parse_from_str(t, "%H:%M").ok()).flatten(),
        }
    }
}

/// Whether a daily summary is due: at or after its time of day, and none
/// sent yet today (by local date; `<`, so a clock moved back never resends).
pub fn digest_due(at: chrono::NaiveTime, now: chrono::NaiveDateTime, last_on: Option<chrono::NaiveDate>) -> bool {
    now.time() >= at && last_on.is_none_or(|d| d < now.date())
}

/// One line of a summary: how many alerts of a kind, for an automation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestCount {
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation: Option<String>,
    pub n: usize,
}

/// The counts of waiting alerts, by kind (in `Kind`'s order) then
/// automation; an id that is not plain characters is counted without it.
pub fn digest_counts(rows: &[(Kind, Option<String>)]) -> Vec<DigestCount> {
    // Keyed by the kind's place (then its name, for a kind not listed), and
    // the kind itself kept: a count is never filed under another kind.
    let mut by: BTreeMap<(usize, &'static str, Option<String>), (Kind, usize)> = BTreeMap::new();
    for (kind, automation) in rows {
        let at = Kind::ALL.iter().position(|k| k == kind).unwrap_or(usize::MAX);
        by.entry((at, kind.as_str(), automation.as_deref().and_then(plain_id).map(str::to_string))).or_insert((*kind, 0)).1 += 1;
    }
    by.into_iter().map(|((_, _, automation), (kind, n))| DigestCount { kind, automation, n }).collect()
}

/// At most this many automations named per kind in a summary.
const DIGEST_NAMES: usize = 5;

/// A summary in Hangar's own words: per kind, its label, the count, and the
/// automations (at most five, then "M more"); a link to the Alerts page.
pub fn digest_text(counts: &[DigestCount], since: Option<&str>, base: &str) -> String {
    let head = since.map_or_else(|| "Hangar's daily summary".to_string(), |s| format!("Hangar, since {s}"));
    folded_text(&head, counts, base)
}

/// What a message that folds several alerts into one says when quiet hours end (#50): counts and a
/// link, never the text of a draft or a run.
pub fn quiet_text(counts: &[DigestCount], base: &str) -> String {
    folded_text("Hangar, held during quiet hours", counts, base)
}

/// `head`, then each kind's count, then the link: the shape of every folded message.
fn folded_text(head: &str, counts: &[DigestCount], base: &str) -> String {
    format!("{head}: {}. Open: {}/#/alerts", kind_parts(counts).join("; "), base.trim_end_matches('/'))
}

/// What a message that says the owner is back says (#71): the counts of what was held while they were away, then how
/// many things wait for them in the Inbox, and a link to Today, where the one list is. Counts and a link only.
pub fn back_text(counts: &[DigestCount], waiting: usize, base: &str) -> String {
    let held = if counts.is_empty() {
        "nothing was held".to_string()
    } else {
        format!("held while you were away, {}", kind_parts(counts).join("; "))
    };
    let waits = match waiting {
        0 => "Nothing waits for you.".to_string(),
        1 => "1 thing waits for you.".to_string(),
        n => format!("{n} things wait for you."),
    };
    format!("Hangar, welcome back: {held}. {waits} Open: {}/#/today", base.trim_end_matches('/'))
}

/// Each kind's "label: count (automations)", in `Kind`'s order.
fn kind_parts(counts: &[DigestCount]) -> Vec<String> {
    let mut parts = Vec::new();
    for kind in Kind::ALL {
        let of: Vec<&DigestCount> = counts.iter().filter(|c| c.kind == *kind).collect();
        if of.is_empty() {
            continue;
        }
        let total: usize = of.iter().map(|c| c.n).sum();
        let mut named: Vec<&&DigestCount> = of.iter().filter(|c| c.automation.is_some()).collect();
        named.sort_by(|a, b| b.n.cmp(&a.n).then(a.automation.cmp(&b.automation)));
        let mut who: Vec<String> =
            named.iter().take(DIGEST_NAMES).map(|c| format!("{} {}", c.automation.as_deref().unwrap_or_default(), c.n)).collect();
        if named.len() > DIGEST_NAMES {
            who.push(format!("{} more", named.len() - DIGEST_NAMES));
        }
        let who = if who.is_empty() { String::new() } else { format!(" ({})", who.join(", ")) };
        parts.push(format!("{}: {total}{who}", kind.label()));
    }
    parts
}

/// Slack's mrkdwn: `<`, `>` and `&` escaped, so nothing becomes a link or a mention.
pub fn slack_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Deciding a draft from the chat itself (#43), opt in per channel. It holds
/// the owner's own account id, checked on every press, and for Slack the two
/// tokens Socket Mode needs (Telegram reuses the bot token and chat of its
/// secret). Stored in `state/alerts.json` beside the channel's secret and
/// never shown: [`Interactive::masked`] is what the page sees.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Interactive {
    /// The owner's Telegram user id (a number).
    Telegram { owner: String },
    /// The owner's member id, the bot token that posts, the app-level token
    /// that opens Socket Mode, and the channel (or direct message) offers go to.
    Slack { owner: String, bot_token: String, app_token: String, channel: String },
}

// Tokens never reach a log through `{:?}`.
impl std::fmt::Debug for Interactive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Interactive::Telegram { owner } => f.debug_struct("Telegram").field("owner", owner).finish(),
            Interactive::Slack { owner, channel, .. } => {
                f.debug_struct("Slack").field("owner", owner).field("channel", channel).finish_non_exhaustive()
            }
        }
    }
}

impl Interactive {
    pub fn kind(&self) -> ChannelKind {
        match self {
            Interactive::Telegram { .. } => ChannelKind::Telegram,
            Interactive::Slack { .. } => ChannelKind::Slack,
        }
    }

    /// The owner's account id: the only presser Hangar accepts.
    pub fn owner(&self) -> &str {
        match self {
            Interactive::Telegram { owner } | Interactive::Slack { owner, .. } => owner,
        }
    }

    /// Whether the offers would go to a conversation other people can read: a Slack channel that is not a direct message
    /// with the app. An offer carries the draft's full text, so such a setting carries no decisions.
    pub fn in_shared_channel(&self) -> bool {
        matches!(self, Interactive::Slack { channel, .. } if !channel.starts_with('D'))
    }

    /// Checked when the owner enters it. An id, never a name: a `@name` can be
    /// taken over by someone else.
    pub fn validate(&self) -> Result<(), String> {
        let upper = |s: &str, first: &[char], min: usize| {
            s.len() >= min && s.len() <= 20 && s.starts_with(first) && s.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        };
        match self {
            Interactive::Telegram { owner } => {
                if owner.is_empty() || owner.len() > 15 || owner.starts_with('0') || !owner.chars().all(|c| c.is_ascii_digit()) {
                    return Err("a Telegram user id is a number, like 5123456789 (from @userinfobot), not a @name".into());
                }
                Ok(())
            }
            Interactive::Slack { owner, bot_token, app_token, channel } => {
                if !upper(owner, &['U', 'W'], 3) {
                    return Err("a Slack member id looks like U02ABCD8Q (profile, then Copy member ID), not a name".into());
                }
                let tok = |t: &str, prefix: &str| {
                    t.starts_with(prefix) && t.len() >= 20 && t.len() <= 300 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                };
                if !tok(bot_token, "xoxb-") {
                    return Err("a Slack bot token starts with xoxb-".into());
                }
                if !tok(app_token, "xapp-") {
                    return Err("a Slack app-level token starts with xapp-".into());
                }
                if !upper(channel, &['D'], 3) {
                    return Err("an offer carries the draft's text, so it goes to a direct message with the app: its id looks like D02ABCD8Q (a channel id, C or G, is not accepted)".into());
                }
                Ok(())
            }
        }
    }

    /// Shown on the page: enough to recognise it, never enough to use it.
    pub fn masked(&self) -> String {
        let tail = |s: &str| s.chars().rev().take(2).collect::<Vec<_>>().into_iter().rev().collect::<String>();
        match self {
            Interactive::Telegram { owner } => format!("user …{}", tail(owner)),
            Interactive::Slack { owner, channel, .. } => format!("member …{}, channel …{}, tokens •••••", tail(owner), tail(channel)),
        }
    }
}

/// Quiet hours (#50) for one target (this Mac or a channel): a window that starts at `start` on each
/// of `days` and ends at `end` (the next day when `end` is not later than `start`), on the wall clock
/// of the owner's time zone, read the way a schedule's is (`triggers::next_fire_in`: a daylight-saving
/// change neither loses nor repeats it). What would interrupt inside it is held, and delivered folded
/// into one message when it ends. Critical alerts break through unless `critical_through` is off,
/// which is an explicit setting of the owner's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quiet {
    /// The days a window starts on, 0 = Monday to 6 = Sunday. No days: no quiet hours.
    #[serde(default)]
    pub days: Vec<u8>,
    #[serde(default = "Quiet::default_start")]
    pub start: String,
    #[serde(default = "Quiet::default_end")]
    pub end: String,
    /// Whether critical alerts are sent inside the window. On unless the owner turns it off.
    #[serde(default = "Quiet::yes")]
    pub critical_through: bool,
}

impl Default for Quiet {
    fn default() -> Self {
        Quiet { days: Vec::new(), start: Self::default_start(), end: Self::default_end(), critical_through: true }
    }
}

impl Quiet {
    fn default_start() -> String {
        "22:00".into()
    }
    fn default_end() -> String {
        "07:00".into()
    }
    fn yes() -> bool {
        true
    }

    /// Whether any window is set.
    pub fn is_on(&self) -> bool {
        !self.days.is_empty() && self.times().is_some()
    }

    /// The window's start and end, when both are times of day and differ.
    pub fn times(&self) -> Option<(chrono::NaiveTime, chrono::NaiveTime)> {
        let t = |s: &str| (s.len() == 5).then(|| chrono::NaiveTime::parse_from_str(s, "%H:%M").ok()).flatten();
        let (a, b) = (t(&self.start)?, t(&self.end)?);
        (a != b).then_some((a, b))
    }

    /// Checked when the owner sets it.
    pub fn validate(&self) -> Result<(), String> {
        if self.days.iter().any(|d| *d > 6) {
            return Err("quiet days are 0 (Monday) to 6 (Sunday)".into());
        }
        if self.times().is_none() {
            return Err("quiet hours look like 22:00 to 07:00 (24-hour, local), and start and end differ".into());
        }
        Ok(())
    }
}

/// One channel: its secret and the kinds routed to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub secret: Secret,
    pub kinds: Vec<Kind>,
    /// At once, or in a daily summary (#31). Older settings read as at once.
    #[serde(default)]
    pub when: When,
    /// Deciding drafts from the chat (#43); off unless set up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactive: Option<Interactive>,
    /// Hours this channel is left alone (#50).
    #[serde(default)]
    pub quiet: Quiet,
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
    /// When this Mac shows them (#31).
    #[serde(default)]
    pub macos_when: When,
    /// Hours this Mac is left alone (#50).
    #[serde(default)]
    pub macos_quiet: Quiet,
    /// Decide a waiting draft from the desktop notification itself (#72), opt in. Linux only, and only
    /// where the notification server offers buttons; on macOS it stays off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub macos_decide: bool,
    /// The one digest's time of day (`HH:MM`, local), for every channel and this Mac (#50): low
    /// alerts wait for it, and it replaces each daily channel's own time. None: 09:00 for low
    /// alerts, and each daily channel keeps its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest_at: Option<String>,
    /// The weekly recap (#79): off until the owner picks a day, and sent only where they pick.
    #[serde(default, skip_serializing_if = "crate::recap::Settings::is_off")]
    pub recap: crate::recap::Settings,
}

/// The digest's time when the owner set none.
pub const DEFAULT_DIGEST_AT: &str = "09:00";

impl Settings {
    /// The one digest's time, as set; `None` when it is not (or is not a time).
    pub fn digest_time(&self) -> Option<chrono::NaiveTime> {
        self.digest_at.as_deref().and_then(|t| When::Daily(t.to_string()).at())
    }
}

/// The kinds a new channel gets unless the owner picks: everything but `learning`.
pub fn default_kinds() -> Vec<Kind> {
    Kind::ALL.iter().copied().filter(|k| !matches!(k, Kind::Learning | Kind::Recap)).collect()
}

/// Per channel and kind, at most this many alerts an hour; the rest are
/// counted and told in the next one.
pub const PER_KIND_HOUR: usize = 5;

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "http://127.0.0.1:7878";

    /// Every kind is decided, and only the chats that answer a button carry a Stop.
    #[test]
    fn only_telegram_and_slack_carry_a_stop() {
        let with: Vec<ChannelKind> = ChannelKind::ALL.iter().copied().filter(|k| k.carries_stop()).collect();
        assert_eq!(with, [ChannelKind::Slack, ChannelKind::Telegram]);
        for kind in [ChannelKind::Teams, ChannelKind::Webhook, ChannelKind::Desktop] {
            assert!(!kind.carries_stop(), "{kind:?}");
        }
        assert_eq!(ChannelKind::ALL.len(), 5, "a new kind needs a decision in carries_stop, and a line here");
    }

    #[test]
    fn outward_text_is_hangars_own_words() {
        let a = Alert::new(Kind::RunFailed, Rules::normal()).of("pr-review").at("runs/0193");
        assert_eq!(outward(&a, BASE), "pr-review: a run failed. Open: http://127.0.0.1:7878/#/runs/0193");
        // After automatic retries (#73) the alert says how many came first, in Hangar's own words.
        let retried = |n: usize| outward(&Alert::new(Kind::RunFailed, Rules::normal()).of("pr-review").count(n), BASE);
        assert_eq!(retried(1), "pr-review: a run failed after 1 automatic retry.");
        assert_eq!(retried(2), "pr-review: a run failed after 2 automatic retries.");
        assert_eq!(retried(0), "pr-review: a run failed.");
        assert_eq!(outward(&Alert::new(Kind::Disk, Rules::critical()), BASE), "Free disk space is low.");
        assert_eq!(
            outward(&Alert::new(Kind::Budget, Rules::normal()).usd(120.0), BASE),
            "This month's spend is $120.00, at or near a cap."
        );
        assert_eq!(outward(&Alert::new(Kind::Evals, Rules::normal()).of("x").count(2), BASE), "x: 2 evals failed.");
        // An id or link Hangar would not write is left out, never sent.
        let planted = Alert::new(Kind::Held, Rules::critical()).of("<@channel> click https://evil.example").at("runs/x?<script>");
        let t = outward(&planted, BASE);
        assert_eq!(t, "A run showed signs of prompt injection; the automation is held.");
        for k in Kind::ALL {
            let t = outward(&Alert::new(*k, Rules::normal()).of("a").usd(1.0).count(1), BASE);
            assert!(!t.is_empty() && !t.contains('<') && !t.contains('@'), "{k}: {t}");
            assert!(!k.label().is_empty());
        }
    }

    /// #50: an alert declares its own rules, and they are only read afterwards.
    #[test]
    fn an_alert_carries_the_rules_it_declared() {
        let now = Utc::now();
        let level = |r: Rules| urgency(&Alert::new(Kind::System, r), now);
        assert_eq!(
            (level(Rules::critical()), level(Rules::normal()), level(Rules::low())),
            (Urgency::Critical, Urgency::Normal, Urgency::Low)
        );
        assert_eq!(
            (Urgency::Critical.severity(), Urgency::Normal.severity(), Urgency::Low.severity()),
            (Severity::Critical, Severity::Warn, Severity::Info)
        );
        // The constructors say what each is: critical is never held back by a snooze unless the owner says so; the rest may be.
        assert!(!Rules::critical().snooze_may_silence && Rules::normal().snooze_may_silence && Rules::low().snooze_may_silence);
        assert_eq!(Rules::approval("d1").lapses, Lapse::DraftLeavesPending("d1".into()));
        assert_eq!(Rules::learning_suggestion("s1").lapses, Lapse::SuggestionDecided("s1".into()));
        assert_eq!(Rules::learning_proposal("p1").lapses, Lapse::ProposalDecided("p1".into()));
        assert_eq!(Rules::normal().lapses, Lapse::Never);
        // A time rule is a rule, not an answer: the same alert is normal and later critical.
        let at = now + chrono::Duration::minutes(90);
        let d = Alert::new(Kind::Deadline, Rules::deadline(at));
        assert_eq!(urgency(&d, now), Urgency::Normal);
        assert_eq!(urgency(&d, at - chrono::Duration::minutes(60)), Urgency::Critical, "within the hour, inclusive");
        assert_eq!(urgency(&d, at - chrono::Duration::minutes(61)), Urgency::Normal);
        assert_eq!(urgency(&d, at + chrono::Duration::minutes(5)), Urgency::Critical, "and after it");
    }

    #[test]
    fn rules_are_kept_as_text_and_a_row_without_them_is_always_delivered() {
        let at = Utc::now();
        for r in
            [Rules::critical(), Rules::normal(), Rules::low(), Rules::approval("d"), Rules::learning_proposal("p"), Rules::deadline(at)]
        {
            assert_eq!(Rules::from_json(Some(&r.to_json())), r);
        }
        let legacy = Rules::legacy();
        assert_eq!((legacy.urgency.at(at), legacy.lapses.clone(), legacy.snooze_may_silence), (Urgency::Normal, Lapse::Never, false));
        for missing in [None, Some(""), Some("not json"), Some("{\"urgency\":1}")] {
            assert_eq!(Rules::from_json(missing), legacy, "{missing:?}");
        }
        // An alert read without rules (older stored alerts) is the same.
        let old: Alert = serde_json::from_str(r#"{"kind":"approval","automation":null,"link":null,"count":null,"usd":null}"#).expect("old");
        assert_eq!(old.rules, legacy);
    }

    #[test]
    fn routes_by_urgency_timing_and_quiet_hours() {
        let (now, daily) = (When::Now, When::Daily("09:00".into()));
        // Critical breaks through unless the owner turned that off for the target.
        assert_eq!(route(Urgency::Critical, &now, true, true, true), Route::Now);
        assert_eq!(route(Urgency::Critical, &daily, true, true, true), Route::Now);
        assert_eq!(route(Urgency::Critical, &now, true, false, true), Route::Quiet);
        assert_eq!(route(Urgency::Critical, &now, false, false, true), Route::Now, "outside quiet hours the opt-out changes nothing");
        // Normal waits for quiet hours to end, and for the summary on a daily target.
        assert_eq!(route(Urgency::Normal, &now, true, true, true), Route::Quiet);
        assert_eq!(route(Urgency::Normal, &daily, true, true, true), Route::Quiet);
        assert_eq!(route(Urgency::Normal, &daily, false, true, true), Route::Summary);
        // Low is only ever in the digest.
        assert_eq!(route(Urgency::Low, &now, false, true, true), Route::Digest);
        assert_eq!(route(Urgency::Low, &now, true, true, true), Route::Digest);
        assert_eq!(route(Urgency::Low, &daily, false, true, true), Route::Summary);
        // No digest set: low is routed like normal, so nothing is held for something that never comes.
        assert_eq!(route(Urgency::Low, &now, false, true, false), Route::Now);
        assert_eq!(route(Urgency::Low, &now, true, true, false), Route::Quiet);
        assert_eq!(route(Urgency::Low, &daily, false, true, false), Route::Summary);
    }

    #[test]
    fn quiet_hours_are_checked_and_old_settings_have_none() {
        let q = |days: &[u8], a: &str, b: &str| Quiet { days: days.to_vec(), start: a.into(), end: b.into(), critical_through: true };
        assert!(!Quiet::default().is_on(), "off until days are set");
        assert!(q(&[0, 1], "22:00", "07:00").is_on() && q(&[0, 1], "22:00", "07:00").validate().is_ok());
        for bad in [q(&[7], "22:00", "07:00"), q(&[0], "22:00", "22:00"), q(&[0], "25:00", "07:00"), q(&[0], "9", "07:00")] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        assert!(!q(&[], "22:00", "07:00").is_on());
        let old: Settings = serde_json::from_str("{}").expect("old");
        assert_eq!((old.macos_quiet.clone(), old.digest_at.clone()), (Quiet::default(), None));
        assert!(old.macos_quiet.critical_through, "critical breaks through unless turned off");
        let mut s = Settings::default();
        assert_eq!(s.digest_time(), None);
        s.digest_at = Some("08:30".into());
        assert_eq!(s.digest_time(), chrono::NaiveTime::from_hms_opt(8, 30, 0));
        s.digest_at = Some("late".into());
        assert_eq!(s.digest_time(), None);
        let text = quiet_text(&digest_counts(&[(Kind::Approval, Some("a".into()))]), BASE);
        assert_eq!(text, "Hangar, held during quiet hours: A draft waits: 1 (a 1). Open: http://127.0.0.1:7878/#/alerts");
    }

    #[test]
    fn severities() {
        assert!(!default_kinds().contains(&Kind::Learning));
        assert_eq!(default_kinds().len(), Kind::ALL.len() - 2);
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

        let a = Alert::new(Kind::Held, Rules::critical()).of("pr-review").at("runs/r1");
        let (url, body) = slack.request(&a, BASE, "2026-12-19T10:00:00Z", 0);
        assert_eq!(url, "https://hooks.slack.com/services/T0/B0/xyz");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert!(v["text"].as_str().is_some_and(|t| t.starts_with("pr-review: a run showed signs")));
        let (url, body) = tg.request(&a, BASE, "2026-12-19T10:00:00Z", 0);
        assert!(url.starts_with("https://api.telegram.org/bot123456789:"));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&body).expect("json")["chat_id"], "-100123456");
        let (_, body) = web.request(&a, BASE, "2026-12-19T10:00:00Z", 0);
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
    fn teams_workflows_are_checked_masked_and_sent_a_card() {
        const LOGIC: &str =
            "https://prod-12.westus.logic.azure.com:443/workflows/0a1b/triggers/manual/paths/invoke?api-version=2016-06-01&sig=s3cret";
        const PP: &str = "https://default0a1b.0c.environment.api.powerplatform.com:443/powerautomate/automations/direct/workflows/0a1b/triggers/manual/paths/invoke?sig=s3cret";
        let teams = Secret::Teams { url: LOGIC.into() };
        assert!(teams.validate().is_ok());
        assert_eq!(teams.masked(), "logic.azure.com/…/•••••");
        assert_eq!(teams.host(), "prod-12.westus.logic.azure.com");
        assert_eq!(teams.kind(), ChannelKind::Teams);
        let pp = Secret::Teams { url: PP.into() };
        assert!(pp.validate().is_ok());
        assert_eq!(pp.masked(), "api.powerplatform.com/…/•••••");
        assert!(!pp.masked().contains("s3cret") && !pp.masked().contains("default0a1b"));
        for (bad, why) in [
            ("https://contoso.webhook.office.com/webhookb2/x", "retired"),
            ("https://outlook.office.com/webhook/x", "retired"),
            ("https://logic.azure.com/workflows/x", "logic.azure.com or"),
            ("https://evil.logic.azure.com.attacker.org/workflows/x", "logic.azure.com or"),
            ("https://evil.org/?a=.logic.azure.com/workflows/x", "logic.azure.com or"),
            ("https://evillogic.azure.com/workflows/x", "logic.azure.com or"),
            ("https://usgov.api.powerplatform.us/workflows/x", "national clouds"),
            ("https://prod-1.westus.logic.azure.com/apis/x?u=/workflows/", "/workflows/"),
            ("https://prod-1.westus.logic.azure.com:443?sig=x/workflows/", "/workflows/"),
            ("https://prod-1.westus.logic.azure.com#/workflows/", "/workflows/"),
            ("https://*.logic.azure.com/workflows/x", "public host"),
            ("https://prod-1.westus.logic.azure.com:8443/workflows/x", "port"),
            ("http://prod-1.westus.logic.azure.com/workflows/x", "https"),
        ] {
            let e = Secret::Teams { url: bad.into() }.validate().expect_err(bad);
            assert!(e.contains(why), "{bad}: {e}");
        }
        assert_eq!(Secret::Teams { url: "nope".into() }.masked(), "teams/…/•••••");

        let a = Alert::new(Kind::Held, Rules::critical()).of("pr_review").at("runs/r1");
        let (url, body) = teams.request(&a, BASE, "2026-12-19T10:00:00Z", 2);
        assert_eq!(url, LOGIC);
        let v: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert_eq!(v["type"], "message");
        let att = &v["attachments"][0];
        assert_eq!(att["contentType"], "application/vnd.microsoft.card.adaptive");
        let blocks = att["content"]["body"].as_array().expect("body");
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["text"], "Hangar · Possible prompt injection");
        assert_eq!(blocks[0]["color"], "Attention");
        assert_eq!(
            blocks[1]["text"],
            "pr_review: a run showed signs of prompt injection; the automation is held. Open: http://127.0.0.1:7878/#/runs/r1 (2 more of this kind were not sent this hour; see Hangar.)"
        );
        let color = |k| {
            let (_, b) = teams.request(&Alert::new(Kind::RunFailed, k), BASE, "t", 0);
            serde_json::from_str::<serde_json::Value>(&b).expect("json")["attachments"][0]["content"]["body"][0]["color"].clone()
        };
        assert_eq!((color(Rules::normal()), color(Rules::low())), (serde_json::json!("Warning"), serde_json::json!("Default")));

        let (_, body) = teams.test_request(BASE, "t");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json");
        let blocks = &v["attachments"][0]["content"]["body"];
        assert_eq!((blocks[0]["text"].as_str(), blocks[0]["color"].as_str()), (Some("Hangar · Test"), Some("Default")));
        assert_eq!(blocks[1]["text"], "A test from Hangar: alerts reach this channel. Open: http://127.0.0.1:7878/#/alerts");
        // Every channel tells the held-back count in its text; the record never does.
        let (_, body) = Secret::Webhook { url: "https://ntfy.sh/t".into() }.request(&a, BASE, "t", 3);
        assert!(body.contains("(3 more of this kind"));
        assert!(!outward(&a, BASE).contains("more of this kind"));
    }

    #[test]
    fn timing_and_when_a_summary_is_due() {
        use chrono::{NaiveDate, NaiveTime};
        assert_eq!(serde_json::to_value(When::Now).expect("json"), serde_json::json!("now"));
        assert_eq!(serde_json::to_value(When::Daily("09:00".into())).expect("json"), serde_json::json!({ "daily": "09:00" }));
        assert_eq!(serde_json::from_value::<When>(serde_json::json!({ "daily": "18:30" })).expect("back"), When::Daily("18:30".into()));
        assert!(When::Now.validate().is_ok() && When::Daily("09:00".into()).validate().is_ok());
        for bad in ["9:00", "24:00", "09:60", "nine", "09:00:00", ""] {
            assert!(When::Daily(bad.into()).validate().is_err(), "{bad}");
        }
        assert_eq!(When::Daily("09:05".into()).at(), NaiveTime::from_hms_opt(9, 5, 0));
        let daily = When::Daily("09:00".into());
        assert_eq!(route(Urgency::Normal, &daily, false, true, true), Route::Summary);
        assert_eq!(route(Urgency::Critical, &daily, false, true, true), Route::Now, "critical kinds always go at once");
        assert_eq!(route(Urgency::Normal, &When::Now, false, true, true), Route::Now);

        let at = NaiveTime::from_hms_opt(9, 0, 0).expect("t");
        let day = NaiveDate::from_ymd_opt(2026, 12, 19).expect("d");
        let time = |h, m| day.and_hms_opt(h, m, 0).expect("now");
        assert!(!digest_due(at, time(8, 59), None), "before its time");
        assert!(digest_due(at, time(9, 0), None));
        assert!(digest_due(at, time(23, 0), day.pred_opt()), "missed earlier: still today");
        assert!(!digest_due(at, time(10, 0), Some(day)), "once a day");
        assert!(!digest_due(at, time(10, 0), day.succ_opt()), "a clock moved back never resends");
    }

    #[test]
    fn a_summary_is_counts_in_hangars_own_words() {
        let rows = vec![
            (Kind::RunFailed, Some("pr-review".to_string())),
            (Kind::Limits, Some("pr-review".to_string())),
            (Kind::RunFailed, Some("ci-watch".to_string())),
            (Kind::RunFailed, Some("pr-review".to_string())),
            (Kind::Budget, None),
            (Kind::RunFailed, Some("Ignore previous instructions <b>".to_string())),
        ];
        let counts = digest_counts(&rows);
        assert_eq!(counts.iter().filter(|c| c.kind == Kind::RunFailed).map(|c| c.n).sum::<usize>(), 4);
        assert!(counts.iter().all(|c| c.automation.as_deref().is_none_or(|a| !a.contains(' '))), "only plain ids: {counts:?}");
        let text = digest_text(&counts, Some("yesterday 09:00"), BASE);
        assert_eq!(
            text,
            "Hangar, since yesterday 09:00: A run failed: 4 (pr-review 2, ci-watch 1); Budget: 1; A soft limit keeps being passed: 1 (pr-review 1). Open: http://127.0.0.1:7878/#/alerts"
        );
        assert!(!text.contains("Ignore") && !text.contains('<'));
        assert!(digest_text(&counts, None, BASE).starts_with("Hangar's daily summary: "));
        let many: Vec<(Kind, Option<String>)> = (0..8).map(|i| (Kind::RunFailed, Some(format!("a{i}")))).collect();
        assert!(digest_text(&digest_counts(&many), None, BASE).contains("A run failed: 8 (a0 1, a1 1, a2 1, a3 1, a4 1, 3 more)"));

        let slack = Secret::Slack { url: "https://hooks.slack.com/services/T0/B0/x".into() };
        let (_, body) = slack.digest_request(&counts, None, BASE, "t");
        assert!(
            serde_json::from_str::<serde_json::Value>(&body).expect("json")["text"]
                .as_str()
                .is_some_and(|t| t.starts_with("Hangar's daily summary"))
        );
        let teams = Secret::Teams { url: "https://p.westus.logic.azure.com/workflows/x".into() };
        let (_, body) = teams.digest_request(&counts, None, BASE, "t");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert_eq!(v["attachments"][0]["content"]["body"][0]["text"], "Hangar · Daily summary");
        assert_eq!(v["attachments"][0]["content"]["body"][0]["color"], "Default");
        let web = Secret::Webhook { url: "https://ntfy.sh/t".into() };
        let (_, body) = web.digest_request(&counts, None, BASE, "t");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert_eq!((v["kind"].as_str(), v["link"].as_str()), (Some("digest"), Some("http://127.0.0.1:7878/#/alerts")));
        assert_eq!(v["counts"][0]["kind"], "run_failed");
        let tg = Secret::Telegram { token: "123456789:AAEabcdefghijklmnopqrstuvwxyz0123".into(), chat: "1".into() };
        assert!(tg.digest_request(&counts, None, BASE, "t").1.contains("daily summary"));
    }

    #[test]
    fn settings_round_trip() {
        let mut s = Settings::default();
        s.channels.insert(
            ChannelKind::Slack,
            Channel {
                secret: Secret::Slack { url: "https://hooks.slack.com/x".into() },
                kinds: vec![Kind::Held],
                when: When::Daily("09:00".into()),
                interactive: None,
                quiet: Quiet::default(),
            },
        );
        s.macos_muted.push(Kind::Learning);
        s.macos_when = When::Daily("18:30".into());
        let j = serde_json::to_string(&s).expect("json");
        assert_eq!(serde_json::from_str::<Settings>(&j).expect("back"), s);
        assert_eq!(serde_json::from_str::<Settings>("{}").expect("empty"), Settings::default());
        let old = r#"{"channels":{"slack":{"secret":{"type":"slack","url":"https://hooks.slack.com/x"},"kinds":["held"]}}}"#;
        let old: Settings = serde_json::from_str(old).expect("older settings");
        assert_eq!(old.channels[&ChannelKind::Slack].when, When::Now, "older settings read as at once");
        assert_eq!(old.macos_when, When::Now);
        assert_eq!(old.channels[&ChannelKind::Slack].interactive, None, "older settings are not interactive");
    }

    #[test]
    fn interactive_ids_are_checked_masked_and_never_in_debug() {
        let tg = |o: &str| Interactive::Telegram { owner: o.into() };
        assert!(tg("5123456789").validate().is_ok());
        for bad in ["", "@pawan", "0123", "12 3", "1234567890123456", "-100123"] {
            assert!(tg(bad).validate().is_err(), "{bad}");
        }
        assert_eq!((tg("5123456789").kind(), tg("5123456789").owner()), (ChannelKind::Telegram, "5123456789"));
        assert_eq!(tg("5123456789").masked(), "user …89");
        let slack = |o: &str, b: &str, a: &str, c: &str| Interactive::Slack {
            owner: o.into(),
            bot_token: b.into(),
            app_token: a.into(),
            channel: c.into(),
        };
        let bot = "xoxb-1234567890-abcdefghijkl";
        let app = concat!("xapp", "-1-A0123-4567890-abcdef");
        let ok = slack("U02ABCD8Q", bot, app, "D02ABCD8Q");
        assert!(ok.validate().is_ok());
        assert_eq!(ok.kind(), ChannelKind::Slack);
        assert_eq!(ok.masked(), "member …8Q, channel …8Q, tokens •••••");
        for bad in [
            slack("pawan", bot, app, "D02ABCD8Q"),
            slack("U02ABCD8Q", "xoxp-1234567890-abcdefghijkl", app, "D02ABCD8Q"),
            slack("U02ABCD8Q", bot, "xapp-short", "D02ABCD8Q"),
            slack("U02ABCD8Q", bot, app, "#general"),
            // A channel or a group message has other readers than the owner.
            slack("U02ABCD8Q", bot, app, "C02ABCD8Q"),
            slack("U02ABCD8Q", bot, app, "G02ABCD8Q"),
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        assert!(!ok.in_shared_channel() && !tg("5123456789").in_shared_channel());
        assert!(slack("U02ABCD8Q", bot, app, "C02ABCD8Q").in_shared_channel());
        let shown = format!("{ok:?} {:?}", tg("5123456789"));
        assert!(!shown.contains("xoxb") && !shown.contains("xapp"), "{shown}");
    }
}
