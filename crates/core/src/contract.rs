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
//!   parents: [1f2e3d4c5b6a47989a0b1c2d3e4f5a6b]    # a page action: new pages directly under these only
//!   pages: [9a8b7c6d5e4f43218a9b0c1d2e3f4a5b]      # a page action: replace or append to these (and the pages it created)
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
    /// A page action (#90): a new page may go only directly under one of these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<String>,
    /// A page action (#90): only these pages, and the pages the action itself created, may be replaced or appended to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<String>,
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
    /// A page action's draft: where it writes.
    pub page: Option<PageRef<'a>>,
}

/// Where a draft for a page action writes, as the contract judges it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRef<'a> {
    pub mode: crate::page::Mode,
    /// `create`: the parent's id. `replace` and `append`: the page's id. In [`crate::page::parse_id`]'s spelling.
    pub id: &'a str,
    /// The page is one this action created: from Hangar's own record of its writes, never from a run's words.
    pub own: bool,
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
const OTHER_SCHEMES: &[&str] = &["mailto", "javascript", "vbscript", "data", "file", "ftp", "tel", "sms"];

/// Schemes a browser opens as a web address even with no slashes after the
/// colon (`http:evil.example`).
const SPECIAL_SCHEMES: &[&str] = &["http", "https", "ftp", "ws", "wss"];

/// Most scheme-name characters looked at for one name with tabs or line breaks
/// inside it ([`strip_scheme_breaks`]); the breaks themselves are not counted,
/// as a browser deletes any number of them.
const SCHEME_NAME_MAX: usize = 40;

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
        for (field, ids) in [("parents", &self.parents), ("pages", &self.pages)] {
            if ids.iter().any(|i| i.trim().is_empty() || i.chars().any(char::is_whitespace)) {
                p.push(format!("contract.{field}: each entry is one page id, without spaces"));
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
        if !self.parents.is_empty() || !self.pages.is_empty() {
            r.push(Rule::PageTarget { parents: &self.parents, pages: &self.pages });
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
    PageTarget { parents: &'a [String], pages: &'a [String] },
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
            Rule::PageTarget { parents, pages } => {
                let creates = if parents.is_empty() {
                    "creates no page".to_string()
                } else {
                    format!("new pages only directly under {}", parents.join(", "))
                };
                let changes = match (pages.is_empty(), parents.is_empty()) {
                    // Both empty never reaches here: the rule exists only when one of them is set.
                    (true, _) => "; changes only the pages it created".into(),
                    (false, true) => format!("; changes only {}", pages.join(", ")),
                    (false, false) => format!("; changes only {} and the pages it created", pages.join(", ")),
                };
                format!("{creates}{changes}")
            }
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
            Rule::PageTarget { parents, pages } => {
                let Some(page) = d.page else { return Some("is not for a page".into()) };
                let listed = |ids: &[String]| ids.iter().any(|i| crate::page::canon(i) == crate::page::canon(page.id));
                match page.mode {
                    crate::page::Mode::Create => (!listed(parents)).then(|| format!("would create a page under {}", page.id)),
                    _ => (!(page.own || listed(pages)))
                        .then(|| format!("would change page {}, which is not listed and was not created by this action", page.id)),
                }
            }
            Rule::Links(allowed) => {
                let mut bad: Vec<String> = Vec::new();
                for l in [target, subject, d.body].iter().flat_map(|t| links_in(t, allowed.is_empty())) {
                    let what = if l.host == UNREADABLE_LINK {
                        Some("has a link Hangar cannot read".to_string())
                    } else if l.scheme == "http" || l.scheme == "https" || l.scheme.is_empty() {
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
    let clean: String = text.chars().filter(|c| !matches!(c, '\u{AD}' | '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}')).collect();
    let decoded = normalise(&clean);
    let mut out = links_of(&fold(&decoded), strict);
    let mut seen: std::collections::HashSet<(String, String)> = out.iter().map(|l| (l.scheme.clone(), l.host.clone())).collect();
    let mut extra = Vec::new();
    if clean.contains('&') {
        // A character reference is read by markdown and HTML clients but not by
        // plain text: judge both readings, so neither hides a host from the check.
        extra.push(fold(&clean));
    }
    if clean.contains('\\') {
        // Markdown drops the backslash of an escape of ASCII punctuation (`\@`,
        // `\:`) in a link target, a browser reads it as a slash: judge both.
        extra.push(unescape(&decoded));
        if clean.contains('&') {
            extra.push(unescape(&clean));
        }
    }
    let folded = fold(&decoded);
    let stripped = strip_scheme_breaks(&folded);
    if stripped != folded {
        extra.push(stripped);
    }
    let targets = unbroken_targets(&clean);
    if !targets.is_empty() {
        extra.push(targets);
    }
    if unreadable_link(&clean) {
        out.push(Link { scheme: String::new(), host: UNREADABLE_LINK.into() });
    }
    for reading in extra {
        for l in links_of(&reading, strict) {
            if seen.insert((l.scheme.clone(), l.host.clone())) {
                out.push(l);
            }
        }
    }
    out
}

/// The links of `text` (entities decoded, backslashes folded already).
fn links_of(text: &str, strict: bool) -> Vec<Link> {
    let mut out = Vec::new();
    // A piece stands at a link target after `](`, `=` + a quote, `<` or a
    // markdown label's `]:`; a host with no dot counts there.
    let mut previous_label = false;
    for (piece, opened) in pieces(text) {
        let lower = piece.to_lowercase();
        let target = opened || previous_label;
        previous_label = lower.ends_with("]:");
        scan_piece(&lower, target, strict, &mut out);
        // Percent escapes of the slashes and the colon that open a link are read
        // by markdown clients, never inside the authority: judge the piece with
        // only that opening decoded, and the host as written.
        let opening = decode_opening(&lower);
        if opening != lower {
            scan_piece(&opening, target, strict, &mut out);
        }
    }
    out
}

fn scan_piece(lower: &str, target: bool, strict: bool, out: &mut Vec<Link>) {
    let relative = scheme_relative_host(lower, target);
    if let Some(host) = &relative {
        out.push(Link { scheme: String::new(), host: host.clone() });
    }
    let slashless = slashless_link(lower);
    if let Some(link) = slashless.clone() {
        out.push(link);
    }
    if let Some(i) = lower.find("://") {
        let scheme: String = lower[..i].chars().rev().take_while(|c| c.is_ascii_alphanumeric() || "+-.".contains(*c)).collect();
        let scheme: String = scheme.chars().rev().collect();
        out.push(Link { host: host_of(lower[i + 3..].trim_start_matches('/')), scheme });
    } else if relative.is_some() {
        // Already reported.
    } else if let Some(s) = OTHER_SCHEMES.iter().find(|s| slashless.is_none() && lower.starts_with(&format!("{s}:"))) {
        out.push(Link { scheme: (*s).into(), host: String::new() });
    } else if lower.starts_with("www.") {
        out.push(Link { scheme: String::new(), host: host_of(lower) });
    } else if !lower.contains('@') {
        let host = host_of(lower);
        let labels: Vec<&str> = host.split('.').collect();
        let host_shaped = labels.len() >= 2 && labels.iter().all(|l| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-'));
        let tld = labels.last().copied().unwrap_or_default();
        let word_tld = (2..=24).contains(&tld.len()) && tld.chars().all(|c| c.is_ascii_alphabetic());
        let named = labels.first().is_some_and(|l| l.chars().any(char::is_alphabetic));
        // What follows the address part, cut at an ASCII separator (never
        // by the host's length: `host_of` drops a leading `[`). A `?` or
        // `#` only starts a path with something after it, not a sentence's
        // own question mark (`Did you run setup.py?`).
        let after = &lower[lower.find(['/', '?', '#']).unwrap_or(lower.len())..];
        let path = after.starts_with('/') || (after.starts_with(['?', '#']) && after[1..].chars().any(char::is_alphanumeric));
        let bare = host_shaped && (BARE_TLDS.contains(&tld) || (word_tld && named && (path || strict)));
        if bare {
            out.push(Link { scheme: String::new(), host });
        }
    }
}

/// A web scheme with no `//` after its colon (`http:evil.example`,
/// `https:/evil.example`, `http:\\evil.example`), which a browser opens like
/// the full form; the host is read after the slashes. Needs a host, so
/// `note: foo` and `http:` alone are not links. Only the first special-scheme
/// colon is judged (a browser fails on an empty host there), so one pass over
/// the piece is enough, however many colons it holds.
fn slashless_link(lower: &str) -> Option<Link> {
    for (i, _) in lower.match_indices(':') {
        let before = &lower[..i];
        let start = before
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || "+-.".contains(c)))
            .map_or(0, |p| p + before[p..].chars().next().map_or(1, char::len_utf8));
        let name = &before[start..];
        let rest = &lower[i + 1..];
        if !SPECIAL_SCHEMES.contains(&name) || rest.starts_with("//") {
            continue;
        }
        let host = host_of(rest.trim_start_matches(['/', '\\']));
        return (!host.is_empty()).then(|| Link { scheme: name.into(), host });
    }
    None
}

/// The words of `text` (cut at whitespace and `()<>"'`{}|`), each with whether
/// it stands at a link target: after the `(` of a markdown `](`, after a quote
/// that follows `=` (an attribute), or after `<`; blanks after the `(` do not
/// end it. A bare parenthesis or quote in running text opens nothing.
fn pieces(text: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let (mut start, mut opened) = (0, false);
    for (i, c) in text.char_indices() {
        if c.is_whitespace() || "()<>\"'`{}|".contains(c) {
            out.push((&text[start..i], opened));
            let before = &text[..i];
            let empty = start == i;
            opened = match c {
                '(' => before.ends_with(']'),
                '"' | '\'' => before.ends_with('='),
                '<' => true,
                _ if c.is_whitespace() && empty => opened,
                _ => false,
            };
            start = i + c.len_utf8();
        }
    }
    out.push((&text[start..], opened));
    out
}

/// `text` as a client reads a link in it: HTML character references
/// (`&#47;`, `&#x2F;`, `&sol;`, `&colon;`...) decoded (repeatedly, so a doubled
/// reference shows too); [`fold`] then reads a backslash as a slash.
fn normalise(text: &str) -> String {
    let mut s = text.to_string();
    for _ in 0..4 {
        let next = decode_entities(&s);
        if next == s {
            break;
        }
        s = next;
    }
    s
}

/// `text` with every backslash read as a slash, as a browser reads it.
fn fold(text: &str) -> String {
    text.replace('\\', "/")
}

/// `text` as markdown reads it: a backslash before ASCII punctuation is an
/// escape and goes (`\@` is `@`), any other backslash is a slash.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next_if(char::is_ascii_punctuation) {
            Some('\\') | None => out.push('/'),
            Some(p) => out.push(p),
        }
    }
    out
}

/// The host reported for a link Hangar cannot read plainly (see
/// [`unreadable_link`]); no allow-list entry matches it.
pub const UNREADABLE_LINK: &str = "(a link Hangar cannot read)";

/// Whether what follows `from` starts like a URL: a scheme and `:`, `//`, or
/// `host.tld`, judged with entities decoded and tabs and line breaks deleted
/// (as a browser reads a URL) in a short window, so an opener in ordinary
/// text (`a < b`, `<3`, `x="foo`) never counts as a link target.
fn urlish(text: &str, from: usize, skip_blanks: bool) -> bool {
    url_start(text, from, skip_blanks).is_some()
}

/// How a URL starts at a target opener.
#[derive(Clone, Copy, PartialEq)]
enum Start {
    /// A known scheme, or any scheme with `//`, or `//` itself.
    Absolute,
    /// An unknown scheme and `:`, or a bare `host.tld`.
    Loose,
}

/// What [`urlish`] reads: how the URL at `from` starts, if it starts like one.
fn url_start(text: &str, from: usize, skip_blanks: bool) -> Option<Start> {
    // Most openers in ordinary text are followed by a separator: refuse those
    // before reading a window.
    let first = text[from..].chars().next();
    if first.is_none_or(|c| "<>()[]\"'=:".contains(c) || (c.is_whitespace() && !skip_blanks && c != '\t' && c != '\r' && c != '\n')) {
        return None;
    }
    let window: String = text[from..].chars().take(96).collect();
    let window = if window.contains('&') { decode_entities(&window) } else { window };
    let trim = |s: &str| if skip_blanks { s.trim_start_matches(|c: char| c <= ' ').to_string() } else { s.to_string() };
    // A scheme or a slashed start is read with tabs and line breaks deleted, as
    // a browser reads it; a bare `host.tld` ends at the first break (a relative
    // path joined across lines is not a link to another host).
    let joined = trim(&window.chars().filter(|c| !matches!(c, '\t' | '\r' | '\n')).collect::<String>());
    if ["//", "/\\", "\\/", "\\\\"].iter().any(|o| joined.starts_with(o)) {
        // `//TODO: fix` is a comment: a slashed start whose word ends with a colon.
        let word: String = joined[2..].chars().take_while(|c| !c.is_whitespace() && !"\"')><".contains(*c)).collect();
        return (!word.is_empty() && !word.ends_with(':')).then_some(Start::Absolute);
    }
    let name: String = joined.chars().take_while(|c| c.is_ascii_alphanumeric() || "+-.".contains(*c)).collect();
    if name.starts_with(|c: char| c.is_ascii_alphabetic()) && joined[name.len()..].starts_with(':') {
        let known = SPECIAL_SCHEMES.contains(&name.to_lowercase().as_str()) || OTHER_SCHEMES.contains(&name.to_lowercase().as_str());
        return Some(if known || joined[name.len() + 1..].starts_with("//") { Start::Absolute } else { Start::Loose });
    }
    let raw = trim(&window);
    let token: String = raw.chars().take_while(|c| !"/\\?#:)>< \"'".contains(*c) && !c.is_whitespace()).collect();
    let labels: Vec<&str> = token.split('.').collect();
    let tld = labels.last().copied().unwrap_or_default();
    (labels.len() >= 2 && labels.iter().all(|l| !l.is_empty()) && tld.len() >= 2 && tld.chars().all(char::is_alphabetic))
        .then_some(Start::Loose)
}

/// Whether the text from `from` is `local@domain` closed by `>`: an address in
/// angle brackets (`Bob <bob@example.com>`), which a mail client reads as a
/// mailbox ([`Rule::To`] judges addresses), not a link. A scheme, a slash, a
/// reference or a second `@` makes it a target after all.
fn address_in_brackets(text: &str, from: usize) -> bool {
    let word: &str = text[from..].split(|c: char| c == '>' || c == '<' || c == '|' || c.is_whitespace()).next().unwrap_or_default();
    let closed = text[from + word.len()..].starts_with('>');
    let Some((local, domain)) = word.split_once('@') else { return false };
    let labels: Vec<&str> = domain.split('.').collect();
    closed
        && !local.is_empty()
        && local.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c))
        && labels.len() >= 2
        && labels.iter().all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

