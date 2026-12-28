use super::*;

/// Real answers of the claude.ai Notion connector (captured 2026-12-28, throwaway pages in Notion's Trash).
const ROOT: &str = include_str!("fixtures/03-fetch-root.json");
const CHILD: &str = include_str!("fixtures/04-fetch-child.json");
const MISSING: &str = include_str!("fixtures/05-fetch-missing.error.json");
const TRASHED: &str = include_str!("fixtures/16-fetch-trashed.json");
const PARENT_AFTER: &str = include_str!("fixtures/17-fetch-parent-after-child-trashed.json");
const REPLACE_REFUSED: &str = include_str!("fixtures/09-replace-with-children.error.json");
const RESTORE_UNCONFIRMED: &str = include_str!("fixtures/12-restore-version-unconfirmed.error.json");

const ROOT_ID: &str = "44440290-af6c-815a-a744-c4ba7d8a3e5e";
const CHILD_ID: &str = "44440290-af6c-818a-b5fd-f69dacf26563";

fn l(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn md(content: &str) -> String {
    convert(content).expect("converts").markdown
}

/// A fetch answer around some content.
fn answer(content: &str, extra: Value) -> String {
    let text = format!(
        "Here is the result of \"fetch\" as of 2026-12-28T06:47:09.763Z:\n<page url=\"https://app.notion.com/p/{}\">\n<ancestor-path></ancestor-path>\n<content>\n{content}\n</content>\n</page>",
        plain(ROOT_ID)
    );
    with_text(&text, extra)
}

/// A fetch answer with exactly this text.
fn with_text(text: &str, extra: Value) -> String {
    let mut v = json!({ "metadata": { "type": "page" }, "title": "Notes", "url": format!("https://app.notion.com/p/{}", plain(ROOT_ID)), "text": text });
    for (k, x) in extra.as_object().cloned().unwrap_or_default() {
        v[k] = x;
    }
    v.to_string()
}

#[test]
fn the_tool_comes_from_the_connectors_read_level_and_one_name() {
    let read = l(&["mcp__claude_ai_Notion__notion-fetch", "mcp__claude_ai_Notion__notion-search"]);
    assert_eq!(notion_tools("notion", &read).expect("found").names(), ["mcp__claude_ai_Notion__notion-fetch"]);
    assert!(notion_tools("notion", &[]).expect_err("missing").contains("notion-fetch"));
    let twice = l(&["mcp__a__notion-fetch", "mcp__b__notion-fetch"]);
    assert!(notion_tools("notion", &twice).expect_err("twice").contains("more than one"));
    // A tool of another name, or one that is not an MCP tool, is not it.
    assert!(notion_tools("notion", &l(&["notion-fetch", "mcp__x__not-notion-fetch"])).is_err());
}

#[test]
fn ids_and_inputs_are_exact() {
    let plain_id = "44440290af6c815aa744c4ba7d8a3e5e";
    for raw in [
        plain_id,
        ROOT_ID,
        "https://app.notion.com/p/44440290af6c815aa744c4ba7d8a3e5e?pvs=204",
        "https://www.notion.so/team/Test-Hangar-44440290af6c815aa744c4ba7d8a3e5e",
        "https://example.notion.site/44440290af6c815aa744c4ba7d8a3e5e",
    ] {
        assert_eq!(page_id(raw).as_deref(), Ok(ROOT_ID), "{raw}");
    }
    assert!(page_id("https://www.notion.so/44440290af6c815aa744c4ba7d8a3e5e?v=aaaabbbbccccddddeeeeffff00001111").is_err());
    assert!(page_id("https://evil.example/p/44440290af6c815aa744c4ba7d8a3e5e").is_err() && page_id("TQFY").is_err());
    assert_eq!(plain(ROOT_ID), plain_id);
    assert_eq!(fetch_input(ROOT_ID, None), json!({ "id": plain_id }));
    assert_eq!(fetch_input(ROOT_ID, Some("ws1")), json!({ "id": plain_id, "workspace": "ws1" }));
    assert!(text_version("a").starts_with("n1:") && text_version("a") != text_version("b"));
}

#[test]
fn only_the_exact_not_found_for_this_page_says_it_is_gone() {
    assert!(gone(MISSING, "44440290-af6c-81ff-a744-c4ba7d8a0000"));
    assert!(gone(MISSING, "44440290af6c81ffa744c4ba7d8a0000"), "either spelling");
    assert!(!gone(MISSING, ROOT_ID), "another page's error is not this page gone");
    for other in [
        "503 Service Unavailable",
        "{\"code\":\"rate_limited\",\"message\":\"slow down 44440290-af6c-81ff-a744-c4ba7d8a0000\"}",
        "{\"code\":\"unauthorized\",\"message\":\"Could not find page with ID: 44440290-af6c-81ff-a744-c4ba7d8a0000\"}",
        "not json object_not_found 44440290-af6c-81ff-a744-c4ba7d8a0000",
    ] {
        assert!(!gone(other, "44440290-af6c-81ff-a744-c4ba7d8a0000"), "{other}");
    }
}

#[test]
fn a_validation_error_is_a_client_error_the_service_names_as_such() {
    assert!(is_validation_error(REPLACE_REFUSED) && is_validation_error(RESTORE_UNCONFIRMED));
    assert!(
        !is_validation_error(MISSING)
            && !is_validation_error("validation_error")
            && !is_validation_error("{\"code\":\"validation_error\"}")
    );
    let retryable = REPLACE_REFUSED.replace("\"tool_error_retryable\":\"false\"", "\"tool_error_retryable\":\"true\"");
    assert!(!is_validation_error(&retryable));
}

#[test]
fn a_captured_page_converts_to_plain_markdown_with_its_child_listed() {
    let f = parse_fetch(ROOT).expect("page");
    assert_eq!((f.id.as_str(), f.title.as_str(), f.deleted), (ROOT_ID, "Test Hangar", false));
    assert!(
        f.converted.markdown.contains("A short paragraph with **bold** text and a link (https://example.com)."),
        "<b> is bold, a link is text"
    );
    assert!(
        f.converted.markdown.contains("- first point\n- second point")
            && f.converted.markdown.contains("1. Does the read keep numbered lists?")
    );
    assert!(f.converted.markdown.contains("| Name | Value |\n| --- | --- |\n| alpha | 1 |"), "a table stays a table");
    assert!(f.converted.lossy.is_empty(), "everything on it is plain Markdown: {:?}", f.converted.lossy);
    assert_eq!(f.converted.children, [Child { id: CHILD_ID.into(), title: Title::parse("Weekly notes") }]);
    assert!(
        !f.converted.markdown.contains("<page") && !f.converted.markdown.contains("Weekly notes"),
        "children are listed, not in the text"
    );
    let doc = page_markdown(&f).expect("document");
    assert!(doc.starts_with("# Test Hangar\n\nThrowaway page"), "{doc}");
    assert!(doc.contains("- \\[page: Weekly notes\\]"), "{doc}");
    assert!(!doc.contains("as of") && !doc.contains("2026-12-28"), "the time of the read is never part of the text");
}

#[test]
fn a_childs_answer_does_not_name_its_parent_and_a_reread_gives_the_same_text() {
    let f = parse_fetch(CHILD).expect("page");
    assert_eq!((f.id.as_str(), f.title.as_str()), (CHILD_ID, "Weekly notes"));
    assert_eq!(f.parent_title.as_deref(), Some("Test Hangar"), "the parent is named by its title only");
    assert_eq!(parse_fetch(ROOT).expect("page").parent_title, None);
    assert!(f.converted.children.is_empty());
    let once = page_markdown(&f).expect("text");
    // The same page read again, at another time: the same text and version.
    let later = CHILD.replace("2026-12-28T06:47:09.785Z", "2027-01-05T10:00:00.000Z");
    let again = page_markdown(&parse_fetch(&later).expect("page")).expect("text");
    assert_eq!((text_version(&once), once.as_str()), (text_version(&again), again.as_str()));
    assert_eq!(once, "# Weekly notes\n\n## This week\n\n- Reviewed three pull requests.\n- Wrote the release plan.\n");
}

#[test]
fn a_trashed_page_says_so_and_its_parent_no_longer_lists_it() {
    let t = parse_fetch(TRASHED).expect("page");
    assert!(t.deleted && t.converted.markdown.is_empty() && t.id == CHILD_ID);
    let p = parse_fetch(PARENT_AFTER).expect("page");
    assert!(p.converted.children.is_empty() && !p.deleted, "the parent read after it: the child is gone from it");
}

#[test]
fn an_answer_must_be_a_page_that_was_not_cut() {
    for (bad, says) in [
        ("not json", "not JSON"),
        ("{\"metadata\":{\"type\":\"database\"}}", "a database, not a page"),
        ("{\"metadata\":{}}", "not a page"),
        ("{\"metadata\":{\"type\":\"page\"}}", "no page text"),
        ("{\"metadata\":{\"type\":\"page\"},\"text\":\"nothing\"}", "has no page"),
    ] {
        assert!(parse_fetch(bad).expect_err(bad).contains(says), "{bad}");
    }
    assert!(parse_fetch(&answer("x", json!({ "truncated": true }))).expect_err("cut").contains("cut the page short"));
    assert!(parse_fetch(&answer("x", json!({ "truncated": false }))).is_ok());
    let other = answer("x", json!({ "url": "https://app.notion.com/p/aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa" }));
    assert!(parse_fetch(&other).expect_err("two pages").contains("two different pages"));
    let page = |tag: &str, rest: &str| with_text(&format!("As of now:\n{tag}\n{rest}"), json!({}));
    let ok = "<ancestor-path></ancestor-path>\n<content>\nx\n</content>\n</page>";
    assert!(parse_fetch(&page("<page url=\"https://app.notion.com/p/44440290af6c815aa744c4ba7d8a3e5e\">", ok)).is_ok());
    assert!(
        parse_fetch(&page("<page url=\"https://evil.example/p/44440290af6c815aa744c4ba7d8a3e5e\">", ok))
            .expect_err("not Notion")
            .contains("not a Notion page")
    );
    assert!(parse_fetch(&page("<page url=\"x\" bad=>", ok)).expect_err("no address").contains("no address"));
    let page_ok = "<page url=\"https://app.notion.com/p/44440290af6c815aa744c4ba7d8a3e5e\">";
    assert!(
        parse_fetch(&page(page_ok, "<ancestor-path></ancestor-path>\n</page>")).expect_err("no content").contains("no content section")
    );
    assert!(
        parse_fetch(&page(page_ok, "<blank-page>This page is blank.</blank-page>\n</page>")).expect("blank").converted.markdown.is_empty()
    );
    assert!(parse_fetch(&with_text("As of now:\n<page url=\"x\"", json!({}))).expect_err("open").contains("not closed"));
}

#[test]
fn blocks_the_connector_did_not_return_are_counted_and_marked() {
    // Not yet seen on a real page: from the tool's documented fields.
    let f = parse_fetch(&answer("Text.", json!({ "unknown_block_count": 3 }))).expect("page");
    assert_eq!(f.unknown_blocks, 3);
    assert!(page_markdown(&f).expect("text").contains("\\[3 blocks the connector did not return\\]"));
    let ids = parse_fetch(&answer("Text.", json!({ "unknown_block_ids": ["a", "b"] }))).expect("page");
    assert_eq!(ids.unknown_blocks, 2);
    let big = Fetched { converted: Converted { markdown: "x".repeat(crate::kdrive::MAX_TEXT + 1), ..Default::default() }, ..f };
    assert!(page_markdown(&big).expect_err("large").contains("larger than 400 KB"));
}

#[test]
fn page_text_cannot_make_markdown_structure_or_tags() {
    // A `<` that is not a Notion tag is text; a tag-shaped name Notion does not have is text; an escaped tag is text.
    assert_eq!(
        md("a < b and <script>alert(1)</script> and \\<b>x\\</b>"),
        "a \\< b and \\<script\\>alert(1)\\</script\\> and \\<b\\>x\\</b\\>"
    );
    // Code is text like the rest (escaped, tags in it never read as tags): no fence or span is left to disagree about.
    assert_eq!(
        md("`<b>x</b>` and\n```html\n<page url=\"https://app.notion.com/p/aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa\">x</page>\n```"),
        "\\`\\<b\\>x\\</b\\>\\` and\n\\`\\`\\`html\n\\<page url=\"https://app.notion.com/p/aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa\"\\>x\\</page\\>\n\\`\\`\\`"
    );
    let c = convert("text <page url=\"https://app.notion.com/p/aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa\">victim</page> more").expect("converts");
    assert!(c.children.is_empty(), "a page tag in the middle of a line is text, never a child to follow: {c:?}");
    assert_eq!(c.markdown, "text victim more");
    let c = convert("<page url=\"javascript:alert(1)\">x</page>").expect("converts");
    assert!(c.children.is_empty() && c.lossy.contains("page"), "{c:?}");
    // Links are text: the address only when it is a web or mail address; images are not loaded.
    assert_eq!(
        md("[a](https://x.example/p) [b](javascript:alert(1)) [c](data:text/html,x) [d](/rel) [e](mailto:a@b.c) [f](#top) [g](plain)"),
        "a (https://x.example/p) b c d e (mailto:a@b.c) f g"
    );
    assert_eq!(md("see ![alt](https://x.example/p.png) here"), "see \\[image\\] here");
    assert_eq!(md("a [broken](link and](more"), "a \\[broken\\](link and\\](more");
    // An unclosed or stray tag changes nothing else.
    assert_eq!(md("one </b> two <b>three"), "one  two **three**");
}

#[test]
fn tags_are_mapped_or_flattened_and_their_meaning_is_recorded() {
    let c = convert("<b>bold</b> <i>it</i> <s>gone</s> <u>under</u> <span color=\"red\">red</span>line<br>next").expect("converts");
    assert_eq!(c.markdown, "**bold** *it* ~~gone~~ under redline\nnext");
    assert_eq!(c.lossy.iter().map(String::as_str).collect::<Vec<_>>(), ["span", "u"], "only what Markdown cannot keep");
    assert_eq!(md("<b> padded </b>x <b> </b>"), "**padded** x");
    let c = convert("<callout icon=\"x\" color=\"gray_bg\">\n\t## Heading\n\tText\n</callout>\nafter").expect("converts");
    assert_eq!(c.markdown, "> **Heading**\n> Text\n\nafter", "a heading in a callout is not a section");
    assert!(c.lossy.contains("callout"));
    let c = convert("<details>\n<summary>More</summary>\n\t# Inner\n\tBody\n</details>").expect("converts");
    assert_eq!(c.markdown, "**More**\n\n**Inner**\nBody");
    let c = convert("<columns>\n\t<column>\n\t\tLeft\n\t</column>\n\t<column>\n\t\tRight\n\t</column>\n</columns>").expect("converts");
    assert!(c.markdown.contains("Left") && c.markdown.contains("Right") && c.lossy.contains("columns"), "{c:?}");
    let c = convert("<table>\n<tr><td>A | x</td><td>B</td></tr>\n<tr><td>1</td></tr>\n</table>").expect("converts");
    assert_eq!(c.markdown, "| A \\| x | B |\n| --- | --- |\n| 1 |  |");
    let c = convert("Hi <mention-user url=\"user://x\">Ana</mention-user> on <mention-date start=\"2026-12-28\"/> in <mention-page url=\"https://app.notion.com/p/aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa\">Plan</mention-page>")
        .expect("converts");
    assert_eq!(c.markdown, "Hi @Ana on 2026-12-28 in Plan");
    let c = convert("<image source=\"https://x.example/a.png\">cap</image>\n<pdf source=\"x\"/>\n<empty-block/>\n<toc/>\n<synced_block>\n\tShared\n</synced_block>").expect("converts");
    assert_eq!(c.markdown, "\\[image\\]\n\n\\[file\\]\n\nShared");
    let c = convert("<database url=\"https://app.notion.com/p/aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa\">Tasks</database>\n<unknown url=\"x\"/>")
        .expect("converts");
    assert_eq!(c.skipped.get("databases"), Some(&1));
    assert_eq!(c.skipped.get("blocks Notion could not show"), Some(&1));
    let doc = page_markdown(&Fetched {
        id: ROOT_ID.into(),
        title: Title::parse("T"),
        deleted: false,
        url: None,
        edited_at: None,
        parent_title: None,
        converted: c,
        unknown_blocks: 0,
    })
    .expect("text");
    assert!(doc.contains("\\[1 databases not indexed\\]") && doc.contains("\\[database\\]"), "{doc}");
    let c = convert("<equation>x^2</equation> <mark>m</mark> <weird>kept</weird>").expect("converts");
    assert_eq!(c.markdown, "x^2 m \\<weird\\>kept\\</weird\\>");
}

#[test]
fn tables_cut_visibly_and_nesting_past_the_limit_fails_the_page() {
    let rows: String = (0..MAX_ROWS + 3).map(|r| format!("<tr><td>{r}</td></tr>")).collect();
    let c = convert(&format!("<table>{rows}</table>")).expect("converts");
    assert!(
        c.markdown.contains("\\[table cut: 3 more rows\\]") && !c.markdown.contains(&format!("| {} |", MAX_ROWS + 1)),
        "{}",
        c.markdown
    );
    let cells: String = (0..MAX_COLUMNS + 2).map(|r| format!("<td>{r}</td>")).collect();
    let c = convert(&format!("<table><tr>{cells}</tr></table>")).expect("converts");
    assert!(c.markdown.contains("\\[table cut: 2 more columns\\]"), "{}", c.markdown);
    assert_eq!(convert("<table></table><table><tr></tr></table>").expect("empty").markdown, "");
    let deep = "<callout>".repeat(MAX_NESTING + 5);
    assert!(convert(&deep).expect_err("deep").contains("nests deeper"));
    assert!(convert(&"<callout>".repeat(MAX_NESTING - 5)).is_ok());
}

#[test]
fn code_is_escaped_text_and_tags_in_it_are_never_read() {
    assert_eq!(md("```\ncode <b>\n```\nafter <b>x</b>"), "\\`\\`\\`\ncode \\<b\\>\n\\`\\`\\`\nafter **x**");
    assert_eq!(md("```rust\nnever closed <b>"), "\\`\\`\\`rust\nnever closed \\<b\\>");
    assert_eq!(md("an `unclosed span <b>x</b>"), "an \\`unclosed span **x**");
    assert_eq!(md("``a ` b`` <i>x</i>"), "\\`\\`a \\` b\\`\\` *x*");
    assert_eq!(md("é <b>ü</b> \\é"), "é **ü** \\é");
    assert_eq!(md("<b attr=oops>x</b> <b a=\"1\" b>y</b>"), "\\<b attr=oops\\>x **y**");
    assert_eq!(md("<b\nx>"), "\\<b\nx\\>");
    // A quote mark at the start of a line stays; a `>` anywhere else, and a `&` that starts a reference, are escaped.
    assert_eq!(md("> quoted a > b &amp; c &lt;x"), "> quoted a \\> b \\&amp; c \\&lt;x");
    assert_eq!(md("a & b &c and R&D;"), "a & b &c and R\\&D;");
}

const ESCAPED: &str = include_str!("fixtures/20-fetch-escaped.json");
const FRESH_PARENT_WITH_CHILD: &str = include_str!("fixtures/21-fetch-parent-with-child.json");
const FRESH_PARENT_AFTER_TRASH: &str = include_str!("fixtures/22-fetch-parent-after-trash.json");
const RAW_PAGE_TAG_REFUSED: &str = include_str!("fixtures/18-write-raw-page-tag.error.json");
const VIEW: &str = include_str!("fixtures/11-view-version.json");
const FRESH_ID: &str = "44440290-af6c-8148-a8e1-c805400e24c7";
const FRESH_CHILD: &str = "44440290-af6c-81be-8e55-e0d960b730d2";

#[test]
fn a_trashed_child_is_no_longer_listed_by_its_parent() {
    let with = parse_fetch(FRESH_PARENT_WITH_CHILD).expect("page");
    assert_eq!(
        (with.id.as_str(), with.converted.children.iter().map(|c| c.id.as_str()).collect::<Vec<_>>()),
        (FRESH_ID, vec![FRESH_CHILD])
    );
    let after = parse_fetch(FRESH_PARENT_AFTER_TRASH).expect("page");
    assert!(after.converted.children.is_empty());
    // The "as of" time is the version's, so the parent after the trash reads as the version from before the child.
    assert_eq!(after.edited_at.as_deref(), Some("2026-12-28T08:19:18.949Z"));
    assert_eq!(with.edited_at, after.edited_at);
}

#[test]
fn a_typed_less_than_is_escaped_by_notion_so_text_cannot_forge_a_tag() {
    let f = parse_fetch(ESCAPED).expect("page");
    assert!(f.converted.children.is_empty(), "a forged page tag in text is no child: {:?}", f.converted.children);
    assert!(f.converted.markdown.contains("a \\< b") && f.converted.markdown.contains("\\<page url="), "{}", f.converted.markdown);
    assert!(is_validation_error(RAW_PAGE_TAG_REFUSED), "a write with a raw page tag is refused, nothing written");
}

#[test]
fn a_version_of_a_page_converts_like_the_page_read_then() {
    let view: Value = serde_json::from_str(VIEW).expect("fixture");
    let (title, text) = parse_view_version(&view["output"].to_string()).expect("version");
    let read = parse_fetch(include_str!("fixtures/07-fetch-after-insert.json")).expect("page");
    assert_eq!((title.as_str(), text.as_str()), (read.title.as_str(), crate::page::normalize(&read.converted.markdown).as_str()));
    assert_eq!(read.edited_at.as_deref(), Some("2026-12-28T06:47:36.246Z"));
    assert_eq!(
        view_version_input(CHILD_ID, "2026-12-28T06:47:36.246Z", None),
        json!({ "page": plain(CHILD_ID), "time": "2026-12-28T06:47:36.246Z" })
    );
    assert_eq!(view_version_input(CHILD_ID, "t", Some("ws"))["workspace"], "ws");
    for bad in [
        "nope",
        "{\"type\":\"database\"}",
        "{\"type\":\"page\",\"truncated\":true,\"content\":\"x\"}",
        "{\"type\":\"page\",\"content\":\"x\"}",
        "{\"type\":\"page\",\"truncated\":false}",
    ] {
        assert!(parse_view_version(bad).is_err(), "{bad}");
    }
}

#[test]
fn notions_own_link_for_a_bare_address_is_not_a_change() {
    assert_eq!(without_autolinks("see [https://example.com/a?b=c](https://example.com/a?b=c) now"), "see https://example.com/a?b=c now");
    assert_eq!(without_autolinks("[https://x.example/a b](https://x.example/a%20b)"), "https://x.example/a b");
    // A link whose label is not its target is the author's.
    let own = "[https://x.example](https://y.example) and [text](https://x.example) and [http broken](";
    assert_eq!(without_autolinks(own), own);
    assert_eq!(without_autolinks("[https://x.example](https://x.example"), "[https://x.example](https://x.example");
    assert_eq!(without_autolinks("[https://x.example](https://x.example%zz)"), "[https://x.example](https://x.example%zz)");
    assert_eq!(without_autolinks("[https://x.example](https://x.example%e2%28)"), "[https://x.example](https://x.example%e2%28)");
    assert_eq!(without_autolinks("[https://x.example](https://x.example%4"), "[https://x.example](https://x.example%4");
}

#[test]
fn a_line_of_brackets_cannot_make_the_scans_quadratic() {
    let t = std::time::Instant::now();
    for text in ["<".repeat(100_000), "](".repeat(50_000), "`a".repeat(50_000), format!("[{}", "x".repeat(100_000)), "é<".repeat(40_000)] {
        let c = convert(&text).expect("converts");
        assert!(!c.markdown.is_empty());
        let _ = without_autolinks(&text);
    }
    // Generous: quadratic work on 100 KB would take minutes.
    assert!(t.elapsed() < std::time::Duration::from_secs(20), "{:?}", t.elapsed());
    // A target longer than the window is not a link.
    let long = format!("[a]({})", "x".repeat(MAX_TAG + 10));
    assert_eq!(links_left(&md(&long)), 0, "a target past the window is no link");
    assert_eq!(md(&format!("{}![alt](https://x.example/p.png)", "é".repeat(MAX_TAG))), format!("{}\\[image\\]", "é".repeat(MAX_TAG)));
}

/// How many unescaped `[`, `]` or `](` are left in converted text outside code: what could still be a link or a reference.
fn links_left(out: &str) -> usize {
    let mut n = 0;
    let mut chars = out.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '[' | ']' => n += 1,
            _ => {}
        }
    }
    n
}

