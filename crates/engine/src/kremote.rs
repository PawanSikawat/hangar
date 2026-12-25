//! Remote knowledge sources (#15 slice 3a): a `url` page fetched with `curl`,
//! a `github` folder read with `gh`, both by Hangar itself, outside any
//! sandbox, so every rule is here:
//! - a source is fetched the first time, and after any of its fields changed,
//!   only when the owner clicks Reindex (`approved` signature);
//! - `url`: `https` only, a public host name whose addresses Hangar resolves
//!   and checks itself (never loopback, private, link-local …), then pins;
//!   `curl -q` from an empty `HOME`, no redirects, at most 2 MB counted by
//!   Hangar;
//! - `github`: three fixed `gh api` GET shapes built from checked fields,
//!   from a cleared environment; only blobs whose SHA changed are fetched, at
//!   most 300 a refresh; symlinks and submodules are skipped;
//! - fetched text is outside data like any pack text.

use std::path::PathBuf;
use std::time::Duration;

use hangar_core::kindex::{self as core, MAX_FILE};
use hangar_core::spec::knowledge::SourceSpec;
use hangar_store::{DocStat, Fetch};
use serde_json::Value;

use crate::process;

/// The most a page may be.
const MAX_PAGE: usize = 2 * 1024 * 1024;
/// The most a `gh api` answer may be (a large tree listing, a 256 KB blob in base64).
const MAX_GH: usize = 16 * 1024 * 1024;
/// Blobs fetched per refresh; the rest wait for the next one.
pub const MAX_BLOBS: usize = 300;

/// One document a remote source yielded: its key, its version (a GitHub blob
/// SHA, or the page's text hash) and its text (`None`: unchanged since).
#[derive(Debug, Clone)]
pub struct RemoteDoc {
    pub key: String,
    pub version: String,
    pub text: Option<String>,
    pub markdown: bool,
    /// A code file's language, from its source's path (#15 slice 5).
    pub code: Option<hangar_core::ksplit::Lang>,
}

/// What fetching one remote source gave.
#[derive(Debug, Clone)]
pub enum Fetched {
    /// Its documents; `complete`: every one is here (so missing ones are gone).
    Docs { docs: Vec<RemoteDoc>, complete: bool, fetch: Fetch },
    /// Nothing to do this time (unchanged, waiting, failed, skipped): its
    /// documents stay as they are.
    Keep(Fetch),
}

impl Fetched {
    pub fn fetch(&self) -> &Fetch {
        match self {
            Fetched::Docs { fetch, .. } | Fetched::Keep(fetch) => fetch,
        }
    }
}

pub(crate) fn fetch(
    now: chrono::DateTime<chrono::Utc>,
    source: usize,
    status: &str,
    detail: impl Into<String>,
    version: Option<String>,
) -> Fetch {
    Fetch { source, status: status.into(), at: Some(now), detail: detail.into(), version, title: None }
}

/// A command's error for the owner: its last line, without control characters.
pub(crate) fn error_line(stderr: &str) -> String {
    let line = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it failed");
    let clean: String = line.chars().filter(|c| !core::hidden_char(*c)).take(300).collect();
    clean.trim().to_string()
}

