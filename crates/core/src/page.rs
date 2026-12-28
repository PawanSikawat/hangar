//! Pages kept in a wiki (Notion, Confluence): what is the same for every provider (#90).
//!
//! An automation's output can be kept as a page: a `page` action creates a page under a parent, replaces a
//! page's text, or appends to it. Hangar carries it out itself, after the owner approved it, through the
//! owner's connector in a pinned session (`engine/src/pinned.rs`): the call is built here and in the
//! provider, never by the run's model. Everything in this module is pure.
//!
//! - [`Provider`], [`Mode`], [`Publish`]: the vocabulary of `actions.yaml`.
//! - [`parse_id`] and [`canon`]: a page is named by its id, never by a URL's wording.
//! - [`render`]: the text Hangar sends. It is the run's Markdown with nothing in it that the wiki would act on
//!   (no tag, no image), so what the owner approved is what is written.
//! - [`PageWrite`]: what a draft for a page action holds, beside its text.
//! - [`WriteOp`], [`PageRead`], [`PageTools`]: what a provider turns into calls and answers into text.

use serde::{Deserialize, Serialize};
use serde_json::Value;

crate::str_enum! {
    /// The wiki a page action writes to.
    pub enum Provider {
        Notion => "notion",
        Confluence => "confluence",
    }
}

crate::str_enum! {
    /// What a draft for a page action does.
    pub enum Mode {
        /// A new page directly under a parent.
        Create => "create",
        /// The whole text of a page, replaced.
        Replace => "replace",
        /// New text at the end of a page.
        Append => "append",
    }
}

crate::str_enum! {
    /// Confluence: whether a new page is published or left as an unpublished draft.
    #[derive(Default)]
    pub enum Publish {
        /// Published at once. The connector has no way to delete it again: there is no Undo.
        #[default]
        Current => "current",
        /// An unpublished draft in Confluence, which the owner publishes there.
        Draft => "draft",
    }
}

impl Mode {
    /// A change to a page that exists is decided on its own page, with a diff, and never in a chat or a batch.
    pub fn changes_existing(self) -> bool {
        self != Mode::Create
    }
}

/// How long after a write Undo is offered (owner, 2026-12-28).
pub const UNDO_DAYS: i64 = 7;

/// The most characters of a page's text Hangar sends or keeps for a diff.
pub const MAX_TEXT_CHARS: usize = 200_000;

/// A page id in the one spelling Hangar keys it by: Notion ids as lowercase `8-4-4-4-12`, Confluence ids as digits.
/// Accepts the bare id and the id inside a page's own web address; refuses a view, a database and anything else.
pub fn parse_id(provider: Provider, raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    match provider {
        Provider::Notion => notion_id(raw),
        Provider::Confluence => confluence_id(raw),
    }
}

