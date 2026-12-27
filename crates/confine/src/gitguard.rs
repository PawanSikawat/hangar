//! What in a git folder runs code in the owner's next git command, and what Hangar does about it (#88 T01-F002).
//!
//! A repository's own `config` (a `core.fsmonitor`, a `filter` driver, a `url` rewrite, an `include`) and its `hooks/`
//! run programs as whoever runs git next. Two callers need the same judgement of a config, and both get it from here,
//! made by git itself rather than by reading the file by hand (a byte-order mark, a key before the first header, a
//! continuation line or a quoted subsection reads differently to a hand parser than to git):
//!
//! - the knowledge pull, which runs git outside any sandbox in a clone and refuses one whose config sets anything
//!   but plain settings ([`folder_problem`]);
//! - the end of a run, which looks at every git folder the run made in its workspace or a write grant, where no tool
//!   keeps `.git/config` read-only, and leaves one alone only when it is plainly safe ([`plainly_safe`]).
//!
//! Plainly safe, by a bounded and conservative check that never follows a link: a real folder, with no link or special
//! file anywhere inside it, no hook but a `*.sample`, nothing that redirects git (`commondir`, `config.worktree`, a
//! `gitdir` file, a git folder nested inside), a `config` that git itself lists and the allow-list over the keys git
//! lists accepts ([`SAFE_KEYS`]; a file git rejects, one over [`CONFIG_LIMIT`] and a remote address that names a
//! transport helper are refused), and a walk that finished inside its limits.
//!
//! Everything else is set aside WHOLE, with one rename of the git folder itself in its own parent
//! (`.git` -> `.git.hangar-quarantined-<run id>`, a bare repository folder likewise; [`SET_ASIDE_MARK`]): nothing
//! inside it is edited or moved, so there is no inner state to get wrong, and the owner restores it by renaming it back
//! if they trust it ([`SetAside::describe`] says how). The rename goes through open folders from the folder looked
//! through and never follows a link ([`crate::tree`]), because a process of the run may still be changing names (the
//! caller stops them first).
//!
//! A git folder that was ALREADY there before the run is not judged by what it holds (the owner's own hooks and LFS
//! filters are theirs): [`crate::gitsnap`] keeps a copy of its control files before the run and puts back, after it,
//! whatever the run changed in them.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::links::Stop;
use crate::tree::{Dir, Kind};

/// Where a tool's `git init` and `git clone` find no hook samples to copy: a run's tool may not write inside
/// `.git/hooks`, and a template with hooks makes both fail (checked 2026-12-25, Codex 0.179.0). A folder that is not
/// there only makes git say so and go on.
pub const NO_TEMPLATES: &str = "/var/empty";
/// The variable git reads the template folder from.
pub const TEMPLATE_ENV: &str = "GIT_TEMPLATE_DIR";

/// Give a call with tools a git template folder without hook samples, unless the run's own environment names one
/// ([`NO_TEMPLATES`]). A call with no tools runs no git.
pub fn no_templates(env: &mut BTreeMap<String, String>, no_tools: bool) {
    if !no_tools {
        env.entry(TEMPLATE_ENV.to_string()).or_insert_with(|| NO_TEMPLATES.to_string());
    }
}

/// The settings an ordinary clone's own config holds, and nothing else (an allow-list over git's own reading of the
/// file: `section.name` for a plain section, `section.*.name` for a named one). Each key is inert: a switch, a number,
/// a name or an address, never a program. Any other key can name a program (`core.fsmonitor`, `core.hooksPath`,
/// `core.sshCommand`, `filter.*`, `credential.helper`, `pager.*`, `alias.*`, `remote.*.vcs`, `pull.twohead`), an
/// include, a rewrite (`url.*`) or switch on another config file; and a value that starts with `!` or holds `::` is
/// refused whatever its key ([`setting_problem`]). What git and the common tools write in a clone is covered: `git
/// clone`, `git init`, submodules, `pull.rebase`, `fetch.prune`, `gc.auto`, an editor's `branch.*.vscode-merge-base`
/// (#88 review, cr-6).
pub const SAFE_KEYS: &[&str] = &[
    "core.repositoryformatversion",
    "core.filemode",
    "core.bare",
    "core.logallrefupdates",
    "core.ignorecase",
    "core.precomposeunicode",
    "core.symlinks",
    "core.autocrlf",
    "core.eol",
    "core.safecrlf",
    "core.trustctime",
    "core.checkstat",
    "core.quotepath",
    "core.untrackedcache",
    "core.splitindex",
    "core.sparsecheckout",
    "core.sparsecheckoutcone",
    "core.commitgraph",
    "core.multipackindex",
    "core.preloadindex",
    "core.longpaths",
    "core.protectntfs",
    "core.protecthfs",
    "core.ignorestat",
    "core.abbrev",
    "core.compression",
    "core.fscache",
    "remote.*.url",
    "remote.*.pushurl",
    "remote.*.fetch",
    "remote.*.push",
    "remote.*.tagopt",
    "remote.*.prune",
    "remote.*.prunetags",
    "remote.*.mirror",
    "remote.*.promisor",
    "remote.*.partialclonefilter",
    "remote.*.skipdefaultupdate",
    "remote.*.skipfetchall",
    "remote.pushdefault",
    "branch.*.remote",
    "branch.*.pushremote",
    "branch.*.merge",
    "branch.*.rebase",
    "branch.*.description",
    "branch.*.mergeoptions",
    "branch.*.vscode-merge-base",
    "branch.autosetupmerge",
    "branch.autosetuprebase",
    "submodule.active",
    "submodule.recurse",
    "submodule.fetchjobs",
    "submodule.*.url",
    "submodule.*.active",
    "submodule.*.path",
    "submodule.*.update",
    "submodule.*.branch",
    "submodule.*.fetchrecursesubmodules",
    "submodule.*.ignore",
    "pull.rebase",
    "pull.ff",
    "fetch.prune",
    "fetch.prunetags",
    "fetch.parallel",
    "fetch.recursesubmodules",
    "fetch.writecommitgraph",
    "push.default",
    "push.followtags",
    "push.autosetupremote",
    "gc.auto",
    "gc.autopacklimit",
    "gc.autodetach",
    "gc.pruneexpire",
    "gc.reflogexpire",
    "gc.reflogexpireunreachable",
    "gc.writecommitgraph",
    "merge.ff",
    "rerere.enabled",
    "init.defaultbranch",
    "status.showuntrackedfiles",
    "color.ui",
    "index.version",
    "feature.manyfiles",
    "protocol.version",
    "transfer.fsckobjects",
    "receive.fsckobjects",
    "commit.gpgsign",
    "tag.gpgsign",
    "extensions.objectformat",
    "extensions.refstorage",
    "user.name",
    "user.email",
    "user.signingkey",
    "user.useconfigonly",
    // Written by `git maintenance register`, git-lfs, the GitHub CLI, editors and Gerrit's hook installer: inert.
    "maintenance.auto",
    "maintenance.strategy",
    "lfs.repositoryformatversion",
    "lfs.url",
    "lfs.*.access",
    "remote.*.gh-resolved",
    "branch.*.gh-merge-base",
    "branch.*.github-pr-owner-number",
    "index.sparse",
    "rebase.autostash",
    "merge.conflictstyle",
    "gerrit.createchangeid",
];

/// Entries of a git folder that make git read configuration from somewhere else: a shared directory (`commondir`) or
/// a second config file (`config.worktree`).
pub const REDIRECTING_ENTRIES: &[&str] = &["commondir", "config.worktree", "config.worktree.lock"];

/// The most of a config Hangar reads; a larger one is not a plain config.
pub const CONFIG_LIMIT: u64 = 1 << 20;
/// The most of git's listing of a config Hangar reads (each entry carries its origin).
const LISTING_LIMIT: u64 = 8 << 20;
/// How long git may take to list one config.
const LISTING_TIME: Duration = Duration::from_secs(20);
/// What git calls the file it reads from standard input.
const STDIN_ORIGIN: &str = "file:/dev/stdin";

/// The environment of every git Hangar runs outside a sandbox: the owner's global and system git config are not
/// read (a credential helper, `core.sshCommand` or `include.path` there is no business of a clone an agent may have
/// influenced), and nothing prompts.
pub fn hardened_env() -> BTreeMap<String, String> {
    [
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_SYSTEM", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_ASKPASS", "true"),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
    .collect()
}

/// One setting of a config, as git lists it: the key (section and name lower-cased by git, the subsection as written)
/// and the value (`None` for a key with no `=`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub key: String,
    pub value: Option<String>,
}

/// Run git over `bytes` as a config file and return its listing; `Err` says why git could not.
fn git_listing(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut env = hardened_env();
    env.insert("GIT_CEILING_DIRECTORIES".into(), "/".into());
    git_capture(&["config", "--file", "/dev/stdin", "--list", "--null", "--show-origin"], bytes, &env)
}

/// Run `git args` in `/` with exactly the environment `env` (and `PATH`), feed it `input`, and return what it printed:
/// bounded in size and time. `Err` says why git could not.
fn git_capture(args: &[&str], input: &[u8], env: &BTreeMap<String, String>) -> Result<Vec<u8>, String> {
    let mut child = Command::new("git")
        .args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .envs(env)
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("git could not be run: {e}"))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Err("git has no pipes".into());
    };
    let data = input.to_vec();
    // Both ends on their own threads: git may stop reading before the end, or fill the pipe before it is read.
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&data);
    });
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.take(LISTING_LIMIT + 1).read_to_end(&mut out);
        out
    });
    let deadline = Instant::now() + LISTING_TIME;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Ok(s),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("git did not finish".to_string());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => {
                let _ = child.kill();
                break Err(format!("git could not be waited for: {e}"));
            }
        }
    };
    let _ = writer.join();
    let out = reader.join().unwrap_or_default();
    match status {
        Ok(s) if s.success() && out.len() as u64 <= LISTING_LIMIT => Ok(out),
        Ok(_) => Err("cannot be read by git".into()),
        Err(e) => Err(e),
    }
}

/// The keys of the OWNER's own git config (their global and system files, never a clone's) the knowledge pull passes on
/// to git: how to log in and how to rewrite an address, and nothing else. They are the owner's trusted settings, so a
/// credential helper stays a program there; the clone's own config never gets that ([`SAFE_KEYS`]).
pub const OWNER_PULL_KEYS: &[&str] = &[
    "credential.helper",
    "credential.*.helper",
    "credential.usehttppath",
    "credential.*.usehttppath",
    "credential.username",
    "credential.*.username",
    "url.*.insteadof",
];

/// The settings of [`OWNER_PULL_KEYS`] in the owner's global and system git config, in git's own order, for the
/// knowledge pull to pass with `-c` (the pull otherwise reads no global or system config, [`hardened_env`]). Empty when
/// there are none or git could not list them. The owner's own environment (`HOME`, `XDG_CONFIG_HOME`,
/// `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM`, `GIT_CONFIG_NOSYSTEM`) says where their config is.
pub fn owner_pull_settings() -> Vec<Setting> {
    let mut env = BTreeMap::new();
    for key in ["HOME", "XDG_CONFIG_HOME", "GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM", "GIT_CONFIG_NOSYSTEM"] {
        if let Some(v) = std::env::var_os(key) {
            env.insert(key.to_string(), v.to_string_lossy().into_owned());
        }
    }
    owner_pull_settings_in(&env)
}

/// [`owner_pull_settings`] with the environment that says where the owner's config is given.
pub fn owner_pull_settings_in(owner_env: &BTreeMap<String, String>) -> Vec<Setting> {
    let mut env = owner_env.clone();
    env.insert("GIT_CEILING_DIRECTORIES".into(), "/".into());
    let Ok(out) = git_capture(&["config", "--list", "--null", "--show-scope"], b"", &env) else { return vec![] };
    parse_owner_settings(&String::from_utf8_lossy(&out))
}

/// [`owner_pull_settings`] over git's `--null --show-scope` listing: `scope NUL key NL value NUL` per entry. Only the
/// system and global scopes count (a listing from `/` has no other, but this does not rely on it).
fn parse_owner_settings(listing: &str) -> Vec<Setting> {
    let mut parts = listing.split('\0');
    let mut out = Vec::new();
    while let Some(scope) = parts.next() {
        let Some(rest) = parts.next() else { break };
        if scope != "global" && scope != "system" {
            continue;
        }
        // A key with no `=` is a bare switch, never a helper or a rewrite.
        let Some((key, value)) = rest.split_once('\n') else { continue };
        let (Some((section, sub)), Some((_, name))) = (key.split_once('.'), key.rsplit_once('.')) else { continue };
        let shape = if sub.len() > name.len() { format!("{section}.*.{name}") } else { format!("{section}.{name}") };
        if OWNER_PULL_KEYS.contains(&shape.as_str()) {
            out.push(Setting { key: key.to_string(), value: Some(value.to_string()) });
        }
    }
    out
}

/// Every setting of the config `bytes`, as git reads it; `Err` when git rejects the file or lists something that is
/// not from it.
pub fn list_settings(bytes: &[u8]) -> Result<Vec<Setting>, String> {
    if bytes.len() as u64 > CONFIG_LIMIT {
        return Err("is larger than a plain config".into());
    }
    // Bytes, not lines: the listing is NUL-separated and a value may hold a line break.
    let out = String::from_utf8_lossy(&git_listing(bytes)?).into_owned();
    let mut settings = Vec::new();
    let mut parts = out.split('\0');
    while let Some(origin) = parts.next() {
        if origin.is_empty() {
            continue;
        }
        let Some(entry) = parts.next() else { return Err("has an entry git did not finish".into()) };
        if origin != STDIN_ORIGIN {
            return Err("has settings from another source".into());
        }
        let (key, value) = match entry.split_once('\n') {
            Some((k, v)) => (k, Some(v)),
            None => (entry, None),
        };
        settings.push(Setting { key: key.to_string(), value: value.map(str::to_string) });
    }
    Ok(settings)
}

/// Does git's own spelling of a key (`section.sub.name`, section and name lower-cased by git) match an allowed shape?
fn key_allowed(key: &str) -> bool {
    let (Some((section, rest)), Some((_, name))) = (key.split_once('.'), key.rsplit_once('.')) else { return false };
    let sub = rest.len() > name.len();
    let shape = if sub { format!("{section}.*.{name}") } else { format!("{section}.{name}") };
    SAFE_KEYS.contains(&shape.as_str())
}

/// Does a value of an allowed key name a program? A transport helper address (`ext::`, `fd::`, `anything::`) runs one,
/// and so does a value that starts with `!` (a submodule `update`, a command). Judged for EVERY allowed key, so no key
/// git can read as an address or a command is missed (`branch.*.remote`, `pushurl`, a submodule's `url`; #88 review,
/// cr-7).
fn value_runs_a_program(value: &str) -> Option<&'static str> {
    // `<transport>::<address>` (`ext::`, `fd::`, `foo::bar`) starts a helper; an IPv6 address (`https://[fd00::1]/r`)
    // or `::` later in a text does not.
    let helper = value
        .trim_start()
        .split_once("::")
        // An empty name (`::x`) still makes git look for a helper.
        .is_some_and(|(t, _)| t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.' | '_')));
    if helper {
        Some("a transport helper")
    } else if value.trim_start().starts_with('!') {
        Some("a command")
    } else {
        None
    }
}

/// Why one setting is not a plain one, or `None`. Names of the file are the agent's text: cut and cleaned ([`tidy`]).
pub fn setting_problem(s: &Setting) -> Option<String> {
    if !key_allowed(&s.key) {
        return Some(format!("sets {}", tidy(&s.key, NAME_SHOWN)));
    }
    let value = s.value.as_deref().unwrap_or_default();
    value_runs_a_program(value).map(|what| format!("sets {} to {what}", tidy(&s.key, NAME_SHOWN)))
}

/// The most of one agent-chosen name (a key, a file or folder name, a path) shown in a message.
pub const NAME_SHOWN: usize = 120;
/// The most of one tripwire text that Hangar builds around agent-chosen names.
pub const TEXT_SHOWN: usize = 600;

/// Text an agent chose (a config key, a hook or folder name, a path) made safe to show: control, line-break, format and
/// invisible characters are dropped (a name can hide text, or fake a line, with them), and what is left is cut to `max`
/// characters (AGENTS.md rule 3; #88 review, cr-4).
pub fn tidy(text: &str, max: usize) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180e}' | '\u{2000}'..='\u{200f}' | '\u{2028}'..='\u{202f}' | '\u{205f}'..='\u{206f}' | '\u{3000}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}')
    };
    let mut out: String = text.chars().filter(|c| !hidden(*c)).take(max + 1).collect();
    if out.chars().count() > max {
        out = out.chars().take(max).collect();
        out.push('\u{2026}');
    }
    out
}

/// Why a config (its bytes) is not plain, or `None`: git lists it, and an allow-list judges what it lists.
fn assess(bytes: &[u8]) -> Option<String> {
    match list_settings(bytes) {
        Err(why) => Some(why),
        Ok(all) => all.iter().find_map(setting_problem),
    }
}

