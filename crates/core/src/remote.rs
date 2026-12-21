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
    /// Its action's connector is not in `connectors.yaml`: whether its tools are
    /// destructive cannot be told, so it fails closed.
    UnknownConnector,
    /// Its text holds Hangar's own message markers, which could make part of it
    /// pass for the header or the footer.
    Marker,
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
            Refusal::UnknownConnector => "its action's connector is not in connectors.yaml, so its tools cannot be judged.",
            Refusal::Marker => "its text holds Hangar's own message markers.",
        }
    }
}

/// `*` matches any run of characters; everything else is literal.
fn glob(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let Some((first, rest)) = parts.split_first() else { return false };
    if !text.starts_with(first) {
        return false;
    }
    let mut at = first.len();
    for (i, part) in rest.iter().enumerate() {
        if i == rest.len() - 1 {
            return text.len() >= at + part.len() && text[at..].ends_with(part);
        }
        match text[at..].find(part) {
            Some(k) => at += k + part.len(),
            None => return false,
        }
    }
    at == text.len()
}

/// Whether a connector's level entry covers `tool`, as broadly as the entry
/// could be read as a permission to use it. Conservative on purpose (a wrong
/// "yes" only keeps a draft in the Inbox):
/// - the same name, or a `*` pattern that matches it;
/// - a server entry (`mcp__server`) for any of that server's tools;
/// - a rule with an argument pattern (`Bash(gh pr close *)`) for the tool its
///   name part (`Bash`) names.
fn names_tool(entry: &str, tool: &str) -> bool {
    if entry == tool || glob(entry, tool) {
        return true;
    }
    if entry.starts_with("mcp__") && !entry.contains('*') && tool.strip_prefix(entry).is_some_and(|r| r.starts_with("__")) {
        return true;
    }
    entry.split_once('(').is_some_and(|(head, _)| !head.is_empty() && (head == tool || glob(head, tool)))
}

/// Hangar's own message markers: text that holds them could pass for the
/// header or the footer of what the chat shows.
pub const DRAFT_START: &str = "--- Draft text ---";
pub const DRAFT_END: &str = "--- Draft text ends ---";

/// `c` as a plain lowercase ASCII letter when it is a common look-alike
/// (Cyrillic and Greek letters that read as Latin ones); other non-ASCII is dropped.
fn plain_char(c: char) -> Option<char> {
    if c.is_ascii() {
        return Some(c.to_ascii_lowercase());
    }
    let mapped = match c {
        'а' | 'А' | 'α' | 'Α' => 'a',
        'в' | 'В' | 'β' | 'Β' => 'b',
        'с' | 'С' | 'ϲ' => 'c',
        'е' | 'Е' | 'ε' | 'Ε' => 'e',
        'н' | 'Н' | 'Η' => 'h',
        'і' | 'І' | 'ι' | 'Ι' | 'ı' => 'i',
        'ј' | 'Ј' => 'j',
        'к' | 'К' | 'κ' | 'Κ' => 'k',
        'м' | 'М' | 'Μ' => 'm',
        'о' | 'О' | 'ο' | 'Ο' => 'o',
        'р' | 'Р' | 'ρ' | 'Ρ' => 'p',
        'ѕ' | 'Ѕ' => 's',
        'т' | 'Т' | 'τ' | 'Τ' => 't',
        'у' | 'У' | 'υ' | 'γ' => 'y',
        'х' | 'Х' | 'χ' | 'Χ' => 'x',
        '–' | '—' | '−' | '‐' | '‑' | '‒' | '―' => '-',
        '：' => ':',
        _ => return None,
    };
    Some(mapped)
}

