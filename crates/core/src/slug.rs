//! Identifiers for definitions.
//!
//! Every definition is named by its file or folder name, so ids double as path
//! components: lowercase ASCII letters, digits, `-` and `_`, starting with a letter
//! or digit, at most 64 characters.

/// The longest id accepted.
pub const MAX_LEN: usize = 64;

/// Check that `id` is a valid definition id.
pub fn validate(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("id is empty".into());
    }
    if id.len() > MAX_LEN {
        return Err(format!("id `{id}` is longer than {MAX_LEN} characters"));
    }
    let mut chars = id.chars();
    let first = chars.next().unwrap_or_default();
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Err(format!("id `{id}` must start with a lowercase letter or digit"));
    }
    if let Some(bad) = id.chars().find(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-' || *c == '_')) {
        return Err(format!("id `{id}` contains `{bad}`; use lowercase letters, digits, `-` or `_`"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate;

    #[test]
    fn accepts_path_safe_ids() {
        for ok in ["vote", "release-vote", "rc_2", "3d"] {
            assert!(validate(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn refuses_ids_that_are_not_path_safe() {
        for bad in ["", "Vote", "-x", "a/b", "a b", "../x", &"x".repeat(65)] {
            assert!(validate(bad).is_err(), "{bad}");
        }
    }
}
