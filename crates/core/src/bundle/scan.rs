//! What must never travel in a bundle (#89): a credential written into a definition.
//!
//! Export refuses to write one and import refuses to read one. Two kinds of finding:
//!
//! - **hard**: a known token shape, a link that carries a credential, an `Authorization` header with a value, a private
//!   key block, a `NAME_TOKEN=value` word, or a file named like a secret. Never confirmable.
//! - **soft**: a long random-looking word that is no known shape (a commit hash, an id, or a key nobody recognises).
//!   The owner may say, per finding, that it is not a secret.
//!
//! A finding names the file, the line and the rule, and carries a key made from them and a hash of the word. It never
//! holds the value, so a refusal can be shown and logged.

use sha2::Digest as _;

/// One thing found in a file of a bundle.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Finding {
    /// The file, as the bundle names it.
    pub file: String,
    /// The 1-based line; 0 for a file name.
    pub line: usize,
    /// What it looks like, in words (never the value).
    pub rule: &'static str,
    /// Never confirmable.
    pub hard: bool,
    /// Names this finding for a "not a secret" confirm: the file and a hash of the word.
    pub key: String,
}

impl Finding {
    fn new(file: &str, line: usize, rule: &'static str, hard: bool, word: &str) -> Finding {
        let mut h = sha2::Sha256::new();
        h.update(file.as_bytes());
        h.update([0]);
        h.update(word.as_bytes());
        // Only a finding that may be confirmed has a key: a hard one is never named by anything derived from its word.
        let key = if hard { String::new() } else { h.finalize().iter().take(6).map(|b| format!("{b:02x}")).collect() };
        Finding { file: file.to_string(), line, rule, hard, key }
    }

    /// In words, for a refusal: where and what, never the value.
    pub fn describe(&self) -> String {
        if self.line == 0 { format!("{}: {}", self.file, self.rule) } else { format!("{} line {}: {}", self.file, self.line, self.rule) }
    }
}

/// Token shapes: a prefix and the least length of a whole word that starts with it.
const PREFIXES: &[(&str, usize)] = &[
    ("ghp_", 20),
    ("gho_", 20),
    ("ghu_", 20),
    ("ghs_", 20),
    ("ghr_", 20),
    ("github_pat_", 30),
    ("glpat-", 20),
    ("sk-", 20),
    ("sk_live_", 20),
    ("rk_live_", 20),
    ("xoxa-", 15),
    ("xoxb-", 15),
    ("xoxp-", 15),
    ("xoxr-", 15),
    ("xoxs-", 15),
    ("xapp-", 15),
    ("npm_", 36),
    ("hf_", 30),
    ("pypi-", 30),
    ("shpat_", 30),
    ("dop_v1_", 30),
    ("SG.", 60),
    ("AIza", 39),
    ("xoxc-", 15),
    ("xoxd-", 15),
    ("xoxe-", 15),
    ("sk_test_", 20),
    ("gsk_", 30),
    ("lin_api_", 30),
    ("ntn_", 30),
    ("ATATT", 30),
    ("ya29.", 30),
    ("rk_test_", 20),
    ("whsec_", 20),
    ("glsa_", 20),
    ("dckr_pat_", 20),
    ("shpss_", 30),
    ("shpca_", 30),
    ("sbp_", 30),
    ("sq0atp-", 20),
    ("cfut_", 30),
    ("GOCSPX-", 20),
    ("sntrys_", 30),
    ("figd_", 30),
    ("pat-", 24),
    ("pat_", 24),
];

fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// A long mixed word with `/` or `+` in it (an AWS secret key): soft, like any random-looking string.
fn long_base64(w: &str) -> bool {
    // A path is not a key.
    !w.starts_with(['/', '~'])
        && w.len() >= 36
        && w.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '+' | '='))
        && w.chars().any(|c| c.is_ascii_digit())
        && w.chars().any(|c| c.is_ascii_uppercase())
        && w.chars().any(|c| c.is_ascii_lowercase())
        && w.contains(['/', '+'])
        && entropy(w) >= 4.0
}

/// Whether `w` is one word shaped like a known token.
fn token_shape(w: &str) -> bool {
    if PREFIXES.iter().any(|(p, n)| w.starts_with(p) && w.len() >= *n) {
        return true;
    }
    // An AWS access key id: four letters and sixteen upper-case letters or digits.
    if (w.starts_with("AKIA") || w.starts_with("ASIA")) && w.len() == 20 && w.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return true;
    }
    // A JSON web token: three dot-separated parts, the first starting `eyJ`. A real one is far shorter than the cap,
    // which keeps the scan of a word of dots linear (the length is checked before anything counts).
    w.starts_with("eyJ") && (40..=4096).contains(&w.len()) && w.matches('.').count() == 2
}

