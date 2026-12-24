//! A history of the changes made through Hangar to one automation's or one
//! action's files (#14 slice 18), read from the audit log's `definition.*`
//! entries. Pure: which element a row belongs to, who made it, and the
//! change in words. Text an entry carries (a learned rule, a problem) is
//! cut and returned as plain text, never rendered.

use serde_json::Value;

use crate::model::AuditEntry;

/// The audit actions a history shows.
pub const ACTION_PREFIX: &str = "definition.";
/// The Actions page's element: every action, and `actions.yaml` as a whole.
pub const ALL_ACTIONS: &str = "action:*";
/// The changes a history shows; others (a kept description) change no file.
pub const SHOWN: &[&str] = &[
    "definition.evolved",
    "definition.reverted",
    "definition.tuned",
    "definition.untuned",
    "definition.granted",
    "definition.tightened",
    "definition.limit_raised",
    "definition.agent_changed",
    "definition.fixed",
    "definition.fix_undone",
    "definition.tagged",
    "definition.described",
    "change.applied",
    "change.reverted",
    "change.rolled_back",
    "change.shared",
    "change.unshared",
    "send_after.changed",
    "send_after.undone",
];
/// The audit actions of Change… (#83), which a history shows beside the `definition.` ones.
pub const CHANGE_PREFIX: &str = "change.";
/// The audit actions of send unless you stop it (#75, #85), which a history shows too.
pub const SEND_AFTER_PREFIX: &str = "send_after.";
/// Rows per page.
pub const PAGE: usize = 50;
/// The longest text a row carries.
const MAX_TEXT: usize = 200;

/// Where a row's owner comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// `automation:<id>` or `action:<id>`.
    Element(String),
    /// A proposal or suggestion to look up in the store.
    Lookup(&'static str, String),
    /// Nothing names one.
    Unknown,
}

/// `automation:<id>` for a plain id; `automation:` and `action:` ids stay.
pub fn element(id: &str) -> String {
    if id.starts_with("automation:") || id.starts_with("action:") || id.starts_with("home:") {
        id.to_string()
    } else {
        format!("automation:{id}")
    }
}

/// The automation a home-relative file belongs to, by path segment.
pub fn file_owner(file: &str) -> Option<String> {
    let f = file.trim_start_matches("./").replace('\\', "/");
    let mut parts = f.split('/');
    (parts.next() == Some(crate::layout::AUTOMATIONS_DIR))
        .then(|| parts.next())
        .flatten()
        .filter(|id| !id.is_empty() && parts.next().is_some())
        .map(|id| format!("automation:{id}"))
}

fn text<'a>(d: &'a Value, k: &str) -> Option<&'a str> {
    d.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// Which element an entry belongs to, in order: the detail's `element` or
/// `automation`; an `automation:`/`action:` subject; a proposal or
/// suggestion to look up; the file's automation folder. `actions.yaml`
/// alone names no action.
pub fn owner(e: &AuditEntry) -> Owner {
    if let Some(id) = text(&e.detail, "element").or_else(|| text(&e.detail, "automation")) {
        return Owner::Element(element(id));
    }
    if e.subject.starts_with("automation:") || e.subject.starts_with("action:") {
        return Owner::Element(e.subject.clone());
    }
    if let Some(id) = e.subject.strip_prefix("proposal:") {
        return Owner::Lookup("proposal", id.to_string());
    }
    if let Some(id) = e.subject.strip_prefix("suggestion:") {
        return Owner::Lookup("suggestion", id.to_string());
    }
    if let Some(f) = text(&e.detail, "file") {
        if let Some(a) = file_owner(f) {
            return Owner::Element(a);
        }
        // The whole actions file (a fix of it): its page, not one action.
        if f == crate::layout::ACTIONS_FILE {
            return Owner::Element(ALL_ACTIONS.into());
        }
    }
    Owner::Unknown
}

/// Who made the change: `you`, `auto` (Hangar with `auto: low`), `startup`
/// (your click, written when Hangar started again), or `hangar`.
pub fn by(e: &AuditEntry) -> &'static str {
    match e.actor.as_str() {
        "me" => "you",
        _ if e.detail.get("auto").and_then(Value::as_bool) == Some(true) => "auto",
        _ if e.detail.get("after_stop").and_then(Value::as_bool) == Some(true) => "startup",
        _ => "hangar",
    }
}

/// `s` cut to [`MAX_TEXT`] characters on one line.
pub fn cut(s: &str) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= MAX_TEXT { one } else { format!("{}…", one.chars().take(MAX_TEXT - 1).collect::<String>()) }
}