/// Where the `<…>` autolink whose target starts at `from` ends, as `(to, next,
/// closed)`: the target is `from..to`, the scan goes on at `next`. Slack's
/// `<url|label>` ends the target at the bar by a structural rule on the
/// entity-decoded text. When the URL before the bar already has a path, query
/// or fragment (`/`, `?` or `#` after the authority), nothing after the bar can
/// reach the host in any client: the label is free text (any characters) and
/// only the URL is judged. When it has none, a non-Slack client reads the
/// label as part of the authority (`<https://good.com|x@evil.example>`): the
/// bar ends the target only if the label holds no `@ : / \ %`, no character
/// reference and no control; any other bar stays in the target, which is then
/// judged whole and is not plain.
fn autolink(text: &str, from: usize) -> (usize, usize, bool) {
    let b = text.as_bytes();
    let mut bar = None;
    let mut stop = from;
    while stop < b.len() && !matches!(b[stop], b'>' | b'<') {
        if b[stop] == b'|' && bar.is_none() {
            bar = Some(stop);
        }
        stop += 1;
    }
    let closed = b.get(stop) == Some(&b'>');
    let after_stop = if closed { stop + 1 } else { stop };
    match bar {
        Some(bar) if label_is_free(&text[from..bar], &text[bar + 1..stop]) => (bar, bar, closed),
        _ => (stop, after_stop, closed),
    }
}

/// Whether the label of a Slack `<url|label>` cannot change which host a
/// client opens (see [`autolink`]).
fn label_is_free(url: &str, label: &str) -> bool {
    let url = fold(&normalise(url));
    let authority_and_more = url.split_once("//").map_or(url.as_str(), |(_, r)| r);
    if authority_and_more.contains(['/', '?', '#']) {
        return true;
    }
    normalise(label) == label && !label.contains(['@', ':', '/', '\\', '%']) && !has_control(label)
}