#[test]
fn a_target_or_label_past_the_window_is_dropped_never_passed_through() {
    let long = "x".repeat(MAX_LINK + 500);
    for text in [
        format!("[x](javascript:{long}) after"),
        format!("![x](data:text/html,{long}) after"),
        format!("[x](https://x.example/{long}) after"),
    ] {
        let out = md(&text);
        assert_eq!(links_left(&out), 0, "{}", &out[..40.min(out.len())]);
    }
    // A label longer than the window: no link or image survives, whatever its target.
    let label = "l".repeat(MAX_LINK + 500);
    for text in [format!("![{label}](https://x.example/p.png)"), format!("[{label}](https://x.example/p)"), format!("![{label}](data:x)")] {
        let out = md(&text);
        assert_eq!(links_left(&out), 0, "{}", &out[out.len().saturating_sub(40)..]);
    }
    assert_eq!(
        md(&format!("[a](javascript:{long}) mid [b](https://ok.example/)")).rsplit_once(" mid ").map(|x| x.1.to_string()).as_deref(),
        Some("b (https://ok.example/)")
    );
}

/// Nothing in converted text can still be Markdown that makes a link, an image, a reference, an autolink, HTML or code:
/// no `[`, `]`, `<` or backtick that is not escaped, no `>` but a quote mark at the
/// start of a line, no `&` that starts a character reference.
fn is_inert(out: &str) -> bool {
    let mut chars = out.chars().peekable();
    let mut line_start = true;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
                line_start = false;
            }
            '[' | ']' | '<' | '`' => return false,
            '>' if !line_start => return false,
            '>' | ' ' | '\t' => {}
            '&' => {
                let rest: String = chars.clone().take(33).take_while(|c| c.is_ascii_alphanumeric() || *c == '#').collect();
                if !rest.is_empty() && chars.clone().nth(rest.len()) == Some(';') {
                    return false;
                }
                line_start = false;
            }
            '\n' => line_start = true,
            _ => line_start = false,
        }
    }
    true
}