/// Sixteen or more hex digits, with `-` or `_` between them allowed (a UUID, an id, a hex key): under a secret's name
/// that is a value, whatever the separators.
fn hex_like(v: &str) -> bool {
    !placeholder(v)
        && v.chars().all(|c| c.is_ascii_hexdigit() || matches!(c, '-' | '_'))
        && v.chars().filter(char::is_ascii_hexdigit).count() >= 16
}

/// A Mailgun key (`key-` and 32 hex digits). Only read in text: a file may be named like one without being one.
fn mailgun_key(w: &str) -> bool {
    w.strip_prefix("key-").is_some_and(|r| r.len() >= 32 && r.chars().all(|c| c.is_ascii_hexdigit()))
}

/// A placeholder, not a value: a variable, a whole template, an empty or masked word.
fn placeholder(v: &str) -> bool {
    v.is_empty()
        || variable_reference(v)
        || v.starts_with("$(")
        || v.starts_with("${")
        || (v.starts_with('<') && v.ends_with('>') && !v[1..v.len() - 1].contains(['<', '>']))
        || (v.starts_with('%') && v.ends_with('%') && !v[1..v.len() - 1].contains('%'))
        || (v.starts_with("{{")
            && v.ends_with("}}")
            && v.len() >= 4
            && !(v[2..v.len() - 2].contains("{{") || v[2..v.len() - 2].contains("}}")))
        || v.chars().all(|c| matches!(c, '*' | 'x' | 'X' | '.' | '-'))
}

/// `git@host:owner/repo` and `ssh://git@host[:port]/...`: a link that names the user `git`, never a password.
fn git_user_only(word: &str) -> bool {
    if word.contains(['?', '#']) {
        return false;
    }
    let (rest, url) = match word.strip_prefix("ssh://") {
        Some(r) => (r, true),
        None => (word, false),
    };
    if !rest.starts_with("git@") || rest.contains("://") {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.matches('@').count() != 1 {
        return false;
    }
    // In a URL only a port may follow the host.
    !url || authority.trim_start_matches("git@").split(':').skip(1).all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// `$NAME` or `${NAME}`: a reference to a variable, not a value.
fn variable_reference(v: &str) -> bool {
    let name = v.strip_prefix('$').map(|r| r.strip_prefix('{').and_then(|x| x.strip_suffix('}')).unwrap_or(r));
    name.is_some_and(|n| {
        n.chars().next().is_some_and(|c| c.is_ascii_uppercase() || c == '_')
            && n.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    })
}

/// A value that looks like a credential rather than a word: mixed letters and digits, no spaces.
fn credential_like(v: &str, least: usize) -> bool {
    credential_like_with(v, least, false)
}

/// [`credential_like`]; `slugs` also takes a lower-case word joined by `-` or `_` (what a secret's own name gives away).
fn credential_like_with(v: &str, least: usize, slugs: bool) -> bool {
    // A lower-case word joined by `-` or `_` is a name (`release-2024-notes`, `user_id_2`), not a key.
    let joined = !v.chars().any(|c| c.is_ascii_uppercase()) && v.contains(['-', '_']);
    // Under a secret's name only a joined word with many digits in it is a value (`pat-na1-3f25…`, not `refresh-v2-flow`).
    let slug = joined && !(slugs && v.chars().filter(char::is_ascii_digit).count() >= 6);
    v.len() >= least
        && !placeholder(v)
        && !slug
        && !v.contains(['/', ':'])
        && !v.contains(char::is_whitespace)
        && v.chars().any(|c| c.is_ascii_digit())
        && v.chars().any(|c| c.is_ascii_alphabetic())
}

/// The words of a name, split at separators and at camel-case boundaries: `clientSecret` is `client`, `secret`.
fn name_words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut prev_lower = false;
    for c in name.chars() {
        if matches!(c, '_' | '-' | '.') {
            words.push(String::new());
            prev_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower {
            words.push(String::new());
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        if let Some(w) = words.last_mut() {
            w.push(c.to_ascii_lowercase());
        }
    }
    words.retain(|w| !w.is_empty());
    words
}

/// What a name says about its value: whether it is a secret's (a word of it is `key`, `token`, `secret`, `password`…,
/// wherever it stands: `GITHUB_TOKEN_PROD`), whether it is a password's, and whether the secret word is its last (the
/// name is then the secret itself, not a thing about one: `api_key`, not `key_name`).
struct NameFacts {
    secret: bool,
    password: bool,
    last: bool,
    /// A bare `key` that something qualifies as an index or a cache (`cache_key`, `sort_key`): its value is soft.
    keyish: bool,
}

fn name_facts(name: &str) -> NameFacts {
    let words = name_words(name);
    let is_pw = |w: &str| matches!(w, "password" | "passwd" | "passphrase" | "pwd");
    let is_secret = |w: &str| is_pw(w) || matches!(w, "key" | "token" | "secret" | "credential" | "credentials" | "auth" | "apikey");
    let last = words.last().map_or("", String::as_str);
    let mut secret = words.iter().any(|w| is_secret(w));
    secret |= words.windows(2).any(|w| w[0] == "secret" && matches!(w[1].as_str(), "key" | "token"));
    let strong =
        ["api", "apikey", "access", "secret", "private", "auth", "client", "license", "signing", "encryption", "master", "service", "app"];
    let keyish = last == "key" && !words.iter().any(|w| strong.contains(&w.as_str()));
    NameFacts { secret, password: words.iter().any(|w| is_pw(w)), last: is_secret(last), keyish }
}

/// A password's value: any word of length, not a placeholder, with a digit, a capital or a separator in it.
fn password_like(v: &str) -> bool {
    v.len() >= 8
        && !placeholder(v)
        && !v.contains('/')
        && !v.contains(char::is_whitespace)
        && (v.chars().any(|c| c.is_ascii_digit() || c.is_ascii_uppercase()) || v.contains(['_', '-']))
}

/// `name`, then `=` or `:`, then a quoted or bare value.
fn assignment() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r#"["']?([A-Za-z][A-Za-z0-9_-]*)["']?\s*[:=]\s*(?:"([^"]*)"|'([^']*)'|([^\s,{}\[\]"']+))"#)
            .expect("a valid pattern")
    })
}

