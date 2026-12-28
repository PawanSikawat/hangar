//! Notion pages read through the owner's Notion connector (#90 slices 3 and 4): the pure parts.
//!
//! As for Drive and Confluence, Hangar plans every call (tool and exact input), its approver allows only those,
//! and Hangar parses the connector's own answers. Shapes are those of the claude.ai Notion connector, captured
//! 2026-12-28 (`knotion/fixtures`, `.agents/rules/security.md`):
//! - `notion-fetch` answers JSON: `title`, `url`, `metadata.type`, `page_last_edited_at`, and `text`, which holds the
//!   page as tagged Notion-flavored Markdown: `<page url="…" [deleted]>`, `<properties>`, then `<content>…</content>`
//!   (or `<blank-page>`). The text starts with an "as of <time>" line that changes at every read: it is never hashed;
//! - a child page is a `<page url="…">Title</page>` block in its parent's content, and it is the only way to tell
//!   which page is under which: a child's own answer leaves `<ancestor-path>` empty and names its parent by title;
//! - a missing page is an error `{"code":"object_not_found","message":"Could not find page with ID: …"}`; a trashed
//!   page still answers, with the `deleted` attribute and a `<blank-page>`;
//! - bold arrives as `<b>`.
//!
//! Not yet seen (never invented): a truncated page, a database inside a page, unknown blocks. They are handled from
//! the tool's documented fields (`truncated`, `unknown_block_count`, `unknown_block_ids`, `<database>`,
//! `<data-source>`, `<unknown>`), conservatively: a truncated page is never indexed, the rest is counted and marked.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::kdrive::Title;
use crate::page::{Provider, parse_id};

/// The connector tool Hangar reads pages with, by its own name.
pub const FETCH: &str = "notion-fetch";

/// Pages followed under a tree's root, at most.
pub const MAX_PAGES: usize = 1000;
/// How deep a tree is followed.
pub const MAX_DEPTH: usize = 10;
/// Tag nesting Hangar follows; deeper fails the page.
const MAX_NESTING: usize = 100;
/// A table's rows and columns kept; the rest are counted on a visible line.
const MAX_ROWS: usize = 200;
const MAX_COLUMNS: usize = 20;
/// The converter's version, in every page version: a change re-reads pages.
pub const CONVERTER: &str = "n1";

/// The full name of the tool a source needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotionTools {
    pub fetch: String,
}

impl NotionTools {
    /// In a fixed order, for the owner's approval signature.
    pub fn names(&self) -> Vec<&str> {
        vec![self.fetch.as_str()]
    }
}

/// The tool in a connector's `read` level, by full name (`mcp__<server>__notion-fetch`).
pub fn notion_tools(connector: &str, read_level: &[String]) -> Result<NotionTools, String> {
    let mut found = read_level.iter().filter(|t| {
        t.strip_prefix("mcp__").and_then(|r| r.rsplit_once("__")).is_some_and(|(server, tool)| !server.is_empty() && tool == FETCH)
    });
    match (found.next(), found.next()) {
        (Some(t), None) => Ok(NotionTools { fetch: t.clone() }),
        (Some(_), Some(_)) => Err(format!("connector `{connector}` lists more than one `{FETCH}` tool under `read`; keep one")),
        (None, _) => Err(format!(
            "connector `{connector}` must list its Notion tool `{FETCH}` (as mcp__<server>__{FETCH}) under `read` for Hangar to read Notion"
        )),
    }
}

/// A page id as sources and the contract name it: dashed and lowercase. Accepts the id (dashed or not) and a page
/// address (`app.notion.com/p/…`, `notion.so`, `*.notion.site`); refuses a view or a database.
pub fn page_id(raw: &str) -> Result<String, String> {
    parse_id(Provider::Notion, raw)
}

/// An id the way the connector's calls take it: 32 hex characters, no dashes (as captured).
pub fn plain(id: &str) -> String {
    id.chars().filter(|c| *c != '-').collect()
}

/// The exact input of a read.
pub fn fetch_input(id: &str, workspace: Option<&str>) -> Value {
    let mut v = json!({ "id": plain(id) });
    if let Some(w) = workspace {
        v["workspace"] = Value::from(w);
    }
    v
}

/// The exact input of a read of the page as it was at `time` (`notion-view-version`).
pub fn view_version_input(id: &str, time: &str, workspace: Option<&str>) -> Value {
    let mut v = json!({ "page": plain(id), "time": time });
    if let Some(w) = workspace {
        v["workspace"] = Value::from(w);
    }
    v
}