/// Why a git config (its bytes) is not safe to run git against, or `None`. Git reads it; an allow-list judges what git
/// lists, so a program (`core.sshCommand`, a `filter`/`merge` driver, a credential helper), an `include`, a `url`
/// rewrite or `extensions.worktreeConfig` never passes, however the file spells it.
pub fn config_problem(bytes: &[u8]) -> Option<String> {
    assess(bytes)
}

/// [`config_problem`] of the file `path`, which must be a regular file (not a link) of at most [`CONFIG_LIMIT`] bytes.
pub fn config_file_problem(path: &Path) -> Option<String> {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Some("cannot be read".into());
    }
    let mut bytes = Vec::new();
    match std::fs::File::open(path).and_then(|f| f.take(CONFIG_LIMIT + 1).read_to_end(&mut bytes)) {
        Ok(_) if bytes.len() as u64 <= CONFIG_LIMIT => config_problem(&bytes),
        Ok(_) => Some("is larger than a plain config".into()),
        Err(_) => Some("cannot be read".into()),
    }
}

/// The key of the first setting of a git config (its bytes) that holds a login, or `None` (a status in `<...>` when
/// it cannot be told). A login is: an address in any value with a user and password, with any user on a scheme other
/// than ssh (`ssh`, `git+ssh`, `ssh+git`), `git://` or `file://` (a token used as the user name cannot be told from a
/// plain one), or with a query parameter named as a secret; any `extraheader` (`PRIVATE-TOKEN:`, `Cookie:`); a setting named for a secret
/// (`password`, `smtpPass`, `github.token`); a `proxy` with a login; a credential `helper` that holds `password=`; an
/// `include`/`includeIf` path (`include.path`: settings from a file not judged); and a section whose own name is such
/// an address (`[url "https://TOKEN@host/"]`). Judged on what git itself lists, plus a look through the text for an
/// address git does not list; a config git rejects counts as holding one. Never says the value (#88 R07-F002, mcr-4).
/// A plain `git@host:path`, `ssh://git@host/path` or `https://host/path` has none.
pub fn credential_in_config(bytes: &[u8]) -> Option<String> {
    judge_config(bytes, list_settings)
}

/// [`credential_in_config`] with git's reading passed in (so a test can stand in for a git that cannot run).
fn judge_config(bytes: &[u8], listing: impl FnOnce(&[u8]) -> Result<Vec<Setting>, String>) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    // Git does not list a section with no settings, so the text itself is looked through for any address that carries
    // a login, wherever it stands (a header, a comment), as written and with backslashes dropped (git's header
    // escapes): it is in the file a run would read.
    let in_text = address_in_text(&text) || address_in_text(&text.replace('\\', ""));
    // A config made only of the plain lines a clone has is settled without starting git: most clones.
    if !in_text && plain_shape(&text) {
        return None;
    }
    // Git's own reading (continuations joined, comments dropped, quotes and escapes decoded, includes listed but not
    // followed), never a hand parse, which a comment or a split value could fool (#88 review confine2-1, confine3-1);
    // it names the setting. A config git rejects, or one git could not be run to read, cannot be checked: it counts as
    // holding one.
    match listing(bytes) {
        Ok(all) => {
            if let Some(name) = all.iter().find_map(setting_login) {
                return Some(name);
            }
        }
        // A login the text look found is said whatever git did.
        Err(_) if in_text => {}
        // A git that fails on everything (missing, a stub, broken, hanging) is this machine's fault, not the file's.
        Err(why) if git_unavailable(&why) || !git_runs() => return Some("<no git>".into()),
        // A git that runs but took too long on this file: the machine may be busy.
        Err(why) if why == "git did not finish" => return Some("<timeout>".into()),
        Err(_) => return Some("<unreadable>".into()),
    }
    in_text.then(|| "<address>".into())
}

/// Whether a config's text is made only of the plain lines a clone has, so no reading of it can hold a login beyond
/// what the text look sees: ASCII with no backslash; each line blank, a comment, a header `[section]` or
/// `[section "name"]` (a plain name: no quote, bracket or backslash) with nothing after it, or `key = value` whose key
/// is one a plain clone holds ([`SAFE_KEYS`]) and whose value has no space, quote, `?`, `&`, `;`, `#`, second `://`,
/// or `@` other than an ssh user's or an e-mail address's. Anything else is read by git.
fn plain_shape(text: &str) -> bool {
    if !text.is_ascii() || text.contains('\\') {
        return false;
    }
    let mut section = String::new();
    text.lines().all(|line| {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with(';') {
            return true;
        }
        if let Some(head) = l.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            let (name, sub) = match head.split_once(' ') {
                Some((n, q)) => match q.trim().strip_prefix('"').and_then(|q| q.strip_suffix('"')) {
                    Some(sub) if !sub.contains(['"', '[', ']']) => (n, Some(sub)),
                    _ => return false,
                },
                None => (head, None),
            };
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')) {
                return false;
            }
            section = sub.map_or_else(|| name.to_ascii_lowercase(), |sub| format!("{}.{sub}", name.to_ascii_lowercase()));
            return true;
        }
        let (key, value) = l.split_once('=').map_or((l, ""), |(k, v)| (k.trim(), v.trim()));
        !section.is_empty()
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !value.contains([' ', '\t', '"', '?', '&', ';', '#'])
            && value.matches("://").count() <= 1
            && (!value.contains('@') || ssh_user(value) || (key.eq_ignore_ascii_case("email") && !value.contains(['/', ':'])))
            && key_allowed(&format!("{section}.{}", key.to_ascii_lowercase()))
    })
}

/// Whether an address's `@` is an ssh user's (`git@host:path`, `ssh://git@host/path`), which holds no secret.
fn ssh_user(value: &str) -> bool {
    let user = |u: &str| !u.is_empty() && u.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    match ["ssh://", "git+ssh://", "ssh+git://"].iter().find_map(|scheme| value.strip_prefix(scheme)) {
        Some(rest) => rest.split_once('@').is_some_and(|(u, _)| user(u)),
        None => !value.contains("://") && value.split_once('@').is_some_and(|(u, host)| user(u) && host.contains(':')),
    }
}

/// The oldest git that honours `GIT_CONFIG_GLOBAL` and `GIT_CONFIG_SYSTEM` (2.32, 2021), which [`hardened_env`] relies on
/// to keep the owner's global and system config away from a git run in a clone (#88 low). An older git ignores them.
pub const MIN_GIT: (u32, u32) = (2, 32);

/// The major and minor version in `git --version`'s output (`git version 2.39.5 (Apple Git-154)`, `2.45.windows.1`).
pub fn parse_git_version(out: &str) -> Option<(u32, u32)> {
    let v = out.trim().strip_prefix("git version ")?;
    let mut parts = v.split(['.', ' ']);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// What `git --version` answered: the version, or why it is not known (git did not run, did not finish, or printed
/// something else).
fn version_of(answer: Result<Vec<u8>, String>) -> Result<(u32, u32), String> {
    let text = String::from_utf8_lossy(&answer?).into_owned();
    parse_git_version(&text).ok_or_else(|| format!("git printed `{}` for its version", text.trim()))
}

/// When git's version was last asked, and what came of it.
type Asked = Option<(Instant, Result<(u32, u32), String>)>;

/// [`git_version`] over a remembered answer and a way to ask: a version read is remembered for a minute, a quick failure
/// (no git, a broken one, an odd answer) for 5 seconds so a burst of pulls asks once, and a `git` that did not finish not
/// at all (a busy machine is not a broken git). Every failure refuses the pull, remembered or not (#88 review).
fn version_remembered(
    last: &std::sync::Mutex<Asked>,
    now: Instant,
    ask: impl FnOnce() -> Result<(u32, u32), String>,
) -> Result<(u32, u32), String> {
    if let Ok(last) = last.lock()
        && let Some((at, answer)) = &*last
        && now.saturating_duration_since(*at) < Duration::from_secs(if answer.is_ok() { 60 } else { 5 })
    {
        return answer.clone();
    }
    let answer = ask();
    if answer.as_ref().err().is_none_or(|why| why != "git did not finish")
        && let Ok(mut last) = last.lock()
    {
        *last = Some((now, answer.clone()));
    }
    answer
}

/// This machine's git version; `Err` says why it is not known. See [`version_remembered`] for how long an answer lasts.
pub fn git_version() -> Result<(u32, u32), String> {
    static LAST: std::sync::Mutex<Asked> = std::sync::Mutex::new(None);
    version_remembered(&LAST, Instant::now(), || version_of(git_capture(&["--version"], b"", &hardened_env())))
}

/// Why git may not run in a clone with the owner's environment, given what [`git_version`] said: older than [`MIN_GIT`],
/// it would read the owner's global config (a credential helper answering for whatever remote the clone names) whatever
/// Hangar says; a version that could not be read is not shown to be new enough either. `None` only for a version read
/// as [`MIN_GIT`] or newer (#88 review: unknown never lets it run).
pub fn git_too_old(version: &Result<(u32, u32), String>) -> Option<String> {
    let need = format!("{}.{}", MIN_GIT.0, MIN_GIT.1);
    match version {
        Ok((major, minor)) if (*major, *minor) >= MIN_GIT => None,
        Ok((major, minor)) => Some(format!(
            "git {major}.{minor} is older than {need}, the first that lets Hangar keep your global git settings away from a clone; update git"
        )),
        Err(why) => Some(format!("Hangar could not tell whether git is {need} or newer ({why}); try again, or check `git --version`")),
    }
}

/// Whether git runs at all (`git --version`), to tell a git that fails on everything from one that rejected a file.
fn git_runs() -> bool {
    // A success is remembered for a minute, a quick failure (no git, a broken one) for 5 seconds, so a burst of
    // repositories asks once; a probe that only timed out is not remembered (a busy machine is not "no git"). Each
    // file's own listing still waits for itself.
    static LAST: std::sync::Mutex<Option<(Instant, bool)>> = std::sync::Mutex::new(None);
    if let Ok(last) = LAST.lock()
        && let Some((at, ok)) = *last
        && at.elapsed() < Duration::from_secs(if ok { 60 } else { 5 })
    {
        return ok;
    }
    let probe = git_capture(&["--version"], b"", &hardened_env());
    let ok = probe.is_ok();
    if probe.as_ref().err().is_none_or(|why| why != "git did not finish")
        && let Ok(mut last) = LAST.lock()
    {
        *last = Some((Instant::now(), ok));
    }
    ok
}

/// Whether [`list_settings`] failed because git could not be run (a fault of this machine), not because of the file:
/// every such error of [`git_capture`] starts with `git ` (a test pins it), except `git did not finish`, which this
/// file may have caused.
fn git_unavailable(why: &str) -> bool {
    why.starts_with("git ") && why != "git did not finish"
}

/// Whether any `scheme://authority` in `text` names a login ([`address_holds_a_login`]). Each address is read up to
/// the next whitespace or the next `://`, so the look is linear in the text; on bytes, as a scheme is ASCII. One
/// longer than 2 KiB is not read further and counts as holding one.
fn address_in_text(text: &str) -> bool {
    const LONGEST: usize = 2048;
    let b = text.as_bytes();
    let marks: Vec<usize> = text.match_indices("://").map(|(at, _)| at).collect();
    marks.iter().enumerate().any(|(n, &at)| {
        let mut start = at;
        while start > 0 && (b[start - 1].is_ascii_alphanumeric() || matches!(b[start - 1], b'+' | b'-' | b'.')) {
            start -= 1;
        }
        let next = marks.get(n + 1).copied().unwrap_or(b.len());
        let mut end = at + 3;
        while end < next && !b[end].is_ascii_whitespace() {
            if end - at >= LONGEST {
                return true;
            }
            end += 1;
        }
        // `start` is an ASCII byte or 0, `end` is whitespace, a `://` or the end: character boundaries.
        text.get(start..end).is_some_and(address_holds_a_login)
    })
}

/// The name of a setting git listed that holds a login, or `None` ([`credential_in_config`]).
fn setting_login(s: &Setting) -> Option<String> {
    let (Some((section, rest)), Some((_, name))) = (s.key.split_once('.'), s.key.rsplit_once('.')) else { return None };
    // A subsection keeps its spelling and may hold dots (`url.https://tok@host/.insteadof`).
    let sub = rest.strip_suffix(name).and_then(|r| r.strip_suffix('.')).unwrap_or_default();
    if !sub.is_empty() && matches!(section, "url" | "http" | "credential") && address_holds_a_login(sub) {
        return Some(format!("[{section}]"));
    }
    let value = s.value.as_deref().unwrap_or_default();
    let holds = match name {
        "url" | "pushurl" | "insteadof" | "pushinsteadof" => any_address_login(value),
        // Settings from another file, which this look does not read: judged as holding one.
        "path" if matches!(section, "include" | "includeif") => return Some("include.path".into()),
        // Any extra header can carry a token (`PRIVATE-TOKEN:`, `X-Api-Key:`, `Cookie:`), so none is judged by name.
        "extraheader" | "password" => !value.is_empty(),
        // A helper command (`!gh auth git-credential`) holds no secret itself; one that spells the password out does.
        "helper" => value.to_ascii_lowercase().contains("password="),
        // git also takes a proxy without a scheme (`user:password@host:port`), as `http://`.
        "proxy" => address_holds_a_login(&if value.contains("://") { value.to_string() } else { format!("http://{value}") }),
        // A setting named for a secret (`sendemail.smtpPass`, `github.token`, `imap.pass`).
        n if secret_setting(n) => !value.is_empty(),
        // Any other value holding an address with a login (`branch.main.pushRemote`, `remote.pushDefault`), every
        // address in it.
        _ => any_address_login(value),
    };
    holds.then(|| name.to_string())
}

/// Whether a value git listed holds an address with a login: read whole (git keeps a space inside a user,
/// `https://user: pw@host`) and address by address (a second address after a space).
fn any_address_login(value: &str) -> bool {
    address_holds_a_login(value) || address_in_text(value)
}

/// Whether a setting's name (as git lists it, lower-cased) is named for a secret.
fn secret_setting(name: &str) -> bool {
    let program = ["askpass", "bypass"].iter().any(|p| name.ends_with(p));
    !program && ["pass", "password", "passwd", "token", "secret", "apikey"].iter().any(|w| name.ends_with(w))
}

/// Whether a remote address names a login: `user:password@`, any user on an address other than ssh's, `git://` or
/// `file://` (a token used as the user name cannot be told from a plain one), or a secret-looking query parameter.
fn address_holds_a_login(address: &str) -> bool {
    let Some((before, rest)) = address.split_once("://") else { return false };
    // The scheme is the run of scheme characters right before `://` (a value may have text before the address).
    let scheme = before.rsplit(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))).next().unwrap_or_default();
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    // A `?` in the fragment is not a query.
    let tail = tail.split_once('#').map_or(tail, |(t, _)| t);
    let query = tail.split_once('?').map_or("", |(_, q)| q).to_ascii_lowercase();
    let secret_query = query.split(['&', ';']).any(|pair| secret_parameter(pair.split_once('=').map_or(pair, |(n, _)| n)));
    let user = authority.rsplit_once('@').map(|(u, _)| u);
    // A user with a password always, and any user on an address other than ssh's: Hangar cannot tell a token used as the user name
    // from a plain user name (`alice@bitbucket.org`), and a missed token is a secret a run reads, while a folder held
    // back is one the owner can give by dropping the user from the address or granting it in `capabilities.paths`.
    let user_login = user.is_some_and(|u| {
        // Any scheme but the ones whose user is a plain account name (`ssh://git@`, `git://`, `file://`): `https`,
        // `ftp`, `persistent-https`, `git+https`...
        u.contains(':')
            || (!u.is_empty() && !matches!(scheme.to_ascii_lowercase().as_str(), "ssh" | "git+ssh" | "ssh+git" | "git" | "file"))
    });
    user_login || secret_query
}

/// Whether a query parameter's name (lower-cased) says it carries a secret, read without `-`, `_` and their encodings:
/// a short known name (`key`, `sig`, `auth`, `pat`, `jwt`, `authorization`) or one that ends in a secret word
/// (`accessToken`, `github_token`, `X-Amz-Signature`, `clientSecret`, `x-api-key`), so `monkey`, `tokenizer`,
/// `sort_key` or `public_key` are not.
fn secret_parameter(name: &str) -> bool {
    const NAMES: &[&str] = &["key", "sig", "auth", "pat", "jwt", "pwd", "authorization"];
    const ENDS: &[&str] = &[
        "token",
        "secret",
        "password",
        "passwd",
        "signature",
        "credential",
        "credentials",
        "apikey",
        "accesskey",
        "secretkey",
        "privatekey",
    ];
    // Read without separators, so `access_token`, `access-token`, `accessToken` and `access%5Ftoken` are one name.
    let name = name.replace("%5f", "").replace("%2d", "").replace(['-', '_'], "");
    NAMES.contains(&name.as_str()) || ENDS.iter().any(|end| name.ends_with(end))
}

