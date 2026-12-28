//! Notion as a [`PageProvider`] (#90 slice 4): the calls and answers of the claude.ai Notion connector, as captured
//! 2026-12-28 (`core/src/knotion/fixtures`, `.agents/rules/security.md`). Pure: no I/O.
//!
//! - **Read**: `notion-fetch`. A child's answer does not name its parent, so [`PageRead::parent_id`] is never set and
//!   the engine proves "this page sits under that parent" by reading the parent and finding the page among its
//!   [`PageRead::children`]. A page that plain Markdown cannot show whole (a callout, a mention, a database, blocks the
//!   connector did not return) is not read: the diff, the hash and the read-back all work on this text only.
//! - **Write**: `notion-create-pages` and `notion-update-page` with `allow_async: false`, and never
//!   `allow_deleting_content`. Their answers prove nothing (`{"page_id"}` only): the engine reads the page back.
//! - **Undo**: a created page goes to the Trash with `notion-delete-pages` (`user_confirmed`, set because the owner
//!   pressed Undo); a replace or an append is undone with `notion-restore-version` to the version time Notion itself
//!   gave when the approved text was read (`page_last_edited_at`, the page's last edit before the write). Restoring a
//!   version is lossless (a replace back to the base text would rewrite the page through Hangar's plain Markdown),
//!   and it is only called while the page still reads as Hangar left it, has no pages under it, and
//!   `notion-view-version` at that time shows the page Hangar read (same title and text hash). It runs in the
//!   background, so the engine reads the page again until it reads as it did before.

use std::collections::BTreeMap;

use hangar_core::enums::AccessLevel;
use hangar_core::knotion as core;
use hangar_core::outside::WebUrl;
use hangar_core::page::{Mode, PageRead, PageTools, Provider, UndoOp, WriteOp, Written};
use serde_json::{Value, json};

use crate::approver::Planned;
use crate::pages::{PageCx, PageProvider};

const CREATE: &str = "notion-create-pages";
const UPDATE: &str = "notion-update-page";
const DELETE: &str = "notion-delete-pages";
const RESTORE: &str = "notion-restore-version";
const VIEW: &str = "notion-view-version";

/// The Notion provider.
#[derive(Debug, Default, Clone, Copy)]
pub struct NotionPages;

fn server(tool: &str) -> &str {
    tool.strip_prefix("mcp__").and_then(|r| r.rsplit_once("__")).map(|(s, _)| s).unwrap_or_default()
}

fn tool_name(tool: &str) -> &str {
    tool.rsplit_once("__").map(|(_, t)| t).unwrap_or(tool)
}

/// The tool named `name` among `names`, when there is exactly one.
fn pick(connector: &str, names: &[&String], name: &str) -> std::result::Result<Option<String>, String> {
    let mut found = names.iter().filter(|t| t.starts_with("mcp__") && tool_name(t) == name && !server(t).is_empty());
    match (found.next(), found.next()) {
        (Some(t), None) => Ok(Some((*t).clone())),
        (Some(_), Some(_)) => Err(format!("connector `{connector}` lists more than one `{name}` tool; keep one")),
        (None, _) => Ok(None),
    }
}

fn with_workspace(mut input: Value, cx: PageCx<'_>) -> Value {
    if let Some(w) = &cx.settings.workspace {
        input["workspace"] = Value::from(w.as_str());
    }
    input
}

/// The version time of the page as it was read: Notion's own `page_last_edited_at` (kept in the base's `raw`), never
/// Hangar's clock.
fn version_time(base: &hangar_core::page::PageBase) -> std::result::Result<String, String> {
    base.raw
        .as_ref()
        .and_then(|r| r.get("edited_at"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "Notion did not say when the page was last edited when it was read, so its version cannot be named".to_string())
}

/// Whether a host name (no scheme, userinfo or port; a trailing dot allowed) is Notion's.
fn is_notion_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    ["notion.so", "notion.com", "notion.site"].iter().any(|n| host == *n || host.ends_with(&format!(".{n}")))
}

