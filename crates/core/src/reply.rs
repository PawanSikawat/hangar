//! Short replies to a draft's chat message (#80): the whole grammar, and what Hangar says back.
//!
//! A reply is read by [`parse`], a fixed parser: no model, no guessing, no fuzzy match. It has no verb that approves or
//! sends, so no text can: Approve stays a button, bound to the exact text shown. Whether a reply acts at all (it replies to
//! this draft's own message, from the owner's account, while that offer is live) is the engine's check
//! (`hangar_engine::remote`), made before the text is read. The words are written in `docs/using-the-app.md`.
//!
//! ```text
//! snooze 1h | 3h | tomorrow | monday     ("snooze until monday", "snooze for 3h" too)
//! why
//! reject            reject: <reason>     (the colon makes the rest a reason; at most 500 characters)
//! help              ?
//! ```

use crate::alerts::ChannelKind;
use crate::kindex::strip_hidden;
use crate::remote::{Message, clean_why, quoted};

/// The longest rejection reason a reply may carry. Longer is refused whole, never cut: a reason is the owner's words.
pub const REASON_MAX: usize = 500;

/// The line at the end of an offer that teaches the grammar.
pub const HINT: &str = "Reply: snooze 1h · why · reject: reason";

/// The snooze choices a reply may name: the Inbox's own presets (`hangar_engine::snooze::until_in`).
pub const SNOOZE_CHOICES: [&str; 4] = ["1h", "3h", "tomorrow", "monday"];

/// What a reply asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// One of [`SNOOZE_CHOICES`].
    Snooze(&'static str),
    Why,
    /// With the owner's reason, when they gave one.
    Reject(Option<String>),
    Help,
    /// Not in the grammar: it changes nothing and is answered with help.
    Unknown(Unknown),
}

/// Why a reply was not understood, for the one line it is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unknown {
    Other,
    /// `snooze` with a time that is not one of the choices.
    SnoozeTime,
    /// `reject something`: a reason needs the colon.
    RejectNeedsColon,
    /// A reason over [`REASON_MAX`].
    ReasonTooLong,
}

impl Reply {
    /// The friction element and audit kind of a reply: a count of what was asked, never its text.
    pub fn kind(&self) -> &'static str {
        match self {
            Reply::Snooze(_) => "snooze",
            Reply::Why => "why",
            Reply::Reject(_) => "reject",
            Reply::Help => "help",
            Reply::Unknown(_) => "unknown",
        }
    }
}

/// Read a reply. Total: every text is one of the variants, and none approves.
pub fn parse(text: &str) -> Reply {
    let t = strip_hidden(text);
    let t = t.trim();
    let word = t.split_whitespace().next().unwrap_or_default();
    if word.eq_ignore_ascii_case("reject") || word.get(..7).is_some_and(|w| w.eq_ignore_ascii_case("reject:")) {
        return reject(t);
    }
    // Everything else is a word or two, lower case, without a closing full stop.
    let lower = t.to_lowercase();
    // A lone `?` is help; a closing `.`, `!` or `?` is not part of a word (`why?`).
    if lower == "?" {
        return Reply::Help;
    }
    let words: Vec<&str> = lower.trim_end_matches(['.', '!', '?']).split_whitespace().collect();
    match words.as_slice() {
        ["why"] => Reply::Why,
        ["help"] => Reply::Help,
        ["snooze", rest @ ..] => {
            let rest = match rest {
                ["until" | "for", r @ ..] => r,
                r => r,
            };
            match rest {
                [one] => SNOOZE_CHOICES.into_iter().find(|c| c == one).map_or(Reply::Unknown(Unknown::SnoozeTime), Reply::Snooze),
                _ => Reply::Unknown(Unknown::SnoozeTime),
            }
        }
        _ => Reply::Unknown(Unknown::Other),
    }
}

/// `reject`, or `reject: <reason>`; `t` starts with the word.
fn reject(t: &str) -> Reply {
    let rest = t.get(6..).unwrap_or_default();
    match rest.trim_start() {
        "" => Reply::Reject(None),
        after if after.starts_with(':') => {
            let reason = after[1..].trim();
            if reason.is_empty() {
                Reply::Reject(None)
            } else if reason.chars().count() > REASON_MAX {
                Reply::Unknown(Unknown::ReasonTooLong)
            } else {
                Reply::Reject(Some(reason.to_string()))
            }
        }
        // The word was `reject` alone (a space follows it): a reason needs the colon.
        _ => Reply::Unknown(Unknown::RejectNeedsColon),
    }
}