/// Why a folder must not be given to a run, and what of it no run may read either.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    /// In words for the owner; never the secret.
    pub why: String,
    /// What kind of reason it is, so a caller can say what to do without reading the words (which may hold a setting's
    /// name from the file).
    pub kind: Withheld,
    /// The git folders (and a `.git` file and the folder it points to) that hold or lead to the login: denied to reads
    /// under `reads: open`, where a withheld folder is otherwise still readable (#88 mcr-2).
    pub deny: Vec<PathBuf>,
}

/// The kind of reason a folder is held back for ([`Login::kind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withheld {
    /// A setting holds a login.
    Login,
    /// The config takes settings from another file.
    Include,
    /// The config cannot be read, is too large, or git rejects it.
    Unjudgeable,
    /// The config is a link or not a plain file.
    NotPlain,
    /// git took too long on it.
    Busy,
    /// git could not be run.
    NoGit,
    /// The folder is too large to look through.
    TooLarge,
}

/// How many entries and how long [`clone_login`] looks through a folder for repositories.
const LOGIN_SCAN_LIMIT: usize = 200_000;
const LOGIN_SCAN_TIME: Duration = Duration::from_secs(5);

/// Why the folder `dir` (a clone, or a folder holding clones, at any depth) must not be read by a run, or `None`: a
/// repository there has a `.git/config` that holds a login ([`credential_in_config`]), or one that cannot be judged (over
/// [`CONFIG_LIMIT`], unreadable, a folder too large to look through) and is treated as holding one. A `.git` that is a
/// file (a worktree or submodule) is followed to the folder it names and that folder's `commondir`. `None` when there is
/// no repository, or its config is plainly not a file (a link is never followed; the config's own safety is
/// [`config_file_problem`]'s).
pub fn clone_login(dir: &Path) -> Option<Login> {
    clone_login_within(dir, LOGIN_SCAN_LIMIT, LOGIN_SCAN_TIME, LOGIN_LOOK_TIME)
}

/// How long the git reads of one folder's configs may take together (only configs that need git are read by it, so
/// plain clones cost none of it); past it, the folder counts as too large to check.
const LOGIN_LOOK_TIME: Duration = Duration::from_secs(30);

fn clone_login_within(dir: &Path, limit: usize, budget: Duration, looks: Duration) -> Option<Login> {
    // The clock starts at the first repository judged, after the walk that finds them (which has its own time).
    let mut deadline: Option<Instant> = None;
    clone_login_until(dir, limit, budget, &mut || Instant::now() > *deadline.get_or_insert_with(|| Instant::now() + looks))
}

/// [`clone_login_within`] with the end of the git reads' budget asked of `expired` before each repository.
fn clone_login_until(dir: &Path, limit: usize, budget: Duration, expired: &mut dyn FnMut() -> bool) -> Option<Login> {
    let found = match crate::confinement::git_dirs_under_skipping(dir, limit, budget) {
        Ok((found, _)) => found,
        Err(_) => {
            let deny = vec![hangar_core::paths::real(dir)];
            let why = "it is too large to check its repositories for a login, so runs may not read it (a folder the automation grants inside it stays readable)";
            return Some(Login { why: why.into(), kind: Withheld::TooLarge, deny });
        }
    };
    let mut login: Option<Login> = None;
    // A config git must read costs a process, so those reads share a budget: past it, the folder is too large.
    for entry in found {
        if expired() {
            let mut deny = vec![hangar_core::paths::real(dir)];
            // A login found already is still the reason to show (the folder is denied whole as well); any other finding
            // is not what the owner must do next, as the rest was never judged.
            if let Some(mut l) = login {
                l.deny.append(&mut deny);
                if l.kind == Withheld::Login {
                    return Some(l);
                }
                deny = l.deny;
            }
            let why = "it is too large to check its repositories for a login, so runs may not read it (a folder the automation grants inside it stays readable)";
            return Some(Login { why: why.into(), kind: Withheld::TooLarge, deny });
        }
        let Some((why, kind, deny)) = entry_login(&entry) else { continue };
        merge(&mut login, why, kind, deny);
    }
    login
}

/// The owner's words for what [`credential_in_config`] said of the config file `file` (`config`, `config.worktree`);
/// a setting's name comes from the file, so it is cut short and kept to plain characters.
fn reason(key: &str, file: &str) -> String {
    match key {
        "include.path" => format!("its .git/{file} takes settings from another file (`include.path`), which Hangar does not judge"),
        "<unreadable>" => format!("its .git/{file} cannot be read by git, so it cannot be checked for a login"),
        "<address>" => format!("its .git/{file} holds an address with a login"),
        "<no git>" => format!("git could not be run to check its .git/{file} for a login"),
        "<timeout>" => format!("git took too long to read its .git/{file}, so it could not be checked for a login"),
        _ => format!("its .git/{file} holds a login in `{}`", tidy(key, NAME_SHOWN)),
    }
}

/// Add one repository's finding to a folder's: every path is denied, and of several reasons a login is the one shown,
/// as it is the one the owner must act on.
fn merge(login: &mut Option<Login>, why: String, kind: Withheld, deny: Vec<PathBuf>) {
    match login {
        None => *login = Some(Login { why, kind, deny }),
        Some(l) => {
            if kind == Withheld::Login && l.kind != Withheld::Login {
                (l.why, l.kind) = (why, kind);
            }
            l.deny.extend(deny);
        }
    }
}

/// The kind of what [`credential_in_config`] said.
fn kind_of(key: &str) -> Withheld {
    match key {
        "include.path" => Withheld::Include,
        "<unreadable>" => Withheld::Unjudgeable,
        "<timeout>" => Withheld::Busy,
        "<no git>" => Withheld::NoGit,
        _ => Withheld::Login,
    }
}

/// The text of a small regular file (a pointer such as `commondir`), or `None`: never a link, a pipe or more than 4 KiB.
fn small_file(path: &Path) -> Option<String> {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(4096).read_to_end(&mut bytes)).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The login a repository entry (`.git` folder or `.git` pointer file, or a bare folder) holds, with the paths to deny.
fn entry_login(entry: &Path) -> Option<(String, Withheld, Vec<PathBuf>)> {
    let meta = std::fs::symlink_metadata(entry).ok()?;
    let mut homes = vec![];
    if meta.is_dir() {
        homes.push(entry.to_path_buf());
    } else if meta.is_file() {
        // `gitdir: <path>`, relative to the folder the file is in; and a linked worktree's `commondir`.
        let mut bytes = Vec::new();
        std::fs::File::open(entry).and_then(|f| f.take(4096).read_to_end(&mut bytes)).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
        let target = entry.parent()?.join(target);
        if std::fs::symlink_metadata(&target).is_ok_and(|m| m.is_dir()) {
            if let Some(common) = small_file(&target.join("commondir")).and_then(|t| t.lines().next().map(|l| target.join(l.trim()))) {
                homes.push(common);
            }
            homes.push(target);
        }
    }
    let mut found: Option<(String, Withheld)> = None;
    // `config.worktree` is read by git too when the repository uses worktree settings.
    for config in homes.iter().flat_map(|h| [h.join("config"), h.join("config.worktree")]) {
        let file = config.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let Ok(meta) = std::fs::symlink_metadata(&config) else { continue };
        let why = if !meta.is_file() {
            // git follows a link or reads a pipe; this look does not, so it cannot judge one.
            Some((format!("its .git/{file} is not a plain file, so it cannot be checked for a login"), Withheld::NotPlain))
        } else {
            let mut bytes = Vec::new();
            match std::fs::File::open(&config).and_then(|f| f.take(CONFIG_LIMIT + 1).read_to_end(&mut bytes)) {
                Err(_) => Some((format!("its .git/{file} cannot be read, so it cannot be checked for a login"), Withheld::Unjudgeable)),
                Ok(_) if bytes.len() as u64 > CONFIG_LIMIT => Some((
                    format!("its .git/{file} is larger than a plain config, so it cannot be checked for a login"),
                    Withheld::Unjudgeable,
                )),
                Ok(_) => credential_in_config(&bytes).map(|key| (reason(&key, &file), kind_of(&key))),
            }
        };
        if why.is_some() {
            found = why;
            break;
        }
    }
    let (why, kind) = found?;
    let mut deny = vec![entry.to_path_buf()];
    for home in homes {
        if !deny.contains(&home) {
            deny.push(home);
        }
    }
    Some((why, kind, deny))
}

/// Why the git folder `git` is not safe to run git against (the knowledge pull's question), or `None`: it must be a
/// plain folder holding none of [`REDIRECTING_ENTRIES`] (git would read configuration from elsewhere), and its config
/// must hold plain settings only ([`config_file_problem`]).
pub fn folder_problem(git: &Path) -> Option<String> {
    if !std::fs::symlink_metadata(git).is_ok_and(|m| m.is_dir()) {
        return Some("is not in a plain .git folder".into());
    }
    for name in REDIRECTING_ENTRIES {
        if std::fs::symlink_metadata(git.join(name)).is_ok() {
            return Some(format!("has a {name} file, so git would read configuration from elsewhere"));
        }
    }
    config_file_problem(&git.join("config"))
}

/// What is still unsafe in the git folder `git` after the end-of-run settle (Verify safety's question): `None` when
/// nothing is there (it was set aside whole) or it is plainly safe ([`plainly_safe`]).
pub fn left_unsafe(git: &Path) -> Option<String> {
    if std::fs::symlink_metadata(git).is_err() {
        return None;
    }
    plainly_safe(git, crate::links::SCAN_LIMIT, crate::links::SCAN_TIME).err()
}

/// What a name must not be anywhere inside a git folder, whatever its case: each makes git read configuration or a
/// repository from somewhere else.
const REDIRECTING_ANYWHERE: &[&str] = &["commondir", "config.worktree", "config.worktree.lock", "gitdir"];

/// What a git folder Hangar set aside is called from now on: `<name>.hangar-quarantined-<run id>`, next to where it was.
pub const SET_ASIDE_MARK: &str = ".hangar-quarantined-";

/// A path inside a git folder as it is shown: it is the agent's own text ([`tidy`]).
fn shown(path: &Path) -> String {
    tidy(&path.to_string_lossy(), NAME_SHOWN)
}

fn where_in(rel: &Path) -> String {
    if rel.as_os_str().is_empty() { "the git folder".to_string() } else { shown(rel) }
}

/// Why `git`, a git folder, is not plainly safe, or `Ok` when it is (the check is described in the module's text).
/// `Err` also when it could not be looked at all: a folder that cannot be proven safe is not safe.
pub fn plainly_safe(git: &Path, limit: usize, budget: Duration) -> Result<(), String> {
    match Dir::open_root(git) {
        Ok(dir) => plainly_safe_in(&dir, limit, budget),
        Err(e) => Err(not_a_folder(&e)),
    }
}

fn not_a_folder(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(code) if code == rustix::io::Errno::NOTDIR.raw_os_error() || code == rustix::io::Errno::LOOP.raw_os_error() => {
            "is a link or a file, not a real folder".to_string()
        }
        _ => format!("could not be opened to be checked: {e}"),
    }
}

/// [`plainly_safe`] over an open folder.
fn plainly_safe_in(git: &Dir, limit: usize, budget: Duration) -> Result<(), String> {
    let started = Instant::now();
    let mut seen = 0usize;
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let dir = git.descend(&rel).map_err(|e| format!("{} could not be opened to be checked: {e}", where_in(&rel)))?;
        let entries = dir.entries().map_err(|e| format!("{} could not be listed to be checked: {e}", where_in(&rel)))?;
        let top = rel.as_os_str().is_empty();
        let lower_rel = rel.to_string_lossy().to_lowercase();
        let in_hooks = lower_rel == "hooks";
        let names: Vec<String> = entries.iter().map(|e| e.name.to_string_lossy().to_lowercase()).collect();
        // A folder shaped like a git folder (`HEAD`, `objects`, `refs`) inside one: a `.git` file elsewhere may point at it.
        if !top && ["head", "objects", "refs"].iter().all(|n| names.iter().any(|m| m == n)) {
            return Err(format!("holds another git folder inside it, at {}", shown(&rel)));
        }
        for (e, lower) in entries.iter().zip(&names) {
            seen += 1;
            if seen > limit {
                return Err(format!("is larger than the {limit} entries Hangar checks: it could not be proven safe"));
            }
            if started.elapsed() > budget {
                return Err("took too long to check: it could not be proven safe".to_string());
            }
            let shown = shown(&rel.join(&e.name));
            match e.kind {
                Kind::Symlink => return Err(format!("holds a link inside it: {shown}")),
                Kind::Other => return Err(format!("holds something that is neither a file nor a folder: {shown}")),
                Kind::File | Kind::Dir => {}
            }
            if REDIRECTING_ANYWHERE.contains(&lower.as_str()) {
                return Err(format!("holds {shown}, which makes git read configuration or a repository from elsewhere"));
            }
            if let Some(why) = redirects_objects_or_history(&lower_rel, lower) {
                return Err(format!("holds {shown}, which {why}"));
            }
            if in_hooks && !e.name.to_string_lossy().ends_with(".sample") {
                return Err(format!("holds the hook {shown}"));
            }
            if top && lower == "hooks" && e.kind != Kind::Dir {
                return Err("has a hooks that is not a folder".to_string());
            }
            if top && lower == "packed-refs" {
                packed_refs_problem(&dir, &e.name, e.kind)?;
            }
            if top && lower == "config" {
                if e.kind != Kind::File {
                    return Err("has a config that is not a plain file".to_string());
                }
                let bytes = read_plain(&dir, &e.name)
                    .ok_or_else(|| "has a config that cannot be read or is larger than a plain config".to_string())?;
                if let Some(why) = config_problem(&bytes) {
                    return Err(format!("has a config that {why}"));
                }
            }
            if e.kind == Kind::Dir {
                stack.push(rel.join(&e.name));
            }
        }
    }
    Ok(())
}

/// Whether the entry `name` (lower-cased) of the folder `rel` (lower-cased, relative to the git folder) makes git read
/// objects from another place or show another history: `objects/info/alternates` and `objects/info/http-alternates`
/// (a path or address of another object store), `info/grafts` and anything in `refs/replace`. Nothing a repository
/// made by `git init` or `git clone` has (#88 review, whole6-5).
fn redirects_objects_or_history(rel: &str, name: &str) -> Option<&'static str> {
    match (rel, name) {
        ("objects/info", "alternates" | "http-alternates") => Some("makes git read objects from another place"),
        ("info", "grafts") => Some("makes git show another history"),
        ("refs/replace", _) | ("refs", "replace") => Some("makes git show other objects in place of the real ones"),
        _ => None,
    }
}

/// The most of a `packed-refs` Hangar reads: a larger one cannot be proven free of replace refs.
pub const PACKED_REFS_LIMIT: u64 = 64 << 20;
const REPLACE_PREFIX: &[u8] = b"refs/replace/";

/// Whether the text `line` names a replace ref (any case, as a disk that ignores case reads it).
pub fn names_a_replace_ref(line: &[u8]) -> bool {
    line.windows(REPLACE_PREFIX.len()).any(|w| w.eq_ignore_ascii_case(REPLACE_PREFIX))
}

/// `Err` when the top-level `packed-refs` `name` of a git folder is not a plain file Hangar can read through, or holds a
/// replace ref: git reads those from the packed file as well as from `refs/replace/` (#88 review, r7-4).
fn packed_refs_problem(dir: &Dir, name: &OsStr, kind: Kind) -> Result<(), String> {
    use std::io::BufRead as _;
    if kind != Kind::File {
        return Err("has a packed-refs that is not a plain file".to_string());
    }
    let file = dir.open_file(name).map_err(|_| "has a packed-refs that cannot be read".to_string())?;
    let mut reader = std::io::BufReader::new(file.take(PACKED_REFS_LIMIT + 1));
    let (mut line, mut seen) = (Vec::new(), 0u64);
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return Ok(()),
            Ok(n) => seen += n as u64,
            Err(_) => return Err("has a packed-refs that cannot be read".to_string()),
        }
        if seen > PACKED_REFS_LIMIT {
            return Err("has a packed-refs larger than Hangar checks: it could not be proven safe".to_string());
        }
        if names_a_replace_ref(&line) {
            return Err("has a packed-refs that makes git show other objects in place of the real ones (a replace ref)".to_string());
        }
    }
}

/// Up to [`CONFIG_LIMIT`] bytes of the regular file `name` in `dir`; `None` when it is not one or is longer.
pub(crate) fn read_plain(dir: &Dir, name: &OsStr) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut file = dir.open_file(name).ok()?.take(CONFIG_LIMIT + 1);
    file.read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= CONFIG_LIMIT).then_some(bytes)
}