/// The host of an authority (`user:pw@host:443`).
fn authority_host(authority: &str) -> &str {
    let host = authority.rsplit('@').next().unwrap_or_default();
    host.split(':').next().unwrap_or_default()
}

/// Whether text has an address inside Notion (a page, a workspace link): after `scheme://` or `//`, or as a word of its own
/// followed by a path, a query or a port (`www.notion.so/…`). Written as a link it would become a mention, which Hangar
/// cannot read back as text. Prose that merely names the site ("notion.com: pricing") is not an address.
fn names_a_notion_address(text: &str) -> bool {
    let end = |c: char| matches!(c, '/' | '?' | '#' | ')' | '>' | '"' | '\'' | '<' | ']' | '\\') || c.is_whitespace();
    let after_slashes = text.match_indices("//").any(|(at, _)| {
        let authority: String = text[at + 2..].chars().take_while(|c| !end(*c)).collect();
        is_notion_host(authority_host(&authority))
    });
    let as_a_word = text.split_whitespace().any(|word| {
        let word = word.trim_start_matches(['(', '<', '[', '"', '\'']);
        let host_end = word.find(['/', '?', '#', ':']).unwrap_or(word.len());
        let path_or_port = match word[host_end..].chars().next() {
            Some('/' | '?' | '#') => true,
            Some(':') => word[host_end + 1..].chars().next().is_some_and(|c| c.is_ascii_digit()),
            _ => false,
        };
        path_or_port && is_notion_host(&word[..host_end])
    });
    after_slashes || as_a_word
}

impl PageProvider for NotionPages {
    fn provider(&self) -> Provider {
        Provider::Notion
    }

    fn tools(&self, connector: &str, levels: &BTreeMap<AccessLevel, Vec<String>>) -> std::result::Result<PageTools, String> {
        let all: Vec<&String> = levels.values().flatten().collect();
        let Some(read) = pick(connector, &all, core::FETCH)? else {
            return Err(format!(
                "connector `{connector}` must list its Notion tool `{}` (as mcp__<server>__{}) to keep pages in Notion",
                core::FETCH,
                core::FETCH
            ));
        };
        let create = pick(connector, &all, CREATE)?;
        let update = pick(connector, &all, UPDATE)?;
        let mut undo = Vec::new();
        for name in [DELETE, RESTORE, VIEW] {
            undo.extend(pick(connector, &all, name)?);
        }
        let tools = PageTools { read, create, update, undo };
        // One server: a tool of another server is a different connection, possibly another workspace.
        let first = server(&tools.read).to_string();
        if tools.names().iter().any(|t| server(t) != first) {
            return Err(format!("connector `{connector}`: the Notion tools must all come from the same server"));
        }
        Ok(tools)
    }

    fn read_call(&self, cx: PageCx<'_>, page: &str) -> Planned {
        Planned { tool: cx.tools.read.clone(), input: core::fetch_input(page, cx.settings.workspace.as_deref()) }
    }

    fn parse_read(&self, _cx: PageCx<'_>, _page: &str, answer: &str) -> std::result::Result<PageRead, String> {
        let f = core::parse_fetch_raw(answer)?;
        if f.unknown_blocks > 0 {
            return Err(format!("the connector did not return {} blocks of the page, so Hangar cannot show all of it", f.unknown_blocks));
        }
        if !f.deleted && (!f.converted.lossy.is_empty() || !f.converted.skipped.is_empty()) {
            let mut what: Vec<String> = f.converted.lossy.iter().cloned().collect();
            what.extend(f.converted.skipped.keys().cloned());
            return Err(format!(
                "the page has {} in it, which Markdown cannot keep whole, so Hangar does not write to it",
                what.join(", ")
            ));
        }
        let children: Vec<String> = f.converted.children.iter().map(|c| c.id.clone()).collect();
        Ok(PageRead {
            id: f.id,
            title: f.title.as_str().to_string(),
            text: hangar_core::page::normalize(&f.converted.markdown),
            parent_id: None,
            parent_title: f.parent_title,
            url: f.url.as_deref().and_then(WebUrl::parse),
            trashed: f.deleted,
            has_children: !children.is_empty(),
            children,
            refusal: None,
            raw: f.edited_at.map(|t| json!({ "edited_at": t })),
        })
    }

