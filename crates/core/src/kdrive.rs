//! Google Docs and Drive folders read through the owner's Drive connector
//! (#15 slice 3b): the pure parts.
//!
//! Hangar plans every call it needs (tool and exact input), its approver
//! allows only those, and Hangar parses the connector's own answers. This
//! module names the tools, builds the inputs, reads the answers and decides
//! which files are documents. Field names are those of the claude.ai Google
//! Drive connector (checked 2026-12-17): `id`, `title`, `mimeType`,
//! `modifiedTime`, `trashed`, and `nextPageToken` on a listing with more.

use serde_json::{Value, json};

/// The connector tools Hangar uses, by their own name.
pub const METADATA: &str = "get_file_metadata";
pub const SEARCH: &str = "search_files";
pub const READ: &str = "read_file_content";

/// Files listed in one folder, at most (one page).
pub const MAX_LISTED: u32 = 100;
/// Documents read in one refresh, at most; the rest come at the next.
pub const MAX_READS: usize = 25;
/// The largest text kept for one document (what fits the reading model).
pub const MAX_TEXT: usize = 400 * 1024;
/// What Claude Code may return from one tool call, in tokens: about
/// [`MAX_TEXT`] of text, so a larger answer is cut and refused, never kept.
pub const MAX_MCP_OUTPUT_TOKENS: u32 = 100_000;

pub const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
pub const DOC_MIME: &str = "application/vnd.google-apps.document";

/// The full names of the three tools, all from one connector server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveTools {
    pub metadata: String,
    pub search: String,
    pub read: String,
}

impl DriveTools {
    /// In a fixed order, for the owner's approval signature.
    pub fn names(&self) -> [&str; 3] {
        [&self.metadata, &self.search, &self.read]
    }
}

/// The three tools in a connector's `read` level, by full name
/// (`mcp__<server>__<tool>`), all from the same server.
pub fn drive_tools(connector: &str, read_level: &[String]) -> Result<DriveTools, String> {
    let find = |name: &str| -> Result<String, String> {
        let mut found = read_level.iter().filter(|t| {
            t.strip_prefix("mcp__").and_then(|r| r.rsplit_once("__")).is_some_and(|(server, tool)| !server.is_empty() && tool == name)
        });
        match (found.next(), found.next()) {
            (Some(t), None) => Ok(t.clone()),
            (Some(_), Some(_)) => Err(format!("connector `{connector}` lists more than one `{name}` tool under `read`; keep one")),
            (None, _) => Err(format!(
                "connector `{connector}` must list its Drive tool `{name}` (as mcp__<server>__{name}) under `read` for Hangar to read Google Docs"
            )),
        }
    };
    let t = DriveTools { metadata: find(METADATA)?, search: find(SEARCH)?, read: find(READ)? };
    let server = |n: &str| n.rsplit_once("__").map(|(s, _)| s.to_string()).unwrap_or_default();
    if server(&t.metadata) != server(&t.search) || server(&t.search) != server(&t.read) {
        return Err(format!("connector `{connector}`: `{METADATA}`, `{SEARCH}` and `{READ}` must come from the same server"));
    }
    Ok(t)
}

/// A Drive file or folder id: letters, digits, `-` and `_`, at most 128.
pub fn drive_id(id: &str) -> Result<(), String> {
    if (1..=128).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        Ok(())
    } else {
        Err(format!("`{id}` is not a Drive id (letters, digits, - and _ only)"))
    }
}

/// The exact input of each call.
pub fn metadata_input(id: &str) -> Value {
    json!({ "fileId": id, "excludeContentSnippets": true })
}

pub fn listing_input(folder: &str) -> Value {
    json!({ "query": format!("parentId = '{folder}' and trashed = false"), "pageSize": MAX_LISTED, "excludeContentSnippets": true })
}

pub fn read_input(id: &str) -> Value {
    json!({ "fileId": id })
}

/// A file's title, from the connector (outside text, #8): narrowed at the
/// boundary to one line, no control or hidden characters, at most 200
/// characters. Shown escaped; in indexed text it is fenced like the rest.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Title(String);