/// The remote sources' signature: every field of every remote source.
pub fn remote_signature(sources: &[SourceSpec]) -> String {
    sources
        .iter()
        .enumerate()
        .filter(|(_, s)| s.remote())
        .map(|(i, s)| format!("{i}:{}", serde_json::to_string(s).unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// How a host name becomes addresses: the system's resolver, or a test's.
#[derive(Clone)]
pub struct Resolver(pub std::sync::Arc<ResolveFn>);

/// A function from a host name to its addresses.
pub type ResolveFn = dyn Fn(&str) -> std::io::Result<Vec<std::net::IpAddr>> + Send + Sync;

impl std::fmt::Debug for Resolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Resolver")
    }
}

/// How long resolving a host may take.
const RESOLVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Addresses as curl's `--resolve` takes them (IPv6 in brackets, comma-separated).
fn pin_list(addrs: &[std::net::IpAddr]) -> String {
    addrs
        .iter()
        .map(|a| match a {
            std::net::IpAddr::V6(v) => format!("[{v}]"),
            std::net::IpAddr::V4(v) => v.to_string(),
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The system's resolver.
pub fn system_resolver() -> Resolver {
    Resolver(std::sync::Arc::new(|host: &str| {
        use std::net::ToSocketAddrs as _;
        Ok((host, 443).to_socket_addrs()?.map(|s| s.ip()).collect())
    }))
}

/// Fetch a `url` source. `prev`: its document's last version (text hash).
pub async fn fetch_url(
    now: chrono::DateTime<chrono::Utc>,
    i: usize,
    url: &str,
    prev: Option<&DocStat>,
    curl: &str,
    scratch: PathBuf,
    resolve: Resolver,
) -> Fetched {
    let fail = |d: String| Fetched::Keep(fetch(now, i, "failed", d, None));
    let host = match core::knowledge_url(url) {
        Ok(h) => h,
        Err(why) => return Fetched::Keep(fetch(now, i, "skipped", why, None)),
    };
    let h = host.clone();
    let addrs: Vec<std::net::IpAddr> =
        match tokio::time::timeout(RESOLVE_TIMEOUT, tokio::task::spawn_blocking(move || (resolve.0)(&h))).await {
            Ok(Ok(Ok(a))) => a,
            Ok(Ok(Err(e))) => return fail(format!("{host} does not resolve: {e}")),
            Ok(Err(e)) => return fail(format!("{host} could not be resolved: {e}")),
            Err(_) => return fail(format!("{host} did not resolve within {} seconds", RESOLVE_TIMEOUT.as_secs())),
        };
    if addrs.is_empty() {
        return fail(format!("{host} does not resolve"));
    }
    if let Some(bad) = addrs.iter().find(|a| !core::public_ip(**a)) {
        return fail(format!("{host} resolves to {bad}, which is not a public address: not fetched"));
    }
    let Some(program) = process::locate(std::path::Path::new(curl)) else { return fail(format!("`{curl}` was not found")) };
    let _ = hangar_confine::private_dir(&scratch);
    // Every checked address, so curl can fall back from one it cannot reach.
    let pin = format!("{host}:443:{}", pin_list(&addrs));
    // The address goes in a private config file, never curl's arguments (#40 Z4-F03).
    let config = scratch.join("request.conf");
    let text = format!("url = \"{}\"\n", crate::alerts::quoted(url));
    if crate::authority::write_private(&config, &text).is_err() {
        let _ = std::fs::remove_dir_all(&scratch);
        return fail("the request could not be written".into());
    }
    let args: Vec<String> = [
        "-q",
        "--globoff",
        "--silent",
        "--show-error",
        "--proto",
        "=https",
        "--max-redirs",
        "0",
        "--connect-timeout",
        "8",
        "--max-time",
        "20",
        "--limit-rate",
        "5M",
        "--resolve",
        &pin,
        "--write-out",
        "%{stderr}\n%{http_code} %{content_type}\n%{redirect_url}",
        "-K",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .chain([config.display().to_string()])
    .collect();
    let env = vec![
        ("PATH".to_string(), hangar_core::secrets::path_var().unwrap_or_default()),
        ("HOME".to_string(), scratch.display().to_string()),
        ("LANG".to_string(), "C".to_string()),
    ];
    let spec = process::Spec {
        program,
        args,
        cwd: Some(scratch.clone()),
        env: Default::default(),
        clear_env: Some(env),
        stdin: None,
        timeout: Duration::from_secs(30),
    };
    let out = match process::run_capped(spec, MAX_PAGE).await {
        Ok(o) => o,
        Err(e) => {
            // The config file holds the page address: it goes either way.
            let _ = std::fs::remove_dir_all(&scratch);
            return fail(format!("could not run curl: {e}"));
        }
    };
    let _ = std::fs::remove_dir_all(&scratch);
    if out.exceeded {
        return fail("the page is larger than 2 MB: not fetched".into());
    }
    if out.timed_out {
        return fail("the fetch took longer than 30 s".into());
    }
    let mut tail = out.stderr.lines().rev().filter(|l| !l.is_empty());
    let (redirect, status_line) = match (tail.next(), tail.next()) {
        (Some(a), Some(b)) if b.split_whitespace().next().is_some_and(|c| c.len() == 3 && c.chars().all(|d| d.is_ascii_digit())) => {
            (a.to_string(), b.to_string())
        }
        (Some(a), _) => (String::new(), a.to_string()),
        _ => (String::new(), String::new()),
    };
    let mut parts = status_line.splitn(2, ' ');
    let code = parts.next().unwrap_or_default().to_string();
    let ctype = parts.next().unwrap_or_default().to_ascii_lowercase();
    if out.code != Some(0) && !code.starts_with('3') {
        return fail(format!("curl: {}", error_line(&out.stderr)));
    }
    if code.starts_with('3') {
        // Without a query or fragment: the page that moved may name a credential there.
        let to: String =
            redirect.split(['?', '#']).next().unwrap_or_default().chars().filter(|c| !core::hidden_char(*c)).take(300).collect();
        return fail(format!("the page moved to {to}: update the definition"));
    }
    if code != "200" {
        return fail(format!("the server answered {code}"));
    }
    if let Some(why) = core::unreadable(&out.stdout) {
        return Fetched::Keep(fetch(now, i, "skipped", format!("the page is {why}"), None));
    }
    let body = String::from_utf8_lossy(&out.stdout);
    let lower_url = url.to_ascii_lowercase();
    let (text, markdown) = if ctype.contains("html") {
        (core::html_text(&body), true)
    } else if ctype.starts_with("text/") || ctype.is_empty() {
        (body.into_owned(), lower_url.split(['?', '#']).next().is_some_and(core::is_markdown))
    } else {
        return Fetched::Keep(fetch(now, i, "skipped", format!("not a text page ({ctype})"), None));
    };
    let text = core::normalize(&text);
    let version = core::hash(&text);
    let key = format!("{i}/{url}");
    let same = prev.is_some_and(|d| !d.deleted && d.hash == version);
    // A page's language comes from its URL path, never from an HTML page.
    let code = if markdown || ctype.contains("html") { None } else { hangar_core::ksplit::lang_of(&lower_url) };
    let doc = RemoteDoc { key, version: version.clone(), text: (!same).then_some(text), markdown, code };
    let status = if same { "unchanged" } else { "changed" };
    Fetched::Docs { docs: vec![doc], complete: true, fetch: fetch(now, i, status, format!("{} bytes", out.stdout.len()), Some(version)) }
}

/// A `gh api` GET of one of three fixed shapes, from a cleared environment.
async fn gh(program: &std::path::Path, endpoint: &str, accept_sha: bool) -> Result<Vec<u8>, String> {
    let mut args = vec!["api".to_string(), "--hostname".into(), "github.com".into(), "--method".into(), "GET".into()];
    if accept_sha {
        args.extend(["-H".into(), "Accept: application/vnd.github.sha".into()]);
    }
    args.push(endpoint.to_string());
    let mut env: Vec<(String, String)> = ["PATH", "HOME", "USER", "LOGNAME", "LANG", "TZ"]
        .iter()
        .filter_map(|k| if *k == "PATH" { hangar_core::secrets::path_var() } else { std::env::var(k).ok() }.map(|v| ((*k).to_string(), v)))
        .collect();
    env.extend(hangar_confine::tools::HARDENING.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())));
    env.push(("GH_HOST".into(), "github.com".into()));
    let spec = process::Spec {
        program: program.to_path_buf(),
        args,
        cwd: None,
        env: Default::default(),
        clear_env: Some(env),
        stdin: None,
        timeout: Duration::from_secs(30),
    };
    let out = process::run_capped(spec, MAX_GH).await.map_err(|e| format!("could not run gh: {e}"))?;
    if out.exceeded {
        return Err("GitHub's answer was too large".into());
    }
    if out.timed_out {
        return Err("gh took longer than 30 s".into());
    }
    if out.code != Some(0) {
        return Err(format!("gh: {}", error_line(&out.stderr)));
    }
    Ok(out.stdout)
}

/// One pull request or issue as text, read with the same fixed `gh api` GET (#48): the endpoint
/// is built from a parsed address (an owner, a repository, a number), never from text. Errors say
/// what to do, and say so plainly when GitHub access is not set up.
pub async fn fetch_gh_item(item: &hangar_core::example::GhItem, gh_binary: &str) -> Result<String, String> {
    let setup = "GitHub access is not set up: install the GitHub CLI (`gh`) and run `gh auth login`, or paste the text instead";
    let Some(program) = process::locate(std::path::Path::new(gh_binary)) else {
        return Err(format!("{setup} (`{gh_binary}` was not found)"));
    };
    let kind = if item.pull { "pulls" } else { "issues" };
    let endpoint = format!("repos/{}/{}/{kind}/{}", item.owner, item.repo, item.number);
    match gh(&program, &endpoint, false).await {
        Ok(bytes) => Ok(hangar_core::example::item_text(&json(&bytes)?)),
        Err(e) if e.contains("auth login") || e.contains("GH_TOKEN") || e.contains("HTTP 401") => Err(format!("{setup}: {e}")),
        Err(e) if e.contains("HTTP 404") => {
            Err("GitHub says there is no such pull request or issue, or your `gh` login cannot see it".into())
        }
        Err(e) => Err(e),
    }
}

fn json(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("GitHub's answer is not JSON: {e}"))
}

/// Fetch a `github` source. `prev`: this source's documents as last seen
/// (their `hash` is the blob SHA); `prev_version`: its folder's tree SHA.
#[allow(clippy::too_many_arguments)] // the clock reading is one more input, not a reason to invent a struct
pub async fn fetch_github(
    now: chrono::DateTime<chrono::Utc>,
    i: usize,
    repo: &str,
    path: &str,
    git_ref: &str,
    prev: &std::collections::HashMap<String, DocStat>,
    prev_version: Option<&str>,
    gh_binary: &str,
) -> Fetched {
    let fail = |d: String| Fetched::Keep(fetch(now, i, "failed", d, prev_version.map(str::to_string)));
    let (Ok((owner, name)), Ok(segs), Ok(())) = (core::gh_repo(repo), core::gh_path(path), core::gh_ref(git_ref)) else {
        return Fetched::Keep(fetch(now, i, "skipped", "the repository, path or ref is not valid", None));
    };
    let Some(program) = process::locate(std::path::Path::new(gh_binary)) else { return fail(format!("`{gh_binary}` was not found")) };
    let base = format!("repos/{owner}/{name}");
    let commit = match gh(&program, &format!("{base}/commits/{}", git_ref.replace('/', "%2F")), true).await {
        Ok(b) => String::from_utf8_lossy(&b).trim().to_string(),
        Err(e) => return fail(e),
    };
    let is_sha = |s: &str| s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit());
    if !is_sha(&commit) {
        return fail("GitHub did not answer with a commit".into());
    }
    // Down the path one tree at a time, to the folder's own tree.
    let mut tree = commit.clone();
    for seg in &segs {
        let listing = match gh(&program, &format!("{base}/git/trees/{tree}"), false).await.and_then(|b| json(&b)) {
            Ok(v) => v,
            Err(e) => return fail(e),
        };
        let next = listing["tree"].as_array().and_then(|t| {
            t.iter()
                .find(|e| e["path"].as_str() == Some(seg.as_str()) && e["type"].as_str() == Some("tree"))
                .and_then(|e| e["sha"].as_str())
                .map(str::to_string)
        });
        match next {
            Some(s) if is_sha(&s) => tree = s,
            _ => return fail(format!("`{path}` is not a folder at {git_ref}")),
        }
    }
    if prev_version == Some(tree.as_str()) {
        return Fetched::Keep(fetch(now, i, "unchanged", format!("{git_ref} at {}", &commit[..7]), Some(tree)));
    }
    let listing = match gh(&program, &format!("{base}/git/trees/{tree}?recursive=1"), false).await.and_then(|b| json(&b)) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if listing["truncated"].as_bool() == Some(true) {
        return fail("the folder has too many files for one listing: point `path` at a smaller folder".into());
    }
    let mut docs = Vec::new();
    let mut fetched = 0;
    let mut complete = true;
    let prefix = if segs.is_empty() { String::new() } else { format!("{}/", segs.join("/")) };
    for e in listing["tree"].as_array().into_iter().flatten() {
        let (Some(p), Some(sha)) = (e["path"].as_str(), e["sha"].as_str()) else { continue };
        // Only plain files: never a symlink (120000) or a submodule.
        if e["type"].as_str() != Some("blob") || e["mode"].as_str() == Some("120000") || !is_sha(sha) {
            continue;
        }
        let parts: Vec<&str> = p.split('/').collect();
        let (dirs, file) = parts.split_at(parts.len().saturating_sub(1));
        let file = file.first().copied().unwrap_or_default();
        if p.chars().any(core::hidden_char)
            || parts.iter().any(|s| s.is_empty() || *s == "." || *s == "..")
            || dirs.iter().any(|d| !core::walk_dir(d))
            || core::secret_name(file)
        {
            continue;
        }
        if e["size"].as_u64().is_none_or(|s| s > MAX_FILE) {
            continue;
        }
        let key = format!("{i}/{prefix}{p}");
        if prev.get(&key).is_some_and(|d| !d.deleted && d.hash == sha) {
            docs.push(RemoteDoc {
                key,
                version: sha.to_string(),
                text: None,
                markdown: core::is_markdown(file),
                code: hangar_core::ksplit::lang_of(file),
            });
            continue;
        }
        if fetched >= MAX_BLOBS {
            complete = false;
            continue;
        }
        fetched += 1;
        let blob = match gh(&program, &format!("{base}/git/blobs/{sha}"), false).await.and_then(|b| json(&b)) {
            Ok(v) => v,
            Err(e) => {
                // A rate limit or an outage: what is fetched stays, nothing is removed.
                return Fetched::Docs { docs, complete: false, fetch: fetch(now, i, "failed", e, prev_version.map(str::to_string)) };
            }
        };
        let Some(bytes) = blob["content"].as_str().and_then(core::base64_decode) else { continue };
        if core::unreadable(&bytes).is_some() || bytes.len() as u64 > MAX_FILE {
            continue;
        }
        let text = core::normalize(&String::from_utf8_lossy(&bytes));
        docs.push(RemoteDoc {
            key,
            version: sha.to_string(),
            text: Some(text),
            markdown: core::is_markdown(file),
            code: hangar_core::ksplit::lang_of(file),
        });
    }
    // Files gone upstream (or now skipped) are removed from the index too.
    let removed = if complete { prev.iter().filter(|(k, d)| !d.deleted && !docs.iter().any(|x| &x.key == *k)).count() } else { 0 };
    let detail = if complete {
        let gone = if removed > 0 { format!(", {removed} removed") } else { String::new() };
        format!("{} files, {fetched} fetched{gone}, {git_ref} at {}", docs.len(), &commit[..7])
    } else {
        format!("{} of the changed files fetched; the rest next time (at most {MAX_BLOBS} a refresh)", fetched)
    };
    let status = if fetched > 0 || removed > 0 { "changed" } else { "unchanged" };
    Fetched::Docs { docs, complete, fetch: fetch(now, i, status, detail, complete.then_some(tree)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_names_every_field_of_remote_sources_only() {
        let a = vec![SourceSpec::Dir { path: "x".into() }, SourceSpec::Url { url: "https://a.org/p".into() }];
        let b = vec![SourceSpec::Dir { path: "y".into() }, SourceSpec::Url { url: "https://a.org/p".into() }];
        assert_eq!(remote_signature(&a), remote_signature(&b), "local paths do not count");
        let c = vec![SourceSpec::Github { repo: "a/b".into(), path: String::new(), git_ref: "main".into() }];
        let d = vec![SourceSpec::Github { repo: "a/b".into(), path: String::new(), git_ref: "dev".into() }];
        assert_ne!(remote_signature(&c), remote_signature(&d));
        assert_eq!(error_line("one\n\u{1b}[31mtwo\u{202e}\n\n"), "[31mtwo");
        let v4: std::net::IpAddr = "93.184.215.14".parse().expect("ip");
        let v6: std::net::IpAddr = "2606:2800:21f:cb07:6820:80da:af6b:8b2c".parse().expect("ip");
        assert_eq!(pin_list(&[v6, v4]), "[2606:2800:21f:cb07:6820:80da:af6b:8b2c],93.184.215.14");
        let r = system_resolver();
        assert_eq!(format!("{r:?}"), "Resolver");
        assert!((r.0)("localhost").expect("localhost resolves").iter().all(|a| a.is_loopback()));
    }

    #[tokio::test]
    async fn a_github_source_with_bad_fields_is_never_fetched() {
        let none = std::collections::HashMap::new();
        let f = fetch_github(chrono::Utc::now(), 0, "a/b c", "", "main", &none, None, "/no/such/gh").await;
        assert!(matches!(f, Fetched::Keep(ref x) if x.status == "skipped"), "{f:?}");
    }
}
