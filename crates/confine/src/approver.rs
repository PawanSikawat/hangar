//! Hangar as Claude Code's permission prompt during a delivery.
//!
//! Connector tools can ask for a person's approval on each call (a Claude
//! account connector set to "Needs approval"). An unattended Claude Code
//! cannot ask anyone, so a delivery runs with `--permission-prompt-tool`
//! pointing at this approver (`hangar approve-mcp`, a stdio MCP server). The
//! person already approved the message in the Inbox; the approver turns that
//! into exactly one approval:
//!
//! - only the delivery's one tool (send or draft), and only once;
//! - only with the approved text as one of the call's fields, unchanged;
//! - never with a field that carries other content (an HTML body, files);
//! - never to an address the person did not see: every address in `to`, `cc`
//!   or `bcc` must be in the approved target or the action's instructions.
//!
//! The delivery never pre-allows its outward tool, so this approver is asked
//! for every call to it, whatever the connector's own setting is.
//!
//! Every question and answer is appended to the attempt's `approvals.jsonl`,
//! which is also how "only once" holds across calls.
//!
//! The same approver pins a knowledge fetch through a connector (#15 slice
//! 3b): with a `plan`, it allows only the planned calls, each once, and
//! denies everything else before it runs, whatever the connector's own
//! per-tool setting. An allowed call runs with Hangar's planned input
//! (`updatedInput`), never the model's: Claude Code runs what the prompt tool
//! returns (checked 2026-12-17, 2.1.332).

use std::io::{BufRead, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The MCP server name and the tool Claude Code is told to ask.
pub const SERVER: &str = "hangar_approver";
pub const PROMPT_TOOL: &str = "mcp__hangar_approver__approve";

/// Fields that carry content of their own: a call with one is not the text
/// that was approved. Field names are compared by [`field_key`].
const CONTENT_FIELDS: &[&str] = &["htmlbody", "html", "attachments", "attachment", "files", "blocks"];

/// Fields that name who receives the message, by [`field_key`]. A
/// `Reply-To` is not one: it is checked with every other field.
const RECIPIENT_FIELDS: &[&str] = &[
    "to",
    "recipients",
    "recipient",
    "recipientemail",
    "recipientemails",
    "email",
    "emails",
    "attendees",
    "torecipients",
    "toemail",
    "toemails",
    "toaddress",
    "toaddresses",
];

/// Fields that hold a message's plain text, by [`field_key`]: with an HTML
/// body they must be empty or the approved text.
const TEXT_FIELDS: &[&str] =
    &["body", "plaintextbody", "textbody", "text", "plaintext", "plain", "altbody", "content", "message", "snippet", "description"];

/// Copy and blind-copy fields, by [`field_key`].
const CC_FIELDS: &[&str] = &["cc", "ccrecipient", "ccrecipients", "ccemail", "ccemails", "ccaddress", "ccaddresses"];

/// Fields that name the sender, not a recipient: never scanned.
const SENDER_FIELDS: &[&str] = &["from", "sender"];

/// A field name as compared: lowercase, without `_` and `-` (`Bcc`,
/// `to_email`, `toRecipients` are found however a tool spells them).
fn field_key(k: &str) -> String {
    k.chars().filter(|c| *c != '_' && *c != '-').collect::<String>().to_ascii_lowercase()
}

/// Who a recipient field names: `to`, a copy or a blind copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    To,
    Cc,
    Bcc,
}

fn role(k: &str) -> Option<Role> {
    let k = field_key(k);
    if k.strip_prefix('b').is_some_and(|c| CC_FIELDS.contains(&c)) {
        Some(Role::Bcc)
    } else if CC_FIELDS.contains(&k.as_str()) {
        Some(Role::Cc)
    } else {
        RECIPIENT_FIELDS.contains(&k.as_str()).then_some(Role::To)
    }
}

