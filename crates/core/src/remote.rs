//! Deciding a draft from a chat (#43): the pure parts. What a draft's chat
//! message says and the hash that ties a button to it; when a draft is never
//! offered outside the Inbox; the one-time token's shape. The engine
//! (`hangar_engine::remote`) holds the connections and the gate.

use sha2::{Digest, Sha256};

use crate::alerts::{ChannelKind, slack_escape};
use crate::enums::AccessLevel;
use crate::model::Draft;
use crate::spec::action::{ActionKind, ActionSpec};
use crate::spec::connector::ConnectorSpec;
use crate::str_enum;

/// How long a button works.
pub const TOKEN_HOURS: i64 = 24;

/// Telegram takes 4096 characters a message, Slack 3000 in a text block; a
/// message stays well inside both.
pub const TELEGRAM_LIMIT: usize = 3600;
pub const SLACK_LIMIT: usize = 2800;

/// The longest "why" a message carries.
const WHY_CHARS: usize = 300;

str_enum! {
    /// What a button decides. Edit is not offered here: Open goes to the Inbox.
    pub enum Verb {
        Approve => "approve",
        Reject => "reject",
    }
}

str_enum! {
    /// Where a decision was made: the Inbox, or a chat.
    pub enum Via {
        Inbox => "inbox",
        Telegram => "telegram",
        Slack => "slack",
    }
}

impl Via {
    /// The chat a channel is, or `None` for a channel that cannot decide.
    pub fn of(channel: ChannelKind) -> Option<Via> {
        match channel {
            ChannelKind::Telegram => Some(Via::Telegram),
            ChannelKind::Slack => Some(Via::Slack),
            _ => None,
        }
    }

    /// In words, for a sentence.
    pub fn label(self) -> &'static str {
        match self {
            Via::Inbox => "the Inbox",
            Via::Telegram => "Telegram",
            Via::Slack => "Slack",
        }
    }
}

/// Why a draft is never offered outside the Inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Its action is not in `actions.yaml`.
    UnknownAction,
    /// The action says `never_remote: true`.
    NeverRemote,
    /// The action sends with a tool its connector files under `destructive`.
    Destructive,
    /// Its automation is held, or its case is flagged, for possible prompt injection.
    Held,
    /// It breaks its action's contract (or hides text from the Inbox).
    Contract,
    /// Hangar has not checked where it goes yet, or could not.
    Unchecked,
}

impl Refusal {
    /// In words, for the Inbox ("Inbox only: …").
    pub fn reason(&self) -> &'static str {
        match self {
            Refusal::UnknownAction => "its action is not in actions.yaml.",
            Refusal::NeverRemote => "its action says never_remote: true.",
            Refusal::Destructive => "its action sends with a destructive tool of its connector.",
            Refusal::Held => "its automation is held, or its case is flagged, for possible prompt injection.",
            Refusal::Contract => "it breaks its action's contract.",
            Refusal::Unchecked => "Hangar has not checked where it goes.",
        }
    }
}

/// Whether a connector's level entry names `tool`: exactly, or as a
/// `prefix*` rule.
fn names_tool(entry: &str, tool: &str) -> bool {
    entry == tool || entry.strip_suffix('*').is_some_and(|p| !p.is_empty() && tool.starts_with(p))
}

/// What an action alone decides: never offered when it is unknown, marked
/// `never_remote`, or sends with a tool its connector lists as `destructive`.
/// (Destructive tools are the ones whose effect cannot be taken back; a
/// decision about one deserves the full Inbox page, so a chat never carries it.)
pub fn action_refusal(action: Option<&ActionSpec>, connector: Option<&ConnectorSpec>) -> Option<Refusal> {
    let Some(a) = action else { return Some(Refusal::UnknownAction) };
    if a.never_remote {
        return Some(Refusal::NeverRemote);
    }
    if let (ActionKind::Agent { send, draft, .. }, Some(c)) = (&a.kind, connector) {
        let destructive = c.levels.get(&AccessLevel::Destructive).map(Vec::as_slice).unwrap_or_default();
        let hit = |tool: &Option<String>| tool.as_deref().is_some_and(|t| destructive.iter().any(|e| names_tool(e, t)));
        if hit(send) || hit(draft) {
            return Some(Refusal::Destructive);
        }
    }
    None
}