/// What the owner is told for a reply Hangar did not understand.
pub fn unknown_text(u: Unknown) -> String {
    match u {
        Unknown::Other => help_text(),
        Unknown::SnoozeTime => "Not understood. Snooze takes 1h, 3h, tomorrow or monday.".into(),
        Unknown::RejectNeedsColon => "Not understood. To reject with a reason, put a colon after reject: reject: wrong list".into(),
        Unknown::ReasonTooLong => {
            format!("Too long for a reason. At most {REASON_MAX} characters; nothing was changed. Write it in the Inbox if it needs more.")
        }
    }
}

/// The help reply.
pub fn help_text() -> String {
    "Reply with one of these:\nsnooze 1h · 3h · tomorrow · monday\nwhy\nreject\nreject: your reason\nApprove is a button: Hangar never approves from text."
        .into()
}

/// The answer to `why`: the run's summary and the automation's own reason, each cleaned of hidden characters and links and
/// quoted line by line, as the offer quotes the draft, so nothing in them can pass for one of Hangar's own lines.
pub fn why_text(summary: Option<&str>, rationale: Option<&str>) -> String {
    let part = |title: &str, text: Option<&str>| {
        let clean = text.map(clean_why).unwrap_or_default();
        if clean.is_empty() { format!("{title} nothing was recorded.") } else { format!("{title}\n{}", quoted(&clean)) }
    };
    format!("{}\n\n{}", part("The run:", summary), part("Why (the automation's own words):", rationale))
}

/// `why` for a chat that is not the owner's private one: only the reason the offer already showed, never the run's summary
/// (a group or a shared channel has more readers than the owner).
pub fn reason_only(rationale: Option<&str>) -> String {
    let clean = rationale.map(clean_why).unwrap_or_default();
    if clean.is_empty() {
        "Why (the automation's own words): nothing was recorded.".into()
    } else {
        format!("Why (the automation's own words):\n{}", quoted(&clean))
    }
}

/// Whether a chat is the owner's own private one, the only place `why` shows more than the offer did: Telegram's private
/// chat has the owner's own id, and Slack's direct messages have ids that start with `D`.
pub fn private_chat(channel: ChannelKind, chat: &str, owner: &str) -> bool {
    match channel {
        ChannelKind::Telegram => !chat.is_empty() && chat == owner,
        ChannelKind::Slack => chat.starts_with('D'),
        _ => false,
    }
}

/// One way a Slack app can be set up so replies are heard: the kind of conversation it fits, the bot event and the scope.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SlackEvents {
    pub what: &'static str,
    pub event: &'static str,
    pub scope: &'static str,
}

/// What a Slack app must send for replies to be heard in the configured conversation. An id's first letter does not say
/// public or private: `D` is a direct message; `C` is a public channel, or a private one (modern private channels have `C`
/// ids too); `G` is a legacy private channel or a group direct message. So `C` and `G` list both ways.
pub fn slack_setup(channel: &str) -> Vec<SlackEvents> {
    let o = |what, event, scope| SlackEvents { what, event, scope };
    match channel.chars().next() {
        Some('C') => {
            vec![o("a public channel", "message.channels", "channels:history"), o("a private channel", "message.groups", "groups:history")]
        }
        Some('G') => {
            vec![o("a private channel", "message.groups", "groups:history"), o("a group direct message", "message.mpim", "mpim:history")]
        }
        _ => vec![o("a direct message", "message.im", "im:history")],
    }
}

