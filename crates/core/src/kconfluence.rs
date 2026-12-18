//! Confluence pages read through the owner's Atlassian connector (#15 slice
//! 3c): the pure parts.
//!
//! As for Drive (`kdrive`), Hangar plans every call (tool and exact input),
//! its approver allows only those, and Hangar parses the connector's own
//! answers. Shapes are those of the claude.ai Atlassian connector, checked
//! 2026-12-18:
//! - `getConfluencePage` answers `{content: {nodes: [{id, type, status,
//!   title, _links: {base}, body}]}}`, with no page version (`lastModified`
//!   is empty; an ADF body's `version` is the format's, not the page's);
//! - `getConfluencePageDescendants` answers `{results: [{id, status, title,
//!   type, lastModified}], _links: {base, next?}}`;
//! - a missing page is an error naming it: `Cannot find a page with id [<id>]`.
//!
//! The `markdown` format dropped a whole panel of a real page, so Hangar asks
//! for ADF and writes the Markdown itself ([`adf_markdown`]).

use serde_json::{Value, json};

use crate::kdrive::Title;

/// The connector tools Hangar uses, by their own name.
pub const PAGE: &str = "getConfluencePage";
pub const DESCENDANTS: &str = "getConfluencePageDescendants";

/// Pages listed under a tree's root, at most (one answer).
pub const MAX_LISTED: u32 = 250;
/// How deep a listing goes (the connector's limit).
pub const MAX_DEPTH: u32 = 10;
/// Listing answers followed for one tree (250 pages each).
pub const MAX_LISTINGS: usize = 4;
/// ADF nesting Hangar follows; deeper fails the page.
const MAX_NESTING: usize = 100;
/// A table's rows and columns kept; the rest are counted on a visible line.
const MAX_ROWS: usize = 200;
const MAX_COLUMNS: usize = 20;
/// The converter's version, in every page version: a change re-reads pages.
pub const CONVERTER: &str = "a1";

/// The full names of the tools a source needs, all from one server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfluenceTools {
    pub page: String,
    /// Only trees need it.
    pub descendants: Option<String>,
}

impl ConfluenceTools {
    /// In a fixed order, for the owner's approval signature.
    pub fn names(&self) -> Vec<&str> {
        std::iter::once(self.page.as_str()).chain(self.descendants.as_deref()).collect()
    }
}

/// The tools in a connector's `read` level, by full name
/// (`mcp__<server>__<tool>`), from one server. `tree`: the listing is needed.
pub fn confluence_tools(connector: &str, read_level: &[String], tree: bool) -> Result<ConfluenceTools, String> {
    let find = |name: &str| -> Result<String, String> {
        let mut found = read_level.iter().filter(|t| {
            t.strip_prefix("mcp__").and_then(|r| r.rsplit_once("__")).is_some_and(|(server, tool)| !server.is_empty() && tool == name)
        });
        match (found.next(), found.next()) {
            (Some(t), None) => Ok(t.clone()),
            (Some(_), Some(_)) => Err(format!("connector `{connector}` lists more than one `{name}` tool under `read`; keep one")),
            (None, _) => Err(format!(
                "connector `{connector}` must list its Atlassian tool `{name}` (as mcp__<server>__{name}) under `read` for Hangar to read Confluence"
            )),
        }
    };
    let page = find(PAGE)?;
    let descendants = if tree { Some(find(DESCENDANTS)?) } else { None };
    let server = |n: &str| n.rsplit_once("__").map(|(s, _)| s.to_string()).unwrap_or_default();
    if descendants.as_deref().is_some_and(|d| server(d) != server(&page)) {
        return Err(format!("connector `{connector}`: `{PAGE}` and `{DESCENDANTS}` must come from the same server"));
    }
    Ok(ConfluenceTools { page, descendants })
}

/// A Confluence Cloud site: `<name>.atlassian.net`, lowercase.
pub fn site(s: &str) -> Result<(), String> {
    let name = s.strip_suffix(".atlassian.net").unwrap_or_default();
    if !name.is_empty()
        && name.len() <= 63
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        Ok(())
    } else {
        Err(format!("`{s}` is not a Confluence site (<name>.atlassian.net, lowercase)"))
    }
}