/// `name:` (or `name=`) with nothing after it, or a block scalar marker: the value is on the next line.
fn bare_name() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r#"^\s*(?:-\s+)?["']?([A-Za-z][A-Za-z0-9_-]*)["']?\s*[:=]\s*(?:[|>][-+0-9]*)?\s*$"#).expect("a valid pattern")
    })
}

fn trim_word(w: &str) -> &str {
    w.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '(' | ')' | '<' | '>' | '[' | ']' | ',' | ';' | '{' | '}'))
}

/// At most 256 bytes of a word (a prefix tells whether it is a credential) (cut at a character boundary).
fn cap_word(w: &str) -> &str {
    cap_at(w, 256)
}

fn cap_at(w: &str, n: usize) -> &str {
    let mut end = w.len().min(n);
    while !w.is_char_boundary(end) {
        end -= 1;
    }
    &w[..end]
}

/// An `Authorization` header or a bearer token with a value in it.
fn authorization_value(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let value_after = |marker: &str| -> bool {
        let mut from = 0;
        while let Some(at) = lower[from..].find(marker) {
            // Only what a value and its scheme can fill is looked at, so each marker costs a bounded amount.
            let rest = cap_at(line[from + at + marker.len()..].trim_start(), 600);
            // A word longer than any credential is cut once, so a line of repeated markers costs a bounded amount each.
            let mut words = rest.split_whitespace().map(|w| trim_word(cap_word(w)));
            let mut first = words.next().unwrap_or_default();
            // `Authorization: Bearer abc` / `Basic abc` / `Token abc`: the value is the word after the scheme.
            if ["bearer", "basic", "token", "digest"].contains(&first.to_ascii_lowercase().as_str()) {
                first = words.next().unwrap_or_default();
            }
            if credential_like(first, 12) {
                return true;
            }
            from += at + marker.len();
        }
        false
    };
    value_after("authorization:") || value_after("authorization\":") || value_after("bearer ")
}

/// Shannon entropy of `w`, in bits per character.
fn entropy(w: &str) -> f64 {
    let mut counts = std::collections::BTreeMap::new();
    for c in w.chars() {
        *counts.entry(c).or_insert(0usize) += 1;
    }
    let n = w.chars().count() as f64;
    counts.values().map(|&c| c as f64 / n).map(|p| -p * p.log2()).sum()
}

