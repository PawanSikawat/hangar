//! Definition specs: the shape of every user-written file.
//!
//! Each spec deserializes strictly (`deny_unknown_fields` where the shape is
//! closed) so a typo is reported instead of silently ignored, and exposes a
//! `validate()` that returns every problem it finds rather than the first.

pub mod action;
pub mod automation;
pub mod check;
pub mod connector;
pub mod doc;
pub mod knowledge;
pub mod settings;

pub use action::{ActionKind, ActionSpec};
pub use automation::AutomationSpec;
pub use check::CheckSpec;
pub use connector::ConnectorSpec;
pub use doc::{Doc, DocKind};
pub use knowledge::KnowledgeSpec;
pub use settings::Settings;

/// Validate a cron expression. Accepts the common five-field form
/// (`min hour dom month dow`) as well as the six/seven-field forms with seconds.
pub fn parse_cron(expr: &str) -> Result<cron::Schedule, String> {
    use std::str::FromStr;
    let fields = expr.split_whitespace().count();
    let normalized = if fields == 5 { format!("0 {expr}") } else { expr.to_string() };
    cron::Schedule::from_str(&normalized).map_err(|e| format!("invalid cron `{expr}`: {e}"))
}

/// Validate a regular expression used in a definition.
pub(crate) fn check_regex(field: &str, pattern: &str, problems: &mut Vec<String>) {
    if let Err(e) = regex::Regex::new(pattern) {
        problems.push(format!("{field}: invalid regex `{pattern}`: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::parse_cron;

    #[test]
    fn five_field_cron_is_accepted() {
        assert!(parse_cron("0 9 * * 1-5").is_ok());
        assert!(parse_cron("0 0 9 * * Mon-Fri").is_ok());
        assert!(parse_cron("every day").is_err());
    }
}