#[test]
fn a_link_is_text_and_its_address_is_kept_only_when_it_is_a_web_or_mail_address() {
    let cases = [
        // A title, blanks and Unicode blanks around the address, character references and escapes in the scheme.
        ("[a](javascript:alert(1) \"t\")", "a"),
        ("[a]( javascript:x)", "a"),
        ("[a](\u{a0}javascript:x)", "a"),
        ("[a](\u{200b}javascript:x)", "a"),
        ("[a](javascript&colon;alert(1))", "a"),
        ("[a](javascript&#58;x)", "a"),
        ("[a](javascript&#x3A;x)", "a"),
        ("[a](java&Tab;script:x)", "a"),
        ("[a](java\\script:x)", "a"),
        ("[a](<javascript:x>)", "a"),
        ("[a](&unknown;x)", "a"),
        ("[a](//evil.example/x)", "a"),
        ("[a](data:text/html,x)", "a"),
        ("[a]()", "a"),
        // A reference that decodes to a scheme only on the second round.
        ("[a](javascript&amp;#x3A;alert(1))", "a"),
        ("[a](javascript&amp;amp;#58;x)", "a"),
        ("[a](https&amp;#x3A;//x.example/p)", "a (https://x.example/p)"),
        // An escaped parenthesis does not close the address; the next link is judged on its own.
        ("[x](https://a/\\()[q](javascript:z))", "x (https://a/()q)"),
        // Split by a tag, the text still is one text.
        ("[a](javascript:x<span></span>)", "a"),
        // References and definitions cannot form: every other bracket is escaped.
        ("[a][b]\n\n[b]: javascript:x", "\\[a\\]\\[b\\]\n\n\\[b\\]: javascript:x"),
        ("a ] b [ c", "a \\] b \\[ c"),
        ("[a [b](javascript:z) c](https://ok.example)", "a b c (https://ok.example)"),
        // Images are only the escaped marker `\\[image\\]`, whatever the address.
        ("![a](javascript:x)", "\\[image\\]"),
        ("![a]( https://x.example/p.png \"t\")", "\\[image\\]"),
        ("![a](broken", "!\\[a\\](broken"),
        // Ordinary links still say where they go.
        ("[a](https://x.example/p \"title\") and [b](HTTPS://X.example/Q)", "a (https://x.example/p) and b (HTTPS://X.example/Q)"),
        (
            "[c](https://x.example/p?q=1&amp;r=2) [d](#top) [e](mailto:a@b.c) [f](rel/path)",
            "c (https://x.example/p?q=1&r=2) d e (mailto:a@b.c) f",
        ),
        ("[](https://x.example/only)", "https://x.example/only"),
        ("[**bold**](https://x.example)", "**bold** (https://x.example)"),
    ];
    for (input, want) in cases {
        assert_eq!(md(input), want, "{input:?}");
        assert!(is_inert(&md(input)), "{input:?} -> {:?}", md(input));
    }
}