    fn parse_parent(&self, _cx: PageCx<'_>, _page: &str, answer: &str) -> std::result::Result<PageRead, String> {
        // Only the pages listed in it matter: a parent with a callout, a mention or a database is as good a parent.
        let f = core::parse_fetch_raw(answer)?;
        let children: Vec<String> = f.converted.children.iter().map(|c| c.id.clone()).collect();
        Ok(PageRead {
            id: f.id,
            title: f.title.as_str().to_string(),
            text: String::new(),
            parent_id: None,
            parent_title: f.parent_title,
            url: f.url.as_deref().and_then(WebUrl::parse),
            trashed: f.deleted,
            has_children: !children.is_empty(),
            children,
            refusal: None,
            raw: None,
        })
    }

    fn same_text(&self, written: &str, read: &str) -> bool {
        let n = |t: &str| hangar_core::page::normalize(&core::without_autolinks(t));
        n(written) == n(read)
    }

    fn is_missing(&self, page: &str, error: &str) -> bool {
        core::gone(error, page)
    }

    fn write_call(&self, cx: PageCx<'_>, op: &WriteOp, fresh: Option<&PageRead>) -> std::result::Result<Planned, String> {
        let missing = |what: &str| format!("the connector does not list `{what}`, so Hangar cannot write this page");
        // An update cannot keep a link to a page in Notion as a link: it would become a mention, which is not text.
        if let WriteOp::Replace { text, .. } | WriteOp::Append { text, .. } = op
            && names_a_notion_address(text)
        {
            return Err("its text links to an address inside Notion, which Notion would turn into a mention Hangar cannot show or read back: write the name of the page instead".into());
        }
        Ok(match op {
            WriteOp::Create { parent, title, text } => Planned {
                tool: cx.tools.create.clone().ok_or_else(|| missing(CREATE))?,
                input: with_workspace(
                    json!({
                        "parent": { "type": "page_id", "page_id": core::plain(parent) },
                        "pages": [{ "properties": { "title": title }, "content": text, "preserve_internal_links": true }],
                        "allow_async": false,
                    }),
                    cx,
                ),
            },
            WriteOp::Replace { page, title, text } => {
                // `replace_content` changes the text; the title is a property, and a second call is not planned.
                if fresh.is_some_and(|f| f.title != *title) {
                    return Err(
                        "a replace changes the text of a Notion page, never its title: leave the subject empty or as the page's title"
                            .into(),
                    );
                }
                Planned {
                    tool: cx.tools.update.clone().ok_or_else(|| missing(UPDATE))?,
                    input: with_workspace(
                        json!({ "page_id": core::plain(page), "command": "replace_content", "new_str": text, "allow_async": false }),
                        cx,
                    ),
                }
            }
            WriteOp::Append { page, text } => Planned {
                tool: cx.tools.update.clone().ok_or_else(|| missing(UPDATE))?,
                input: with_workspace(
                    json!({ "page_id": core::plain(page), "command": "insert_content", "content": text, "position": { "type": "end" }, "allow_async": false }),
                    cx,
                ),
            },
        })
    }

    fn parse_write(&self, _cx: PageCx<'_>, op: &WriteOp, answer: &str) -> std::result::Result<Written, String> {
        let v: Value = serde_json::from_str(answer.trim()).map_err(|_| "it was not JSON".to_string())?;
        if let Some(t) = v.get("async_task") {
            let id = t.get("id").and_then(Value::as_str).or_else(|| t.as_str()).unwrap_or("a task");
            return Ok(Written::Unsure(format!("{id} is still running")));
        }
        match op.mode() {
            Mode::Create => {
                let pages = v.get("pages").and_then(Value::as_array).ok_or("it has no pages")?;
                let [p] = pages.as_slice() else { return Err(format!("it answered {} pages for one", pages.len())) };
                let id = p.get("id").and_then(Value::as_str).ok_or("its page has no id")?.to_string();
                Ok(Written::Done { page_id: id, url: p.get("url").and_then(Value::as_str).and_then(WebUrl::parse) })
            }
            _ => {
                let id = v.get("page_id").and_then(Value::as_str).ok_or("it has no page_id")?.to_string();
                Ok(Written::Done { page_id: id, url: None })
            }
        }
    }

