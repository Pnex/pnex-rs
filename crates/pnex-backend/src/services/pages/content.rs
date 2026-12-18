//! The text of a page as its readers see it: one entry per line of text, with what it
//! cites and the parts that may still become a link. The search index, the backlinks and
//! the unlinked mentions all read a page through it.
//!
//! The rules for an unlinked mention (a whole word, any case, never inside code, a link or
//! a URL) and the snippet sizes follow noura (<https://github.com/lobbystack/noura>, MIT,
//! Copyright (c) 2026 Noura contributors); the code is ours.

use std::ops::Range;

use pnex_core::pages::{object_of_href, page_of_href, DocSnippet, FRAGMENT, MENTION};
use uuid::Uuid;
use yrs::types::text::YChange;
use yrs::types::xml::{XmlElementRef, XmlFragment, XmlOut, XmlTextRef};
use yrs::{Any, Doc, Out, ReadTxn, Text, Transact, Xml};

/// What a link or a mention points to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Id of an ontology object (a mention).
    Object(Uuid),
    /// Id of a page (a link to `/pages?id=…`).
    Page(Uuid),
}

/// Text that is neither code nor a link, and where it sits in the stored tree.
#[derive(Debug, Clone)]
pub struct Plain {
    pub range: Range<usize>,
    pub node: XmlTextRef,
    /// Byte offset of `range.start` in `node`.
    pub at: u32,
}

/// One paragraph, heading or code block.
#[derive(Debug, Clone, Default)]
pub struct Line {
    pub heading: bool,
    pub text: String,
    pub cites: Vec<(Range<usize>, Target)>,
    pub plain: Vec<Plain>,
}

/// Every line of text of the page, in reading order.
pub fn lines(doc: &Doc) -> Vec<Line> {
    let txn = doc.transact();
    let mut out = Vec::new();
    if let Some(root) = txn.get_xml_fragment(FRAGMENT) {
        for child in root.children(&txn) {
            walk(&txn, child, &mut out);
        }
    }
    out
}

fn walk<T: ReadTxn>(txn: &T, node: XmlOut, out: &mut Vec<Line>) {
    let XmlOut::Element(el) = node else {
        return;
    };
    match el.tag().as_ref() {
        tag @ ("paragraph" | "heading" | "code_block") => {
            let mut line = line(txn, &el, tag == "code_block");
            line.heading = tag == "heading";
            out.push(line);
        }
        _ => {
            for child in el.children(txn) {
                walk(txn, child, out);
            }
        }
    }
}

/// A text attribute of an element, empty when absent.
pub fn text_attr<T: ReadTxn>(txn: &T, el: &XmlElementRef, key: &str) -> String {
    match el.get_attribute(txn, key) {
        Some(Out::Any(Any::String(s))) => s.to_string(),
        _ => String::new(),
    }
}

fn line<T: ReadTxn>(txn: &T, el: &XmlElementRef, code_block: bool) -> Line {
    let mut l = Line::default();
    for child in el.children(txn) {
        match child {
            XmlOut::Text(node) => {
                let mut at = 0u32;
                for chunk in node.diff(txn, YChange::identity) {
                    let Out::Any(Any::String(s)) = chunk.insert else {
                        continue;
                    };
                    let start = l.text.len();
                    l.text.push_str(&s);
                    let range = start..l.text.len();
                    let mark = |m: &str| chunk.attributes.as_ref().and_then(|a| a.get(m));
                    match mark("link") {
                        Some(Any::Map(attrs)) => {
                            if let Some(Any::String(href)) = attrs.get("href") {
                                if let Some(id) = page_of_href(href) {
                                    l.cite(range, Target::Page(id));
                                } else if let Some(id) = object_of_href(href) {
                                    l.cite(range, Target::Object(id));
                                }
                            }
                        }
                        Some(_) => {}
                        None if code_block || mark("code").is_some() => {}
                        None => l.add_plain(range, &node, at),
                    }
                    at += s.len() as u32;
                }
            }
            XmlOut::Element(inner) if inner.tag().as_ref() == MENTION => {
                let start = l.text.len();
                l.text.push_str(&text_attr(txn, &inner, "label"));
                if let Ok(id) = Uuid::parse_str(&text_attr(txn, &inner, "object")) {
                    l.cite(start..l.text.len(), Target::Object(id));
                }
            }
            _ => l.text.push(' '),
        }
    }
    l
}

impl Line {
    /// A link in two styles is stored in two runs: one citation.
    fn cite(&mut self, range: Range<usize>, target: Target) {
        match self.cites.last_mut() {
            Some((r, t)) if *t == target && r.end == range.start => r.end = range.end,
            _ => self.cites.push((range, target)),
        }
    }

    /// Text in several styles stays one stretch, so a name in half bold is found.
    fn add_plain(&mut self, range: Range<usize>, node: &XmlTextRef, at: u32) {
        match self.plain.last_mut() {
            Some(p) if p.range.end == range.start && p.node == *node => p.range.end = range.end,
            _ => self.plain.push(Plain {
                range,
                node: node.clone(),
                at,
            }),
        }
    }

    /// Where this line names `name` without linking it.
    pub fn mentions_of(&self, name: &str) -> Vec<Range<usize>> {
        self.plain
            .iter()
            .flat_map(|p| find_name(&self.text, p.range.clone(), name))
            .collect()
    }
}

