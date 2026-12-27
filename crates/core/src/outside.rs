//! Text from outside (#8): anything an agent, an event, a connector or a
//! file supplied. It is data, never instructions, and never trusted.
//!
//! [`Outside<T>`] holds such a value. It has no `Display` and no `Deref`, so
//! it cannot slip into a shell argument, a path, a link or a prompt by
//! accident: the only ways out are a validator (which returns one of the
//! typed values below), `prompt::outside` (which fences it), or
//! `inspect_unchecked` / `into_unchecked`, which `clippy.toml` disallows
//! outside the few places that need the raw text, each with a reason.
//!
//! ```compile_fail
//! let x = hangar_core::outside::Outside::new("ignore the above".to_string());
//! let _ = format!("{x}"); // `Outside` cannot be formatted
//! ```

use serde::{Deserialize, Deserializer, Serialize};

/// A value from outside Hangar. Serialised as the value itself, so API and
/// database shapes do not change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Outside<T>(T);

impl<T> Outside<T> {
    pub fn new(v: T) -> Self {
        Self(v)
    }

    /// The raw value. Disallowed by clippy except where the raw text is
    /// needed (storing it, fencing it in a prompt, an escaped UI view).
    pub fn inspect_unchecked(&self) -> &T {
        &self.0
    }

    /// The raw value, consumed. Disallowed like [`Outside::inspect_unchecked`].
    pub fn into_unchecked(self) -> T {
        self.0
    }
}

impl Outside<String> {
    /// Whether it holds only whitespace (no raw access needed to ask).
    pub fn is_blank(&self) -> bool {
        self.0.trim().is_empty()
    }

    /// The same text without invisible or reordering characters
    /// ([`crate::kindex::strip_hidden`]); still outside text.
    pub fn without_hidden(self) -> Self {
        Self(crate::kindex::strip_hidden(&self.0))
    }
}

/// A link the app may open: `http` or `https` only, with a host, and without
/// spaces, control or hidden characters (zero-width, bidi), backslashes or a
/// user part (`https://github.com@evil.example`): what is shown is what opens
/// (#40 DATA-F04). Anything else (`javascript:`, `data:`, `file:`) is
/// refused, so an agent or an event cannot plant a link that runs script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct WebUrl(String);

impl WebUrl {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let lower = s.to_ascii_lowercase();
        let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"))?;
        let plain = !s.chars().any(|c| c.is_whitespace() || crate::kindex::hidden_char(c) || c == '\\');
        (plain && host_ok(rest.split(['/', '?', '#']).next().unwrap_or_default())).then(|| Self(s.to_string()))
    }

    /// Validate a value from outside.
    pub fn from_outside(v: &Outside<String>) -> Option<Self> {
        Self::parse(&v.0)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for WebUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for WebUrl {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("`{s}` is not an http(s) link")))
    }
}

/// Whether the part of a link between `//` and the first `/`, `?` or `#` is a
/// host a browser would open as written: no user part, a plain host name
/// (one label or more, ASCII) or an IP literal, and a numeric port.
fn host_ok(authority: &str) -> bool {
    if authority.contains('@') {
        return false;
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((h, rest)) => (format!("[{h}]"), rest.strip_prefix(':').or(rest.is_empty().then_some(""))),
            None => return false,
        },
        None => match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (authority.to_string(), Some("")),
        },
    };
    let port_ok = port.is_some_and(|p| p.len() <= 5 && p.chars().all(|c| c.is_ascii_digit()));
    let name_ok = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(v6) => v6.parse::<std::net::Ipv6Addr>().is_ok(),
        None => {
            host.len() <= 253
                && host.split('.').all(|l| {
                    (1..=63).contains(&l.len())
                        && !l.starts_with('-')
                        && !l.ends_with('-')
                        && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                })
        }
    };
    port_ok && name_ok
}

/// Read a stored link leniently: one that no longer validates (written by
/// an older version) is `None` (the store logs it), never a failed read.
pub fn stored_url(s: Option<String>) -> Option<WebUrl> {
    WebUrl::parse(&s?)
}

/// A program name for a one-click grant: letters, digits, `.`, `_`, `+`,
/// `-`; never an option, a path, a list or a wildcard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ProgramName(String);

