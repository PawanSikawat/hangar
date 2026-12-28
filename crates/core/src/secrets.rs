//! What an AI tool's run must never read or inherit: credential files and
//! folders, mail and browser data, and Hangar's own records; and which of
//! Hangar's environment variables a tool gets at all.
//!
//! Every path here is denied to runs by the tool's own sandbox (Claude Code
//! `Read` deny rules, a Codex permission profile, Antigravity `read_file`
//! denials), which applies at OS level to every command the agent starts
//! (checked 2026-12-16). Only an exact per-automation `capabilities.secrets`
//! entry lifts one; no other grant does.

use std::path::{Path, PathBuf};

use crate::enums::Agent;

/// Built-in secret paths, relative to the home folder. They cannot be removed;
/// `hangar.yaml` `secret_paths_extra` adds more.
pub const SECRET_PATHS: &[&str] = &[
    // cloud, containers, clusters
    ".ssh",
    ".aws",
    ".azure",
    ".config/gcloud",
    ".kube",
    ".docker",
    ".oci",
    ".config/doctl",
    ".databrickscfg",
    ".terraform.d",
    ".config/astro",
    ".pgpass",
    ".my.cnf",
    ".s3cfg",
    ".boto",
    ".config/rclone",
    ".pulumi",
    ".config/pulumi",
    ".config/stripe",
    ".config/heroku",
    ".config/containers/auth.json",
    ".dockercfg",
    ".config/helm",
    ".cloudflared",
    ".wrangler",
    ".config/.wrangler",
    ".fly",
    ".sfdx",
    ".sf",
    ".doppler",
    ".mc",
    ".snowsql",
    ".sentryclirc",
    ".ibmcloud",
    ".dbt/profiles.yml",
    ".config/dbt/profiles.yml",
    // git, package managers, forges
    ".gnupg/private-keys-v1.d",
    ".gnupg/secring.gpg",
    ".netrc",
    ".git-credentials",
    ".config/git/credentials",
    ".npmrc",
    ".pypirc",
    ".config/pip",
    ".cargo/credentials.toml",
    ".cargo/credentials",
    ".m2/settings.xml",
    ".gradle/gradle.properties",
    ".config/gh",
    ".config/github-copilot",
    ".config/hub",
    ".config/glab-cli",
    ".gem/credentials",
    ".yarnrc.yml",
    ".yarnrc",
    ".composer/auth.json",
    ".config/composer/auth.json",
    ".bundle/config",
    // password stores and tokens
    ".password-store",
    ".vault-token",
    ".config/op",
    ".age",
    // AI tools' own credentials and histories
    ".claude",
    ".claude.json",
    ".codex",
    ".gemini",
    ".config/antigravity",
    // shell startup files, where exported tokens most often sit (#40 Y5-F03);
    // a run that needs one names it in `capabilities.secrets`
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".profile",
    ".config/fish",
    // other plain-text token stores
    ".config/configstore",
    ".huggingface",
    ".cache/huggingface/token",
    ".netlify",
    ".config/netlify",
    ".vercel",
    ".config/vercel",
    ".supabase",
    ".config/ngrok",
    ".kaggle",
    // shell histories
    ".zsh_history",
    ".bash_history",
    ".zsh_sessions",
    ".python_history",
    ".node_repl_history",
    ".psql_history",
    // macOS keychains, mail, messages, browsers and chat apps
    "Library/Keychains",
    "Library/Cookies",
    "Library/Mail",
    "Library/Messages",
    "Library/Safari",
    "Library/Group Containers",
    "Library/Application Support/Google",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Firefox",
    "Library/Application Support/Microsoft Edge",
    "Library/Application Support/Arc",
    "Library/Application Support/Vivaldi",
    "Library/Application Support/com.operasoftware.Opera",
    "Library/Application Support/discord",
    "Library/Application Support/Microsoft/Teams",
    "Library/Application Support/Slack",
    "Library/Application Support/1Password",
    "Library/Application Support/Code",
    "Library/Application Support/Cursor",
    "Library/Application Support/Signal",
    "Library/Application Support/Notion",
    "Library/Application Support/zoom.us",
    // more of the same (#40 Z2-F03): Claude Desktop, other Chromium-family
    // browsers, app sandboxes (Safari's page storage, Mail, Notes), web views,
    // device backups, chat and notes apps
    "Library/Application Support/Claude",
    "Library/Application Support/Chromium",
    "Library/Application Support/com.operasoftware.OperaGX",
    "Library/Application Support/Orion",
    "Library/Application Support/MobileSync",
    "Library/Application Support/Telegram Desktop",
    "Library/Application Support/Linear",
    "Library/Application Support/Granola",
    "Library/Containers",
    "Library/WebKit",
    // Linux (native, XDG and sandboxed packages) browsers, keyrings, chat, password and editor apps (T01-F001)
    ".mozilla",
    ".thunderbird",
    ".config/google-chrome",
    ".config/google-chrome-beta",
    ".config/google-chrome-unstable",
    ".config/chromium",
    ".config/BraveSoftware",
    ".config/microsoft-edge",
    ".config/vivaldi",
    ".config/opera",
    ".config/Slack",
    ".config/discord",
    ".config/Signal",
    ".config/1Password",
    ".config/Bitwarden",
    ".config/Code",
    ".config/Cursor",
    ".config/Claude",
    ".config/Element",
    ".config/Notion",
    ".config/zoom",
    ".config/Microsoft/Microsoft Teams",
    ".local/share/keyrings",
    ".local/share/kwalletd",
    ".local/share/TelegramDesktop",
    ".var/app",
    "snap",
];