/// What `notion-view-version` answers (`{type, properties: {title}, content, truncated}`), as the title and the text
/// Hangar compares: the same conversion as a read, so the text of a version equals the text read when it was current.
pub fn parse_view_version(answer: &str) -> Result<(String, String), String> {
    let v: Value = serde_json::from_str(answer.trim()).map_err(|_| "the connector's answer was not JSON".to_string())?;
    if v.get("type").and_then(Value::as_str) != Some("page") {
        return Err("the connector did not answer a page".into());
    }
    if v.get("truncated").and_then(Value::as_bool) != Some(false) {
        return Err("the connector cut the page's version short, or did not say it did not".into());
    }
    let content = v.get("content").and_then(Value::as_str).ok_or("the version has no content")?;
    let title = Title::parse(v.pointer("/properties/title").and_then(Value::as_str).unwrap_or_default());
    let converted = convert_raw(content)?;
    Ok((title.as_str().to_string(), crate::page::normalize(&converted.markdown)))
}

/// Notion turns a bare web address in written text into a link (`[url](url)`, with the target percent-encoded where
/// it has to be; seen 2026-12-28 on an address with odd characters). A read-back is compared with the written text
/// after this, so Notion's own rewrite is not reported as someone's edit.
pub fn without_autolinks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("[http") {
        let (head, tail) = rest.split_at(at);
        out.push_str(head);
        let line = tail.split('\n').next().unwrap_or_default();
        let linked = line.find("](").and_then(|m| {
            let label = &line[1..m];
            let target = line[m + 2..].split(')').next()?;
            let after = m + 2 + target.len() + 1;
            (percent_decoded(target).as_deref() == Some(label.replace('\\', "").as_str()) && line.len() >= after).then_some((label, after))
        });
        match linked {
            Some((label, after)) => {
                out.push_str(label);
                rest = &tail[after..];
            }
            None => {
                out.push('[');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn percent_decoded(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A page's version for its text: the converter's version and the SHA-256 of title and text. A read gives no
/// version of its own, and the "as of" time of an answer is not part of the text.
pub fn text_version(text: &str) -> String {
    format!("{CONVERTER}:{}", crate::kindex::hash(text))
}

/// Whether an error answer says exactly that this page does not exist (or is no longer shared with the owner):
/// the code `object_not_found`, naming this page. An outage, a rate limit or a refusal never says it.
pub fn gone(error: &str, id: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(error.trim()) else { return false };
    if v.get("code").and_then(Value::as_str) != Some("object_not_found") {
        return false;
    }
    let message = v.get("message").and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase();
    let dashed = page_id(id).unwrap_or_else(|_| id.to_string()).to_ascii_lowercase();
    message.contains(&dashed) || message.contains(&plain(&dashed))
}

/// Whether an error answer is a client error the service reports as such (a structured `validation_error`): what
/// the write provider takes as "nothing was written".
pub fn is_validation_error(error: &str) -> bool {
    serde_json::from_str::<Value>(error.trim()).ok().is_some_and(|v| {
        v.get("code").and_then(Value::as_str) == Some("validation_error")
            && v.pointer("/additional_data/tool_error_class").and_then(Value::as_str) == Some("validation")
            && v.pointer("/additional_data/tool_error_retryable").and_then(Value::as_str) == Some("false")
    })
}

/// A child page listed in its parent's content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Child {
    pub id: String,
    pub title: Title,
}

/// What a page's content converted to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Converted {
    /// Plain Markdown, child pages left out (they are in `children`).
    pub markdown: String,
    pub children: Vec<Child>,
    /// What was not turned into text, by kind (`databases`, …).
    pub skipped: BTreeMap<String, usize>,
    /// Tags whose meaning plain Markdown cannot keep (a callout's look, a mention, an embed): the text is still
    /// there, but writing it back would lose them.
    pub lossy: BTreeSet<String>,
}

/// One page as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub id: String,
    pub title: Title,
    /// The page is in the trash (`deleted`).
    pub deleted: bool,
    pub url: Option<String>,
    /// When the page was last edited (`page_last_edited_at`): the time of the version that was read, which is the time
    /// `notion-restore-version` takes to go back to it (the answer's "as of" is the same time).
    pub edited_at: Option<String>,
    /// The parent's title, which is all a child's answer says of its parent (`path`).
    pub parent_title: Option<String>,
    pub converted: Converted,
    /// Blocks the connector says it did not return.
    pub unknown_blocks: usize,
}

fn attrs_of(tag: &str) -> Vec<(String, String)> {
    parse_tag(tag).map(|t| t.attrs).unwrap_or_default()
}

/// A `notion-fetch` answer for a page.
pub fn parse_fetch(answer: &str) -> Result<Fetched, String> {
    parse_fetch_as(answer, true)
}

/// [`parse_fetch`] with the page's text as Notion has it (links and code as they are, `<b>` as bold): for a page Hangar
/// writes to, where what is shown, hashed and read back must be what the page holds. That text is for the owner's
/// diff, never indexed or served to a run.
pub fn parse_fetch_raw(answer: &str) -> Result<Fetched, String> {
    parse_fetch_as(answer, false)
}

fn parse_fetch_as(answer: &str, safe: bool) -> Result<Fetched, String> {
    let v: Value = serde_json::from_str(answer.trim()).map_err(|_| {
        "the connector's answer was not JSON (cut because the page is too large for one read, saved elsewhere, or nested too deep): not indexed"
            .to_string()
    })?;
    let kind = v.pointer("/metadata/type").and_then(Value::as_str).unwrap_or_default();
    if kind != "page" {
        return Err(format!("the connector answered a {}, not a page", if kind.is_empty() { "thing it did not name" } else { kind }));
    }
    if v.get("truncated").and_then(Value::as_bool) == Some(true) {
        return Err("Notion cut the page short (it is too long to return whole): not indexed".into());
    }
    let unknown_blocks = v
        .get("unknown_block_count")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .or_else(|| v.get("unknown_block_ids").and_then(Value::as_array).map(Vec::len))
        .unwrap_or(0);
    let text = v.get("text").and_then(Value::as_str).ok_or("the connector's answer has no page text")?;
    let title = Title::parse(v.get("title").and_then(Value::as_str).unwrap_or_default());
    // The outer tag: the first `<page url=…>` at the start of a line after the "as of" line.
    let open = text.find("\n<page url=\"").ok_or("the connector's answer has no page")? + 1;
    let tag_end = text[open..].find('>').ok_or("the connector's page tag is not closed")? + open;
    let tag = &text[open..=tag_end];
    let attrs = attrs_of(tag);
    let url = attrs.iter().find(|(k, _)| k == "url").map(|(_, v)| v.clone()).ok_or("the connector's page has no address")?;
    let id = page_id(&url).map_err(|_| "the connector's page address is not a Notion page".to_string())?;
    if let Some(j) = v.get("url").and_then(Value::as_str)
        && page_id(j).as_deref() != Ok(id.as_str())
    {
        return Err("the connector's answer names two different pages".into());
    }
    let deleted = attrs.iter().any(|(k, _)| k == "deleted");
    let rest = &text[tag_end + 1..];
    let content = match (rest.find("<content>"), rest.rfind("</content>")) {
        (Some(a), Some(b)) if a < b => &rest[a + "<content>".len()..b],
        // A page with nothing in it, or one in the trash.
        _ if rest.contains("<blank-page>") => "",
        _ => return Err("the connector's page has no content section".into()),
    };
    let converted = convert_with(content, safe)?;
    let parent_title = v.get("path").and_then(Value::as_str).map(|p| Title::parse(p).as_str().to_string()).filter(|p| !p.is_empty());
    // Kept as written (to the millisecond); it must be an RFC 3339 time, or no version can be named from it.
    let edited_at = v
        .get("page_last_edited_at")
        .and_then(Value::as_str)
        .filter(|t| chrono::DateTime::parse_from_rfc3339(t).is_ok())
        .map(str::to_string);
    Ok(Fetched { id, title, deleted, url: Some(url), edited_at, parent_title, converted, unknown_blocks })
}

/// The page as one indexed document: its title on top, then its text, then what was left out, in plain words.
pub fn page_markdown(f: &Fetched) -> Result<String, String> {
    let mut text = if f.title.is_empty() { String::new() } else { format!("# {}\n\n", escape(f.title.as_str())) };
    text.push_str(f.converted.markdown.trim());
    text.push('\n');
    if !f.converted.children.is_empty() {
        text.push('\n');
        for c in &f.converted.children {
            text.push_str(&format!("- [page: {}]\n", escape(c.title.as_str())));
        }
    }
    for (kind, n) in &f.converted.skipped {
        text.push_str(&format!("\n[{n} {kind} not indexed]\n"));
    }
    if f.unknown_blocks > 0 {
        text.push_str(&format!("\n[{} blocks the connector did not return]\n", f.unknown_blocks));
    }
    if text.len() > crate::kdrive::MAX_TEXT {
        return Err(format!("the page is larger than {} KB: not indexed", crate::kdrive::MAX_TEXT / 1024));
    }
    Ok(crate::kindex::normalize(&text))
}

// ---- the converter ----------------------------------------------------------------------------------------------

/// Tags Notion-flavored Markdown has; anything else in angle brackets is text.
const TAGS: &[&str] = &[
    "b",
    "strong",
    "i",
    "em",
    "s",
    "del",
    "strike",
    "u",
    "code",
    "span",
    "mark",
    "br",
    "callout",
    "details",
    "summary",
    "columns",
    "column",
    "synced_block",
    "synced_block_reference",
    "table",
    "colgroup",
    "col",
    "tr",
    "td",
    "th",
    "page",
    "database",
    "data-source",
    "unknown",
    "mention-user",
    "mention-page",
    "mention-date",
    "mention-database",
    "mention-agent",
    "mention-link-preview",
    "image",
    "file",
    "pdf",
    "video",
    "audio",
    "page-icon",
    "empty-block",
    "toc",
    "equation",
    "meeting-notes",
    "transcript",
    "notes",
];

/// Tags that plain Markdown keeps whole (so they are not `lossy`).
const LOSSLESS: &[&str] = &["b", "strong", "i", "em", "s", "del", "strike", "code", "br", "empty-block", "page", "summary"];

struct Tag {
    name: String,
    attrs: Vec<(String, String)>,
    close: bool,
    self_close: bool,
}

/// A tag at the start of `s` (`<name attrs>`, `</name>`, `<name/>`), when it is one of [`TAGS`]; its length.
fn tag_at(s: &str) -> Option<(Tag, usize)> {
    // A tag is on one line and short: a longer one is text, so a line of `<` cannot make the scan quadratic.
    let end = s[..window(s, MAX_TAG)].split('\n').next().unwrap_or_default().find('>')?;
    let t = parse_tag(&s[..=end])?;
    Some((t, end + 1))
}

/// Whether `s` (what follows a `<`) begins with the name of one of [`TAGS`].
fn starts_a_tag_name(s: &str) -> bool {
    let s = s.strip_prefix('/').unwrap_or(s);
    let n = s.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))).unwrap_or(s.len());
    TAGS.contains(&&s[..n])
}