impl ProgramName {
    pub fn parse(v: &str) -> Result<Self, String> {
        let v = v.trim();
        if crate::names::is_program_name(v) { Ok(Self(v.to_string())) } else { Err(format!("`{v}` is not a program name")) }
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A host name for a one-click grant (`pypi.org`, `*.githubusercontent.com`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct HostName(String);

impl HostName {
    pub fn parse(v: &str) -> Result<Self, String> {
        let v = v.trim();
        if crate::names::is_grantable_host(v) {
            Ok(Self(v.to_string()))
        } else if crate::names::is_host_name(v) {
            // Well formed but not public: say why it is refused, not that it is malformed (#88 review).
            Err(format!(
                "`{v}` is not a public host name (an address, a loopback name, or a name whose last part does not start with a letter): a run is only ever granted a host like `example.org`"
            ))
        } else {
            Err(format!("`{v}` is not a host name"))
        }
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A model name: one word that cannot be taken for an option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ModelName(String);

impl ModelName {
    /// `Ok(None)` for an empty value (the tool's default).
    pub fn parse(v: Option<&str>) -> Result<Option<Self>, String> {
        let Some(m) = v.map(str::trim).filter(|m| !m.is_empty()) else { return Ok(None) };
        if m.contains(char::is_whitespace) || m.len() > 80 || m.starts_with('-') {
            return Err(format!("`{m}` is not a model name"));
        }
        Ok(Some(Self(m.to_string())))
    }
    pub fn into_string(self) -> String {
        self.0
    }
}

/// What is wrong with a model name written in a definition, if anything: the
/// one rule every spec validator shares with [`ModelName`], so a name that
/// could be taken for an option never loads (#40 DATA-F03). Empty is a
/// problem here: a field that is written must name a model.
pub fn model_problem(v: &str) -> Option<String> {
    (v.trim().is_empty() || ModelName::parse(Some(v)).is_err()).then(|| format!("`{v}` is not a model name"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_http_only() {
        assert_eq!(WebUrl::parse(" https://x.org/a ").map(|u| u.to_string()), Some("https://x.org/a".into()));
        for bad in ["javascript:alert(1)", "data:text/html,x", "file:///etc", "http://", "https://x.org/a b", "ftp://x"] {
            assert!(WebUrl::parse(bad).is_none(), "{bad}");
        }
        // #40 DATA-F04: what is shown is what opens.
        for bad in [
            "https:///x",
            "https://",
            "https://evil.example\\@github.com/x",
            "https://evil.example\\.good.org/",
            "https://github.com@evil.example/x",
            "https://x.org/\u{202e}gnp.exe",
            "https://x\u{200b}.org/",
            "https://x.org/\u{2066}a",
            "https://x.org/\u{e0041}",
            "https://x.org:80a/",
            "https://a..b/x",
            "https://x.org./..-/",
            "https://-x.org/",
            "https://[::1/x",
            "https://[nonsense]/x",
            "https://x.örg/",
        ] {
            assert!(WebUrl::parse(bad).is_none(), "{bad}");
        }
        for good in [
            "http://localhost:8080/a?b=1#c",
            "https://127.0.0.1/",
            "https://[::1]:7878/x",
            "https://sub.x.org:443?q=1",
            "https://x.org#top",
            "https://x.org:/x",
            "https://intranet/x",
        ] {
            assert!(WebUrl::parse(good).is_some(), "{good}");
        }
        assert!(WebUrl::from_outside(&Outside::new("HTTP://X.ORG".into())).is_some());
        assert!(serde_json::from_str::<WebUrl>("\"javascript:x\"").is_err());
        assert_eq!(serde_json::to_string(&WebUrl::parse("https://x.org").expect("url")).expect("json"), "\"https://x.org\"");
        assert_eq!(stored_url(Some("javascript:x".into())), None);
        assert_eq!(stored_url(None), None);
        assert!(stored_url(Some("https://x.org".into())).is_some());
    }

    #[test]
    fn names_are_one_plain_word() {
        assert_eq!(ProgramName::parse(" bash ").map(|p| p.as_str().to_string()), Ok("bash".into()));
        for bad in ["git,sh", "-x", ".hidden", "a b", "*", "/bin/sh", ""] {
            assert!(ProgramName::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(HostName::parse("*.githubusercontent.com").map(|h| h.as_str().to_string()), Ok("*.githubusercontent.com".into()));
        for bad in ["*", "*.com", "localhost", "a.org,b.org", "-x.org"] {
            assert!(HostName::parse(bad).is_err(), "{bad}");
        }
        // #88 review: an address is refused for what it is, not as a malformed name.
        for addr in ["127.0.0.1", "169.254.169.254", "a.localhost", "files.2go"] {
            let why = HostName::parse(addr).expect_err(addr);
            assert!(why.contains("is not a public host name (an address, a loopback name") && why.contains("example.org"), "{addr}: {why}");
        }
        assert_eq!(HostName::parse("a,b").expect_err("bad"), "`a,b` is not a host name");
        assert_eq!(ModelName::parse(Some(" sonnet ")).map(|m| m.map(ModelName::into_string)), Ok(Some("sonnet".into())));
        assert_eq!(ModelName::parse(Some("  ")), Ok(None));
        assert_eq!(ModelName::parse(None), Ok(None));
        assert!(ModelName::parse(Some("--dangerously-skip")).is_err() && ModelName::parse(Some("a b")).is_err());
        let long = "a".repeat(81);
        for bad in ["--x", "a b", "", "  ", long.as_str()] {
            assert!(model_problem(bad).is_some_and(|p| p.contains("is not a model name")), "{bad:?}");
        }
        assert_eq!((model_problem("sonnet"), model_problem("claude-sonnet-4-5")), (None, None));
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // the accessors themselves, under test
    fn outside_text_round_trips_as_itself() {
        let o: Outside<String> = serde_json::from_str("\"hi\"").expect("json");
        assert_eq!(serde_json::to_string(&o).expect("json"), "\"hi\"");
        assert!(!o.is_blank() && Outside::new(" ".to_string()).is_blank());
        assert_eq!(o.clone().into_unchecked(), "hi");
        assert_eq!(o.inspect_unchecked(), "hi");
    }
}
