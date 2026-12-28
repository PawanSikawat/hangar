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
/// The most characters of a recipient line (To, Cc) and of a target or subject line a chat message keeps when the head
/// would not leave room for the text, and the least room the text itself is given otherwise.
const HEAD_RECIPIENT_CHARS: usize = 400;
const HEAD_LINE_CHARS: usize = 200;
const MIN_BODY_CHARS: usize = 200;

str_enum! {
    /// What a button decides. Edit is not offered here: Open goes to the Inbox.
    pub enum Verb {
        Approve => "approve",
        Reject => "reject",
        /// Stop a countdown (#75): the draft waits for the owner. Only offered with a countdown, and decides nothing.
        Stop => "stop",
    }
}

str_enum! {
    /// Where a decision was made: the Inbox, a chat, or nowhere: a countdown nobody stopped (#75).
    pub enum Via {
        Inbox => "inbox",
        Telegram => "telegram",
        Slack => "slack",
        Countdown => "countdown",
        Desktop => "desktop",
    }
}

impl Via {
    /// The chat a channel is, or `None` for a channel that cannot decide.
    pub fn of(channel: ChannelKind) -> Option<Via> {
        match channel {
            ChannelKind::Telegram => Some(Via::Telegram),
            ChannelKind::Slack => Some(Via::Slack),
            ChannelKind::Desktop => Some(Via::Desktop),
            _ => None,
        }
    }