fn parse_tag(s: &str) -> Option<Tag> {
    let inner = s.strip_prefix('<')?.strip_suffix('>')?;
    if inner.contains('\n') {
        return None;
    }
    let (close, inner) = match inner.strip_prefix('/') {
        Some(r) => (true, r),
        None => (false, inner),
    };
    let (inner, self_close) = match inner.strip_suffix('/') {
        Some(r) if !close => (r, true),
        _ => (inner, false),
    };
    let name_len = inner.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))).unwrap_or(inner.len());
    let name = &inner[..name_len];
    if name.is_empty() || !name.starts_with(|c: char| c.is_ascii_alphabetic()) || !TAGS.contains(&name) {
        return None;
    }
    let mut attrs = Vec::new();
    let mut rest = inner[name_len..].trim_start();
    if close {
        return rest.is_empty().then(|| Tag { name: name.into(), attrs, close, self_close: false });
    }
    while !rest.is_empty() {
        let k_len = rest.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))).unwrap_or(rest.len());
        if k_len == 0 {
            return None;
        }
        let key = &rest[..k_len];
        rest = &rest[k_len..];
        if let Some(r) = rest.strip_prefix('=') {
            let quote = r.chars().next().filter(|q| matches!(q, '"' | '\''))?;
            let r = &r[1..];
            let q_end = r.find(quote)?;
            attrs.push((key.to_string(), r[..q_end].to_string()));
            rest = r[q_end + 1..].trim_start();
        } else {
            attrs.push((key.to_string(), String::new()));
            rest = rest.trim_start();
        }
    }
    Some(Tag { name: name.into(), attrs, close, self_close })
}