/// Secret paths of a Windows user profile (`C:\Users\<name>`), relative to it (#81): browser profiles,
/// credential stores and the data of chat and password apps. Under WSL2 they are reachable as
/// `/mnt/<letter>/Users/<name>/…`.
pub const WINDOWS_SECRET_PATHS: &[&str] = &[
    // browsers: profiles hold cookies, saved logins and sessions
    "AppData/Local/Google",
    "AppData/Local/Google/Chrome/User Data",
    "AppData/Local/Microsoft/Edge/User Data",
    "AppData/Local/BraveSoftware/Brave-Browser/User Data",
    "AppData/Local/Vivaldi/User Data",
    "AppData/Local/Chromium/User Data",
    "AppData/Local/Mozilla/Firefox",
    "AppData/Roaming/Mozilla/Firefox",
    "AppData/Local/Opera Software",
    "AppData/Roaming/Opera Software",
    "AppData/Local/Arc",
    "AppData/Local/Google/Chrome Beta/User Data",
    "AppData/Local/Google/Chrome SxS/User Data",
    // Windows credential stores and the keys that unlock them
    "AppData/Roaming/Microsoft/Credentials",
    "AppData/Local/Microsoft/Credentials",
    "AppData/Roaming/Microsoft/Protect",
    "AppData/Roaming/Microsoft/Vault",
    "AppData/Local/Microsoft/Vault",
    "AppData/Roaming/Microsoft/SystemCertificates",
    "AppData/Roaming/Microsoft/Crypto",
    // developer tools' logins and shell history
    "AppData/Roaming/GitHub CLI",
    "AppData/Roaming/gcloud",
    "AppData/Roaming/gnupg",
    "AppData/Roaming/npm",
    "AppData/Roaming/Microsoft/Windows/Cookies",
    "AppData/Roaming/Microsoft/Windows/PowerShell/PSReadLine",
    // the registry hive of the user's own settings
    "NTUSER.DAT",
    // Store apps keep their data and tokens here: a run has no business in it
    "AppData/Local/Packages",
    // password managers, chat and editor apps
    "AppData/Local/1Password",
    "AppData/Roaming/1Password",
    "AppData/Roaming/Bitwarden",
    "AppData/Roaming/KeePass",
    "AppData/Roaming/Slack",
    "AppData/Roaming/discord",
    "AppData/Roaming/Signal",
    "AppData/Roaming/Telegram Desktop",
    "AppData/Roaming/Microsoft/Teams",
    "AppData/Roaming/Claude",
    "AppData/Roaming/Notion",
    "AppData/Roaming/Zoom",
    "AppData/Roaming/Linear",
    "AppData/Roaming/Granola",
    "AppData/Roaming/Opera Software/Opera GX Stable",
    "AppData/Roaming/Apple Computer/MobileSync",
    "AppData/Roaming/Code",
    "AppData/Roaming/Code - Insiders",
    "AppData/Roaming/VSCodium",
    "AppData/Roaming/Cursor",
    "AppData/Roaming/Windsurf",
    "AppData/Roaming/JetBrains",
    "AppData/Local/JetBrains",
];

/// Every secret path inside one Windows user profile `user_dir` (#81): the same dotfile credentials a Linux or
/// macOS home has (`.ssh`, `.aws`, `.npmrc`, …; not the macOS `Library` ones) and [`WINDOWS_SECRET_PATHS`].
pub fn windows_profile_secrets(user_dir: &Path) -> Vec<PathBuf> {
    SECRET_PATHS.iter().filter(|p| !p.starts_with("Library/")).chain(WINDOWS_SECRET_PATHS).map(|p| user_dir.join(p)).collect()
}

/// Every path `capabilities.secrets` may name: [`secret_paths`] and, on WSL, `windows` (the Windows profiles' secrets,
/// [`crate::windrives::Scan::paths`]), so the lift that works for a denial of one of them is not refused as "not a
/// secret path" (#81).
pub fn liftable_paths(home_dir: &Path, env: &[(String, String)], extra: &[String], windows: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = secret_paths(home_dir, env, extra);
    out.extend_from_slice(windows);
    out.sort();
    out.dedup();
    out
}

/// Variables that point a tool at its credentials somewhere else: the place
/// they name is a secret path too (with the file or folder to add, if any).
/// Only a variable whose value is a location belongs here, never one that holds
/// the credential itself (`COMPOSER_AUTH` is a token blob): a value is turned into a rule,
/// and rules are shown to the run. A variable whose normal value is a project
/// folder (`DBT_PROFILES_DIR`, `BUNDLE_APP_CONFIG`) names only the credential file inside it.
pub const SECRET_LOCATIONS: &[(&str, &str)] = &[
    ("CLAUDE_CONFIG_DIR", ""),
    ("CODEX_HOME", ""),
    ("GH_CONFIG_DIR", ""),
    ("AWS_SHARED_CREDENTIALS_FILE", ""),
    ("AWS_CONFIG_FILE", ""),
    ("AWS_WEB_IDENTITY_TOKEN_FILE", ""),
    ("KUBECONFIG", ""),
    ("KUBE_CONFIG_PATH", ""),
    ("DOCKER_CONFIG", ""),
    ("REGISTRY_AUTH_FILE", ""),
    ("GNUPGHOME", "private-keys-v1.d"),
    ("GNUPGHOME", "secring.gpg"),
    ("CARGO_HOME", "credentials.toml"),
    ("CARGO_HOME", "credentials"),
    ("GOOGLE_APPLICATION_CREDENTIALS", ""),
    ("CLOUDSDK_CONFIG", ""),
    ("AZURE_CONFIG_DIR", ""),
    ("OCI_CLI_CONFIG_FILE", ""),
    ("DATABRICKS_CONFIG_FILE", ""),
    ("NPM_CONFIG_USERCONFIG", ""),
    ("NPM_CONFIG_GLOBALCONFIG", ""),
    ("NETRC", ""),
    ("PIP_CONFIG_FILE", ""),
    ("GIT_CONFIG_GLOBAL", ""),
    ("PGPASSFILE", ""),
    ("TF_CLI_CONFIG_FILE", ""),
    ("BOTO_CONFIG", ""),
    ("DBT_PROFILES_DIR", "profiles.yml"),
    ("HELM_CONFIG_HOME", ""),
    ("COMPOSER_HOME", "auth.json"),
    ("BUNDLE_USER_CONFIG", ""),
    ("BUNDLE_APP_CONFIG", "config"),
    ("GRADLE_USER_HOME", "gradle.properties"),
    ("HF_HOME", "token"),
    ("HF_TOKEN_PATH", ""),
    ("KAGGLE_CONFIG_DIR", ""),
    ("RCLONE_CONFIG", ""),
    ("PULUMI_HOME", ""),
    ("DOPPLER_CONFIG_DIR", ""),
    ("PASSWORD_STORE_DIR", ""),
    ("VAULT_TOKEN_FILE", ""),
    ("SENTRYCLI_CONFIG", ""),
];