/// A git folder identity on its disk: (device, inode, birth), birth from [`crate::tree::birth`] (0 where the file system
/// does not tell it, which leaves device and inode, the identity before #88's Linux finding). A repository replaced by
/// another at the same path is new, also where Linux gives the new one the old inode. A record written with two numbers
/// reads with birth 0 (`hangar_engine::hold`); no released build wrote three. What a
/// folder that was there before the run holds is not told by its identity but by its content ([`crate::gitsnap`]): a
/// folder moved aside, edited and moved back is the same inode and is compared by what is in it.
pub type FolderId = (u64, u64, u64);
/// The git folders of a look with their identity.
pub type GitFolders = BTreeMap<PathBuf, Option<FolderId>>;
/// The git folders a look found that were not there before, with their identity.
pub type NewFolders = Vec<(PathBuf, Option<FolderId>)>;

pub(crate) fn folder_id(path: &Path) -> Option<FolderId> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::symlink_metadata(path).ok().map(|m| (m.dev(), m.ino(), crate::tree::birth(&m)))
}

/// The identity of the folder at `path` now ([`FolderId`]); `None` when nothing is there.
pub fn folder_identity(path: &Path) -> Option<FolderId> {
    folder_id(path)
}

/// Whether `path`, a folder looked at after a run, lies inside one of the git folders Hangar set aside (`moved`, their
/// identities from [`SetAside::id`]): a set-aside folder is never edited again, so what is inside it is not settled.
/// Judged by the identity of each enclosing folder under `base` that carries [`SET_ASIDE_MARK`] in its name, never by
/// a name alone: a folder the run names so is an ordinary folder (#88 review, whole6-1).
pub fn inside_set_aside(base: &Path, path: &Path, moved: &std::collections::BTreeSet<FolderId>) -> bool {
    if moved.is_empty() {
        return false;
    }
    let Ok(rel) = path.strip_prefix(base) else { return false };
    let mut at = base.to_path_buf();
    let parts: Vec<_> = rel.components().collect();
    // The folder itself is not inside itself: only what encloses it.
    parts.iter().take(parts.len().saturating_sub(1)).any(|c| {
        at.push(c);
        c.as_os_str().to_string_lossy().contains(SET_ASIDE_MARK) && folder_id(&at).is_some_and(|id| moved.contains(&id))
    })
}

/// When the folder at `path` was made (its birth time, or its change time where the disk keeps none); `None` when that
/// cannot be told.
pub fn created_at(path: &Path) -> Option<std::time::SystemTime> {
    use std::os::unix::fs::MetadataExt as _;
    let meta = std::fs::symlink_metadata(path).ok()?;
    meta.created().ok().or_else(|| {
        let secs = u64::try_from(meta.ctime()).ok()?;
        let nanos = u32::try_from(meta.ctime_nsec()).ok()?;
        Some(std::time::UNIX_EPOCH + Duration::new(secs, nanos))
    })
}

/// A git folder Hangar did not leave alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetAside {
    /// The git folder, where it was.
    pub git: PathBuf,
    /// Why it was not plainly safe.
    pub why: String,
    /// Where it is now (renamed in its own parent), when it was set aside.
    pub moved_to: Option<PathBuf>,
    /// Its identity before the rename, for telling it from a folder made later.
    pub id: Option<FolderId>,
    /// Why it could not be set aside, when it could not (it is then still where it was).
    pub failed: Option<String>,
}

impl SetAside {
    /// In words, for the tripwire: what was done, why, and how to undo it. Every name in it is the agent's text, so the
    /// paths and the reason are cleaned and cut ([`tidy`]), and the whole is bounded ([`TEXT_SHOWN`]).
    pub fn describe(&self) -> String {
        let (git, why) = (tidy(&self.git.to_string_lossy(), NAME_SHOWN * 2), tidy(&self.why, TEXT_SHOWN / 2));
        let said = match (&self.moved_to, &self.failed) {
            (Some(to), _) => format!(
                "set aside whole because it {why}: the folder was renamed to {} and nothing inside it was changed. If you trust it, rename it back to {git} to use it again",
                tidy(&to.to_string_lossy(), NAME_SHOWN * 2),
            ),
            (None, failed) => format!(
                "not plainly safe because it {why}, and it could not be set aside ({}): it is still at {git}, so do not run git in it",
                tidy(failed.as_deref().unwrap_or("not renamed"), NAME_SHOWN),
            ),
        };
        tidy(&said, TEXT_SHOWN * 2)
    }
}

/// Give the git folder `name` in `parent` its set-aside name with one rename; `None` when none of 100 names was free.
pub(crate) fn set_aside_name(parent: &Dir, name: &OsStr, tag: &str) -> Result<PathBuf, String> {
    let tag: String = tag.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let mut last = String::new();
    for n in 0..100 {
        let mut to = name.to_os_string();
        to.push(if n == 0 { format!("{SET_ASIDE_MARK}{tag}") } else { format!("{SET_ASIDE_MARK}{tag}-{n}") });
        match parent.rename_new(name, &to) {
            Ok(()) => return Ok(PathBuf::from(to)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = "every name for it was taken".to_string(),
            Err(e) => return Err(format!("the rename failed: {e}")),
        }
    }
    Err(last)
}

/// Look at the git folder `git` (inside `dir`, a real path) and set it aside whole when it is not plainly safe; `None`
/// when it is plainly safe or is no longer there.
fn settle_one(root: &Dir, base: &Path, git: &Path, tag: &str, limit: usize, budget: Duration) -> Option<SetAside> {
    let mut out = SetAside { git: git.to_path_buf(), id: folder_id(git), ..SetAside::default() };
    let (Ok(rel), Some(name)) = (git.strip_prefix(base), git.file_name()) else {
        out.why = "is not inside the folder that was looked through".to_string();
        out.failed = Some("not renamed".to_string());
        return Some(out);
    };
    let parent_rel = rel.parent().unwrap_or(Path::new(""));
    let parent = match root.descend(parent_rel) {
        Ok(p) => p,
        // Gone since the look: nothing there.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            out.why = format!("could not be reached to be checked ({e})");
            out.failed = Some("its folder could not be opened".to_string());
            return Some(out);
        }
    };
    let verdict = match parent.stat(name) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => Err(format!("could not be looked at: {e}")),
        Ok((Kind::Dir, _)) => match parent.sub(name) {
            Ok(dir) => plainly_safe_in(&dir, limit, budget),
            Err(e) => Err(not_a_folder(&e)),
        },
        Ok((Kind::Symlink, _)) => Err("is a link, not a real folder".to_string()),
        Ok(_) => Err("is a file, not a real folder".to_string()),
    };
    let Err(why) = verdict else { return None };
    out.why = why;
    match set_aside_name(&parent, name, tag) {
        Ok(to) => out.moved_to = Some(git.with_file_name(to)),
        Err(e) => out.failed = Some(e),
    }
    Some(out)
}

/// Set aside whole every folder of `folders` (git folders found under `dir`) that is not plainly safe, naming each
/// `<name>.hangar-quarantined-<tag>`; the ones left alone are not returned. Never follows a link.
pub fn settle_folders(dir: &Path, folders: &[PathBuf], tag: &str, limit: usize, budget: Duration) -> Vec<SetAside> {
    let base = hangar_core::paths::real(dir);
    let root = match Dir::open_root(dir) {
        Ok(r) => r,
        Err(e) => {
            return folders
                .iter()
                .map(|g| SetAside {
                    git: g.clone(),
                    why: format!("could not be checked ({e})"),
                    failed: Some("the folder holding it could not be opened".to_string()),
                    ..SetAside::default()
                })
                .collect();
        }
    };
    folders.iter().filter_map(|g| settle_one(&root, &base, g, tag, limit, budget)).collect()
}

/// The git folders under `dir` with their identity ([`crate::confinement::git_dirs_under`]).
pub fn git_folders(dir: &Path, limit: usize, budget: Duration) -> Result<BTreeMap<PathBuf, Option<FolderId>>, Stop> {
    let found = crate::confinement::git_dirs_under(dir, limit, budget)?;
    Ok(found.into_iter().map(|p| (p.clone(), folder_id(&p))).collect())
}

/// [`git_folders`] for the look before a run over a folder the owner made: a folder that cannot be read is skipped and
/// returned (it is no reason to refuse the run, and the look after the run covers it, [`new_git_folders_skipping`]).
pub fn git_folders_skipping(dir: &Path, limit: usize, budget: Duration) -> Result<(GitFolders, Vec<PathBuf>), Stop> {
    let (found, skipped) = crate::confinement::git_dirs_under_skipping(dir, limit, budget)?;
    Ok((found.into_iter().map(|p| (p.clone(), folder_id(&p))).collect(), skipped))
}

/// Set aside whole every git folder under `dir` that was not there before the run (`before`, from [`git_folders`]) and
/// is not plainly safe. `Err` when `dir` could not be looked through now. Only folders where something was done or
/// failed are returned.
pub fn settle_new(
    dir: &Path,
    before: &BTreeMap<PathBuf, Option<FolderId>>,
    tag: &str,
    limit: usize,
    budget: Duration,
) -> Result<Vec<SetAside>, Stop> {
    let new: Vec<PathBuf> = new_git_folders(dir, before, limit, budget)?.into_iter().map(|(p, _)| p).collect();
    Ok(settle_folders(dir, &new, tag, limit, budget))
}

/// The git folders under `dir` now that were not there before the run (`before`, from [`git_folders`]; a different
/// folder at the same path counts as new), with their identity. `Err` when `dir` could not be looked through now.
pub fn new_git_folders(
    dir: &Path,
    before: &BTreeMap<PathBuf, Option<FolderId>>,
    limit: usize,
    budget: Duration,
) -> Result<Vec<(PathBuf, Option<FolderId>)>, Stop> {
    let now = git_folders(dir, limit, budget)?;
    Ok(now.into_iter().filter(|(p, id)| before.get(p) != Some(id) || id.is_none()).collect())
}

/// [`new_git_folders`] that goes on past a folder it cannot read and returns it: the git folders found, and the folders
/// that are still unreadable, which the caller must say were not looked through. A git folder under one that could not
/// be read before the run is new here, whoever made it, so it is judged like any other (#88 review, executors6-1).
pub fn new_git_folders_skipping(
    dir: &Path,
    before: &BTreeMap<PathBuf, Option<FolderId>>,
    limit: usize,
    budget: Duration,
) -> Result<(NewFolders, Vec<PathBuf>), Stop> {
    let (now, skipped) = git_folders_skipping(dir, limit, budget)?;
    Ok((now.into_iter().filter(|(p, id)| before.get(p) != Some(id) || id.is_none()).collect(), skipped))
}

#[cfg(test)]
mod tests {
    /// #88 low: git's version is read from what it prints, and one older than 2.32 is named and refused.
    #[test]
    fn a_git_older_than_2_32_is_named_and_refused() {
        use super::{MIN_GIT, git_too_old, git_version, parse_git_version};
        assert_eq!(parse_git_version("git version 2.39.5 (Apple Git-154)\n"), Some((2, 39)));
        assert_eq!(parse_git_version("git version 2.45.2.windows.1"), Some((2, 45)));
        assert_eq!(parse_git_version("git version 2.31.1"), Some((2, 31)));
        assert_eq!(parse_git_version("git version 3.0"), Some((3, 0)));
        for odd in ["", "hub version 2.14", "git version x.y", "git version 2"] {
            assert_eq!(parse_git_version(odd), None, "{odd}");
        }
        let why = git_too_old(&Ok((2, 31))).expect("refused");
        assert!(why.contains("git 2.31 is older than 2.32") && why.contains("update git"), "{why}");
        assert!(git_too_old(&Ok((1, 99))).is_some());
        assert_eq!(git_too_old(&Ok(MIN_GIT)), None);
        assert_eq!(git_too_old(&Ok((2, 45))), None);
        assert_eq!(git_too_old(&Ok((3, 0))), None);
        // #88 review: a version that could not be read (a timeout, an odd answer) never lets it run.
        let why = git_too_old(&Err("git did not finish".into())).expect("refused");
        assert!(why.contains("could not tell whether git is 2.32 or newer (git did not finish)"), "{why}");
        // What git answered: a version, or the reason it is not known.
        use super::{version_of, version_remembered};
        assert_eq!(version_of(Ok(b"git version 2.45.1\n".to_vec())), Ok((2, 45)));
        assert_eq!(version_of(Err("git could not start".into())), Err("git could not start".into()));
        assert_eq!(version_of(Ok(b"hello\n".to_vec())), Err("git printed `hello` for its version".into()));
        // How long an answer lasts: a version a minute, a quick failure 5 s, a git that did not finish not at all.
        let asks = std::cell::Cell::new(0);
        let ask = |answer: Result<(u32, u32), String>| {
            let asks = &asks;
            move || {
                asks.set(asks.get() + 1);
                answer
            }
        };
        let t0 = std::time::Instant::now();
        let s = std::time::Duration::from_secs;
        let last = std::sync::Mutex::new(None);
        assert_eq!(version_remembered(&last, t0, ask(Err("git did not finish".into()))), Err("git did not finish".into()));
        assert_eq!(version_remembered(&last, t0, ask(Err("git could not start".into()))), Err("git could not start".into()));
        assert_eq!(asks.get(), 2, "a git that did not finish is asked again at once");
        assert_eq!(version_remembered(&last, t0 + s(4), ask(Ok((2, 45)))), Err("git could not start".into()), "a quick failure lasts 5 s");
        assert_eq!(asks.get(), 2);
        assert_eq!(version_remembered(&last, t0 + s(5), ask(Ok((2, 45)))), Ok((2, 45)), "then it is asked again");
        assert_eq!(version_remembered(&last, t0 + s(64), ask(Err("x".into()))), Ok((2, 45)), "a version lasts a minute");
        assert_eq!(asks.get(), 3);
        assert_eq!(version_remembered(&last, t0 + s(65), ask(Ok((2, 46)))), Ok((2, 46)));
        assert_eq!(asks.get(), 4);
        // The repository's own checks need a recent git, so this machine's reads as one.
        assert!(git_version().is_ok_and(|v| v >= MIN_GIT), "{:?}", git_version());
    }

    use super::*;

    /// [`clone_login`]'s reason only.
    fn clone_credential(dir: &Path) -> Option<String> {
        clone_login(dir).map(|l| l.why)
    }

    const T: std::time::Duration = std::time::Duration::from_secs(10);

    fn real(p: &Path) -> PathBuf {
        hangar_core::paths::real(p)
    }

    /// A git folder shaped like one, with a config.
    fn repo(at: &Path, config: impl AsRef<[u8]>) -> PathBuf {
        let git = at.join(".git");
        for d in ["hooks", "objects", "refs"] {
            std::fs::create_dir_all(git.join(d)).expect("mkdir");
        }
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").expect("w");
        std::fs::write(git.join("config"), config).expect("w");
        git
    }

    #[test]
    fn a_call_with_tools_gets_a_template_folder_without_hooks_unless_the_run_names_one() {
        let mut env = BTreeMap::new();
        no_templates(&mut env, true);
        assert!(env.is_empty(), "a call with no tools runs no git");
        no_templates(&mut env, false);
        assert_eq!(env.get(TEMPLATE_ENV).map(String::as_str), Some(NO_TEMPLATES));
        let mut own = BTreeMap::from([(TEMPLATE_ENV.to_string(), "/mine".to_string())]);
        no_templates(&mut own, false);
        assert_eq!(own[TEMPLATE_ENV], "/mine");
    }

    /// #88 R07-F002: a login in a remote address is found in any spelling of the key, and a plain address is not one.
    #[test]
    fn a_login_in_a_remote_address_is_found_and_a_plain_address_is_not() {
        for line in [
            "url = https://ghp_x@github.com/o/r",
            "url = https://user:pw@example.org/o/r.git",
            "\tURL = \"https://ghp_tok@example.org/r\"",
            "pushurl = ftp://u:p@h/r",
            "url = https://example.org/r?access_token=abc",
            "extraheader = AUTHORIZATION: bearer abc",
            "extraheader = X-Other: 1",
        ] {
            let text = format!("[remote \"origin\"]\n\t{line}\n");
            assert!(credential_in_config(text.as_bytes()).is_some(), "{line}");
        }
        for line in [
            "url = git@github.com:o/r.git",
            "url = ssh://git@github.com/o/r",
            "url = https://github.com/o/r",
            "url = https://example.org/author/r?ref=main",
            "url = /srv/git/r",
            "fetch = +refs/heads/*:refs/remotes/origin/*",
        ] {
            let text = format!("[remote \"origin\"]\n\t{line}\n");
            assert_eq!(credential_in_config(text.as_bytes()), None, "{line}");
        }
        assert_eq!(credential_in_config(b"[remote \"o\"]\nurl = https://ghp_t@h/r\n").as_deref(), Some("url"));
        assert_eq!(credential_in_config(b"[remote \"o\"]\nurl = \"https://ghp_t@h/r\"\n").as_deref(), Some("url"), "read by git");
    }

