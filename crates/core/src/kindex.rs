//! The knowledge index's pure rules (#15): which files are read, how a file
//! becomes a document and its sections, and how a search becomes a safe FTS5
//! query. The engine walks and stores; nothing here touches the disk.
//!
//! A section's key is its document's key plus its heading path
//! (`0/docs/x.md#Install/On macOS`), so it stays the same while its text
//! changes; its version is the SHA-256 of its text.

use sha2::Digest as _;

/// The largest file read.
pub const MAX_FILE: u64 = 256 * 1024;
/// Files read per pack; the rest are skipped and counted.
pub const MAX_FILES: usize = 20_000;
/// Text read per pack.
pub const MAX_TEXT: u64 = 64 * 1024 * 1024;
/// Sections kept per file; past it, the rest stays in the last one.
pub const MAX_SECTIONS: usize = 2_000;
/// The longest key.
pub const MAX_KEY: usize = 512;
/// Versions kept per node.
pub const KEEP_HISTORY: usize = 20;

/// Folders never walked.
const SKIP_DIRS: &[&str] = &["node_modules", "target", "dist", "__pycache__", "venv"];

/// File names secrets use: never indexed, whatever folder they are in.
pub fn secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with(".env")
        || n.starts_with("id_")
        || n.starts_with("credentials")
        || n == ".netrc"
        || n == ".pgpass"
        || [".pem", ".key", ".p12", ".pfx", ".keystore", ".jks"].iter().any(|x| n.ends_with(x))
}

/// Whether a folder is walked: not hidden (`.git` included), not a build or
/// dependency folder.
pub fn walk_dir(name: &str) -> bool {
    !name.starts_with('.') && !SKIP_DIRS.contains(&name)
}

/// Why a file's bytes are not indexed, if they are not: binary (a NUL in the
/// first 8 KB) or not UTF-8.
pub fn unreadable(bytes: &[u8]) -> Option<&'static str> {
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return Some("binary");
    }
    std::str::from_utf8(bytes).err().map(|_| "not UTF-8")
}

/// Text as indexed: no BOM, `\n` line ends.
pub fn normalize(text: &str) -> String {
    text.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n")
}

/// The SHA-256 of a text, as hex.
pub fn hash(text: &str) -> String {
    sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// One node of a file: the document itself, or one of its sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub key: String,
    /// `document` or `section`.
    pub kind: &'static str,
    pub title: String,
    pub text: String,
}

/// A heading's text, escaped for a key (`/` and `#` would split it).
fn key_part(title: &str) -> String {
    title.replace('%', "%25").replace('/', "%2F").replace('#', "%23")
}