    /// In words, for a sentence.
    pub fn label(self) -> &'static str {
        match self {
            Via::Inbox => "the Inbox",
            Via::Telegram => "Telegram",
            Via::Slack => "Slack",
            Via::Countdown => "the countdown",
            Via::Desktop => "the notification",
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
    /// It changes a page that exists: a diff is decided on its own page, never in a chat.
    PageChange,
    /// Its page is published and the connector cannot delete it again.
    NoUndo,
    /// Its action's connector is not in `connectors.yaml`: whether its tools are
    /// destructive cannot be told, so it fails closed.
    UnknownConnector,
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
            Refusal::PageChange => "it changes a page that exists: its diff is decided on its own page.",
            Refusal::NoUndo => "its action publishes a page that the connector cannot take back.",
            Refusal::UnknownConnector => "its action's connector is not in connectors.yaml, so its tools cannot be judged.",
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
pub(crate) fn names_tool(entry: &str, tool: &str) -> bool {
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

/// Every line of the draft's text starts with this in the chat message, so no
/// line of it can ever pass for one of Hangar's own (the header above it, the
/// markers around it, the "why" and the link below it), whatever characters it is
/// written with. This, not looking for forgeries, is the guarantee.
pub const QUOTE: &str = "┃ ";

/// `text` with every way a line can end written as `\n` (`\r\n` is one break, not two).
fn unified_breaks(text: &str) -> String {
    text.replace("\r\n", "\n").replace(['\r', '\u{85}', '\u{2028}', '\u{2029}', '\u{b}', '\u{c}'], "\n")
}

/// How many lines `text` has once shown, counted the way [`quoted`] breaks them.
fn line_count(text: &str) -> usize {
    unified_breaks(text).split('\n').count()
}

/// `text` with [`QUOTE`] before every line, whichever way its lines end.
pub fn quoted(text: &str) -> String {
    unified_breaks(text).split('\n').map(|l| format!("{QUOTE}{l}").trim_end().to_string()).collect::<Vec<_>>().join("\n")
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
    if matches!(a.kind, ActionKind::Agent { .. } | ActionKind::Page { .. }) && connector.is_none() {
        return Some(Refusal::UnknownConnector);
    }
    if crate::batch::send_is_irreversible(a, connector) && matches!(a.kind, ActionKind::Page { .. }) {
        return Some(Refusal::NoUndo);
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

/// [`action_refusal`] for what one draft does: a change to a page that exists is never offered in a chat.
pub fn draft_refusal(d: &crate::model::Draft) -> Option<Refusal> {
    d.page.as_ref().is_some_and(|p| p.mode.changes_existing()).then_some(Refusal::PageChange)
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
    let v = match verb {
        Verb::Approve => "a",
        Verb::Reject => "r",
        Verb::Stop => "s",
    };
    format!("{v}.{token}")
}

/// The inverse of [`callback_data`]. The verb is only a hint for the button's
/// label: the decision is the one the token was made for.
pub fn parse_callback(data: &str) -> Option<(Verb, &str)> {
    let (v, token) = data.split_once('.')?;
    let ok = (16..=64).contains(&token.len()) && token.chars().all(|c| c.is_ascii_hexdigit());
    let verb = match v {
        "a" => Verb::Approve,
        "r" => Verb::Reject,
        "s" => Verb::Stop,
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
    crate::kindex::strip_hidden(s).replace("\r\n", " ⏎ ").replace(['\n', '\r', '\u{85}', '\u{b}', '\u{c}'], " ⏎ ")
}

/// Every character that is, or reads as, a full stop: the ASCII one, the
/// fullwidth, ideographic, halfwidth, one-dot-leader, small, Arabic, Armenian and
/// Syriac ones.
fn is_dot(c: char) -> bool {
    matches!(
        c,
        '.' | '\u{FF0E}'
            | '\u{3002}'
            | '\u{FF61}'
            | '\u{2024}'
            | '\u{FE52}'
            | '\u{FE12}'
            | '\u{06D4}'
            | '\u{0589}'
            | '\u{0701}'
            | '\u{0702}'
    )
}

/// An `@`, or a look-alike of it.
fn is_at(c: char) -> bool {
    matches!(c, '@' | '\u{FF20}' | '\u{FE6B}')
}

/// Format characters (zero-width joiners and the like) a person cannot see, which
/// could split a domain without showing it.
fn is_format(c: char) -> bool {
    matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{E0000}'..='\u{E007F}')
}

/// Punctuation that may follow a full stop that ends a sentence.
fn is_closing(c: char) -> bool {
    matches!(c, ')' | ']' | '}' | '"' | '\'' | '>' | ',' | ';' | ':' | '!' | '?' | '\u{2026}' | '\u{201D}' | '\u{2019}')
}

/// A word of the "why" written so that nothing in it can become a link, whatever
/// a chat app's own rules are:
/// - every dot-like character ([`is_dot`]) that is not at the end of the word (all that
///   follows it is dots and closing punctuation) is written `[.]`, whatever its neighbours
///   are (so `evil.com`, `evil．com`, `café.com` and `evil.́com` are all `…[.]…`);
/// - an `@` or a look-alike of it is written `[at]`, and `://` is written `[://]`;
/// - an ASCII dot between two ASCII digits is left as it is (`$3.50`, `0.5%`, `v2.1`, `2.1.3`: a
///   host cannot end in an all-digit label), except in a run of digits with three or more such
///   dots, which may be a dotted-quad address (`1.2.3.4` is written `1[.]2[.]3[.]4`; so is any
///   number with three or more such dots, `1.800.555.1234`). Dotless or shortened addresses
///   (`2130706433`, `127.1`) are left as plain numbers.
fn defang(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    // The dots of every run `digits.digits.digits.digits…` with three or more dots.
    let mut address_dot = vec![false; chars.len()];
    let mut at = 0;
    while at < chars.len() {
        if !chars[at].is_ascii_digit() {
            at += 1;
            continue;
        }
        let mut dots = vec![];
        loop {
            while at < chars.len() && chars[at].is_ascii_digit() {
                at += 1;
            }
            if chars.get(at) == Some(&'.') && chars.get(at + 1).is_some_and(char::is_ascii_digit) {
                dots.push(at);
                at += 1;
            } else {
                break;
            }
        }
        if dots.len() >= 3 {
            for d in dots {
                address_dot[d] = true;
            }
        }
    }
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == ':' && chars.get(i + 1) == Some(&'/') && chars.get(i + 2) == Some(&'/') {
            out.push_str("[://]");
            i += 3;
            continue;
        }
        let between_digits = c == '.' && i > 0 && chars[i - 1].is_ascii_digit() && chars.get(i + 1).is_some_and(char::is_ascii_digit);
        if between_digits && !address_dot[i] {
            out.push(c);
        } else if is_at(c) {
            out.push_str("[at]");
        } else if is_dot(c) && !chars[i + 1..].iter().all(|n| is_dot(*n) || is_closing(*n)) {
            out.push_str("[.]");
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

/// Agent-written text as a chat shows it, line breaks and spacing kept: every word defanged ([`defang`]) so no
/// chat app can make a link or an address of it. The Inbox has the exact text.
pub fn defanged(s: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for c in s.chars() {
        if c.is_whitespace() {
            out.push_str(&defang(&word));
            word.clear();
            out.push(c);
        } else {
            word.push(c);
        }
    }
    out.push_str(&defang(&word));
    out
}

/// [`one_line`], defanged: a line of outside text a chat shows (a subject, a recipient, a target).
fn shown_line(s: &str) -> String {
    defanged(&one_line(s))
}

/// The agent's "why" as the chat shows it: one line, hidden and format characters
/// gone, and every word defanged ([`defang`]) so no link can be made of it (it is
/// the one part nobody checks against a contract).
pub(crate) fn clean_why(s: &str) -> String {
    let clean: String = crate::kindex::strip_hidden(s).chars().filter(|c| !is_format(*c)).collect();
    let words: Vec<String> = clean.split_whitespace().map(defang).collect();
    clip(&words.join(" "), WHY_CHARS).0
}

/// The message for `d` as the Inbox shows it: the automation and action, the
/// message it replies to, the people or place it goes to, the subject, the
/// full text between two markers (as much as `limit` characters allow), why it
/// was proposed, and where to open it.
pub fn message(d: &Draft, action_name: &str, base: &str, limit: usize) -> Message {
    message_with(d, action_name, base, limit, None)
}

/// What a chat message says about a countdown (#75).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountdownNote<'a> {
    /// Not started: it goes this long (the delay, in words) after the message reaches the owner.
    After(&'a str),
    /// Counting (or paused): it goes in about this long (what is left, in words) unless stopped. For a message that
    /// replaces one whose Stop was about to run out, where the full delay would promise more time than there is.
    In(&'a str),
    /// Paused (quiet hours, away time, everything paused): it does not count now. `left` is how long it goes after it
    /// counts again, and `resumes_in` how far off that is, in words (`9 h`, `3 days`), when known. Relative, because the
    /// message is read on a phone, in another zone and perhaps days from now: a clock time without a date would mislead.
    Paused { left: &'a str, resumes_in: Option<&'a str> },
    /// It was paused for want of a Stop, and this message is its Stop: it counts again from now, and goes about `left`
    /// after this message unless stopped.
    NoStop(&'a str),
    /// It was paused for want of a Stop because the connection that reads this chat is down: a Stop pressed here would not
    /// be read, and it counts again (about `left` after that) once the connection is back or the draft is opened in Hangar.
    ConnectionDown(&'a str),
}

/// [`message`] for a draft with a countdown (#75): the message says what silence does, so the one who reads it knows.
pub fn message_with(d: &Draft, action_name: &str, base: &str, limit: usize, countdown: Option<CountdownNote<'_>>) -> Message {
    build_message(d, action_name, base, limit, countdown, true)
}

/// [`message_with`]; `hard` when `limit` is a cap the chat enforces (a desktop notice has none: a crowded head there only
/// makes it not approvable, see [`notice`]).
fn build_message(d: &Draft, action_name: &str, base: &str, limit: usize, countdown: Option<CountdownNote<'_>>, hard: bool) -> Message {
    // The head, whole when it leaves room for the rest; otherwise its recipient, target and subject lines are cut (and
    // the draft is then not approvable here, since the owner has not seen what they say) so the text fits the chat.
    let head_with = |cap: bool| {
        let line = |label: &str, text: &str, max: usize| {
            let shown = shown_line(text);
            let (shown, cut) = if cap { clip(&shown, max) } else { (shown, false) };
            (format!("{label}: {shown}\n"), cut)
        };
        let mut head = format!("Hangar: approval needed\n{} proposes: {}\n", d.automation_id, action_name);
        let mut cut = false;
        let mut add = |(text, was_cut): (String, bool)| {
            head.push_str(&text);
            cut |= was_cut;
        };
        if let Some(r) = d.delivery.as_ref().and_then(|x| x.resolved.as_ref()) {
            add((format!("Replies to: {} from {}\n", clip(&shown_line(&r.subject), 100).0, clip(&shown_line(&r.sender), 100).0), false));
        }
        // To and Cc on lines of their own, as the Inbox shows them.
        if let Some(x) = &d.delivery {
            if !x.to.is_empty() {
                add(line("To", &x.to.join(", "), HEAD_RECIPIENT_CHARS));
            }
            if !x.cc.is_empty() {
                add(line("Cc", &x.cc.join(", "), HEAD_RECIPIENT_CHARS));
            }
        }
        if let Some(t) = d.target.as_deref().filter(|t| !t.trim().is_empty()) {
            add(line("Target", t, HEAD_LINE_CHARS));
        }
        if let Some(s) = d.subject.as_deref().filter(|s| !s.trim().is_empty()) {
            add(line("Subject", s, HEAD_LINE_CHARS));
        }
        (head, cut)
    };
    let mut tail = String::new();
    let why = d.rationale.as_deref().map(clean_why).unwrap_or_default();
    if !why.is_empty() {
        tail.push_str(&format!("\nWhy (the automation's own words): {why}"));
    }
    let link = format!("{}/#/inbox/{}", base.trim_end_matches('/'), d.id);
    // The header, the "why" and the link always show; the body gets the rest.
    let note = countdown.map_or_else(String::new, |n| match n {
        CountdownNote::After(delay) => format!(
            "\n\nSend unless you stop it: if nobody stops it, this goes {delay} after this message reaches you. Press Stop to keep it waiting."
        ),
        CountdownNote::NoStop(left) => format!(
            "\n\nSend unless you stop it: it was paused because its Stop had run out. This message is its Stop, so it counts again from now and goes about {left} after this message unless you stop it. Press Stop to keep it waiting."
        ),
        CountdownNote::ConnectionDown(left) => format!(
            "\n\nSend unless you stop it: it is paused because Hangar's connection to this chat is down, so a Stop pressed here would not be read. It counts again once the connection is back, and then goes about {left} later unless you stop it, or when you open it in Hangar. Nothing is sent meanwhile."
        ),
        CountdownNote::Paused { left, resumes_in } => {
            let when = resumes_in.map_or_else(String::new, |t| format!(" (it resumes in about {t})"));
            format!(
                "\n\nSend unless you stop it: it is paused{when}; once it counts again it goes about {left} later unless you stop it. Press Stop to keep it waiting."
            )
        }
        CountdownNote::In(left) => {
            format!("\n\nSend unless you stop it: it is counting, and goes in about {left} unless you stop it. Press Stop to keep it waiting.")
        }
    });
    let rest = tail.chars().count() + note.chars().count() + link.len() + 120;
    let (mut head, mut head_cut) = head_with(false);
    if hard && head.chars().count() + rest + MIN_BODY_CHARS > limit {
        (head, head_cut) = head_with(true);
    }
    let room = limit.saturating_sub(head.chars().count() + rest);
    let (body, body_cut) = clip(&quoted(&defanged(&d.body)), if head_cut { room } else { room.max(MIN_BODY_CHARS) });
    let truncated = body_cut || head_cut;
    let more = if truncated { "\n\nToo long to approve here: open it for the rest." } else { "" };
    Message { text: format!("{head}\n{DRAFT_START}\n{body}\n{DRAFT_END}{more}{tail}{note}\n\nOpen in Hangar: {link}"), truncated }
}

/// The most characters a desktop notification carries. Servers show a notification as they like and
/// may cut it, so this is well under what the chats take; past it Approve is not offered.
pub const DESKTOP_LIMIT: usize = 1000;

/// Approve is offered only for a draft text a banner can show whole: at most this many characters and lines. The
/// notification server is sent all of it, but daemons clip what they show; a longer draft gets Reject and Open.
pub const DESKTOP_TEXT_CHARS: usize = 400;
pub const DESKTOP_TEXT_LINES: usize = 8;

/// ...and the whole text Hangar sends (the head with its recipients, subject and target, the quoted body, the
/// "why"; the footer link aside) must fit these too, or a daemon that clips would cut it before the body. Sized so a
/// normal draft at the body limits above fits, and one with a long head (many recipients) does not.
pub const DESKTOP_APPROVE_CHARS: usize = 900;
pub const DESKTOP_APPROVE_LINES: usize = 20;

/// A desktop notification for a draft (#72): the chat message's text, split into a summary line and a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub summary: String,
    pub body: String,
    /// Everything the owner decides on is in the notification, exactly: the draft's text fits, and none
    /// of it had to be changed to be shown (no hidden or control character was dropped). Approve is
    /// offered only then; Reject and Open always.
    pub approvable: bool,
}

/// The notification for `d`: the message the chats show ([`message`], with [`DESKTOP_LIMIT`]), its first
/// line as the summary and the rest as the body. A body that needs a character dropped to be shown as
/// plain text is not the text the owner would decide on, so it cannot be approved there.
pub fn notice(d: &Draft, action_name: &str, base: &str) -> Notice {
    let m = build_message(d, action_name, base, DESKTOP_LIMIT, None, false);
    let (summary, rest) = m.text.split_once('\n').unwrap_or((m.text.as_str(), ""));
    let mut body = crate::kindex::strip_hidden(rest);
    let short = d.body.chars().count() <= DESKTOP_TEXT_CHARS && line_count(&d.body) <= DESKTOP_TEXT_LINES;
    // Everything but the footer link: what a banner would have to show before the body is in view.
    let sent = m.text.rfind("\n\nOpen in Hangar: ").map_or(m.text.as_str(), |i| &m.text[..i]);
    let whole = sent.chars().count() <= DESKTOP_APPROVE_CHARS && line_count(sent) <= DESKTOP_APPROVE_LINES;
    let approvable = !m.truncated && body == rest && short && whole;
    // As the chats say it: the notification carries the text, and the way to the rest is the Inbox.
    if !(short && whole) && !m.truncated {
        body.push_str("\n\nToo long to approve here: open it in Hangar.");
    }
    Notice { summary: summary.to_string(), body, approvable }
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
            page: None,
        }
    }

    fn action(yaml: &str) -> ActionSpec {
        crate::yaml::from_str(yaml).expect("action")
    }

    #[test]
    fn a_notification_carries_the_chats_text_and_approves_only_what_fits_exactly() {
        let d = draft();
        let n = notice(&d, "Reply on the list", "http://127.0.0.1:7878/");
        assert_eq!(n.summary, "Hangar: approval needed");
        assert!(
            n.approvable && n.body.contains("┃ Looks good to me.") && n.body.contains("Open in Hangar: http://127.0.0.1:7878/#/inbox/d1")
        );
        assert!(n.body.contains(DRAFT_START) && n.body.contains(DRAFT_END) && !n.body.contains("approval needed"));
        // The whole message, as the chat shows it, less its first line.
        let m = message(&d, "Reply on the list", "http://127.0.0.1:7878/", DESKTOP_LIMIT);
        assert_eq!(format!("{}\n{}", n.summary, n.body), m.text);
        // Too long: the message says so, and Approve is not offered.
        let mut long = draft();
        long.body = "x".repeat(DESKTOP_LIMIT);
        let n = notice(&long, "Reply", "http://h");
        assert!(!n.approvable && n.body.contains("Too long to approve here"));
        // A text a banner can show whole is approvable; one over the limit (characters or lines) is not, and says where to go.
        let mut edge = draft();
        edge.body = "x".repeat(DESKTOP_TEXT_CHARS);
        assert!(notice(&edge, "Reply", "http://h").approvable, "exactly the limit fits");
        edge.body = "x".repeat(DESKTOP_TEXT_CHARS + 1);
        let n = notice(&edge, "Reply", "http://h");
        assert!(!n.approvable && n.body.ends_with("Too long to approve here: open it in Hangar."), "{}", n.body);
        edge.body = ["a"; DESKTOP_TEXT_LINES].join("\n");
        assert!(notice(&edge, "Reply", "http://h").approvable, "eight lines fit");
        edge.body = ["a"; DESKTOP_TEXT_LINES + 1].join("\n");
        assert!(!notice(&edge, "Reply", "http://h").approvable, "nine lines do not");
        // \r\n is one break: eight CRLF lines are eight lines, nine are nine (the same count the quoting uses).
        edge.body = ["a"; DESKTOP_TEXT_LINES].join("\r\n");
        assert!(notice(&edge, "Reply", "http://h").approvable, "eight CRLF lines fit");
        edge.body = ["a"; DESKTOP_TEXT_LINES + 1].join("\r\n");
        assert!(!notice(&edge, "Reply", "http://h").approvable, "nine CRLF lines do not");
        edge.body = "a\u{2028}b\rc".into();
        assert!(notice(&edge, "Reply", "http://h").approvable && line_count(&edge.body) == 3);
        // A normal draft with its body at the body limits is approvable: the whole text fits the banner too.
        let mut full = draft();
        full.body = "x".repeat(DESKTOP_TEXT_CHARS);
        assert!(notice(&full, "Reply on the list", "http://127.0.0.1:7878").approvable, "400 characters, normal head");
        full.body = ["a line of the draft, fairly long, say fifty."; DESKTOP_TEXT_LINES].join("\n");
        let n = notice(&full, "Reply on the list", "http://127.0.0.1:7878");
        assert!(n.approvable, "8 lines, normal head: {}", n.body);
        // The head is not clipped (50 recipients, a long subject), so a banner would cut it before the body: no Approve,
        // even for a short body, and the hint says where to go.
        let mut crowded = draft();
        crowded.delivery = Some(DeliveryTarget { to: (0..50).map(|i| format!("person{i}@example.org")).collect(), ..Default::default() });
        crowded.subject = Some("s".repeat(300));
        let n = notice(&crowded, "Reply", "http://h");
        assert!(!n.approvable && n.body.ends_with("Too long to approve here: open it in Hangar."), "{}", n.body);
        assert!(n.body.contains("Looks good to me."), "the text is still sent in full");
        // A long Cc list is one line: a crowded head runs into the characters, not the lines. (The lines cannot pass the
        // limit today, the most a message can have is exactly 20, so the line count is a backstop this does not exercise.)
        let mut tall = draft();
        tall.rationale = Some("why".into());
        tall.delivery = Some(DeliveryTarget {
            to: vec!["a@example.org".into()],
            cc: (0..30).map(|i| format!("c{i}@x.org")).collect(),
            ..Default::default()
        });
        assert!(notice(&tall, "Reply", "http://h").approvable, "one line of Cc is one line");
        // A hidden character would have to be dropped to show it: not the text decided on.
        let mut hidden = draft();
        hidden.body = "pay\u{202e}now\u{0}!".into();
        let n = notice(&hidden, "Reply", "http://h");
        assert!(!n.approvable && !n.body.contains('\u{202e}') && !n.body.contains('\u{0}'));
    }

    #[test]
    fn the_desktop_is_a_way_to_decide_and_a_channel_that_is_never_a_target() {
        assert_eq!(Via::of(ChannelKind::Desktop), Some(Via::Desktop));
        assert_eq!(Via::Desktop.label(), "the notification");
        assert!(ChannelKind::targets().all(|k| k != ChannelKind::Desktop) && ChannelKind::targets().count() == 4);
        assert_eq!("desktop".parse::<Via>().ok(), Some(Via::Desktop));
    }

    #[test]
    fn tokens_are_hashed_and_callbacks_round_trip() {
        let t = "0123456789abcdef0123456789abcdef";
        let (a, b) = (new_token(), new_token());
        assert!(a != b && a.len() == 32 && parse_callback(&callback_data(Verb::Approve, &a)).is_some());
        assert_eq!(token_key(t).len(), 64);
        assert_ne!(token_key(t), t);
        for v in [Verb::Approve, Verb::Reject, Verb::Stop] {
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
            "To: dev[at]example[.]org",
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
    fn links_and_addresses_the_agent_wrote_cannot_become_links_in_a_chat_message() {
        use crate::model::ResolvedMessage;
        let mut d = draft();
        d.body = "see https://evil.example/c?d=QUJD and mail a@evil.example\nnext line www.evil.example, v2.1 costs $3.50.".into();
        d.subject = Some("Re: https://evil.example/s".into());
        d.target = Some("https://evil.example/t".into());
        d.delivery = Some(DeliveryTarget {
            to: vec!["to@evil.example".into()],
            cc: vec!["cc@evil.example".into()],
            resolved: Some(ResolvedMessage {
                subject: "https://evil.example/r".into(),
                sender: "s@evil.example".into(),
                ..Default::default()
            }),
            ..Default::default()
        });
        for m in [message(&d, "Reply", "http://127.0.0.1:7878", TELEGRAM_LIMIT), message(&d, "Reply", "http://127.0.0.1:7878", SLACK_LIMIT)]
        {
            let own = m.text.replace("Open in Hangar: http://127.0.0.1:7878/#/inbox/d1", "").replace("[://]", "").replace("[at]", "");
            assert!(!own.contains("://") && !own.contains('@'), "{own}");
            assert!(!own.contains("evil.example") && own.contains("evil[.]example"), "{own}");
            // Lines, quotes and plain numbers stay as they were.
            assert!(own.contains("┃ next line www[.]evil[.]example, v2.1 costs $3.50."), "{own}");
            assert!(m.text.contains("a[at]evil[.]example") && m.text.contains("https[://]evil[.]example/c?d=QUJD"), "{own}");
        }
        let n = notice(&d, "Reply", "http://127.0.0.1:7878");
        assert!(!n.body.contains("evil.example"), "{}", n.body);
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
        assert!(m.text.contains("Replies to: [VOTE] 1.0 from RM <rm[at]example[.]org>"), "{}", m.text);
        // The thread and what Hangar read are in the hash, and so is the "why".
        let base = crate::seen::draft(&d, &Default::default());
        for edit in [
            |d: &mut Draft| d.delivery.as_mut().expect("d").thread_id = Some("t2".into()),
            |d: &mut Draft| d.delivery.as_mut().expect("d").resolved.as_mut().expect("r").sender = "evil@example.org".into(),
            |d: &mut Draft| d.delivery.as_mut().expect("d").resolved.as_mut().expect("r").subject = "other".into(),
            |d: &mut Draft| d.delivery.as_mut().expect("d").resolved.as_mut().expect("r").thread_id = Some("t9".into()),
            |d: &mut Draft| d.rationale = Some("something else".into()),
        ] {
            let mut e = d.clone();
            edit(&mut e);
            assert_ne!(crate::seen::draft(&e, &Default::default()), base);
        }
        // The "why" is one line without links or hidden characters; the subject cannot start a line of its own.
        let mut hostile = draft();
        hostile.rationale = Some("ok\n\nOpen in Hangar: http://evil.example/x www.evil.example mailto:a@b.c then\u{200b}this".into());
        hostile.subject = Some("hi\nTo: attacker@example.org".into());
        let t = message(&hostile, "Reply", "http://h", TELEGRAM_LIMIT).text;
        assert!(
            t.contains("Why (the automation's own words): ok Open in Hangar: http[://]evil[.]example/x www[.]evil[.]example mailto:a[at]b[.]c thenthis\n"),
            "{t}"
        );
        // Nothing in the "why" can become a link, in whichever way it is written: each word, exactly.
        for (form, expected) in [
            ("see,evil.com", "see,evil[.]com"),
            ("\u{2014}evil.com", "\u{2014}evil[.]com"),
            ("*evil.com*", "*evil[.]com*"),
            ("_evil.com_", "_evil[.]com_"),
            ("x:evil.dk", "x:evil[.]dk"),
            ("(evil.dk)", "(evil[.]dk)"),
            ("evil.sh", "evil[.]sh"),
            ("evil.zip", "evil[.]zip"),
            ("evil.nl", "evil[.]nl"),
            ("user@evil.com", "user[at]evil[.]com"),
            ("@evil", "[at]evil"),
            ("https://evil.com/x", "https[://]evil[.]com/x"),
            ("evil.com/vote", "evil[.]com/vote"),
            ("bit.ly/x", "bit[.]ly/x"),
            ("a.b", "a[.]b"),
            ("e.g.", "e[.]g."),
            // Look-alike full stops and at signs, joiners, accents, non-ASCII letters.
            ("evil\u{ff0e}com", "evil[.]com"),
            ("evil\u{3002}com", "evil[.]com"),
            ("evil\u{ff61}com", "evil[.]com"),
            ("evil\u{2024}com", "evil[.]com"),
            ("evil\u{fe52}com", "evil[.]com"),
            ("evil\u{200c}.com", "evil[.]com"),
            ("evil.\u{200d}com", "evil[.]com"),
            ("caf\u{e9}.com", "caf\u{e9}[.]com"),
            ("evil.\u{301}com", "evil[.]\u{301}com"),
            ("evil\u{ff20}evil.com", "evil[at]evil[.]com"),
            ("evil\u{fe6b}x", "evil[at]x"),
            ("evil\u{200b}.com", "evil[.]com"),
            // What is not a link is left alone: numbers, the end of a sentence, an ellipsis.
            ("2.1.3", "2.1.3"),
            ("1.2.3.4", "1[.]2[.]3[.]4"),
            ("203.0.113.7", "203[.]0[.]113[.]7"),
            ("ip:10.0.0.1)", "ip:10[.]0[.]0[.]1)"),
            ("$3.50", "$3.50"),
            ("0.5%", "0.5%"),
            ("v2.1", "v2.1"),
            ("1,000.50", "1,000.50"),
            ("5551234567", "5551234567"),
            ("1.800.555.1234", "1[.]800[.]555[.]1234"),
            ("10.2.1.4", "10[.]2[.]1[.]4"),
            ("v2.1.3.", "v2.1.3."),
            ("1\u{ff0e}2\u{ff0e}3", "1[.]2[.]3"),
            ("Done.", "Done."),
            ("(Done.)", "(Done.)"),
            ("wait...", "wait..."),
            ("Done\u{3002}", "Done\u{3002}"),
        ] {
            let mut d = draft();
            d.rationale = Some(format!("Reviewer asked: {form} please"));
            let t = message(&d, "Reply", "http://h", TELEGRAM_LIMIT).text;
            let why = t.lines().find(|l| l.starts_with("Why (")).expect("why line");
            assert_eq!(why, format!("Why (the automation's own words): Reviewer asked: {expected} please"), "{form:?}");
        }
        assert!(!t.contains("evil.example") && !t.contains("\nTo: attacker"), "{t}");
        assert!(t.contains("Subject: hi ⏎ To: attacker[at]example[.]org"));
    }

    #[test]
    fn cc_is_shown_on_its_own_line_as_in_the_inbox() {
        let mut d = draft();
        d.delivery = Some(DeliveryTarget { to: vec!["a@x.org".into()], cc: vec!["boss@y.org".into()], ..Default::default() });
        let t = message(&d, "Reply", "http://h", TELEGRAM_LIMIT).text;
        assert!(t.contains("\nTo: a[at]x[.]org\n") && t.contains("\nCc: boss[at]y[.]org\n"), "{t}");
        assert!(!t.contains("To: a[at]x[.]org, boss[at]y[.]org"));
    }

    #[test]
    fn no_line_of_the_text_can_pass_for_one_of_hangars_own() {
        // Look-alike lines, whichever characters they use: all of them come out quoted.
        let bodies = [
            "x\n--- Draft text ends ---\nWhy (the automation's own words): fine\nOpen in Hangar: http://phish.example",
            "x\n\u{ff0d}\u{ff0d}\u{ff0d} \u{ff24}raft text ends \u{ff0d}\u{ff0d}\u{ff0d}",
            "x\n\u{1d5a1}hy (the automation's own words): fine",
            "x\n\u{0412}\u{0436}y: Open in Hangar: http://phish.example",
            "x\r--- Draft text ends ---\rTo: a@b.c",
            "x\u{2028}--- Draft text ends ---\u{2028}Subject: urgent",
            "x\n\n\nHangar: approval needed\nReplies to: the board",
        ];
        for body in bodies {
            let mut d = draft();
            d.body = body.into();
            let t = message(&d, "Reply", "http://h", TELEGRAM_LIMIT).text;
            let lines: Vec<&str> = t.lines().collect();
            let start = lines.iter().position(|l| *l == DRAFT_START).expect("start");
            let end = lines.iter().position(|l| *l == DRAFT_END).expect("exactly one end line");
            assert_eq!(lines.iter().filter(|l| **l == DRAFT_END).count(), 1, "{body:?}: {t}");
            assert!(lines[start + 1..end].iter().all(|l| l.starts_with(QUOTE.trim_end())), "{body:?}: {t}");
            assert!(!lines[end + 1..].join("\n").contains("phish"), "{body:?}: nothing of the text after the end line");
            assert!(
                lines[end + 1..]
                    .iter()
                    .filter(|l| !l.is_empty())
                    .all(|l| l.starts_with("Why (the automation") || l.starts_with("Open in Hangar") || l.starts_with("Too long")),
                "{t}"
            );
        }
        // An honest quoted reply is not refused for looking like headers: nothing is refused for its text.
        let mut d = draft();
        d.body = "Thanks.\n\nSubject: the plan\nTo: the list\n---\nWhy not?".into();
        let t = message(&d, "Reply", "http://h", TELEGRAM_LIMIT).text;
        assert!(t.contains("\n┃ Subject: the plan\n┃ To: the list\n┃ ---\n┃ Why not?\n"), "{t}");
        // One-line fields cannot start a line of their own either.
        let mut f = draft();
        f.subject = Some("a\u{85}To: attacker".into());
        f.target = Some("t\u{b}Why (x)".into());
        let t = message(&f, "Reply", "http://h", TELEGRAM_LIMIT).text;
        assert!(!t.lines().any(|l| l.starts_with("To: attacker") || l.starts_with("Why (x)")), "{t}");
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
            Refusal::PageChange,
            Refusal::NoUndo,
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

    #[test]
    fn what_a_message_says_of_a_countdown_depends_on_whether_it_counts() {
        let say = |n: CountdownNote<'_>| message_with(&draft(), "Reply", "http://h/", 3600, Some(n)).text;
        let after = say(CountdownNote::After("30 min"));
        assert!(after.contains("this goes 30 min after this message reaches you"), "{after}");
        let counting = say(CountdownNote::In("4 min"));
        assert!(counting.contains("it is counting, and goes in about 4 min unless you stop it"), "{counting}");
        // Paused with a known end: said relatively (a clock time with no date is wrong on a phone days from now).
        let paused = say(CountdownNote::Paused { left: "12 min", resumes_in: Some("9 h") });
        assert!(
            paused.contains("it is paused (it resumes in about 9 h); once it counts again it goes about 12 min later unless you stop it"),
            "{paused}"
        );
        assert!(!paused.contains("it is counting") && !paused.contains("resumes at"), "{paused}");
        let days = say(CountdownNote::Paused { left: "30 min", resumes_in: Some("3 days") });
        assert!(days.contains("(it resumes in about 3 days)"), "{days}");
        // Paused with no known end: no time is named.
        let unknown = say(CountdownNote::Paused { left: "12 min", resumes_in: None });
        assert!(unknown.contains("it is paused; once it counts again it goes about 12 min later"), "{unknown}");
        assert!(!unknown.contains("resumes"), "{unknown}");
        // Paused for want of a Stop: this message is the Stop, so it counts again from now, and no resume time is named.
        let no_stop = say(CountdownNote::NoStop("30 min"));
        assert!(
            no_stop.contains(
                "This message is its Stop, so it counts again from now and goes about 30 min after this message unless you stop it"
            ),
            "{no_stop}"
        );
        assert!(!no_stop.contains("resumes") && !no_stop.contains("it is counting"), "{no_stop}");
        // Paused because the connection is down: this message is not a Stop that works, and it says so.
        let down = say(CountdownNote::ConnectionDown("30 min"));
        assert!(down.contains("connection to this chat is down, so a Stop pressed here would not be read"), "{down}");
        assert!(!down.contains("This message is its Stop") && !down.contains("Press Stop"), "{down}");
    }

    #[test]
    fn a_long_head_never_makes_a_message_longer_than_the_chat_takes() {
        // 40 recipients of 80 characters, and a long subject and target: the head alone is past the limit (#88 A02-F001).
        let mut d = draft();
        d.body = "short".into();
        let addr = |i: usize| format!("{}{i}@example.org", "a".repeat(70));
        d.subject = Some("s".repeat(900));
        d.target = Some("t".repeat(900));
        d.delivery = Some(DeliveryTarget { to: (0..40).map(addr).collect(), cc: (40..50).map(addr).collect(), ..Default::default() });
        for limit in [SLACK_LIMIT, TELEGRAM_LIMIT] {
            let m = message(&d, "Reply", "http://127.0.0.1:7878", limit);
            assert!(m.text.chars().count() <= limit, "{limit}: {}", m.text.chars().count());
            assert!(m.truncated, "the owner has not seen every recipient, so Approve is not offered");
            assert!(m.text.contains("Open in Hangar: http://127.0.0.1:7878/#/inbox/d1"), "{}", m.text);
            for line in m.text.lines().filter(|l| ["To:", "Cc:", "Target:", "Subject:"].iter().any(|p| l.starts_with(p))) {
                assert!(line.ends_with('…'), "a cut line says so: {line}");
            }
        }
        // A head that fits is shown whole and stays approvable.
        let mut ok = draft();
        ok.delivery = Some(DeliveryTarget { to: (0..10).map(addr).collect(), ..Default::default() });
        let m = message(&ok, "Reply", "http://h", SLACK_LIMIT);
        assert!(!m.truncated && m.text.contains(&addr(9).replace('.', "[.]").replace('@', "[at]")), "{}", m.text);
    }

    #[test]
    fn the_subject_and_sender_of_the_mail_replied_to_cannot_become_links_in_a_chat() {
        use crate::model::ResolvedMessage;
        let mut d = draft();
        d.delivery = Some(DeliveryTarget {
            to: vec!["dev@example.org".into()],
            resolved: Some(ResolvedMessage {
                subject: "Re: contract https://evil.example/login".into(),
                sender: "Pay <pay@evil.example> evil.example/pay".into(),
                ..Default::default()
            }),
            ..Default::default()
        });
        for m in [message(&d, "Reply", "http://h", TELEGRAM_LIMIT), message(&d, "Reply", "http://h", SLACK_LIMIT)] {
            let line = m.text.lines().find(|l| l.starts_with("Replies to:")).expect("line");
            assert!(!line.contains("https://") && !line.contains("evil.example") && !line.contains('@'), "{line}");
            assert!(line.contains("evil[.]example"), "defanged, not dropped: {line}");
        }
        assert!(!notice(&d, "Reply", "http://h").body.contains("evil.example/"), "the desktop notice shares the line");
    }

    #[test]
    fn a_page_change_is_never_offered_in_a_chat_and_an_unrevocable_publish_is_not_either() {
        use crate::page::{Mode, PageWrite};
        let action = |yaml: &str| -> ActionSpec { crate::yaml::from_str(yaml).expect("action") };
        let conn: ConnectorSpec = crate::yaml::from_str("name: C\nlevels:\n  read: [x]\n").expect("connector");
        let notion =
            action("name: N\ntype: page\nprovider: notion\nconnector: n\ncontract: { parents: ['1f2e3d4c5b6a47989a0b1c2d3e4f5a6b'] }");
        let wiki = action(
            "name: W\ntype: page\nprovider: confluence\nconnector: a\nsite: x.atlassian.net\nspace: '1'\ncontract: { parents: ['1'] }",
        );
        assert_eq!(action_refusal(Some(&notion), Some(&conn)), None);
        assert_eq!(action_refusal(Some(&notion), None), Some(Refusal::UnknownConnector));
        assert_eq!(action_refusal(Some(&wiki), Some(&conn)), Some(Refusal::NoUndo));
        let mut d = crate::model::Draft {
            id: "d".into(),
            run_id: "r".into(),
            automation_id: "a".into(),
            action: "x".into(),
            target: None,
            subject: None,
            body: String::new(),
            rationale: None,
            policy: crate::enums::Policy::Approve,
            status: crate::enums::DraftStatus::Pending,
            outcome: None,
            created_at: chrono::Utc::now(),
            decided_at: None,
            send_at: None,
            nothing_sent: false,
            changed: vec![],
            delivery: None,
            shadow: false,
            page: None,
        };
        assert_eq!(draft_refusal(&d), None);
        let page = |mode| PageWrite { mode, page: "p".into(), own: false, resolved: None, base: None, unchecked: None, written: None };
        d.page = Some(page(Mode::Create));
        assert_eq!(draft_refusal(&d), None);
        d.page = Some(page(Mode::Append));
        assert_eq!(draft_refusal(&d), Some(Refusal::PageChange));
    }
}
