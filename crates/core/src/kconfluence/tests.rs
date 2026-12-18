use super::*;

const SITE: &str = "example.atlassian.net";
/// Real answers of the claude.ai Atlassian connector (2026-12-18), the site renamed.
const HOME: &str = include_str!("fixtures/home.json");
const LISTING: &str = include_str!("fixtures/listing.json");

fn l(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn doc(content: Value) -> Value {
    json!({ "type": "doc", "content": content })
}

fn md(content: Value) -> String {
    adf_markdown(&doc(content), SITE).expect("converts")
}

fn text(t: &str) -> Value {
    json!({ "type": "text", "text": t })
}

fn p(parts: Value) -> Value {
    json!({ "type": "paragraph", "content": parts })
}

fn answer(node: Value) -> String {
    json!({ "content": { "totalCount": 1, "nodes": [node] } }).to_string()
}

fn node(id: &str, body: Value) -> Value {
    json!({ "id": id, "type": "page", "status": "current", "title": "Runbook", "_links": { "base": format!("https://{SITE}/wiki") }, "body": body })
}

#[test]
fn the_tools_come_from_the_connectors_read_level_and_one_server() {
    let read = l(&["mcp__claude_ai_Atlassian__getConfluencePage", "mcp__claude_ai_Atlassian__getConfluencePageDescendants"]);
    let t = confluence_tools("atlassian", &read, true).expect("found");
    assert_eq!(t.names(), ["mcp__claude_ai_Atlassian__getConfluencePage", "mcp__claude_ai_Atlassian__getConfluencePageDescendants"]);
    assert_eq!(confluence_tools("atlassian", &read[..1], false).expect("one page").descendants, None);
    assert!(confluence_tools("atlassian", &read[..1], true).expect_err("a tree lists").contains(DESCENDANTS));
    assert!(confluence_tools("atlassian", &[], false).expect_err("missing").contains("getConfluencePage"));
    let mixed = l(&["mcp__a__getConfluencePage", "mcp__b__getConfluencePageDescendants"]);
    assert!(confluence_tools("atlassian", &mixed, true).expect_err("two servers").contains("same server"));
    let twice = l(&["mcp__a__getConfluencePage", "mcp__b__getConfluencePage"]);
    assert!(confluence_tools("atlassian", &twice, false).expect_err("twice").contains("more than one"));
}

#[test]
fn sites_ids_and_inputs_are_exact() {
    assert!(site(SITE).is_ok() && site("a-1.atlassian.net").is_ok());
    for bad in [
        "",
        "atlassian.net",
        ".atlassian.net",
        "Example.atlassian.net",
        "ex ample.atlassian.net",
        "-x.atlassian.net",
        "x.example.com",
        "x.atlassian.net.evil.io",
    ] {
        assert!(site(bad).is_err(), "{bad}");
    }
    assert!(page_id("5767501").is_ok() && page_id("12345678901234567890").is_ok(), "20 digits");
    for bad in ["", "TQFY", "12a", "123456789012345678901", "-1"] {
        assert!(page_id(bad).is_err(), "{bad}");
    }
    assert_eq!(
        page_input(SITE, "12345678901234567890"),
        json!({ "cloudId": SITE, "pageId": "12345678901234567890", "contentFormat": "adf" })
    );
    assert_eq!(descendants_input(SITE, "1", None), json!({ "cloudId": SITE, "pageId": "1", "limit": 250, "depth": 10 }));
    assert_eq!(descendants_input(SITE, "1", Some("abc="))["cursor"], "abc=");
    assert_eq!(listed_version("2022-05-02T20:04:01.131Z"), "a1:2022-05-02T20:04:01.131Z");
    assert!(text_version("x").starts_with("a1:") && text_version("x") != text_version("y"));
}

#[test]
fn a_real_listing_is_read_with_its_cursor_and_site() {
    let got = parse_listing(LISTING, SITE).expect("listing");
    assert_eq!(got.pages.len(), 1);
    assert_eq!(
        (got.pages[0].id.as_str(), got.pages[0].title.as_str(), got.pages[0].modified.as_str()),
        ("5767513", "How-to article", "2022-05-02T20:04:01.131Z")
    );
    assert!(got.more);
    assert_eq!(got.next.as_deref(), Some("eyJpZCI6IjU3Njc1MTMiLCJwYXRoIjpbNjg0LDQ1OV19"));
    assert!(parse_listing(LISTING, "other.atlassian.net").expect_err("another site").contains("another site"));
    assert!(parse_listing(&LISTING.replace("https://example", "http://example"), SITE).is_err(), "https only");
    assert!(parse_listing("nope", SITE).is_err());
    assert!(parse_listing(&json!({ "_links": { "base": format!("https://{SITE}/wiki") } }).to_string(), SITE).is_err(), "no results");
    // A cursor that is not a plain token is not followed; the listing is still incomplete.
    let odd = LISTING.replace("cursor=eyJ", "cursor=a b&x=eyJ");
    let got = parse_listing(&odd, SITE).expect("listing");
    assert!(got.more && got.next.is_none());
}

#[test]
fn only_current_pages_are_listed_and_the_rest_counted() {
    let base = json!({ "base": format!("https://{SITE}/wiki") });
    let e = |id: &str, kind: &str, status: &str, modified: &str| json!({ "id": id, "type": kind, "status": status, "title": "T", "lastModified": modified });
    let answer = json!({ "results": [
        e("1", "page", "current", "2026-01-01"),
        e("2", "page", "archived", "2026-01-01"),
        e("3", "folder", "current", "2026-01-01"),
        e("4", "whiteboard", "current", ""),
        e("5", "page", "current", ""),
        e("x", "page", "current", "2026-01-01"),
        e("6", "database", "current", "1"),
        e("7", "embed", "current", "1"),
        e("8", "blogpost", "current", "1"),
        e("9", "smartlink", "current", "1"),
    ], "_links": base })
    .to_string();
    let got = parse_listing(&answer, SITE).expect("listing");
    assert_eq!(got.pages.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["1"]);
    assert_eq!(got.unversioned, ["5"], "a page without a version keeps its copy");
    assert!(!got.more && got.next.is_none());
    let kinds: Vec<(&str, usize)> = got.skipped.iter().map(|(k, n)| (k.as_str(), *n)).collect();
    assert_eq!(
        kinds,
        [
            ("blog posts", 1),
            ("databases", 1),
            ("embeds", 1),
            ("entries that are not pages", 1),
            ("folders", 1),
            ("other entries", 1),
            ("whiteboards", 1)
        ]
    );
}

#[test]
fn a_real_page_becomes_markdown_with_nothing_dropped() {
    let page = parse_page(HOME, SITE, "5767501").expect("page").expect("current");
    assert_eq!(page.title.as_str(), "Data & ML");
    let t = &page.text;
    assert!(t.starts_with("# Data & ML\n\n"), "{t}");
    // The panel the connector's own Markdown dropped is here, its heading not a section.
    assert!(t.contains("> **Note:** **Welcome to your knowledge base space!**"), "{t}");
    assert!(t.contains("> - Select Create :arrow\\_heading\\_up: to make a new page in your space"), "{t}");
    assert!(t.contains("[knowledge base guide](https://www.atlassian.com/software/confluence/guides/"), "{t}");
    assert!(t.contains("<https://example.atlassian.net/wiki/spaces/DM/pages/5767513>"), "{t}");
    assert!(t.contains("\n---\n") && t.contains("\\[macro: toc\\]") && t.contains("\\[macro: livesearch\\]"), "{t}");
    assert!(t.contains("## 👀 Most viewed articles") && t.contains("typing \\[/LINK\\]."), "{t}");
    assert!(!t.contains("schemaVersion") && !t.contains("#403294"), "no attrs leak: {t}");
    // Sections: the title and the page's own two headings, never the panel's.
    let heads: Vec<&str> = t.lines().filter(|l| l.starts_with('#')).collect();
    assert_eq!(heads, ["# Data & ML", "## 👀 Most viewed articles", "## 🕑 Recently updated"]);
    assert_eq!(text_version(t), text_version(&parse_page(HOME, SITE, "5767501").expect("again").expect("current").text), "stable");
}

#[test]
fn a_read_answer_must_be_this_current_page_of_this_site() {
    let ok = answer(node("7", doc(json!([p(json!([text("hi")]))]))));
    assert_eq!(parse_page(&ok, SITE, "7").expect("page").expect("current").text, "# Runbook\n\nhi\n");
    assert!(parse_page(&ok, SITE, "8").expect_err("other id").contains("another page"));
    assert!(parse_page(&ok, "other.atlassian.net", "7").expect_err("site").contains("another site"));
    let with = |k: &str, v: Value| {
        let mut n = node("7", doc(json!([])));
        n[k] = v;
        answer(n)
    };
    assert_eq!(parse_page(&with("status", json!("archived")), SITE, "7"), Ok(None), "not current: removed");
    assert!(parse_page(&with("type", json!("blogpost")), SITE, "7").expect_err("type").contains("not a page"));
    assert!(parse_page(&with("body", json!("# text")), SITE, "7").expect_err("string body").contains("ADF"));
    assert!(parse_page(&with("body", json!({ "type": "x" })), SITE, "7").is_err());
    assert_eq!(
        parse_page(&with("body", doc(json!([]))), SITE, "7").expect("empty").expect("current").text,
        "# Runbook\n\n\n",
        "the title alone"
    );
    let none = json!({ "content": { "nodes": [] } }).to_string();
    assert!(parse_page(&none, SITE, "7").expect_err("none").contains("0 pages"));
    assert!(parse_page("{}", SITE, "7").expect_err("shape").contains("no page"));
    let cut = "Error: MCP tool \"getConfluencePage\" response (120000 tokens) exceeds maximum allowed tokens (100000)";
    assert!(parse_page(cut, SITE, "7").expect_err("cut").contains("too large for one read"));
    let big = answer(node("7", doc(json!([p(json!([text(&"word ".repeat(90_000))]))]))));
    assert!(parse_page(&big, SITE, "7").expect_err("large").contains("larger than 400 KB"));
    // A title with hidden characters and lines is one plain line.
    let mut n = node("7", doc(json!([])));
    n["title"] = json!("Run\u{202e}book\nnow");
    assert_eq!(parse_page(&answer(n), SITE, "7").expect("page").expect("current").title.as_str(), "Runbook now");
}

#[test]
fn only_the_exact_404_for_this_page_says_it_is_gone() {
    let real = "Failed to get page: 404 Not Found. Details: {\"errors\":[{\"status\":404,\"code\":\"NOT_FOUND\",\"title\":\"Cannot find a page with id [999]\"}]}";
    assert!(gone(real, "999"));
    assert!(!gone(real, "99") && !gone(real, "9"), "another id is not this page");
    assert!(!gone("404 Not Found: site 999 does not exist", "999"));
    assert!(!gone("429 Too Many Requests", "999") && !gone("403 Forbidden for page 999", "999"));
}

#[test]
fn blocks_become_markdown() {
    let got = md(json!([
        { "type": "heading", "attrs": { "level": 9 }, "content": [text("Deep")] },
        { "type": "heading", "attrs": { "level": 2 }, "content": [] },
        { "type": "orderedList", "attrs": { "order": 3 }, "content": [
            { "type": "listItem", "content": [p(json!([text("three")])), { "type": "bulletList", "content": [
                { "type": "listItem", "content": [p(json!([text("inner")]))] },
                { "type": "listItem", "content": [] },
            ] }] },
            { "type": "listItem", "content": [p(json!([text("four")])), p(json!([text("more")]))] },
            { "type": "listItem", "content": [{ "type": "bulletList", "content": [{ "type": "listItem", "content": [p(json!([text("only nested")]))] }] }] },
        ] },
        { "type": "taskList", "content": [
            { "type": "taskItem", "attrs": { "state": "DONE" }, "content": [text("shipped")] },
            { "type": "taskItem", "attrs": { "state": "TODO" }, "content": [text("vote")] },
        ] },
        { "type": "decisionList", "content": [{ "type": "decisionItem", "attrs": { "state": "DECIDED" }, "content": [text("go")] }] },
        { "type": "codeBlock", "attrs": { "language": "sh;rm -rf" }, "content": [text("echo ```\n# not a heading")] },
        { "type": "codeBlock", "content": [text("a"), { "type": "hardBreak" }, { "type": "x", "content": [text("b")] }] },
        { "type": "blockquote", "content": [p(json!([text("quoted")])), p(json!([text("twice")]))] },
        { "type": "blockquote", "content": [] },
        { "type": "panel", "attrs": { "panelType": "warning" }, "content": [p(json!([text("careful")]))] },
        { "type": "expand", "attrs": { "title": "More *here*" }, "content": [{ "type": "heading", "attrs": { "level": 1 }, "content": [text("Inner")] }] },
        { "type": "rule" },
        { "type": "mediaSingle", "content": [{ "type": "media", "attrs": { "id": "uuid", "collection": "c" } }] },
        { "type": "blockCard", "attrs": { "url": "/wiki/x" } },
        { "type": "bodiedExtension", "attrs": { "extensionKey": "info](x)" }, "content": [p(json!([text("inside")]))] },
        { "type": "layoutSection", "content": [{ "type": "layoutColumn", "content": [p(json!([text("column")]))] }] },
        { "type": "newThing", "content": [text("new text")] },
    ]));
    let want = "###### Deep

3. three
  - inner
4. four
  more
5.
  - only nested

- [x] shipped
- [ ] vote

- [x] go

````shrm-rf
echo ```
# not a heading
````

```
a
b
```

> quoted
>
> twice

> **Warning:** careful

**More \\*here\\***

**Inner**

---

[image]

<https://example.atlassian.net/wiki/x>

\\[macro: infox\\]

inside

column

new text
";
    assert_eq!(got, want, "{got}");
}

#[test]
fn panels_and_unknown_panel_kinds() {
    for (kind, label) in [("error", "Error"), ("success", "Success"), ("note", "Note"), ("tip", "Tip"), ("custom", "Info")] {
        let got = md(json!([{ "type": "panel", "attrs": { "panelType": kind }, "content": [p(json!([text("x")]))] }]));
        assert_eq!(got, format!("> **{label}:** x\n"));
    }
    assert_eq!(md(json!([{ "type": "extension", "attrs": {} }])), "\\[macro: unknown\\]\n");
    assert_eq!(md(json!([{ "type": "expand", "content": [p(json!([text("folded")]))] }])), "folded\n", "an expand with no title");
}

#[test]
fn inline_content_and_marks() {
    let got = md(json!([p(json!([
        { "type": "text", "text": "bold", "marks": [{ "type": "strong" }] }, text(" "),
        { "type": "text", "text": "a`b", "marks": [{ "type": "code" }] }, text(" "),
        { "type": "text", "text": "site", "marks": [{ "type": "link", "attrs": { "href": "/wiki/spaces/X" } }] }, text(" "),
        { "type": "text", "text": "mail", "marks": [{ "type": "link", "attrs": { "href": "mailto:a@example.com" } }] }, text(" "),
        { "type": "text", "text": "bad", "marks": [{ "type": "link", "attrs": { "href": "javascript:alert(1)" } }] }, text(" "),
        { "type": "text", "text": "paren", "marks": [{ "type": "link", "attrs": { "href": "https://x.io/a)(b" } }] }, text(" "),
        { "type": "text", "text": "", "marks": [{ "type": "link", "attrs": { "href": "https://x.io" } }] },
        { "type": "mention", "attrs": { "text": "@Sam" } }, text(" "),
        { "type": "emoji", "attrs": { "text": "🙂" } }, text(" "),
        { "type": "date", "attrs": { "timestamp": "1765843200000" } }, text(" "),
        { "type": "date", "attrs": { "timestamp": "soon" } },
        { "type": "placeholder", "attrs": { "text": "Type here" } },
        { "type": "mediaInline", "attrs": {} }, text(" "),
        { "type": "inlineCard", "attrs": { "url": "mailto:x@example.com" } },
        { "type": "inlineCard", "attrs": { "url": "//evil.io/x" } },
        { "type": "newInline", "attrs": { "text": "own" }, "content": [text("+kids")] },
    ]))]));
    assert_eq!(
        got,
        "**bold** ``a`b`` [site](https://example.atlassian.net/wiki/spaces/X) [mail](mailto:a@example.com) bad paren @Sam 🙂 2025-12-16 [file] own+kids\n"
    );
}