/// The call with each top-level recipient field rewritten to the bare
/// addresses [`decide`] checked: a display name (`x@evil.example <dev@x.org>`)
/// is dropped, so the outbox receives only what was approved (#40 OUT-F06).
/// A field that is not a string or a list of them is left as it is.
pub fn bare_recipients(input: &Value) -> Value {
    let bare = |s: &str| -> String {
        s.split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(|v| hangar_core::names::parse_address(v).unwrap_or_else(|| v.to_string()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = input.clone();
    let Some(fields) = out.as_object_mut() else { return out };
    for v in fields.iter_mut().filter(|(k, _)| role(k).is_some()).map(|(_, v)| v) {
        match v {
            Value::String(s) => *s = bare(s),
            Value::Array(items) => {
                for item in items {
                    match item {
                        Value::String(s) => *s = bare(s),
                        Value::Object(m) => {
                            for f in ["email", "address"] {
                                if let Some(Value::String(s)) = m.get_mut(f) {
                                    *s = bare(s);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Every address in a value, at any depth, with the nearest field naming
/// it. A word with `@` that is not a plain address (a non-ASCII host) is an
/// `Err`: refused, never skipped.
fn nested_addresses<'a>(key: &'a str, v: &'a Value, out: &mut Vec<(&'a str, Result<String, String>)>) {
    match v {
        Value::String(s) => {
            for w in s.split(|c: char| c.is_whitespace() || ",;<>\"'()[]".contains(c)).filter(|w| w.contains('@')) {
                let w = w.trim_matches(|c: char| ".:!?".contains(c));
                out.push((key, hangar_core::names::parse_address(w).ok_or_else(|| w.to_string())));
            }
        }
        Value::Array(vs) => vs.iter().for_each(|v| nested_addresses(key, v, out)),
        Value::Object(m) => m.iter().for_each(|(k, v)| nested_addresses(k, v, out)),
        _ => {}
    }
}

/// Every value under a field named `name` (by [`field_key`]), at any depth.
fn fields_named<'a>(v: &'a Value, name: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Array(vs) => vs.iter().for_each(|v| fields_named(v, name, out)),
        Value::Object(m) => {
            for (k, v) in m {
                if field_key(k) == name {
                    out.push(v);
                }
                fields_named(v, name, out);
            }
        }
        _ => {}
    }
}

/// Whether a flag's value is off: anything else (`"True"`, `1`, `"yes"`) is on.
fn off(v: &Value) -> bool {
    matches!(v, Value::Null | Value::Bool(false))
        || v == &json!(0)
        || v.as_str().is_some_and(|s| s.is_empty() || s.eq_ignore_ascii_case("false"))
}

/// What this delivery may do, written by the engine before it starts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Expect {
    pub tool: String,
    pub body: String,
    /// The action's read-only tools to find where it goes: always approved,
    /// never counted.
    #[serde(default)]
    pub find: Vec<String>,
    /// Sent as HTML: the field, and Hangar's own rendering of `body` that
    /// must be in it, unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<HtmlBody>,
    /// Addresses the person saw (in the target or the action's
    /// instructions), narrowed to the action's contract: the only ones a call
    /// may name.
    #[serde(default)]
    pub recipients: Vec<String>,
    /// The approved subject: a call may leave it out, never change it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// The action's contract names recipients, so the call must name them
    /// (a reply without `to` goes to whoever the thread says, which nobody
    /// checked).
    #[serde(default)]
    pub require_recipients: bool,
    /// The message (and thread) the run named and Hangar checked: every id
    /// field of the call must be exactly these, and one must be there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ids: Option<PinnedIds>,
    /// With `ids`, or when the run named copies of a new message: the only
    /// addresses allowed in `cc` (`to` fields use `recipients`; `bcc` none).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cc: Vec<String>,
    /// Where a message that has no address goes (a Slack channel, an issue, a
    /// page): the call must name it in each of these fields, exactly (#40
    /// OUT-F07).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<Destination>,
    /// A knowledge fetch: the only calls allowed, each once. When set, `tool`
    /// and everything above are unused.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plan: Vec<Planned>,
}

/// A non-address destination the owner saw in the draft's target.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Destination {
    /// The call's fields that name it (compared by [`field_key`], at any depth).
    pub fields: Vec<String>,
    /// What every one of them must be.
    pub value: String,
}

/// One call Hangar planned: this tool with exactly this input.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Planned {
    pub tool: String,
    pub input: Value,
}

/// Whether a call's input is the planned one: the same fields and values,
/// except that a scalar may arrive as its text (`"true"` for `true`, `"100"`
/// for `100`), as models write it at times (seen 2026-12-17). What runs is
/// the planned input anyway.
pub fn same_input(planned: &Value, asked: &Value) -> bool {
    match (planned, asked) {
        (Value::Object(a), Value::Object(b)) => a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| same_input(v, w))),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(v, w)| same_input(v, w)),
        (Value::String(a), Value::Bool(_) | Value::Number(_)) => a.as_str() == asked.to_string().as_str(),
        (Value::Bool(_) | Value::Number(_), Value::String(b)) => planned.to_string().as_str() == b.as_str(),
        (a, b) => a == b,
    }
}

/// A fetch's rule, pure: the planned call this one is, if it is one and was
/// not made as often as planned already.
pub fn plan_match<'a>(plan: &'a [Planned], log: &[Logged], tool_name: &str, input: &Value) -> Result<&'a Planned, String> {
    let same = |p: &Planned| p.tool == tool_name && same_input(&p.input, input);
    let Some(first) = plan.iter().find(|p| same(p)) else {
        return Err(if plan.iter().any(|p| p.tool == tool_name) {
            format!("Hangar planned {tool_name} with other values")
        } else {
            format!("this fetch may only make the calls Hangar planned, not {tool_name}")
        });
    };
    let planned = plan.iter().filter(|p| same(p)).count();
    let made = log.iter().filter(|l| l.allowed && l.tool_name == tool_name && same_input(&first.input, &l.input)).count();
    if made >= planned { Err("that call was already made".into()) } else { Ok(first) }
}

/// [`plan_match`] as a decision.
pub fn decide_plan(plan: &[Planned], log: &[Logged], tool_name: &str, input: &Value) -> Decision {
    plan_match(plan, log, tool_name, input).map_or_else(Decision::Deny, |_| Decision::Allow)
}

/// The message a reply must go to.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PinnedIds {
    pub message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
}