/// The longest tag or link target Hangar looks for the end of.
const MAX_TAG: usize = 2048;

/// `s`'s first `n` bytes, cut at a character boundary: how far a scan may look.
fn window(s: &str, n: usize) -> usize {
    let mut end = n.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    end
}

enum Ev<'a> {
    /// A `<` that starts the name of a Notion tag but is no tag Hangar could read (no `>` within the window, on the line, or
    /// attributes it does not know): the block it is part of must not be taken for plain text.
    Odd,
    Text(&'a str),
    /// Verbatim: code, never read for tags or links.
    Code(&'a str),
    Tag(Tag, bool),
}

/// The text cut into text, code and tags. A tag is only a tag when it is one Notion has and is not escaped; it
/// counts as at a line start when only blanks come before it on its line.
fn tokenize(s: &str) -> Vec<Ev<'_>> {
    let b = s.as_bytes();
    let (mut out, mut i, mut text_from) = (Vec::new(), 0, 0);
    let mut line_start = true;
    macro_rules! flush {
        ($to:expr) => {
            if text_from < $to {
                out.push(Ev::Text(&s[text_from..$to]));
            }
        };
    }
    while i < b.len() {
        match b[i] {
            b'\n' => {
                line_start = true;
                i += 1;
            }
            b' ' | b'\t' => i += 1,
            b'\\' => {
                // An escaped character is text.
                i += 1;
                if i < b.len() {
                    i += s[i..].chars().next().map_or(1, char::len_utf8);
                }
                line_start = false;
            }
            b'`' => {
                let run = b[i..].iter().take_while(|c| **c == b'`').count();
                let fence = line_start && run >= 3;
                // A fenced block ends at a line that starts with the same fence; code spans at the same run.
                let close = if fence {
                    let mut at = i + run;
                    let mut found = None;
                    while let Some(nl) = s[at..].find('\n') {
                        let line_at = at + nl + 1;
                        if s[line_at..].trim_start_matches([' ', '\t']).starts_with(&"`".repeat(run)) {
                            found = Some(s[line_at..].find('\n').map_or(s.len(), |e| line_at + e));
                            break;
                        }
                        at = line_at;
                    }
                    found.or(Some(s.len()))
                } else {
                    // A span ends on its own line.
                    let line = s[i + run..i + run + window(&s[i + run..], MAX_TAG)].split('\n').next().unwrap_or_default();
                    line.find(&"`".repeat(run)).map(|p| i + run + p + run)
                };
                match close {
                    Some(end) => {
                        flush!(i);
                        out.push(Ev::Code(&s[i..end]));
                        i = end;
                        text_from = end;
                    }
                    None => i += run,
                }
                line_start = false;
            }
            b'<' => match tag_at(&s[i..]) {
                Some((t, n)) => {
                    flush!(i);
                    // What an equation holds is LaTeX, whose `<` is no tag: it is text up to the closing tag.
                    let equation = t.name == "equation" && !t.close && !t.self_close;
                    out.push(Ev::Tag(t, line_start));
                    i += n;
                    if equation && let Some(e) = s[i..].find("</equation>") {
                        out.push(Ev::Text(&s[i..i + e]));
                        i += e;
                    }
                    text_from = i;
                }
                None => {
                    if starts_a_tag_name(&s[i + 1..]) {
                        flush!(i);
                        out.push(Ev::Odd);
                        text_from = i;
                    }
                    i += 1;
                    line_start = false;
                }
            },
            _ => {
                i += s[i..].chars().next().map_or(1, char::len_utf8);
                line_start = false;
            }
        }
    }
    flush!(s.len());
    out
}