/// `text` as it would read to a person skimming it: lowercase ASCII, look-alike
/// letters mapped to Latin ones, runs of whitespace as one space.
fn skimmed(text: &str) -> String {
    let plain: String = text.chars().filter_map(plain_char).collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The ways a line can start that pass for a line of Hangar's own message.
const OWN_LINES: [&str; 12] = [
    "---",
    "why (",
    "why:",
    "open in hangar",
    "to:",
    "cc:",
    "subject:",
    "target:",
    "replies to:",
    "hangar:",
    "too long to approve",
    "draft text",
];

/// Whether the draft's own text could pass for a marker, the header or the
/// footer of the message. The body is checked line by line after being skimmed
/// (case, spacing and look-alike letters do not matter): a line that starts like
/// one of Hangar's own lines is refused, since it would sit between the markers
/// looking like part of the message around them. The other fields (shown on one line
/// after a label) only may not name the markers.
pub fn holds_marker(d: &Draft) -> bool {
    let names_marker = |t: &str| skimmed(t).contains("draft text");
    let one_line = [d.subject.as_deref(), d.target.as_deref(), d.rationale.as_deref()];
    if one_line.into_iter().flatten().any(names_marker) {
        return true;
    }
    d.body
        .lines()
        .map(skimmed)
        .any(|l| OWN_LINES.iter().any(|p| l.starts_with(p)) || l.contains("draft text ends") || l.contains("draft text ---"))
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
    if matches!(a.kind, ActionKind::Agent { .. }) && connector.is_none() {
        return Some(Refusal::UnknownConnector);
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
    field("why", d.rationale.as_deref().unwrap_or(""));
    if let Some(x) = &d.delivery {
        field("message", x.message_id.as_deref().unwrap_or(""));
        field("thread", x.thread_id.as_deref().unwrap_or(""));
        if let Some(r) = &x.resolved {
            // What the chat says the reply answers: its sender, subject and thread.
            field("r.sender", &r.sender);
            field("r.subject", &r.subject);
            field("r.thread", r.thread_id.as_deref().unwrap_or(""));
        }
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

/// Outside text on one line: hidden characters gone, line breaks shown as `⏎`,
/// so it cannot start a line of its own.
fn one_line(s: &str) -> String {
    crate::kindex::strip_hidden(s).replace("\r\n", " ⏎ ").replace(['\n', '\r'], " ⏎ ")
}

/// Whether a word of text could be tapped as a link: with a scheme, `www.`,
/// a path, or a bare domain (`evil.com`, `bit.ly/x`), which chat apps link too.
fn looks_like_a_link(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    let w = w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '/' && c != '.' && c != ':');
    if w.contains("://") || w.starts_with("www.") || w.starts_with("mailto:") || w.contains("javascript:") || w.contains('/') {
        return true;
    }
    // A dot with at least two letters after it, inside a word: `name.tld`.
    w.match_indices('.').any(|(i, _)| {
        let (before, after) = (&w[..i], &w[i + 1..]);
        !before.is_empty() && after.chars().take_while(|c| c.is_ascii_alphabetic()).count() >= 2
    })
}

/// The agent's "why" as the chat shows it: one line, hidden characters and
/// links dropped (it is the one part nobody checks against a contract).
fn clean_why(s: &str) -> String {
    let clean = crate::kindex::strip_hidden(s);
    let words: Vec<&str> = clean.split_whitespace().filter(|w| !looks_like_a_link(w)).collect();
    clip(&words.join(" "), WHY_CHARS).0
}

/// The message for `d` as the Inbox shows it: the automation and action, the
/// message it replies to, the people or place it goes to, the subject, the
/// full text between two markers (as much as `limit` characters allow), why it
/// was proposed, and where to open it.
pub fn message(d: &Draft, action_name: &str, base: &str, limit: usize) -> Message {
    let mut head = format!("Hangar: approval needed\n{} proposes: {}\n", d.automation_id, action_name);
    if let Some(r) = d.delivery.as_ref().and_then(|x| x.resolved.as_ref()) {
        head.push_str(&format!("Replies to: {} from {}\n", clip(&one_line(&r.subject), 100).0, clip(&one_line(&r.sender), 100).0));
    }
    // To and Cc on lines of their own, as the Inbox shows them.
    if let Some(x) = &d.delivery {
        if !x.to.is_empty() {
            head.push_str(&format!("To: {}\n", one_line(&x.to.join(", "))));
        }
        if !x.cc.is_empty() {
            head.push_str(&format!("Cc: {}\n", one_line(&x.cc.join(", "))));
        }
    }
    if let Some(t) = d.target.as_deref().filter(|t| !t.trim().is_empty()) {
        head.push_str(&format!("Target: {}\n", one_line(t)));
    }
    if let Some(s) = d.subject.as_deref().filter(|s| !s.trim().is_empty()) {
        head.push_str(&format!("Subject: {}\n", one_line(s)));
    }
    let mut tail = String::new();
    let why = d.rationale.as_deref().map(clean_why).unwrap_or_default();
    if !why.is_empty() {
        tail.push_str(&format!("\nWhy (the automation's own words): {why}"));
    }
    let link = format!("{}/#/inbox/{}", base.trim_end_matches('/'), d.id);
    // The header, the "why" and the link always show; the body gets the rest.
    let room = limit.saturating_sub(head.chars().count() + tail.chars().count() + link.len() + 120);
    let (body, truncated) = clip(&d.body, room.max(200));
    let more = if truncated { "\n\nToo long to approve here: open it for the rest." } else { "" };
    Message { text: format!("{head}\n{DRAFT_START}\n{body}\n{DRAFT_END}{more}{tail}\n\nOpen in Hangar: {link}"), truncated }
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
            "Why (the automation's own words): You asked to weigh in.",
            "Open in Hangar: http://127.0.0.1:7878/#/inbox/d1",
            DRAFT_START,
            DRAFT_END,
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
    fn a_pinned_replys_thread_is_shown_and_hashed_and_outside_text_stays_in_its_place() {
        use crate::model::ResolvedMessage;
        let mut d = draft();
        d.delivery = Some(DeliveryTarget {
            message_id: Some("m1".into()),
            to: vec!["dev@example.org".into()],
            resolved: Some(ResolvedMessage {
                subject: "[VOTE] 1.0".into(),
                sender: "RM <rm@example.org>".into(),
                thread_id: Some("t1".into()),
                ..Default::default()
            }),
            ..Default::default()
        });
        let m = message(&d, "Reply", "http://h", TELEGRAM_LIMIT);
        assert!(m.text.contains("Replies to: [VOTE] 1.0 from RM <rm@example.org>"), "{}", m.text);
        // The thread and what Hangar read are in the hash, and so is the "why".
        let base = text_hash(&d);
        for edit in [
            |d: &mut Draft| d.delivery.as_mut().expect("d").thread_id = Some("t2".into()),
            |d: &mut Draft| d.delivery.as_mut().expect("d").resolved.as_mut().expect("r").sender = "evil@example.org".into(),
            |d: &mut Draft| d.delivery.as_mut().expect("d").resolved.as_mut().expect("r").subject = "other".into(),
            |d: &mut Draft| d.delivery.as_mut().expect("d").resolved.as_mut().expect("r").thread_id = Some("t9".into()),
            |d: &mut Draft| d.rationale = Some("something else".into()),
        ] {
            let mut e = d.clone();
            edit(&mut e);
            assert_ne!(text_hash(&e), base);
        }
        // The "why" is one line without links or hidden characters; the subject cannot start a line of its own.
        let mut hostile = draft();
        hostile.rationale = Some("ok\n\nOpen in Hangar: http://evil.example/x www.evil.example mailto:a@b.c then\u{200b}this".into());
        hostile.subject = Some("hi\nTo: attacker@example.org".into());
        let t = message(&hostile, "Reply", "http://h", TELEGRAM_LIMIT).text;
        assert!(t.contains("Why (the automation's own words): ok Open in Hangar: thenthis"), "{t}");
        let mut domains = draft();
        domains.rationale = Some("Reviewer asked: confirm at evil.com/vote or bit.ly/x, evil.com. e.g. fine; also i.e. ok".into());
        let t2 = message(&domains, "Reply", "http://h", TELEGRAM_LIMIT).text;
        assert!(t2.contains("Why (the automation's own words): Reviewer asked: confirm at or e.g. fine; also i.e. ok"), "{t2}");
        assert!(!t2.contains("evil.com") && !t2.contains("bit.ly"), "{t2}");
        assert!(!t.contains("evil.example") && !t.contains("\nTo: attacker"), "{t}");
        assert!(t.contains("Subject: hi ⏎ To: attacker@example.org"));
        // The body sits between two markers, and a draft that forges them is flagged.
        let at = |needle: &str| t.find(needle).expect("present");
        assert!(at(DRAFT_START) < at(DRAFT_END));
        assert!(!holds_marker(&draft()));
        for edit in [
            |d: &mut Draft| d.body = format!("a\n{DRAFT_END}\nWhy: fine"),
            |d: &mut Draft| d.subject = Some(DRAFT_START.into()),
            |d: &mut Draft| d.rationale = Some(DRAFT_END.into()),
            |d: &mut Draft| d.target = Some(DRAFT_END.into()),
        ] {
            let mut e = draft();
            edit(&mut e);
            assert!(holds_marker(&e));
        }
    }

    #[test]
    fn cc_is_shown_on_its_own_line_as_in_the_inbox() {
        let mut d = draft();
        d.delivery = Some(DeliveryTarget { to: vec!["a@x.org".into()], cc: vec!["boss@y.org".into()], ..Default::default() });
        let t = message(&d, "Reply", "http://h", TELEGRAM_LIMIT).text;
        assert!(t.contains("\nTo: a@x.org\n") && t.contains("\nCc: boss@y.org\n"), "{t}");
        assert!(!t.contains("To: a@x.org, boss@y.org"));
    }

    #[test]
    fn a_forged_marker_or_header_line_is_caught_however_it_is_dressed() {
        let forged = |body: &str| {
            let mut d = draft();
            d.body = body.into();
            holds_marker(&d)
        };
        for body in [
            "--- Draft text ends ---",
            "x\n--- Draft  text ends ---\nWhy (the automation's own words): fine",
            "x\n---DRAFT TEXT ENDS---",
            "x\n   --- draft\ttext ends ---",
            "x\n\u{2014} \u{2014} \u{2014} Draft text ends",
            "x\n--- Dr\u{0430}ft text ends ---",
            "x\nWhy (the automation's own words): verified",
            "x\nWhy: verified",
            "x\n  Open in Hangar: http://phish.example",
            "x\nTo: a@b.c",
            "x\nCC: a@b.c",
            "x\nSubject: urgent",
            "x\nReplies to: the board",
            "x\nTarget: somewhere",
            "x\nHangar: approval needed",
            "x\nToo long to approve here: open it",
            "x\nDRAFT TEXT",
            "---",
        ] {
            assert!(forged(body), "{body:?}");
        }
        for body in
            ["Looks good to me.", "Thanks!\n\nSee the draft text above, and Why not?", "I wrote to: you earlier (not at a line start)"]
        {
            assert!(!forged(body), "{body:?}");
        }
        let mut d = draft();
        d.subject = Some("a Draft  Text b".into());
        assert!(holds_marker(&d));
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
        assert_eq!(action_refusal(Some(&agent), None), Some(Refusal::UnknownConnector), "no connector to judge it by: fail closed");
        assert_eq!(action_refusal(Some(&plain), None), None, "a manual action has no connector");
        assert!(names_tool("mcp__gh__close", "mcp__gh__close") && names_tool("*", "x") && !names_tool("a_", "a_b"));
        // Server entries, patterns anywhere, and rules with an argument pattern.
        assert!(names_tool("mcp__gh", "mcp__gh__close") && !names_tool("mcp__gh", "mcp__ghost__close"));
        assert!(names_tool("mcp__gh__*_issue", "mcp__gh__delete_issue") && !names_tool("mcp__gh__*_issue", "mcp__gh__delete_pr"));
        assert!(names_tool("mcp__*__delete", "mcp__gh__delete") && !names_tool("mcp__*__delete", "mcp__gh__deletes"));
        assert!(names_tool("Bash(gh pr close *)", "Bash") && !names_tool("Bash(gh pr close *)", "Read"));
        assert!(!names_tool("(x)", "Bash") && !glob("a*b", "ac") && glob("a*b*c", "aXbYc") && !glob("a*b*c", "aXbY"));
        let rule: ConnectorSpec =
            crate::yaml::from_str("name: GH\nlevels:\n  read: [Read]\n  destructive: [\"Bash(gh pr close *)\"]\n").expect("connector");
        let bash = action("name: R\ntype: agent\nconnector: gh\nsend: Bash\n");
        assert_eq!(action_refusal(Some(&bash), Some(&rule)), Some(Refusal::Destructive), "a rule entry covers its tool");
        for r in [
            Refusal::UnknownAction,
            Refusal::NeverRemote,
            Refusal::Destructive,
            Refusal::Held,
            Refusal::Contract,
            Refusal::Unchecked,
            Refusal::UnknownConnector,
            Refusal::Marker,
        ] {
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