/// A variable that moves a base folder of the XDG layout, and the home-relative folder it replaces.
const XDG_BASES: &[(&str, &str)] = &[("XDG_CONFIG_HOME", ".config/"), ("XDG_DATA_HOME", ".local/share/")];

/// Commands that read credentials from the keychain or a tool's store (on
/// Claude Code the sandbox cannot stop the keychain itself, so these are
/// refused by name).
pub const CREDENTIAL_COMMANDS: &[&str] = &[
    "security",
    "git credential",
    "git credential-osxkeychain",
    "git-credential-osxkeychain",
    "gh auth token",
    "gh auth status",
    "op",
    "docker-credential-osxkeychain",
    "docker-credential-desktop",
    "aws configure export-credentials",
    "gcloud auth print-access-token",
    "gcloud auth print-identity-token",
];

/// Hangar's environment as text pairs. A variable whose name or value is not valid Unicode is
/// left out: `std::env::vars` would panic on it, and nothing Hangar reads or passes on needs one.
/// `PATH` is the exception: only its entries that are not valid Unicode are left out ([`path_text`]),
/// so one odd folder does not leave a tool unable to find any program.
pub fn env_vars() -> Vec<(String, String)> {
    env_pairs(std::env::vars_os())
}

fn env_pairs(vars: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>) -> Vec<(String, String)> {
    vars.filter_map(|(k, v)| {
        let k = k.into_string().ok()?;
        let v = if k == "PATH" { path_text(&v)? } else { v.into_string().ok()? };
        Some((k, v))
    })
    .collect()
}

/// A `PATH` value as text: as it is when it is valid Unicode, else its valid entries joined again (an entry that
/// is not valid Unicode is left out, not the whole variable). `None` when nothing is left.
pub fn path_text(raw: &std::ffi::OsStr) -> Option<String> {
    if let Some(text) = raw.to_str() {
        return Some(text.to_string());
    }
    let kept: Vec<PathBuf> = std::env::split_paths(raw).filter(|p| p.to_str().is_some()).collect();
    let joined = std::env::join_paths(kept).ok()?.into_string().ok()?;
    (!joined.is_empty()).then_some(joined)
}

/// This process's `PATH` as text ([`path_text`]), for a program started in a cleared environment.
pub fn path_var() -> Option<String> {
    std::env::var_os("PATH").and_then(|p| path_text(&p))
}

/// Every secret path for a home folder: the built-ins, the places Hangar's
/// environment points tools at, and the owner's extras (`~/…` expanded).
pub fn secret_paths(home_dir: &Path, env: &[(String, String)], extra: &[String]) -> Vec<PathBuf> {
    let at = |p: &str| match p.strip_prefix("~/") {
        Some(rest) => home_dir.join(rest),
        None if p == "~" => home_dir.to_path_buf(),
        None => crate::paths::resolve(p, home_dir),
    };
    // A location from the environment: an absolute or `~` path, nothing else. A relative value means something
    // only against the tool's own working folder, and text that is not a path (a token, JSON) must never become a rule.
    let located = |p: &str| (p == "~" || p.starts_with("~/") || Path::new(p).is_absolute()).then(|| at(p));
    let mut out: Vec<PathBuf> = SECRET_PATHS.iter().map(|p| home_dir.join(p)).collect();
    for (var, sub) in SECRET_LOCATIONS {
        if let Some((_, v)) = env.iter().find(|(k, v)| k == var && !v.trim().is_empty()) {
            // Only KUBECONFIG lists several files.
            let parts: Vec<&str> = if *var == "KUBECONFIG" { v.split(':').filter(|p| !p.is_empty()).collect() } else { vec![v.as_str()] };
            for base in parts.into_iter().filter_map(located) {
                if sub.is_empty() {
                    // The whole place is denied: never the home itself, one of its parents or the root.
                    if !home_dir.starts_with(&base) {
                        out.push(base);
                    }
                } else {
                    out.push(base.join(sub));
                }
            }
        }
    }
    // A relocated XDG folder holds every built-in that lives under the default one (T01-F001, R07-F003).
    // The XDG rules ignore a relative value.
    for (var, default) in XDG_BASES {
        if let Some(base) = env.iter().find(|(k, _)| k == var).map(|(_, v)| Path::new(v.as_str())).filter(|b| b.is_absolute()) {
            out.extend(SECRET_PATHS.iter().filter_map(|p| p.strip_prefix(default)).map(|rest| base.join(rest)));
        }
    }
    out.extend(extra.iter().map(|p| at(p)));
    out.sort();
    out.dedup();
    out
}

/// Variables from Hangar's environment every AI tool gets.
const BASE_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "TERM",
    "TZ",
    "TMPDIR",
    "XDG_CACHE_HOME",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "__CF_USER_TEXT_ENCODING",
];

/// Whether `name` is a proxy variable (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, any case).
fn is_proxy_var(name: &str) -> bool {
    ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"].contains(&name.to_ascii_uppercase().as_str())
}

/// Whether `name` is an API address variable (`ANTHROPIC_BASE_URL`, `OPENAI_BASE_URL`, …): a gateway's address may carry its credentials.
fn is_base_url_var(name: &str) -> bool {
    name.to_ascii_uppercase().ends_with("_BASE_URL")
}

/// Names of the proxy variables in `env` whose URL carries a user name or
/// password (`user:pw@host`). An AI tool gets them without it unless the owner
/// lists the name in `pass_env` ([`tool_env`], #40 Z4-F06); Health says which.
/// Only names are returned, never a value.
pub fn proxy_vars_with_credentials(env: &[(String, String)]) -> Vec<String> {
    let mut names: Vec<String> = env.iter().filter(|(k, v)| is_proxy_var(k) && has_userinfo(v)).map(|(k, _)| k.clone()).collect();
    names.sort();
    names
}

/// A URL's scheme (with `://`, or empty) and the rest.
fn split_scheme(url: &str) -> (&str, &str) {
    url.find("://").map_or(("", url), |i| url.split_at(i + 3))
}

/// Whether a URL's authority (before the first `/`, `?` or `#`) has `user@`.
fn has_userinfo(url: &str) -> bool {
    let (_, rest) = split_scheme(url);
    rest.split(['/', '?', '#']).next().is_some_and(|authority| authority.contains('@'))
}

