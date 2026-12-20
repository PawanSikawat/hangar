//! An action's contract: machine-checked limits on what a draft for it may
//! say and where it may go (`contract:` in `actions.yaml`).
//!
//! Hangar checks a draft against its action's contract when a run proposes it,
//! when the owner sends it (with any edits), before the action is carried out,
//! and (for agent actions) on the outward call itself. A draft that breaks it is
//! refused whatever the automation's policy, so `auto` can only ever send what
//! the contract allows. The checks are pure.
//!
//! ```yaml
//! contract:
//!   to: [dev@lumen.example.org, "*@example.org"]   # recipients: an address, or *@domain
//!   targets: ["example/lumen#*"]                  # the whole target; `*` is the only wildcard
//!   links: [github.com, "*.example.org"]            # hosts links may point to; [] = no links
//!   max_chars: 4000                                # the body
//!   must_contain: ["(non-binding)"]                # the body; literal, case-sensitive
//!   must_not_contain: ["(binding)"]                # the target, subject or body
//!   only_for: [release-vote]                       # automations that may propose it
//! ```
//!
//! `must_contain` and `must_not_contain` guard against mistakes; they are
//! literal substrings, not a security boundary.

use serde::{Deserialize, Serialize};

use crate::names::{address_matches, addresses_in, host_matches, is_host_name, parse_address};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractSpec {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub must_contain: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub must_not_contain: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only_for: Vec<String>,
}

/// The parts of a draft a contract looks at.
#[derive(Debug, Clone, Copy, Default)]
pub struct DraftText<'a> {
    pub automation: &'a str,
    pub target: Option<&'a str>,
    pub subject: Option<&'a str>,
    pub body: &'a str,
    /// Addresses the run named for delivery (`to` and `cc`).
    pub recipients: &'a [String],
}

/// One rule, and what broke it (`None`: it passes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleCheck {
    pub rule: String,
    pub broken: Option<String>,
}

/// A link found in text: its scheme (lowercase) and host (empty for
/// `mailto:` and other schemes without one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub scheme: String,
    pub host: String,
}

/// Top-level domains a bare `label.tld` is taken as a link for (mail and chat
/// apps make these clickable). Kept short so file names (`setup.py`) are not.
const BARE_TLDS: &[&str] = &[
    "com", "org", "net", "io", "dev", "app", "co", "ly", "me", "ai", "gl", "gg", "xyz", "info", "biz", "us", "uk", "de", "in", "link",
    "site", "online", "page", "edu", "gov", "ru", "tk", "cc", "cn", "top", "su", "pw", "ml", "ga", "cf", "gq", "ws", "tv", "club", "icu",
    "buzz",
];

/// Schemes that are a link but not a web page.
const OTHER_SCHEMES: &[&str] = &["mailto", "javascript", "data", "file", "ftp", "tel", "sms"];

impl ContractSpec {
    /// Problems with the contract itself (a definition problem: the action is
    /// not loaded, so its drafts are refused).
    pub fn validate(&self) -> Vec<String> {
        let mut p = Vec::new();
        // A profile value (#17) is checked when it is filled in: only an `email` value may stand here.
        for t in self.to.iter().filter(|t| crate::profile::Profile::references(t).is_empty()) {
            let ok = match t.trim().strip_prefix("*@") {
                Some(domain) => is_host_name(domain) && !domain.starts_with("*."),
                None => parse_address(t).is_some(),
            };
            if !ok {
                p.push(format!("contract.to: `{t}` is not an address or `*@domain`"));
            }
        }
        for t in &self.targets {
            if t.trim().is_empty() || t.chars().any(char::is_whitespace) || t.trim() == "*" {
                p.push(format!("contract.targets: `{t}` must be one target pattern without spaces, not `*` alone"));
            }
        }
        for h in self.links.iter().flatten() {
            if !is_host_name(h) {
                p.push(format!("contract.links: `{h}` is not a host name (or `*.domain`)"));
            }
        }
        if self.max_chars == Some(0) {
            p.push("contract.max_chars must be at least 1".into());
        }
        if self.must_contain.iter().chain(&self.must_not_contain).any(|s| s.is_empty()) {
            p.push("contract.must_contain and must_not_contain cannot hold an empty phrase".into());
        }
        for a in &self.only_for {
            if let Err(e) = crate::slug::validate(a) {
                p.push(format!("contract.only_for: {e}"));
            }
        }
        p
    }

    /// Whether `automation` may propose drafts for this action at all.
    pub fn allows(&self, automation: &str) -> bool {
        self.only_for.is_empty() || self.only_for.iter().any(|a| a == automation)
    }