    fn wrote_nothing(&self, error: &str) -> bool {
        core::is_validation_error(error)
    }

    fn undo_call(&self, cx: PageCx<'_>, undo: &UndoOp) -> std::result::Result<Option<Planned>, String> {
        let find = |name: &str| {
            cx.tools.undo.iter().find(|t| tool_name(t) == name).cloned().ok_or_else(|| format!("the connector does not list `{name}`"))
        };
        Ok(Some(match undo {
            UndoOp::Remove { page_id } => Planned {
                tool: find(DELETE)?,
                input: with_workspace(json!({ "page_ids": [core::plain(page_id)], "user_confirmed": true }), cx),
            },
            UndoOp::Restore { page_id, base, .. } => Planned {
                tool: find(RESTORE)?,
                input: with_workspace(json!({ "page": core::plain(page_id), "time": version_time(base)?, "user_confirmed": true }), cx),
            },
        }))
    }

    fn undo_precheck(&self, cx: PageCx<'_>, undo: &UndoOp) -> std::result::Result<Option<Planned>, String> {
        let UndoOp::Restore { page_id, base, .. } = undo else { return Ok(None) };
        let tool =
            cx.tools.undo.iter().find(|t| tool_name(t) == VIEW).cloned().ok_or_else(|| format!("the connector does not list `{VIEW}`"))?;
        Ok(Some(Planned { tool, input: core::view_version_input(page_id, &version_time(base)?, cx.settings.workspace.as_deref()) }))
    }

    fn undo_precheck_hash(&self, _cx: PageCx<'_>, answer: &str) -> std::result::Result<String, String> {
        let (title, text) = core::parse_view_version(answer)?;
        Ok(hangar_core::page::text_hash(&title, &text))
    }

    fn undo_is_async(&self, mode: Mode) -> bool {
        mode.changes_existing()
    }