/// A page id: digits only, at most 20 (tiny-link ids are not stable keys).
pub fn page_id(id: &str) -> Result<(), String> {
    if (1..=20).contains(&id.len()) && id.chars().all(|c| c.is_ascii_digit()) {
        Ok(())
    } else {
        Err(format!("`{id}` is not a Confluence page id (digits only)"))
    }
}

/// The exact input of each call.
pub fn page_input(site: &str, id: &str) -> Value {
    json!({ "cloudId": site, "pageId": id, "contentFormat": "adf" })
}

/// A listing call; `cursor`: the next part of a long one (validated).
pub fn descendants_input(site: &str, id: &str, cursor: Option<&str>) -> Value {
    let mut v = json!({ "cloudId": site, "pageId": id, "limit": MAX_LISTED, "depth": MAX_DEPTH });
    if let Some(c) = cursor {
        v["cursor"] = Value::from(c);
    }
    v
}

/// A page's version for its text: the converter's version and the SHA-256 of
/// title and text (a page read gives no version of its own).
pub fn text_version(text: &str) -> String {
    format!("{CONVERTER}:{}", crate::kindex::hash(text))
}

/// A listed page's version: the converter's version and `lastModified`.
pub fn listed_version(modified: &str) -> String {
    format!("{CONVERTER}:{modified}")
}

/// Whether an answer's `_links.base` is this site's (`https://<site>/wiki`).
fn from_site(v: &Value, site: &str) -> bool {
    let base = v.pointer("/_links/base").and_then(Value::as_str).unwrap_or_default();
    base.strip_prefix("https://").is_some_and(|r| r.split('/').next().unwrap_or_default().eq_ignore_ascii_case(site))
}

/// The cursor of a listing's next part, from `_links.next`
/// (`/wiki/api/v2/pages/<id>/descendants?limit=…&cursor=<c>`, a base64 token,
/// percent-decoded), when it is a plain token.
fn next_cursor(v: &Value) -> Option<String> {
    let next = v.pointer("/_links/next").and_then(Value::as_str)?;
    let query = next.split_once('?')?.1;
    let raw = query.split('&').find_map(|kv| kv.strip_prefix("cursor="))?;
    let c = percent_decode(raw)?;
    ((1..=512).contains(&c.len()) && c.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '=' | '-' | '+' | '/' | '.')))
        .then_some(c)
}

/// `%XX` escapes decoded; `None` for a broken one or a result that is not text.
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// One page under a tree's root, as the listing describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub title: Title,
    /// `lastModified`: the version Hangar compares.
    pub modified: String,
}

/// A listing answer: its current pages, whether there are more, and what it
/// skipped, by kind (folders, whiteboards, …). Every entry of another site,
/// or the answer itself, fails the listing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Listing {
    pub pages: Vec<Listed>,
    /// There are more pages than this answer holds.
    pub more: bool,
    /// The cursor of the next part, when `more` and it is a plain token.
    pub next: Option<String>,
    /// Pages listed without a version: their old copy is kept (never removed).
    pub unversioned: Vec<String>,
    pub skipped: std::collections::BTreeMap<String, usize>,
}

pub fn parse_listing(answer: &str, site: &str) -> Result<Listing, String> {
    let v: Value = serde_json::from_str(answer.trim()).map_err(|_| "the connector's listing was not JSON".to_string())?;
    if !from_site(&v, site) {
        return Err(format!("the connector answered from another site than {site}: nothing indexed"));
    }
    let Some(entries) = v.get("results").and_then(Value::as_array) else {
        return Err("the connector's listing has no results".into());
    };
    let more = v.pointer("/_links/next").and_then(Value::as_str).is_some_and(|n| !n.is_empty());
    let mut out = Listing { more, next: if more { next_cursor(&v) } else { None }, ..Listing::default() };
    for e in entries {
        let s = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or_default();
        let kind = s("type");
        if kind != "page" {
            *out.skipped.entry(plural(kind)).or_default() += 1;
            continue;
        }
        // Archived, trashed or draft: not served (and removed if it was).
        if s("status") != "current" {
            continue;
        }
        let (id, modified) = (s("id"), s("lastModified"));
        if page_id(id).is_err() {
            *out.skipped.entry("entries that are not pages".into()).or_default() += 1;
            continue;
        }
        if modified.trim().is_empty() {
            out.unversioned.push(id.to_string());
            continue;
        }
        out.pages.push(Listed { id: id.to_string(), title: Title::parse(s("title")), modified: modified.to_string() });
    }
    Ok(out)
}

