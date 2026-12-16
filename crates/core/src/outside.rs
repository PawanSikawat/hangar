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
}

/// A link the app may open: `http` or `https` only, without spaces or
/// control characters. Anything else (`javascript:`, `data:`, `file:`) is
/// refused, so an agent or an event cannot plant a link that runs script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct WebUrl(String);

impl WebUrl {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let lower = s.to_ascii_lowercase();
        let ok = (lower.starts_with("https://") || lower.starts_with("http://"))
            && s.len() > "http://".len()
            && !s.chars().any(|c| c.is_whitespace() || c.is_control());
        ok.then(|| Self(s.to_string()))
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
        if crate::names::is_host_name(v) { Ok(Self(v.to_string())) } else { Err(format!("`{v}` is not a host name")) }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_http_only() {
        assert_eq!(WebUrl::parse(" https://x.org/a ").map(|u| u.to_string()), Some("https://x.org/a".into()));
        for bad in ["javascript:alert(1)", "data:text/html,x", "file:///etc", "http://", "https://x.org/a b", "ftp://x"] {
            assert!(WebUrl::parse(bad).is_none(), "{bad}");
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
        assert_eq!(ModelName::parse(Some(" sonnet ")).map(|m| m.map(ModelName::into_string)), Ok(Some("sonnet".into())));
        assert_eq!(ModelName::parse(Some("  ")), Ok(None));
        assert_eq!(ModelName::parse(None), Ok(None));
        assert!(ModelName::parse(Some("--dangerously-skip")).is_err() && ModelName::parse(Some("a b")).is_err());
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