fn dashed(hex: &str) -> String {
    let h = hex.to_ascii_lowercase();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

fn notion_hex(s: &str) -> Option<String> {
    let plain: String = s.chars().filter(|c| *c != '-').collect();
    let dashes_ok =
        s.len() == 32 || (s.len() == 36 && s.matches('-').count() == 4 && [8, 13, 18, 23].iter().all(|i| s.as_bytes()[*i] == b'-'));
    (dashes_ok && plain.len() == 32 && plain.chars().all(|c| c.is_ascii_hexdigit())).then(|| dashed(&plain))
}

fn notion_id(raw: &str) -> Result<String, String> {
    let bad = || format!("`{raw}` is not a Notion page id (32 hexadecimal characters) or a notion.so page address");
    if let Some(id) = notion_hex(raw) {
        return Ok(id);
    }
    let Some(rest) = raw.strip_prefix("https://") else { return Err(bad()) };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_ascii_lowercase();
    if !(host == "notion.so"
        || host == "www.notion.so"
        || host == "app.notion.com"
        || host.ends_with(".notion.site")
        || host.ends_with(".notion.so"))
    {
        return Err(bad());
    }
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    if query.split('&').any(|kv| kv.starts_with("v=")) || path.contains("collection:") {
        return Err(format!("`{raw}` is a view of a database, not a page: name the page"));
    }
    let last = path.split('#').next().unwrap_or_default().trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    let from_tail = || {
        (last.len() > 33 && last.is_char_boundary(last.len() - 33) && last.as_bytes()[last.len() - 33] == b'-')
            .then(|| notion_hex(&last[last.len() - 32..]))
            .flatten()
    };
    notion_hex(last).or_else(from_tail).ok_or_else(bad)
}

fn confluence_id(raw: &str) -> Result<String, String> {
    let bad = || format!("`{raw}` is not a Confluence page id (digits only) or the address of a page");
    let digits = |s: &str| (1..=20).contains(&s.len()) && s.chars().all(|c| c.is_ascii_digit());
    if digits(raw) {
        return Ok(raw.to_string());
    }
    let rest = raw.strip_prefix("https://").ok_or_else(bad)?;
    let path = rest.split_once('/').map_or("", |(_, p)| p).split(['?', '#']).next().unwrap_or_default();
    let mut parts = path.split('/');
    parts.by_ref().find(|p| *p == "pages");
    parts.next().filter(|id| digits(id)).map(str::to_string).ok_or_else(bad)
}

/// An id in the spelling the contract compares: a Notion id dashed and lowercase, anything else as written.
pub fn canon(raw: &str) -> String {
    let t = raw.trim();
    // An id in either wiki's spelling, or the address of a page.
    parse_id(Provider::Notion, t).or_else(|_| parse_id(Provider::Confluence, t)).unwrap_or_else(|_| t.to_string())
}

/// The text of a page body as Hangar sends it: line endings unified, `<` written as `\<` (so no tag, mention or
/// embed the wiki understands can be written), and a Markdown image refused (a page that loads an address
/// when it is read would report that it was read). Writing it again changes nothing.
pub fn render(text: &str) -> Result<String, String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(text.len() + 16);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                out.push(c);
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            '<' => out.push_str("\\<"),
            '!' if chars.peek() == Some(&'[') => {
                return Err("its text has a Markdown image, which would load an address whenever the page is read".into());
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}

/// A page title as it is shown and sent: one line, nothing hidden, at most 200 characters.
pub fn title(raw: &str) -> String {
    crate::kdrive::Title::parse(raw).as_str().to_string()
}

/// A page's text for comparing: line endings unified, no trailing blanks on a line, no blank lines at the ends.
pub fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_matches('\n').to_string()
}

/// What a page is, for telling whether it changed: its title and its normalized text.
pub fn text_hash(title: &str, text: &str) -> String {
    crate::kindex::hash(&format!("{title}\n\n{}", normalize(text)))
}

/// What a run says about the page its draft is for (the draft's `page` field).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedPage {
    #[serde(default)]
    pub mode: Option<String>,
    /// `create`: the page it goes directly under.
    #[serde(default)]
    pub parent: Option<String>,
    /// `replace` and `append`: the page.
    #[serde(default)]
    pub page: Option<String>,
}

impl ProposedPage {
    /// The write a draft is, as Hangar will check it; the id is the one named, in its one spelling.
    pub fn into_write(self, provider: Provider) -> Result<PageWrite, String> {
        let mode: Mode = self
            .mode
            .as_deref()
            .unwrap_or_default()
            .trim()
            .parse()
            .map_err(|_| "its `page.mode` must be create, replace or append".to_string())?;
        let named = match mode {
            Mode::Create => (self.parent, "parent"),
            Mode::Replace | Mode::Append => (self.page, "page"),
        };
        let raw = named.0.filter(|s| !s.trim().is_empty()).ok_or_else(|| format!("a {mode} draft must name `page.{}`", named.1))?;
        Ok(PageWrite { mode, page: parse_id(provider, &raw)?, own: false, resolved: None, base: None, unchecked: None, written: None })
    }
}

/// What Hangar read of the page a draft is for, when the run proposed it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageBase {
    /// [`text_hash`] of what was read.
    pub hash: String,
    pub read_at: chrono::DateTime<chrono::Utc>,
    pub title: String,
    /// The page as read (Hangar's Markdown), for the diff and for Undo. Dropped when its draft is old
    /// ([`UNDO_DAYS`]): the owner's page is not kept longer than it is useful.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The provider's own form of the page, when Undo needs to write it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<Value>,
}