/// Every input a review found a live link, HTML or code in: the output of each is inert.
#[test]
fn what_reviews_got_through_before_is_inert_now() {
    let long = "x".repeat(MAX_LINK + 10);
    let inputs = [
        // Character references that decode, layer by layer, to a scheme or a marker.
        "[a](javascript&amp;#x3A;alert(1))",
        "[a](https://x.example/&#xE000;b) &#xE000;image&#xE001; \u{e000}image\u{e001}",
        // Fences and code that CommonMark and a scanner can disagree about.
        "    ```\n[a](javascript:x)\n    ```",
        "> ```\n> text\n\n[a](javascript:x) <javascript:alert(1)> <b onclick=x>",
        "- ```\n  code\n\n[a](javascript:x)",
        "``` `info\n<javascript:alert(1)>\n```\n[a](javascript:x)",
        "[a](java`script:x`)",
        "`[a](javascript:x)` `<img src=x onerror=y>` ```\n[b](javascript:y)\n```",
        // Autolinks, HTML, references and definitions.
        "<javascript:alert(1)> <https://x.example> <a href=x>y</a> <!-- c --> <?php ?>",
        "[a]: javascript:x\n\n[a] [a][] ![a][a]",
        // Brackets and backticks in odd places.
        "![[a](javascript:x)](https://x.example) ![]() [![i](p)](q)",
        &format!("[a]({long}) ![i]({long}) [{long}](https://x.example)"),
    ];
    for input in inputs {
        let out = md(input);
        assert!(is_inert(&out), "{input:?} -> {out:?}");
        assert!(!out.chars().any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c)), "a private character came out of {input:?}");
    }
    // A marker Hangar writes never joins what follows it into a link, an image or a definition.
    assert_eq!(md("![a](x)(https://evil.example/)"), "\\[image\\](https://evil.example/)");
    assert_eq!(md("!![a](x)(https://evil.example/p.png)"), "!\\[image\\](https://evil.example/p.png)");
    assert_eq!(md("![a](x): https://evil.example/"), "\\[image\\]: https://evil.example/");
    assert_eq!(
        md("text\n![a](x): https://evil.example/\n\n<image source=\"x\">c</image>(https://evil.example/)"),
        "text\n\\[image\\]: https://evil.example/\n\n\\[image\\]\n\n(https://evil.example/)"
    );
    for input in [
        "![a](x)(https://evil.example/)",
        "!![a](x)(https://evil.example/p.png)",
        "![a](x): https://evil.example/",
        "<file source=\"x\"/>(https://x.example/)",
        "<database url=\"https://app.notion.com/p/aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa\">T</database>(https://x.example/)",
    ] {
        assert!(is_inert(&md(input)), "{input:?} -> {:?}", md(input));
    }
    // A reference that names a private character, or a private character itself, is replaced.
    assert_eq!(md("a \u{e000}image\u{e001} b"), "a \u{fffd}image\u{fffd} b");
    assert!(md("[a](https://x.example/&#xE000;b)").contains("\u{fffd}"));
    // A bare address is text: nothing makes a link of it here (a renderer may link it; the console validates targets itself).
    assert_eq!(md("see https://x.example/a, www.example.com and a@b.example"), "see https://x.example/a, www.example.com and a@b.example");
}