/// `text` with the label of each Slack `<url|label>` autolink ([`autolink`])
/// replaced by a space: the label is text, not part of any word's link.
fn without_slack_labels(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut i) = (0, 0);
    while i < b.len() {
        if b[i] == b'<' && urlish(text, i + 1, false) && !address_in_brackets(text, i + 1) {
            let (to, next, _) = autolink(text, i + 1);
            if b.get(to) == Some(&b'|') {
                let end = b[to..].iter().position(|c| matches!(c, b'>' | b'<')).map_or(b.len(), |p| to + p);
                out.push_str(&text[copied..to]);
                out.push(' ');
                copied = end;
                i = end;
                continue;
            }
            i = next.max(i + 1);
        } else {
            i += 1;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// Every target a browser is given whole, as `visit(raw, closed, titled)`: an
/// attribute value after `=`, a markdown `](…)` (read to its balancing `)`,
/// `titled`: a title may follow) or `]: …` target, a `<…>` autolink. An opener
/// counts only when what follows starts like a URL ([`urlish`]); a target with
/// no closer runs to the end of the text and is `closed == false`. One pass:
/// a target is read to its closer and the scan goes on after it.
fn each_target(text: &str, visit: &mut dyn FnMut(&str, bool, bool)) {
    let b = text.as_bytes();
    // A browser strips every leading control or space from a URL.
    let blank = |c: u8| c <= b' ';
    let after = |from: usize, stop: &dyn Fn(u8) -> bool| b[from..].iter().position(|c| stop(*c)).map_or(b.len(), |p| from + p);
    let mut i = 0;
    while i < b.len() {
        let after_bracket = i > 0 && b[i - 1] == b']';
        let found = match b[i] {
            b'<' if urlish(text, i + 1, false) && !address_in_brackets(text, i + 1) => {
                let (to, next, closed) = autolink(text, i + 1);
                Some((i + 1, to, next, closed, false))
            }
            b'(' if after_bracket => {
                let from = after(i + 1, &|c| !blank(c));
                if b.get(from) == Some(&b'<') || !urlish(text, from, false) {
                    None
                } else {
                    let (mut depth, mut j) = (1_usize, from);
                    while j < b.len() {
                        match b[j] {
                            b'\\' => j += 1,
                            b'(' => depth += 1,
                            b')' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    let to = j.min(b.len());
                    Some((from, to, to + 1, depth == 0, true))
                }
            }
            b':' if after_bracket => {
                let from = after(i + 1, &|c| !blank(c));
                (b.get(from) != Some(&b'<') && urlish(text, from, false)).then(|| {
                    let to = after(from, &|c| matches!(c, b' ' | b'\r' | b'\n'));
                    (from, to, to, true, false)
                })
            }
            b'=' => {
                let from = after(i + 1, &|c| !blank(c));
                match b.get(from) {
                    Some(b'<' | b'[' | b'(') | None => None,
                    Some(q @ (b'"' | b'\'')) => urlish(text, from + 1, true).then(|| {
                        let to = after(from + 1, &|c| c == *q);
                        let closed = b.get(to) == Some(q);
                        (from + 1, to, to + usize::from(closed), closed, false)
                    }),
                    Some(_) => (url_start(text, from, false) == Some(Start::Absolute)).then(|| {
                        let to = after(from, &|c| blank(c) || c == b'>');
                        (from, to, to, true, false)
                    }),
                }
            }
            _ => None,
        };
        match found {
            Some((from, to, next, closed, titled)) => {
                visit(&text[from..to], closed, titled);
                i = next.max(i + 1);
            }
            None => i += 1,
        }
    }
}

/// The targets a browser is given whole, each read as the browser reads it:
/// the references decoded, backslashes as slashes and every tab, carriage
/// return and line feed deleted, which joins what [`pieces`] would cut apart.
/// Only a closed target that held a break is returned (the others are judged as
/// they stand), each as `<target>` on its own line. In running text a line
/// break ends a link, so nothing outside a target is joined. A target that
/// cannot be read plainly is judged by [`unreadable_link`] instead.
fn unbroken_targets(text: &str) -> String {
    let mut out = String::new();
    each_target(text, &mut |raw, closed, _| {
        let target = fold(&normalise(raw));
        if closed && target.contains(['\t', '\r', '\n']) {
            out.push('<');
            out.extend(target.chars().filter(|c| !matches!(c, '\t' | '\r' | '\n')));
            out.push_str(">\n");
        }
    });
    out
}

/// Whether `target` (references decoded) is plain: `scheme://host[:port]/…`,
/// `//host/…` or a bare `host/…`, the host only letters, digits, dots and
/// hyphens (or an IP literal) with a numeric port, and nothing in the whole
/// target that a client could read two ways: no blank, control character,
/// backslash, quote, backtick, parenthesis or angle bracket. A scheme with no
/// authority is plain only when it is a known non-web scheme (`mailto:`).
fn plain_target(target: &str) -> bool {
    let lower = target.to_lowercase();
    if lower.chars().any(|c| c.is_control() || c.is_whitespace() || "\\\"'`<>".contains(c)) {
        return false;
    }
    let scheme_end = lower.find(['/', '?', '#', ':']).filter(|&i| lower.as_bytes()[i] == b':');
    let rest = if let Some(i) = lower.find("://").filter(|&i| Some(i) == scheme_end) {
        if !lower[..i].starts_with(|c: char| c.is_ascii_alphabetic())
            || !lower[..i].chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            return false;
        }
        &lower[i + 3..]
    } else if let Some(r) = lower.strip_prefix("//") {
        r
    } else if let Some(i) = scheme_end {
        let name = &lower[..i];
        return name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
            && OTHER_SCHEMES.contains(&name)
            && !lower.contains(['(', ')']);
    } else {
        &lower
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if !balanced(&rest[end..]) {
        return false;
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((ip, tail)) => (
                ip.chars().all(|c| c.is_ascii_hexdigit() || ":.".contains(c)) && !ip.is_empty(),
                tail.strip_prefix(':').or((tail.is_empty()).then_some("")),
            ),
            None => (false, None),
        },
        None => match authority.rsplit_once(':') {
            Some((h, p)) => (!h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c)), Some(p)),
            None => (!authority.is_empty() && authority.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c)), Some("")),
        },
    };
    host && port.is_some_and(|p| p.chars().all(|c| c.is_ascii_digit()) && (p.is_empty() || p.len() <= 5)) && !authority.ends_with(':')
}

/// Whether every `(` of `text` is closed by a later `)` and no `)` comes first.
fn balanced(text: &str) -> bool {
    let mut depth = 0_usize;
    for c in text.chars() {
        #[cfg(test)]
        WORK.with(|w| w.set(w.get() + 1));
        match c {
            '(' => depth += 1,
            ')' => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return false,
            },
            _ => {}
        }
    }
    depth == 0
}

/// `candidate` without the punctuation that closes a sentence or markup after
/// a link: `.,;:!?]*`, an ideographic full stop, and a `)` that closes no `(` of it.
/// One pass of a depth count records, at each `)`, whether the text up to it is
/// [`balanced`]; the cuts then only read those marks.
fn trim_tail(candidate: &str) -> &str {
    let (mut depth, mut broken) = (0_usize, false);
    let mut marks: Vec<(usize, bool)> = Vec::new();
    for (i, c) in candidate.char_indices() {
        #[cfg(test)]
        WORK.with(|w| w.set(w.get() + 1));
        match c {
            '(' => depth += 1,
            ')' => {
                match depth.checked_sub(1) {
                    Some(d) => depth = d,
                    None => broken = true,
                }
                marks.push((i + 1, !broken && depth == 0));
            }
            _ => {}
        }
    }
    let mut end = candidate.len();
    loop {
        let head = &candidate[..end];
        let Some(last) = head.chars().next_back() else { return head };
        let cut = match last {
            ')' => {
                // Every `)` past `end` was cut already, so its mark is the last one.
                let is_balanced = marks.last().is_some_and(|m| m.0 == end && m.1);
                if !is_balanced {
                    marks.pop();
                }
                !is_balanced
            }
            c => ".,;:!?]*\u{3002}".contains(c),
        };
        if !cut {
            return head;
        }
        end -= last.len_utf8();
    }
}

#[cfg(test)]
thread_local! {
    /// Characters [`trim_tail`] and [`balanced`] have visited (tests count work, not time).
    static WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether one target is plain, with the title a markdown target may carry
/// (`](http://x "title")`) set aside.
fn plain_with_title(raw: &str, titled: bool) -> bool {
    let decoded = normalise(raw);
    let trimmed = decoded.trim_matches([' ', '\t', '\r', '\n', '\u{C}']);
    if !titled {
        return plain_target(trimmed);
    }
    match trimmed.find(|c: char| c.is_whitespace()) {
        None => plain_target(trimmed),
        Some(i) => {
            let title = trimmed[i..].trim();
            let mut chars = title.chars();
            let quoted =
                matches!((chars.next(), chars.next_back()), (Some(a), Some(z)) if a == z && (a == '"' || a == '\'')) && title.len() >= 2;
            quoted && plain_target(&trimmed[..i])
        }
    }
}

/// Whether `text` holds a control character other than tab, carriage return
/// and line feed (C0, DEL, C1): an ordinary draft never does, and a client
/// strips or reads one in ways that move a host, so it fails closed.
fn has_control(text: &str) -> bool {
    text.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
}

/// Whether `text` holds a link Hangar cannot read plainly, which no contract
/// allows (fail closed): a target ([`each_target`]) that is unclosed or not
/// [`plain_target`], or a word that holds a known scheme and `:` (or `://`)
/// whose link is not plain (`http://good.com(x)@evil.example`).
fn unreadable_link(text: &str) -> bool {
    let mut bad = has_control(text) || has_control(&normalise(text));
    each_target(text, &mut |raw, closed, titled| bad = bad || !closed || !plain_with_title(raw, titled));
    bad || without_slack_labels(text).split(char::is_whitespace).any(unreadable_word)
}

/// `word` with a `\0` at each `](` and at the `)` that closes it (the target
/// is judged by [`each_target`]; what is glued to it is text), and at `)[`.
fn cut_markdown_targets(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut depth = 0_usize;
    let mut chars = word.chars().peekable();
    let mut previous = ' ';
    while let Some(c) = chars.next() {
        match c {
            '(' if previous == ']' && depth == 0 => {
                out.pop();
                out.push('\0');
                depth = 1;
            }
            '(' if depth > 0 => {
                depth += 1;
                out.push(c);
            }
            ')' if depth > 0 => {
                depth -= 1;
                out.push(if depth == 0 { '\0' } else { c });
            }
            ')' if chars.peek() == Some(&'[') => out.push('\0'),
            '\\' if depth > 0 => {
                out.push(c);
                out.extend(chars.next());
            }
            _ => out.push(c),
        }
        previous = c;
    }
    out
}

/// A word whose link (from its scheme on, the closing punctuation of a
/// sentence or markup trimmed) is not plain.
fn unreadable_word(word: &str) -> bool {
    if !word.contains(':') {
        return false;
    }
    // Markup and quotes end a link: judge each stretch between them on its own
    // (`[a](https://x)[b](https://y)`, `href="https://x">`).
    let decoded = cut_markdown_targets(&normalise(word));
    decoded.split(['\0', '"', '\'', '<', '>']).any(unreadable_stretch)
}

/// The first link of a stretch (from its scheme on, the closing punctuation of
/// a sentence or markup trimmed), whether it is not plain.
fn unreadable_stretch(stretch: &str) -> bool {
    let lower = stretch.to_lowercase();
    for (i, _) in lower.match_indices(':') {
        let before = &lower[..i];
        let start = before
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || "+-.".contains(c)))
            .map_or(0, |p| p + before[p..].chars().next().map_or(1, char::len_utf8));
        let name = &before[start..];
        if lower[i + 1..].starts_with("//") || SPECIAL_SCHEMES.contains(&name) || OTHER_SCHEMES.contains(&name) {
            // Ideographic punctuation glued after a link ends it (U+3002 is
            // a dot to a browser, so it is only trimmed at the very end).
            let tail = &stretch[start..];
            let tail = &tail[..tail
                .find(|c| {
                    "\u{3001}\u{FF0C}\u{FF01}\u{FF1F}\u{FF1B}\u{FF1A}\u{FF09}\u{300D}\u{300F}\u{3011}\u{3009}\u{300B}\u{2026}".contains(c)
                })
                .unwrap_or(tail.len())];
            let candidate = trim_tail(tail);
            return candidate.contains(':') && !plain_target(candidate);
        }
    }
    false
}