/// The hash a button is bound to: everything a decision is about, as one
/// digest. It covers what the chat shows (target, subject, body, the people
/// it goes to, the automation and the action) and is compared again at the
/// gate that sends, so a draft that changed in between is refused.
pub fn text_hash(d: &Draft) -> String {
    let mut h = Sha256::new();
    let mut field = |name: &str, value: &str| {
        // Length-prefixed, so no value can pose as the start of the next.
        h.update(name.as_bytes());
        h.update((value.len() as u64).to_le_bytes());
        h.update(value.as_bytes());
    };
    field("automation", &d.automation_id);
    field("action", &d.action);
    field("target", d.target.as_deref().unwrap_or(""));
    field("subject", d.subject.as_deref().unwrap_or(""));
    field("body", &d.body);
    if let Some(x) = &d.delivery {
        field("message", x.message_id.as_deref().unwrap_or(""));
        for (i, to) in x.to.iter().enumerate() {
            field(&format!("to{i}"), to);
        }
        for (i, cc) in x.cc.iter().enumerate() {
            field(&format!("cc{i}"), cc);
        }
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A new one-time token: 128 random bits as hex. Unlike an id it is never
/// time-ordered, so one cannot be guessed from another.
pub fn new_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// A token's lookup key: the SHA-256 of the token, so a copy of the database
/// holds nothing a button could be made from.
pub fn token_key(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// A button's payload: `<verb letter>.<token>` (Telegram allows 64 bytes).
pub fn callback_data(verb: Verb, token: &str) -> String {
    format!("{}.{token}", if verb == Verb::Approve { "a" } else { "r" })
}

/// The inverse of [`callback_data`]. The verb is only a hint for the button's
/// label: the decision is the one the token was made for.
pub fn parse_callback(data: &str) -> Option<(Verb, &str)> {
    let (v, token) = data.split_once('.')?;
    let ok = (16..=64).contains(&token.len()) && token.chars().all(|c| c.is_ascii_hexdigit());
    let verb = match v {
        "a" => Verb::Approve,
        "r" => Verb::Reject,
        _ => return None,
    };
    ok.then_some((verb, token))
}

/// A chat message for a draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    /// The body did not fit: the owner has not seen all of it, so Approve is
    /// not offered (Reject and Open are).
    pub truncated: bool,
}

fn clip(s: &str, max: usize) -> (String, bool) {
    if s.chars().count() <= max {
        return (s.to_string(), false);
    }
    (s.chars().take(max.saturating_sub(1)).collect::<String>() + "…", true)
}

/// The message for `d` as the Inbox shows it: the automation and action, the
/// people or place it goes to, the subject, the full text (as much as `limit`
/// characters allow), why it was proposed, and where to open it.
pub fn message(d: &Draft, action_name: &str, base: &str, limit: usize) -> Message {
    let mut head = format!("Hangar: approval needed\n{} proposes: {}\n", d.automation_id, action_name);
    let to: Vec<&str> = d.delivery.iter().flat_map(|x| x.to.iter().chain(&x.cc)).map(String::as_str).collect();
    if !to.is_empty() {
        head.push_str(&format!("To: {}\n", to.join(", ")));
    }
    if let Some(t) = d.target.as_deref().filter(|t| !t.trim().is_empty()) {
        head.push_str(&format!("Target: {t}\n"));
    }
    if let Some(s) = d.subject.as_deref().filter(|s| !s.trim().is_empty()) {
        head.push_str(&format!("Subject: {s}\n"));
    }
    let mut tail = String::new();
    if let Some(why) = d.rationale.as_deref().filter(|w| !w.trim().is_empty()) {
        tail.push_str(&format!("\nWhy: {}", clip(why.trim(), WHY_CHARS).0));
    }
    let link = format!("{}/#/inbox/{}", base.trim_end_matches('/'), d.id);
    // The header, the "why" and the link always show; the body gets the rest.
    let room = limit.saturating_sub(head.chars().count() + tail.chars().count() + link.len() + 80);
    let (body, truncated) = clip(&d.body, room.max(200));
    let more = if truncated { "\n\nToo long to approve here: open it for the rest." } else { "" };
    Message { text: format!("{head}\n{body}{more}{tail}\n\nOpen in Hangar: {link}"), truncated }
}

/// The same text for Slack: `<`, `>` and `&` escaped so nothing in it becomes
/// a link or a mention.
pub fn slack_text(m: &Message) -> String {
    slack_escape(&m.text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DeliveryTarget;

    fn draft() -> Draft {
        Draft {
            id: "d1".into(),
            run_id: "r1".into(),
            automation_id: "triage".into(),
            action: "reply".into(),
            target: None,
            subject: Some("Re: plan".into()),
            body: "Looks good to me.".into(),
            rationale: Some("You asked to weigh in.".into()),
            policy: crate::enums::Policy::Approve,
            status: crate::enums::DraftStatus::Pending,
            outcome: None,
            created_at: chrono::Utc::now(),
            decided_at: None,
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: Some(DeliveryTarget { to: vec!["dev@example.org".into()], ..Default::default() }),
            shadow: false,
        }
    }

    fn action(yaml: &str) -> ActionSpec {
        crate::yaml::from_str(yaml).expect("action")
    }

    #[test]
    fn the_hash_covers_everything_a_decision_is_about() {
        let d = draft();
        let base = text_hash(&d);
        assert_eq!(base, text_hash(&d.clone()), "stable");
        let mut variants = vec![];
        for edit in [
            |d: &mut Draft| d.body.push('!'),
            |d: &mut Draft| d.subject = Some("Re: other".into()),
            |d: &mut Draft| d.target = Some("x".into()),
            |d: &mut Draft| d.action = "other".into(),
            |d: &mut Draft| d.automation_id = "other".into(),
            |d: &mut Draft| d.delivery.as_mut().expect("delivery").to = vec!["evil@example.org".into()],
            |d: &mut Draft| d.delivery.as_mut().expect("delivery").cc = vec!["dev@example.org".into()],
            |d: &mut Draft| d.delivery.as_mut().expect("delivery").message_id = Some("m".into()),
        ] {
            let mut e = d.clone();
            edit(&mut e);
            variants.push(text_hash(&e));
        }
        variants.push(base.clone());
        let n = variants.len();
        variants.sort();
        variants.dedup();
        assert_eq!(variants.len(), n, "every change gives a different hash");
        // A value cannot pose as the start of the next field.
        let (mut a, mut b) = (draft(), draft());
        (a.subject, a.body) = (Some("ab".into()), "c".into());
        (b.subject, b.body) = (Some("a".into()), "bc".into());
        assert_ne!(text_hash(&a), text_hash(&b));
    }

    #[test]
    fn tokens_are_hashed_and_callbacks_round_trip() {
        let t = "0123456789abcdef0123456789abcdef";
        let (a, b) = (new_token(), new_token());
        assert!(a != b && a.len() == 32 && parse_callback(&callback_data(Verb::Approve, &a)).is_some());
        assert_eq!(token_key(t).len(), 64);
        assert_ne!(token_key(t), t);
        for v in [Verb::Approve, Verb::Reject] {
            let data = callback_data(v, t);
            assert!(data.len() <= 64, "Telegram's limit");
            assert_eq!(parse_callback(&data), Some((v, t)));
        }
        for bad in [
            "",
            "a",
            "a.",
            "x.0123456789abcdef0123456789abcdef",
            "a.short",
            "a.0123456789abcdef0123456789abcdeg",
            "a0123456789abcdef0123456789abcdef",
        ] {
            assert_eq!(parse_callback(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_message_shows_what_the_inbox_shows_and_a_long_body_cannot_be_approved_there() {
        let d = draft();
        let m = message(&d, "Reply on the list", "http://127.0.0.1:7878/", TELEGRAM_LIMIT);
        assert!(!m.truncated);
        for part in [
            "triage proposes: Reply on the list",
            "To: dev@example.org",
            "Subject: Re: plan",
            "Looks good to me.",
            "Why: You asked to weigh in.",
            "Open in Hangar: http://127.0.0.1:7878/#/inbox/d1",
        ] {
            assert!(m.text.contains(part), "{part}: {}", m.text);
        }
        let mut long = draft();
        long.body = "x".repeat(10_000);
        long.target = Some("example/lumen#1".into());
        let m = message(&long, "Reply", "http://127.0.0.1:7878", SLACK_LIMIT);
        assert!(m.truncated && m.text.chars().count() <= SLACK_LIMIT, "{}", m.text.chars().count());
        assert!(m.text.contains("Too long to approve here") && m.text.contains("Target: example/lumen#1"));
        // Nothing in the text turns into a Slack link or mention.
        let mut hostile = draft();
        hostile.body = "<!channel> <https://evil.example|click> & more".into();
        let t = slack_text(&message(&hostile, "Reply", "http://127.0.0.1:7878", SLACK_LIMIT));
        assert!(!t.contains("<!channel>") && t.contains("&lt;!channel&gt;") && t.contains("&amp;"), "{t}");
        // A tiny limit still shows the head and link.
        assert!(message(&long, "Reply", "http://h", 10).text.contains("Open in Hangar"));
    }

    #[test]
    fn an_action_decides_whether_a_chat_may_carry_it() {
        let plain = action("name: Reply\ntype: manual\n");
        assert_eq!(action_refusal(Some(&plain), None), None);
        assert_eq!(action_refusal(None, None), Some(Refusal::UnknownAction));
        let never = action("name: Reply\ntype: manual\nnever_remote: true\n");
        assert_eq!(action_refusal(Some(&never), None), Some(Refusal::NeverRemote));
        let agent = action("name: R\ntype: agent\nconnector: gh\nsend: mcp__gh__delete_issue\n");
        let drafty = action("name: R\ntype: agent\nconnector: gh\nsend: mcp__gh__comment\ndraft: mcp__gh__delete_x\n");
        let safe = action("name: R\ntype: agent\nconnector: gh\nsend: mcp__gh__comment\n");
        let conn: ConnectorSpec = crate::yaml::from_str(
            "name: GH\nlevels:\n  read: [mcp__gh__get]\n  write: [mcp__gh__comment]\n  destructive: [\"mcp__gh__delete_*\", mcp__gh__close]\n",
        )
        .expect("connector");
        assert_eq!(action_refusal(Some(&agent), Some(&conn)), Some(Refusal::Destructive), "a prefix rule");
        assert_eq!(action_refusal(Some(&drafty), Some(&conn)), Some(Refusal::Destructive), "the draft tool counts too");
        assert_eq!(action_refusal(Some(&safe), Some(&conn)), None);
        assert_eq!(action_refusal(Some(&agent), None), None, "no connector to say otherwise");
        assert!(names_tool("mcp__gh__close", "mcp__gh__close") && !names_tool("*", "x") && !names_tool("a_", "a_b"));
        for r in [Refusal::UnknownAction, Refusal::NeverRemote, Refusal::Destructive, Refusal::Held, Refusal::Contract, Refusal::Unchecked]
        {
            assert!(r.reason().ends_with('.'));
        }
    }

    #[test]
    fn only_telegram_and_slack_are_chats() {
        assert_eq!(Via::of(ChannelKind::Telegram), Some(Via::Telegram));
        assert_eq!(Via::of(ChannelKind::Slack), Some(Via::Slack));
        assert_eq!(Via::of(ChannelKind::Teams), None);
        assert_eq!((Via::Inbox.label(), Via::Telegram.label(), Via::Slack.label()), ("the Inbox", "Telegram", "Slack"));
    }
}
