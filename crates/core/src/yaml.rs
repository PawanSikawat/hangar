//! The one place Hangar names its YAML library.
//!
//! `serde_yaml` is unmaintained; `serde_norway` is its maintained fork with the same
//! API. Every other module goes through these functions, so swapping the library is
//! a change to this file only.

pub use serde_norway::Error;
pub use serde_norway::Value;

/// `s` as a double-quoted YAML scalar on one line. JSON string quoting is valid YAML, and escapes the characters below
/// U+0020; the others a YAML reader treats as a break or cannot hold raw (U+007F, U+0080 to U+009F including U+0085,
/// U+2028, U+2029, U+FFFE, U+FFFF) are written as `\uXXXX` too, so what is read back is what was written (#88 A05-F003).
pub fn quote(s: &str) -> String {
    serde_json::to_string(s)
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{FFFE}' | '\u{FFFF}') {
                format!("\\u{:04X}", c as u32)
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// Parse a YAML document into `T`.
pub fn from_str<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Error> {
    serde_norway::from_str(text)
}

/// Run a seed over a single YAML document, without building a value first.
pub fn from_str_seed<'de, S: serde::de::DeserializeSeed<'de>>(text: &'de str, seed: S) -> Result<S::Value, Error> {
    use serde::de::Error as _;
    let mut docs = serde_norway::Deserializer::from_str(text);
    let first = docs.next().ok_or_else(|| Error::custom("the file is empty"))?;
    let out = seed.deserialize(first)?;
    if docs.next().is_some() {
        return Err(Error::custom("the file holds more than one YAML document"));
    }
    Ok(out)
}

/// Render `value` as a YAML document.
pub fn to_string<T: serde::Serialize>(value: &T) -> Result<String, Error> {
    serde_norway::to_string(value)
}

/// Convert an already-parsed YAML value into `T`.
pub fn from_value<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_norway::from_value(value)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_quoted_string_reads_back_as_written_whatever_it_holds() {
        for s in [
            "plain",
            "a: b # c",
            "line\nbreak\ttab",
            "a\u{85}b",
            "a\u{2028}b\u{2029}c",
            "x\u{7f}\u{80}\u{9f}y",
            "\u{fffe}\u{ffff}",
            "q\"uote\\",
            "é日本",
            "",
        ] {
            let q = super::quote(s);
            assert!(!q.chars().any(|c| c.is_control()), "{q:?}");
            assert_eq!(super::from_str::<String>(&q).as_deref().ok(), Some(s), "{q}");
        }
    }
}