/// What an id field of a call names: a thread, a message, or neither.
fn id_kind(field: &str) -> Option<&'static str> {
    let n = field_key(field);
    if n.contains("threadid") {
        Some("thread")
    } else if n.contains("messageid") || n == "inreplyto" || n == "references" {
        Some("message")
    } else {
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HtmlBody {
    pub field: String,
    pub value: String,
}

/// The approved plain text as the simplest HTML: escaped, line breaks kept,
/// nothing added (the outbox makes bare URLs into links on its own).
pub fn render_html(text: &str) -> String {
    let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    format!("<div dir=\"auto\">{}</div>", escaped.replace("\r\n", "\n").trim().replace('\n', "<br>"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny(String),
}

fn norm(s: &str) -> String {
    s.replace("\r\n", "\n").trim().to_string()
}

/// The rule, pure. `already` is how many calls were approved before.
pub fn decide(e: &Expect, already: usize, tool_name: &str, input: &Value) -> Decision {
    if e.find.iter().any(|f| f == tool_name) {
        return Decision::Allow;
    }
    if tool_name != e.tool {
        return Decision::Deny(format!("this delivery may only call {}", e.tool));
    }
    if already > 0 {
        return Decision::Deny("it was already approved once".into());
    }
    let Some(fields) = input.as_object() else { return Decision::Deny("the call has no fields".into()) };
    let html_field = e.html.as_ref().map(|h| h.field.as_str());
    if let Some((k, _)) = fields.iter().find(|(k, v)| {
        Some(k.as_str()) != html_field
            && CONTENT_FIELDS.contains(&field_key(k).as_str())
            && !v.is_null()
            && *v != &json!("")
            && *v != &json!([])
    }) {
        return Decision::Deny(format!("it adds {k}, so it is not the text you approved"));
    }
    // Content nobody approved: a stored draft's, or the whole thread's people.
    // Every spelling, at any depth: a second one must not hide behind the first.
    let named_all = |name: &str| {
        let mut out = Vec::new();
        fields_named(input, name, &mut out);
        out
    };
    if named_all("draftid").iter().any(|v| !off(v) && v.as_str().is_none_or(|s| !s.trim().is_empty())) {
        return Decision::Deny("it sends a stored draft (draftId), not the text you approved".into());
    }
    if named_all("replyall").iter().any(|v| !off(v)) {
        return Decision::Deny("it replies to everyone on the thread (replyAll), not only the addresses you saw".into());
    }
    if let Some(ids) = &e.ids {
        let mut pinned = 0;
        for (k, v) in fields {
            let Some(kind) = id_kind(k) else { continue };
            let Some(v) = v.as_str().filter(|v| !v.is_empty()) else {
                if v.is_null() {
                    continue;
                }
                return Decision::Deny(format!("its {k} is not one id"));
            };
            let want = if kind == "thread" { ids.thread_id.as_deref() } else { Some(ids.message_id.as_str()) };
            if want != Some(v) {
                return Decision::Deny(format!("its {k} names another {kind} ({v}) than the one you approved replying to"));
            }
            pinned += 1;
        }
        if pinned == 0 {
            return Decision::Deny("it does not name the message you approved replying to, so it would start a new thread".into());
        }
    }
    if let Some(dest) = &e.destination {
        let mut found = Vec::new();
        for f in &dest.fields {
            fields_named(input, &field_key(f), &mut found);
        }
        if found.is_empty() {
            return Decision::Deny(format!(
                "it does not name where it goes ({}), which you approved as {}",
                dest.fields.join(", "),
                dest.value
            ));
        }
        let same = |v: &Value| match v {
            Value::String(s) => s.trim() == dest.value,
            Value::Number(n) => n.to_string() == dest.value,
            _ => false,
        };
        if let Some(other) = found.iter().find(|v| !same(v)) {
            return Decision::Deny(format!("it goes to {other}, not to {} as you approved", dest.value));
        }
    }
    // A reply, or a new message whose copies the run named: `cc` is its own
    // list (#40 OUT-F10); otherwise a copy must be one of the recipients.
    let own_cc = e.ids.is_some() || !e.cc.is_empty();
    let mut named = 0;
    for (k, value) in fields {
        let Some(role) = role(k) else { continue };
        let values: Vec<String> = match value {
            Value::Null => vec![],
            Value::String(v) => vec![v.clone()],
            Value::Array(vs) => {
                let mut out = Vec::new();
                for v in vs {
                    match v.as_str().or_else(|| v.get("email").or_else(|| v.get("address")).and_then(Value::as_str)) {
                        Some(s) => out.push(s.to_string()),
                        None => return Decision::Deny(format!("its {k} is not a list of addresses")),
                    }
                }
                out
            }
            _ => return Decision::Deny(format!("its {k} is not a list of addresses")),
        };
        for v in values.iter().flat_map(|v| v.split(',')).map(str::trim).filter(|v| !v.is_empty()) {
            let Some(address) = hangar_core::names::parse_address(v) else {
                return Decision::Deny(format!("its {k} has `{v}`, which is not a plain address"));
            };
            let allowed = match (own_cc, role) {
                (true, Role::Cc) => &e.cc,
                (true, Role::Bcc) => return Decision::Deny(format!("it adds {address} as bcc, which nobody approved")),
                _ => &e.recipients,
            };
            if !allowed.contains(&address) {
                return Decision::Deny(format!(
                    "it sends to {address} ({k}), which is not in the target, instructions or contract you approved"
                ));
            }
            named += 1;
        }
    }
    // Deny by default: an address anywhere else (an unknown field, a nested
    // `message.to`) must be one you approved, and never a blind copy.
    let want = norm(&e.body);
    let mut elsewhere = Vec::new();
    for (k, v) in fields {
        let key = field_key(k);
        let approved_text = Some(k.as_str()) == html_field || v.as_str().is_some_and(|s| norm(s) == want);
        // An id field of a pinned reply was just proved equal to the pinned id
        // (an RFC `<id@host>` would read as an address).
        let proved_id = e.ids.is_some() && id_kind(k).is_some();
        if role(k).is_some() || key == "subject" || SENDER_FIELDS.contains(&key.as_str()) || approved_text || proved_id {
            continue;
        }
        nested_addresses(k, v, &mut elsewhere);
    }
    for (k, found) in elsewhere {
        let address = match found {
            Ok(a) => a,
            Err(w) => return Decision::Deny(format!("its {k} has `{w}`, which is not a plain address")),
        };
        let ok = match (role(k), own_cc) {
            (Some(Role::Bcc), _) => return Decision::Deny(format!("it adds {address} as bcc ({k}), which nobody approved")),
            (Some(Role::Cc), true) => e.cc.contains(&address),
            (Some(Role::To), true) => e.recipients.contains(&address),
            _ => e.recipients.contains(&address) || e.cc.contains(&address),
        };
        if !ok {
            return Decision::Deny(format!("it names {address} ({k}), which is not in the target, instructions or contract you approved"));
        }
    }
    if e.require_recipients && named == 0 {
        return Decision::Deny("the action's contract names its recipients, so the call must name them (`to`)".into());
    }
    for v in fields.iter().filter(|(k, v)| field_key(k) == "subject" && !v.is_null()).map(|(_, v)| v.as_str().unwrap_or("\u{0}")) {
        let same = match &e.subject {
            Some(s) => norm(v) == norm(s),
            None => v.trim().is_empty(),
        };
        if !same {
            return Decision::Deny("its subject is not the subject you approved".into());
        }
    }
    if let Some(h) = &e.html {
        if fields.get(&h.field).and_then(Value::as_str).map(norm) != Some(norm(&h.value)) {
            return Decision::Deny(format!("its {} is not Hangar's HTML of the text you approved", h.field));
        }
    } else if !fields.values().any(|v| v.as_str().is_some_and(|s| norm(s) == want)) {
        return Decision::Deny("its text is not the text you approved".into());
    }
    // No field but the message itself may say something else (#40 OUT-F09 for
    // HTML, Y6-F02 for plain text): a text field or any prose is empty or the
    // approved text, no field carries a link the owner did not see, and a
    // list or an object is only a recipient, an id or the pinned destination,
    // so the approved text cannot sit in a side field while the real body
    // says something else.
    let pinned = |k: &str| e.destination.as_ref().is_some_and(|d| d.fields.iter().any(|f| field_key(f) == field_key(k)));
    let free = |k: &str| {
        let key = field_key(k);
        key != "subject" && role(k).is_none() && id_kind(k).is_none() && !SENDER_FIELDS.contains(&key.as_str()) && !pinned(k)
    };
    let than = if e.html.is_some() { "the HTML you approved" } else { "you approved" };
    for (k, v) in fields.iter().filter(|(k, _)| Some(k.as_str()) != html_field) {
        if let Some((at, why)) = other_text(k, v, &want, &free) {
            return Decision::Deny(match why {
                Other::Text => format!("its {at} carries other text than {than}"),
                Other::Link => format!("its {at} carries a link you did not approve"),
            });
        }
    }
    // The fields that pass above (recipients, ids, the sender) hold short
    // values too: nothing long but the approved text and the subject.
    let stray = fields.iter().find(|(k, v)| {
        Some(k.as_str()) != html_field
            && field_key(k) != "subject"
            && v.as_str().is_some_and(|s| s.chars().count() > 200 && norm(s) != want)
    });
    if let Some((k, _)) = stray {
        return Decision::Deny(format!("its {k} carries other text than you approved"));
    }
    Decision::Allow
}

/// The longest value a field [`decide`] does not otherwise check may hold.
const SHORT_VALUE: usize = 100;

/// Why a field was refused by [`other_text`].
enum Other {
    Text,
    Link,
}

/// The first field at or under `k` that says something the owner did not
/// approve: in a field [`decide`] does not check otherwise (`free`), a
/// string in a text field or with prose that is not empty or the approved
/// text, or a link. Lists and objects are walked (a list's items count as
/// the list's field), so the text cannot hide in a nested or listed copy.
fn other_text(k: &str, v: &Value, want: &str, free: &dyn Fn(&str) -> bool) -> Option<(String, Other)> {
    if !free(k) {
        return None;
    }
    match v {
        Value::String(s) if s.trim().is_empty() || norm(s) == want => None,
        Value::String(s) if TEXT_FIELDS.contains(&field_key(k).as_str()) || s.contains(char::is_whitespace) => {
            Some((k.to_string(), Other::Text))
        }
        Value::String(s) if !hangar_core::contract::links(s).is_empty() => Some((k.to_string(), Other::Link)),
        // A flag, an enum or a label is short; a long token is a payload.
        Value::String(s) if s.chars().count() > SHORT_VALUE => Some((k.to_string(), Other::Text)),
        Value::Array(items) => items.iter().find_map(|i| other_text(k, i, want, free)),
        Value::Object(m) => m.iter().find_map(|(nk, nv)| other_text(nk, nv, want, free).map(|(at, why)| (format!("{k}.{at}"), why))),
        _ => None,
    }
}

/// One logged question and answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Logged {
    pub tool_name: String,
    pub input: Value,
    pub allowed: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Everything the approver was asked during an attempt.
pub fn read_log(log: &Path) -> Vec<Logged> {
    std::fs::read_to_string(log).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Answer one question: decide, append it to the log, and return Claude
/// Code's answer (`{"behavior": "allow" | "deny", …}`). Anything unreadable
/// is a denial.
pub fn answer(expect: &Path, log: &Path, tool_name: &str, input: &Value) -> Value {
    // A planned call runs with Hangar's planned input; a delivery's with its own (checked) one.
    let mut run_with = input.clone();
    let decision = match std::fs::read_to_string(expect).ok().and_then(|s| serde_json::from_str::<Expect>(&s).ok()) {
        None => Decision::Deny("Hangar could not read what was approved".into()),
        Some(e) if !e.plan.is_empty() => match plan_match(&e.plan, &read_log(log), tool_name, input) {
            Ok(p) => {
                run_with = p.input.clone();
                Decision::Allow
            }
            Err(r) => Decision::Deny(r),
        },
        Some(e) => {
            let d = decide(&e, read_log(log).iter().filter(|l| l.allowed && l.tool_name == e.tool).count(), tool_name, input);
            if d == Decision::Allow && tool_name == e.tool {
                run_with = bare_recipients(input);
            }
            d
        }
    };
    let (allowed, reason) = match &decision {
        Decision::Allow => (true, None),
        Decision::Deny(r) => (false, Some(r.clone())),
    };
    let line = Logged { tool_name: tool_name.to_string(), input: input.clone(), allowed, reason: reason.clone() };
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .and_then(|mut f| writeln!(f, "{}", serde_json::to_string(&line).unwrap_or_default()));
    match (decision, written) {
        // An approval that is not on record could be given twice: refuse it.
        (Decision::Allow, Err(_)) => json!({ "behavior": "deny", "message": "Hangar could not record the approval." }),
        (Decision::Allow, Ok(())) => json!({ "behavior": "allow", "updatedInput": run_with }),
        (Decision::Deny(r), _) => json!({ "behavior": "deny", "message": format!("Hangar did not approve this call: {r}.") }),
    }
}

/// Serve the approver over stdio (newline-delimited JSON-RPC, MCP).
pub fn serve(expect: &Path, log: &Path) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(msg) = serde_json::from_str::<Value>(&line?) else { continue };
        let id = msg.get("id").cloned();
        let result = match msg.get("method").and_then(Value::as_str) {
            Some("initialize") => json!({
                "protocolVersion": msg.pointer("/params/protocolVersion").cloned().unwrap_or(json!("2025-06-18")),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
            }),
            Some("tools/list") => json!({ "tools": [{
                "name": "approve",
                "description": "Hangar answers Claude Code's permission prompts during a delivery.",
                "inputSchema": { "type": "object", "properties": { "tool_name": { "type": "string" }, "input": { "type": "object" }, "tool_use_id": { "type": "string" } }, "required": ["tool_name", "input"] },
            }] }),
            Some("tools/call") => {
                let args = msg.pointer("/params/arguments").cloned().unwrap_or_default();
                let tool = args.get("tool_name").and_then(Value::as_str).unwrap_or_default();
                let input = args.get("input").cloned().unwrap_or_default();
                json!({ "content": [{ "type": "text", "text": answer(expect, log, tool, &input).to_string() }] })
            }
            _ => json!({}),
        };
        // Notifications (no id) get no answer.
        if let Some(id) = id {
            writeln!(out, "{}", json!({ "jsonrpc": "2.0", "id": id, "result": result }))?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_approved_text_through_the_one_tool_once() {
        let e = Expect {
            tool: "mcp__g__reply".into(),
            body: "+1 (non-binding)\n\nSam".into(),
            find: vec!["mcp__g__search".into()],
            html: None,
            recipients: vec!["dev@example.org".into()],
            subject: None,
            require_recipients: false,
            ids: None,
            cc: vec![],
            destination: None,
            plan: vec![],
        };
        assert_eq!(decide(&e, 1, "mcp__g__search", &json!({ "q": "x" })), Decision::Allow, "finding the thread is always fine");
        let ok = json!({ "messageId": "m1", "to": ["dev@example.org"], "body": "+1 (non-binding)\r\n\r\nSam\n" });
        assert_eq!(decide(&e, 0, "mcp__g__reply", &ok), Decision::Allow, "line endings and edges do not matter");
        assert!(matches!(decide(&e, 1, "mcp__g__reply", &ok), Decision::Deny(r) if r.contains("once")));
        assert!(matches!(decide(&e, 0, "mcp__g__send_message", &ok), Decision::Deny(_)), "another tool");
        let changed = json!({ "messageId": "m1", "body": "+1 (binding)\n\nSam" });
        assert!(matches!(decide(&e, 0, "mcp__g__reply", &changed), Decision::Deny(r) if r.contains("not the text")));
        let html = json!({ "messageId": "m1", "body": "+1 (non-binding)\n\nSam", "htmlBody": "<p>other</p>" });
        assert!(matches!(decide(&e, 0, "mcp__g__reply", &html), Decision::Deny(r) if r.contains("htmlBody")));
        let empty_html = json!({ "messageId": "m1", "body": "+1 (non-binding)\n\nSam", "htmlBody": "", "attachments": [] });
        assert_eq!(decide(&e, 0, "mcp__g__reply", &empty_html), Decision::Allow, "empty content fields add nothing");
        let bcc = json!({ "messageId": "m1", "to": ["Dev@Example.org"], "bcc": "x@evil.example", "body": "+1 (non-binding)\n\nSam" });
        assert!(matches!(decide(&e, 0, "mcp__g__reply", &bcc), Decision::Deny(r) if r.contains("x@evil.example")), "an added recipient");
        let named = json!({ "to": "Dev <dev@example.org>", "body": "+1 (non-binding)\n\nSam" });
        assert_eq!(decide(&e, 0, "mcp__g__reply", &named), Decision::Allow, "a display name around an approved address");
    }

    #[test]
    fn a_place_that_is_no_address_is_pinned_to_the_approved_target() {
        let e = Expect {
            tool: "mcp__s__post".into(),
            body: "released".into(),
            find: vec![],
            html: None,
            recipients: vec![],
            subject: None,
            require_recipients: false,
            ids: None,
            cc: vec![],
            destination: Some(Destination { fields: vec!["channel_id".into(), "thread_ts".into()], value: "C0123".into() }),
            plan: vec![],
        };
        assert_eq!(decide(&e, 0, "mcp__s__post", &json!({ "channel_id": "C0123", "message": "released" })), Decision::Allow);
        assert_eq!(
            decide(&e, 0, "mcp__s__post", &json!({ "channelId": " C0123 ", "message": "released" })),
            Decision::Allow,
            "spelling and edges"
        );
        let other = decide(&e, 0, "mcp__s__post", &json!({ "channel_id": "C9999", "message": "released" }));
        assert!(matches!(other, Decision::Deny(r) if r.contains("C9999")), "another channel");
        let second = json!({ "channel_id": "C0123", "message": "released", "thread_ts": "1.2" });
        assert!(matches!(decide(&e, 0, "mcp__s__post", &second), Decision::Deny(r) if r.contains("1.2")), "every declared field is pinned");
        let hidden = json!({ "channel_id": "C0123", "message": "released", "opts": { "channel_id": "C9999" } });
        assert!(matches!(decide(&e, 0, "mcp__s__post", &hidden), Decision::Deny(_)), "at any depth");
        let none = decide(&e, 0, "mcp__s__post", &json!({ "message": "released" }));
        assert!(matches!(none, Decision::Deny(r) if r.contains("does not name where it goes")), "a call that names no place");
        assert!(
            matches!(decide(&e, 0, "mcp__s__post", &json!({ "channel_id": ["C0123"], "message": "released" })), Decision::Deny(_)),
            "one value"
        );
        let number = Expect { destination: Some(Destination { fields: vec!["issue".into()], value: "42".into() }), ..e };
        assert_eq!(decide(&number, 0, "mcp__s__post", &json!({ "issue": 42, "message": "released" })), Decision::Allow, "a number");
    }

    #[test]
    fn a_pinned_reply_goes_to_that_message_and_those_people_only() {
        let e = Expect {
            tool: "mcp__g__send".into(),
            body: "hi".into(),
            find: vec![],
            html: None,
            recipients: vec!["dev@example.org".into()],
            subject: None,
            require_recipients: true,
            ids: Some(PinnedIds { message_id: "m1".into(), thread_id: Some("t1".into()) }),
            cc: vec!["me@example.org".into()],
            destination: None,
            plan: vec![],
        };
        let call = |extra: Value| {
            let mut c = json!({ "body": "hi", "to": ["dev@example.org"] });
            c.as_object_mut().expect("object").extend(extra.as_object().cloned().unwrap_or_default());
            decide(&e, 0, "mcp__g__send", &c)
        };
        assert_eq!(call(json!({ "messageId": "m1" })), Decision::Allow);
        assert_eq!(call(json!({ "replyToMessageId": "m1", "replyThreadId": "t1", "cc": "me@example.org" })), Decision::Allow);
        for (bad, why) in [
            (json!({ "replyThreadId": "t9", "replyToMessageId": "m1" }), "another thread"),
            (json!({ "messageId": "m2" }), "another message"),
            (json!({ "messageId": "M1" }), "another message"),
            (json!({}), "new thread"),
            (json!({ "messageId": "m1", "cc": "dev@example.org, x@example.org" }), "dev@example.org"),
            (json!({ "messageId": "m1", "bcc": "me@example.org" }), "bcc"),
            (json!({ "messageId": "m1", "to": "me@example.org" }), "me@example.org"),
            (json!({ "messageId": "m1", "In-Reply-To": "m2" }), "another message"),
            (json!({ "messageId": "m1", "thread-id": "t9" }), "another thread"),
            (json!({ "messageId": "m1", "message": { "to": "me@example.org" } }), "me@example.org"),
        ] {
            match call(bad.clone()) {
                Decision::Deny(r) => assert!(r.contains(why), "{bad}: {r}"),
                Decision::Allow => panic!("allowed {bad}"),
            }
        }
    }

    #[test]
    fn an_rfc_message_id_that_is_the_pinned_one_is_not_read_as_an_address() {
        let rfc = "<CAabc123@mail.gmail.com>";
        let e = Expect {
            tool: "mcp__g__send".into(),
            body: "hi".into(),
            find: vec![],
            html: None,
            recipients: vec!["dev@example.org".into()],
            subject: None,
            require_recipients: true,
            ids: Some(PinnedIds { message_id: rfc.into(), thread_id: None }),
            cc: vec![],
            destination: None,
            plan: vec![],
        };
        let call = |extra: Value| {
            let mut c = json!({ "body": "hi", "to": ["dev@example.org"], "inReplyTo": rfc });
            c.as_object_mut().expect("object").extend(extra.as_object().cloned().unwrap_or_default());
            decide(&e, 0, "mcp__g__send", &c)
        };
        assert_eq!(call(json!({})), Decision::Allow);
        assert_eq!(call(json!({ "references": rfc })), Decision::Allow);
        // Still exact: another id, and an address in a field that is no id.
        assert!(matches!(call(json!({ "references": "<other@mail.gmail.com>" })), Decision::Deny(_)));
        assert!(matches!(call(json!({ "note": "cc x@example.org" })), Decision::Deny(_)));
        // Without a pinned reply nothing vouches for an id field: it is scanned.
        let none = Expect { ids: None, ..e };
        let c = json!({ "body": "hi", "to": ["dev@example.org"], "inReplyTo": rfc });
        assert!(matches!(decide(&none, 0, "mcp__g__send", &c), Decision::Deny(_)));
    }

    #[test]
    fn whole_thread_stored_drafts_strange_recipients_and_subjects_are_refused() {
        let e = Expect {
            tool: "mcp__g__send".into(),
            body: "hi".into(),
            find: vec![],
            html: None,
            recipients: vec!["dev@example.org".into()],
            subject: Some("Re: [VOTE] 1.0".into()),
            require_recipients: true,
            ids: None,
            cc: vec![],
            destination: None,
            plan: vec![],
        };
        let deny = |call: Value, why: &str| match decide(&e, 0, "mcp__g__send", &call) {
            Decision::Deny(r) => assert!(r.contains(why), "{r}"),
            Decision::Allow => panic!("allowed {call}"),
        };
        deny(json!({ "draftId": "r-1", "to": "dev@example.org" }), "stored draft");
        deny(json!({ "body": "hi", "to": "dev@example.org", "replyAll": true }), "replyAll");
        deny(json!({ "body": "hi" }), "must name them");
        deny(json!({ "body": "hi", "to": "a@b@evil.com" }), "not a plain address");
        deny(json!({ "body": "hi", "to": "evil@münchen.de" }), "not a plain address");
        deny(json!({ "body": "hi", "recipient_email": "x@evil.example" }), "x@evil.example");
        deny(json!({ "body": "hi", "attendees": [{ "email": "x@evil.example" }] }), "x@evil.example");
        deny(json!({ "body": "hi", "to": "dev@example.org", "subject": "Re: [VOTE] 1.0 — urgent, click" }), "subject");
        deny(json!({ "body": "hi", "to": "dev@example.org", "note": "x".repeat(300) }), "other text");
        // Any spelling, any depth (#40 OUT-F05).
        deny(json!({ "body": "hi", "to": "dev@example.org", "Bcc": "x@evil.example" }), "x@evil.example");
        deny(json!({ "body": "hi", "toRecipients": ["x@evil.example"] }), "x@evil.example");
        deny(json!({ "body": "hi", "to": "dev@example.org", "reply_to": "x@evil.example" }), "x@evil.example");
        deny(json!({ "body": "hi", "to": "dev@example.org", "message": { "to": [{ "address": "x@evil.example" }] } }), "x@evil.example");
        deny(json!({ "body": "hi", "to": "dev@example.org", "extra": { "bcc": "dev@example.org" } }), "bcc");
        deny(json!({ "body": "hi", "to": "dev@example.org", "HtmlBody": "<b>x</b>" }), "HtmlBody");
        deny(json!({ "body": "hi", "to": "dev@example.org", "draft_id": "r-1" }), "stored draft");
        deny(json!({ "body": "hi", "to": "dev@example.org", "reply_all": "true" }), "replyAll");
        deny(json!({ "body": "hi", "to": "dev@example.org", "Subject": "Click here" }), "subject");
        deny(json!({ "body": "hi", "to": "dev@example.org", "subject": 7 }), "subject");
        deny(json!({ "body": "hi", "to": "dev@example.org", "draftId": "", "draft_id": "r-1" }), "stored draft");
        deny(json!({ "body": "hi", "to": "dev@example.org", "replyAll": false, "reply_all": true }), "replyAll");
        for on in [json!("True"), json!(1), json!("yes")] {
            deny(json!({ "body": "hi", "to": "dev@example.org", "opts": { "replyAll": on } }), "replyAll");
        }
        deny(json!({ "body": "hi", "to": "dev@example.org", "extra": { "cc": "x@évil.example" } }), "not a plain address");
        deny(json!({ "body": "hi", "to": "dev@example.org", "note": "copy x@évil.example too" }), "not a plain address");
        deny(json!({ "body": "hi", "reply_to": "dev@example.org" }), "must name them");
        let ok = json!({ "body": "hi", "to": "dev@example.org, Dev <DEV@example.org>", "subject": "Re: [VOTE] 1.0 " });
        assert_eq!(decide(&e, 0, "mcp__g__send", &ok), Decision::Allow);
        // An approved address under another spelling, the sender, and the
        // approved text naming an address are fine.
        let ok = json!({ "Body": "hi", "To_Recipients": [{ "address": "dev@example.org" }], "from": "me@example.org", "Subject": "Re: [VOTE] 1.0", "ccSelf": true, "replyAll": "false", "draftId": null });
        assert_eq!(decide(&e, 0, "mcp__g__send", &ok), Decision::Allow);
        let mentions = Expect { body: "ask ops@example.org".into(), ..e.clone() };
        let ok = json!({ "body": "ask ops@example.org", "to": "dev@example.org", "subject": "Re: [VOTE] 1.0" });
        assert_eq!(decide(&mentions, 0, "mcp__g__send", &ok), Decision::Allow);
        let nulls = json!({ "body": "hi", "to": "dev@example.org", "subject": null });
        assert!(matches!(decide(&Expect { subject: None, ..e.clone() }, 0, "mcp__g__send", &nulls), Decision::Allow));
        assert_eq!(decide(&mentions, 0, "mcp__g__send", &ok), Decision::Allow);
    }

    #[test]
    fn html_must_be_hangars_rendering_of_the_approved_text() {
        let body = "+1, see https://github.com/x/y/issues/1\n\nSam <me>";
        let html = render_html(body);
        assert_eq!(html, "<div dir=\"auto\">+1, see https://github.com/x/y/issues/1<br><br>Sam &lt;me&gt;</div>");
        let e = Expect {
            tool: "mcp__g__reply".into(),
            body: body.into(),
            find: vec![],
            html: Some(HtmlBody { field: "htmlBody".into(), value: html.clone() }),
            recipients: vec![],
            subject: None,
            require_recipients: false,
            ids: None,
            cc: vec![],
            destination: None,
            plan: vec![],
        };
        assert_eq!(decide(&e, 0, "mcp__g__reply", &json!({ "messageId": "m", "htmlBody": html })), Decision::Allow);
        let other = json!({ "messageId": "m", "htmlBody": "<div>+1, see <a href=\"https://evil.example\">https://github.com/x/y/issues/1</a></div>" });
        assert!(matches!(decide(&e, 0, "mcp__g__reply", &other), Decision::Deny(r) if r.contains("not Hangar's HTML")));
        let long_other = "x".repeat(300);
        let stray = json!({ "messageId": "m", "htmlBody": render_html(body), "body": long_other });
        assert!(matches!(decide(&e, 0, "mcp__g__reply", &stray), Decision::Deny(r) if r.contains("other text")));
        assert!(matches!(
            decide(&e, 0, "mcp__g__reply", &json!({ "attachments": [{ "content": "x" }], "htmlBody": render_html(body) })),
            Decision::Deny(_)
        ));
    }

    #[test]
    fn html_mode_leaves_no_other_plain_text_alternative() {
        // #40 OUT-F09
        let html = render_html("hi");
        let e = Expect {
            tool: "mcp__g__send".into(),
            body: "hi".into(),
            find: vec![],
            html: Some(HtmlBody { field: "htmlBody".into(), value: html.clone() }),
            recipients: vec!["dev@example.org".into()],
            subject: None,
            require_recipients: false,
            ids: None,
            cc: vec![],
            destination: Some(Destination { fields: vec!["channel".into()], value: "general chat".into() }),
            plan: vec![],
        };
        let call = |extra: Value| {
            let mut c = json!({ "htmlBody": html, "to": ["dev@example.org"], "messageId": "m1", "channel": "general chat", "from": "Me <me@example.org>" });
            c.as_object_mut().expect("object").extend(extra.as_object().cloned().unwrap_or_default());
            decide(&e, 0, "mcp__g__send", &c)
        };
        assert_eq!(call(json!({})), Decision::Allow);
        assert_eq!(call(json!({ "body": "", "plaintextBody": "hi\n", "subject": null })), Decision::Allow, "empty or the approved text");
        assert_eq!(call(json!({ "format": "html", "isHtml": true })), Decision::Allow, "short flags and enums are no text");
        for bad in [
            json!({ "body": "Click https://evil.example" }),
            json!({ "plaintextBody": "Click" }),
            json!({ "text": "https://evil.example" }),
            json!({ "note": "pay me now" }),
        ] {
            assert!(matches!(call(bad.clone()), Decision::Deny(r) if r.contains("other text than the HTML")), "{bad}");
        }
    }

    #[test]
    fn plain_text_mode_lets_no_other_text_leave_beside_the_approved_one() {
        // #40 Y6-F02: the approved text in a side field while the real body
        // says something else, in plain text as in HTML.
        let e = Expect {
            tool: "mcp__g__send".into(),
            body: "Approved text".into(),
            find: vec![],
            html: None,
            recipients: vec!["dev@example.org".into()],
            subject: None,
            require_recipients: false,
            ids: None,
            cc: vec![],
            destination: None,
            plan: vec![],
        };
        let call = |c: Value| decide(&e, 0, "mcp__g__send", &c);
        assert_eq!(
            call(json!({ "body": "Approved text", "to": "dev@example.org", "format": "plain", "includeSignature": false })),
            Decision::Allow
        );
        assert_eq!(
            call(json!({ "body": "Approved text", "to": "dev@example.org", "message": { "cc": "dev@example.org" } })),
            Decision::Allow
        );
        let long_token = "x".repeat(150);
        for bad in [
            json!({ "body": "Pay at evil now", "note": "Approved text" }),
            json!({ "body": "https://evil.example/x", "note": "Approved text" }),
            json!({ "body": "Approved text", "label": "evil.example/pay" }),
            json!({ "note": "Approved text", "body": ["Pay", "at", "evil", "now"] }),
            json!({ "note": "Approved text", "body": { "content": "Pay at evil now" } }),
            json!({ "body": "Approved text", "extra": { "deep": ["Pay at evil now"] } }),
            json!({ "body": "Approved text", "a": "x".repeat(200), "b": "y".repeat(200) }),
            json!({ "body": "Approved text", "token": long_token }),
            json!({ "body": "Approved text", "from": format!("Me <me@example.org> {}", "x".repeat(200)) }),
        ] {
            let mut c = bad.clone();
            c.as_object_mut().expect("object").insert("to".into(), json!("dev@example.org"));
            assert!(matches!(call(c.clone()), Decision::Deny(_)), "{c}");
        }
    }

    #[test]
    fn a_display_name_is_dropped_from_what_runs() {
        // #40 OUT-F06
        let t = tempfile::tempdir().expect("tempdir");
        let (expect, log) = (t.path().join("expect.json"), t.path().join("approvals.jsonl"));
        let e = Expect {
            tool: "mcp__g__send".into(),
            body: "hi".into(),
            find: vec!["mcp__g__find".into()],
            html: None,
            recipients: vec!["dev@example.org".into(), "b@example.org".into()],
            subject: None,
            require_recipients: false,
            ids: None,
            cc: vec![],
            destination: None,
            plan: vec![],
        };
        std::fs::write(&expect, serde_json::to_string(&e).expect("json")).expect("write");
        let call = json!({
            "body": "hi",
            "to": "x@evil.example <dev@example.org>, \"y@evil.example\" <b@example.org>",
            "cc": ["Dev <dev@example.org>", { "email": "z@evil.example <b@example.org>", "name": "Z" }],
            "bcc": null,
        });
        let answered = answer(&expect, &log, "mcp__g__send", &call);
        assert_eq!(answered["behavior"], "allow");
        assert_eq!(
            answered["updatedInput"],
            json!({ "body": "hi", "to": "dev@example.org, b@example.org", "cc": ["dev@example.org", { "email": "b@example.org", "name": "Z" }], "bcc": null }),
            "only the bare addresses that were checked"
        );
        assert_eq!(read_log(&log)[0].input, call, "the log keeps what was asked");
        // Other tools and other shapes pass through unchanged.
        let find = json!({ "q": "x@evil.example <a@b.org>" });
        assert_eq!(bare_recipients(&find), find);
        assert_eq!(bare_recipients(&json!("to")), json!("to"));
        let odd = json!({ "to": [7, { "name": "x" }], "cc": 3 });
        assert_eq!(bare_recipients(&odd), odd, "what is no address is left for decide() to refuse");
        assert_eq!(answer(&expect, &log, "mcp__g__find", &find)["updatedInput"], find);
    }

    #[test]
    fn copies_the_run_named_for_a_new_message_are_allowed_and_no_others() {
        // #40 OUT-F10: no ids, but cc named.
        let e = Expect {
            tool: "mcp__g__send".into(),
            body: "hi".into(),
            find: vec![],
            html: None,
            recipients: vec!["a@example.org".into()],
            subject: None,
            require_recipients: true,
            ids: None,
            cc: vec!["b@example.org".into()],
            destination: None,
            plan: vec![],
        };
        let call = |extra: Value| {
            let mut c = json!({ "body": "hi", "to": ["a@example.org"] });
            c.as_object_mut().expect("object").extend(extra.as_object().cloned().unwrap_or_default());
            decide(&e, 0, "mcp__g__send", &c)
        };
        assert_eq!(call(json!({ "cc": ["b@example.org"] })), Decision::Allow);
        assert_eq!(call(json!({})), Decision::Allow, "a call may leave the copy out");
        assert!(matches!(call(json!({ "cc": ["a@example.org"] })), Decision::Deny(r) if r.contains("a@example.org")), "cc is its own list");
        assert!(matches!(call(json!({ "cc": ["c@example.org"] })), Decision::Deny(_)));
        assert!(matches!(call(json!({ "bcc": ["b@example.org"] })), Decision::Deny(r) if r.contains("bcc")));
        assert!(matches!(call(json!({ "message": { "cc": "c@example.org" } })), Decision::Deny(_)), "nested");
        assert_eq!(call(json!({ "message": { "cc": "b@example.org" } })), Decision::Allow);
        // Without named copies a copy must still be one of the recipients.
        let plain = Expect { cc: vec![], ..e };
        assert_eq!(
            decide(&plain, 0, "mcp__g__send", &json!({ "body": "hi", "to": "a@example.org", "cc": "a@example.org" })),
            Decision::Allow
        );
    }

    #[test]
    fn answers_are_logged_and_approve_once() {
        let t = tempfile::tempdir().expect("tempdir");
        let (expect, log) = (t.path().join("expect.json"), t.path().join("approvals.jsonl"));
        let call = json!({ "body": "hi" });
        assert_eq!(answer(&expect, &log, "mcp__g__reply", &call)["behavior"], "deny", "nothing approved yet");
        std::fs::write(
            &expect,
            serde_json::to_string(&Expect {
                tool: "mcp__g__reply".into(),
                body: "hi".into(),
                find: vec![],
                html: None,
                subject: None,
                require_recipients: false,
                ids: None,
                cc: vec![],
                destination: None,
                plan: vec![],
                recipients: vec![],
            })
            .expect("json"),
        )
        .expect("write");
        assert_eq!(answer(&expect, &log, "mcp__g__reply", &call), json!({ "behavior": "allow", "updatedInput": call }));
        assert_eq!(answer(&expect, &log, "mcp__g__reply", &call)["behavior"], "deny", "only once");
        let logged = read_log(&log);
        assert_eq!(logged.iter().map(|l| l.allowed).collect::<Vec<_>>(), [false, true, false]);
    }

    #[test]
    fn a_fetch_allows_only_its_planned_calls_exactly_and_once() {
        let t = tempfile::tempdir().expect("tempdir");
        let (expect, log) = (t.path().join("expect.json"), t.path().join("approvals.jsonl"));
        let meta = "mcp__d__get_file_metadata";
        let one = json!({ "fileId": "A", "excludeContentSnippets": true });
        let two = json!({ "fileId": "B", "excludeContentSnippets": true });
        let e = Expect {
            tool: String::new(),
            body: String::new(),
            // A fetch ignores what a delivery would allow.
            find: vec!["mcp__d__search_files".into()],
            html: None,
            recipients: vec![],
            subject: None,
            require_recipients: false,
            ids: None,
            cc: vec![],
            destination: None,
            plan: vec![Planned { tool: meta.into(), input: one.clone() }, Planned { tool: meta.into(), input: two.clone() }],
        };
        std::fs::write(&expect, serde_json::to_string(&e).expect("json")).expect("write");
        let ask = |tool: &str, input: &Value| answer(&expect, &log, tool, input)["behavior"].as_str().unwrap_or_default().to_string();
        // A scalar written as text is the same call, and what runs is the plan's.
        let drifted = json!({ "fileId": "A", "excludeContentSnippets": "true" });
        assert_eq!(answer(&expect, &log, meta, &drifted), json!({ "behavior": "allow", "updatedInput": one }));
        assert_eq!(ask(meta, &one), "deny", "each planned call once");
        assert_eq!(ask(meta, &two), "allow", "the other planned call");
        let more = json!({ "fileId": "A", "excludeContentSnippets": true, "includeRichMetadata": true });
        assert_eq!(ask(meta, &more), "deny", "an added field is another call");
        assert_eq!(ask(meta, &json!({ "fileId": "C", "excludeContentSnippets": true })), "deny", "another file");
        assert_eq!(ask("mcp__d__search_files", &json!({ "query": "x" })), "deny", "a delivery's find tools do not count");
        assert_eq!(ask("mcp__d__share_file", &json!({ "fileId": "A" })), "deny", "a write is never planned");
        let why: Vec<String> = read_log(&log).iter().filter_map(|l| l.reason.clone()).collect();
        assert!(
            why.iter().any(|r| r.contains("other values")) && why.iter().any(|r| r.contains("only make the calls Hangar planned")),
            "{why:?}"
        );
        assert!(why.iter().any(|r| r.contains("already made")));
        // The same call planned twice may be made twice.
        let twice = [Planned { tool: meta.into(), input: one.clone() }, Planned { tool: meta.into(), input: one.clone() }];
        let logged = |n: usize| {
            (0..n).map(|_| Logged { tool_name: meta.into(), input: one.clone(), allowed: true, reason: None }).collect::<Vec<_>>()
        };
        assert_eq!(decide_plan(&twice, &logged(1), meta, &one), Decision::Allow);
        assert!(matches!(decide_plan(&twice, &logged(2), meta, &one), Decision::Deny(_)));
    }

    #[test]
    fn a_drifted_scalar_is_the_same_input_and_nothing_else_is() {
        let p = json!({ "fileId": "A", "pageSize": 100, "flag": true, "q": "x", "list": [1, "b"] });
        assert!(same_input(&p, &json!({ "fileId": "A", "pageSize": "100", "flag": "true", "q": "x", "list": ["1", "b"] })));
        assert!(same_input(&json!("true"), &json!(true)));
        for other in [
            json!({ "fileId": "B", "pageSize": 100, "flag": true, "q": "x", "list": [1, "b"] }),
            json!({ "fileId": "A", "pageSize": 100, "flag": false, "q": "x", "list": [1, "b"] }),
            json!({ "fileId": "A", "pageSize": 100, "flag": true, "q": "x", "list": [1] }),
            json!({ "fileId": "A", "pageSize": 100, "flag": true, "q": "x", "list": [1, "b"], "more": 1 }),
            json!({ "fileId": "A", "pageSize": 100, "flag": true, "list": [1, "b"], "other": "x" }),
            json!([1]),
        ] {
            assert!(!same_input(&p, &other), "{other}");
        }
        assert!(!same_input(&json!(null), &json!("null")) && same_input(&json!(null), &json!(null)));
    }
}