    /// The rules in words, in a fixed order (the prompt, the API and the UI).
    pub fn describe(&self) -> Vec<String> {
        self.rules().into_iter().map(|r| r.text()).collect()
    }

    /// Every rule against `d`, in the order of [`describe`](Self::describe).
    pub fn evaluate(&self, d: &DraftText<'_>) -> Vec<RuleCheck> {
        self.rules().into_iter().map(|r| RuleCheck { rule: r.text(), broken: r.check(self, d) }).collect()
    }

    /// What `d` breaks, each as "rule: what broke it". Empty when it passes.
    pub fn violations(&self, d: &DraftText<'_>) -> Vec<String> {
        self.evaluate(d).into_iter().filter_map(|r| r.broken.map(|b| format!("{} ({b})", r.rule))).collect()
    }

    fn rules(&self) -> Vec<Rule<'_>> {
        let mut r = Vec::new();
        if !self.only_for.is_empty() {
            r.push(Rule::OnlyFor(&self.only_for));
        }
        if !self.to.is_empty() {
            r.push(Rule::To(&self.to));
        }
        if !self.targets.is_empty() {
            r.push(Rule::Targets(&self.targets));
        }
        if let Some(l) = &self.links {
            r.push(Rule::Links(l));
        }
        if let Some(n) = self.max_chars {
            r.push(Rule::MaxChars(n));
        }
        r.extend(self.must_contain.iter().map(|s| Rule::MustContain(s)));
        r.extend(self.must_not_contain.iter().map(|s| Rule::MustNotContain(s)));
        r
    }
}