/// A facet in words.
fn facet_words(f: &str) -> String {
    match f {
        "trigger.schedule" => "Schedule".into(),
        "trigger.routine" => "Schedule (from your routine)".into(),
        "alerts.digest" => "Digest time".into(),
        "lifecycle.stale_after_days" => "Case reminder (days)".into(),
        "executor.model" => "Model".into(),
        "executor.max_budget_usd" => "Run cap".into(),
        "timeout_secs" => "Timeout".into(),
        "limits.cost.soft" => "Soft cost limit".into(),
        "limits.time.soft" => "Soft time limit".into(),
        _ => match f.strip_prefix("capabilities.connectors.") {
            Some(c) => format!("Connector level: {c}"),
            None if f.starts_with("alerts.quiet") => {
                format!("Quiet hours{}", crate::rhythm::target_of(f).map_or_else(String::new, |t| format!(": {t}")))
            }
            None => match f.strip_prefix("action.contract.") {
                Some(k) => format!("Contract rule {k}"),
                None => f.to_string(),
            },
        },
    }
}

fn from_to(d: &Value) -> String {
    match (d.get("from"), d.get("to")) {
        (Some(a), Some(b)) => format!("{} → {}", scalar(a), scalar(b)),
        _ => String::new(),
    }
}

/// `from → to`, in words for a soft limit (stored in cents or seconds, #25).
fn from_to_of(d: &Value) -> String {
    let kind = text(d, "facet").and_then(crate::limits::Kind::of_facet);
    if text(d, "facet") == Some(crate::routine::FACET) {
        // A routine's values are the whole `trigger:` entry: the schedule is in words, anything else is by hand.
        let side = |k: &str| match text(d, k).and_then(crate::routine::cron_of_entry) {
            Some(cron) => crate::routine::words(cron),
            None => "started by hand".to_string(),
        };
        return format!("{} → {}", side("from"), side("to"));
    }
    if let Some(facet) = text(d, "facet").filter(|f| f.starts_with("alerts.")) {
        let side = |k: &str| crate::rhythm::value_words(facet, text(d, k).unwrap_or(""));
        return format!("{} → {}", side("from"), side("to"));
    }
    let as_words = |k: &str| d.get(k).and_then(|v| v.as_str()?.parse::<u64>().ok());
    match (kind, as_words("from"), as_words("to")) {
        (Some(k), Some(a), Some(b)) => format!("{} → {}", k.words(a), k.words(b)),
        _ => from_to(d),
    }
}

fn scalar(v: &Value) -> String {
    cut(&v.as_str().map_or_else(|| v.to_string(), String::from))
}