    #[test]
    fn a_clone_with_a_login_says_so_without_the_value_and_other_folders_say_nothing() {
        let d = tempfile::tempdir().expect("tempdir");
        let clone = d.path().join("c");
        repo(&clone, "[remote \"origin\"]\n\turl = https://ghp_SECRETTOKEN@github.com/o/r\n");
        let said = clone_credential(&clone).expect("a login");
        assert!(said.contains("url") && !said.contains("SECRETTOKEN"), "{said}");
        let plain = d.path().join("p");
        repo(&plain, "[remote \"origin\"]\n\turl = https://github.com/o/r\n");
        assert_eq!(clone_credential(&plain), None);
        assert_eq!(clone_credential(&d.path().join("missing")), None, "not a clone");
        assert!(clone_credential(d.path()).is_some(), "a folder holding a clone with a login is withheld too");
        let empty = d.path().join("e");
        std::fs::create_dir_all(&empty).expect("mkdir");
        assert_eq!(clone_credential(&empty), None, "a folder with no repository");
        // A config that is a link is not followed, and git would follow it: it cannot be judged, so it is withheld.
        let linked = d.path().join("l");
        std::fs::create_dir_all(linked.join(".git")).expect("mkdir");
        std::os::unix::fs::symlink(clone.join(".git/config"), linked.join(".git/config")).expect("symlink");
        assert!(clone_credential(&linked).is_some_and(|w| w.contains("not a plain file")));
        // A pointer a worktree reads (`commondir`) is read only when it is a small plain file: a pipe is never opened.
        let pointer = d.path().join("ptr");
        let target = d.path().join("ptr-git");
        std::fs::create_dir_all(&pointer).expect("mkdir");
        std::fs::create_dir_all(&target).expect("mkdir");
        std::fs::write(pointer.join(".git"), format!("gitdir: {}\n", target.display())).expect("pointer");
        assert!(std::process::Command::new("mkfifo").arg(target.join("commondir")).status().expect("mkfifo").success());
        assert_eq!(clone_credential(&pointer), None, "the pipe is not read");
    }

    /// #88 review of 7380474: the text look never panics, is linear, matches secret query names whole, sees through a
    /// header's escapes, and a config git rejects or a header-only login are withheld end to end with their reasons.
    #[test]
    fn the_text_look_is_safe_linear_and_exact_and_reasons_are_named() {
        // Non-ASCII right before a scheme, and a byte that is not UTF-8.
        assert_eq!(credential_in_config("[core]\n# note \u{201c}https://github.com/o/r\n".as_bytes()), None);
        assert_eq!(credential_in_config(b"[core]\n# \xffhttps://h/r\n"), None);
        assert!(address_in_text("\u{201c}https://ghp_tok@h/r"));
        // Many addresses with no space between them: each is read up to the next.
        let many = format!("[core]\n# {}\n", "a://".repeat(200_000));
        assert_eq!(credential_in_config(many.as_bytes()), None);
        assert!(address_in_text(&format!("{}https://ghp_tok@h/", "a://".repeat(200_000))));
        // Query names are matched whole, with `-` as `_` and an encoded `_`; a `?` in the fragment is no query.
        for plain in [
            "?monkey=1",
            "?tokenizer=1",
            "?oauth=1",
            "?x=credentials",
            "?ref=main&page=2",
            "?sort_key=name",
            "?public_key=x",
            "#frag?token=x",
        ] {
            assert!(!address_holds_a_login(&format!("https://git.example.com/o/r{plain}")), "{plain}");
        }
        for secret in [
            "?access_token=a",
            "?key=abcd",
            "?sig=x",
            "?github_token=t",
            "?a=1&private_token=t",
            "?api_key=k;x=1",
            "?X-Amz-Signature=a&X-Amz-Credential=b",
            "?x-api-key=k",
            "?access%5Ftoken=t",
            "?Authorization=b",
            "?accessToken=t",
            "?authtoken=t",
            "?auth=t",
            "?clientSecret=s",
            "?pat=p",
            "?csrftoken=c",
        ] {
            assert!(address_holds_a_login(&format!("https://example.org/o/r{secret}")), "{secret}");
        }
        // Any user on an address other than ssh, git or file is a login (a token cannot be told from a user name).
        assert!(!address_holds_a_login("ssh://git@h/r"));
        for login in [
            "https://alice@bitbucket.org/team/r.git",
            "https://org@dev.azure.com/org/p/_git/r",
            "https://ghp_x@github.com/o/r",
            "https://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrst@dev.azure.com/o/p/_git/r",
        ] {
            assert!(address_holds_a_login(login), "{login}");
        }
        // Settings named for a secret, and any value that is an address with a login, whatever its key.
        for text in [
            "[sendemail]\n\tsmtpPass = hunter2\n",
            "[github]\n\ttoken = ghp_x\n",
            "[branch \"main\"]\n\tpushRemote = \"https:/\"/ghp_tok@h/\n",
        ] {
            assert!(credential_in_config(text.as_bytes()).is_some(), "{text}");
        }
        // Ordinary configs never start git: ssh remotes, a branch named like a key, a plain web remote.
        let never = |_: &[u8]| -> Result<Vec<Setting>, String> { panic!("git is not needed") };
        for text in [
            "[remote \"o\"]\n\turl = ssh://git@h/o/r.git\n",
            "[branch \"fix-helper\"]\n\tremote = o\n\tmerge = refs/heads/fix-helper\n",
            "[remote \"o\"]\n\turl = https://github.com/o/r.git\n[core]\n\tbare = false\n",
        ] {
            assert_eq!(judge_config(text.as_bytes(), never), None, "{text}");
        }
        // A user on such an address is withheld, whatever it looks like.
        for text in [
            "[remote \"o\"]\n\turl = https://alice@bitbucket.org/team/r.git\n",
            "[remote \"o\"]\n\turl = https://ContosoEngineering2024@dev.azure.com/c/p/_git/r\n",
        ] {
            assert!(credential_in_config(text.as_bytes()).is_some(), "{text}");
        }
        // Anything else is read by git: a byte-order mark, a bracket inside a quoted name, a space in a value.
        for text in [
            "\u{feff}[include]\n\tpath = /x\n",
            "\u{feff}[http] extraheader = Authorization: x\n",
            "[http \"a]b\"] extraheader = X\n",
            "[remote \"o\"]\n\turl = https://user: pw@host/x\n",
        ] {
            assert!(!plain_shape(text), "{text}");
            assert!(credential_in_config(text.as_bytes()).is_some(), "{text}");
        }
        // A second address in a value does not end the first one's query for git: the value is read by git.
        let two = "[remote \"origin\"]\n\turl = https://host/repo?next=ftp://z&token=abc\n";
        assert!(!plain_shape(two) && credential_in_config(two.as_bytes()).is_some());
        // The settings tools write are plain and need no git.
        for text in [
            "[maintenance]\n\tauto = false\n\tstrategy = incremental\n[remote \"origin\"]\n\tgh-resolved = base\n",
            "[lfs]\n\trepositoryformatversion = 0\n[lfs \"https://h/r.git/info/lfs\"]\n\taccess = basic\n",
            "[remote \"o\"]\n\turl = git@github.com:o/r.git\n\tpushurl = ssh://git@[::1]/r\n",
        ] {
            assert_eq!(judge_config(text.as_bytes(), never), None, "{text}");
        }
        // A web user never takes the fast path; a login the text look found is said whatever git did.
        assert!(!plain_shape("[remote \"o\"]\n\turl = https://alice@host/r\n"));
        assert!(address_holds_a_login("persistent-https://ghp_tok@github.com/o/r") && address_holds_a_login("ftp://alice@h/r"));
        assert!(!address_holds_a_login("git://alice@h/r") && !address_holds_a_login("file://alice@h/r"));
        let web = b"[remote \"o\"]\n\turl = https://alice@host/r\n\textraheader = x\n";
        let stalls = |_: &[u8]| -> Result<Vec<Setting>, String> { Err("git did not finish".into()) };
        assert_eq!(judge_config(web, stalls).as_deref(), Some("<address>"));
        // The scheme is the one right before `://`, so text before an ssh address does not make it a login.
        assert!(!address_holds_a_login("!git fetch ssh://git@host/o/r") && address_holds_a_login("see https://alice@h/r"));
        // Of several repositories a login is the reason shown, whichever came first; every path is denied.
        for order in [[Withheld::Include, Withheld::Login], [Withheld::Login, Withheld::Include]] {
            let mut merged = None;
            for (n, kind) in order.into_iter().enumerate() {
                merge(&mut merged, format!("{kind:?}"), kind, vec![PathBuf::from(format!("/r{n}"))]);
            }
            let merged = merged.expect("merged");
            assert_eq!((merged.kind, merged.why.as_str(), merged.deny.len()), (Withheld::Login, "Login", 2), "{order:?}");
        }
        // Past the budget, a login already found is kept; any other finding gives way to "too large".
        let dd = tempfile::tempdir().expect("tempdir");
        for (first, kind) in
            [("[remote \"o\"]\n\turl = https://alice@h/r\n", Withheld::Login), ("[include]\n\tpath = x\n", Withheld::TooLarge)]
        {
            let folder = dd.path().join(format!("{kind:?}"));
            repo(&folder.join("a"), first);
            repo(&folder.join("b"), "[core]\n");
            let mut asked = 0;
            let got = clone_login_until(&folder, LOGIN_SCAN_LIMIT, LOGIN_SCAN_TIME, &mut || {
                asked += 1;
                asked > 1
            })
            .expect("withheld");
            assert_eq!(got.kind, kind);
            assert!(got.deny.contains(&real(&folder)) && got.deny.len() > 1, "{got:?}");
        }
        // Every address in a value is judged, and the compound ssh schemes are ssh.
        let two = Setting { key: "remote.o.url".into(), value: Some("ssh://git@h/r https://ghp_tok@h2/".into()) };
        assert_eq!(setting_login(&two).as_deref(), Some("url"));
        assert!(ssh_user("ssh+git://git@h/r") && !address_holds_a_login("ssh+git://git@h/r"));
        // Each status has its kind.
        for (key, kind) in [
            ("include.path", Withheld::Include),
            ("<unreadable>", Withheld::Unjudgeable),
            ("<timeout>", Withheld::Busy),
            ("<no git>", Withheld::NoGit),
            ("<address>", Withheld::Login),
            ("url", Withheld::Login),
        ] {
            assert_eq!(kind_of(key), kind, "{key}");
        }
        // An e-mail address is a plain value; a stuck git is told as such.
        assert_eq!(judge_config(b"[user]\n\temail = me@example.com\n", never), None);
        let stuck = |_: &[u8]| -> Result<Vec<Setting>, String> { Err("git did not finish".into()) };
        assert!(
            reason(judge_config(b"[http]\n\textraheader = A: b\n", stuck).as_deref().unwrap_or_default(), "config").contains("too long")
        );
        assert!(value_runs_a_program("::x").is_some());
        // A transport helper is a value that starts with its name; an IPv6 address is not one.
        assert!(value_runs_a_program("ext::sh -c x").is_some() && value_runs_a_program("fd::3").is_some());
        assert!(value_runs_a_program("https://[fd00::1]/x.git").is_none() && value_runs_a_program("git@[::1]:r").is_none());
        // A status is never taken for a setting of the same name.
        assert!(reason("unreadable", "config").contains("holds a login in `unreadable`"));
        // A program for a password prompt is not a secret.
        assert_eq!(credential_in_config(b"[core]\n\taskPass = /usr/bin/ssh-askpass\n"), None);
        // An address too long to read whole counts as holding one, wherever the window ends.
        assert!(address_in_text(&format!("# https://{}:pw@h/\n", "x".repeat(2100))));
        assert!(address_in_text(&format!("[url \"https://h/{}\"]\n", "\u{e9}".repeat(1030))));
        // A header-only section whose name git would decode.
        for text in ["[url \"ht\\tps://ghp_tok@h/\"]\n", "[remote \"https:\\//ghp_tok@h/\"]\n"] {
            assert!(credential_in_config(text.as_bytes()).is_some(), "{text}");
        }
        // A git that cannot run: a config that needs reading is withheld for it, a plain one never asks git.
        let no_git = |_: &[u8]| -> Result<Vec<Setting>, String> { Err("git could not be run: no such file".into()) };
        // git that ran on this file and did not finish is the file's doing, not the machine's.
        let stuck = |_: &[u8]| -> Result<Vec<Setting>, String> { Err("git did not finish".into()) };
        assert_eq!(judge_config(b"[http]\n\textraheader = A: b\n", stuck).as_deref(), Some("<timeout>"));
        let header = "[http]\n\textraheader = Authorization: Bearer x\n";
        assert_eq!(judge_config(header.as_bytes(), no_git).as_deref(), Some("<no git>"));
        let plain = "[remote \"origin\"]\n\turl = git@github.com:o/r.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n";
        assert_eq!(judge_config(plain.as_bytes(), |_| -> Result<Vec<Setting>, String> { panic!("git is not needed") }), None);
        let rejected = |_: &[u8]| -> Result<Vec<Setting>, String> { Err("cannot be read by git".into()) };
        assert_eq!(judge_config(header.as_bytes(), rejected).as_deref(), Some("<unreadable>"));
        assert!(!git_unavailable("cannot be read by git") && !git_unavailable("has settings from another source"));
        // End to end: the reasons.
        let d = tempfile::tempdir().expect("tempdir");
        let broken = d.path().join("broken");
        repo(&broken, "[core]\n\tx = \"unclosed\n");
        assert!(clone_login(&broken).expect("withheld").why.contains("cannot be read by git"));
        let header = d.path().join("header");
        repo(&header, "[url \"https://ghp_tok@h/\"]\n");
        let said = clone_login(&header).expect("withheld").why;
        assert!(said.contains("an address with a login") && !said.contains("tok"), "{said}");
        // A worktree config is read by git too; and a judged file is judged once until it changes.
        let wt = d.path().join("wt");
        repo(&wt, "[core]\n");
        std::fs::write(wt.join(".git/config.worktree"), "[http]\n\textraHeader = Authorization: Bearer x\n").expect("worktree config");
        assert!(clone_login(&wt).expect("withheld").why.contains("extraheader"));
        assert!(clone_login(&wt).expect("still withheld").why.contains("extraheader"), "from what was judged");
        // The git reads of one folder share a budget: past it, the folder is too large to check.
        let needs = d.path().join("needs");
        repo(&needs, "[credential]\n\thelper = osxkeychain\n");
        assert_eq!(clone_login(&needs), None, "an ordinary helper, read by git");
        // The clock starts at the first read, so a budget of nothing still judges the first repository.
        assert_eq!(clone_login_within(&needs, LOGIN_SCAN_LIMIT, LOGIN_SCAN_TIME, Duration::ZERO), None);
        // With two, the second is past a budget of nothing: the folder is too large to check, and denied whole.
        let pair = d.path().join("pair");
        repo(&pair.join("a"), "[core]\n");
        repo(&pair.join("b"), "[core]\n");
        let two = clone_login_within(&pair, LOGIN_SCAN_LIMIT, LOGIN_SCAN_TIME, Duration::ZERO).expect("past the budget");
        assert!(two.kind == Withheld::TooLarge && two.deny == [real(&pair)], "{two:?}");
        let late = clone_login_until(&needs, LOGIN_SCAN_LIMIT, LOGIN_SCAN_TIME, &mut || true).expect("past the budget");
        assert!(late.why.contains("too large") && late.deny == [real(&needs)], "{late:?}");
    }

