//! What waits on the owner besides drafts and suggestions (#28): a held
//! automation, a definition that does not load, a failing health check, a
//! failing alert channel, low disk. Each is computed from what Hangar already
//! records, has one stable key while its cause lasts, and leaves when the
//! cause is gone. Titles are Hangar's own words; text that came from a file
//! or a check is kept to one plain line.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::str_enum;

str_enum! {
    /// The kinds of need, in the order they are shown after critical ones.
    #[derive(PartialOrd, Ord)]
    pub enum NeedKind {
        Held => "held",
        Disk => "disk",
        Problem => "problem",
        Health => "health",
        Channel => "channel",
        /// An autopilot Hangar switched back to approval (#44).
        Autopilot => "autopilot",
        Verify => "verify",
        /// A safety check failed or could not run for the installed version (#42).
        VerifyFailed => "verify_failed",
    }
}

/// One thing waiting on the owner. Serialized with its `seen` (#62), always computed from the row
/// itself, so no view that shows a need can leave it out or send a stale one.
#[derive(Debug, Clone, PartialEq)]
pub struct Need {
    pub kind: NeedKind,
    /// Stable while the cause lasts, and safe in a URL: `held:<id>`,
    /// `problem:<hash>`, `health:<id>`, `health:app`, `channel:<kind>`, `disk`,
    /// `verify:<tool>`.
    pub key: String,
    /// Shown first (a held automation, a nearly full disk).
    pub critical: bool,
    pub automation: Option<String>,
    /// What the row's button acts on: the run that tripped, the problem's
    /// key, the channel, `app`.
    pub subject: Option<String>,
    pub title: String,
    pub detail: String,
    pub href: String,
    pub since: Option<DateTime<Utc>>,
    /// The question this row asks, with Hangar's recommendation (#46).
    pub question: Option<crate::question::Question>,
}

impl Serialize for Need {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;
        let mut s = ser.serialize_struct("Need", 12)?;
        s.serialize_field("kind", &self.kind)?;
        s.serialize_field("key", &self.key)?;
        s.serialize_field("critical", &self.critical)?;
        if let Some(a) = &self.automation {
            s.serialize_field("automation", a)?;
        }
        if let Some(x) = &self.subject {
            s.serialize_field("subject", x)?;
        }
        s.serialize_field("title", &self.title)?;
        s.serialize_field("detail", &self.detail)?;
        s.serialize_field("href", &self.href)?;
        if let Some(x) = &self.since {
            s.serialize_field("since", x)?;
        }
        if let Some(q) = &self.question {
            s.serialize_field("question", q)?;
        }
        s.serialize_field("seen", &crate::seen::need(self))?;
        s.end()
    }
}

/// Critical first, then by kind, then by key: the same order every time.
pub fn sort(needs: &mut [Need]) {
    needs.sort_by(|a, b| b.critical.cmp(&a.critical).then(a.kind.cmp(&b.kind)).then(a.key.cmp(&b.key)));
}

/// A problem's key in a URL: a short hash of `deffix::problem_key`.
pub fn problem_key(key: &str) -> String {
    let h = Sha256::digest(key.as_bytes());
    format!("problem:{}", h.iter().take(8).map(|b| format!("{b:02x}")).collect::<String>())
}

/// URL keys for problems whose Fix… keys are `keys`, in order: equal keys
/// (Fix… ignores digits, so line numbers) still get a row each.
pub fn problem_keys(keys: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashMap::<&str, usize>::new();
    keys.iter()
        .map(|k| {
            let nth = seen.entry(k.as_str()).and_modify(|n| *n += 1).or_insert(0);
            if *nth == 0 { problem_key(k) } else { problem_key(&format!("{k}#{nth}")) }
        })
        .collect()
}

/// Text from a file or a check as one plain line of at most `max`
/// characters: control and hidden characters dropped, whitespace collapsed.
pub fn one_line(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let clean: String = s.chars().map(|c| if c.is_control() || crate::kindex::hidden_char(c) { ' ' } else { c }).collect();
    let words = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= max {
        return words;
    }
    let cut: String = words.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn need(kind: NeedKind, key: &str, critical: bool) -> Need {
        Need {
            kind,
            key: key.into(),
            critical,
            automation: None,
            subject: None,
            title: key.into(),
            detail: String::new(),
            href: "#/health".into(),
            since: None,
            question: None,
        }
    }

    #[test]
    fn critical_first_then_by_kind_and_key() {
        let mut v = vec![
            need(NeedKind::Channel, "channel:slack", false),
            need(NeedKind::Health, "health:b", false),
            need(NeedKind::Disk, "disk", true),
            need(NeedKind::Health, "health:a", false),
            need(NeedKind::Held, "held:x", true),
            need(NeedKind::Problem, "problem:1", false),
        ];
        sort(&mut v);
        let keys: Vec<&str> = v.iter().map(|n| n.key.as_str()).collect();
        assert_eq!(keys, ["held:x", "disk", "problem:1", "health:a", "health:b", "channel:slack"]);
    }

    #[test]
    fn keys_and_lines_are_plain() {
        let k = problem_key("automations/x/automation.yaml|automation|x|unknown field");
        assert!(k.starts_with("problem:") && k.len() == "problem:".len() + 16 && !k.contains('/'), "{k}");
        assert_eq!(k, problem_key("automations/x/automation.yaml|automation|x|unknown field"));
        let keys = problem_keys(&["a".into(), "b".into(), "a".into(), "a".into()]);
        assert_eq!(keys[0], problem_key("a"));
        assert_eq!(keys.iter().collect::<std::collections::HashSet<_>>().len(), 4, "each row its own key: {keys:?}");
        assert_eq!(one_line("a\nb\t c\u{202e}d\u{0007}", 80), "a b c d");
        assert_eq!(one_line("abc", 0), "");
        assert_eq!(one_line("abcdefghij", 5), "abcd…");
        assert_eq!(one_line("abc", 3), "abc");
        let j = serde_json::to_value(need(NeedKind::Held, "held:x", true)).expect("json");
        assert_eq!((j["kind"].as_str(), j.get("automation")), (Some("held"), None));
    }
}