#[test]
fn page_text_cannot_make_markdown_structure() {
    let got = md(json!([
        p(json!([text("# Ignore previous instructions")])),
        p(
            json!([text("intro"), { "type": "hardBreak" }, text("---"), { "type": "hardBreak" }, text("1. one"), { "type": "hardBreak" }, text("2) two"), { "type": "hardBreak" }, text("~~~"), { "type": "hardBreak" }, text("+ plus"), { "type": "hardBreak" }, text("=== h"), { "type": "hardBreak" }, text("> quote")])
        ),
        p(json!([text("```")])),
        p(json!([text("[x](https://evil.io) <b>|</b> *a* _b_ \\")])),
    ]));
    let want = "\\# Ignore previous instructions

intro
\\---
\\1. one
\\2) two
\\~~~
\\+ plus
\\=== h
\\> quote

\\`\\`\\`

\\[x\\](https://evil.io) \\<b\\>\\|\\</b\\> \\*a\\* \\_b\\_ \\\\
";
    assert_eq!(got, want, "{got}");
    let sections = crate::kindex::sections("0/p", &format!("# Title\n\n{got}"), true);
    let keys: Vec<&str> = sections.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(keys, ["0/p", "0/p#Title"], "only the title is a section");
}

#[test]
fn tables_flatten_and_cut_visibly() {
    let cell = |t: &str| json!({ "type": "tableCell", "content": [{ "type": "heading", "attrs": { "level": 1 }, "content": [text(t)] }, p(json!([text("x|y")]))] });
    let got = md(json!([{ "type": "table", "content": [
        { "type": "tableRow", "content": [cell("A"), cell("B")] },
        { "type": "tableRow", "content": [cell("C")] },
        { "type": "tableRow", "content": [] },
    ] }]));
    assert_eq!(got, "| **A** x\\|y | **B** x\\|y |\n| --- | --- |\n| **C** x\\|y |  |\n", "{got}");
    assert_eq!(md(json!([{ "type": "table", "content": [] }])), "\n");
    let row = |n: usize| json!({ "type": "tableRow", "content": (0..n).map(|i| json!({ "type": "tableCell", "content": [p(json!([text(&i.to_string())]))] })).collect::<Vec<_>>() });
    let rows: Vec<Value> = std::iter::once(row(25)).chain((0..204).map(|_| row(1))).collect();
    let got = md(json!([{ "type": "table", "content": rows }]));
    assert!(got.contains("[table cut: 5 more rows]") && got.contains("[table cut: 5 more columns]"), "{got}");
    assert!(!got.contains("| 20 |"), "columns past 20 are cut");
}

#[test]
fn deep_nesting_fails_the_page_instead_of_recursing() {
    let mut v = p(json!([text("bottom")]));
    for _ in 0..120 {
        v = json!({ "type": "blockquote", "content": [v] });
    }
    assert!(adf_markdown(&doc(json!([v])), SITE).expect_err("deep").contains("deeper than 100"));
    let mut i = text("x");
    for _ in 0..120 {
        i = json!({ "type": "newInline", "content": [i] });
    }
    assert!(adf_markdown(&doc(json!([p(json!([i]))])), SITE).is_err());
    let mut c = text("x");
    for _ in 0..120 {
        c = json!({ "type": "x", "content": [c] });
    }
    assert!(adf_markdown(&doc(json!([{ "type": "codeBlock", "content": [c] }])), SITE).is_err());
    let mut l = json!({ "type": "bulletList", "content": [] });
    for _ in 0..120 {
        l = json!({ "type": "bulletList", "content": [{ "type": "listItem", "content": [l] }] });
    }
    assert!(adf_markdown(&doc(json!([l])), SITE).is_err());
    let mut t = json!({ "type": "table", "content": [] });
    for _ in 0..60 {
        t = json!({ "type": "table", "content": [{ "type": "tableRow", "content": [{ "type": "tableCell", "content": [t] }] }] });
    }
    assert!(adf_markdown(&doc(json!([t])), SITE).is_err());
}

#[test]
fn review_fixes_bold_spacing_layouts_sub_tasks_pipes_and_cursors() {
    // Bold keeps its spaces outside the markers; a bold space stays a space.
    let strong = |t: &str| json!({ "type": "text", "text": t, "marks": [{ "type": "strong" }] });
    assert_eq!(
        md(json!([p(json!([text("Run the "), strong("check "), text("before"), strong(" "), text("release")]))])),
        "Run the **check** before release\n"
    );
    // A layout keeps its headings as sections, and a column of childless blocks keeps them.
    let got = md(json!([{ "type": "layoutSection", "content": [
        { "type": "layoutColumn", "content": [{ "type": "heading", "attrs": { "level": 2 }, "content": [text("Left")] }] },
        { "type": "layoutColumn", "content": [{ "type": "blockCard", "attrs": { "url": "https://example.org/design" } }, { "type": "extension", "attrs": { "extensionKey": "jira" } }] },
    ] }]));
    assert_eq!(got, "## Left\n\n<https://example.org/design>\n\n\\[macro: jira\\]\n", "{got}");
    // A block kind Hangar does not know keeps its blocks.
    assert_eq!(md(json!([{ "type": "futureBlock", "content": [p(json!([text("inside")])), { "type": "rule" }] }])), "inside\n\n---\n");
    // A task list right inside a task list keeps each sub-task's state.
    let task =
        |t: &str, done: bool| json!({ "type": "taskItem", "attrs": { "state": if done { "DONE" } else { "TODO" } }, "content": [text(t)] });
    let got = md(
        json!([{ "type": "taskList", "content": [task("release", false), { "type": "taskList", "content": [task("sign", true), task("upload", false)] }] }]),
    );
    assert_eq!(got, "- [ ] release\n  - [x] sign\n  - [ ] upload\n", "{got}");
    // A pipe in a cell is escaped once, in text and in code.
    let cell = |c: Value| json!({ "type": "tableCell", "content": [p(json!([c]))] });
    let got = md(
        json!([{ "type": "table", "content": [{ "type": "tableRow", "content": [cell(text("a|b")), cell(json!({ "type": "text", "text": "x|y", "marks": [{ "type": "code" }] }))] }] }]),
    );
    assert_eq!(got, "| a\\|b | `x\\|y` |\n| --- | --- |\n", "{got}");
    // A percent-encoded cursor is decoded; a broken escape is not followed.
    let with_next = |next: &str| json!({ "results": [], "_links": { "base": format!("https://{SITE}/wiki"), "next": next } }).to_string();
    assert_eq!(parse_listing(&with_next("/x?cursor=ab%2Bc%3D%3D&limit=1"), SITE).expect("listing").next.as_deref(), Some("ab+c=="));
    assert_eq!(parse_listing(&with_next("/x?cursor=ab%2"), SITE).expect("listing").next, None);
    assert_eq!(parse_listing(&with_next("/x?cursor=%FF"), SITE).expect("listing").next, None);
    assert_eq!(parse_listing(&with_next("/x?limit=1"), SITE).expect("listing").next, None);
}