/// The URL with its user name and password removed (`http://u:p@host:3128/` becomes
/// `http://host:3128/`); everything up to the last `@` of the authority goes, so a
/// password holding an `@` leaves nothing behind.
fn without_userinfo(url: &str) -> String {
    let (scheme, rest) = split_scheme(url);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    format!("{scheme}{host}{tail}")
}

/// Variables one tool gets: its API settings by prefix, and its own
/// configuration by exact name, never another tool's. Not `CLAUDE_*` or
/// `CODEX_*` as a whole: a tool started from inside another session inherits
/// that session's variables (tokens to its sockets among them), which a run
/// must never see (found 2026-12-16).
pub fn tool_vars(agent: Agent) -> (&'static [&'static str], &'static [&'static str]) {
    match agent {
        Agent::Claude => (
            &["LC_", "ANTHROPIC_"],
            &[
                "CLAUDE_CONFIG_DIR",
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "CLAUDE_CODE_MAX_OUTPUT_TOKENS",
            ],
        ),
        Agent::Codex => (&["LC_", "OPENAI_"], &["CODEX_HOME"]),
        Agent::Antigravity => (&["LC_", "GEMINI_"], &["GOOGLE_CLOUD_PROJECT", "GOOGLE_CLOUD_LOCATION"]),
    }
}

/// The variables that hold an AI tool's own credentials, which it needs to
/// start and so is given (`tool_vars`). Whether its shell commands see them
/// too is the tool's doing; Verify safety checks it (#40 CONF-F06).
pub fn tool_key_names(agent: Agent) -> &'static [&'static str] {
    match agent {
        Agent::Claude => &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_FOUNDRY_API_KEY",
            "ANTHROPIC_CUSTOM_HEADERS",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ],
        Agent::Codex => &["OPENAI_API_KEY"],
        Agent::Antigravity => &["GEMINI_API_KEY"],
    }
}

/// The environment an AI tool starts with: only the allowed variables from
/// `parent` (Hangar's own), plus the owner's `pass_env`. A proxy variable loses
/// its user name and password unless `pass_env` names it: a run's commands may
/// see what the tool gets (#40 Z4-F06).
pub fn tool_env(agent: Agent, parent: &[(String, String)], pass_env: &[String]) -> Vec<(String, String)> {
    let (prefixes, names) = tool_vars(agent);
    parent
        .iter()
        .filter(|(k, _)| {
            BASE_ENV.contains(&k.as_str())
                || names.contains(&k.as_str())
                || prefixes.iter().any(|p| k.starts_with(p))
                || pass_env.contains(k)
        })
        .map(|(k, v)| {
            let strip = (is_proxy_var(k) || is_base_url_var(k)) && has_userinfo(v) && !pass_env.contains(k);
            (k.clone(), if strip { without_userinfo(v) } else { v.clone() })
        })
        .collect()
}

/// The variables of `parent` that a tool is given by its own prefix or name (not the base ones) and that carry a
/// secret, whatever they are called: a name that [`is_secret_shaped`] or [`tool_key_names`] lists, an `Authorization` header, or an address with credentials in it (R07-F001).
/// Verify safety judges these, not a fixed list. Names only, sorted.
pub fn tool_secret_names(agent: Agent, parent: &[(String, String)]) -> Vec<String> {
    let (prefixes, names) = tool_vars(agent);
    let mut out: Vec<String> = parent
        .iter()
        .filter(|(k, v)| {
            !BASE_ENV.contains(&k.as_str())
                && (names.contains(&k.as_str()) || prefixes.iter().any(|p| k.starts_with(p)))
                && !v.is_empty()
                && (is_secret_shaped(k)
                    || tool_key_names(agent).contains(&k.as_str())
                    || carries_authorization(v)
                    || (is_base_url_var(k) && has_userinfo(v)))
        })
        .map(|(k, _)| k.clone())
        .collect();
    out.sort();
    out
}

/// Whether a value is an `Authorization` header or a bearer token (a gateway's custom headers).
fn carries_authorization(value: &str) -> bool {
    let v = value.to_ascii_lowercase();
    v.contains("authorization:") || v.contains("bearer ")
}

/// Whether a variable name has the shape of a secret's: its last word is `KEY`, `TOKEN`, `SECRET`, `PASSWORD`,
/// `PASSWD`, `CREDENTIAL(S)` or `AUTH` (`ANTHROPIC_API_KEY`, `GEMINI_ACCESS_TOKEN`). A setting that merely mentions
/// one (`CLAUDE_CODE_MAX_OUTPUT_TOKENS`, `FOO_TOKEN_LIMIT`, `SSH_AUTH_SOCK`) is not a secret.
pub(crate) fn is_secret_shaped(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    let last = n.rsplit(['_', '-']).next().unwrap_or_default();
    ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL", "CREDENTIALS", "AUTH", "APIKEY"].contains(&last)
}