fn plural(kind: &str) -> String {
    match kind {
        "folder" => "folders".into(),
        "whiteboard" => "whiteboards".into(),
        "database" => "databases".into(),
        "embed" => "embeds".into(),
        "blogpost" => "blog posts".into(),
        _ => "other entries".into(),
    }
}

/// One page as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub title: Title,
    /// Its text as Markdown, title on top.
    pub text: String,
}

/// A read answer: the page `id` of `site` with an ADF body, as Markdown;
/// `None` when the page is no longer current (archived, trashed, a draft),
/// so its copy is removed. Anything else is why not.
pub fn parse_page(answer: &str, site: &str, id: &str) -> Result<Option<Page>, String> {
    let v: Value = serde_json::from_str(answer.trim()).map_err(|_| {
        "the connector's answer was not JSON (cut because the page is too large for one read, saved elsewhere, or nested too deep): not indexed"
            .to_string()
    })?;
    let nodes = v.pointer("/content/nodes").and_then(Value::as_array).ok_or("the connector's answer has no page")?;
    let [node] = nodes.as_slice() else {
        return Err(format!("the connector answered {} pages for one", nodes.len()));
    };
    let s = |k: &str| node.get(k).and_then(Value::as_str).unwrap_or_default();
    if s("id") != id {
        return Err(format!("the connector answered for another page ({})", s("id")));
    }
    if !from_site(node, site) {
        return Err(format!("the connector answered from another site than {site}: nothing indexed"));
    }
    if s("type") != "page" {
        return Err(format!("{id} is not a page ({})", s("type")));
    }
    if s("status") != "current" {
        return Ok(None);
    }
    let body = node.get("body").filter(|b| b.get("type").and_then(Value::as_str) == Some("doc")).ok_or("the page has no ADF body")?;
    let title = Title::parse(s("title"));
    let md = adf_markdown(body, site)?;
    let text = if title.is_empty() { md } else { format!("# {}\n\n{md}", title.as_str()) };
    if text.len() > crate::kdrive::MAX_TEXT {
        return Err(format!("the page is larger than {} KB: not indexed", crate::kdrive::MAX_TEXT / 1024));
    }
    Ok(Some(Page { title, text: crate::kindex::normalize(&text) }))
}

/// Whether an error answer says this page is gone, or no longer shared with
/// the owner: its copy is removed. The error must name the page (`Cannot find
/// a page with id [<id>]`), so an outage never removes anything.
pub fn gone(error: &str, id: &str) -> bool {
    error.to_ascii_lowercase().contains(&format!("cannot find a page with id [{id}]"))
}

/// Atlassian Document Format to Markdown, Hangar's own. Headings stay
/// headings (so sections are cut as for any Markdown); nothing a reader
/// would see is dropped: an unknown node keeps its text. Placeholders
/// (template hints) are not content.
pub fn adf_markdown(doc: &Value, site: &str) -> Result<String, String> {
    let mut out = String::new();
    let cx = Cx { site };
    cx.blocks(doc, 0, &mut out)?;
    let mut text = out.trim().to_string();
    text.push('\n');
    Ok(text)
}

fn children(v: &Value) -> &[Value] {
    v.get("content").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn kind(v: &Value) -> &str {
    v.get("type").and_then(Value::as_str).unwrap_or_default()
}

fn attr<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.get("attrs").and_then(|a| a.get(k))
}

fn attr_str<'a>(v: &'a Value, k: &str) -> &'a str {
    attr(v, k).and_then(Value::as_str).unwrap_or_default()
}

/// One line: outside text never adds a line of its own.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A code language or macro key: a plain word, never Markdown.
fn word(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '#' | '_' | '-')).take(40).collect()
}

fn deeper(depth: usize) -> Result<usize, String> {
    if depth >= MAX_NESTING { Err(format!("the page nests deeper than {MAX_NESTING} levels: not indexed")) } else { Ok(depth + 1) }
}