/// The change in words.
pub fn words(e: &AuditEntry) -> String {
    let d = &e.detail;
    let s = |k: &str| text(d, k).map(cut).unwrap_or_default();
    let n = |k: &str| d.get(k).and_then(Value::as_u64).unwrap_or(0);
    match e.action.as_str() {
        "change.applied" => {
            let files = n("files");
            let how = match text(d, "checked") {
                Some("untried") => "applied untried".to_string(),
                Some(c) => c.to_string(),
                None => String::new(),
            };
            let which = if n("included") == n("total") {
                "every change".to_string()
            } else {
                format!("{} of {} changes", n("included"), n("total"))
            };
            let plural = if files == 1 { "" } else { "s" };
            let (offered, ticked) = (n("widening_offered"), n("widening_ticked"));
            return format!(
                "Changed through Change…: “{}” · {files} file{plural} · {which} · {how} · widening offered {offered}, ticked {ticked}",
                s("sentence")
            );
        }
        "change.rolled_back" => {
            let kept = words_list_of(d, "kept");
            return format!("Change rolled back after a stop; kept because you had edited them: {kept}");
        }
        "change.reverted" => return format!("Change undone: “{}”; the files are as before", s("sentence")),
        "change.shared" => {
            let (g, others) = (s("guideline"), n("automations").saturating_sub(1));
            let verb = if d.get("extended").and_then(Value::as_bool) == Some(true) { "added to the shared guideline" } else { "shared as" };
            let who = if others == 0 {
                String::new()
            } else {
                format!(
                    " · {others} other automation{} use{} it too",
                    if others == 1 { "" } else { "s" },
                    if others == 1 { "s" } else { "" }
                )
            };
            return format!("Shared guideline: “{}” {verb} {g}; this automation uses it now{who}", s("sentence"));
        }
        "change.unshared" => return format!("Share undone: “{}”; every file is as before", s("sentence")),
        "send_after.changed" | "send_after.undone" => {
            let undone = e.action == "send_after.undone";
            let delay = |k: &str| d.get(k).and_then(Value::as_u64).map(crate::limits::duration_words);
            let was =
                text(d, "was").and_then(crate::send_after::SendAfterSpec::from_json).map(|w| crate::limits::duration_words(w.delay_secs));
            let (action, off) = (s("action"), d.get("off").and_then(Value::as_bool) == Some(true));
            return match (undone, off) {
                (false, true) => format!("Send unless you stop it turned off for {action}: its drafts wait for you again"),
                (true, true) => {
                    format!("Send unless you stop it turned back on for {action}, after {}", delay("delay_secs").unwrap_or_default())
                }
                (false, false) => format!(
                    "Send unless you stop it, delay of {action}: {} → {}",
                    was.unwrap_or_else(|| "?".into()),
                    delay("delay_secs").unwrap_or_else(|| "?".into())
                ),
                (true, false) => {
                    format!("Send unless you stop it, delay of {action} put back to {}", delay("delay_secs").unwrap_or_default())
                }
            };
        }
        _ => {}
    }
    let base = match e.action.trim_start_matches(ACTION_PREFIX) {
        "evolved" => format!("Rule added: {}", s("rule")),
        "reverted" => format!("Rule reverted: {}", s("rule")),
        "tuned" if text(d, "facet") == Some("analyse.skip") => format!("Hangar stops suggesting: {}", words_list(d)),
        "untuned" if text(d, "facet") == Some("analyse.skip") => format!("Suggesting again: {}", words_list(d)),
        "tuned" => format!("{}: {}", text(d, "facet").map_or_else(|| "A setting".into(), facet_words), from_to_of(d)),
        "untuned" => format!("{} undone: {}", text(d, "facet").map_or_else(|| "A setting".into(), facet_words), from_to_of(d)),
        "granted" => {
            let kind = match text(d, "kind") {
                Some("tools") => "program".to_string(),
                Some("network") => "host".to_string(),
                _ => s("kind"),
            };
            format!("Grant added: {kind} {}", s("value"))
        }
        "tightened" => format!("Default {} → never; kept: {}", text(d, "from").map_or_else(|| "?".into(), cut), words_list_of(d, "kept")),
        "limit_raised" => format!("{} raised: {}", text(d, "field").map_or_else(|| "A limit".into(), facet_words), from_to(d)),
        "agent_changed" => {
            let agent = s("agent");
            let model = s("model");
            format!("AI tool: {agent}{}", if model.is_empty() { String::new() } else { format!(" · {model}") })
        }
        "fixed" => {
            let fixes: Vec<String> =
                d.get("fixes").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(cut).collect();
            if fixes.is_empty() { format!("Fixed with {}'s suggestion", s("source")) } else { format!("Fixed: {}", fixes.join(", then ")) }
        }
        "fix_undone" => format!("Fix undone: {}; the file is as before", words_list_of(d, "fixes")),
        "tagged" => format!("Tags set: {}", words_list_of(d, "tags")),
        "described" => "Description written by Hangar".into(),
        other => cut(other),
    };
    // One of a Fix all safe batch (#74): each fix keeps its own row, and says which batch it was one of.
    match (d.get("batch_n").and_then(Value::as_u64), d.get("batch_of").and_then(Value::as_u64)) {
        (Some(n), Some(of)) => format!("{base} · {n} of {of} in one Fix all safe"),
        _ => base,
    }
}

fn words_list(d: &Value) -> String {
    words_list_of(d, "words")
}

fn words_list_of(d: &Value, k: &str) -> String {
    let v: Vec<String> = d.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(cut).collect();
    if v.is_empty() { "none".into() } else { v.join(", ") }
}

/// The file a row names, as shown: its path inside the element's folder.
pub fn shown_file(e: &AuditEntry) -> Option<String> {
    let f = text(&e.detail, "file")?.trim_start_matches("./").replace('\\', "/");
    let mut parts = f.splitn(3, '/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(crate::layout::AUTOMATIONS_DIR), Some(_), Some(rest)) => Some(rest.to_string()),
        _ => Some(f),
    }
}

/// The proposal or suggestion (or run) a row came from: `(kind, id)`.
pub fn source(e: &AuditEntry) -> Option<(&'static str, String)> {
    if let Some(id) = e.subject.strip_prefix("proposal:") {
        return Some(("proposal", id.to_string()));
    }
    if let Some(id) = e.subject.strip_prefix("suggestion:") {
        return Some(("suggestion", id.to_string()));
    }
    text(&e.detail, "run").map(|r| ("run", r.to_string()))
}

#[cfg(test)]
mod tests;