/// Whether a variable name looks like it holds a secret.
pub fn looks_secret(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL", "AUTH"].iter().any(|w| n.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `PATH` entry that is not valid Unicode is left out, not the whole variable; other such variables are left out
    /// whole, as before.
    #[cfg(unix)]
    #[test]
    fn a_path_entry_that_is_not_unicode_is_left_out_and_not_the_whole_path() {
        use std::ffi::{OsStr, OsString};
        use std::os::unix::ffi::OsStrExt as _;
        assert_eq!(path_text(OsStr::new("/usr/bin:/bin")).as_deref(), Some("/usr/bin:/bin"));
        assert_eq!(path_text(OsStr::new("")).as_deref(), Some(""), "a valid value is kept exactly, even empty");
        let mixed = OsStr::from_bytes(b"/usr/bin:/opt/caf\xe9/bin:/bin");
        assert_eq!(path_text(mixed).as_deref(), Some("/usr/bin:/bin"));
        assert_eq!(path_text(OsStr::from_bytes(b"/caf\xe9:/b\xe9")), None, "nothing valid is left");
        let vars = [
            (OsString::from("PATH"), mixed.to_os_string()),
            (OsString::from("ODD"), OsStr::from_bytes(b"caf\xe9").to_os_string()),
            (OsString::from("LANG"), OsString::from("C")),
        ];
        assert_eq!(env_pairs(vars.into_iter()), [("PATH".to_string(), "/usr/bin:/bin".to_string()), ("LANG".into(), "C".into())]);
        assert!(path_var().is_some(), "the tests run with a PATH");
    }

    #[test]
    fn proxy_urls_with_credentials_are_named_never_shown() {
        let env = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        let found = proxy_vars_with_credentials(&env(&[
            ("HTTPS_PROXY", "http://sam:pw@proxy.example:3128"),
            ("http_proxy", "sam:pw@proxy.example:3128"),
            ("ALL_PROXY", "socks5://proxy.example:1080/path@odd"),
            ("NO_PROXY", "a@b"),
            ("HTTP_PROXY", "http://proxy.example:3128"),
            ("PATH", "x@y"),
        ]));
        assert_eq!(found, ["HTTPS_PROXY", "http_proxy"]);
        assert!(proxy_vars_with_credentials(&[]).is_empty());
    }

    /// #40 Z4-F06: a tool gets a proxy without its password unless `pass_env` names the variable.
    #[test]
    fn a_proxy_reaches_a_tool_without_its_password_unless_passed_by_name() {
        let parent: Vec<(String, String)> = [
            ("HTTPS_PROXY", "http://sam:hun@ter2@proxy.example:3128/x@y?q=a@b"),
            ("http_proxy", "sam:pw@proxy.example:3128"),
            ("ALL_PROXY", "socks5://proxy.example:1080"),
            ("HTTP_PROXY", "http://sam:pw@proxy.example:3128"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let got = |pass: &[String]| tool_env(Agent::Claude, &parent, pass);
        assert_eq!(
            got(&["HTTP_PROXY".to_string()]),
            [
                ("HTTPS_PROXY".to_string(), "http://proxy.example:3128/x@y?q=a@b".to_string()),
                ("http_proxy".to_string(), "proxy.example:3128".to_string()),
                ("ALL_PROXY".to_string(), "socks5://proxy.example:1080".to_string()),
                ("HTTP_PROXY".to_string(), "http://sam:pw@proxy.example:3128".to_string()),
            ]
        );
        assert!(got(&[]).iter().all(|(_, v)| !v.contains("sam")));
        assert_eq!(without_userinfo("u@h"), "h");
        assert_eq!(without_userinfo("http://h"), "http://h");
    }

    /// #40 CONF-F06: each tool's key names are among the variables it is given.
    #[test]
    fn each_tool_is_given_its_own_key_names() {
        for agent in [Agent::Claude, Agent::Codex, Agent::Antigravity] {
            let keys = tool_key_names(agent);
            assert!(!keys.is_empty(), "{agent:?}");
            let parent: Vec<(String, String)> = keys.iter().map(|k| ((*k).to_string(), "x".to_string())).collect();
            assert_eq!(tool_env(agent, &parent, &[]).len(), keys.len(), "{agent:?}: every key reaches the tool itself");
        }
        assert!(tool_key_names(Agent::Codex).iter().all(|k| k.starts_with("OPENAI_")));
    }

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn each_tool_gets_its_own_configuration_and_nothing_else() {
        let parent = env(&[
            ("PATH", "/bin"),
            ("HOME", "/h"),
            ("ANTHROPIC_API_KEY", "a"),
            ("OPENAI_API_KEY", "o"),
            ("AWS_SECRET_ACCESS_KEY", "s"),
            ("GITHUB_TOKEN", "g"),
            ("SSH_AUTH_SOCK", "/tmp/agent"),
            ("XDG_RUNTIME_DIR", "/run/user/1"),
            // Where the desktop session bus is (#72): a run is not told, so it does not look.
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1/bus"),
            ("CLAUDE_CODE_MESSAGING_TOKEN", "t"),
            ("CODEX_SANDBOX_NETWORK_DISABLED", "1"),
            ("MY_VAR", "m"),
        ]);
        let names = |agent, pass: &[String]| tool_env(agent, &parent, pass).into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        assert_eq!(names(Agent::Claude, &[]), ["PATH", "HOME", "ANTHROPIC_API_KEY"]);
        assert_eq!(names(Agent::Codex, &[]), ["PATH", "HOME", "OPENAI_API_KEY"]);
        assert_eq!(names(Agent::Antigravity, &[]), ["PATH", "HOME"]);
        assert_eq!(names(Agent::Claude, &["MY_VAR".into()]), ["PATH", "HOME", "ANTHROPIC_API_KEY", "MY_VAR"]);
        assert!(looks_secret("GITHUB_TOKEN") && looks_secret("db_password") && !looks_secret("MY_VAR"));
    }

    /// #81: a Windows profile's secrets are its dotfile credentials and its AppData stores, never macOS's `Library`.
    #[test]
    fn a_windows_profile_has_dotfile_credentials_and_appdata_stores_but_no_library() {
        let paths = windows_profile_secrets(Path::new("/mnt/c/Users/sam"));
        for p in [
            ".ssh",
            ".aws",
            ".npmrc",
            "AppData/Local/Google/Chrome/User Data",
            "AppData/Local/Microsoft/Edge/User Data",
            "AppData/Roaming/Mozilla/Firefox",
            "AppData/Roaming/Microsoft/Credentials",
            "AppData/Roaming/Microsoft/Protect",
        ] {
            assert!(paths.contains(&Path::new("/mnt/c/Users/sam").join(p)), "missing {p}");
        }
        assert!(!paths.iter().any(|p| p.to_string_lossy().contains("/Library/")), "macOS folders do not exist there");
        for p in [
            "AppData/Roaming/GitHub CLI",
            "AppData/Roaming/gcloud",
            "AppData/Roaming/gnupg",
            "AppData/Roaming/npm",
            "AppData/Roaming/Microsoft/Windows/Cookies",
            "AppData/Roaming/Microsoft/Crypto",
            "AppData/Roaming/Microsoft/Windows/PowerShell/PSReadLine",
            "AppData/Local/Google/Chrome Beta/User Data",
            "AppData/Local/Google/Chrome SxS/User Data",
            "AppData/Roaming/Code - Insiders",
            "AppData/Roaming/VSCodium",
            "AppData/Roaming/Windsurf",
            "AppData/Roaming/JetBrains",
            "AppData/Local/Packages",
            "NTUSER.DAT",
        ] {
            assert!(WINDOWS_SECRET_PATHS.contains(&p), "missing {p}");
        }
        assert!(WINDOWS_SECRET_PATHS.iter().all(|p| (p.starts_with("AppData/") || *p == "NTUSER.DAT") && !p.ends_with('/')));
    }

    /// #81: what a run may be denied on a Windows drive is what `capabilities.secrets` may name.
    #[test]
    fn windows_denials_can_be_named_in_capabilities_secrets_and_nothing_else_changes() {
        let h = Path::new("/h");
        let win = vec![PathBuf::from("/mnt/c/Users/sam/.ssh"), PathBuf::from("/mnt/c/Users/sam/AppData/Local/Packages")];
        let with = liftable_paths(h, &[], &[], &win);
        assert!(win.iter().all(|p| with.contains(p)));
        assert_eq!(liftable_paths(h, &[], &[], &[]), secret_paths(h, &[], &[]), "off WSL it is the old list");
        assert!(with.windows(2).all(|w| w[0] < w[1]), "sorted, no repeats");
    }

    #[test]
    fn secret_paths_include_where_the_environment_points() {
        let h = Path::new("/h");
        let paths = secret_paths(
            h,
            &env(&[
                ("GH_CONFIG_DIR", "/elsewhere/gh"),
                ("KUBECONFIG", "/a/k1:/b/k2"),
                ("CARGO_HOME", "~/x/cargo"),
                ("XDG_CONFIG_HOME", "/cfg"),
            ]),
            &["~/notes/private".into()],
        );
        for p in
            ["/h/.ssh", "/h/.claude.json", "/elsewhere/gh", "/a/k1", "/b/k2", "/h/x/cargo/credentials.toml", "/cfg/gh", "/h/notes/private"]
        {
            assert!(paths.contains(&PathBuf::from(p)), "missing {p}");
        }
    }

    /// #40 CONF-F11: plain-text credential files and more browsers and chat apps.
    #[test]
    fn plain_text_credential_files_are_built_in_secret_paths() {
        let paths = secret_paths(Path::new("/h"), &[], &[]);
        for p in [
            ".pgpass",
            ".my.cnf",
            ".s3cfg",
            ".boto",
            ".gem/credentials",
            ".yarnrc.yml",
            ".yarnrc",
            ".composer/auth.json",
            ".config/composer/auth.json",
            ".bundle/config",
            ".config/rclone",
            ".pulumi",
            ".config/pulumi",
            ".config/stripe",
            ".config/heroku",
            ".age",
            "Library/Application Support/Microsoft Edge",
            "Library/Application Support/Arc",
            "Library/Application Support/Vivaldi",
            "Library/Application Support/com.operasoftware.Opera",
            "Library/Application Support/discord",
            "Library/Application Support/Microsoft/Teams",
        ] {
            assert!(paths.contains(&Path::new("/h").join(p)), "missing {p}");
        }
    }

    /// #40 Y5-F03: the files where exported tokens usually sit, and more token stores.
    #[test]
    fn shell_startup_files_and_more_token_stores_are_built_in_secret_paths() {
        let paths = secret_paths(Path::new("/h"), &[], &[]);
        for p in [
            ".zshrc",
            ".zshenv",
            ".zprofile",
            ".zlogin",
            ".bashrc",
            ".bash_profile",
            ".bash_login",
            ".profile",
            ".config/fish",
            ".config/configstore",
            ".huggingface",
            ".cache/huggingface/token",
            ".netlify",
            ".vercel",
            ".supabase",
            ".config/ngrok",
            ".kaggle",
            "Library/Application Support/Signal",
            "Library/Application Support/Notion",
            "Library/Application Support/zoom.us",
        ] {
            assert!(paths.contains(&Path::new("/h").join(p)), "missing {p}");
        }
    }

    /// #40 Z2-F03: Claude Desktop, every Google vendor folder, other browsers,
    /// the app sandboxes and the web view storage are built-in secret paths.
    #[test]
    fn desktop_app_data_and_sibling_browser_profiles_are_built_in_secret_paths() {
        let paths = secret_paths(Path::new("/h"), &[], &[]);
        for p in [
            "Library/Application Support/Claude",
            "Library/Application Support/Google",
            "Library/Application Support/Chromium",
            "Library/Application Support/com.operasoftware.OperaGX",
            "Library/Application Support/Orion",
            "Library/Application Support/MobileSync",
            "Library/Application Support/Telegram Desktop",
            "Library/Application Support/Linear",
            "Library/Application Support/Granola",
            "Library/Containers",
            "Library/WebKit",
        ] {
            assert!(paths.contains(&Path::new("/h").join(p)), "missing {p}");
        }
        // The vendor folder covers every sibling profile folder under it.
        let google = Path::new("/h/Library/Application Support/Google");
        assert!(Path::new("/h/Library/Application Support/Google/Chrome Beta/Default").starts_with(google));
        assert!(paths.contains(&google.to_path_buf()));
    }

    /// T01-F001: a native Linux home has its browsers, keyrings and app data denied, as macOS does.
    #[test]
    fn linux_native_browser_keyring_and_app_folders_are_secret_paths() {
        let paths = secret_paths(Path::new("/home/alice"), &[], &[]);
        for p in [
            ".mozilla",
            ".thunderbird",
            ".config/google-chrome",
            ".config/google-chrome-beta",
            ".config/chromium",
            ".config/BraveSoftware",
            ".config/microsoft-edge",
            ".config/vivaldi",
            ".config/opera",
            ".config/Slack",
            ".config/discord",
            ".config/Signal",
            ".config/1Password",
            ".config/Bitwarden",
            ".config/Code",
            ".config/Cursor",
            ".config/Claude",
            ".config/Element",
            ".config/Notion",
            ".config/zoom",
            ".local/share/keyrings",
            ".local/share/kwalletd",
            ".local/share/TelegramDesktop",
            ".var/app",
            "snap",
            ".gnupg/secring.gpg",
        ] {
            assert!(paths.contains(&Path::new("/home/alice").join(p)), "missing {p}");
        }
    }

    /// T01-F004: well-known plain-text token stores.
    #[test]
    fn more_plain_text_token_stores_are_secret_paths() {
        let paths = secret_paths(Path::new("/h"), &[], &[]);
        for p in [
            ".config/github-copilot",
            ".dbt/profiles.yml",
            ".config/dbt/profiles.yml",
            ".config/containers/auth.json",
            ".dockercfg",
            ".yarnrc.yml",
            ".yarnrc",
            ".composer/auth.json",
            ".config/composer/auth.json",
            ".bundle/config",
            ".cloudflared",
            ".wrangler",
            ".config/.wrangler",
            ".fly",
            ".sfdx",
            ".sf",
            ".doppler",
            ".mc",
            ".snowsql",
            ".sentryclirc",
            ".config/helm",
            ".ibmcloud",
        ] {
            assert!(paths.contains(&Path::new("/h").join(p)), "missing {p}");
        }
    }

    /// A02-F003: every app the macOS list names has a Windows entry, or is said to have none there.
    #[test]
    fn every_macos_app_has_a_windows_entry_or_a_reason() {
        // (macOS folder under Application Support, Windows folder or None for "no such app on Windows")
        let map: &[(&str, Option<&str>)] = &[
            ("Google", Some("AppData/Local/Google")),
            ("BraveSoftware", Some("AppData/Local/BraveSoftware/Brave-Browser/User Data")),
            ("Firefox", Some("AppData/Roaming/Mozilla/Firefox")),
            ("Microsoft Edge", Some("AppData/Local/Microsoft/Edge/User Data")),
            ("Arc", Some("AppData/Local/Arc")),
            ("Vivaldi", Some("AppData/Local/Vivaldi/User Data")),
            ("com.operasoftware.Opera", Some("AppData/Roaming/Opera Software")),
            ("discord", Some("AppData/Roaming/discord")),
            ("Microsoft/Teams", Some("AppData/Roaming/Microsoft/Teams")),
            ("Slack", Some("AppData/Roaming/Slack")),
            ("1Password", Some("AppData/Roaming/1Password")),
            ("Code", Some("AppData/Roaming/Code")),
            ("Cursor", Some("AppData/Roaming/Cursor")),
            ("Signal", Some("AppData/Roaming/Signal")),
            ("Notion", Some("AppData/Roaming/Notion")),
            ("zoom.us", Some("AppData/Roaming/Zoom")),
            ("Claude", Some("AppData/Roaming/Claude")),
            ("Chromium", Some("AppData/Local/Chromium/User Data")),
            ("com.operasoftware.OperaGX", Some("AppData/Roaming/Opera Software/Opera GX Stable")),
            ("Orion", None),
            ("MobileSync", Some("AppData/Roaming/Apple Computer/MobileSync")),
            ("Telegram Desktop", Some("AppData/Roaming/Telegram Desktop")),
            ("Linear", Some("AppData/Roaming/Linear")),
            ("Granola", Some("AppData/Roaming/Granola")),
        ];
        let prefix = "Library/Application Support/";
        for p in SECRET_PATHS.iter().filter_map(|p| p.strip_prefix(prefix)) {
            assert!(map.iter().any(|(m, _)| *m == p), "macOS app {p} has no Windows mapping or reason");
        }
        let win = windows_profile_secrets(Path::new("/w"));
        for (m, w) in map {
            if let Some(w) = w {
                let want = Path::new("/w").join(w);
                assert!(win.iter().any(|p| want.starts_with(p)), "{m}: Windows {w} is not covered");
            }
        }
        for p in ["AppData/Roaming/gnupg", "AppData/Roaming/npm", "AppData/Roaming/Microsoft/Windows/Cookies"] {
            assert!(win.contains(&Path::new("/w").join(p)), "missing {p}");
        }
    }

    /// R07-F003: variables that point a tool at its credentials elsewhere, and a relocated XDG folder.
    #[test]
    fn every_relocating_variable_and_xdg_folder_is_followed() {
        let paths = secret_paths(
            Path::new("/h"),
            &env(&[
                ("GOOGLE_APPLICATION_CREDENTIALS", "/keys/sa.json"),
                ("CLOUDSDK_CONFIG", "/gc"),
                ("AZURE_CONFIG_DIR", "/az"),
                ("NPM_CONFIG_USERCONFIG", "/n/npmrc"),
                ("NETRC", "/nr"),
                ("PIP_CONFIG_FILE", "/pip.conf"),
                ("GIT_CONFIG_GLOBAL", "/gitc"),
                ("PGPASSFILE", "/pg"),
                ("TF_CLI_CONFIG_FILE", "/tf"),
                ("BOTO_CONFIG", "/boto"),
                ("KUBE_CONFIG_PATH", "/kc"),
                ("DBT_PROFILES_DIR", "/dbt"),
                ("REGISTRY_AUTH_FILE", "/reg"),
                ("COMPOSER_HOME", "/comp"),
                ("GRADLE_USER_HOME", "/gr"),
                ("HF_HOME", "/hf"),
                ("RCLONE_CONFIG", "/rc"),
                ("XDG_CONFIG_HOME", "/xdg"),
                ("XDG_DATA_HOME", "/xdd"),
            ]),
            &[],
        );
        for p in [
            "/keys/sa.json",
            "/gc",
            "/az",
            "/n/npmrc",
            "/nr",
            "/pip.conf",
            "/gitc",
            "/pg",
            "/tf",
            "/boto",
            "/kc",
            "/dbt/profiles.yml",
            "/reg",
            "/comp/auth.json",
            "/gr/gradle.properties",
            "/hf/token",
            "/rc",
            "/xdg/gh",
            "/xdg/gcloud",
            "/xdg/op",
            "/xdg/rclone",
            "/xdg/astro",
            "/xdg/glab-cli",
            "/xdg/pulumi",
            "/xdg/stripe",
            "/xdg/git/credentials",
            "/xdg/google-chrome",
            "/xdd/keyrings",
            "/xdd/kwalletd",
            "/h/.config/rclone",
        ] {
            assert!(paths.contains(&PathBuf::from(p)), "missing {p}");
        }
    }

    /// R07-F001: what the tool is given and looks like a secret is named, whatever the variable is called.
    #[test]
    fn a_secret_looking_variable_a_tool_is_given_is_named_and_a_credentialed_base_url_is_stripped() {
        let parent = env(&[
            ("ANTHROPIC_FOUNDRY_API_KEY", "k1"),
            ("ANTHROPIC_CUSTOM_HEADERS", "Authorization: Bearer k2"),
            ("ANTHROPIC_BASE_URL", "https://u:pw@gw.example/"),
            ("ANTHROPIC_MODEL", "m"),
            ("OPENAI_ORG_PASSWORD", "p"),
            ("GEMINI_ACCESS_TOKEN", "t"),
            ("OPENAI_BASE_URL", "https://api.example/v1"),
            ("GITHUB_TOKEN", "g"),
        ]);
        assert_eq!(
            tool_secret_names(Agent::Claude, &parent),
            ["ANTHROPIC_BASE_URL", "ANTHROPIC_CUSTOM_HEADERS", "ANTHROPIC_FOUNDRY_API_KEY"]
        );
        assert_eq!(tool_secret_names(Agent::Codex, &parent), ["OPENAI_ORG_PASSWORD"]);
        assert_eq!(tool_secret_names(Agent::Antigravity, &parent), ["GEMINI_ACCESS_TOKEN"]);
        let got = tool_env(Agent::Claude, &parent, &[]);
        assert!(got.contains(&("ANTHROPIC_BASE_URL".to_string(), "https://gw.example/".to_string())));
        let kept = tool_env(Agent::Claude, &parent, &["ANTHROPIC_BASE_URL".to_string()]);
        assert!(kept.contains(&("ANTHROPIC_BASE_URL".to_string(), "https://u:pw@gw.example/".to_string())));
        assert!(tool_key_names(Agent::Claude).contains(&"ANTHROPIC_FOUNDRY_API_KEY"));
        assert!(tool_key_names(Agent::Claude).contains(&"ANTHROPIC_CUSTOM_HEADERS"));
    }

    /// secrets-1: a variable that holds a credential (not a location) never becomes a rule, whatever it looks like.
    #[test]
    fn a_value_that_is_not_a_path_is_never_turned_into_a_rule() {
        let blob = r#"{"github-oauth":{"github.com":"ghp_SECRETVALUE"}}"#;
        let h = Path::new("/h");
        let none = secret_paths(h, &[], &[]);
        for var in ["COMPOSER_AUTH", "COMPOSER_HOME", "NETRC", "KUBECONFIG", "CODEX_HOME", "DBT_PROFILES_DIR", "XDG_DATA_HOME"] {
            let got = secret_paths(h, &env(&[(var, blob)]), &[]);
            assert!(got.iter().all(|p| !p.to_string_lossy().contains("ghp_")), "{var}: {got:?}");
            assert_eq!(got, none, "{var}");
        }
        // Even when a ':' part of a list variable looks absolute.
        let got = secret_paths(h, &env(&[("KUBECONFIG", r#"{"a":"//x/ghp_SECRETVALUE"}"#)]), &[]);
        assert!(got.iter().all(|p| !p.to_string_lossy().contains("ghp_")));
        assert!(!SECRET_LOCATIONS.iter().any(|(v, _)| *v == "COMPOSER_AUTH"));
    }

    /// secrets-2: a relative, empty or too broad value does not deny the home or a project folder; a project folder
    /// variable denies only its credential file.
    #[test]
    fn a_broad_or_relative_location_never_denies_the_home_or_a_project() {
        let h = Path::new("/Users/u");
        let none = secret_paths(h, &[], &[]);
        for v in [".", "", "  ", "..", "profiles", "./x", "~", "/", "/Users", "/Users/u", "~/", "$HOME"] {
            for var in ["DBT_PROFILES_DIR", "BUNDLE_APP_CONFIG", "CODEX_HOME", "KUBECONFIG", "HELM_CONFIG_HOME"] {
                let got = secret_paths(h, &env(&[(var, v)]), &[]);
                for p in &got {
                    assert!(!h.starts_with(p) || none.contains(p), "{var}={v:?} denies {}", p.display());
                }
            }
            for var in ["XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
                let got = secret_paths(h, &env(&[(var, v)]), &[]);
                if !v.starts_with('/') {
                    assert_eq!(got, none, "{var}={v:?} is ignored");
                }
            }
        }
        let got = secret_paths(h, &env(&[("DBT_PROFILES_DIR", "/work/proj"), ("BUNDLE_APP_CONFIG", "/work/app/.bundle")]), &[]);
        assert!(got.contains(&PathBuf::from("/work/proj/profiles.yml")) && got.contains(&PathBuf::from("/work/app/.bundle/config")));
        assert!(!got.contains(&PathBuf::from("/work/proj")) && !got.contains(&PathBuf::from("/work/app/.bundle")));
        let tilde = secret_paths(h, &env(&[("DBT_PROFILES_DIR", "~/.dbt"), ("CODEX_HOME", "~/cx")]), &[]);
        assert!(tilde.contains(&PathBuf::from("/Users/u/.dbt/profiles.yml")) && tilde.contains(&PathBuf::from("/Users/u/cx")));
        let home_sub = secret_paths(h, &env(&[("CARGO_HOME", "~")]), &[]);
        assert!(home_sub.contains(&PathBuf::from("/Users/u/credentials.toml")) && !home_sub.contains(&PathBuf::from("/Users/u")));
    }

    /// secrets-3: only a name shaped like a secret's is judged a secret, not a setting that mentions the word.
    #[test]
    fn tool_secret_names_ignore_settings_that_only_mention_a_secret_word() {
        let parent = env(&[
            ("CLAUDE_CODE_MAX_OUTPUT_TOKENS", "32000"),
            ("ANTHROPIC_MAX_TOKEN_LIMIT", "5"),
            ("OPENAI_MAX_TOKENS", "100"),
            ("OPENAI_KEY_ROTATION_DAYS", "3"),
            ("GEMINI_AUTH_TIMEOUT", "9"),
            ("ANTHROPIC_AUTH_TOKEN", "t"),
            ("ANTHROPIC_API_KEY", "k"),
            ("OPENAI_API_KEY", "k"),
            ("OPENAI_CLIENT_SECRET", "s"),
            ("OPENAI_DB_PASSWD", "p"),
            ("GEMINI_SERVICE_CREDENTIALS", "c"),
            ("GEMINI_AUTH", "a"),
            ("GEMINI_APIKEY", "a"),
        ]);
        assert_eq!(tool_secret_names(Agent::Claude, &parent), ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"]);
        assert_eq!(tool_secret_names(Agent::Codex, &parent), ["OPENAI_API_KEY", "OPENAI_CLIENT_SECRET", "OPENAI_DB_PASSWD"]);
        assert_eq!(tool_secret_names(Agent::Antigravity, &parent), ["GEMINI_APIKEY", "GEMINI_AUTH", "GEMINI_SERVICE_CREDENTIALS"]);
    }
}