const LIST: &[&str] = &["bulletList", "orderedList", "taskList", "decisionList"];
/// Block kinds that may have no content of their own.
const BLOCKS: &[&str] = &["paragraph", "rule", "extension", "blockCard", "embedCard", "mediaSingle", "mediaGroup", "codeBlock", "table"];

/// What converting one page needs: its site, for relative links.
struct Cx<'a> {
    site: &'a str,
}

impl Cx<'_> {
    /// Block nodes, each ending with a blank line.
    fn blocks(&self, v: &Value, depth: usize, out: &mut String) -> Result<(), String> {
        let d = deeper(depth)?;
        for n in children(v) {
            self.block(n, d, out)?;
        }
        Ok(())
    }

    /// Blocks nested where a heading must not start a section: headings
    /// become bold lines.
    fn nested(&self, v: &Value, depth: usize) -> Result<String, String> {
        let mut s = String::new();
        self.blocks(v, depth, &mut s)?;
        Ok(s.trim().to_string())
    }

    fn block(&self, n: &Value, depth: usize, out: &mut String) -> Result<(), String> {
        let k = kind(n);
        match k {
            "paragraph" => para(&self.inline(n, depth)?, out),
            "heading" if depth > 1 => para(&bold(&one_line(&self.inline(n, depth)?)), out),
            "heading" => {
                let level = attr(n, "level").and_then(Value::as_u64).unwrap_or(1).clamp(1, 6) as usize;
                let text = one_line(&self.inline(n, depth)?);
                if !text.is_empty() {
                    out.push_str(&format!("{} {text}\n\n", "#".repeat(level)));
                }
            }
            _ if LIST.contains(&k) => {
                self.list(n, k, depth, 0, out)?;
                out.push('\n');
            }
            "codeBlock" => {
                let code = raw_text(n, depth)?;
                // Longer than any run of backticks inside, so the code cannot close it.
                let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
                let fence = "`".repeat(longest.max(2) + 1);
                out.push_str(&format!("{fence}{}\n{}\n{fence}\n\n", word(attr_str(n, "language")), code.trim_end_matches('\n')));
            }
            "blockquote" => self.quoted("", n, depth, out)?,
            "panel" => {
                let label = match attr_str(n, "panelType") {
                    "warning" => "Warning",
                    "error" => "Error",
                    "success" => "Success",
                    "note" => "Note",
                    "tip" => "Tip",
                    _ => "Info",
                };
                self.quoted(&format!("**{label}:** "), n, depth, out)?;
            }
            "expand" | "nestedExpand" => {
                let title = one_line(attr_str(n, "title"));
                if !title.is_empty() {
                    para(&bold(&escape(&title)), out);
                }
                para(&self.nested(n, depth)?, out);
            }
            "rule" => out.push_str("---\n\n"),
            "table" => self.table(n, depth, out)?,
            "mediaSingle" | "mediaGroup" | "media" => para("[image]", out),
            "blockCard" | "embedCard" => para(&self.card(n), out),
            "extension" | "bodiedExtension" | "multiBodiedExtension" => {
                para(&macro_line(n), out);
                para(&self.nested(n, depth)?, out);
            }
            // Layouts and anything new: their blocks, or their text.
            // Layouts only arrange columns: their headings are the page's own.
            "layoutSection" | "layoutColumn" => {
                for c in children(n) {
                    self.block(c, depth, out)?;
                }
            }
            _ if children(n).iter().any(|c| !children(c).is_empty() || BLOCKS.contains(&kind(c))) => {
                let mut inner = String::new();
                self.blocks(n, depth, &mut inner)?;
                out.push_str(&inner);
            }
            _ => para(&self.inline(n, depth)?, out),
        }
        Ok(())
    }

    /// A block quote (or a panel, labelled), each line quoted.
    fn quoted(&self, label: &str, n: &Value, depth: usize, out: &mut String) -> Result<(), String> {
        let body = self.nested(n, depth)?;
        if body.is_empty() {
            return Ok(());
        }
        let text = format!("{label}{body}");
        let lines: Vec<String> = text.lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect();
        out.push_str(&lines.join("\n"));
        out.push_str("\n\n");
        Ok(())
    }

    fn list(&self, n: &Value, k: &str, depth: usize, indent: usize, out: &mut String) -> Result<(), String> {
        let d = deeper(depth)?;
        let start = attr(n, "order").and_then(Value::as_u64).unwrap_or(1);
        let pad = " ".repeat(indent);
        for (i, item) in children(n).iter().enumerate() {
            let marker = match k {
                "orderedList" => format!("{}.", start + i as u64),
                "taskList" | "decisionList" if matches!(attr_str(item, "state"), "DONE" | "DECIDED") => "- [x]".into(),
                "taskList" | "decisionList" => "- [ ]".into(),
                _ => "-".into(),
            };
            // Task and decision items hold inline content; list items hold blocks;
            // a list right inside a task list is a sub-list of its own.
            let mut lines: Vec<String> = Vec::new();
            let mut sub = String::new();
            if LIST.contains(&kind(item)) {
                self.list(item, kind(item), d, indent + 2, out)?;
                continue;
            }
            if matches!(kind(item), "taskItem" | "decisionItem") {
                lines.push(one_line(&self.inline(item, d)?));
            } else {
                for part in children(item) {
                    let pk = kind(part);
                    if LIST.contains(&pk) {
                        self.list(part, pk, d, indent + 2, &mut sub)?;
                    } else {
                        let mut b = String::new();
                        self.block(part, d + 1, &mut b)?;
                        lines.push(one_line(&b));
                    }
                }
            }
            lines.retain(|l| !l.is_empty());
            if lines.is_empty() && sub.is_empty() {
                continue;
            }
            out.push_str(&format!("{pad}{marker}"));
            for (j, l) in lines.iter().enumerate() {
                out.push_str(&if j == 0 { format!(" {l}\n") } else { format!("{pad}  {l}\n") });
            }
            if lines.is_empty() {
                out.push('\n');
            }
            out.push_str(&sub);
        }
        Ok(())
    }

    fn table(&self, n: &Value, depth: usize, out: &mut String) -> Result<(), String> {
        let d = deeper(depth)?;
        let all = children(n);
        let (mut rows, mut wide): (Vec<Vec<String>>, usize) = (Vec::new(), 0);
        for row in all.iter().take(MAX_ROWS) {
            let cells = children(row);
            wide = wide.max(cells.len());
            let mut r = Vec::new();
            for cell in cells.iter().take(MAX_COLUMNS) {
                r.push(pipes(&one_line(&self.nested(cell, d)?)));
            }
            if !r.is_empty() {
                rows.push(r);
            }
        }
        let Some(width) = rows.iter().map(Vec::len).max() else { return Ok(()) };
        for (i, r) in rows.iter().enumerate() {
            let mut cells = r.clone();
            cells.resize(width, String::new());
            out.push_str(&format!("| {} |\n", cells.join(" | ")));
            if i == 0 {
                out.push_str(&format!("|{}\n", " --- |".repeat(width)));
            }
        }
        if all.len() > MAX_ROWS {
            out.push_str(&format!("\n[table cut: {} more rows]\n", all.len() - MAX_ROWS));
        }
        if wide > MAX_COLUMNS {
            out.push_str(&format!("\n[table cut: {} more columns]\n", wide - MAX_COLUMNS));
        }
        out.push('\n');
        Ok(())
    }

    /// Inline content as one paragraph's text, each line kept from starting a block.
    fn inline(&self, n: &Value, depth: usize) -> Result<String, String> {
        Ok(self.inline_raw(n, depth)?.lines().map(line_start).collect::<Vec<_>>().join("\n"))
    }

    fn inline_raw(&self, n: &Value, depth: usize) -> Result<String, String> {
        let d = deeper(depth)?;
        let mut s = String::new();
        for c in children(n) {
            match kind(c) {
                "text" => s.push_str(&self.marked(c)),
                "hardBreak" => s.push('\n'),
                "mention" => s.push_str(&format!("@{}", escape(attr_str(c, "text").trim_start_matches('@')))),
                "emoji" => {
                    s.push_str(&escape(attr(c, "shortName").or_else(|| attr(c, "text")).and_then(Value::as_str).unwrap_or_default()))
                }
                "status" => s.push_str(&format!("\\[{}\\]", escape(&one_line(attr_str(c, "text"))))),
                "date" => s.push_str(&date(attr_str(c, "timestamp"))),
                "inlineCard" => s.push_str(&self.card(c)),
                "inlineExtension" => s.push_str(&macro_line(c)),
                "placeholder" => {}
                "mediaInline" => s.push_str("[file]"),
                _ => {
                    s.push_str(&escape(attr_str(c, "text")));
                    s.push_str(&self.inline_raw(c, d)?);
                }
            }
        }
        Ok(s)
    }

    fn marked(&self, c: &Value) -> String {
        let text = c.get("text").and_then(Value::as_str).unwrap_or_default();
        let marks = c.get("marks").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let has = |m: &str| marks.iter().any(|x| kind(x) == m);
        let mut s = if has("code") {
            let ticks = "`".repeat(text.split(|c| c != '`').map(str::len).max().unwrap_or(0) + 1);
            format!("{ticks}{}{ticks}", text.replace('\n', " "))
        } else {
            escape(text)
        };
        if has("strong") {
            // Spaces stay outside the markers, so the next word stays a word of its own.
            let (lead, trail) = (&s[..s.len() - s.trim_start().len()], &s[s.trim_end().len()..]);
            s = if s.trim().is_empty() { s.clone() } else { format!("{lead}{}{trail}", bold(&s)) };
        }
        if let Some(href) = marks.iter().find(|x| kind(x) == "link").and_then(|l| self.href(attr_str(l, "href"))) {
            if !s.trim().is_empty() {
                s = format!("[{s}]({href})");
            }
        }
        s
    }

    /// A link target: `https`, `http` or `mailto`, a relative one made
    /// absolute on the site; none with a space, bracket or parenthesis.
    fn href(&self, h: &str) -> Option<String> {
        if h.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '(' | ')' | '<' | '>' | '[' | ']' | '\\' | '`')) {
            return None;
        }
        if h.starts_with("https://") || h.starts_with("http://") || h.starts_with("mailto:") {
            Some(h.to_string())
        } else if h.starts_with('/') && !h.starts_with("//") {
            Some(format!("https://{}{h}", self.site))
        } else {
            None
        }
    }

    fn card(&self, n: &Value) -> String {
        self.href(attr_str(n, "url")).filter(|u| !u.starts_with("mailto:")).map(|u| format!("<{u}>")).unwrap_or_default()
    }
}