#[derive(Default)]
struct Frame {
    name: String,
    attrs: Vec<(String, String)>,
    buf: String,
    /// A `page` tag that opened a line: a child page, not text that looks like one.
    block: bool,
    summary: Option<String>,
    rows: Vec<Vec<String>>,
    cells: Vec<String>,
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Characters that would make outside text into Markdown structure inside a line.
fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in one_line(s).chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '|') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// Text with an unescaped `<` (one that did not make a tag) written as `\<`.
fn plain_text(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                o.push(c);
                if let Some(n) = chars.next() {
                    o.push(n);
                }
            }
            '<' => o.push_str("\\<"),
            _ => o.push(c),
        }
    }
    o
}

/// A bracket Hangar writes itself in a marker (`[image]`), kept apart from text's own brackets until links are judged.
const LIT_OPEN: char = '\u{e000}';
const LIT_CLOSE: char = '\u{e001}';

/// `s` with its `[` and `]` as Hangar's own markers' brackets (see [`LIT_OPEN`]).
fn lit(s: &str) -> String {
    s.replace('[', "\u{e000}").replace(']', "\u{e001}")
}

/// The longest link label, address or title Hangar reads; a longer one is no link.
const MAX_LINK: usize = 1024;

fn is_blank(c: char) -> bool {
    c.is_whitespace() || c.is_control() || crate::kindex::hidden_char(c)
}

/// A character of the private-use range: Hangar's own markers live there, so none may come from a page.
fn is_private(c: char) -> bool {
    ('\u{e000}'..='\u{f8ff}').contains(&c)
}