#[test]
fn decreasing_runs_of_backticks_and_brackets_are_linear() {
    let t = std::time::Instant::now();
    let runs: String = (1..=600).rev().map(|n| format!("{} ", "`".repeat(n))).collect();
    for text in [runs, "[".repeat(60_000), "[a](".repeat(30_000), "]".repeat(60_000), "&".repeat(60_000), "![".repeat(30_000)] {
        let out = md(&text);
        assert!(is_inert(&out));
    }
    assert!(t.elapsed() < std::time::Duration::from_secs(30), "{:?}", t.elapsed());
}

#[test]
fn what_an_equation_holds_is_text_and_not_an_unreadable_tag() {
    let c = convert("<equation>x<b+1 and a<y</equation> after <b>bold</b>").expect("converts");
    assert_eq!(c.markdown, "x\\<b+1 and a\\<y after **bold**");
    assert!(c.lossy.contains("equation") && !c.lossy.contains("a tag Hangar could not read"), "{:?}", c.lossy);
    // Not closed: the rest is read as it comes.
    assert!(convert("<equation>x").is_ok());
}

#[test]
fn a_known_tag_that_cannot_be_read_makes_the_page_unwritable_instead_of_text() {
    let long = "x".repeat(MAX_TAG + 100);
    for content in [
        format!("<image source=\"{long}\">cap</image>"),
        "<file source=\"x\nmore\">".to_string(),
        "<video source=bad>".to_string(),
        "<embed>".to_string() + "<pdf",
        format!("<database url=\"{long}\">T</database>"),
    ] {
        let c = convert(&content).expect("converts");
        assert!(c.lossy.contains("a tag Hangar could not read"), "{}: {:?}", &content[..20], c.lossy);
    }
    // A `<` that is not the start of a tag name is only text.
    assert!(convert("a < b <3 <<< <unknown-thing> </x").expect("converts").lossy.is_empty());
}

#[test]
fn a_version_time_must_be_a_time() {
    let with = |t: &str| parse_fetch(&answer("x", json!({ "page_last_edited_at": t }))).expect("page").edited_at;
    assert_eq!(with("2026-12-28T06:47:36.246Z").as_deref(), Some("2026-12-28T06:47:36.246Z"));
    assert_eq!(with("yesterday"), None);
    assert_eq!(with(""), None);
}

#[test]
fn the_text_of_a_page_to_write_to_is_as_notion_has_it() {
    let f = parse_fetch_raw(ROOT).expect("page");
    assert!(f.converted.markdown.contains("**bold** text and a [link](https://example.com)."), "{}", f.converted.markdown);
    assert_eq!(convert_raw("`<b>x</b>` [a](javascript:x)").expect("converts").markdown, "`<b>x</b>` [a](javascript:x)");
    // Hangar's own markers stay out of it too.
    assert_eq!(convert_raw("\u{e000}x").expect("converts").markdown, "\u{fffd}x");
    // The indexed text of the same page has no link or code syntax.
    assert!(is_inert(&parse_fetch(ROOT).expect("page").converted.markdown));
}