fn para(text: &str, out: &mut String) {
    let t = text.trim();
    if !t.is_empty() {
        out.push_str(t);
        out.push_str("\n\n");
    }
}

fn bold(s: &str) -> String {
    if s.trim().is_empty() { String::new() } else { format!("**{}**", s.trim()) }
}

/// A table cell's `|` that is not already escaped (text is; code spans are not).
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

fn macro_line(n: &Value) -> String {
    let key = word(attr_str(n, "extensionKey"));
    format!("\\[macro: {}\\]", if key.is_empty() { "unknown" } else { &key })
}

/// Code's text, as is.
fn raw_text(n: &Value, depth: usize) -> Result<String, String> {
    let d = deeper(depth)?;
    let mut s = String::new();
    for c in children(n) {
        match kind(c) {
            "text" => s.push_str(c.get("text").and_then(Value::as_str).unwrap_or_default()),
            "hardBreak" => s.push('\n'),
            _ => s.push_str(&raw_text(c, d)?),
        }
    }
    Ok(s)
}

/// Characters that would make outside text into Markdown structure inside a line.
fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '|') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// A line that would start a block (a list, a rule, a setext heading, a
/// fence) as text instead.
fn line_start(l: &str) -> String {
    let t = l.trim_start();
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    let numbered = digits > 0 && matches!(t[digits..].chars().next(), Some('.' | ')'));
    if t.starts_with(['-', '+', '=', '~']) || numbered { format!("\\{t}") } else { t.to_string() }
}

/// An ADF date (milliseconds since 1970, as text) as its UTC day.
fn date(ms: &str) -> String {
    ms.parse::<i64>().ok().and_then(chrono::DateTime::from_timestamp_millis).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests;