/// The `]` that closes the `[` at `open`, within the window, skipping escaped characters.
fn match_bracket(s: &str, open: usize) -> Option<usize> {
    let b = s.as_bytes();
    let limit = open + window(&s[open..], MAX_LINK);
    let (mut depth, mut i) = (0usize, open);
    while i < limit {
        match b[i] {
            b'\\' => i += 2,
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// An inline link's destination and where it ends (after the `)`), CommonMark's way: optional blanks, the address
/// (`<…>` or bare, balanced parentheses, backslash escapes), an optional title in quotes or parentheses, the `)`.
fn link_tail(s: &str, p: usize) -> Option<(&str, usize)> {
    let end = p + window(&s[p..], 2 * MAX_LINK);
    let skip = |mut i: usize| {
        while i < end && s[i..].chars().next().is_some_and(char::is_whitespace) {
            i += s[i..].chars().next().map_or(1, char::len_utf8);
        }
        i
    };
    let mut i = skip(p);
    let raw = if s[i..].starts_with('<') {
        let start = i + 1;
        i = start;
        loop {
            let c = s[i..end].chars().next()?;
            match c {
                '\\' => i += 1 + s[i + 1..end].chars().next()?.len_utf8(),
                '\n' | '<' => return None,
                '>' => break,
                _ => i += c.len_utf8(),
            }
        }
        let raw = &s[start..i];
        i += 1;
        raw
    } else {
        let start = i;
        let mut depth = 0;
        while i < end {
            let c = s[i..].chars().next()?;
            match c {
                '\\' => i += 1 + s[i + 1..].chars().next().map_or(0, char::len_utf8),
                '(' => {
                    depth += 1;
                    i += 1;
                }
                ')' if depth == 0 => break,
                ')' => {
                    depth -= 1;
                    i += 1;
                }
                c if is_blank(c) => break,
                c => i += c.len_utf8(),
            }
        }
        i = i.min(end);
        &s[start..i]
    };
    if raw.len() > MAX_LINK || i >= end {
        return None;
    }
    // A title needs a blank before it.
    let after = skip(i);
    let blank = after > i;
    i = after;
    if let Some(open) = s[i..end].chars().next().filter(|c| matches!(c, '"' | '\'' | '(')).filter(|_| blank) {
        let close = if open == '(' { ')' } else { open };
        i += 1;
        loop {
            let c = s[i..end].chars().next()?;
            match c {
                '\\' => i += 1 + s[i + 1..end].chars().next()?.len_utf8(),
                c if c == close => break,
                c => i += c.len_utf8(),
            }
        }
        i = skip(i + 1);
    }
    s[i..end].starts_with(')').then_some((raw, i + 1))
}

/// An address as it reads once its backslash escapes and character references are decoded (a name or number Hangar
/// does not know makes it unreadable: `None`).
fn decoded_once(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            '\\' if rest.chars().next().is_some_and(|n| n.is_ascii_punctuation()) => {
                let n = rest.chars().next()?;
                out.push(n);
                rest = &rest[1..];
            }
            '&' => match rest.find(';').filter(|e| *e <= 32) {
                Some(e) => {
                    let name = &rest[..e];
                    let ch = match name.strip_prefix('#') {
                        Some(n) => {
                            let code = match n.strip_prefix(['x', 'X']) {
                                Some(h) => u32::from_str_radix(h, 16).ok(),
                                None => n.parse().ok(),
                            };
                            code.filter(|c| *c != 0).and_then(char::from_u32)
                        }
                        None => ENTITIES.iter().find(|(n, _)| *n == name).map(|(_, c)| *c),
                    };
                    out.push(ch?);
                    rest = &rest[e + 1..];
                }
                None => out.push('&'),
            },
            c => out.push(c),
        }
    }
    Some(out)
}

/// The character references that can spell part of an address.
const ENTITIES: &[(&str, char)] = &[
    ("colon", ':'),
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("Tab", '\t'),
    ("NewLine", '\n'),
    ("lpar", '('),
    ("rpar", ')'),
    ("sol", '/'),
    ("bsol", '\\'),
    ("num", '#'),
    ("comma", ','),
    ("semi", ';'),
    ("equals", '='),
    ("percnt", '%'),
    ("excl", '!'),
    ("quest", '?'),
    ("lsqb", '['),
    ("rsqb", ']'),
    ("commat", '@'),
    ("period", '.'),
    ("plus", '+'),
    ("dollar", '$'),
    ("ast", '*'),
    ("lowbar", '_'),
    ("hyphen", '-'),
    ("nbsp", '\u{a0}'),
];

/// An address with every layer of backslash escapes and character references taken off (`&amp;#x3A;` is a `:` after two
/// rounds), no private-use character left; `None` if it never settles or a reference is unknown.
fn decoded(raw: &str) -> Option<String> {
    let mut cur = raw.to_string();
    for _ in 0..4 {
        let next = decoded_once(&cur)?;
        if next == cur {
            return Some(cur.chars().map(|c| if is_private(c) { '\u{fffd}' } else { c }).collect());
        }
        cur = next;
    }
    None
}

/// A link address Hangar keeps as text: `https`, `http` or `mailto`, fully decoded, with no blank inside.
fn kept_address(raw: &str) -> Option<String> {
    let d = decoded(raw)?;
    let d = d.trim_matches(is_blank);
    let lower = d.to_ascii_lowercase();
    let ok = (lower.starts_with("https://") && lower.len() > 8)
        || (lower.starts_with("http://") && lower.len() > 7)
        || (lower.starts_with("mailto:") && lower.len() > 7);
    (ok && d.len() <= MAX_LINK && !d.chars().any(is_blank)).then(|| d.to_string())
}

/// Whether what follows a `&` is a character reference (`#58;`, `colon;`).
fn starts_a_reference(rest: &str) -> bool {
    let name: String = rest.chars().take(33).take_while(|c| c.is_ascii_alphanumeric() || *c == '#').collect();
    !name.is_empty() && rest[name.len()..].starts_with(';')
}

/// The text of a page made into index text, once it is all assembled (never piece by piece, so nothing a tag boundary
/// splits can join up again). No Markdown link, image, reference, autolink, HTML or code can come out of it:
/// - `[label](address)` is `label (address)`, the address kept only when it is http, https or mailto after every layer of
///   escapes and references is decoded (otherwise just `label`); an image is only `[image]`;
/// - every other `[`, `]`, `<`, `` ` `` is escaped (code too: it is index text), a `>` that is not a quote mark at a
///   line's start is, and a `&` that would start a character reference;
/// - headings, lists, tables, emphasis and quote marks stay as they are.
fn plain_links(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    // Only blanks and quote marks so far on this line: a `>` is a quote mark.
    let mut bol = true;
    while i < s.len() {
        let c = s[i..].chars().next().unwrap_or(' ');
        let was_bol = bol;
        bol = false;
        match c {
            '\\' => {
                out.push('\\');
                i += 1;
                if let Some(n) = s[i..].chars().next() {
                    out.push(n);
                    i += n.len_utf8();
                }
            }
            '[' | '!' if c == '[' || s[i + 1..].starts_with('[') => {
                let image = c == '!';
                let open = i + usize::from(image);
                let link = match_bracket(s, open).filter(|close| s[close + 1..].starts_with('(')).and_then(|close| {
                    let (raw, end) = link_tail(s, close + 2)?;
                    Some((close, raw, end))
                });
                match link {
                    Some((close, raw, end)) => {
                        let label = plain_links(&s[open + 1..close]);
                        let url = kept_address(raw).map(|u| plain_links(&u));
                        if image {
                            out.push_str(&lit("[image]"));
                        } else {
                            match (label.trim().is_empty(), url) {
                                (false, Some(u)) => out.push_str(&format!("{label} ({u})")),
                                (true, Some(u)) => out.push_str(&u),
                                (_, None) => out.push_str(&label),
                            }
                        }
                        i = end;
                    }
                    None => {
                        if image {
                            out.push('!');
                        }
                        out.push_str("\\[");
                        i = open + 1;
                    }
                }
            }
            ']' | '<' | '`' => {
                out.push('\\');
                out.push(c);
                i += 1;
            }
            '>' if !was_bol => {
                out.push_str("\\>");
                i += 1;
            }
            '&' if starts_a_reference(&s[i + 1..]) => {
                out.push_str("\\&");
                i += 1;
            }
            ' ' | '\t' => {
                out.push(c);
                bol = was_bol;
                i += 1;
            }
            '>' => {
                out.push('>');
                bol = true;
                i += 1;
            }
            '\n' => {
                out.push('\n');
                bol = true;
                i += 1;
            }
            c => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

fn wrap(s: &str, mark: &str) -> String {
    if s.trim().is_empty() {
        return s.to_string();
    }
    // Spaces stay outside the markers, so the next word stays a word of its own.
    let (lead, trail) = (&s[..s.len() - s.trim_start().len()], &s[s.trim_end().len()..]);
    format!("{lead}{mark}{}{mark}{trail}", s.trim())
}

/// Blocks nested where a heading must not start a section: one level of indent taken off, headings become bold lines.
fn nested(s: &str) -> String {
    s.lines()
        .map(|l| {
            let l = l.strip_prefix('\t').unwrap_or(l);
            let t = l.trim_start();
            let hashes = t.chars().take_while(|c| *c == '#').count();
            if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') { format!("**{}**", t[hashes..].trim()) } else { l.to_string() }
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn pipes(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut escaped = false;
    for c in s.chars() {
        if c == '|' && !escaped {
            o.push('\\');
        }
        escaped = c == '\\' && !escaped;
        o.push(c);
    }
    o
}

fn block(out: &mut String, text: &str) {
    let t = text.trim();
    if t.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(t);
    out.push_str("\n\n");
}

fn skip(c: &mut Converted, kind: &str) {
    *c.skipped.entry(kind.to_string()).or_default() += 1;
}

fn attr<'a>(f: &'a Frame, k: &str) -> &'a str {
    f.attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str()).unwrap_or_default()
}

/// A frame that is done: what it adds to its parent.
fn finish(f: Frame, parent: &mut Frame, c: &mut Converted) {
    if !LOSSLESS.contains(&f.name.as_str()) && !matches!(f.name.as_str(), "td" | "th" | "tr") {
        c.lossy.insert(f.name.clone());
    }
    match f.name.as_str() {
        "b" | "strong" => parent.buf.push_str(&wrap(&f.buf, "**")),
        "i" | "em" => parent.buf.push_str(&wrap(&f.buf, "*")),
        "s" | "del" | "strike" => parent.buf.push_str(&wrap(&f.buf, "~~")),
        "summary" => parent.summary = Some(one_line(&f.buf)),
        "callout" => {
            let body = nested(&f.buf);
            let quoted: Vec<String> = body.lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect();
            block(&mut parent.buf, &quoted.join("\n"));
        }
        "details" => {
            let title = f.summary.as_deref().map(escape).filter(|t| !t.is_empty());
            block(&mut parent.buf, &title.map(|t| format!("**{t}**")).unwrap_or_default());
            block(&mut parent.buf, &nested(&f.buf));
        }
        "columns" | "column" | "synced_block" | "synced_block_reference" => block(&mut parent.buf, &nested(&f.buf)),
        "td" | "th" => parent.cells.push(pipes(&one_line(&nested(&f.buf)))),
        "tr" => parent.rows.push(f.cells),
        "table" => table(&f.rows, &mut parent.buf),
        "page" if f.block => match page_id(attr(&f, "url")) {
            Ok(id) => c.children.push(Child { id, title: Title::parse(&f.buf) }),
            Err(_) => {
                c.lossy.insert("page".into());
                parent.buf.push_str(&f.buf);
            }
        },
        "database" | "data-source" => {
            skip(c, "databases");
            block(&mut parent.buf, &lit("[database]"));
        }
        "unknown" => {
            skip(c, "blocks Notion could not show");
            block(&mut parent.buf, &lit("[block the connector could not show]"));
        }
        "mention-user" | "mention-agent" => parent.buf.push_str(&format!("@{}", escape(f.buf.trim_start_matches('@')))),
        "mention-date" => parent.buf.push_str(&escape(attr(&f, "start"))),
        "mention-page" | "mention-database" | "mention-link-preview" => parent.buf.push_str(&escape(&f.buf)),
        "image" => block(&mut parent.buf, &lit("[image]")),
        "file" | "pdf" | "video" | "audio" => block(&mut parent.buf, &lit("[file]")),
        "empty-block" | "toc" | "page-icon" | "col" | "colgroup" => {}
        // Anything else keeps its text: a tag never hides what a reader would see.
        _ => parent.buf.push_str(&f.buf),
    }
}

fn table(rows: &[Vec<String>], out: &mut String) {
    let wide = rows.iter().map(Vec::len).max().unwrap_or(0);
    let kept: Vec<Vec<String>> = rows.iter().take(MAX_ROWS).map(|r| r.iter().take(MAX_COLUMNS).cloned().collect()).collect();
    let Some(width) = kept.iter().map(Vec::len).max().filter(|w| *w > 0) else { return };
    let mut s = String::new();
    for (i, r) in kept.iter().enumerate() {
        let mut cells = r.clone();
        cells.resize(width, String::new());
        s.push_str(&format!("| {} |\n", cells.join(" | ")));
        if i == 0 {
            s.push_str(&format!("|{}\n", " --- |".repeat(width)));
        }
    }
    if rows.len() > MAX_ROWS {
        s.push_str(&lit(&format!("\n[table cut: {} more rows]\n", rows.len() - MAX_ROWS)));
    }
    if wide > MAX_COLUMNS {
        s.push_str(&lit(&format!("\n[table cut: {} more columns]\n", wide - MAX_COLUMNS)));
    }
    block(out, &s);
}

/// Notion-flavored Markdown to plain Markdown: Hangar's own. Known tags are mapped, unknown ones keep their text,
/// attributes are dropped (except a link's target, when it is a web address), and nothing in the text can make a
/// tag Hangar would act on: a `<` that is not a Notion tag is written `\<`.
pub fn convert(content: &str) -> Result<Converted, String> {
    convert_with(content, true)
}

/// [`convert`] with the text as Notion has it (see [`parse_fetch_raw`]): no escaping, no link rewriting.
pub fn convert_raw(content: &str) -> Result<Converted, String> {
    convert_with(content, false)
}

fn convert_with(content: &str, safe: bool) -> Result<Converted, String> {
    let mut c = Converted::default();
    let mut stack: Vec<Frame> = vec![Frame::default()];
    // Hangar's own bracket markers are private characters: none can come in with the text.
    let content: String = content.chars().map(|c| if is_private(c) { '\u{fffd}' } else { c }).collect();
    for ev in tokenize(&content) {
        match ev {
            Ev::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    // A block already ended with its blank line: the text's own line end is not another.
                    let t = if top.buf.ends_with("\n\n") { t.trim_start_matches('\n') } else { t };
                    top.buf.push_str(&plain_text(t));
                }
            }
            Ev::Odd => {
                c.lossy.insert("a tag Hangar could not read".into());
            }
            Ev::Code(t) => {
                if let Some(top) = stack.last_mut() {
                    top.buf.push_str(t);
                }
            }
            Ev::Tag(t, at_line_start) if !t.close => {
                let f = Frame { name: t.name, attrs: t.attrs, block: at_line_start, ..Frame::default() };
                if t.self_close || f.name == "br" {
                    match f.name.as_str() {
                        "br" => {
                            if let Some(top) = stack.last_mut() {
                                top.buf.push('\n');
                            }
                        }
                        _ => {
                            let mut parent = stack.pop().unwrap_or_default();
                            finish(f, &mut parent, &mut c);
                            stack.push(parent);
                        }
                    }
                } else {
                    if stack.len() > MAX_NESTING {
                        return Err(format!("the page nests deeper than {MAX_NESTING} levels: not indexed"));
                    }
                    stack.push(f);
                }
            }
            Ev::Tag(t, _) => {
                let Some(at) = stack.iter().rposition(|f| f.name == t.name).filter(|at| *at > 0) else { continue };
                while stack.len() > at {
                    let f = stack.pop().unwrap_or_default();
                    let mut parent = stack.pop().unwrap_or_default();
                    finish(f, &mut parent, &mut c);
                    stack.push(parent);
                }
            }
        }
    }
    while stack.len() > 1 {
        let f = stack.pop().unwrap_or_default();
        let mut parent = stack.pop().unwrap_or_default();
        finish(f, &mut parent, &mut c);
        stack.push(parent);
    }
    let root = stack.pop().unwrap_or_default();
    let text = crate::kindex::normalize(root.buf.trim());
    let text = if safe { plain_links(&text) } else { text };
    let text = text.replace(LIT_OPEN, "[").replace(LIT_CLOSE, "]");
    c.markdown = crate::kindex::normalize(&text);
    Ok(c)
}

#[cfg(test)]
mod tests;
