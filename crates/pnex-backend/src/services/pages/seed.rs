//! Page content built on the server from Markdown (pages.md P13 templates,
//! D209 flow writes): CommonMark with tables, task lists, strikethrough and
//! framed quotes (`> [!note]`), turned into the `y-prosemirror` tree the
//! editor reads.
//!
//! The tree always fits the editor's schema, whatever the Markdown: a block
//! that must start with a paragraph gets one, because an editor deletes a
//! node it cannot read. A link outside the allowlist, an image and raw HTML
//! become text.

use pnex_core::pages::{
    link_allowed, live_attr_ok, mention_attr_ok, object_of_href, FRAGMENT, LIVE_BLOCK,
    MAX_TITLE_CHARS, MENTION,
};
use pulldown_cmark::{BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use yrs::types::text::Text;
use yrs::types::xml::{XmlElementPrelim, XmlFragment, XmlFragmentRef, XmlTextPrelim, XmlTextRef};
use yrs::types::Attrs;
use yrs::{Any, Doc, ReadTxn, StateVector, Transact, TransactionMut, Xml, XmlElementRef};

/// Nested blocks past this are written flat (the schema check allows 32 levels).
const MAX_NESTING: usize = 16;

struct Builder<'a, 'doc> {
    txn: &'a mut TransactionMut<'doc>,
    root: XmlFragmentRef,
    /// Open containers; `None` = one written flat into its parent.
    stack: Vec<Option<XmlElementRef>>,
    /// Open line of text, and its last text node.
    line: Option<XmlElementRef>,
    text: Option<XmlTextRef>,
    marks: Vec<(&'static str, Any)>,
    /// Marks opened by `<u>` and `<mark>`, until their end or the end of the line.
    tags: Vec<&'static str>,
    /// Mention being read: object, type key, label.
    mention: Option<(uuid::Uuid, String, String)>,
    /// Text of the code block being read.
    code: Option<String>,
    /// Source and title of the live block that code is the query of.
    live: Option<(String, String)>,
    /// The table row being read is the header.
    header: bool,
}

impl Builder<'_, '_> {
    fn parent(&self) -> Option<&XmlElementRef> {
        self.stack.iter().rev().flatten().next()
    }

    fn push(&mut self, tag: &str) -> XmlElementRef {
        self.line = None;
        self.text = None;
        self.tags.clear();
        match self.parent().cloned() {
            Some(p) => p.push_back(self.txn, XmlElementPrelim::empty(tag)),
            None => self.root.push_back(self.txn, XmlElementPrelim::empty(tag)),
        }
    }

    /// The editor wants a paragraph first in a list item.
    fn lead(&mut self) {
        let bare = self
            .parent()
            .is_some_and(|p| p.tag().as_ref() == "list_item" && p.len(self.txn) == 0);
        if bare {
            self.push("paragraph");
        }
    }

    fn open(&mut self, tag: &str) -> Option<XmlElementRef> {
        self.lead();
        let el = (self.stack.len() < MAX_NESTING).then(|| self.push(tag));
        self.line = None;
        self.stack.push(el.clone());
        el
    }

    /// Closes a container; an empty one gets the line the editor needs.
    fn close(&mut self) {
        let empty = matches!(self.stack.last(), Some(Some(el)) if el.len(self.txn) == 0);
        if empty {
            self.push("paragraph");
        }
        self.stack.pop();
        self.line = None;
        self.text = None;
    }

    fn open_line(&mut self, tag: &str) -> XmlElementRef {
        if tag != "paragraph" {
            self.lead();
        }
        let el = self.push(tag);
        self.line = Some(el.clone());
        el
    }

    fn write(&mut self, s: &str) {
        self.marked(s, self.marks.clone());
    }

    fn marked(&mut self, s: &str, marks: Vec<(&'static str, Any)>) {
        if let Some((_, _, label)) = self.mention.as_mut() {
            return label.push_str(s);
        }
        if s.is_empty() {
            return;
        }
        let line = match self.line.clone() {
            Some(l) => l,
            // A tight list item or a cell holds its text directly.
            None => self.open_line("paragraph"),
        };
        let node = match self.text.clone() {
            Some(t) => t,
            None => line.push_back(self.txn, XmlTextPrelim::new("")),
        };
        self.text = Some(node.clone());
        let at = node.len(self.txn);
        // Always explicit: a plain insert would inherit the marks of the
        // run before it.
        let attrs: Attrs = marks
            .into_iter()
            .filter(|m| !m.0.is_empty())
            .chain(self.tags.iter().map(|t| (*t, Any::Map(Default::default()))))
            .map(|(k, v)| (k.into(), v))
            .collect();
        node.insert_with_attributes(self.txn, at, s, attrs);
    }

    /// Writes a live block; false when the editor would not accept it.
    fn live_block(&mut self, source: &str, title: &str, body: &str) -> bool {
        let bid = uuid::Uuid::new_v4().to_string();
        let (sql, query) = if source == "sql" {
            (body, "")
        } else {
            ("", body)
        };
        let attrs = [
            ("bid", bid.as_str()),
            ("source", source),
            ("sql", sql),
            ("query", query),
            ("title", title),
        ];
        if !attrs.iter().all(|(k, v)| live_attr_ok(k, v)) {
            return false;
        }
        self.lead();
        let el = self.push(LIVE_BLOCK);
        for (k, v) in attrs {
            el.insert_attribute(self.txn, k, v);
        }
        true
    }

    /// `<u>` and `<mark>`, the form of two marks that have no Markdown.
    fn html_tag(&mut self, html: &str) -> bool {
        let (mark, open) = match html {
            "<u>" => ("underline", true),
            "</u>" => ("underline", false),
            "<mark>" => ("highlight", true),
            "</mark>" => ("highlight", false),
            _ => return false,
        };
        let at = self.tags.iter().position(|t| *t == mark);
        match (at, open) {
            (None, true) => self.tags.push(mark),
            (Some(i), false) => {
                self.tags.remove(i);
            }
            _ => return false,
        }
        true
    }

    fn start(&mut self, tag: Tag) {
        let empty = || Any::Map(Default::default());
        match tag {
            Tag::Paragraph => {
                self.open_line("paragraph");
            }
            Tag::Heading { level, .. } => {
                let el = self.open_line("heading");
                let level = Any::Number((level as i64).into());
                el.insert_attribute(self.txn, "level", level);
            }
            Tag::CodeBlock(kind) => {
                self.code = Some(String::new());
                self.live = match &kind {
                    CodeBlockKind::Fenced(info) => info.trim().strip_prefix("live-").map(|i| {
                        let (source, title) = i.split_once(' ').unwrap_or((i, ""));
                        (source.to_string(), title.trim().to_string())
                    }),
                    _ => None,
                };
            }
            Tag::BlockQuote(kind) => {
                let el = self.open("blockquote");
                let callout = kind.map(|k| match k {
                    BlockQuoteKind::Note => "note",
                    BlockQuoteKind::Tip => "tip",
                    BlockQuoteKind::Important => "important",
                    BlockQuoteKind::Warning => "warning",
                    BlockQuoteKind::Caution => "caution",
                });
                if let (Some(el), Some(c)) = (el, callout) {
                    el.insert_attribute(self.txn, "callout", c);
                }
            }
            Tag::List(None) => {
                self.open("bullet_list");
            }
            Tag::List(Some(n)) => {
                if let Some(el) = self.open("ordered_list") {
                    if (2..=1_000_000).contains(&n) {
                        el.insert_attribute(self.txn, "order", Any::Number((n as i64).into()));
                    }
                }
            }
            Tag::Item => {
                // Flat when its list is: an item lives only in a list.
                match self.stack.last() {
                    Some(Some(_)) => {
                        let el = self.push("list_item");
                        self.stack.push(Some(el));
                    }
                    _ => self.stack.push(None),
                }
                self.line = None;
            }
            Tag::Table(_) => {
                // A table needs three levels: rows, cells, lines.
                self.lead();
                let el = self.push("table");
                self.stack.push(Some(el));
            }
            Tag::TableHead | Tag::TableRow => {
                self.header = matches!(tag, Tag::TableHead);
                let el = self.push("table_row");
                self.stack.push(Some(el));
            }
            Tag::TableCell => {
                let el = self.push(if self.header {
                    "table_header"
                } else {
                    "table_cell"
                });
                self.stack.push(Some(el));
                self.open_line("paragraph");
            }
            Tag::Emphasis => self.marks.push(("em", empty())),
            Tag::Strong => self.marks.push(("strong", empty())),
            Tag::Strikethrough => self.marks.push(("strike", empty())),
            Tag::Link {
                dest_url, title, ..
            } => {
                if let Some(id) = object_of_href(&dest_url) {
                    if mention_attr_ok("kind", &title) {
                        self.mention = Some((id, title.to_string(), String::new()));
                        return;
                    }
                }
                let href = std::collections::HashMap::from([(
                    "href".to_string(),
                    Any::from(dest_url.to_string()),
                )]);
                // "" is no mark: the text of a refused link stays.
                let name = if link_allowed(&dest_url) { "link" } else { "" };
                self.marks.push((name, Any::from(href)));
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::CodeBlock => {
                let code = self.code.take().unwrap_or_default();
                let code = code.strip_suffix('\n').unwrap_or(&code);
                let live = self.live.take();
                if !live.is_some_and(|(source, title)| self.live_block(&source, &title, code)) {
                    self.open_line("code_block");
                    self.marked(code, Vec::new());
                }
                self.line = None;
                self.text = None;
            }
            TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::HtmlBlock => {
                self.line = None;
                self.text = None;
            }
            TagEnd::BlockQuote(_)
            | TagEnd::List(_)
            | TagEnd::Item
            | TagEnd::Table
            | TagEnd::TableHead
            | TagEnd::TableRow
            | TagEnd::TableCell => self.close(),
            TagEnd::Link if self.mention.is_some() => {
                let (object, kind, label) = self.mention.take().expect("checked above");
                let line = match self.line.clone() {
                    Some(l) => l,
                    None => self.open_line("paragraph"),
                };
                let el = line.push_back(self.txn, XmlElementPrelim::empty(MENTION));
                let label: String = label.chars().take(MAX_TITLE_CHARS).collect();
                el.insert_attribute(self.txn, "object", object.to_string());
                el.insert_attribute(self.txn, "kind", kind);
                el.insert_attribute(self.txn, "label", label);
                self.text = None;
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link => {
                self.marks.pop();
            }
            _ => {}
        }
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Start(t) => self.start(t),
            Event::End(t) => self.end(t),
            Event::Text(s) => match self.code.as_mut() {
                Some(code) => code.push_str(&s),
                None => self.write(&s),
            },
            Event::InlineHtml(s) if self.html_tag(&s) => {}
            Event::Html(s) | Event::InlineHtml(s) => self.write(&s.replace('\n', " ")),
            Event::Code(s) => {
                let mut marks = self.marks.clone();
                marks.push(("code", Any::Map(Default::default())));
                self.marked(&s, marks);
            }
            Event::SoftBreak => self.write(" "),
            Event::HardBreak => {
                if let Some(line) = self.line.clone() {
                    line.push_back(self.txn, XmlElementPrelim::empty("hard_break"));
                    self.text = None;
                }
            }
            Event::Rule => {
                self.lead();
                self.push("horizontal_rule");
            }
            Event::TaskListMarker(done) => {
                let item = self
                    .parent()
                    .filter(|p| p.tag().as_ref() == "list_item")
                    .cloned();
                if let Some(item) = item {
                    item.insert_attribute(self.txn, "checked", Any::Bool(done));
                }
            }
            _ => {}
        }
    }
}

/// Appends `md` to the page.
pub fn append_markdown(doc: &Doc, md: &str) {
    let root = doc.get_or_insert_xml_fragment(FRAGMENT);
    let mut txn = doc.transact_mut();
    let mut b = Builder {
        txn: &mut txn,
        root,
        stack: Vec::new(),
        line: None,
        text: None,
        marks: Vec::new(),
        tags: Vec::new(),
        mention: None,
        code: None,
        live: None,
        header: false,
    };
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    for event in Parser::new_ext(md, options) {
        b.event(event);
    }
}

/// A page state (v1 update) holding `md`.
pub fn from_markdown(md: &str) -> Vec<u8> {
    let doc = Doc::new();
    append_markdown(&doc, md);
    super::encode(&doc)
}

/// The update that appends `md` to the page `doc` (v1 encoding); `doc`
/// holds the result afterwards.
pub fn append_update(doc: &Doc, md: &str) -> Vec<u8> {
    let before: StateVector = doc.transact().state_vector();
    append_markdown(doc, md);
    doc.transact().encode_state_as_update_v1(&before)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yrs::types::xml::XmlOut;
    use yrs::GetString;

    fn tags(doc: &Doc) -> Vec<String> {
        let txn = doc.transact();
        let root = txn.get_xml_fragment(FRAGMENT).unwrap();
        root.children(&txn)
            .map(|c| match c {
                XmlOut::Element(e) => e.tag().to_string(),
                _ => String::new(),
            })
            .collect()
    }

    #[test]
    fn mentions_links_and_marks_survive_markdown() {
        let md =
            "Ask [Pump \\[A\\]](/ontology/object/11111111-2222-3333-4444-555555555555 \"device\") \
                  then <u>under</u> and **<mark>hot</mark>**, see [the log](/pages?id=1).";
        let doc = Doc::new();
        append_markdown(&doc, md);
        super::super::schema::validate(&doc).unwrap();
        assert_eq!(super::super::pdf::markdown_of(&doc), md);
        let cites = super::super::content::lines(&doc)[0].cites.len();
        assert_eq!(cites, 1);
        // Without a type it stays a link; a tag without its pair ends with its line.
        let doc = Doc::new();
        append_markdown(
            &doc,
            "[x](/ontology/object/11111111-2222-3333-4444-555555555555)\n\n<u>a\n\nb</u>",
        );
        super::super::schema::validate(&doc).unwrap();
        assert_eq!(
            super::super::pdf::markdown_of(&doc),
            "[x](/ontology/object/11111111-2222-3333-4444-555555555555)\n\n<u>a</u>\n\nb</u>"
        );
    }

    #[test]
    fn live_blocks_survive_markdown() {
        let md = "```live-sql Open orders\nSELECT count(*)\nFROM orders\n```\n\n\
                  ```live-objects\n{\"type\":\"device\"}\n```";
        let doc = Doc::new();
        append_markdown(&doc, md);
        super::super::schema::validate(&doc).unwrap();
        assert_eq!(tags(&doc)[0], "live_block");
        // A calculation the server cannot read stays a code block, with its text.
        let bad = Doc::new();
        append_markdown(&bad, "```live-objects\nnot json\n```\n\n```live-x\na\n```");
        super::super::schema::validate(&bad).unwrap();
        assert_eq!(tags(&bad), ["code_block", "code_block"]);
        let first = md.split("\n\n").next().unwrap();
        assert!(super::super::pdf::markdown_of(&doc).starts_with(first));
    }

    #[test]
    fn template_becomes_a_valid_page() {
        let state = from_markdown(
            "## Problem\n\nWhat failed,\nand when.\n\n1. Why?\n2. \n\n- Method\n- \n",
        );
        let doc = Doc::new();
        super::super::apply(&doc, &state).unwrap();
        super::super::schema::validate(&doc).unwrap();
        assert_eq!(
            tags(&doc),
            ["heading", "paragraph", "ordered_list", "bullet_list"]
        );
        let txn = doc.transact();
        let root = txn.get_xml_fragment(FRAGMENT).unwrap();
        let XmlOut::Element(p) = root.get(&txn, 1).unwrap() else {
            panic!()
        };
        assert!(p.get_string(&txn).contains(">What failed, and when.<"));
    }

    #[test]
    fn report_markdown_with_marks_is_a_valid_page() {
        let md = "# Weekly report\n\nA **calm** week, *one* alert at `07:12` \
                  ([details](https://pnex.io/x), [bad](javascript:alert(1))).\n\n\
                  > Generated by AI\n\n---\n\n| Day | Events |\n|---|---|\n| Mon | 3 |\n\n\
                  ```\nraw = 1\n```\n";
        let state = from_markdown(md);
        let doc = Doc::new();
        super::super::apply(&doc, &state).unwrap();
        super::super::schema::validate(&doc).unwrap();
        assert_eq!(
            tags(&doc),
            [
                "heading",
                "paragraph",
                "blockquote",
                "horizontal_rule",
                "table",
                "code_block"
            ]
        );
        let txn = doc.transact();
        let root = txn.get_xml_fragment(FRAGMENT).unwrap();
        let XmlOut::Element(p) = root.get(&txn, 1).unwrap() else {
            panic!()
        };
        let html = p.get_string(&txn);
        assert!(html.contains("<strong>calm</strong>"), "{html}");
        assert!(html.contains("<em>one</em>"), "{html}");
        assert!(html.contains("<code>07:12</code>"), "{html}");
        assert!(html.contains("details"), "{html}");
        assert!(!html.contains("javascript"), "{html}");
        let XmlOut::Element(t) = root.get(&txn, 4).unwrap() else {
            panic!()
        };
        let t = t.get_string(&txn);
        assert!(
            t.contains("<table_header><paragraph>Events</paragraph></table_header>"),
            "{t}"
        );
        assert!(
            t.contains("<table_cell><paragraph>Mon</paragraph></table_cell>"),
            "{t}"
        );
    }

    #[test]
    fn lists_nest_and_hold_tasks() {
        let doc = Doc::new();
        append_markdown(
            &doc,
            "- [x] order ~~two~~ three\n- [ ] fit\n  1. drain\n  2. bolt\n\n> [!WARNING]\n> Hot oil",
        );
        super::super::schema::validate(&doc).unwrap();
        let txn = doc.transact();
        let html = txn.get_xml_fragment(FRAGMENT).unwrap().get_string(&txn);
        assert!(html.contains("checked=\"true\""), "{html}");
        assert!(html.contains("<strike>two</strike>"), "{html}");
        assert!(
            html.contains("fit</paragraph><ordered_list><list_item><paragraph>drain"),
            "{html}"
        );
        assert!(html.contains("callout=\"warning\""), "{html}");
        assert!(!html.contains("[!"), "{html}");
    }

    /// Whatever the Markdown, the editor can read every block: a list item starts
    /// with a paragraph, no container is empty, the tree is not too deep.
    #[test]
    fn odd_markdown_still_fits_the_editor() {
        for md in [
            "- > quote\n- # title\n- ---\n-\n- | a |\n  |---|\n  | b |",
            "> \n",
            &"> ".repeat(60),
            &format!("{}deep", "- ".repeat(60)),
            "<div>\n<b>raw</b>\n</div>\n\na <i>b</i> ![alt](x.png)",
            "| a | b |\n|---|---|\n| only |",
            "****twice** bold** then plain",
        ] {
            let doc = Doc::new();
            append_markdown(&doc, md);
            super::super::schema::validate(&doc).unwrap_or_else(|e| panic!("{md}: {e:?}"));
            let txn = doc.transact();
            let html = txn.get_xml_fragment(FRAGMENT).unwrap().get_string(&txn);
            for bad in [
                "<list_item><blockquote",
                "<list_item><heading",
                "<list_item><table",
                "<list_item><horizontal",
                "<list_item></list_item>",
                "<blockquote></blockquote>",
                "<table_cell></table_cell>",
            ] {
                assert!(!html.contains(bad), "{md} gives {html}");
            }
        }
    }

    #[test]
    fn append_update_adds_to_an_existing_page() {
        let doc = Doc::new();
        super::super::apply(&doc, &from_markdown("# Log\n\nfirst")).unwrap();
        let base = super::super::encode(&doc);
        let update = append_update(&doc, "## Monday\n\nsecond");
        // A peer holding the old page receives only the update.
        let peer = Doc::new();
        super::super::apply(&peer, &base).unwrap();
        super::super::apply(&peer, &update).unwrap();
        assert_eq!(
            tags(&peer),
            ["heading", "paragraph", "heading", "paragraph"]
        );
        super::super::schema::validate(&peer).unwrap();
    }
}