    fn no_undo(&self, cx: PageCx<'_>, mode: Mode) -> Option<String> {
        let need: &[&str] = if mode == Mode::Create { &[DELETE] } else { &[RESTORE, VIEW] };
        need.iter().find(|n| !cx.tools.undo.iter().any(|t| tool_name(t) == **n)).map(|n| format!("the connector does not list `{n}`"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::PageSettings;
    use hangar_core::page::{PageBase, Publish};

    const FETCH: &str = "mcp__n__notion-fetch";
    const PARENT: &str = "44440290-af6c-815a-a744-c4ba7d8a3e5e";
    const CHILD: &str = "44440290-af6c-818a-b5fd-f69dacf26563";

    fn levels(read: &[&str], write: &[&str]) -> BTreeMap<AccessLevel, Vec<String>> {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        BTreeMap::from([(AccessLevel::Read, l(read)), (AccessLevel::Write, l(write))])
    }

    fn full() -> PageTools {
        NotionPages
            .tools(
                "n",
                &levels(
                    &[FETCH],
                    &[
                        "mcp__n__notion-create-pages",
                        "mcp__n__notion-update-page",
                        "mcp__n__notion-delete-pages",
                        "mcp__n__notion-restore-version",
                        "mcp__n__notion-view-version",
                    ],
                ),
            )
            .expect("tools")
    }

    fn settings(workspace: Option<&str>) -> PageSettings {
        PageSettings { workspace: workspace.map(str::to_string), site: None, space: None, publish: Publish::Current }
    }

    #[test]
    fn tools_are_found_by_their_own_names_from_one_server() {
        let t = full();
        assert_eq!(t.read, FETCH);
        assert_eq!((t.create.as_deref(), t.update.as_deref()), (Some("mcp__n__notion-create-pages"), Some("mcp__n__notion-update-page")));
        assert_eq!(t.undo, ["mcp__n__notion-delete-pages", "mcp__n__notion-restore-version", "mcp__n__notion-view-version"]);
        let only_read = NotionPages.tools("n", &levels(&[FETCH], &[])).expect("read only");
        assert_eq!((only_read.create, only_read.update, only_read.undo.len()), (None, None, 0));
        assert!(NotionPages.tools("n", &levels(&[], &["mcp__n__notion-update-page"])).expect_err("no read").contains("notion-fetch"));
        let twice = NotionPages.tools("n", &levels(&[FETCH, "mcp__m__notion-fetch"], &[])).expect_err("twice");
        assert!(twice.contains("more than one"), "{twice}");
        let mixed = NotionPages.tools("n", &levels(&[FETCH], &["mcp__other__notion-update-page"])).expect_err("two servers");
        assert!(mixed.contains("same server"), "{mixed}");
        assert!(NotionPages.tools("n", &levels(&["notion-fetch"], &[])).is_err(), "not an MCP tool name");
    }

    #[test]
    fn the_calls_are_the_captured_ones_with_the_workspace_added_only_when_named() {
        let tools = full();
        let none = settings(None);
        let cx = PageCx { settings: &none, tools: &tools };
        let read = NotionPages.read_call(cx, PARENT);
        assert_eq!((read.tool.as_str(), read.input), (FETCH, json!({ "id": "44440290af6c815aa744c4ba7d8a3e5e" })));
        let ws = settings(Some("ws-1"));
        let cxw = PageCx { settings: &ws, tools: &tools };
        assert_eq!(NotionPages.read_call(cxw, PARENT).input["workspace"], "ws-1");
        let create = NotionPages
            .write_call(cxw, &WriteOp::Create { parent: PARENT.into(), title: "T".into(), text: "x".into() }, None)
            .expect("call");
        assert_eq!(
            create.input,
            json!({ "parent": { "type": "page_id", "page_id": "44440290af6c815aa744c4ba7d8a3e5e" }, "pages": [{ "properties": { "title": "T" }, "content": "x", "preserve_internal_links": true }], "allow_async": false, "workspace": "ws-1" })
        );
        let fresh = PageRead {
            id: CHILD.into(),
            title: "T".into(),
            text: String::new(),
            parent_id: None,
            parent_title: None,
            url: None,
            trashed: false,
            has_children: false,
            children: vec![],
            refusal: None,
            raw: None,
        };
        let replace = WriteOp::Replace { page: CHILD.into(), title: "T".into(), text: "new".into() };
        let r = NotionPages.write_call(cx, &replace, Some(&fresh)).expect("call");
        assert_eq!(r.input, json!({ "page_id": plain_child(), "command": "replace_content", "new_str": "new", "allow_async": false }));
        assert!(r.input.get("allow_deleting_content").is_none(), "never sent");
        let renamed = WriteOp::Replace { page: CHILD.into(), title: "Other".into(), text: "new".into() };
        assert!(NotionPages.write_call(cx, &renamed, Some(&fresh)).expect_err("rename").contains("never its title"));
        let a = NotionPages.write_call(cx, &WriteOp::Append { page: CHILD.into(), text: "more".into() }, None).expect("call");
        assert_eq!(
            a.input,
            json!({ "page_id": plain_child(), "command": "insert_content", "content": "more", "position": { "type": "end" }, "allow_async": false })
        );
        // A connector without the tool: said, nothing built.
        let bare = NotionPages.tools("n", &levels(&[FETCH], &[])).expect("tools");
        let cxb = PageCx { settings: &none, tools: &bare };
        for op in [
            WriteOp::Create { parent: PARENT.into(), title: "T".into(), text: "x".into() },
            replace.clone(),
            WriteOp::Append { page: CHILD.into(), text: "x".into() },
        ] {
            assert!(NotionPages.write_call(cxb, &op, Some(&fresh)).expect_err("missing").contains("does not list"), "{op:?}");
        }
    }

    fn plain_child() -> &'static str {
        "44440290af6c818ab5fdf69dacf26563"
    }

    #[test]
    fn write_answers_are_done_unsure_or_not_understood() {
        let tools = full();
        let none = settings(None);
        let cx = PageCx { settings: &none, tools: &tools };
        let create = WriteOp::Create { parent: PARENT.into(), title: "T".into(), text: "x".into() };
        let append = WriteOp::Append { page: CHILD.into(), text: "x".into() };
        let done = NotionPages
            .parse_write(
                cx,
                &create,
                "{\"pages\":[{\"id\":\"abc\",\"url\":\"https://app.notion.com/p/abc?pvs=204\",\"properties\":{\"title\":\"T\"}}]}",
            )
            .expect("done");
        assert!(matches!(done, Written::Done { ref page_id, url: Some(_) } if page_id == "abc"), "{done:?}");
        assert_eq!(
            NotionPages.parse_write(cx, &append, "{\"page_id\":\"44440290-af6c-818a-b5fd-f69dacf26563\"}").expect("done"),
            Written::Done { page_id: CHILD.into(), url: None }
        );
        let unsure = NotionPages.parse_write(cx, &create, "{\"async_task\":{\"id\":\"a1\"}}").expect("unsure");
        assert!(matches!(unsure, Written::Unsure(ref w) if w.contains("a1")), "{unsure:?}");
        assert!(matches!(NotionPages.parse_write(cx, &append, "{\"async_task\":\"a2\"}"), Ok(Written::Unsure(_))));
        assert!(matches!(NotionPages.parse_write(cx, &append, "{\"async_task\":{}}"), Ok(Written::Unsure(w)) if w.contains("a task")));
        for (op, bad, says) in [
            (&create, "nope", "not JSON"),
            (&create, "{}", "no pages"),
            (&create, "{\"pages\":[]}", "0 pages for one"),
            (&create, "{\"pages\":[{}]}", "no id"),
            (&append, "{}", "no page_id"),
        ] {
            assert!(NotionPages.parse_write(cx, op, bad).expect_err(bad).contains(says), "{bad}");
        }
    }

    #[test]
    fn undo_is_the_trash_for_a_new_page_and_the_version_before_the_write_for_a_change() {
        let tools = full();
        let ws = settings(Some("ws-1"));
        let cx = PageCx { settings: &ws, tools: &tools };
        let remove = NotionPages.undo_call(cx, &UndoOp::Remove { page_id: CHILD.into() }).expect("ok").expect("call");
        assert_eq!(remove.tool, "mcp__n__notion-delete-pages");
        assert_eq!(remove.input, json!({ "page_ids": [plain_child()], "user_confirmed": true, "workspace": "ws-1" }));
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-28T06:47:40.900Z").expect("time").with_timezone(&chrono::Utc);
        let base = |raw: Option<Value>| PageBase { hash: "h".into(), read_at: at, title: "T".into(), text: Some("t".into()), raw };
        let versioned = base(Some(json!({ "edited_at": "2026-12-28T06:47:36.246Z" })));
        let fresh = PageRead {
            id: CHILD.into(),
            title: "T".into(),
            text: String::new(),
            parent_id: None,
            parent_title: None,
            url: None,
            trashed: false,
            has_children: false,
            children: vec![],
            refusal: None,
            raw: None,
        };
        let op = UndoOp::Restore { page_id: CHILD.into(), base: versioned.clone(), fresh: Box::new(fresh.clone()) };
        let restore = NotionPages.undo_call(cx, &op).expect("ok").expect("call");
        assert_eq!(restore.tool, "mcp__n__notion-restore-version");
        assert_eq!(restore.input["time"], "2026-12-28T06:47:36.246Z", "Notion's own version time, not Hangar's clock");
        assert_eq!(restore.input["user_confirmed"], true);
        // The check before it: the version at that time, by the same time.
        let check = NotionPages.undo_precheck(cx, &op).expect("ok").expect("a read");
        assert_eq!(check.tool, "mcp__n__notion-view-version");
        assert_eq!(check.input, json!({ "page": plain_child(), "time": "2026-12-28T06:47:36.246Z", "workspace": "ws-1" }));
        assert_eq!(NotionPages.undo_precheck(cx, &UndoOp::Remove { page_id: CHILD.into() }), Ok(None));
        let unversioned = UndoOp::Restore { page_id: CHILD.into(), base: base(None), fresh: Box::new(fresh) };
        assert!(NotionPages.undo_call(cx, &unversioned).expect_err("no time").contains("last edited"));
        assert!(NotionPages.undo_precheck(cx, &unversioned).is_err());
        let shown = "{\"type\":\"page\",\"properties\":{\"title\":\"T\"},\"content\":\"Some text\",\"truncated\":false}";
        assert_eq!(NotionPages.undo_precheck_hash(cx, shown), Ok(hangar_core::page::text_hash("T", "Some text")));
        assert!(NotionPages.undo_precheck_hash(cx, "nope").is_err());
        let bare = NotionPages.tools("n", &levels(&[FETCH], &[])).expect("tools");
        let none = settings(None);
        let cxb = PageCx { settings: &none, tools: &bare };
        assert!(
            NotionPages.undo_call(cxb, &UndoOp::Remove { page_id: CHILD.into() }).expect_err("missing").contains("notion-delete-pages")
        );
        assert!(NotionPages.no_undo(cxb, Mode::Create).expect("none").contains("notion-delete-pages"));
        assert!(NotionPages.no_undo(cxb, Mode::Append).expect("none").contains("notion-restore-version"));
        let no_view = NotionPages
            .tools("n", &levels(&[FETCH], &["mcp__n__notion-restore-version"]))
            .map(|t| NotionPages.no_undo(PageCx { settings: &none, tools: &t }, Mode::Replace));
        assert!(no_view.expect("tools").expect("a reason").contains("notion-view-version"));
        assert!(NotionPages.undo_precheck(cxb, &op).expect_err("no tool").contains("notion-view-version"));
        assert_eq!((NotionPages.no_undo(cx, Mode::Create), NotionPages.no_undo(cx, Mode::Replace)), (None, None));
        assert!(NotionPages.undo_is_async(Mode::Replace) && !NotionPages.undo_is_async(Mode::Create));
    }

    #[test]
    fn a_read_is_a_page_only_when_markdown_keeps_all_of_it() {
        let tools = full();
        let none = settings(None);
        let cx = PageCx { settings: &none, tools: &tools };
        let answer = |content: &str, extra: &str| {
            format!(
                "{{\"metadata\":{{\"type\":\"page\"}},\"title\":\"T\",\"url\":\"https://app.notion.com/p/44440290af6c818ab5fdf69dacf26563?pvs=204\",\"path\":\"Parent\"{extra},\"text\":{}}}",
                serde_json::to_string(&format!("As of now:\n<page url=\"https://app.notion.com/p/44440290af6c818ab5fdf69dacf26563\">\n<content>\n{content}\n</content>\n</page>")).expect("json")
            )
        };
        let ok = NotionPages.parse_read(cx, CHILD, &answer("Some <b>text</b>.", "")).expect("page");
        assert_eq!(
            (ok.id.as_str(), ok.text.as_str(), ok.parent_id.is_none(), ok.parent_title.as_deref()),
            (CHILD, "Some **text**.", true, Some("Parent"))
        );
        assert!(!ok.trashed && !ok.has_children && ok.url.is_some());
        let kids = NotionPages
            .parse_read(
                cx,
                CHILD,
                &answer("Text.\n<page url=\"https://app.notion.com/p/aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa\">\nSub\n</page>", ""),
            )
            .expect("page");
        assert!(kids.has_children && kids.children == ["aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"] && kids.text == "Text.", "{kids:?}");
        assert!(NotionPages.parse_read(cx, CHILD, &answer("<callout>\n\tHi\n</callout>", "")).expect_err("callout").contains("callout"));
        assert!(
            NotionPages
                .parse_read(
                    cx,
                    CHILD,
                    &answer("<database url=\"https://app.notion.com/p/aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa\">T</database>", "")
                )
                .expect_err("db")
                .contains("databases")
        );
        assert!(NotionPages.parse_read(cx, CHILD, &answer("x", ",\"unknown_block_count\":2")).expect_err("unknown").contains("2 blocks"));
        assert!(NotionPages.parse_read(cx, CHILD, "nope").is_err());
        assert!(NotionPages.is_missing(
            CHILD,
            "{\"code\":\"object_not_found\",\"message\":\"Could not find page with ID: 44440290-af6c-818a-b5fd-f69dacf26563.\"}"
        ));
        assert!(!NotionPages.is_missing(CHILD, "503"));
        assert!(!NotionPages.wrote_nothing("503") && !NotionPages.wrote_nothing("{\"code\":\"validation_error\"}"));
    }

    #[test]
    fn a_link_inside_notion_cannot_be_written_by_an_update_and_a_parent_is_read_for_its_children_only() {
        let tools = full();
        let none = settings(None);
        let cx = PageCx { settings: &none, tools: &tools };
        for text in [
            "see [plan](https://www.notion.so/team/Plan-44440290af6c815aa744c4ba7d8a3e5e)",
            "https://app.notion.com/p/44440290af6c815aa744c4ba7d8a3e5e",
            "https://team.notion.site/x",
        ] {
            assert!(names_a_notion_address(text), "{text}");
            let op = WriteOp::Append { page: CHILD.into(), text: text.into() };
            assert!(NotionPages.write_call(cx, &op, None).expect_err("refused").contains("inside Notion"), "{text}");
        }
        for text in [
            "https://user:pw@www.notion.so:443/x",
            "https://evil@notion.so/x",
            "see www.notion.so/team/x",
            "notion.so/x",
            "x.notion.site/y",
            "https://notion.so:8080",
            "https://notion.so./x",
            "(www.notion.so/x)",
            "//www.notion.so/x",
            "<https://www.notion.so/x>",
        ] {
            assert!(names_a_notion_address(text), "{text}");
        }
        for text in [
            "https://example.com/notion.so",
            "https://example.com/notion.so/x",
            "notion.so is a word here",
            "notion.com: pricing",
            "see notion.com. Then more",
            "notion.so:abc",
            "https://notion.so.example.com/x",
            "https://notion.so@example.com/x",
            "plain text",
        ] {
            assert!(!names_a_notion_address(text), "{text}");
        }
        let parent = "{\"metadata\":{\"type\":\"page\"},\"title\":\"P\",\"url\":\"https://app.notion.com/p/44440290af6c815aa744c4ba7d8a3e5e\",\"text\":\"As of:\\n<page url=\\\"https://app.notion.com/p/44440290af6c815aa744c4ba7d8a3e5e\\\">\\n<content>\\n<callout>\\n\\tHi\\n</callout>\\n<page url=\\\"https://app.notion.com/p/44440290af6c818ab5fdf69dacf26563\\\">\\nKid\\n</page>\\n</content>\\n</page>\"}";
        assert!(NotionPages.parse_read(cx, PARENT, parent).is_err(), "not a page to write to");
        let p = NotionPages.parse_parent(cx, PARENT, parent).expect("a parent");
        assert_eq!((p.title.as_str(), p.children), ("P", vec![CHILD.to_string()]));
        assert!(NotionPages.parse_parent(cx, PARENT, "nope").is_err());
        // Notion's own rewrite of a bare address is not a difference.
        assert!(NotionPages.same_text("see https://x.example/a\n", "see [https://x.example/a](https://x.example/a)"));
        assert!(!NotionPages.same_text("see https://x.example/a", "see https://x.example/b"));
    }
}
