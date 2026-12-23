//! The readable text of a web page. Nothing is ever executed.

use ego_tree::iter::Edge;
use scraper::{Html, Node};

/// Elements whose content is never text.
const SKIP: [&str; 7] = [
    "script",
    "style",
    "noscript",
    "template",
    "svg",
    "head",
    // The hidden facts header of an inline XBRL filing.
    "ix:header",
];
/// Elements that start a new line.
const BLOCK: [&str; 22] = [
    "p", "div", "br", "li", "ul", "ol", "tr", "td", "th", "table", "section", "article", "header",
    "footer", "nav", "main", "aside", "h1", "h2", "h3", "h4", "h5",
];

/// The text of a page: scripts, styles and hidden templates dropped, blocks on
/// their own lines.
pub fn text(doc: &Html) -> String {
    let mut raw = String::new();
    // A loop, not a recursion: a page nested deep enough would overflow the stack
    // of a server thread.
    let mut skipped = None;
    for edge in doc.tree.root().traverse() {
        let (node, open) = match edge {
            Edge::Open(n) => (n, true),
            Edge::Close(n) => (n, false),
        };
        if skipped.is_some() {
            if !open && skipped == Some(node.id()) {
                skipped = None;
            }
            continue;
        }
        match node.value() {
            Node::Text(t) if open => {
                raw.push_str(t);
                raw.push(' ');
            }
            Node::Element(e) => {
                let name = e.name();
                if SKIP.contains(&name) {
                    skipped = Some(node.id());
                } else if BLOCK.contains(&name) || name == "h6" {
                    raw.push('\n');
                }
            }
            _ => {}
        }
    }
    raw.lines()
        .map(squash)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_gives_its_text_without_what_is_hidden() {
        let page = "<head><title>T</title></head><p>One <b>two</b></p>\
                    <script>x()</script><div>three<br>four<svg><text>no</text></svg></div>";
        assert_eq!(text(&Html::parse_document(page)), "One two\nthree\nfour");
    }

    /// Read on a thread of the server: the stack of a runtime thread is 2 MB.
    #[test]
    fn a_page_nested_very_deep_does_not_overflow_the_stack() {
        let deep = format!("{}end", "<span>".repeat(300_000));
        let read = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || text(&Html::parse_document(&deep)));
        assert_eq!(read.unwrap().join().unwrap(), "end");
    }
}