/// `text` with the tabs, carriage returns and line feeds a browser deletes from
/// a URL taken out of a scheme name (`java<TAB>script:`), only where what
/// results is a known scheme followed by `:`; nothing else is merged.
fn strip_scheme_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut at_start = true;
    while let Some(c) = rest.chars().next() {
        if at_start && c.is_ascii_alphabetic() {
            let (mut name, mut used, mut broke) = (String::new(), 0, false);
            for (i, ch) in rest.char_indices() {
                if matches!(ch, '\t' | '\r' | '\n') {
                    broke = true;
                } else if ch.is_ascii_alphanumeric() || "+-.".contains(ch) {
                    if name.len() == SCHEME_NAME_MAX {
                        break;
                    }
                    name.push(ch.to_ascii_lowercase());
                } else {
                    used = if ch == ':' { i } else { 0 };
                    break;
                }
            }
            if broke && used > 0 && (SPECIAL_SCHEMES.contains(&name.as_str()) || OTHER_SCHEMES.contains(&name.as_str())) {
                out.push_str(&name);
                rest = &rest[used..];
                at_start = false;
                continue;
            }
        }
        at_start = !c.is_alphanumeric() && !"+-.".contains(c);
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// One round of [`normalise`]'s decoding, in a single scan.
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let used = match entity(rest) {
            Some((c, used)) => {
                out.push(c);
                used
            }
            None => {
                out.push('&');
                1
            }
        };
        rest = &rest[used..];
    }
    out.push_str(rest);
    out
}

/// The character a leading `&...;` reference stands for, and its length.
fn entity(s: &str) -> Option<(char, usize)> {
    if let Some(num) = s.strip_prefix("&#") {
        let (digits, radix) = match num.strip_prefix(['x', 'X']) {
            Some(h) => (h, 16),
            None => (num, 10),
        };
        // At most 9 characters are looked at, however long the run.
        let len = digits.char_indices().take(9).find(|(_, c)| !c.is_digit(radix)).map_or_else(|| digits.len().min(9), |(i, _)| i);
        if len == 0 || len > 8 {
            return None;
        }
        let c = char::from_u32(u32::from_str_radix(&digits[..len], radix).ok()?)?;
        // The closing `;` is optional for a number, as in a browser.
        let used = s.len() - digits.len() + len + usize::from(digits[len..].starts_with(';'));
        return Some((c, used));
    }
    // A name is at most 12 bytes: look for its `;` in that window only.
    let end = s.as_bytes().iter().take(14).position(|b| *b == b';')?;
    let name = &s[1..end];
    let c = match name {
        "sol" => '/',
        "bsol" => '\\',
        "colon" => ':',
        "period" => '.',
        "lpar" => '(',
        "rpar" => ')',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "amp" => '&',
        "num" => '#',
        "quest" => '?',
        "commat" => '@',
        "shy" => '\u{AD}',
        "Tab" => '\t',
        "NewLine" => '\n',
        _ => return None,
    };
    Some((c, name.len() + 2))
}

/// The character a leading `%2F`, `%5C` or `%3A` stands for, and its length;
/// `%25` (itself a `%`) only where one of those follows, so a doubled escape shows.
fn percent(s: &str) -> Option<(char, usize)> {
    let c = match s.get(..3)?.to_ascii_lowercase().as_str() {
        "%2f" => '/',
        "%5c" => '\\',
        "%3a" => ':',
        "%25" if s.get(3..6).is_some_and(|n| matches!(n.to_ascii_lowercase().as_str(), "%2f" | "%5c" | "%3a" | "%25")) => '%',
        "%25" if s.get(3..5).is_some_and(|n| matches!(n.to_ascii_lowercase().as_str(), "2f" | "5c" | "3a" | "25")) => '%',
        _ => return None,
    };
    Some((c, 3))
}

/// `piece` with the percent escapes of `/`, `\` and `:` decoded only in its
/// opening: up to the first character that follows a slash and is not a
/// separator, which is where a host begins. Nothing after that moves, so a
/// `%2F` in a user name stays in the user name (`github.com%2F@evil.example`
/// is a link to `evil.example`).
fn decode_opening(piece: &str) -> String {
    let mut s = piece.to_string();
    for _ in 0..4 {
        let next = decode_opening_once(&s);
        if next == s {
            break;
        }
        s = next;
    }
    s
}

fn decode_opening_once(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut rest, mut slash, mut after_sep) = (s, false, false);
    while let Some(c) = rest.chars().next() {
        let (c, used) = percent(rest).unwrap_or((c, c.len_utf8()));
        let sep = matches!(c, '/' | '\\' | ':');
        if slash && after_sep && !sep {
            break;
        }
        slash |= matches!(c, '/' | '\\');
        after_sep = sep;
        out.push(if c == '\\' { '/' } else { c });
        rest = &rest[used..];
    }
    out.push_str(rest);
    out
}

/// The host of a protocol-relative link (`//host/x`, `///host`, `/\host`,
/// `\\host`; also after `href=`, `src=` or a markdown label's `]:`): clients
/// and browsers take a backslash as a slash and ignore extra slashes. Any
/// non-empty run of labels with a dot counts (a browser accepts underscores,
/// escapes and non-ASCII letters in a host); one with no dot (`//localhost`,
/// `//intranet`, `//1`) counts at a link target (`target`) or after `=`, and a
/// bracketed one (`//[::1]`) anywhere, so a comment (`//TODO`) is not a link.
/// `lower` has its backslashes folded already ([`normalise`]).
fn scheme_relative_host(lower: &str, target: bool) -> Option<String> {
    let flat = lower.trim_start_matches(['[', ']', '!', ':']);
    // `href=//host`: an attribute, not a `?next=//x` inside an address.
    let attribute = flat.find("=//").filter(|i| !flat[..*i].contains(['/', ':', '?', '#']));
    let (rest, after_equals) = match attribute {
        Some(i) if !flat.starts_with("//") => (&flat[i + 1..], true),
        _ => (flat, false),
    };
    let rest = rest.strip_prefix("//")?.trim_start_matches('/');
    let host = host_of(rest);
    let labels: Vec<&str> = host.split('.').collect();
    let shaped = |ok: fn(char) -> bool| !host.is_empty() && labels.iter().all(|l| !l.is_empty() && l.chars().all(ok));
    let word = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '%') || (!c.is_ascii() && !c.is_whitespace() && !c.is_control());
    let dotted = labels.len() >= 2 && shaped(word);
    let bracketed = rest.starts_with('[') && shaped(|c| c.is_ascii_hexdigit() || c == ':' || c == '.');
    let dotless = (target || after_equals) && labels.len() == 1 && shaped(word);
    (dotted || bracketed || dotless).then_some(host)
}

/// The host of `rest` (what follows `scheme://`): no path, user info, port,
/// brackets or trailing dot; written as a browser reads it (see [`fold_host`]).
fn host_of(rest: &str) -> String {
    #[cfg(test)]
    HOST_WORK.with(|w| w.set(w.get() + rest.len()));
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    fold_host(host).trim_end_matches(['.', ',', ';', '!', '?']).to_string()
}