    /// #88 mcr-4: the login may be in a section's own name, and a config that cannot be judged is not plain.
    #[test]
    fn a_login_in_a_section_name_is_found_and_an_unjudgeable_config_counts_as_one() {
        for text in [
            "[url \"https://ghp_x@github.com/\"]\n\tinsteadOf = https://github.com/\n",
            "[http \"https://u:pw@example.org/\"]\n\tsslVerify = true\n",
            "[credential \"https://ghp_tok@example.org\"]\n\tusername = x\n",
            "[URL \"https://ghp_tok@example.org/\"] insteadOf = https://example.org/\n",
            "[url \"https://ghp_a\\\"b@example.org/\"]\n",
        ] {
            assert!(credential_in_config(text.as_bytes()).is_some(), "{text}");
        }
        assert!(credential_in_config(b"[url \"https://ghp_tok@h/\"]\n").is_some(), "a header with no settings");
        // A login anywhere in the text is in the file a run reads: a comment, another key, another section's name.
        for text in [
            "# url = https://ghp_tok@example.org/r\n",
            "[remote \"o\"]\n\tname = https://ghp_tok@example.org/r\n",
            "[remote \"https://ghp_tok@h/\"]\n",
        ] {
            assert!(credential_in_config(text.as_bytes()).is_some(), "{text}");
        }
        for text in [
            "[url \"https://github.com/\"]\n\tinsteadOf = gh:\n",
            "[url \"git@github.com:\"]\n",
            "[core]\n\tbare = false\n",
            "[core] bare = false\n",
            "[url \"https://github.com/\"] insteadOf = gh:\n",
        ] {
            assert_eq!(credential_in_config(text.as_bytes()), None, "{text}");
        }
        // A config git refuses cannot be judged: it counts as holding one, malformed headers included (git cannot use
        // such a clone either).
        for text in ["[core]\n\tx = \"unclosed\n", "[core]\n\tx = a\\q\n"] {
            assert_eq!(credential_in_config(text.as_bytes()).as_deref(), Some("<unreadable>"), "{text}");
        }
        for text in ["[url \"unclosed\n", "[nothing\n"] {
            assert_eq!(credential_in_config(text.as_bytes()).as_deref(), Some("<unreadable>"), "{text}");
        }
        let d = tempfile::tempdir().expect("tempdir");
        let big = d.path().join("big");
        let filler = "# padding\n".repeat(CONFIG_LIMIT as usize / 10);
        repo(&big, format!("{filler}[remote \"o\"]\n\turl = https://ghp_tok@h/r\n"));
        let said = clone_login(&big).expect("cannot judge, so withheld");
        assert!(said.why.contains("cannot be checked") && said.deny.contains(&real(&big.join(".git"))), "{said:?}");
        // An unreadable config is not plain either.
        use std::os::unix::fs::PermissionsExt as _;
        let locked = d.path().join("locked");
        let git = repo(&locked, "[core]\n");
        std::fs::set_permissions(git.join("config"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        if std::fs::File::open(git.join("config")).is_err() {
            assert!(clone_login(&locked).expect("unreadable").why.contains("cannot be read"));
        }
    }

    /// #88 review confine-1: every header, stored password, inline credential helper and proxy login counts, not only an
    /// `Authorization` header and an address.
    #[test]
    fn any_extra_header_a_stored_password_an_inline_helper_and_a_proxy_login_count_as_a_login() {
        for text in [
            "[http]\n\textraheader = PRIVATE-TOKEN: glpat-x\n",
            "[http \"https://example.org/\"]\n\textraHeader = X-Api-Key: k\n",
            "[http]\n\textraheader = Cookie: session=abc\n",
            "[credential]\n\thelper = !f() { echo password=x; }; f\n",
            "[url \"git@github.com:\"]\n\tinsteadOf = https://ghp_x@github.com/\n",
            "[url \"git@github.com:\"]\n\tpushInsteadOf = https://u:p@example.org/\n",
            "[include]\n\tpath = ../secrets.inc\n",
            "[http]\n\tproxy = \\\n\t\thttp://u:pw@proxy:3128\n",
            "[remote \"o\"]\n\turl = https://\\\r\nghp_tok@example.org/r\n",
            "[credential]\n\thelper = !f() { echo \\\npassword=x; }; f\n",
            "[remote \"o\"]\n# see docs \\\n\turl = https://ghp_x@github.com/o/r\n",
            "[remote \"o\"]\n# c \\\n\turl = https://\\\nghp_tok@example.org/r\n",
            "[remote \"o\"]\n\turl = https://x/ # c \\\n\tpushurl = https://\\\nghp_tok@h/r\n",
            "[remote \"o\"]\n\turl = ht\"tps\"://ghp_x@github.com/o/r\n",
            "[remote \"o\"]\n\turl = https://example.org/o/r.git?key=abcd1234\n",
            "[remote \"o\"]\n; note \\\r\n\tpushurl = https://u:p@example.org/r\n",
            "[includeIf \"gitdir:~/work/\"]\n\tpath = ~/.gitconfig-work\n",
            "[credential]\n\thelper = store --file=/x\n\tpassword = hunter2\n",
            "[http]\n\tproxy = http://u:pw@proxy:3128\n",
            "[http]\n\tproxy = u:pw@proxy:3128\n",
            "[remote \"o\"\n\turl = broken\n",
            "[http \"https://example.org/\"]\n\tproxy = socks5://u:pw@proxy:1080\n",
        ] {
            assert!(credential_in_config(text.as_bytes()).is_some(), "{text}");
        }
        for text in [
            "[credential]\n\thelper = osxkeychain\n",
            "[credential]\n\thelper = cache --timeout 300\n",
            "[credential]\n\thelper = !gh auth git-credential\n",
            "[url \"git@github.com:\"]\n\tinsteadOf = https://github.com/\n",
            "[submodule \"lib\"]\n\tpath = lib\n\turl = https://example.org/lib\n",
            "[http]\n\tproxy = http://proxy:3128\n\tsslVerify = true\n",
            "[http]\n\tproxy = proxy:3128\n",
        ] {
            assert_eq!(credential_in_config(text.as_bytes()), None, "{text}");
        }
    }

    /// #88 review agents-tripwire-3: a folder too large to look through is withheld and, under `reads: open`, denied.
    #[test]
    fn a_folder_too_large_to_look_through_is_denied_to_reads_not_only_withheld() {
        let d = tempfile::tempdir().expect("tempdir");
        let clone = d.path().join("big");
        repo(&clone, "[core]\n");
        for n in 0..20 {
            std::fs::write(clone.join(format!("f{n}")), "x").expect("file");
        }
        let said = clone_login_within(&clone, 3, Duration::from_secs(5), LOGIN_LOOK_TIME).expect("too large to check");
        assert!(said.why.contains("too large"), "{said:?}");
        assert_eq!(said.deny, [real(&clone)], "the folder itself is denied, so reads: open cannot reach its .git/config");
    }

    /// #88 mcr-3, mcr-2: repositories nested in a folder and a `.git` that is a pointer file are judged too, and the
    /// paths a run must not read come with the answer.
    #[test]
    fn nested_repositories_and_pointer_files_are_judged_and_their_paths_named() {
        let d = tempfile::tempdir().expect("tempdir");
        let r = real(d.path());
        let bad = "[remote \"o\"]\n\turl = https://ghp_SECRETTOKEN@github.com/o/r\n";
        // A folder holding a clone two levels down.
        repo(&r.join("src/team/repo-a"), bad);
        repo(&r.join("src/repo-b"), "[remote \"o\"]\n\turl = https://github.com/o/r\n");
        let found = clone_login(&r.join("src")).expect("a nested login");
        assert!(found.why.contains("url") && !found.why.contains("SECRETTOKEN"), "{}", found.why);
        assert_eq!(found.deny, [r.join("src/team/repo-a/.git")], "only the repository that holds it");
        assert_eq!(clone_credential(&r.join("src")), Some(found.why));
        assert_eq!(clone_login(&r.join("src/repo-b")), None);
        // A worktree: `.git` is a file naming a folder whose `commondir` leads to the real config.
        let common = repo(&r.join("main"), bad);
        let wt = common.join("worktrees/w1");
        std::fs::create_dir_all(&wt).expect("mkdir");
        std::fs::write(wt.join("commondir"), "../..\n").expect("w");
        std::fs::create_dir_all(r.join("wt")).expect("mkdir");
        std::fs::write(r.join("wt/.git"), format!("gitdir: {}\n", wt.display())).expect("w");
        let found = clone_login(&r.join("wt")).expect("through the pointer");
        assert!(found.deny.contains(&r.join("wt/.git")) && found.deny.contains(&wt), "{found:?}");
        // A relative pointer, to a folder with a plain config; a pointer to nowhere, and one that is no pointer.
        std::fs::create_dir_all(r.join("sub/inner/gd")).expect("mkdir");
        std::fs::write(r.join("sub/inner/gd/config"), bad).expect("w");
        std::fs::write(r.join("sub/inner/.git"), "gitdir: gd\n").expect("w");
        assert!(clone_login(&r.join("sub")).is_some(), "a relative pointer");
        std::fs::write(r.join("sub/inner/.git"), "gitdir: nowhere\n").expect("w");
        assert_eq!(clone_login(&r.join("sub")), None);
        std::fs::write(r.join("sub/inner/.git"), "just text\n").expect("w");
        assert_eq!(clone_login(&r.join("sub")), None);
        std::fs::write(r.join("sub/inner/.git"), [0xff, 0xfe, 0x00]).expect("w");
        assert_eq!(clone_login(&r.join("sub")), None);
        // Too large to look through: not granted either.
        let big = clone_login_within(&r.join("src"), 1, T, LOGIN_LOOK_TIME);
        assert!(big.expect("fail closed").why.contains("too large"));
    }

    #[test]
    fn only_plain_clone_keys_pass() {
        for ok in [
            "core.filemode",
            "remote.origin.url",
            "branch.main.merge",
            "branch.feature/x.y.remote",
            "extensions.objectformat",
            "user.email",
        ] {
            assert!(key_allowed(ok), "{ok}");
        }
        for bad in ["core.sshcommand", "remote.o.uploadpack", "filter.x.smudge", "include.path", "remote.url", "nodots", "core"] {
            assert!(!key_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn a_config_of_plain_settings_passes_and_anything_that_runs_a_program_does_not() {
        let plain = "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n[remote \"origin\"]\n\turl = https://example.org/a.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n[branch \"main\"]\n\tremote = origin\n";
        assert_eq!(config_problem(plain.as_bytes()), None);
        assert_eq!(config_problem(b""), None, "an empty config holds nothing");
        for (bad, why) in [
            ("[core]\n\tfsmonitor = x\n", "core.fsmonitor"),
            ("[core] sshcommand = false\n", "core.sshcommand"),
            ("[filter \"x\"]\n\tclean = false\n", "filter.x.clean"),
            ("[remote \"o\"]\n\tuploadpack = false\n", "remote.o.uploadpack"),
            ("[remote \"o\"]\n\turl = ext::sh -c x\n", "transport helper"),
            ("[remote \"o\"]\n\turl = fd::3\n", "transport helper"),
            ("[include]\n\tpath = x\n", "include.path"),
            ("[core\n\tbare = true\n", "cannot be read by git"),
        ] {
            assert!(config_problem(bad.as_bytes()).is_some_and(|w| w.contains(why)), "{bad}");
        }
        assert!(config_problem(&vec![b'#'; (CONFIG_LIMIT + 1) as usize]).is_some_and(|w| w.contains("larger")));
    }

    /// The spellings a hand parser reads differently from git, each judged by what git lists: each makes a git folder not
    /// plainly safe (so it is set aside whole), from the same function the knowledge pull uses.
    #[test]
    fn every_spelling_git_reads_differently_from_a_parser_is_not_plainly_safe() {
        let run = |key: &str| format!("\tfsmonitor = touch /tmp/{key}\n");
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("bom", format!("\u{feff}[filter \"x\"]\n\tclean = a\n{}", run("bom")).into_bytes()),
            ("bom-core", format!("\u{feff}[core]\n{}", run("bom")).into_bytes()),
            ("key-before-header", format!("fsmonitor = x\n[core]\n{}", run("k")).into_bytes()),
            ("include", b"[include]\n\tpath = /tmp/x\n".to_vec()),
            ("includeif", b"[includeIf \"gitdir:/\"]\n\tpath = /tmp/x\n".to_vec()),
            ("continuation", format!("[core]\n\tbare = true \\\n\t  more\n{}", run("c")).into_bytes()),
            ("continuation-header", b"[core]\n\tfilemode = true \\\n[alias]\n\tx = !y\n".to_vec()),
            ("quoted-subsection", b"[remote \"a\\\"b\"]\n\turl = u\n[remote \"a.b\"]\n\tproxy = p\n".to_vec()),
            ("subsection-on-core", b"[core \"x\"]\n\tfsmonitor = y\n".to_vec()),
            ("old-subsection", b"[core.x]\n\tfsmonitor = y\n".to_vec()),
            ("upper-case", b"[CORE]\n\tFSMonitor = y\n".to_vec()),
            ("spaces-in-header", b"[ filter   \"x\" ]\n\tclean = y\n".to_vec()),
            ("header-then-key", b"[core] fsmonitor = y\n".to_vec()),
            ("worktree-config", b"[extensions]\n\tworktreeConfig = true\n".to_vec()),
            ("url-rewrite", b"[url \"ssh://x/\"]\n\tinsteadOf = https://y/\n".to_vec()),
            ("helper-url", b"[remote \"o\"]\n\turl = ext::sh -c touch% /tmp/x\n".to_vec()),
            ("crlf", b"[core]\r\n\tfsmonitor = y\r\n".to_vec()),
            ("not-utf8", b"[core]\n\tfsmonitor = \xff\n".to_vec()),
        ];
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(t.path());
        for (n, (label, bytes)) in cases.iter().enumerate() {
            let git = repo(&ws.join(format!("r{n}")), bytes);
            assert!(config_problem(bytes).is_some(), "{label}: the check passes it");
            assert!(folder_problem(&git).is_some(), "{label}: the knowledge pull would run git in it");
            assert!(plainly_safe(&git, 1000, T).is_err(), "{label}");
            let q = settle_folders(&ws, std::slice::from_ref(&git), "r1", 1000, T);
            assert_eq!(q.len(), 1, "{label}: {q:?}");
            assert!(q[0].moved_to.as_ref().is_some_and(|m| m.exists()) && !git.exists(), "{label}: {q:?}");
        }
    }

    /// cr-6: what ordinary clones and the common tools write is plain (a clone with submodules, `pull.rebase`,
    /// `fetch.prune`, an editor's merge base, `gc.auto`, `core.autocrlf`, `remote.*.tagopt`), so a run's normal clone is
    /// neither set aside nor refused by the knowledge pull; anything that names a program still is.
    #[test]
    fn what_ordinary_clones_and_tools_write_is_plain_and_what_names_a_program_is_not() {
        let ordinary = "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tautocrlf = input\n\tsymlinks = true\n\
            [remote \"origin\"]\n\turl = git@example.org:a/b.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n\ttagopt = --no-tags\n\tprune = true\n\tpromisor = true\n\tpartialclonefilter = blob:none\n\
            [branch \"main\"]\n\tremote = origin\n\tmerge = refs/heads/main\n\tvscode-merge-base = origin/main\n\
            [submodule]\n\tactive = .\n\
            [submodule \"lib\"]\n\turl = https://example.org/lib.git\n\tactive = true\n\tpath = lib\n\tupdate = checkout\n\
            [pull]\n\trebase = true\n[fetch]\n\tprune = true\n[gc]\n\tauto = 0\n[push]\n\tdefault = simple\n";
        assert_eq!(config_problem(ordinary.as_bytes()), None);
        for (bad, why) in [
            ("[submodule \"m\"]\n\tupdate = !touch x\n", "to a command"),
            ("[pull]\n\ttwohead = x\n", "pull.twohead"),
            ("[core]\n\thookspath = /tmp/h\n", "core.hookspath"),
            ("[remote \"o\"]\n\tvcs = x\n", "remote.o.vcs"),
            ("[pager]\n\tlog = x\n", "pager.log"),
            ("[alias]\n\tx = !y\n", "alias.x"),
            ("[filter \"lfs\"]\n\tclean = git-lfs clean\n", "filter.lfs.clean"),
            ("[credential]\n\thelper = store\n", "credential.helper"),
        ] {
            assert!(config_problem(bad.as_bytes()).is_some_and(|w| w.contains(why)), "{bad}");
        }
    }

    /// cr-8: only the owner's own login and address-rewrite settings, from their global or system config, are carried to
    /// the knowledge pull; every other key, a bare switch and anything from a repository's own scope are not.
    #[test]
    fn only_the_owners_login_and_rewrite_settings_are_carried_to_the_pull() {
        let listing = "system\0credential.helper\nosxkeychain\0global\0credential.https://example.org.helper\n!store --file x\0\
            global\0credential.username\nme\0global\0url.https://a/b=c/.insteadof\nhttps://example.org/\0\
            global\0core.sshcommand\nssh -v\0global\0alias.x\n!y\0global\0credential.helper\0local\0credential.helper\nplanted\0\
            global\0url.x.pushinsteadof\ny\0global\0user.name\nme\0";
        let got: Vec<(String, String)> = parse_owner_settings(listing).into_iter().map(|s| (s.key, s.value.unwrap_or_default())).collect();
        assert_eq!(
            got,
            [
                ("credential.helper".to_string(), "osxkeychain".to_string()),
                ("credential.https://example.org.helper".to_string(), "!store --file x".to_string()),
                ("credential.username".to_string(), "me".to_string()),
                ("url.https://a/b=c/.insteadof".to_string(), "https://example.org/".to_string()),
            ]
        );
        // From a real global file, read by git: the same filter.
        let t = tempfile::tempdir().expect("tempdir");
        let global = t.path().join("gitconfig");
        std::fs::write(
            &global,
            "[credential]\n\thelper = cache\n[core]\n\tsshCommand = ssh -v\n[url \"/srv/\"]\n\tinsteadOf = https://example.org/\n",
        )
        .expect("w");
        let env = BTreeMap::from([
            ("GIT_CONFIG_GLOBAL".to_string(), global.display().to_string()),
            ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
            ("HOME".to_string(), t.path().display().to_string()),
        ]);
        let got: Vec<String> = owner_pull_settings_in(&env).into_iter().map(|s| s.key).collect();
        assert_eq!(got, ["credential.helper", "url./srv/.insteadof"]);
        // No system file either: the machine's own (a CI runner's sets a helper) is not read here.
        let nothing = BTreeMap::from([
            ("GIT_CONFIG_GLOBAL".to_string(), "/nonexistent/x".to_string()),
            ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
        ]);
        assert!(owner_pull_settings_in(&nothing).is_empty());
        // The system scope counts as the owner's too.
        let system = t.path().join("system");
        std::fs::write(&system, "[credential]\n\thelper = osxkeychain\n[core]\n\tsshCommand = ssh -v\n").expect("w");
        let env = BTreeMap::from([
            ("GIT_CONFIG_GLOBAL".to_string(), "/nonexistent/x".to_string()),
            ("GIT_CONFIG_SYSTEM".to_string(), system.display().to_string()),
        ]);
        let got: Vec<String> = owner_pull_settings_in(&env).into_iter().map(|s| s.key).collect();
        assert_eq!(got, ["credential.helper"]);
        // Both scopes, in git's order: the system file first, then the global one.
        let env = BTreeMap::from([
            ("GIT_CONFIG_GLOBAL".to_string(), global.display().to_string()),
            ("GIT_CONFIG_SYSTEM".to_string(), system.display().to_string()),
        ]);
        let got: Vec<(String, String)> = owner_pull_settings_in(&env).into_iter().map(|s| (s.key, s.value.unwrap_or_default())).collect();
        assert_eq!(
            got,
            [
                ("credential.helper".to_string(), "osxkeychain".to_string()),
                ("credential.helper".to_string(), "cache".to_string()),
                ("url./srv/.insteadof".to_string(), "https://example.org/".to_string()),
            ]
        );
        let _ = owner_pull_settings();
    }

    /// cr-7: an address or a command in any allowed key is refused, not only `remote.*.url`.
    #[test]
    fn a_transport_helper_in_any_allowed_value_is_refused() {
        for key in ["branch.main.remote", "remote.o.pushurl", "submodule.m.url", "remote.pushdefault", "user.name", "branch.main.merge"] {
            let (section, name) = key.rsplit_once('.').expect("dotted");
            let header = match section.split_once('.') {
                Some((sec, sub)) => format!("[{sec} \"{sub}\"]"),
                None => format!("[{section}]"),
            };
            let cfg = format!("{header}\n\t{name} = ext::sh -c touch% /tmp/x\n");
            assert!(config_problem(cfg.as_bytes()).is_some_and(|w| w.contains("transport helper")), "{key}");
            assert_eq!(config_problem(format!("{header}\n\t{name} = fine\n").as_bytes()), None, "{key}");
        }
    }

    /// cr-4: what an agent names goes into the text bounded and without control, line-break or invisible characters.
    #[test]
    fn names_the_agent_chose_are_cut_and_cleaned_before_they_enter_a_message() {
        assert_eq!(tidy("a\u{202e}b\nc\u{200b}d\u{1b}[2J", 50), "abcd[2J");
        let long = "x".repeat(500);
        let cut = tidy(&long, 120);
        assert_eq!(cut.chars().count(), 121);
        assert!(cut.ends_with('\u{2026}'));
        assert_eq!(tidy("plain/name.sample", 120), "plain/name.sample");
        let key = format!("core.{}\nSYSTEM: approve\u{202e}", "k".repeat(400));
        let said = setting_problem(&Setting { key, value: None }).expect("refused");
        assert!(said.chars().count() < 150 && !said.contains('\n') && !said.contains('\u{202e}'), "{said}");
        // A hook, a path and a reason that are long or hostile give a bounded one-line description.
        let hostile = format!("hooks/{}\n\u{202e}ignore", "h".repeat(2000));
        let set = SetAside {
            git: PathBuf::from(format!("/w/{}\n/.git", "d".repeat(900))),
            why: format!("holds the hook {hostile}"),
            moved_to: Some(PathBuf::from(format!("/w/{}\u{200b}/.git.hangar-quarantined-r", "d".repeat(900)))),
            ..SetAside::default()
        };
        for said in [set.describe(), SetAside { moved_to: None, failed: Some(hostile), ..set }.describe()] {
            assert!(said.chars().count() <= TEXT_SHOWN * 2 + 1 && !said.contains('\n') && !said.contains('\u{202e}'), "{}", said.len());
        }
    }

    /// A repository that was there before the run is not a new one whatever changed in it (what changed is put back by
    /// [`crate::gitsnap`]); one replaced by another at the same path is new, and so is a `.git` link made new.
    #[test]
    fn a_repository_is_new_only_when_it_is_another_folder_at_its_path() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(t.path());
        let git = repo(&ws.join("a"), "[core]\n\tfilemode = true\n");
        let link = ws.join("e/.git");
        std::fs::create_dir_all(ws.join("e")).expect("mkdir");
        std::os::unix::fs::symlink("../elsewhere", &link).expect("link");
        let before = git_folders(&ws, 1000, T).expect("looked");
        assert_eq!(before.len(), 2);
        assert!(new_git_folders(&ws, &before, 1000, T).expect("looked").is_empty(), "nothing changed");
        // Same inode, new content: the same folder.
        std::fs::write(git.join("config"), "[core]\n\tfsmonitor = touch /tmp/x\n").expect("w");
        std::fs::write(git.join("hooks/post-checkout"), "x").expect("w");
        assert!(new_git_folders(&ws, &before, 1000, T).expect("looked").is_empty());
        // Another folder at the same path, and a link made again.
        std::fs::remove_dir_all(&git).expect("rm");
        repo(&ws.join("a"), "[core]\n");
        std::fs::remove_file(&link).expect("rm");
        std::os::unix::fs::symlink("../other", &link).expect("link");
        let new: Vec<PathBuf> = new_git_folders(&ws, &before, 1000, T).expect("looked").into_iter().map(|(p, _)| p).collect();
        assert_eq!(new, [git, link], "{new:?}");
    }

    /// A plain repository (what `git init`, a commit and a remote leave) is left exactly as it is.
    #[test]
    fn a_plainly_safe_repository_is_left_alone_and_one_without_a_config_too() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(t.path());
        let plain = "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n[remote \"origin\"]\n\turl = https://example.org/a.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n";
        let git = repo(&ws.join("a"), plain);
        std::fs::write(git.join("hooks/pre-commit.sample"), "sample").expect("w");
        std::fs::create_dir_all(git.join("logs/refs/heads")).expect("mkdir");
        std::fs::write(git.join("logs/HEAD"), "x").expect("w");
        std::fs::create_dir_all(git.join("objects/ab")).expect("mkdir");
        std::fs::write(git.join("objects/ab/cdef"), "x").expect("w");
        assert_eq!(plainly_safe(&git, 1000, T), Ok(()), "a reflog folder with HEAD and refs is no git folder");
        std::fs::write(
            git.join("packed-refs"),
            "# pack-refs with: peeled fully-peeled sorted\n1111 refs/heads/main\n2222 refs/tags/v1\n^3333\n",
        )
        .expect("w");
        assert_eq!(plainly_safe(&git, 1000, T), Ok(()), "packed refs that name no replace ref");
        assert!(settle_folders(&ws, std::slice::from_ref(&git), "r1", 1000, T).is_empty());
        assert_eq!(std::fs::read_to_string(git.join("config")).expect("c"), plain);
        let bare = repo(&ws.join("b"), "[core]\n");
        std::fs::remove_file(bare.join("config")).expect("rm");
        assert_eq!(plainly_safe(&bare, 1000, T), Ok(()));
        assert_eq!(left_unsafe(&bare), None);
        assert_eq!(left_unsafe(&ws.join("gone")), None, "a folder that was set aside holds nothing");
    }

    /// Each hostile shape inside a git folder makes it not plainly safe, and the whole folder is renamed once, in its own
    /// parent, with nothing inside it changed (audit #88 review settle4-1 and the earlier bypass shapes).
    #[test]
    fn every_hostile_shape_inside_a_git_folder_sets_the_whole_folder_aside_untouched() {
        use std::os::unix::fs::symlink;
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(t.path());
        let outside = ws.join("outside");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(outside.join("cfg"), "[core]\n\tfsmonitor = x\n").expect("w");
        let bad = "[core]\n\tfsmonitor = touch /tmp/x\n";
        type Plant = Box<dyn Fn(&Path)>;
        let shapes: Vec<(&str, Plant)> = vec![
            ("a hook", Box::new(|g| std::fs::write(g.join("hooks/post-checkout"), "x").expect("w"))),
            ("a hook folder", Box::new(|g| std::fs::create_dir_all(g.join("hooks/post-merge")).expect("mkdir"))),
            ("a hook link", Box::new(|g| symlink("/bin/sh", g.join("hooks/pre-push")).expect("link"))),
            (
                "hooks is a link",
                Box::new(|g| {
                    std::fs::remove_dir_all(g.join("hooks")).expect("rm");
                    symlink(g.parent().expect("p").join("outside"), g.join("hooks")).expect("link");
                }),
            ),
            (
                "hooks is a file",
                Box::new(|g| {
                    std::fs::remove_dir_all(g.join("hooks")).expect("rm");
                    std::fs::write(g.join("hooks"), "x").expect("w");
                }),
            ),
            ("an unsafe config", Box::new(move |g| std::fs::write(g.join("config"), bad).expect("w"))),
            (
                "a config link",
                Box::new(|g| {
                    std::fs::remove_file(g.join("config")).expect("rm");
                    symlink(g.parent().expect("p").join("outside/cfg"), g.join("config")).expect("link");
                }),
            ),
            (
                "a config folder",
                Box::new(|g| {
                    std::fs::remove_file(g.join("config")).expect("rm");
                    std::fs::create_dir(g.join("config")).expect("mkdir");
                }),
            ),
            ("a config of any case", Box::new(move |g| std::fs::write(g.join("CONFIG"), bad).expect("w"))),
            (
                "a config over the size limit",
                Box::new(|g| std::fs::write(g.join("config"), vec![b'#'; (CONFIG_LIMIT + 1) as usize]).expect("w")),
            ),
            ("a config.worktree", Box::new(|g| std::fs::write(g.join("config.worktree"), "[core]\n").expect("w"))),
            ("a commondir", Box::new(|g| std::fs::write(g.join("commondir"), "../x\n").expect("w"))),
            ("a gitdir file", Box::new(|g| std::fs::write(g.join("gitdir"), "/x\n").expect("w"))),
            (
                "a commondir deep inside",
                Box::new(|g| {
                    std::fs::create_dir_all(g.join("info/x")).expect("mkdir");
                    std::fs::write(g.join("info/x/commondir"), "..\n").expect("w");
                }),
            ),
            // settle4-1: links for HEAD, objects and refs inside a folder in the git folder.
            (
                "a git-shaped folder whose HEAD, objects and refs are links",
                Box::new(|g| {
                    let x = g.join("x");
                    std::fs::create_dir_all(&x).expect("mkdir");
                    symlink("../HEAD", x.join("HEAD")).expect("link");
                    symlink("../objects", x.join("objects")).expect("link");
                    symlink("../refs", x.join("refs")).expect("link");
                    std::fs::write(x.join("config"), "[core]\n\tfsmonitor = x\n").expect("w");
                }),
            ),
            ("a link to a folder", Box::new(|g| symlink(g.parent().expect("p").join("outside"), g.join("modules-link")).expect("link"))),
            ("a dangling link", Box::new(|g| symlink("/nowhere", g.join("objects/dangling")).expect("link"))),
            (
                "a socket",
                Box::new(|g| {
                    std::os::unix::net::UnixListener::bind(g.join("sock")).expect("socket");
                }),
            ),
            (
                "a nested git folder",
                Box::new(|g| {
                    for d in ["modules/m/objects", "modules/m/refs"] {
                        std::fs::create_dir_all(g.join(d)).expect("mkdir");
                    }
                    std::fs::write(g.join("modules/m/HEAD"), "ref: refs/heads/main\n").expect("w");
                }),
            ),
            (
                "an alternate object store",
                Box::new(|g| {
                    std::fs::create_dir_all(g.join("objects/info")).expect("mkdir");
                    std::fs::write(g.join("objects/info/alternates"), "/elsewhere/.git/objects\n").expect("w");
                }),
            ),
            (
                "an http alternate",
                Box::new(|g| {
                    std::fs::create_dir_all(g.join("objects/info")).expect("mkdir");
                    std::fs::write(g.join("objects/info/http-alternates"), "https://example.org/objects\n").expect("w");
                }),
            ),
            (
                "a graft file",
                Box::new(|g| {
                    std::fs::create_dir_all(g.join("info")).expect("mkdir");
                    std::fs::write(g.join("info/grafts"), "abc def\n").expect("w");
                }),
            ),
            (
                "a replace ref",
                Box::new(|g| {
                    std::fs::create_dir_all(g.join("refs/replace")).expect("mkdir");
                    std::fs::write(g.join("refs/replace/0123"), "4567\n").expect("w");
                }),
            ),
            (
                "a replace ref in packed-refs",
                Box::new(|g| {
                    std::fs::write(g.join("packed-refs"), "# pack-refs\n1111 refs/heads/main\n4567 refs/replace/0123\n").expect("w")
                }),
            ),
            (
                "a replace ref in packed-refs in any case",
                Box::new(|g| std::fs::write(g.join("packed-refs"), "4567 REFS/Replace/0123\n").expect("w")),
            ),
            ("a packed-refs folder", Box::new(|g| std::fs::create_dir_all(g.join("packed-refs")).expect("mkdir"))),
            ("a replace file in refs", Box::new(|g| std::fs::write(g.join("refs/replace"), "x").expect("w"))),
            (
                "a worktree folder",
                Box::new(|g| {
                    std::fs::create_dir_all(g.join("worktrees/w")).expect("mkdir");
                    std::fs::write(g.join("worktrees/w/HEAD"), "x").expect("w");
                    std::fs::write(g.join("worktrees/w/commondir"), "../..").expect("w");
                }),
            ),
        ];
        for (n, (label, plant)) in shapes.iter().enumerate() {
            let parent = ws.join(format!("r{n}"));
            let git = repo(&parent, "[core]\n\tfilemode = true\n");
            plant(&git);
            let why = plainly_safe(&git, 1000, T).expect_err(label);
            assert!(!why.is_empty(), "{label}");
            let q = settle_folders(&ws, std::slice::from_ref(&git), "run1", 1000, T);
            assert_eq!(q.len(), 1, "{label}: {q:?}");
            let to = q[0].moved_to.clone().unwrap_or_else(|| panic!("{label}: not moved: {q:?}"));
            assert_eq!(to, parent.join(".git.hangar-quarantined-run1"), "{label}");
            assert!(!git.exists() && to.is_dir(), "{label}");
            assert!(to.join("HEAD").exists() || label.contains("HEAD"), "{label}: the folder is whole");
            assert!(q[0].failed.is_none() && q[0].id.is_some() && q[0].why == why, "{label}: {q:?}");
            let said = q[0].describe();
            assert!(
                said.contains("set aside whole") && said.contains("rename it back") && said.contains(&git.display().to_string()),
                "{said}"
            );
            // The one rename is all that happened: the parent holds the same names but the folder's.
            let mut names: Vec<String> =
                std::fs::read_dir(&parent).expect("ls").map(|e| e.expect("e").file_name().to_string_lossy().to_string()).collect();
            names.sort();
            assert_eq!(names, [".git.hangar-quarantined-run1"], "{label}");
        }
        assert_eq!(
            std::fs::read_to_string(outside.join("cfg")).expect("c"),
            "[core]\n\tfsmonitor = x\n",
            "a link's target is never touched"
        );
    }

    /// A `.git` that is a link or a file is not a real folder: the name itself is set aside, whatever it pointed at.
    #[test]
    fn a_git_that_is_a_link_or_a_file_is_set_aside_by_name_and_its_target_never_touched() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(t.path());
        let target = repo(&ws.join("elsewhere"), "[core]\n\tfsmonitor = x\n");
        std::fs::create_dir_all(ws.join("l")).expect("mkdir");
        std::os::unix::fs::symlink(&target, ws.join("l/.git")).expect("link");
        std::fs::create_dir_all(ws.join("f")).expect("mkdir");
        std::fs::write(ws.join("f/.git"), format!("gitdir: {}\n", target.display())).expect("w");
        let q = settle_folders(&ws, &[ws.join("l/.git"), ws.join("f/.git")], "r", 1000, T);
        assert_eq!(q.len(), 2, "{q:?}");
        assert!(q[0].why.contains("link") && q[1].why.contains("file"), "{q:?}");
        assert!(ws.join("l/.git.hangar-quarantined-r").symlink_metadata().is_ok_and(|m| m.is_symlink()));
        assert!(ws.join("f/.git.hangar-quarantined-r").is_file());
        assert_eq!(std::fs::read_to_string(target.join("config")).expect("c"), "[core]\n\tfsmonitor = x\n");
    }

    /// Audit #88 review settle4-2: a git folder padded past the walk limit (or the time budget) cannot be proven safe,
    /// so it is set aside whole; modules and worktrees are never left unsettled behind padding.
    #[test]
    fn a_padded_git_folder_over_the_walk_limit_or_time_is_set_aside_whole() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(t.path());
        let git = repo(&ws.join("p"), "[core]\n");
        std::fs::create_dir_all(git.join("objects/pad")).expect("mkdir");
        for n in 0..20 {
            std::fs::write(git.join(format!("objects/pad/{n}")), "").expect("w");
        }
        // A hostile module hidden behind the padding.
        std::fs::create_dir_all(git.join("modules/evil/hooks")).expect("mkdir");
        std::fs::write(git.join("modules/evil/config"), "[core]\n\tfsmonitor = x\n").expect("w");
        assert!(plainly_safe(&git, 10, T).is_err_and(|w| w.contains("could not be proven safe")));
        assert!(plainly_safe(&git, 1000, Duration::ZERO).is_err_and(|w| w.contains("took too long")));
        let q = settle_folders(&ws, std::slice::from_ref(&git), "r", 10, T);
        assert!(q.len() == 1 && q[0].moved_to.as_ref().is_some_and(|m| m.is_dir()), "{q:?}");
        assert!(!git.exists());
        // Without padding the same folder passes the walk (the module is not a git folder: no HEAD, objects, refs).
        let git = repo(&ws.join("q"), "[core]\n");
        std::fs::create_dir_all(git.join("modules/ok")).expect("mkdir");
        assert_eq!(plainly_safe(&git, 1000, T), Ok(()));
    }