impl Title {
    pub fn parse(raw: &str) -> Self {
        let one_line: String =
            raw.chars().map(|c| if c.is_control() { ' ' } else { c }).filter(|c| !crate::kindex::hidden_char(*c)).take(200).collect();
        Title(one_line.split_whitespace().collect::<Vec<_>>().join(" "))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// One file as Drive describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub id: String,
    pub title: Title,
    pub mime: String,
    /// The version Hangar compares: `modifiedTime`.
    pub modified: String,
    pub trashed: bool,
}

fn file(v: &Value) -> Option<File> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let id = s("id")?;
    drive_id(&id).ok()?;
    // Without a version Hangar could never tell a change: not a file it can keep.
    let modified = s("modifiedTime").filter(|m| !m.trim().is_empty())?;
    Some(File {
        id,
        title: Title::parse(&s("title").or_else(|| s("name")).unwrap_or_default()),
        mime: s("mimeType").unwrap_or_default(),
        modified,
        trashed: v.get("trashed").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// A metadata answer: the file, or `None` when it is not one.
pub fn parse_file(answer: &str) -> Option<File> {
    file(&serde_json::from_str::<Value>(answer.trim()).ok()?)
}

/// A listing answer: its files, whether Drive has more, and how many entries
/// were not files Hangar can keep (skipped, never failing the folder). `{}`
/// is an empty folder.
pub fn parse_listing(answer: &str) -> Option<(Vec<File>, bool, usize)> {
    let v: Value = serde_json::from_str(answer.trim()).ok()?;
    let obj = v.as_object()?;
    let entries = match obj.get("files") {
        None => vec![],
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return None,
    };
    let files: Vec<File> = entries.iter().filter_map(file).collect();
    let bad = entries.len() - files.len();
    let more = obj.get("nextPageToken").and_then(Value::as_str).is_some_and(|t| !t.is_empty());
    Some((files, more, bad))
}

/// Whether a file is a document Hangar indexes: `Ok(markdown)`, or the kind
/// it skips (shown to the owner, counted).
pub fn indexable(f: &File) -> Result<bool, &'static str> {
    let md = f.title.as_str().to_ascii_lowercase().ends_with(".md");
    match f.mime.as_str() {
        DOC_MIME => Ok(true),
        "text/markdown" | "text/x-markdown" => Ok(true),
        m if m.starts_with("text/") => Ok(md),
        "application/vnd.google-apps.spreadsheet" => Err("Sheets"),
        "application/vnd.google-apps.presentation" => Err("Slides"),
        "application/pdf" => Err("PDFs"),
        "application/vnd.google-apps.shortcut" => Err("shortcuts"),
        FOLDER_MIME => Err("folders"),
        _ => Err("other files"),
    }
}

/// Notices Claude Code puts in place of an answer it cut or saved elsewhere.
const CUT: &[&str] = &["exceeds maximum allowed tokens", "output too large", "saved to file", "tool-results/", "[truncated]"];

/// The text of a read answer, or why it is not the whole document. The
/// connector answers `{"fileContent", "title", "viewUrl"}` (checked
/// 2026-12-17); `content` or `text` are taken too, and plain text as is.
pub fn read_text(answer: &str) -> Result<String, String> {
    // Claude Code's notice is the answer's first or last line (in place of it,
    // or after a cut); a document that mentions these words inside is read.
    let edge = |l: Option<&str>| l.map(str::to_ascii_lowercase).unwrap_or_default();
    let (first, last) = (edge(answer.trim().lines().next()), edge(answer.trim().lines().last()));
    if let Some(m) = CUT.iter().find(|m| first.contains(*m) || last.contains(*m)) {
        return Err(format!("the connector's answer was cut or saved elsewhere ({m}): not indexed"));
    }
    let text = match serde_json::from_str::<Value>(answer.trim()) {
        Ok(Value::Object(o)) => match ["fileContent", "content", "text"].iter().find_map(|k| o.get(*k).and_then(Value::as_str)) {
            Some(t) => t.to_string(),
            None => return Err("the connector's answer has no text".into()),
        },
        _ => answer.to_string(),
    };
    if text.len() > MAX_TEXT {
        return Err(format!("the document is larger than {} KB: not indexed", MAX_TEXT / 1024));
    }
    Ok(crate::kindex::normalize(&text))
}

/// Whether an error answer says this file is gone or no longer shared: its
/// copy is removed (confidentiality before keeping text). The connector
/// answers `Item not found: <id>.` (checked 2026-12-17); the error must name
/// the file, so "connector not found" or an outage never removes anything.
pub fn gone(error: &str, id: &str) -> bool {
    let e = error.to_ascii_lowercase();
    error.contains(id) && ["not found", "notfound", "does not exist", "was deleted"].iter().any(|m| e.contains(m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_tools_come_from_the_connectors_read_level_and_one_server() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let ok = drive_tools(
            "gdrive",
            &l(&[
                "mcp__claude_ai_Google_Drive__get_file_metadata",
                "mcp__claude_ai_Google_Drive__search_files",
                "mcp__claude_ai_Google_Drive__read_file_content",
            ]),
        )
        .expect("found");
        assert_eq!(ok.read, "mcp__claude_ai_Google_Drive__read_file_content");
        assert_eq!(ok.names()[0], "mcp__claude_ai_Google_Drive__get_file_metadata");
        let missing = drive_tools("gdrive", &l(&["mcp__d__get_file_metadata", "mcp__d__search_files"])).expect_err("no read");
        assert!(missing.contains("read_file_content"), "{missing}");
        let mixed = drive_tools("gdrive", &l(&["mcp__a__get_file_metadata", "mcp__a__search_files", "mcp__b__read_file_content"]));
        assert!(mixed.expect_err("two servers").contains("same server"));
        let twice = drive_tools("gdrive", &l(&["mcp__a__get_file_metadata", "mcp__b__get_file_metadata"]));
        assert!(twice.expect_err("twice").contains("more than one"));
        assert!(drive_tools("gdrive", &l(&["Bash(get_file_metadata)", "mcp____read_file_content"])).is_err(), "only mcp tool names");
    }

    #[test]
    fn ids_and_inputs_are_exact() {
        assert!(drive_id("1AbC-x_9").is_ok());
        for bad in ["", "a b", "a'b", "a/b", &"x".repeat(129)] {
            assert!(drive_id(bad).is_err(), "{bad}");
        }
        assert_eq!(listing_input("F1")["query"], "parentId = 'F1' and trashed = false");
        assert_eq!(metadata_input("D1"), json!({ "fileId": "D1", "excludeContentSnippets": true }));
        assert_eq!(read_input("D1"), json!({ "fileId": "D1" }));
    }

    #[test]
    fn drives_answers_are_read_by_hangar() {
        // As the claude.ai connector answered on 2026-12-17 (fields trimmed).
        let one = r#"{"id":"1OZd","title":"Notes\u202e - sync\nup","mimeType":"application/vnd.google-apps.document","modifiedTime":"2026-12-16T12:19:04.179Z","trashed":false,"viewUrl":"https://docs.google.com/document/d/1OZd/edit"}"#;
        let f = parse_file(one).expect("file");
        assert_eq!((f.id.as_str(), f.title.as_str(), f.modified.as_str()), ("1OZd", "Notes - sync up", "2026-12-16T12:19:04.179Z"));
        assert!(Title::default().is_empty() && Title::parse("  a\n\tb  ").as_str() == "a b");
        assert!(parse_file(r#"{"id":"x","title":"t"}"#).is_none(), "no version, not a file Hangar can keep");
        assert_eq!(indexable(&f), Ok(true));
        assert!(parse_file("not json").is_none() && parse_file(r#"{"id":"a b"}"#).is_none());
        let (files, more, bad) = parse_listing(&format!(r#"{{"files":[{one},{{"id":"a b"}}],"nextPageToken":"x"}}"#)).expect("listing");
        assert!(files.len() == 1 && more && bad == 1, "a bad entry is skipped, not the folder");
        assert_eq!(parse_listing("{}"), Some((vec![], false, 0)), "an empty folder");
        assert!(parse_listing(r#"{"files":"x"}"#).is_none() && parse_listing("[]").is_none());
        let kind = |mime: &str, title: &str| indexable(&File { mime: mime.into(), title: Title::parse(title), ..f.clone() });
        assert_eq!(kind("text/plain", "notes.md"), Ok(true));
        assert_eq!(kind("text/plain", "notes.txt"), Ok(false));
        assert_eq!(kind("text/markdown", "x"), Ok(true));
        assert_eq!(kind("application/pdf", "x"), Err("PDFs"));
        assert_eq!(kind("application/vnd.google-apps.spreadsheet", "x"), Err("Sheets"));
        assert_eq!(kind("application/vnd.google-apps.presentation", "x"), Err("Slides"));
        assert_eq!(kind("application/vnd.google-apps.shortcut", "x"), Err("shortcuts"));
        assert_eq!(kind(FOLDER_MIME, "x"), Err("folders"));
        assert_eq!(kind("image/png", "x"), Err("other files"));
    }

    #[test]
    fn a_cut_answer_is_never_the_whole_document() {
        assert_eq!(read_text("# Release\nSteps\u{200b}.").as_deref(), Ok("# Release\nSteps."));
        assert_eq!(read_text(r##"{"content":"# A\nb"}"##).as_deref(), Ok("# A\nb"));
        // As the claude.ai connector answered on 2026-12-17.
        let real = r##"{"fileContent":"# Notes\nsync up","title":"Notes","viewUrl":"https://docs.google.com/document/d/x/edit"}"##;
        assert_eq!(read_text(real).as_deref(), Ok("# Notes\nsync up"));
        assert!(read_text(r#"{"other":1}"#).is_err());
        for cut in [
            "Error: MCP tool \"read_file_content\" response (120000 tokens) exceeds maximum allowed tokens (100000)",
            "Output too large (2.1MB). Full output saved to: /tmp/x/tool-results/abc.txt",
        ] {
            assert!(read_text(cut).expect_err("cut").contains("not indexed"), "{cut}");
        }
        assert!(read_text(&"x".repeat(MAX_TEXT + 1)).expect_err("large").contains("larger than 400 KB"));
        let inside = format!("Intro\nThe log is saved to file at night.\n{}", "words ".repeat(400));
        assert!(read_text(&inside).is_ok(), "a document may say it");
        let cut_long = format!("{}\n[truncated]", "words ".repeat(4000));
        assert!(read_text(&cut_long).is_err(), "a long answer cut at the end");
        assert!(gone("Item not found: 1AbC. Ensure the ID is properly formatted", "1AbC"));
        assert!(!gone("Connector not found", "1AbC") && !gone("HTTP 404 for request 1AbC-x", "9") && !gone("Rate limit exceeded", "1AbC"));
    }
}