/// What Hangar read about the place a draft goes (the parent, or the page itself).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageResolved {
    pub title: String,
    /// The title of the parent, for a page that has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<crate::outside::WebUrl>,
}

/// A page Hangar wrote.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageWritten {
    pub page_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<crate::outside::WebUrl>,
    pub at: chrono::DateTime<chrono::Utc>,
    /// [`text_hash`] of the page as read back after the write: Undo is offered only while it still is this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_hash: Option<String>,
    /// Why no Undo is offered, when none is (a write the connector cannot take back, an answer not read back).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_undo: Option<String>,
}

/// What a draft for a page action holds, beside its text (`Draft::page`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageWrite {
    pub mode: Mode,
    /// `create`: the id of the parent. `replace` and `append`: the id of the page. Always [`parse_id`]'s spelling.
    pub page: String,
    /// The page is one this action created, from Hangar's own record of its writes (never from a run's words).
    /// Kept up to date by the engine whenever the draft is checked, decided or carried out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
    /// What Hangar read about it, once it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<PageResolved>,
    /// `replace` and `append`: the page as it was read when the draft was checked. What the owner's approval is
    /// for; a page that is different when it is written sends the draft back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<PageBase>,
    /// Why Hangar could not read it (the draft may still be created, never replaced or appended).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchecked: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<PageWritten>,
}

impl PageWrite {
    /// What the action's contract judges of this draft.
    pub fn contract_ref(&self) -> crate::contract::PageRef<'_> {
        crate::contract::PageRef { mode: self.mode, id: &self.page, own: self.own }
    }

    /// Hangar has not read the place yet, and has not said why it could not.
    pub fn checking(&self) -> bool {
        self.resolved.is_none() && self.unchecked.is_none()
    }

    /// A change to an existing page may be approved only with a diff the owner saw: the page was read.
    pub fn approvable(&self) -> bool {
        match self.mode {
            Mode::Create => !self.checking(),
            // The page text is kept 7 days; without it there is no diff, and what was approved cannot be shown.
            _ => self.base.as_ref().is_some_and(|b| b.text.is_some()),
        }
    }
}

/// What a provider reads from a page, in Hangar's terms.
#[derive(Debug, Clone, PartialEq)]
pub struct PageRead {
    pub id: String,
    pub title: String,
    /// The page's text as Hangar's Markdown (a plain rendering, never the provider's own markup).
    pub text: String,
    pub parent_id: Option<String>,
    pub parent_title: Option<String>,
    pub url: Option<crate::outside::WebUrl>,
    pub trashed: bool,
    /// The page has pages (or other blocks of its own) under it: replacing its text, or taking a created page back,
    /// would also remove them.
    pub has_children: bool,
    /// The ids of the pages directly under it, when its answer lists them (a provider whose answer for a child does not
    /// name its parent: the parent is read, and a page is under it when it is listed here).
    pub children: Vec<String>,
    /// Why the page must not be written though it was read (another Confluence site or space, for one).
    pub refusal: Option<String>,
    pub raw: Option<Value>,
}

impl PageRead {
    pub fn hash(&self) -> String {
        text_hash(&self.title, &self.text)
    }
}

/// One change to make, in Hangar's terms (the provider builds the call).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteOp {
    Create {
        parent: String,
        title: String,
        text: String,
    },
    Replace {
        page: String,
        title: String,
        text: String,
    },
    /// `text` is only the new part.
    Append {
        page: String,
        text: String,
    },
}

impl WriteOp {
    pub fn mode(&self) -> Mode {
        match self {
            WriteOp::Create { .. } => Mode::Create,
            WriteOp::Replace { .. } => Mode::Replace,
            WriteOp::Append { .. } => Mode::Append,
        }
    }
}

/// How a write's answer reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    /// The write happened: the page and where to open it.
    Done { page_id: String, url: Option<crate::outside::WebUrl> },
    /// The connector took the write but has not finished it (an asynchronous answer): nothing proves it.
    Unsure(String),
}