enum Rule<'a> {
    OnlyFor(&'a [String]),
    To(&'a [String]),
    Targets(&'a [String]),
    Links(&'a [String]),
    MaxChars(usize),
    MustContain(&'a str),
    MustNotContain(&'a str),
}

impl Rule<'_> {
    fn text(&self) -> String {
        match self {
            Rule::OnlyFor(a) => format!("only for {}", a.join(", ")),
            Rule::To(t) => format!("recipients only {}", t.join(", ")),
            Rule::Targets(t) => format!("targets only {}", t.join(", ")),
            Rule::Links([]) => "no links".into(),
            Rule::Links(l) => format!("links only to {}", l.join(", ")),
            Rule::MaxChars(n) => format!("at most {n} characters"),
            Rule::MustContain(s) => format!("contains “{s}”"),
            Rule::MustNotContain(s) => format!("never contains “{s}”"),
        }
    }

    fn check(&self, c: &ContractSpec, d: &DraftText<'_>) -> Option<String> {
        let target = d.target.unwrap_or_default();
        let subject = d.subject.unwrap_or_default();
        match self {
            Rule::OnlyFor(_) => (!c.allows(d.automation)).then(|| format!("proposed by {}", d.automation)),
            Rule::To(patterns) => {
                let mut named = addresses_in(target);
                named.extend(d.recipients.iter().map(|a| a.to_ascii_lowercase()));
                named.sort();
                named.dedup();
                let outside: Vec<String> = named.into_iter().filter(|a| !patterns.iter().any(|p| address_matches(a, p))).collect();
                (!outside.is_empty()).then(|| format!("names {}", outside.join(", ")))
            }
            Rule::Targets(patterns) => {
                let t = target.trim();
                if t.is_empty() {
                    Some("has no target".into())
                } else {
                    (!patterns.iter().any(|p| glob(p, t))).then(|| format!("targets {t}"))
                }
            }
            Rule::Links(allowed) => {
                let mut bad: Vec<String> = Vec::new();
                for l in [target, subject, d.body].iter().flat_map(|t| links_in(t, allowed.is_empty())) {
                    let what = if l.scheme == "http" || l.scheme == "https" || l.scheme.is_empty() {
                        (!allowed.iter().any(|a| host_matches(&l.host, a))).then(|| format!("links to {}", l.host))
                    } else {
                        Some(format!("has a {}: link", l.scheme))
                    };
                    if let Some(w) = what.filter(|w| !bad.contains(w)) {
                        bad.push(w);
                    }
                }
                bad.truncate(3);
                (!bad.is_empty()).then(|| bad.join(", "))
            }
            Rule::MaxChars(n) => {
                let len = d.body.chars().count();
                (len > *n).then(|| format!("has {len} characters"))
            }
            Rule::MustContain(s) => (!d.body.contains(s)).then(|| "missing".into()),
            Rule::MustNotContain(s) => [target, subject, d.body].iter().any(|t| t.contains(s)).then(|| format!("contains “{s}”")),
        }
    }
}

/// `*` matches any run of characters; everything else matches itself.
fn glob(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !text.starts_with(first) || !text[first.len()..].ends_with(last) || text.len() < first.len() + last.len() {
        return false;
    }
    let mut rest = &text[first.len()..text.len() - last.len()];
    for mid in &parts[1..parts.len() - 1] {
        match rest.find(mid) {
            Some(i) => rest = &rest[i + mid.len()..],
            None => return false,
        }
    }
    true
}

/// Every link in `text`: `scheme://…` anywhere in a word (markdown included),
/// `www.…`, other schemes (`mailto:`), bare `name.tld` with a common TLD, and
/// any `name.tld/path` (`evil.ru/x`, `evil.sh?q`): clients linkify those.
pub fn links(text: &str) -> Vec<Link> {
    links_in(text, false)
}

/// [`links`], and with `strict` (a contract that allows no link at all) any
/// `name.tld` with letters only, even a file name (`evil.sh`): a draft that
/// promises no link is better refused than given a clickable one (#40 OUT-F15).
pub fn links_in(text: &str, strict: bool) -> Vec<Link> {
    let clean: String = text.chars().filter(|c| !matches!(c, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}')).collect();
    let mut out = Vec::new();
    for piece in clean.split(|c: char| c.is_whitespace() || "()<>\"'`{}|".contains(c)) {
        let lower = piece.to_lowercase();
        if let Some(i) = lower.find("://") {
            let scheme: String = lower[..i].chars().rev().take_while(|c| c.is_ascii_alphanumeric() || "+-.".contains(*c)).collect();
            let scheme: String = scheme.chars().rev().collect();
            out.push(Link { host: host_of(&lower[i + 3..]), scheme });
        } else if let Some(s) = OTHER_SCHEMES.iter().find(|s| lower.starts_with(&format!("{s}:"))) {
            out.push(Link { scheme: (*s).into(), host: String::new() });
        } else if lower.starts_with("www.") {
            out.push(Link { scheme: String::new(), host: host_of(&lower) });
        } else if !lower.contains('@') {
            let host = host_of(&lower);
            let labels: Vec<&str> = host.split('.').collect();
            let host_shaped =
                labels.len() >= 2 && labels.iter().all(|l| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-'));
            let tld = labels.last().copied().unwrap_or_default();
            let word_tld = (2..=24).contains(&tld.len()) && tld.chars().all(|c| c.is_ascii_alphabetic());
            let named = labels.first().is_some_and(|l| l.chars().any(char::is_alphabetic));
            // What follows the address part, cut at an ASCII separator (never
            // by the host's length: `host_of` drops a leading `[`). A `?` or
            // `#` only starts a path with something after it, not a sentence's
            // own question mark (`Did you run setup.py?`).
            let after = &lower[lower.find(['/', '?', '#', '\\']).unwrap_or(lower.len())..];
            let path = after.starts_with('/') || (after.starts_with(['?', '#']) && after[1..].chars().any(char::is_alphanumeric));
            let bare = host_shaped && (BARE_TLDS.contains(&tld) || (word_tld && named && (path || strict)));
            if bare {
                out.push(Link { scheme: String::new(), host });
            }
        }
    }
    out
}

/// The host of `rest` (what follows `scheme://`): no path, user info, port,
/// brackets or trailing dot.
fn host_of(rest: &str) -> String {
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    host.trim_end_matches(['.', ',', ';', '!', '?']).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_words_never_panic_and_a_question_mark_is_not_a_path() {
        for text in ["[résumé]", "[é]", "[ü.de]", "«é»?", "x.é/"] {
            let _ = links_in(text, false);
            let _ = links_in(text, true);
        }
        assert!(links("Did you run setup.py?").is_empty());
        assert!(links("Did you run setup.py#").is_empty());
        assert_eq!(links("see setup.py?ref=1").len(), 1);
        assert_eq!(links("see evil.zz#top").len(), 1);
        assert_eq!(links("see evil.zz/").len(), 1);
    }

    fn spec(yaml: &str) -> ContractSpec {
        crate::yaml::from_str(yaml).expect("parses")
    }

    fn draft<'a>(automation: &'a str, target: &'a str, subject: &'a str, body: &'a str) -> DraftText<'a> {
        DraftText { automation, target: Some(target), subject: Some(subject), body, recipients: &[] }
    }

    #[test]
    fn named_recipients_count_for_to() {
        let c = spec("to: ['*@example.org']");
        let cc = ["dev@example.org".to_string(), "x@evil.example".to_string()];
        let d = DraftText { automation: "a", target: None, subject: None, body: "hi", recipients: &cc };
        assert_eq!(c.violations(&d), ["recipients only *@example.org (names x@evil.example)"]);
    }

    #[test]
    fn every_rule_passes_or_says_what_broke_it() {
        let c = spec(
            "to: [dev@lumen.example.org]\nlinks: [github.com, '*.example.org']\nmax_chars: 60\nmust_contain: ['(non-binding)']\nmust_not_contain: ['(binding)']\nonly_for: [vote]\n",
        );
        assert!(c.validate().is_empty());
        let ok = draft("vote", "https://lists.example.org/thread/x", "Re: [VOTE]", "+1 (non-binding), see https://github.com/a/b");
        assert!(c.violations(&ok).is_empty(), "{:?}", c.violations(&ok));
        let bad = draft(
            "discuss",
            "x@evil.example",
            "Re: (binding)",
            "+1 (binding): see bit.ly/x and mailto:me@x.io, and https://github.com@evil.com/",
        );
        assert_eq!(
            c.violations(&bad),
            [
                "only for vote (proposed by discuss)",
                "recipients only dev@lumen.example.org (names x@evil.example)",
                "links only to github.com, *.example.org (links to bit.ly, has a mailto: link, links to evil.com)",
                "at most 60 characters (has 79 characters)",
                "contains “(non-binding)” (missing)",
                "never contains “(binding)” (contains “(binding)”)",
            ]
        );
        assert_eq!(c.describe().len(), 6);
    }

    #[test]
    fn links_are_found_however_they_are_written() {
        let hosts = |t: &str| links(t).into_iter().map(|l| format!("{}|{}", l.scheme, l.host)).collect::<Vec<_>>();
        assert_eq!(hosts("[docs](HTTPS://Example.ORG:443/x)."), ["https|example.org"]);
        assert_eq!(hosts("go to www.evil.com/x or evil.co"), ["|www.evil.com", "|evil.co"]);
        assert_eq!(hosts("ev\u{200B}il.com"), ["|evil.com"], "zero-width characters are removed first");
        assert_eq!(hosts("see setup.py and 3.11 and dev@x.org"), Vec::<String>::new(), "file names, versions and addresses are not links");
        assert_eq!(hosts("javascript:alert(1)"), ["javascript|"]);
        assert_eq!(hosts("http://[::1]:8080/"), ["http|::1"]);
        // #40 OUT-F15: a host-shaped word with a path is a link whatever its ending.
        assert_eq!(hosts("details at evil.ru/x, evil.sh?q=1 and Evil.TK/#a"), ["|evil.ru", "|evil.sh", "|evil.tk"]);
        assert_eq!(hosts("run install.sh, then src/setup.py and docs/a.b/c"), Vec::<String>::new(), "a file name alone is none");
        assert_eq!(links_in("run install.sh and 3.11 and v1.2", true).iter().map(|l| l.host.as_str()).collect::<Vec<_>>(), ["install.sh"]);
        let only = spec("links: [github.com]");
        assert!(only.violations(&draft("a", "", "", "see evil.ru/x")).iter().any(|v| v.contains("evil.ru")));
        assert!(only.violations(&draft("a", "", "", "see install.sh")).is_empty(), "with a list, a bare file name is none");
        assert!(!spec("links: []").violations(&draft("a", "", "", "details at evil.cc")).is_empty());
        let no_links = spec("links: []");
        assert!(no_links.violations(&draft("a", "", "", "plain text, no links")).is_empty());
        assert!(!no_links.violations(&draft("a", "https://x.org", "", "body")).is_empty(), "the target counts too");
    }

    #[test]
    fn targets_match_a_pattern() {
        let c = spec("targets: ['example/lumen#*']");
        assert!(c.violations(&draft("a", "example/lumen#4711", "", "x")).is_empty());
        assert_eq!(c.violations(&draft("a", "evil/repo#1", "", "x")), ["targets only example/lumen#* (targets evil/repo#1)"]);
        assert_eq!(c.violations(&draft("a", " ", "", "x")), ["targets only example/lumen#* (has no target)"]);
        assert!(glob("a*b*c", "a-x-b-y-c") && !glob("a*b", "ab-") && glob("*", "") && !glob("x*x", "x"));
    }

    #[test]
    fn a_contract_is_validated() {
        let c = spec("to: ['bad', '*@*.org']\ntargets: ['*']\nlinks: ['*']\nmax_chars: 0\nmust_contain: ['']\nonly_for: ['Bad Id']");
        assert_eq!(c.validate().len(), 7, "{:?}", c.validate());
        assert!(crate::yaml::from_str::<ContractSpec>("nope: 1").is_err(), "unknown fields are refused");
    }
}