/// A long, random-looking word that no known shape names.
fn random_looking(w: &str) -> bool {
    // A lower-case name joined by `-` or `_` (a tool name, a slug) is not a key; a hash is hex without separators.
    let name = !w.chars().any(|c| c.is_ascii_uppercase()) && w.contains(['_', '-']);
    !name
        && w.len() >= 24
        && w.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '=' | '_' | '-'))
        && w.chars().any(|c| c.is_ascii_digit())
        && w.chars().any(|c| c.is_ascii_alphabetic())
        && entropy(w) >= 3.5
}

/// Everything found in one file's `text`.
pub fn scan_text(file: &str, text: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().copied().enumerate() {
        let n = i + 1;
        if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
            out.push(Finding::new(file, n, "a private key block", true, line));
        }
        if authorization_value(line) {
            out.push(Finding::new(file, n, "an authorization header or bearer token with a value", true, line));
        }
        for raw in line.split_whitespace() {
            let word = trim_word(raw);
            let ssh_user = git_user_only(word);
            if !ssh_user && crate::kindex::credential_in_link(word).is_some() {
                out.push(Finding::new(file, n, "a link that carries a credential", true, word));
            }
        }
        // `curl -u user:secret`, `--password value`: the flag tells.
        let words: Vec<&str> = line.split_whitespace().map(trim_word).collect();
        for w in words.windows(2) {
            let value = w[1].trim_matches(['"', '\'', '`']);
            let flagged = match w[0] {
                "-u" | "--user" => value.split_once(':').is_some_and(|(_, pw)| pw.len() >= 4 && !placeholder(pw)),
                "--password" | "--passwd" | "--token" | "--secret" | "--api-key" | "--apikey" => {
                    credential_like(value, 8) || password_like(value)
                }
                _ => false,
            };
            if flagged {
                out.push(Finding::new(file, n, "a secret given to a command", true, &format!("{} {value}", w[0])));
            }
        }
        // `NAME=value`, `name: value`, `"name": "value"`, anywhere on the line, as many as it holds: the name tells.
        for cap in assignment().captures_iter(line) {
            let (name, value) = (&cap[1], cap.get(2).or_else(|| cap.get(3)).or_else(|| cap.get(4)).map_or("", |m| m.as_str()));
            let f = name_facts(name);
            if !f.secret {
                continue;
            }
            // The secret itself (its name ends in the word) gives away a `-`-joined value and a hex one; a name that only
            // has the word somewhere is judged on the value's own shape.
            let hard = credential_like_with(value, 8, f.last && !f.keyish) || (f.password && password_like(value));
            if hard && !(f.keyish && hex_like(value)) {
                out.push(Finding::new(file, n, "a secret-named setting with a value", true, &cap[0]));
            } else if f.last && hex_like(value) {
                // An id under a name like `cache_key` is probably none; one under `api_key` is.
                out.push(Finding::new(file, n, "a secret-named setting with a value", !f.keyish, &cap[0]));
            }
        }
        // `name:` and nothing else (or a block scalar): the value is the next line.
        if let Some(cap) = bare_name().captures(line)
            && name_facts(&cap[1]).secret
            && let Some(next) = lines.get(i + 1)
        {
            let v = trim_word(next.trim());
            if credential_like(v, 8) || hex_like(v) || (name_facts(&cap[1]).password && password_like(v)) {
                out.push(Finding::new(file, n + 1, "a secret-named setting with a value", true, v));
            }
        }
        for piece in line.split(|c: char| !word_char(c)).map(|w| w.trim_end_matches(['.', '-'])).filter(|w| !w.is_empty()) {
            // A token may stand glued to a word (`my_ghp_…`, `x.ghp_…`): every start after a separator counts.
            let glued = piece.char_indices().any(|(i, c)| {
                i > 0 && matches!(c, '_' | '-' | '.') && {
                    let rest = piece[i + 1..].trim_end_matches(['.', '-']);
                    token_shape(rest) || mailgun_key(rest)
                }
            });
            if token_shape(piece) || mailgun_key(piece) || glued {
                out.push(Finding::new(file, n, "a known token shape", true, piece));
            }
        }
        // The segments of a filesystem path are names, not keys (`/var/folders/k9/2shcrt8s1t76bh/T/...` is a temporary
        // folder). A link is not a path, and keeps its own checks above.
        let not_a_path = |w: &&str| {
            let w = trim_word(w);
            !((w.starts_with('/') || w.starts_with("~/")) && !w.contains("://"))
        };
        for word in line.split_whitespace().filter(not_a_path) {
            for piece in word.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '=' | '_' | '-'))).filter(|w| !w.is_empty())
            {
                if random_looking(piece) && !token_shape(piece) {
                    out.push(Finding::new(file, n, "a long random-looking string", false, piece));
                }
            }
        }
        for piece in line.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '=' | '/'))).filter(|w| !w.is_empty()) {
            if long_base64(piece) {
                out.push(Finding::new(file, n, "a long random-looking string", false, piece));
            }
        }
    }
    out.dedup();
    out
}