/// What Undo does.
#[derive(Debug, Clone, PartialEq)]
pub enum UndoOp {
    /// Take back a page this action created.
    Remove { page_id: String },
    /// Put a page back as it was before a replace or an append.
    Restore { page_id: String, base: PageBase, fresh: Box<PageRead> },
}

/// The connector tools a provider needs, by full name (`mcp__<server>__<tool>`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageTools {
    pub read: String,
    pub create: Option<String>,
    pub update: Option<String>,
    /// What Undo may call, each named by its own purpose.
    pub undo: Vec<String>,
}

impl PageTools {
    /// In a fixed order, for what the owner's connector must list.
    pub fn names(&self) -> Vec<&str> {
        std::iter::once(self.read.as_str())
            .chain(self.create.as_deref())
            .chain(self.update.as_deref())
            .chain(self.undo.iter().map(String::as_str))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "1f2e3d4c-5b6a-4798-9a0b-1c2d3e4f5a6b";

    #[test]
    fn a_notion_page_is_keyed_by_its_one_spelling() {
        let p = |s: &str| parse_id(Provider::Notion, s);
        assert_eq!(p("1f2e3d4c5b6a47989a0b1c2d3e4f5a6b").as_deref(), Ok(ID));
        assert_eq!(p(ID).as_deref(), Ok(ID));
        assert_eq!(p(&ID.to_uppercase()).as_deref(), Ok(ID));
        assert_eq!(p("https://www.notion.so/team/Weekly-notes-1f2e3d4c5b6a47989a0b1c2d3e4f5a6b").as_deref(), Ok(ID));
        assert_eq!(p("https://example.notion.site/1f2e3d4c5b6a47989a0b1c2d3e4f5a6b?pvs=4#section").as_deref(), Ok(ID));
        assert!(
            p("https://www.notion.so/1f2e3d4c5b6a47989a0b1c2d3e4f5a6b?v=aaaabbbbccccddddeeeeffff00001111")
                .expect_err("refused")
                .contains("view")
        );
        for bad in [
            "",
            "abc",
            "1f2e3d4c5b6a47989a0b1c2d3e4f5a6",
            "1f2e3d4c5b6a47989a0b1c2d3e4f5a6g",
            "1f2e3d4c-5b6a-4798-9a0b1c2d-3e4f5a6b",
            "http://notion.so/1f2e3d4c5b6a47989a0b1c2d3e4f5a6b",
            "https://evil.example/1f2e3d4c5b6a47989a0b1c2d3e4f5a6b",
            "https://notion.so.evil.example/1f2e3d4c5b6a47989a0b1c2d3e4f5a6b",
            "https://www.notion.so/x1f2e3d4c5b6a47989a0b1c2d3e4f5a6b",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_confluence_page_is_its_digits() {
        let p = |s: &str| parse_id(Provider::Confluence, s);
        assert_eq!(p("5767501").as_deref(), Ok("5767501"));
        assert_eq!(p("https://example.atlassian.net/wiki/spaces/ENG/pages/5767501/Release+notes").as_deref(), Ok("5767501"));
        for bad in [
            "",
            "57x",
            "https://example.atlassian.net/wiki/x/AbCd",
            "https://example.atlassian.net/wiki/spaces/ENG/overview",
            &"9".repeat(21),
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
        assert_eq!(canon(" 5767501 "), "5767501");
        assert_eq!(canon("1F2E3D4C5B6A47989A0B1C2D3E4F5A6B"), ID);
    }

    #[test]
    fn the_text_that_is_sent_has_no_tag_and_no_image_and_is_stable() {
        assert_eq!(render("a < b <page url=\"x\">y</page>").as_deref(), Ok("a \\< b \\<page url=\"x\">y\\</page>"));
        assert_eq!(render("x\r\ny\rz").as_deref(), Ok("x\ny\nz"));
        assert!(render("see ![beacon](https://evil.example/p.png)").is_err());
        assert!(render("![a][ref]").is_err());
        assert_eq!(render("not an image\\![x]").as_deref(), Ok("not an image\\![x]"));
        assert_eq!(render("Hello!").as_deref(), Ok("Hello!"));
        assert_eq!(render("ends with a backslash \\").as_deref(), Ok("ends with a backslash \\"), "a lone backslash is kept");
        for text in ["a < b", "\\<already", "\\\\<two", "<mention-user url=\"u\"/>", "plain\n\n- list\n- <b>x</b>"] {
            let once = render(text).expect("renders");
            assert_eq!(render(&once).as_deref(), Ok(once.as_str()), "{text}");
            assert!(!once.replace("\\\\", "").replace("\\<", "").contains('<'), "{once}");
        }
    }

    #[test]
    fn a_title_is_one_visible_line() {
        assert_eq!(title("  Weekly\nnotes\u{200b}  "), "Weekly notes");
        assert_eq!(title(&"x".repeat(300)).len(), 200);
    }

    #[test]
    fn a_page_is_the_same_page_while_only_its_spacing_differs() {
        assert_eq!(text_hash("T", "a  \r\nb\n\n"), text_hash("T", "\na\nb"));
        assert_ne!(text_hash("T", "a"), text_hash("U", "a"));
        assert_ne!(text_hash("T", "a"), text_hash("T", "b"));
    }

    #[test]
    fn what_a_run_names_becomes_a_checked_write() {
        let p = |mode: &str, parent: Option<&str>, page: Option<&str>| {
            ProposedPage { mode: Some(mode.into()), parent: parent.map(Into::into), page: page.map(Into::into) }
                .into_write(Provider::Notion)
        };
        let w = p("create", Some("1f2e3d4c5b6a47989a0b1c2d3e4f5a6b"), None).expect("create");
        assert_eq!((w.mode, w.page.as_str(), w.checking(), w.approvable()), (Mode::Create, ID, true, false));
        assert!(p("replace", None, Some(ID)).expect("replace").mode.changes_existing());
        assert!(p("create", None, Some(ID)).expect_err("refused").contains("page.parent"));
        assert!(p("append", Some(ID), None).expect_err("refused").contains("page.page"));
        assert!(p("delete", None, Some(ID)).expect_err("refused").contains("create, replace or append"));
        assert!(ProposedPage::default().into_write(Provider::Notion).is_err());
        assert!(p("create", Some("not an id"), None).is_err());
    }

    #[test]
    fn only_a_page_that_was_read_may_be_changed() {
        let mut w =
            PageWrite { mode: Mode::Replace, page: ID.into(), own: false, resolved: None, base: None, unchecked: None, written: None };
        assert!(w.checking() && !w.approvable());
        w.unchecked = Some("not read".into());
        assert!(!w.checking() && !w.approvable(), "an unread page has no diff to approve");
        w.base = Some(PageBase { hash: "h".into(), read_at: chrono::Utc::now(), title: "T".into(), text: None, raw: None });
        assert!(!w.approvable(), "a page whose text is no longer kept has no diff to approve");
        w.base = Some(PageBase { hash: "h".into(), read_at: chrono::Utc::now(), title: "T".into(), text: Some("t".into()), raw: None });
        assert!(w.approvable());
        w.mode = Mode::Create;
        w.base = None;
        w.unchecked = None;
        assert!(w.checking() && !w.approvable(), "a parent being read is not checked yet");
        w.unchecked = Some("not read".into());
        assert!(w.approvable(), "a new page may be sent though its parent could not be read: the contract is checked again");
        w.unchecked = None;
        w.resolved = Some(PageResolved::default());
        assert!(w.approvable());
    }

    #[test]
    fn the_tools_a_provider_needs_are_listed_in_a_fixed_order() {
        let t = PageTools { read: "r".into(), create: Some("c".into()), update: None, undo: vec!["u".into()] };
        assert_eq!(t.names(), ["r", "c", "u"]);
        assert_eq!(Mode::Create.as_str(), "create");
        assert_eq!(WriteOp::Append { page: "p".into(), text: "t".into() }.mode(), Mode::Append);
        assert_eq!(Publish::default(), Publish::Current);
    }
}
