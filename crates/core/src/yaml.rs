//! The one place Hangar names its YAML library.
//!
//! `serde_yaml` is unmaintained; `serde_norway` is its maintained fork with the same
//! API. Every other module goes through these functions, so swapping the library is
//! a change to this file only.

pub use serde_norway::Error;
pub use serde_norway::Value;

/// Parse a YAML document into `T`.
pub fn from_str<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Error> {
    serde_norway::from_str(text)
}

/// Render `value` as a YAML document.
pub fn to_string<T: serde::Serialize>(value: &T) -> Result<String, Error> {
    serde_norway::to_string(value)
}

/// Convert an already-parsed YAML value into `T`.
pub fn from_value<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_norway::from_value(value)
}