/// A file as nodes: the document (its title and any text before the first
/// heading, front matter included) and, for Markdown, one section per
/// heading. ATX (`#`) and setext (`===`, `---`) headings count; a `#` inside
/// fenced code does not. A repeated heading path gets `~2`, `~3`.
pub fn sections(doc_key: &str, text: &str, markdown: bool) -> Vec<Section> {
    let file = doc_key.rsplit('/').next().unwrap_or(doc_key).to_string();
    if !markdown {
        return vec![Section { key: doc_key.to_string(), kind: "document", title: file, text: text.to_string() }];
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    // Front matter stays in the document node.
    if lines.first().is_some_and(|l| l.trim_end() == "---") {
        if let Some(end) = lines.iter().skip(1).position(|l| matches!(l.trim_end(), "---" | "...")) {
            i = end + 2;
        }
    }
    let mut heads: Vec<(usize, String, usize, usize)> = Vec::new(); // (level, title, start line, body start)
    let mut fence: Option<(char, usize)> = None;
    while i < lines.len() {
        let l = lines[i];
        let t = l.trim_start();
        let indent = l.len() - t.len();
        let run = |c: char| t.chars().take_while(|x| *x == c).count();
        if let Some((c, n)) = fence {
            if indent < 4 && run(c) >= n && t.trim_start_matches(c).trim().is_empty() {
                fence = None;
            }
            i += 1;
            continue;
        }
        if indent < 4 && (run('`') >= 3 || run('~') >= 3) {
            let c = if run('`') >= 3 { '`' } else { '~' };
            fence = Some((c, run(c)));
            i += 1;
            continue;
        }
        let atx = run('#');
        if indent < 4 && (1..=6).contains(&atx) && t[atx..].chars().next().is_none_or(|c| c == ' ' || c == '\t') {
            let title = t[atx..].trim().trim_end_matches('#').trim().to_string();
            heads.push((atx, title, i, i + 1));
            i += 1;
            continue;
        }
        if i > 0 && indent < 4 && !t.is_empty() {
            let under = t.trim_end();
            let prev = lines[i - 1].trim();
            let setext = if !under.is_empty() && under.chars().all(|c| c == '=') {
                Some(1)
            } else if under.len() >= 2 && under.chars().all(|c| c == '-') {
                Some(2)
            } else {
                None
            };
            let prev_is_para = !prev.is_empty() && !heads.last().is_some_and(|h| h.2 == i - 1) && !prev.starts_with('#');
            if let (Some(level), true) = (setext, prev_is_para) {
                heads.push((level, prev.to_string(), i - 1, i + 1));
                i += 1;
                continue;
            }
        }
        i += 1;
    }
    let first = heads.first().map_or(lines.len(), |h| h.2);
    let doc_title = heads.iter().find(|h| h.0 == 1).map_or(file, |h| h.1.clone());
    let mut out = vec![Section { key: doc_key.to_string(), kind: "document", title: doc_title, text: lines[..first].join("\n") }];
    let mut path: Vec<(usize, String)> = Vec::new();
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (n, (level, title, _, body)) in heads.iter().enumerate() {
        if out.len() > MAX_SECTIONS {
            break;
        }
        let end = heads.get(n + 1).map_or(lines.len(), |h| h.2);
        while path.last().is_some_and(|(l, _)| *l >= *level) {
            path.pop();
        }
        path.push((*level, key_part(if title.is_empty() { "(untitled)" } else { title })));
        let mut key = format!("{doc_key}#{}", path.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("/"));
        let count = seen.entry(key.clone()).or_insert(0);
        *count += 1;
        if *count > 1 {
            key = format!("{key}~{count}");
        }
        if key.len() > MAX_KEY {
            let mut cut = MAX_KEY - 17;
            while !key.is_char_boundary(cut) {
                cut -= 1;
            }
            key = format!("{}~{}", &key[..cut], &hash(&key)[..16]);
        }
        out.push(Section { key, kind: "section", title: title.clone(), text: lines[*body.min(&end)..end].join("\n") });
    }
    out
}

/// Whether a file is Markdown, by its name.
pub fn is_markdown(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".md") || n.ends_with(".markdown") || n.ends_with(".mdx")
}

/// The longest query read, in characters, and the most words kept.
pub const MAX_QUERY: usize = 200;
pub const MAX_TERMS: usize = 12;

