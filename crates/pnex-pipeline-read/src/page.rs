//! The readable text of a web page. Nothing is ever executed.

use ego_tree::NodeRef;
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
    walk(doc.tree.root(), &mut raw);
    raw.lines()
        .map(squash)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn walk(node: NodeRef<'_, Node>, out: &mut String) {
    match node.value() {
        Node::Text(t) => {
            out.push_str(t);
            out.push(' ');
        }
        Node::Element(e) => {
            let name = e.name();
            if SKIP.contains(&name) {
                return;
            }
            let block = BLOCK.contains(&name) || name == "h6";
            if block {
                out.push('\n');
            }
            for child in node.children() {
                walk(child, out);
            }
            if block {
                out.push('\n');
            }
        }
        _ => {
            for child in node.children() {
                walk(child, out);
            }
        }
    }
}

pub fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