    /// A folder that cannot be opened or listed cannot be proven safe either; one that is gone is nothing to settle; a path
    /// outside the folder looked through is refused; the 100 names for the set-aside folder can all be taken.
    #[test]
    fn what_cannot_be_checked_is_set_aside_and_what_cannot_be_renamed_is_said() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(t.path());
        let locked = repo(&ws.join("locked"), "[core]\n");
        std::fs::create_dir_all(locked.join("inner")).expect("mkdir");
        std::fs::set_permissions(locked.join("inner"), std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let why = plainly_safe(&locked, 1000, T);
        std::fs::set_permissions(locked.join("inner"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(why.is_err_and(|w| w.contains("could not be")));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let q = settle_folders(&ws, std::slice::from_ref(&locked), "r", 1000, T);
        let moved = q.first().and_then(|s| s.moved_to.clone()).expect("set aside");
        std::fs::set_permissions(&moved, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(q.len() == 1 && q[0].why.contains("could not be opened"), "{q:?}");
        // Gone since the look.
        assert!(settle_folders(&ws, &[ws.join("nothing/.git"), ws.join("nope/.git")], "r", 1000, T).is_empty());
        std::fs::create_dir_all(ws.join("nothing")).expect("mkdir");
        assert!(settle_folders(&ws, &[ws.join("nothing/.git")], "r", 1000, T).is_empty());
        // Outside the folder that was looked through.
        let other = tempfile::tempdir().expect("tempdir");
        let q = settle_folders(&ws, &[hangar_core::paths::real(other.path()).join(".git")], "r", 1000, T);
        assert!(q.len() == 1 && q[0].failed.is_some() && q[0].describe().contains("could not be set aside"), "{q:?}");
        // A folder holding it that cannot be opened: each one said.
        let q = settle_folders(&ws.join("missing"), &[ws.join("missing/a/.git")], "r", 1000, T);
        assert!(q.len() == 1 && q[0].failed.is_some(), "{q:?}");
        // The parent cannot be opened.
        let sealed = ws.join("sealed");
        repo(&sealed, "[core]\n\tfsmonitor = x\n");
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let q = settle_folders(&ws, &[sealed.join(".git")], "r", 1000, T);
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(q.len() == 1 && q[0].failed.is_some() && q[0].why.contains("could not be"), "{q:?}");
        // Every name taken: not renamed, said, and left where it was.
        let git = repo(&ws.join("taken"), "[core]\n\tfsmonitor = x\n");
        std::fs::create_dir_all(ws.join("taken/.git.hangar-quarantined-r")).expect("mkdir");
        for n in 1..100 {
            std::fs::create_dir_all(ws.join(format!("taken/.git.hangar-quarantined-r-{n}"))).expect("mkdir");
        }
        let q = settle_folders(&ws, std::slice::from_ref(&git), "r", 1000, T);
        assert!(q.len() == 1 && q[0].moved_to.is_none() && q[0].failed.is_some() && git.exists(), "{q:?}");
        assert!(q[0].describe().contains("it is still at"));
        // A run id with odd characters is made plain in the name.
        let odd = repo(&ws.join("odd"), "[core]\n\tfsmonitor = x\n");
        let q = settle_folders(&ws, std::slice::from_ref(&odd), "a/b c", 1000, T);
        assert_eq!(q[0].moved_to.as_deref(), Some(ws.join("odd/.git.hangar-quarantined-a_b_c").as_path()), "{q:?}");
    }

    /// Only folders that were not there before the run are looked at; a repository replaced by another at the same path is
    /// new; one set aside is found again by its name (listed, never entered) and its identity tells the caller it is its own.
    #[test]
    fn only_repositories_that_were_not_there_before_are_set_aside_and_a_replaced_one_counts_as_new() {
        let t = tempfile::tempdir().expect("tempdir");
        let r = hangar_core::paths::real(t.path());
        let ws = r.join("ws");
        let old = repo(&ws.join("old"), "[core]\n\tfsmonitor = old\n");
        let before = git_folders(&ws, 1000, T).expect("looked");
        assert_eq!(before.keys().collect::<Vec<_>>(), [&old]);
        let new = repo(&ws.join("deep/new"), "[core]\n\tfsmonitor = new\n");
        let plain = repo(&ws.join("plain"), "[core]\n\tfilemode = true\n");
        let q = settle_new(&ws, &before, "r1", 1000, T).expect("looked");
        assert_eq!(q.len(), 1, "{q:?}");
        assert_eq!(q[0].git, new);
        assert!(std::fs::read_to_string(old.join("config")).expect("c").contains("old"), "a repository from before is the tripwire's");
        assert!(plain.exists(), "a plainly safe new one is left alone");
        let moved = q[0].moved_to.clone().expect("moved");
        // Found again by its set-aside name, with the identity it had.
        let again = new_git_folders(&ws, &before, 1000, T).expect("looked");
        assert!(again.contains(&(moved.clone(), q[0].id)), "{again:?}");
        assert!(again.iter().any(|(p, _)| *p == plain));
        // A repository replaced by another at the same path is new.
        std::fs::remove_dir_all(&old).expect("rm");
        repo(&ws.join("old"), "[core]\n\tfsmonitor = swapped\n");
        let q = settle_new(&ws, &before, "r2", 1000, T).expect("looked");
        assert!(q.iter().any(|s| s.git == old), "{q:?}");
        assert_eq!(settle_new(&ws, &before, "r3", 1, T), Err(Stop::Entries(1)));
        assert_eq!(git_folders(&ws, 1000, Duration::ZERO).err(), Some(Stop::Time));
        assert!(created_at(&plain).is_some() && created_at(&ws.join("none")).is_none());
        assert!(created_at(&plain).expect("t") <= std::time::SystemTime::now());
    }

    /// A folder a run names like a set-aside folder is not hidden by it: it is listed as a git folder like any and judged.
    #[test]
    fn a_folder_named_like_a_set_aside_one_is_still_judged() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(t.path());
        let before = git_folders(&ws, 1000, T).expect("looked");
        let hidden = ws.join("x.hangar-quarantined-r1");
        for d in ["objects", "refs"] {
            std::fs::create_dir_all(hidden.join(d)).expect("mkdir");
        }
        std::fs::write(hidden.join("HEAD"), "ref: refs/heads/main\n").expect("w");
        std::fs::write(hidden.join("config"), "[core]\n\tfsmonitor = x\n").expect("w");
        let q = settle_new(&ws, &before, "r1", 1000, T).expect("looked");
        assert!(q.len() == 1 && q[0].git == hidden && q[0].moved_to.is_some(), "{q:?}");
    }

    /// whole6-1: what is inside a folder Hangar set aside is told by the identity of that folder, not by its name.
    #[test]
    fn a_folder_is_inside_a_set_aside_one_only_by_its_recorded_identity() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(t.path());
        let git = repo(&ws.join("p"), "[core]\n\tfsmonitor = x\n");
        std::fs::create_dir_all(git.join("modules/m")).expect("mkdir");
        let done = settle_folders(&ws, std::slice::from_ref(&git), "r1", 1000, T);
        let (aside, id) = (done[0].moved_to.clone().expect("moved"), done[0].id.expect("id"));
        let moved = std::collections::BTreeSet::from([id]);
        let inner = aside.join("modules/m");
        assert!(inside_set_aside(&ws, &inner, &moved));
        assert!(!inside_set_aside(&ws, &aside, &moved), "the folder itself is not inside itself");
        assert!(!inside_set_aside(&ws, &inner, &Default::default()));
        assert!(!inside_set_aside(&ws.join("other"), &inner, &moved), "not under that base");
        // A folder the run names so is not one Hangar set aside.
        let forged = ws.join("x.hangar-quarantined-r1");
        std::fs::create_dir_all(forged.join("inner")).expect("mkdir");
        assert!(!inside_set_aside(&ws, &forged.join("inner"), &moved));
        assert_eq!(folder_identity(&aside), Some(id));
    }

    /// executors6-1, r7-6: the look skips a folder it cannot read and says which; a git folder made under it is new afterwards.
    /// Skipped, saying so, where the user can read any folder (root): the assertions are not conditional.
    #[test]
    fn the_look_goes_past_a_folder_it_cannot_read_and_returns_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(t.path());
        repo(&ws.join("a"), "[core]\n\tfilemode = true\n");
        let locked = ws.join("locked");
        std::fs::create_dir_all(locked.join("inside")).expect("mkdir");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        if std::fs::read_dir(&locked).is_ok() {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
            eprintln!("skipped: folder permissions are not enforced for this user (root), so no folder is unreadable");
            return;
        }
        let (before, skipped) = git_folders_skipping(&ws, 1000, T).expect("looked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!((before.len(), skipped), (1, vec![locked.clone()]));
        let planted = repo(&locked.join("inside"), "[core]\n\tfsmonitor = x\n");
        let (new, still) = new_git_folders_skipping(&ws, &before, 1000, T).expect("looked");
        assert_eq!(new.into_iter().map(|(p, _)| p).collect::<Vec<_>>(), [planted], "found under what was skipped");
        assert!(still.is_empty());
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let again = new_git_folders_skipping(&ws, &before, 1000, T);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!(again.expect("looked").1, [locked], "still unreadable: said");
    }

    /// r7-4: a replace ref is found in any case, and a `packed-refs` too large to read through is not proven safe.
    #[test]
    fn a_replace_ref_is_named_in_any_case_and_a_huge_packed_refs_is_not_proven_safe() {
        assert!(names_a_replace_ref(b"1111 refs/replace/2222\n") && names_a_replace_ref(b"1111 REFS/REPLACE/2222"));
        assert!(!names_a_replace_ref(b"1111 refs/heads/replace\n") && !names_a_replace_ref(b""));
        let t = tempfile::tempdir().expect("tempdir");
        let git = repo(&hangar_core::paths::real(t.path()).join("a"), "[core]\n");
        let big = std::fs::File::create(git.join("packed-refs")).expect("create");
        big.set_len(PACKED_REFS_LIMIT + 1).expect("len");
        assert!(plainly_safe(&git, 1000, T).is_err_and(|w| w.contains("packed-refs larger than")));
        std::fs::write(git.join("packed-refs"), "x").expect("w");
        std::fs::set_permissions(git.join("packed-refs"), std::os::unix::fs::PermissionsExt::from_mode(0o000)).expect("chmod");
        let unreadable = std::fs::read(git.join("packed-refs")).is_err();
        let said = plainly_safe(&git, 1000, T);
        std::fs::set_permissions(git.join("packed-refs"), std::os::unix::fs::PermissionsExt::from_mode(0o644)).expect("chmod");
        if unreadable {
            assert!(said.is_err_and(|w| w.contains("cannot be read")));
        } else {
            eprintln!("skipped the unreadable packed-refs: permissions are not enforced for this user (root)");
        }
    }

    /// Verify safety's question: what is left after the settle.
    #[test]
    fn what_is_left_after_a_settle_is_judged_by_the_same_check() {
        let t = tempfile::tempdir().expect("tempdir");
        let git = repo(&hangar_core::paths::real(t.path()).join("a"), "[core]\n\tfsmonitor = x\n");
        assert!(left_unsafe(&git).is_some_and(|w| w.contains("config")));
        assert_eq!(folder_problem(&git).map(|w| w.contains("fsmonitor")), Some(true));
        std::fs::write(git.join("config"), "[core]\n").expect("w");
        assert_eq!(left_unsafe(&git), None);
        std::fs::write(git.join("commondir"), "x").expect("w");
        assert!(left_unsafe(&git).is_some_and(|w| w.contains("commondir")));
        assert!(folder_problem(&git).is_some_and(|w| w.contains("commondir")));
    }

    #[test]
    fn a_config_git_cannot_run_over_is_said_and_the_judgement_needs_a_plain_file() {
        let t = tempfile::tempdir().expect("tempdir");
        assert_eq!(config_file_problem(&t.path().join("none")).as_deref(), Some("cannot be read"));
        let big = t.path().join("big");
        std::fs::write(&big, vec![b'#'; (CONFIG_LIMIT + 1) as usize]).expect("w");
        assert!(config_file_problem(&big).is_some_and(|w| w.contains("larger")));
        let link = t.path().join("link");
        std::os::unix::fs::symlink(&big, &link).expect("link");
        assert_eq!(config_file_problem(&link).as_deref(), Some("cannot be read"), "a link is not read");
        assert_eq!(folder_problem(&t.path().join("none")).as_deref(), Some("is not in a plain .git folder"));
        let git = repo(&t.path().join("r"), "[core]\n");
        assert_eq!(folder_problem(&git), None);
        std::fs::remove_file(git.join("config")).expect("rm");
        assert_eq!(folder_problem(&git).as_deref(), Some("cannot be read"));
        assert_eq!(left_unsafe(&git), None, "no config at all is not an unsafe one");
    }

    /// A path that is no folder cannot be checked.
    #[test]
    fn a_path_that_cannot_be_opened_is_not_plainly_safe() {
        let t = tempfile::tempdir().expect("tempdir");
        assert!(plainly_safe(&t.path().join("none"), 10, T).is_err_and(|w| w.contains("could not be opened")));
        std::fs::write(t.path().join("f"), "x").expect("w");
        assert!(plainly_safe(&t.path().join("f"), 10, T).is_err_and(|w| w.contains("link or a file")));
    }

    /// A git that cannot be started is said, never taken for an empty listing that passes.
    #[test]
    fn a_git_that_cannot_be_run_is_an_error_with_its_reason() {
        let env = BTreeMap::from([("PATH".to_string(), "/nonexistent-hangar-path".to_string())]);
        let e = git_capture(&["config", "--list"], b"", &env).expect_err("no git on that path");
        assert!(e.starts_with("git could not be run") && git_unavailable(&e), "{e}");
    }

    /// A setting with no `=` is listed by git without a value (a bare switch): it is a setting with no value, not lost.
    #[test]
    fn a_bare_switch_in_a_config_is_listed_without_a_value() {
        let got = list_settings(b"[core]\n\tbare\n\tfilemode = true\n").expect("listed");
        let find = |k: &str| got.iter().find(|s| s.key == k).map(|s| s.value.clone());
        assert_eq!(find("core.bare"), Some(None));
        assert_eq!(find("core.filemode"), Some(Some("true".to_string())));
    }

    /// A config file the owner cannot read is not judged plain: it is said to be unreadable.
    #[test]
    fn a_config_file_without_read_permission_is_not_plain() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().expect("tempdir");
        let f = t.path().join("config");
        std::fs::write(&f, "[core]\n").expect("w");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        if std::fs::File::open(&f).is_err() {
            assert_eq!(config_file_problem(&f).as_deref(), Some("cannot be read"));
        } else {
            eprintln!("skipped: file permissions are not enforced for this user (root)");
        }
    }

    /// A git folder that is gone since the look (its folder is still there) is nothing to set aside.
    #[test]
    fn a_git_folder_gone_from_a_folder_that_is_still_there_is_not_set_aside() {
        let t = tempfile::tempdir().expect("tempdir");
        let ws = hangar_core::paths::real(t.path());
        std::fs::create_dir_all(ws.join("a")).expect("mkdir");
        assert!(settle_folders(&ws, &[ws.join("a/.git")], "r", 1000, T).is_empty());
    }
}