#[cfg(test)]
thread_local! {
    /// Bytes handed to [`host_of`] on this thread: tests count work, not time.
    static HOST_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A host as a browser reads it: percent escapes of ASCII letters, digits, `.`
/// and `-` decoded (an escape of a separator stays as written, so the host
/// never changes shape), ideographic full stops read as `.`, soft hyphens gone.
fn fold_host(host: &str) -> String {
    let mut out = String::with_capacity(host.len());
    let mut rest = host;
    while let Some(c) = rest.chars().next() {
        let mut used = c.len_utf8();
        match c {
            '%' => match rest.get(1..3).and_then(|h| u8::from_str_radix(h, 16).ok()).map(char::from) {
                Some(d) if d.is_ascii_alphanumeric() || matches!(d, '.' | '-' | '_') => {
                    out.push(d.to_ascii_lowercase());
                    used = 3;
                }
                _ => out.push('%'),
            },
            '\u{3002}' | '\u{ff0e}' | '\u{ff61}' => out.push('.'),
            '\u{ad}' => {}
            _ => out.push(c),
        }
        rest = &rest[used..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn scheme_breaks_of_any_count_are_deleted_like_a_browser() {
        for scheme in ["javascript", "https", "http"] {
            let (a, b) = scheme.split_at(2);
            for gap in ["\t".repeat(100), "&#9;".repeat(100), "\r\n".repeat(100), "&#10;&#x0D;".repeat(100)] {
                let text = format!("<a href=\"{a}{gap}{b}:evil.example\">x</a>");
                let found = links_in(&text, false);
                assert!(!found.is_empty(), "{scheme} {text:.40}");
            }
        }
        // Names longer than any scheme are not read, and breaks are not counted against the name.
        assert_eq!(strip_scheme_breaks(&format!("{}\t:", "a".repeat(41))), format!("{}\t:", "a".repeat(41)));
        assert_eq!(strip_scheme_breaks(&format!("ht{}tp:x", "\t".repeat(1000))), "http:x");
    }

    #[test]
    fn slashless_link_is_one_pass_over_a_piece() {
        for unit in ["http:@", "http:/", "https:[", "http:%@", "http::"] {
            let text = unit.repeat(100_000);
            HOST_WORK.with(|w| w.set(0));
            let _ = links_in(&text, true);
            let work = HOST_WORK.with(std::cell::Cell::get);
            assert!(work <= text.len() * 20, "{unit}: {work} bytes of host work for {}", text.len());
        }
    }

    #[test]
    fn t08_protocol_relative_and_backslash_links_are_links() {
        for text in [
            "[x](//evil.example/p)",
            "![i](//evil.example/i.png?d=1)",
            "[x]: //evil.example",
            "<a href=//evil.example>x</a>",
            "<img src=\"//evil.example/a.png\">",
            "[x](/\\evil.example)",
            "[x](\\\\evil.example/p)",
            "//EVIL.example/x",
        ] {
            for strict in [false, true] {
                let l: Vec<Link> = links_in(text, strict).into_iter().filter(|l| l.host != UNREADABLE_LINK).collect();
                assert_eq!(l.len(), 1, "{text} strict={strict}: {l:?}");
                assert_eq!(l[0].host, "evil.example", "{text}");
            }
        }
        assert!(links("// a comment //TODO and src//lib/x").is_empty());
        assert!(links("https://ok.example/?next=//other.example").iter().all(|l| l.host == "ok.example"));
    }

    /// #88 review text-1/2/3/6: a link is found whatever hides it (a query that
    /// holds `://`, extra or escaped slashes, entities, escapes, a host with no dot).
    #[test]
    fn review_text_hidden_forms_of_a_link_are_links() {
        for text in [
            "[x](//evil.example/login?r=https://github.com/x)",
            "<a href=//evil.example/?u=https://github.com>x</a>",
            "[x]: //evil.example#http://github.com",
            "![i](///evil.example/p.png?d=1)",
            "[x](////evil.example)",
            "[x](\\/\\/evil.example)",
            "[x](/\\/evil.example)",
            "[x](\\\\\\evil.example)",
            "[x](&#47;&#47;evil.example/p)",
            "[x](&#x2F;&#x2f;evil.example/p)",
            "[x](&sol;&sol;evil.example)",
            "[x](https&colon;//evil.example)",
            "[x](https:&#47;&#47;evil.example)",
            "[x](&amp;#47;&amp;#47;evil.example)",
            "[x](%2F%2Fevil.example)",
            "[x](https%3A%2F%2Fevil.example)",
            "[x](https:///evil.example)",
            "[x](https:\\/\\/evil.example)",
            "&lpar;//evil.example&rpar;",
        ] {
            for strict in [false, true] {
                let l = links_in(text, strict);
                assert!(l.iter().any(|l| l.host == "evil.example"), "{text} strict={strict}: {l:?}");
            }
        }
        for text in ["[x](&#x110000;//evil.example)", "&#123456789; %2 %zz &#xzz; &Tab;&NewLine;", "&#47//a.example/x"] {
            let _ = links_in(text, true);
        }
        assert_eq!(links("[x](&#47//a.example/x)")[0].host, "a.example");
        // The first link is not hidden behind the second.
        let hosts: Vec<String> = links("[x](//evil.example/?u=https://github.com)").into_iter().map(|l| l.host).collect();
        assert_eq!(hosts, ["evil.example", "github.com"]);
        // A host with no dot is a link where a target stands, not in a comment.
        for text in [
            "![](//localhost:8080/x?d=1)",
            "[x](//intranet)",
            "[x](//[::1]:9/x)",
            "<a href=//intranet/x>",
            "[x]: //intranet",
            "<img src='//1/x'>",
        ] {
            assert_eq!(links_in(text, true).len(), 1, "{text}");
        }
        assert_eq!(links("[x](//localhost/x)")[0].host, "localhost");
        for text in [
            "// a comment",
            "//TODO fix",
            "a/b//c",
            "see //TODO: later",
            "path a//b and c///d",
            "5 // 2",
            "&amp; &lt; &#; &#xZZ; &unknown; 100%",
        ] {
            assert!(links_in(text, true).is_empty(), "{text}: {:?}", links_in(text, true));
        }
    }

    /// #88 review text2-1: an escape of `/` in a user name stays in the user
    /// name; the host is the one a browser goes to.
    #[test]
    fn review_text2_an_escaped_slash_in_user_info_does_not_hide_the_host() {
        for text in [
            "[x](https://github.com%2F@evil.example/p?d=secret)",
            "[x](https://github.com%2f@evil.example)",
            "[x](https://github.com%5C@evil.example)",
            "[x](//github.com%2F@evil.example/p)",
            "[x](//github.com%5c@evil.example/p)",
            "[x](https://github.com&sol;@evil.example)",
            "[x](https%3A%2F%2Fgithub.com%2F@evil.example/p)",
            "[x](%2F%2Fgithub.com%2F@evil.example/p)",
        ] {
            let hosts: Vec<String> = links_in(text, false).into_iter().map(|l| l.host).collect();
            assert!(hosts.iter().any(|h| h == "evil.example"), "{text}: {hosts:?}");
            assert!(!hosts.iter().any(|h| h == "github.com") || text.contains("&sol;"), "{text}: {hosts:?}");
        }
        let only = spec("links: [github.com]");
        assert!(!only.violations(&draft("a", "", "", "[x](https://github.com%2F@evil.example/p)")).is_empty());
        // Escapes that open a link are still read, and a doubled one.
        let hosts = |t: &str| links(t).into_iter().map(|l| l.host).filter(|h| h != UNREADABLE_LINK).collect::<Vec<_>>();
        assert_eq!(hosts("[x](https%253A%252F%252Fevil.example/p)"), ["evil.example"]);
        assert_eq!(hosts("[x](https%3A%2F%2Fevil.example/p)"), ["evil.example"]);
        assert_eq!(hosts("[x](%2F%2Fevil.example/p)"), ["evil.example"]);
        assert_eq!(hosts("[x](https://evil.example%2Fpath)"), ["evil.example%2fpath"]);
    }

    /// #88 review text2-2: a protocol-relative host is a link whatever a browser
    /// would still accept as one.
    #[test]
    fn review_text2_scheme_relative_hosts_are_read_as_a_browser_reads_them() {
        for text in [
            "[x](//evil%2Eexample/p?d=secret)",
            "[x](//evil\u{3002}example/p)",
            "[x](//evil\u{ff0e}example/p)",
            "[x](//evil.exa&shy;mple)",
            "[x](//evil.exa\u{ad}mple)",
            "[x](//evil_a.example/p)",
            "[x](//%65vil.example)",
            "[x](//evil.example:8080/p)",
            "[x](//evil.example%2E/p)",
            "[x](//EVIL%2eEXAMPLE)",
        ] {
            let hosts: Vec<String> = links_in(text, false).into_iter().map(|l| l.host).filter(|h| h != UNREADABLE_LINK).collect();
            assert_eq!(hosts.len(), 1, "{text}: {hosts:?}");
            assert!(hosts[0].replace('_', "").ends_with("example") && hosts[0].contains('.'), "{text}: {hosts:?}");
        }
        assert_eq!(links("[x](//%65vil.example)")[0].host, "evil.example");
        assert_eq!(links("[x](//1.2.3.4:80/x)")[0].host, "1.2.3.4");
        assert_eq!(links("[x](//[2001:db8::1]:80/x)")[0].host, "2001:db8::1");
        // An escape of a separator never changes the host's shape.
        assert_eq!(links("[x](//a.example%2Fb.example)")[0].host, "a.example%2fb.example");
        assert!(links("see // and //. and //%zz").is_empty());
    }

    /// #88 review text2-3: character references decode in one scan.
    #[test]
    fn review_text2_a_run_of_ampersands_decodes_in_linear_time() {
        let amps = "&".repeat(1_000_000);
        assert!(links_in(&amps, true).is_empty());
        let mixed = "&x".repeat(500_000);
        assert!(links_in(&mixed, true).is_empty());
        let digits = format!("&#{}", "1".repeat(1_000_000));
        assert!(links_in(&digits, true).is_empty());
        // A name of the longest length still decodes, a longer one does not.
        assert_eq!(links("[x](&sol;&sol;evil.example)")[0].host, "evil.example");
        assert!(links("&abcdefghijklmnop; evil").is_empty());
        assert_eq!(decode_entities("&#47;&#x2f;&sol"), "//&sol");
    }

    /// #88 review text2-5: a dotless host is a link at a markdown or angle
    /// target, not after a bare parenthesis or quote in running text.
    #[test]
    fn review_text2_dotless_hosts_at_targets_only() {
        for text in [
            "![](<//localhost:8080/x?d=secret>)",
            "[x](<//localhost>)",
            "<//localhost>",
            "[x]( //intranet/x)",
            "[x](\n//intranet/x)",
            "[x]: //intranet",
            "<img src='//1/x'>",
            "<img src=\"//intranet/x\">",
        ] {
            assert_eq!(links_in(text, true).len(), 1, "{text}: {:?}", links_in(text, true));
        }
        for text in ["x = \"//TODO: fix\"", "say '//TODO' later", "(//TODO fix this)", "and (see //intranet) here", "print(\"//x\")"] {
            assert!(links_in(text, true).is_empty(), "{text}: {:?}", links_in(text, true));
        }
    }

    /// #88 review text3-1: a markdown client drops the backslash of an escape,
    /// so `\@` and `\:` in a user name move the host it opens.
    #[test]
    fn review_text3_a_backslash_escape_in_user_info_does_not_hide_the_host() {
        for text in [
            "[x](http://good.com\\@evil.example)",
            "[x](http://good.com\\:80@evil.example/p)",
            "[x](https://good.com\\@evil.example)",
            "[x](//good.com\\@evil.example)",
            "[x](http:&sol;&sol;good.com\\@evil.example)",
        ] {
            let hosts: Vec<String> = links_in(text, false).into_iter().map(|l| l.host).collect();
            assert!(hosts.iter().any(|h| h == "evil.example"), "{text}: {hosts:?}");
            assert!(hosts.iter().any(|h| h == "good.com"), "{text}: {hosts:?}");
        }
        let only = spec("links: [good.com]");
        assert!(!only.violations(&draft("a", "", "", "[x](http://good.com\\@evil.example)")).is_empty());
        assert!(!only.violations(&draft("a", "", "", "[x](http://good.com/a\\_b)")).is_empty(), "a backslash is not plain");
        assert_eq!(unescape("a\\\\b\\c\\"), "a/b/c/");
        assert_eq!(unescape("\\é"), "/é");
    }

    /// #88 review text3-2: a web scheme with no `//` is a link, and a tab or
    /// line break inside a scheme name does not hide it.
    #[test]
    fn review_text3_web_schemes_without_slashes_and_broken_scheme_names() {
        let hosts = |t: &str, strict: bool| links_in(t, strict).into_iter().map(|l| (l.scheme, l.host)).collect::<Vec<_>>();
        for text in [
            "[x](http:evil.example)",
            "<a href=\"http:evil.example\">x</a>",
            "[x](http:/evil.example)",
            "[x](http:\\evil.example)",
            "[x](http:\\\\\\evil.example)",
            "[x](HTTP:evil.example/p)",
            "[x](http:///evil.example)",
            "[x](ht&#9;tp:evil.example)",
            "[x](ht&Tab;tp://evil.example)",
            "<a href=\"ht\ttp:evil.example\">x</a>",
            "<a href=\"h\r\nttp://evil.example\">x</a>",
        ] {
            for strict in [false, true] {
                let found = hosts(text, strict);
                assert!(found.iter().any(|(s, h)| s.starts_with("http") && h == "evil.example"), "{text}: {found:?}");
            }
        }
        assert_eq!(
            hosts("[x](https:evil.example?u=http://good.com)", false).into_iter().filter(|(_, h)| h != UNREADABLE_LINK).collect::<Vec<_>>(),
            [("https".into(), "evil.example".into()), ("http".into(), "good.com".into())]
        );
        for (text, scheme) in [("ftp:evil.example", "ftp"), ("ws:evil.example", "ws"), ("wss:evil.example", "wss")] {
            assert_eq!(hosts(text, false)[0], (scheme.into(), "evil.example".into()), "{text}");
        }
        for text in [
            "[x](java&#9;script:alert(1))",
            "[x](jav&NewLine;ascript:alert(1))",
            "<a href=\"java\tscript:x\">",
            "[x](vbscript:x)",
            "[x](VBScript:x)",
        ] {
            let found = hosts(text, false);
            assert!(found.iter().any(|(s, _)| s.ends_with("script")), "{text}: {found:?}");
        }
        let none = spec("links: []");
        assert!(!none.violations(&draft("a", "", "", "[x](http:evil.example)")).is_empty());
        // Plain text stays plain.
        for text in [
            "time: 10:30",
            "note:foo",
            "see http: and https:",
            "http:",
            "ws: 5",
            "Note: a\nb: c",
            "a\nhttp\n b",
            "data\n: x",
            "xhttp:foo",
            "x-http:foo",
        ] {
            let found = links_in(text, false);
            assert!(found.iter().all(|l| l.scheme != "http" && l.scheme != "ws" && l.host != "foo"), "{text}: {found:?}");
        }
        assert!(links_in("time: 10:30 note:foo", true).is_empty());
        // Linear: many colons, newlines and scheme-like runs.
        let colons = "a:".repeat(500_000);
        assert!(links_in(&colons, true).is_empty());
        let breaks = "a\n".repeat(500_000);
        assert!(links_in(&breaks, true).is_empty());
        let long = format!("{}:", "a".repeat(1_000_000));
        assert!(links_in(&long, true).is_empty());
        assert_eq!(strip_scheme_breaks("x\nhttp\n:y"), "x\nhttp:y");
        assert_eq!(strip_scheme_breaks("é java\tscript:"), "é javascript:");
    }

    /// #88 review text5-1: a browser deletes every tab, carriage return and
    /// line feed inside a URL it is given whole (an attribute value, a markdown
    /// target, a reference definition, an autolink), wherever they stand.
    #[test]
    fn review_text5_breaks_inside_a_delimited_target_do_not_hide_the_host() {
        let hosts = |t: &str, strict: bool| links_in(t, strict).into_iter().map(|l| l.host).collect::<Vec<_>>();
        let urls = [
            "http://good.com\t.evil.example/x",
            "http://good.com\n.evil.example/x",
            "http://good.com&#9;.evil.example/x",
            "http://good.com&#10;.evil.example/x",
            "http://good.com&NewLine;.evil.example/x",
            "http:/\t/evil.example",
            "http:/&#10;/evil.example",
            "http:\t//evil.example",
            "http:&#9;//evil.example",
            "http\t://evil.example",
            "https://good.com\t@evil.example/",
            "https://good.com&#10;@evil.example/",
            "http://good.com:\t80@evil.example",
            "http://good.com:&#9;80@evil.example",
            "http://good.com\r\n.evil.example",
        ];
        for url in urls {
            for text in [
                format!("<a href=\"{url}\">x</a>"),
                format!("<a href='{url}'>x</a>"),
                format!("<a href={}>x</a>", url.replace('\t', "&#9;").replace('\n', "&#10;").replace('\r', "&#13;")),
                format!("[x]({url})"),
                format!("![x]({url})"),
                format!("<{url}>"),
                format!("[x]: {}", url.replace('\t', "&#9;").replace('\n', "&#10;").replace('\r', "&#13;")),
            ] {
                for strict in [false, true] {
                    let found = hosts(&text, strict);
                    assert!(found.iter().any(|h| h == "evil.example" || h == "good.com.evil.example"), "{text:?}: {found:?}");
                }
            }
        }
        let allowed = spec("links: [good.com]");
        assert!(!allowed.violations(&draft("a", "", "", "<a href=\"http://good.com\t.evil.example/x\">x</a>")).is_empty());
        assert!(allowed.violations(&draft("a", "", "", "<a href=\"http://good.com/x\">x</a>")).is_empty());
        let none = spec("links: []");
        assert!(!none.violations(&draft("a", "", "", "[x](http:/\t/evil.example)")).is_empty());
        // In running text a line break ends a link; nothing is joined.
        let found = hosts("see http://good.com\nevil.example today", false);
        assert_eq!(found, ["good.com"]);
        assert_eq!(hosts("see http://good.com\tevil.example today", false), ["good.com"]);
        assert!(!hosts("see <http://good.com> and\nevil.example", false).contains(&"good.comevil.example".to_string()));
        // Linear: openers with no closer and long runs.
        for unit in ["<", "](", "]: ", "=\"", "='", "=", "[x](a\t"] {
            let text = unit.repeat(200_000);
            let _ = links_in(&text, true);
        }
    }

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
        DraftText { automation, target: Some(target), subject: Some(subject), body, recipients: &[], page: None }
    }

    #[test]
    fn named_recipients_count_for_to() {
        let c = spec("to: ['*@example.org']");
        let cc = ["dev@example.org".to_string(), "x@evil.example".to_string()];
        let d = DraftText { automation: "a", target: None, subject: None, body: "hi", recipients: &cc, page: None };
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
        assert_eq!(hosts("javascript:alert(1)"), ["javascript|", "|(a link Hangar cannot read)"]);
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

    fn refused_unreadable(text: &str) -> bool {
        let only = spec("links: [good.com, github.com]");
        let none = spec("links: []");
        let a = only.violations(&draft("a", "", "", text));
        let b = none.violations(&draft("a", "", "", text));
        !a.is_empty() && !b.is_empty()
    }

    /// #88 review text6-1: balanced parentheses in a markdown target hide the host.
    #[test]
    fn review_text6_1_parentheses_in_a_target_are_a_link_hangar_cannot_read() {
        for text in [
            "[x](http://good.com(x)@evil.example)",
            "[x](http://good.com(&#9;)@evil.example)",
            "[x]: http://good.com(x)@evil.example",
            "<http://good.com(x)@evil.example>",
            "see http://good.com(x)@evil.example now",
            "http://good.com&#40;x&#41;@evil.example",
        ] {
            assert!(refused_unreadable(text), "{text}");
        }
        let msg = spec("links: [good.com]").violations(&draft("a", "", "", "[x](http://good.com(x)@evil.example)"));
        assert!(msg.iter().any(|v| v.contains("has a link Hangar cannot read")), "{msg:?}");
    }

    /// #88 review text6-2: an `=` in front of a target must not swallow it.
    #[test]
    fn review_text6_2_a_target_after_an_equals_sign_is_still_read() {
        for text in [
            "a=<http://good.com\t.evil.example>",
            "x= <http://good.com\t.evil.example>",
            "x=[a](http://good.com\t.evil.example)",
            "a\t=<http://good.com\r.evil.example>",
            "x=\"http://good.com\t.evil.example\"",
            "x=http://good.com@evil.example",
        ] {
            assert!(refused_unreadable(text), "{text:?}");
        }
        let hosts = |t: &str| links_in(t, false).into_iter().map(|l| l.host).collect::<Vec<_>>();
        assert!(hosts("a=<http://good.com\t.evil.example>").contains(&"good.com.evil.example".to_string()));
    }

    /// #88 review text6-3: a reference definition may put its target on the next line.
    #[test]
    fn review_text6_3_a_reference_target_on_the_next_line_is_read() {
        for text in
            ["[x]:\nhttp://good.com\t.evil.example", "[x]:\t http://good.com\t.evil.example", "[x]:\r\nhttp://good.com@evil.example"]
        {
            assert!(refused_unreadable(text), "{text:?}");
        }
        let hosts = |t: &str| links_in(t, false).into_iter().map(|l| l.host).collect::<Vec<_>>();
        assert!(hosts("[x]:\nhttp://good.com\t.evil.example").contains(&"good.com.evil.example".to_string()));
        let ok = spec("links: [github.com]");
        assert!(ok.violations(&draft("a", "", "", "[x]:\nhttps://github.com/a")).is_empty());
    }

    /// #88 review text6-4: an unclosed opener joins nothing in an ordinary
    /// message, and an unclosed link target is not plain.
    #[test]
    fn review_text6_4_unclosed_openers_in_ordinary_text_invent_no_hosts() {
        let hosts = |t: &str| links_in(t, false).into_iter().map(|l| l.host).collect::<Vec<_>>();
        assert_eq!(hosts("I <3 it\ngood.com"), ["good.com"]);
        assert_eq!(hosts("x=\"foo\nbar.com\""), ["bar.com"]);
        assert_eq!(hosts("see [docs](broken\nand more text\nexample.com"), ["example.com"]);
        let only = spec("links: [good.com]");
        for text in ["I <3 it\ngood.com", "a < b", "x <y and", "a < b and c > d", "x=\"foo\ngood.com\""] {
            assert!(only.violations(&draft("a", "", "", text)).is_empty(), "{text:?}");
        }
        for text in [
            "see [docs](http://good.com\nand more text\nexample.com",
            "an <http://good.com autolink never closed",
            "attr=\"http://good.com never closed",
            "[x](http://good.com \"title",
            "[x](<http://good.com",
        ] {
            assert!(refused_unreadable(text), "{text:?}");
        }
    }

    /// Ordinary messages and plain links stay unflagged.
    #[test]
    fn review_text6_plain_links_and_ordinary_text_are_readable() {
        let only = spec("links: [github.com, \"*.example.org\"]");
        for text in [
            "[x](https://github.com/x/y)",
            "[x](https://github.com/x/y \"a title\")",
            "![x](https://github.com/x.png)",
            "<a href=\"https://github.com/x/y?a=1#b\">x</a>",
            "<a href='https://github.com:443/x'>x</a>",
            "<a href=https://github.com/x>x</a>",
            "<https://github.com/x>",
            "a < b",
            "x <y and",
            "(see https://github.com/x)",
            "(see https://github.com/x).",
            "see https://github.com/x, and https://docs.example.org/y.",
            "a link at the end: https://github.com/x\nand text on the next line",
            "[x]: https://github.com/x\nnext line",
            "[x]: <https://github.com/x>",
            "meet at 10:30, note:foo, time: 10:30",
            "x = \"//TODO: fix\"",
            "**https://github.com/x**",
            "[a](https://a.example.org/p)[b](https://b.example.org/q)",
        ] {
            let v = only.violations(&draft("a", "", "", text));
            assert!(v.is_empty(), "{text:?}: {v:?}");
        }
        assert!(links("meet at 10:30, note:foo").is_empty());
        // Linear.
        for unit in ["<a:", "](http://a", "]:\n", "=\"a:", "(", "[x](http://a(", "http://a(("] {
            let _ = links_in(&unit.repeat(100_000), true);
        }
    }

    #[test]
    fn review_text6_plain_target_cases() {
        for ok in [
            "https://github.com/x/y?a=1#b",
            "http://[::1]:8080/x",
            "http://[2001:db8::1]/",
            "//host.example/x",
            "good.com/path",
            "mailto:a@b.example",
            "HTTPS://GITHUB.COM",
            "https://git-hub.example.org:443",
        ] {
            assert!(plain_target(ok), "{ok}");
        }
        for bad in [
            "http:evil.example",
            "foo+:x(",
            "foo:bar",
            "good.com:80",
            "1http://a.com",
            "http://",
            "http://a.com:",
            "http://a.com:80x",
            "http://a.com:123456",
            "http://[::1/x",
            "http://[]/x",
            "http://[zz]/x",
            "http://a b.com",
            "http://a.com\\x",
            "http://\u{e9}.com",
            "http://a_b.com",
            "http://a.com%2f@b.com",
            "x1:y",
            "1x:y",
            "ht tp://a.com",
        ] {
            assert!(!plain_target(bad), "{bad}");
        }
        assert!(plain_with_title("https://a.com \"t\"", true));
        assert!(plain_with_title("https://a.com 't'", true));
        assert!(!plain_with_title("https://a.com t", true));
        assert!(!plain_with_title("https://a.com \"t'", true));
        assert!(!plain_with_title("https://a.com \"", true));
        assert!(urlish("&#104;ttp://x", 0, false) && urlish("  //x.example", 0, true) && !urlish("//", 0, false) && !urlish("", 0, false));
        assert!(urlish("\\\\x.example", 0, false) && urlish("/\\x", 0, false) && !urlish("v1.2", 0, false) && !urlish("a..com", 0, false));
        assert!(!unreadable_word("a:b") && !unreadable_word("plain") && !unreadable_word("http:"));
        assert!(unreadable_word("http:evil.example") && unreadable_word("http://a.com\\y"));
    }

    fn readable(text: &str) -> bool {
        let only = spec("links: [github.com, en.wikipedia.org, example.com, example.org]");
        !links_in(text, false).iter().any(|l| l.host == UNREADABLE_LINK)
            && only.violations(&draft("a", "", "", text)).iter().all(|v| !v.contains("cannot read"))
    }

    /// #88 review text7-1: any control character fails closed, and a control
    /// character before a target never hides it.
    #[test]
    fn review_text7_1_a_control_character_is_a_link_hangar_cannot_read() {
        for text in [
            "<a href=\"\u{1}http://good.com\t.evil.example\">x</a>",
            "[x](\u{1}http://good.com\t.evil.example)",
            "<a href=\"\u{B}http://good.com\t.evil.example\">x</a>",
            "<a href=\u{1}http://good.com\t.evil.example>x</a>",
            "[x]: \u{1}http://good.com\t.evil.example",
            "[x](http://good.com\u{7f}.evil.example)",
            "hello \u{85} there",
            "hello \u{9f} there",
            "plain \u{0} text",
            "plain \u{1b}[31m text",
            "<a href=\"&#1;http://good.com\t.evil.example\">x</a>",
        ] {
            assert!(refused_unreadable(text), "{text:?}");
        }
        let one = spec("targets: ['*']\nlinks: [good.com]");
        let d = draft("a", "t\u{1}", "", "ok");
        assert!(one.violations(&d).iter().any(|v| v.contains("cannot read")));
        let d = draft("a", "t", "s\u{1}", "ok");
        assert!(one.violations(&d).iter().any(|v| v.contains("cannot read")));
        for ok in ["tab\there\r\nand lines", "a \u{a0} b", "caf\u{e9} \u{1F389}"] {
            assert!(readable(ok), "{ok:?}");
        }
        assert!(urlish("\u{1}http://x", 0, true));
    }

    /// #88 review lead-1: balanced parentheses after the authority are plain.
    #[test]
    fn review_lead_1_parentheses_in_a_path_are_plain() {
        for text in [
            "[Foo](https://en.wikipedia.org/wiki/Foo_(bar))",
            "see https://en.wikipedia.org/wiki/Foo_(bar) for more",
            "https://example.com/path_(with)_parens",
            "(see https://en.wikipedia.org/wiki/Foo_(bar))",
            "(see https://example.com/x).",
            "https://example.com/a?q=(1)#f(2)",
            "<https://en.wikipedia.org/wiki/Foo_(bar)>",
        ] {
            assert!(readable(text), "{text:?}");
        }
        for text in [
            "[x](https://example.com/a(b)",
            "see https://example.com/a(b now",
            "see https://example.com/a)b now",
            "[x](http://example.com(x)@evil.example/)",
            "see http://example.com(x)/y now",
            "[x](mailto:a(b)@example.com)",
        ] {
            assert!(refused_unreadable(text), "{text:?}");
        }
        assert!(
            plain_target("https://a.example/x_(y)") && !plain_target("https://a.example/x_)(y") && !plain_target("https://a.example/((")
        );
    }

    /// #88 review lead-2: Slack's `<url|label>` is a url and a label.
    #[test]
    fn review_lead_2_a_slack_link_ends_at_the_bar() {
        assert!(readable("<https://github.com/x/y|the PR>"));
        assert!(readable("see <https://github.com/x/y|a (note)> and <https://example.com|b>"));
        let hosts = |t: &str| links_in(t, false).into_iter().map(|l| l.host).collect::<Vec<_>>();
        assert!(hosts("<https://github.com/x/y|the PR>").contains(&"github.com".to_string()));
        assert!(refused_unreadable("<http://good.com(x)@evil.example|the PR>"));
        assert!(refused_unreadable("<http://good.com\\x|the PR>"));
    }

    /// #88 review text8-1: a bar never hides a userinfo or a second authority.
    #[test]
    fn review_text8_1_a_bar_does_not_split_a_word_or_a_url_label() {
        for text in [
            "<https://good.com|x@evil.example>",
            "see https://good.com|x@evil.example now",
            "<https://good.com|//evil.example>",
            "<https://good.com|http://evil.example>",
            "<https://good.com|a\\b>",
            "<https://good.com|x@evil.example",
        ] {
            assert!(refused_unreadable(text), "{text:?}");
        }
        for text in
            ["<https://github.com/x/y|the PR>", "<https://github.com/x/y|PR #12>", "a <https://x.com|b> and <https://y.com|c d> end"]
        {
            assert!(readable(text), "{text:?}");
        }
    }

    /// #88 review text9-1/text9-2: the label is judged on the decoded text; a
    /// URL with a path leaves its label free.
    #[test]
    fn review_text9_a_label_is_judged_by_where_it_sits() {
        for text in [
            "<https://good.com|x&#64;evil.example>",
            "<https://good.com|x&#x40;evil.example>",
            "<https://good.com|x&#0064;evil.example>",
            "<https://good.com|x&commat;evil.example>",
            "<https://good.com|x&colon;y>",
            "<https://good.com|a/b>",
            "<https://good.com|fix: the bug>",
            "<https://good.com|x%40evil.example>",
            "<https://github.com/o/r|docs/guide>x@y<https://good.com|a:b>",
            "<http://good.com(x)@evil.example/p|the PR>",
        ] {
            assert!(refused_unreadable(text), "{text:?}");
        }
        for text in [
            "<https://github.com/o/r/pull/1|PR: fix the thing>",
            "<https://github.com/o/r|docs/guide>",
            "<https://github.com/x/y|PR #12: fix>",
            "<https://github.com/x/y|PR 12/13>",
            "<https://github.com/x/y?a=1|fix: the bug>",
            "<https://github.com/x/y#top|CI: green a@b>",
            "<https://github.com/x/y|x&#64;y>",
            "<https://x.com|R&D>",
        ] {
            assert!(readable(text), "{text:?}");
        }
    }

    /// #88 review text8-2: trimming a closing `)` is one pass over the candidate.
    #[test]
    fn review_text8_2_trim_tail_does_linear_work() {
        let work = |n: usize| {
            let candidate = format!("https://a.com/{}{}", "()".repeat(n), ")".repeat(n));
            WORK.with(|w| w.set(0));
            assert_eq!(trim_tail(&candidate), format!("https://a.com/{}", "()".repeat(n)));
            WORK.with(Cell::get)
        };
        let (small, large) = (work(1000), work(4000));
        assert!(large <= 2 * (13 + 4 * 4000) + 8 && small < large, "{small} {large}");
        assert_eq!(trim_tail("x((y)"), "x((y");
        assert_eq!(trim_tail("x(y)).,"), "x(y)");
        assert_eq!(trim_tail(")"), "");
    }

    /// #88 review text7-2: an address in angle brackets is not a link target.
    #[test]
    fn review_text7_2_an_address_in_angle_brackets_is_not_a_link() {
        for text in ["Bob <bob@example.com> wrote", "cc: <bob@example.com>", "Thanks, Bob <bob@example.org>, is cc-ed", "<a@b.com>"] {
            assert!(readable(text), "{text:?}");
        }
        assert!(refused_unreadable("<http://good.com@evil.example>"));
        assert!(refused_unreadable("<bob@example.com/x(y>"));
    }

    /// #88 review text7-3: a markdown link closed by `)` and followed in the
    /// same word by text is readable.
    #[test]
    fn review_text7_3_text_glued_to_a_markdown_link_is_readable() {
        for text in [
            "_[a](https://github.com/o/r)_",
            "~~[a](https://github.com/o/r)~~",
            "[a](https://github.com/o/r)|[b](https://github.com/o/s)",
            "[a](https://github.com/o/r)\u{2014}nice",
            "[a](https://github.com/o/r)\u{1F389}",
            "[a](https://github.com/o/r)s",
            "[a](https://github.com/o/r)-x",
            "[a](https://github.com/o/r)/",
            "https://example.com\u{3002}",
            "https://example.com\u{3001}next",
        ] {
            assert!(readable(text), "{text:?}");
        }
        assert!(refused_unreadable("_[a](https://good.com@evil.example)_"));
        assert!(refused_unreadable("[a](https://good.com\\x)_ and more"));
        assert!(refused_unreadable("[a](http://good.com(x)@evil.example)x"));
    }

    /// #88 review text7-4: an unquoted `=` value is a target only when it
    /// starts with a scheme or `//`.
    #[test]
    fn review_text7_4_an_equals_sign_before_a_file_name_is_not_a_target() {
        for text in [
            "Pass the file (default=config.yaml) to the tool.",
            "use --output=report.pdf)",
            "rows (x=notes.txt) done",
            "<b>x=foo.js</b>",
            "Set name=my.service: it runs",
            "x=foo.js)",
        ] {
            assert!(readable(text), "{text:?}");
        }
        for text in ["x=http://good.com@evil.example", "x=//good.com@evil.example", "<a href=http://good.com(x)@evil.example>x</a>"] {
            assert!(refused_unreadable(text), "{text:?}");
        }
    }

    /// The ordinary messages stay readable, and the scan stays linear.
    #[test]
    fn review_text7_ordinary_messages_and_linear_time() {
        for text in [
            "Hi Bob,\n\nSee [the PR](https://github.com/x/y/pull/1) and https://github.com/x/y.\n\nThanks!",
            "meet at 10:30, note:foo, time: 10:30, a < b, x <y and",
            "(see https://github.com/x)",
            "<a href=\"https://github.com/x/y?a=1#b\">x</a>",
            "**[a](https://github.com/x)**, [b](https://github.com/y).",
        ] {
            assert!(readable(text), "{text:?}");
        }
        for unit in ["[a](http://b/(", "(((", "<a|", "=x.js)", "\u{1}", "](http://a)", "http://a/(x)"] {
            let _ = links_in(&unit.repeat(100_000), true);
        }
    }

    #[test]
    fn a_page_goes_only_under_a_listed_parent_and_only_a_listed_or_own_page_changes() {
        use crate::page::Mode;
        let c = ContractSpec {
            parents: vec!["1F2E3D4C5B6A47989A0B1C2D3E4F5A6B".into()],
            pages: vec!["9a8b7c6d-5e4f-4321-8a9b-0c1d2e3f4a5b".into()],
            ..Default::default()
        };
        let at = |mode, id, own| DraftText { page: Some(PageRef { mode, id, own }), body: "x", ..Default::default() };
        let parent = "1f2e3d4c-5b6a-4798-9a0b-1c2d3e4f5a6b";
        assert!(c.violations(&at(Mode::Create, parent, false)).is_empty(), "spelled either way");
        assert!(c.violations(&at(Mode::Replace, "9a8b7c6d5e4f43218a9b0c1d2e3f4a5b", false)).is_empty());
        assert!(c.violations(&at(Mode::Append, "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee", true)).is_empty(), "a page the action created");
        let broken = |d: DraftText<'_>| c.violations(&d).join("|");
        assert!(broken(at(Mode::Create, "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee", false)).contains("would create a page under"));
        assert!(
            broken(at(Mode::Create, "9a8b7c6d-5e4f-4321-8a9b-0c1d2e3f4a5b", true)).contains("would create a page under"),
            "a page to change is not a parent, own or not"
        );
        assert!(broken(at(Mode::Replace, parent, false)).contains("not listed and was not created"), "a parent is not a page to change");
        assert!(broken(DraftText::default()).contains("is not for a page"));
        let words = c.describe().join(";");
        assert!(words.contains("new pages only directly under") && words.contains("and the pages it created"), "{words}");
        let only_parents = ContractSpec { parents: vec!["1".into()], ..Default::default() }.describe().join(";");
        assert!(only_parents.contains("changes only the pages it created"), "{only_parents}");
        let only_pages = ContractSpec { pages: vec!["2".into()], ..Default::default() }.describe().join(";");
        assert!(only_pages.contains("creates no page") && only_pages.contains("changes only 2"), "{only_pages}");
        assert!(ContractSpec { parents: vec!["a b".into()], pages: vec![" ".into()], ..Default::default() }.validate().len() == 2);
    }
}