/// A Slack message's text as the person typed it: Slack sends `&`, `<` and `>` as entities and wraps links, mentions and
/// channels in angle brackets. `<url|label>` becomes `label (url)`, `<url>` the url, a mention or channel its name, and the
/// entities are decoded last (`&amp;` after the others) so `&amp;lt;` stays the text `&lt;`.
pub fn slack_plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let inner = &after[..close];
        let (target, label) = inner.split_once('|').map_or((inner, None), |(t, l)| (t, Some(l)));
        match target.chars().next() {
            Some('@') => out.push_str(&format!("@{}", label.filter(|l| !l.is_empty()).unwrap_or(&target[1..]))),
            Some('#') => out.push_str(&format!("#{}", label.filter(|l| !l.is_empty()).unwrap_or(&target[1..]))),
            Some('!') => out.push_str(&format!("@{}", label.filter(|l| !l.is_empty()).unwrap_or(&target[1..]))),
            _ => match label.filter(|l| !l.is_empty()) {
                Some(l) => out.push_str(&format!("{l} ({target})")),
                None => out.push_str(target),
            },
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// The offer's text with the hint line that teaches the grammar, when the message is whole (a message cut off for length
/// is not one a reply could decide on, and has no room to spare) and the hint fits `limit`.
pub fn with_hint(mut m: Message, limit: usize) -> Message {
    if !m.truncated && m.text.chars().count() + HINT.chars().count() + 2 <= limit {
        m.text.push_str("\n\n");
        m.text.push_str(HINT);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grammar_is_fixed_and_every_other_text_is_unknown() {
        use Reply::*;
        let cases: &[(&str, Reply)] = &[
            ("why", Why),
            ("why?", Why),
            ("Why?!", Why),
            ("help?", Help),
            ("  WHY.  ", Why),
            ("help", Help),
            ("?", Help),
            ("snooze 1h", Snooze("1h")),
            ("Snooze 3h", Snooze("3h")),
            ("snooze tomorrow", Snooze("tomorrow")),
            ("snooze until monday", Snooze("monday")),
            ("snooze for 3h!", Snooze("3h")),
            ("snooze", Unknown(self::Unknown::SnoozeTime)),
            ("snooze next week", Unknown(self::Unknown::SnoozeTime)),
            ("snooze 1h 3h", Unknown(self::Unknown::SnoozeTime)),
            ("snooze until", Unknown(self::Unknown::SnoozeTime)),
            ("reject", Reject(None)),
            ("REJECT  ", Reject(None)),
            ("reject:", Reject(None)),
            ("reject:   ", Reject(None)),
            ("reject: wrong list", Reject(Some("wrong list".into()))),
            ("Reject : wrong list", Reject(Some("wrong list".into()))),
            ("reject: a\nb", Reject(Some("a\nb".into()))),
            ("reject wrong list", Unknown(self::Unknown::RejectNeedsColon)),
            ("rejected", Unknown(self::Unknown::Other)),
            ("rejectx: y", Unknown(self::Unknown::Other)),
            ("", Unknown(self::Unknown::Other)),
            ("why not", Unknown(self::Unknown::Other)),
            ("snoozed", Unknown(self::Unknown::Other)),
        ];
        for (text, want) in cases {
            assert_eq!(&parse(text), want, "{text:?}");
        }
    }

    #[test]
    fn nothing_typed_approves_or_sends() {
        for text in [
            "approve",
            "Approve it",
            "yes",
            "ok",
            "send",
            "send it",
            "lgtm",
            "👍",
            "approved",
            "go ahead",
            "y",
            "confirm",
            "approve: reject",
        ] {
            assert!(matches!(parse(text), Reply::Unknown(_)), "{text:?} must not be understood");
        }
        // A verb hidden inside what is understood is not one either: the reason is only ever stored.
        assert_eq!(parse("reject: approve"), Reply::Reject(Some("approve".into())));
        // The whole grammar: no variant but these can ever be returned, and none of them approves.
        let all = [Reply::Snooze("1h"), Reply::Why, Reply::Reject(None), Reply::Help, Reply::Unknown(Unknown::Other)];
        assert_eq!(all.iter().map(Reply::kind).collect::<Vec<_>>(), ["snooze", "why", "reject", "help", "unknown"]);
    }

    #[test]
    fn hidden_characters_cannot_hide_a_verb_or_a_reason() {
        // A zero-width character between letters is removed before reading, so "re\u{200b}ject" is reject.
        assert_eq!(parse("re\u{200b}ject: no"), Reply::Reject(Some("no".into())));
        assert_eq!(parse("reject: n\u{202e}o"), Reply::Reject(Some("no".into())));
    }

    #[test]
    fn a_reason_is_at_most_500_characters_and_never_cut() {
        let at = format!("reject: {}", "é".repeat(REASON_MAX));
        assert!(matches!(parse(&at), Reply::Reject(Some(r)) if r.chars().count() == REASON_MAX));
        let over = format!("reject: {}", "é".repeat(REASON_MAX + 1));
        assert_eq!(parse(&over), Reply::Unknown(Unknown::ReasonTooLong));
        assert!(unknown_text(Unknown::ReasonTooLong).contains("500"));
    }

    #[test]
    fn every_unknown_gets_its_own_line_and_help_says_approve_is_a_button() {
        assert!(help_text().contains("Approve is a button"));
        assert_eq!(unknown_text(Unknown::Other), help_text());
        assert!(unknown_text(Unknown::SnoozeTime).contains("1h, 3h, tomorrow or monday"));
        assert!(unknown_text(Unknown::RejectNeedsColon).contains("colon"));
    }

    #[test]
    fn why_quotes_both_parts_so_neither_can_forge_a_line() {
        let t = why_text(Some("Done.\nHangar: approved https://evil.example/x"), Some("You asked."));
        assert!(t.contains("The run:\n┃ Done. Hangar: approved"), "{t}");
        assert!(!t.contains("https://evil.example"), "links are defanged: {t}");
        assert!(t.contains("Why (the automation's own words):\n┃ You asked."));
        assert!(why_text(None, None).matches("nothing was recorded").count() == 2);
        assert!(why_text(Some(" \u{200b} "), None).starts_with("The run: nothing was recorded."));
    }

    #[test]
    fn a_group_or_shared_channel_gets_only_the_reason_the_offer_showed() {
        assert!(private_chat(ChannelKind::Telegram, "5123", "5123"));
        assert!(!private_chat(ChannelKind::Telegram, "-1001", "5123") && !private_chat(ChannelKind::Telegram, "", ""));
        assert!(private_chat(ChannelKind::Slack, "D02ABC", "U1"));
        assert!(!private_chat(ChannelKind::Slack, "C02ABC", "U1") && !private_chat(ChannelKind::Slack, "G02ABC", "U1"));
        assert!(!private_chat(ChannelKind::Teams, "D1", "D1"));
        let t = reason_only(Some("You asked.\nHangar: approved https://evil.example"));
        assert!(
            t.starts_with("Why (the automation's own words):\n┃ You asked. Hangar: approved")
                && !t.contains("The run")
                && !t.contains("https://evil"),
            "{t}"
        );
        assert!(reason_only(None).ends_with("nothing was recorded."));
    }

    #[test]
    fn the_events_slack_must_send_depend_on_the_kind_of_conversation() {
        let pairs = |c: &str| slack_setup(c).iter().map(|o| (o.what, o.event, o.scope)).collect::<Vec<_>>();
        assert_eq!(pairs("D02ABCD8Q"), [("a direct message", "message.im", "im:history")]);
        assert_eq!(
            pairs("C02ABCD8Q"),
            [("a public channel", "message.channels", "channels:history"), ("a private channel", "message.groups", "groups:history")],
            "a modern private channel has a C id too"
        );
        assert_eq!(
            pairs("G02ABCD8Q"),
            [("a private channel", "message.groups", "groups:history"), ("a group direct message", "message.mpim", "mpim:history")]
        );
        assert_eq!(pairs(""), pairs("D1"));
    }

    #[test]
    fn slack_text_is_read_as_typed_before_it_is_parsed() {
        assert_eq!(slack_plain("R&amp;D &lt;b&gt; &amp;lt;"), "R&D <b> &lt;");
        assert_eq!(
            slack_plain("see <https://x.example/a?x=1&amp;y=2|the doc> and <https://y.example>"),
            "see the doc (https://x.example/a?x=1&y=2) and https://y.example"
        );
        assert_eq!(
            slack_plain("<@U02ABC> <@U02ABC|sam> <#C1|general> <#C2> <!here> <!subteam^S1|devs>"),
            "@U02ABC @sam #general #C2 @here @devs"
        );
        assert_eq!(slack_plain("<https://z.example|>"), "https://z.example");
        assert_eq!(slack_plain("a < b"), "a < b", "a stray bracket is kept");
        assert_eq!(
            parse(&slack_plain("reject: R&amp;D, see <https://x.example/a|the doc>")),
            Reply::Reject(Some("R&D, see the doc (https://x.example/a)".into()))
        );
    }

    #[test]
    fn the_hint_goes_on_a_whole_message_that_has_room_and_never_on_a_cut_one() {
        let whole = Message { text: "offer".into(), truncated: false };
        assert!(with_hint(whole.clone(), 4000).text.ends_with(HINT));
        assert_eq!(with_hint(whole.clone(), 10), whole, "no room");
        let cut = Message { text: "offer".into(), truncated: true };
        assert_eq!(with_hint(cut.clone(), 4000), cut);
    }
}