/// Whole-word matches of `name` in `text[part]`, ignoring case, outside URLs.
fn find_name(text: &str, part: Range<usize>, name: &str) -> Vec<Range<usize>> {
    let name = name.trim();
    let mut found = Vec::new();
    let mut at = part.start;
    while !name.is_empty() && at < part.end {
        let rest = &text[at..part.end];
        let in_word = text[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        if !in_word {
            if is_url(rest) {
                at += rest.find(char::is_whitespace).unwrap_or(rest.len());
                continue;
            }
            let end = match_length(rest, name).map(|n| at + n);
            if let Some(end) =
                end.filter(|e| !text[*e..].chars().next().is_some_and(char::is_alphanumeric))
            {
                found.push(at..end);
                at = end;
                continue;
            }
        }
        at += rest.chars().next().map_or(1, char::len_utf8);
    }
    found
}

fn is_url(text: &str) -> bool {
    let word = text.split(char::is_whitespace).next().unwrap_or_default();
    let scheme = word
        .split_once("://")
        .is_some_and(|(s, _)| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()));
    scheme || word.starts_with("www.")
}

/// Bytes at the start of `text` that spell `name`, ignoring case.
fn match_length(text: &str, name: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    for wanted in name.chars() {
        let (_, c) = chars.next()?;
        if c != wanted && !c.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
    }
    Some(chars.next().map_or(text.len(), |(i, _)| i))
}

/// Characters kept on each side of the highlighted text.
const SNIPPET_SIDE: usize = 80;
/// How far a cut moves to fall between two words.
const WORD_SLACK: usize = 16;

/// `text[range]` with the text around it, cut between words.
pub fn snippet(text: &str, range: Range<usize>) -> DocSnippet {
    let before: Vec<char> = text[..range.start].chars().collect();
    let after: Vec<char> = text[range.end..].chars().collect();
    let mut from = before.len().saturating_sub(SNIPPET_SIDE);
    if from > 0 {
        let slack = before[from..].iter().take(WORD_SLACK);
        from += slack.clone().position(|c| c.is_whitespace()).unwrap_or(0);
    }
    let mut to = after.len().min(SNIPPET_SIDE);
    if to < after.len() {
        let slack = after[..to].iter().rev().take(WORD_SLACK);
        to -= slack.clone().position(|c| c.is_whitespace()).unwrap_or(0);
    }
    let cut = |on: bool| if on { "…" } else { "" };
    DocSnippet {
        before: format!(
            "{}{}",
            cut(from > 0),
            before[from..].iter().collect::<String>()
        ),
        highlight: text[range].to_string(),
        after: format!(
            "{}{}",
            after[..to].iter().collect::<String>(),
            cut(to < after.len())
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
        find_name(text, 0..text.len(), name)
            .into_iter()
            .map(|r| &text[r])
            .collect()
    }

    #[test]
    fn a_name_is_found_as_a_whole_word_outside_urls() {
        assert_eq!(
            found("The pump P-12, pump p-12.", "Pump P-12"),
            ["pump P-12", "pump p-12"]
        );
        assert_eq!(found("Pumps and repump", "pump"), Vec::<&str>::new());
        assert_eq!(found("ÉTÉ, été", "été"), ["ÉTÉ", "été"]);
        assert_eq!(
            found("see https://x.io/pump then pump", "pump"),
            ["pump"],
            "the one in the URL is left alone"
        );
        assert_eq!(found("anything", "  "), Vec::<&str>::new());
    }

    #[test]
    fn code_and_links_are_not_plain_text() {
        let doc = Doc::new();
        super::super::seed::append_markdown(
            &doc,
            "Pump **man**ual, `Pump manual`, [Pump manual](https://x.io)\n\n```\nPump manual\n```",
        );
        let ls = lines(&doc);
        assert_eq!(ls.len(), 2);
        let hits = ls[0].mentions_of("pump manual");
        assert_eq!(hits.len(), 1, "half bold counts, code and link do not");
        assert_eq!(&ls[0].text[hits[0].clone()], "Pump manual");
        assert!(ls[1].mentions_of("pump manual").is_empty());
    }

    #[test]
    fn a_link_to_a_page_is_a_citation() {
        let id = Uuid::new_v4();
        let doc = Doc::new();
        super::super::seed::append_markdown(
            &doc,
            &format!("see [the **old** manual](/pages?id={id}) first"),
        );
        let l = &lines(&doc)[0];
        assert_eq!(l.cites, [(4..18, Target::Page(id))]);
        let s = snippet(&l.text, l.cites[0].0.clone());
        assert_eq!(
            (s.before.as_str(), s.highlight.as_str(), s.after.as_str()),
            ("see ", "the old manual", " first")
        );
    }

    #[test]
    fn a_long_line_is_cut_between_words() {
        let text = format!(
            "{}PUMP{}",
            "lorem ipsum ".repeat(30),
            " dolor sit".repeat(30)
        );
        let at = text.find("PUMP").unwrap();
        let s = snippet(&text, at..at + 4);
        assert!(s.before.starts_with("… "), "{}", s.before);
        assert!(s.after.ends_with('…') && s.after.chars().count() <= 82);
    }
}