/// A search as an FTS5 query: each word quoted (FTS syntax in the input is
/// never interpreted), joined so all must match. `None` when nothing is left.
pub fn fts_query(q: &str) -> Option<String> {
    let q: String = q.chars().take(MAX_QUERY).collect();
    let terms: Vec<String> = q
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|t| !t.is_empty())
        .take(MAX_TERMS)
        .map(|t| format!("\"{}\"", t.replace('"', "")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(v: &[Section]) -> Vec<&str> {
        v.iter().map(|s| s.key.as_str()).collect()
    }

    #[test]
    fn markdown_splits_by_heading_with_stable_keys() {
        let md = "---\ntitle: x\n# not a heading\n---\nIntro.\n\n# Install\nRun it.\n\n## On macOS\nbrew.\n\n```sh\n# a comment, not a heading\n```\n\n## On Linux\napt.\n\nUsage\n=====\nCall it.\n\n## On macOS\nAgain.\n\n## a/b #c\nx\n";
        let s = sections("0/docs/x.md", md, true);
        assert_eq!(
            keys(&s),
            [
                "0/docs/x.md",
                "0/docs/x.md#Install",
                "0/docs/x.md#Install/On macOS",
                "0/docs/x.md#Install/On Linux",
                "0/docs/x.md#Usage",
                "0/docs/x.md#Usage/On macOS",
                "0/docs/x.md#Usage/a%2Fb %23c",
            ]
        );
        assert_eq!(s[0].title, "Install", "the first top heading names the document");
        assert!(s[0].text.contains("title: x") && s[0].text.contains("Intro."), "front matter and the intro stay in the document");
        assert!(s[2].text.contains("# a comment, not a heading"), "fenced code is text: {:?}", s[2].text);
        assert_eq!(s[4].text.trim(), "Call it.", "a setext heading");
        let again = sections("0/d.md", "# A\nx\n# A\ny\n", true);
        assert_eq!(keys(&again), ["0/d.md", "0/d.md#A", "0/d.md#A~2"]);
        let plain = sections("0/src/main.rs", "fn main() {}\n# not markdown", false);
        assert_eq!((plain.len(), plain[0].title.as_str()), (1, "main.rs"));
        let no_heads = sections("0/n.md", "just text", true);
        assert_eq!((no_heads.len(), no_heads[0].title.as_str(), no_heads[0].text.as_str()), (1, "n.md", "just text"));
        let fence_tilde = sections("0/f.md", "~~~~\n# x\n~~~\n# y\n~~~~\n# Real\n", true);
        assert_eq!(keys(&fence_tilde), ["0/f.md", "0/f.md#Real"], "a shorter fence does not close a longer one");
        let empty = sections("0/e.md", "#\nbody\n#hashtag\n", true);
        assert_eq!(keys(&empty), ["0/e.md", "0/e.md#(untitled)"], "`#hashtag` is not a heading");
        let long = format!("# {}\nx\n", "h".repeat(600));
        let s = sections("0/l.md", &long, true);
        assert!(s[1].key.len() <= MAX_KEY, "{}", s[1].key.len());
        let many: String = (0..MAX_SECTIONS + 50).map(|i| format!("# H{i}\nx\n")).collect();
        assert_eq!(sections("0/m.md", &many, true).len(), MAX_SECTIONS + 1);
    }

    #[test]
    fn only_plain_text_files_that_are_not_secrets_are_read() {
        for n in [".env", ".env.local", "id_rsa", "id_ed25519.pub", "server.PEM", "x.key", "credentials.json", ".netrc", "a.p12"] {
            assert!(secret_name(n), "{n}");
        }
        for n in ["README.md", "keys.md", "environment.rst", "identity.txt"] {
            assert!(!secret_name(n), "{n}");
        }
        assert!(walk_dir("docs") && !walk_dir(".git") && !walk_dir("node_modules") && !walk_dir(".hidden"));
        assert_eq!(unreadable(b"ab\0c"), Some("binary"));
        assert_eq!(unreadable(&[0xff, 0xfe, b'a']), Some("not UTF-8"));
        assert_eq!(unreadable(b"plain"), None);
        assert_eq!(normalize("\u{feff}a\r\nb\rc"), "a\nb\nc");
        assert_eq!(hash(&normalize("a\r\nb")), hash("a\nb"), "line ends do not change the version");
        assert!(is_markdown("X.MD") && !is_markdown("x.rs"));
    }

    #[test]
    fn a_search_never_passes_fts_syntax_through() {
        assert_eq!(fts_query("max_tis_per_query").as_deref(), Some("\"max_tis_per_query\""));
        assert_eq!(
            fts_query("scheduler NEAR(\"x\" y) title:* OR -z").as_deref(),
            Some("\"scheduler\" \"NEAR\" \"x\" \"y\" \"title\" \"OR\" \"z\"")
        );
        assert_eq!(fts_query("  ** :: \"\" "), None);
        assert_eq!(fts_query(&"a ".repeat(100)).map(|q| q.matches('"').count() / 2), Some(MAX_TERMS));
    }
}