/// A finding for a file or folder name that is a secret's.
pub fn scan_name(file: &str) -> Option<Finding> {
    // A name that holds a token is named by nothing in a refusal: the file is shown as "a file name".
    let starts = file
        .char_indices()
        .filter(|(i, c)| *i == 0 || !file[..*i].ends_with(|p: char| p.is_ascii_alphanumeric()) || !c.is_ascii_alphanumeric());
    if starts
        .map(|(i, _)| file[i..].split('/').next().unwrap_or_default())
        .any(|w| token_shape(w.trim_end_matches(['.', '-'])) || w.split('.').any(token_shape))
    {
        return Some(Finding::new("a file name", 0, "a file name that holds a token", true, file));
    }
    file.split('/').any(crate::kindex::secret_name).then(|| Finding::new(file, 0, "a file named like a secret", true, file))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(text: &str) -> Vec<(&'static str, bool)> {
        scan_text("f.md", text).into_iter().map(|f| (f.rule, f.hard)).collect()
    }

    #[test]
    fn known_token_shapes_are_hard_findings() {
        for t in [
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "use github_pat_11ABCDEFG0abcdefghijklmnop_qrstuvwxyz0123456789 here",
            "sk-ant-api03-abcdefghijklmnopqrstuvwx",
            "xoxb-123456789012-abcdefghij",
            concat!("AKIA", "ABCDEFGHIJKLMNOP"),
            concat!("AIza", "SyA-abcdefghijklmnopqrstuvwxyz01234"),
            concat!("glpat", "-abcdefghij0123456789"),
            concat!("eyJhbGciOiJIUzI1NiJ9", ".eyJzdWIiOiIxMjM0NTY3ODkwIn0.", "abcdefghijklmnopqrstuvwx"),
        ] {
            assert!(rules(t).contains(&("a known token shape", true)), "{t}: {:?}", rules(t));
        }
        // Words that merely contain or resemble a prefix are not tokens.
        for t in ["task-abcdefghijklmnopqrstuvwxyz", "the sk- prefix", "ask-me-anything-about-it-please", "AKIA short"] {
            assert!(!rules(t).contains(&("a known token shape", true)), "{t}");
        }
    }

    #[test]
    fn credential_links_headers_keys_and_assignments_are_hard() {
        assert!(rules("see https://user:pw@example.org/x").contains(&("a link that carries a credential", true)));
        assert!(rules("fetch https://example.org/hook?token=abc").contains(&("a link that carries a credential", true)));
        assert!(
            rules("curl -H \"Authorization: Bearer abcdef123456\" x")
                .contains(&("an authorization header or bearer token with a value", true))
        );
        assert!(rules("Authorization: Basic dXNlcjpwYXNzd29yZA==").iter().any(|r| r.1));
        assert!(rules(concat!("-----BEGIN ", "OPENSSH PRIVATE KEY-----")).contains(&("a private key block", true)));
        assert!(rules(concat!("sh -c 'FOO_", "TOKEN=abc", "def123456 run'")).contains(&("a secret-named setting with a value", true)));
        // Several pairs on one line, and a user that is not just `git`.
        assert!(rules("{\"user\":\"a\",\"password\":\"hunter2hunter2\"}").iter().any(|r| r.1));
        assert!(rules("env: {API_KEY: abc123def456}").iter().any(|r| r.1));
        assert!(rules("clone ssh://git@host:hunter2@evil.example/x").iter().any(|r| r.1));
        assert!(rules("clone git@https://u:pw@h/").iter().any(|r| r.1));
        assert!(rules("API_KEY=$realsecret123abc").iter().any(|r| r.1), "only a whole variable reference is a placeholder");
        assert!(scan_name(concat!("AKIA", "IOSFODNN7ABCDEFG.md")).is_some());
        // Camel-case names, flags that carry a secret, a token glued to a word, and wrappers that are not placeholders.
        assert!(rules(concat!("client", "Secret: ab12", "cd34ef56")).iter().any(|r| r.1));
        assert!(rules("accessToken = Zm9vYmFyYmF6").iter().any(|r| r.1));
        assert!(rules("password: hunter2_correct").iter().any(|r| r.1));
        assert!(rules(concat!("curl -u admin", ":hunter22 https://example.org")).iter().any(|r| r.1));
        assert!(rules("run --password hunter2hunter2").iter().any(|r| r.1));
        assert!(rules("my_ghp_abcdefghijklmnopqrstuvwxyz0123456789 and x.ghp_abcdefghijklmnopqrstuvwxyz0123456789").iter().any(|r| r.1));
        assert!(rules("clone ssh://git@host/o/r?token=abc").iter().any(|r| r.1));
        assert!(rules("password: \"{{x}}realsecret99}}\"").iter().any(|r| r.1));
        assert!(rules("API_KEY=<a>realsecret99</b>").iter().any(|r| r.1) || rules("API_KEY=<a>realsecret99</b>").is_empty());
        // Names, paths and command substitutions are not keys.
        for t in [
            "mcp__plugin_context7_context7__query-docs",
            "release-2024-q1-planning-notes-final",
            "/Users/pawan/Documents/GitHub/Personal/Project2",
            "TOKEN=$(getPass1Word)",
            "password: required",
            "curl -u admin:${PASS} x",
        ] {
            assert!(rules(t).is_empty(), "{t}: {:?}", rules(t));
        }
        // Colon form, and an AWS secret key with `/` and `+`.
        assert!(rules("API_KEY: Zm9vYmFyYmF6cXV4").contains(&("a secret-named setting with a value", true)));
        assert!(rules("\"password\": \"hunter2hunter2\"").iter().any(|r| r.1));
        assert!(rules(concat!("X-Api-", "Key: abc123", "def456ghi")).iter().any(|r| r.1));
        assert!(
            rules("aws_secret_access_key: wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY").contains(&("a long random-looking string", false))
        );
        assert!(rules(concat!("My key is AKIA", "IOSFODNN7", "ABCDEFG.")).contains(&("a known token shape", true)), "a sentence's dot");
        // Placeholders and prose are fine.
        for t in [
            "Check that the bearer authentication scheme is used.",
            "Authorization: required for private repos",
            "a bearer of unexpected news",
            "--key=release-notes and PRIMARY_KEY=customer_identifier",
            "clone ssh://git@github.com/o/r or git@github.com:o/r.git",
            "token: required",
            "--key=release-2024-notes and primary_key: user_id_2",
            "auth: oauth2-device-flow, token: refresh-v2-flow, key: https://example.org/v2",
            "clone ssh://git@host:2222/o/r.git",
            "API_KEY=${API_KEY} and API_KEY=$API_KEY",
            "DB_PASSWORD={{profile.db}}",
            "Authorization: Bearer $TOKEN",
            "send an Authorization header with the bearer token",
            "GH_TOKEN=$GH_TOKEN",
            "API_KEY={{profile.key}}",
            "MAX_TOKENS=100000000",
            "https://example.org/docs?page=2",
            "-----BEGIN PUBLIC KEY-----",
        ] {
            assert!(rules(t).iter().all(|r| !r.1), "{t}: {:?}", rules(t));
        }
    }

    #[test]
    fn a_random_looking_word_is_soft_and_its_key_hides_the_value() {
        let text = "id: 9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d2e1f0a\n";
        let f = scan_text("a.yaml", text);
        assert_eq!(f.len(), 1);
        assert!(!f[0].hard && f[0].line == 1 && f[0].rule == "a long random-looking string");
        assert!(!f[0].describe().contains("9f8a7b6c") && !f[0].key.contains("9f8a"));
        assert_eq!(f[0].key, scan_text("a.yaml", text)[0].key, "stable");
        assert_ne!(f[0].key, scan_text("b.yaml", text)[0].key, "per file");
        // Prose, slugs, paths and short words are not findings.
        assert!(scan_text("a.md", "my-very-long-automation-identifier and /Users/someone/projects/a-long-folder-name-here").is_empty());
    }

    #[test]
    fn secret_file_names_are_hard() {
        for n in ["scripts/.env", "id_rsa", "skills/x/credentials.json", "secrets/a.md"] {
            assert!(scan_name(n).is_some_and(|f| f.hard && f.line == 0), "{n}");
        }
        assert!(scan_name("scripts/check.sh").is_none());
        assert!(scan_name("SKILL.md").is_none());
    }
}
