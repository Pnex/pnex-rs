//! The `code` format (code-map.md D1369): the files a git bundle holds, read
//! with tree-sitter into symbols, references and passages. Nothing of the
//! repository is ever run, and a secret found in a file never leaves here.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::ops::ControlFlow;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use pnex_core::pipeline::doc::Read;
use serde_json::{json, Value};
use tree_sitter::{
    Language, Node, ParseOptions, Parser, Query, QueryCursor, QueryCursorOptions,
    StreamingIterator as _,
};

use super::git::{each_file, open, Content};
use super::links::{Imports, Index};
use super::names::shared_names;
use super::secrets;
use super::source::Source;
use super::typed::{push_record, Typed};
use super::{text, Cols, Emit, Failure};

/// A longer line is the output of a tool, not a source.
const LINE_MAX: usize = 5_000;
const FILE_TIME: Duration = Duration::from_secs(5);
/// Lines of a passage.
const PASSAGE_LINES: usize = 60;
/// A passage is not cut shorter than this to start at a symbol.
const PASSAGE_MIN: usize = 20;
const SIGNATURE_MAX: usize = 300;
const NAME_MAX: usize = 300;
/// Bytes of the scope a row repeats: each call of a file has a copy.
const SCOPE_MAX: usize = 500;
/// How long one repository may take: every org shares the worker.
const REPOSITORY_TIME: Duration = Duration::from_secs(15 * 60);

struct Grammar {
    name: &'static str,
    extensions: &'static [&'static str],
    language: fn() -> Language,
    /// What the grammar ships to find names, then what it misses. `@scope` is
    /// a place that holds names without being one.
    tags: &'static [&'static str],
    query: OnceLock<Query>,
}

macro_rules! grammar {
    ($name:literal, $ext:expr, $language:expr, $($tags:expr),+) => {
        Grammar {
            name: $name,
            extensions: &$ext,
            language: || $language.into(),
            tags: &[$($tags),+],
            query: OnceLock::new(),
        }
    };
}

const C_CALLS: &str = "(call_expression function: (identifier) @name) @reference.call
(call_expression function: (field_expression field: (field_identifier) @name)) @reference.call";
const RUST_MORE: &str = "(impl_item type: (_) @name) @scope
(call_expression function: (scoped_identifier name: (identifier) @name)) @reference.call
(call_expression function: (generic_function function: (identifier) @name)) @reference.call
(const_item name: (identifier) @name) @definition.constant
(static_item name: (identifier) @name) @definition.constant
(type_identifier) @name @reference.type
(use_declaration argument: (_) @name) @import";
const PYTHON_MORE: &str =
    "(class_definition superclasses: (argument_list (identifier) @name)) @reference.implementation
(type (identifier) @name) @reference.type
(import_from_statement) @name @import";
const JS_MORE: &str = "(import_statement) @name @import";
const TS_MORE: &str = "(import_statement) @name @import
(type_alias_declaration name: (type_identifier) @name) @definition.type
(enum_declaration name: (identifier) @name) @definition.type
(type_identifier) @name @reference.type";
const CPP_MORE: &str =
    "(call_expression function: (qualified_identifier name: (identifier) @name)) @reference.call";
/// Each type a file names says which methods its values may have.
const TYPES: &str = "(type_identifier) @name @reference.type";
const CSHARP_MORE: &str = "(parameter type: (identifier) @name) @reference.type
(variable_declaration type: (identifier) @name) @reference.type";
const PHP_MORE: &str = "(function_call_expression function: (name) @name) @reference.call
(object_creation_expression (name) @name) @reference.class
(base_clause (name) @name) @reference.implementation
(named_type (name) @name) @reference.type";

static GRAMMARS: [Grammar; 12] = [
    grammar!(
        "rust",
        ["rs"],
        tree_sitter_rust::LANGUAGE,
        tree_sitter_rust::TAGS_QUERY,
        RUST_MORE
    ),
    grammar!(
        "python",
        ["py", "pyi"],
        tree_sitter_python::LANGUAGE,
        tree_sitter_python::TAGS_QUERY,
        PYTHON_MORE
    ),
    grammar!(
        "javascript",
        ["js", "jsx", "mjs", "cjs"],
        tree_sitter_javascript::LANGUAGE,
        tree_sitter_javascript::TAGS_QUERY,
        JS_MORE
    ),
    grammar!(
        "typescript",
        ["ts", "mts", "cts"],
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        tree_sitter_javascript::TAGS_QUERY,
        tree_sitter_typescript::TAGS_QUERY,
        TS_MORE
    ),
    grammar!(
        "typescript",
        ["tsx"],
        tree_sitter_typescript::LANGUAGE_TSX,
        tree_sitter_javascript::TAGS_QUERY,
        tree_sitter_typescript::TAGS_QUERY,
        TS_MORE
    ),
    grammar!(
        "go",
        ["go"],
        tree_sitter_go::LANGUAGE,
        tree_sitter_go::TAGS_QUERY,
        TYPES
    ),
    grammar!(
        "java",
        ["java"],
        tree_sitter_java::LANGUAGE,
        tree_sitter_java::TAGS_QUERY,
        TYPES,
        "(import_declaration (_) @name) @import"
    ),
    grammar!(
        "c",
        ["c", "h"],
        tree_sitter_c::LANGUAGE,
        tree_sitter_c::TAGS_QUERY,
        C_CALLS,
        TYPES
    ),
    grammar!(
        "cpp",
        ["cc", "cpp", "cxx", "hpp", "hh", "hxx", "ino"],
        tree_sitter_cpp::LANGUAGE,
        tree_sitter_cpp::TAGS_QUERY,
        C_CALLS,
        CPP_MORE,
        TYPES
    ),
    grammar!(
        "csharp",
        ["cs"],
        tree_sitter_c_sharp::LANGUAGE,
        tree_sitter_c_sharp::TAGS_QUERY,
        CSHARP_MORE
    ),
    grammar!(
        "php",
        ["php"],
        tree_sitter_php::LANGUAGE_PHP,
        tree_sitter_php::TAGS_QUERY,
        PHP_MORE
    ),
    grammar!(
        "ruby",
        ["rb"],
        tree_sitter_ruby::LANGUAGE,
        tree_sitter_ruby::TAGS_QUERY
    ),
];

impl Grammar {
    fn of(path: &str) -> Option<&'static Grammar> {
        let (_, ext) = path.rsplit('/').next()?.rsplit_once('.')?;
        let ext = ext.to_ascii_lowercase();
        GRAMMARS
            .iter()
            .find(|g| g.extensions.contains(&ext.as_str()))
    }

    fn query(&self) -> &Query {
        self.query.get_or_init(|| {
            Query::new(&(self.language)(), &self.tags.join("\n")).expect("a tested query")
        })
    }
}

/// A name the code gives (`line` and `end_line` count from 1).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Symbol {
    pub kind: String,
    pub name: String,
    /// The symbols around it, outermost first.
    pub scope: String,
    pub line: usize,
    pub end_line: usize,
}

impl Symbol {
    pub fn full(&self) -> String {
        match self.scope.is_empty() {
            true => self.name.clone(),
            false => format!("{}.{}", self.scope, self.name),
        }
    }
}

/// A name the code uses.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Reference {
    pub kind: String,
    pub name: String,
    /// What the code writes just before the name: `x` in `x.pay()`, `Cart` in
    /// `Cart::pay()`, empty when it is not a name (`cart().pay()`).
    pub qualifier: Option<String>,
    /// Whether `::` joins them: in `x.pay()`, `x` is a value where modules use `::`.
    pub by_path: bool,
    /// The symbol it is used in, with its scope.
    pub within: String,
    pub line: usize,
}

#[derive(Default)]
pub(crate) struct Parsed {
    pub symbols: Vec<Symbol>,
    pub references: Vec<Reference>,
    pub imports: Imports,
    /// The grammar did not understand a part of the file.
    partial: bool,
}

/// The name before the one that starts at `at`, when one leads to the other.
fn qualifier(src: &str, at: usize) -> Option<String> {
    let before = src[..at].trim_end();
    let before = ["?.", "->", "::", ".", "\\"]
        .into_iter()
        .find_map(|s| before.strip_suffix(s))?
        .trim_end();
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let start = before.trim_end_matches(word).len();
    Some(
        before[start..]
            .trim_start_matches('$')
            .chars()
            .take(NAME_MAX)
            .collect(),
    )
}

/// A place of the file that holds a name.
struct Found {
    start: usize,
    end: usize,
    /// None for a scope that is not a symbol.
    kind: Option<String>,
    name: String,
    /// Where the name itself is: one name is one symbol.
    at: usize,
    line: usize,
    end_line: usize,
}

/// The whole function around the declarator the C grammars name.
fn whole(n: Node<'_>) -> Node<'_> {
    let mut up = n;
    for _ in 0..4 {
        match up.parent() {
            Some(p) if p.kind() == "function_definition" => return p,
            Some(p) if p.kind().ends_with("declarator") => up = p,
            _ => break,
        }
    }
    n
}

fn parse(g: &Grammar, src: &str) -> Option<Parsed> {
    let until = Instant::now() + FILE_TIME;
    let flow = move || match Instant::now() > until {
        true => ControlFlow::Break(()),
        false => ControlFlow::Continue(()),
    };
    let mut parser = Parser::new();
    parser.set_language(&(g.language)()).ok()?;
    let bytes = src.as_bytes();
    let mut check = |_: &tree_sitter::ParseState| flow();
    let tree = parser.parse_with_options(
        &mut |i, _| bytes.get(i..).unwrap_or_default(),
        None,
        Some(ParseOptions::new().progress_callback(&mut check)),
    )?;

    let query = g.query();
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(4096);
    let mut found: Vec<Found> = Vec::new();
    let mut imports = Imports::default();
    let mut used: Vec<(usize, usize, String, &str)> = Vec::new();
    let mut check = |_: &tree_sitter::QueryCursorState| flow();
    let mut matches = cursor.matches_with_options(
        query,
        tree.root_node(),
        bytes,
        QueryCursorOptions::new().progress_callback(&mut check),
    );
    while let Some(m) = matches.next() {
        let (mut name, mut place) = (None, None);
        for c in m.captures() {
            match names[c.index as usize] {
                "name" => name = Some(c.node),
                tag if tag == "scope" || tag.starts_with("definition.") => {
                    place = Some((tag, whole(c.node)))
                }
                tag if tag == "import" || tag.starts_with("reference.") => {
                    place = Some((tag, c.node))
                }
                _ => {}
            }
        }
        let (Some(n), Some((tag, node))) = (name, place) else {
            continue;
        };
        let Ok(said) = n.utf8_text(bytes) else {
            continue;
        };
        if tag == "import" {
            imports.add(g.name, said);
            continue;
        }
        if said.is_empty() || said.len() > NAME_MAX {
            continue;
        }
        if let Some(kind) = tag.strip_prefix("reference.") {
            let line = n.start_position().row + 1;
            let kind = match g.name == "rust" && src[n.end_byte()..].starts_with("!") {
                true => "macro",
                false => kind,
            };
            used.push((n.start_byte(), line, kind.to_string(), said));
            continue;
        }
        let kind = tag.strip_prefix("definition.").map(str::to_string);
        // `impl Map<K, V>` holds the methods of `Map`.
        let said = match kind {
            None => said.split('<').next().unwrap_or(said),
            Some(_) => said,
        };
        found.push(Found {
            start: node.start_byte(),
            end: node.end_byte(),
            kind,
            name: said.to_string(),
            at: n.start_byte(),
            line: node.start_position().row + 1,
            end_line: node.end_position().row + 1,
        });
    }
    if flow().is_break() {
        return None;
    }

    // Two rules may name one place: `method` says more than `function`.
    found.sort_by_key(|f| {
        let vague = f.kind.as_deref() == Some("function");
        (f.start, Reverse(f.end), f.at, vague)
    });
    let mut seen = HashSet::new();
    found.retain(|f| seen.insert((f.at, f.kind.is_none())));
    let defined: HashSet<usize> = found
        .iter()
        .filter(|f| f.kind.is_some())
        .map(|f| f.at)
        .collect();

    let mut out = Parsed {
        partial: tree.root_node().has_error(),
        imports,
        ..Default::default()
    };
    used.retain(|(at, ..)| !defined.contains(at));
    used.sort();
    used.dedup_by_key(|(at, ..)| *at);
    let mut used = used.into_iter().peekable();
    // The places open at this point of the file, outermost first.
    let mut open: Vec<&Found> = Vec::new();
    // Places hold each other: the innermost ends first.
    let close = |open: &mut Vec<&Found>, at: usize| {
        while open.pop_if(|f| f.end <= at).is_some() {}
    };
    let path = |open: &[&Found]| -> String {
        let mut left = SCOPE_MAX;
        let mut names: Vec<&str> = open
            .iter()
            .rev()
            .map(|f| f.name.as_str())
            .take_while(|n| {
                let fits = n.len() < left;
                left = left.saturating_sub(n.len() + 1);
                fits
            })
            .collect();
        names.reverse();
        names.join(".")
    };
    let mut refer = |open: &mut Vec<&Found>, before: usize| {
        while let Some((at, line, kind, name)) = used.next_if(|(at, ..)| *at < before) {
            close(open, at);
            out.references.push(Reference {
                kind,
                name: name.to_string(),
                qualifier: qualifier(src, at),
                by_path: src[..at].trim_end().ends_with("::"),
                within: path(open),
                line,
            });
        }
    };
    for f in &found {
        refer(&mut open, f.start);
        close(&mut open, f.start);
        if let Some(kind) = &f.kind {
            let holder = open.last().map(|o| o.kind.as_deref());
            let kind = match (kind.as_str(), holder) {
                ("function", Some(None | Some("class" | "interface"))) => "method",
                // The rules of Rust take a function of a module for a method.
                ("method", None | Some(Some("module"))) if g.name == "rust" => "function",
                (k, _) => k,
            };
            out.symbols.push(Symbol {
                kind: kind.to_string(),
                name: f.name.clone(),
                scope: path(&open),
                line: f.line,
                end_line: f.end_line,
            });
        }
        open.push(f);
    }
    refer(&mut open, usize::MAX);
    Some(out)
}

/// The lines of a file in passages, each starting at a symbol if one is near.
fn passages(lines: usize, symbols: &[Symbol]) -> Vec<(usize, usize)> {
    let starts: Vec<usize> = symbols.iter().map(|s| s.line - 1).collect();
    let (mut out, mut at) = (Vec::new(), 0);
    while at < lines {
        let mut end = (at + PASSAGE_LINES).min(lines);
        if end < lines {
            let near = starts.iter().copied();
            end = near
                .filter(|s| (at + PASSAGE_MIN..=end).contains(s))
                .max()
                .unwrap_or(end);
        }
        out.push((at, end));
        at = end;
    }
    out
}

/// The innermost symbol that holds a line, else the first one a passage has.
fn symbol_of(symbols: &[Symbol], start: usize, end: usize) -> Option<String> {
    let first = start + 1;
    symbols
        .iter()
        .filter(|s| s.line <= first && s.end_line >= first)
        .next_back()
        .or_else(|| symbols.iter().find(|s| s.line > first && s.line <= end))
        .map(Symbol::full)
}

/// Text a person wrote, not the output of a tool.
fn is_source(s: &str) -> bool {
    !s.contains('\0') && !s.lines().any(|l| l.len() > LINE_MAX)
}

/// `records`: `files` (each file and how it was read), `symbols`,
/// `references`, `links` (the references whose symbol is known), `names` (those
/// other repositories may share), `passages` or `contents` (each text file whole).
pub(crate) fn read_code<'a, S: Source>(
    r: &Read,
    row: &Cols,
    file: &S,
    out: &'a mut Emit<'a>,
) -> Result<(), Failure> {
    let what = r.records.as_deref().unwrap_or_default();
    let r = r.with_record_columns();
    let (heads, repo) = open(file)?;
    let repo_name = text(row, "repo").unwrap_or_default();
    let mut typed = Typed::new(&r, row, &[], out)?;
    let Some(mut repo) = repo else {
        return typed.finish();
    };
    repo.within(REPOSITORY_TIME);
    let mut index = Index::default();
    if what == "links" {
        // A use may come before its symbol: every symbol first.
        each_file(&mut repo, &heads, &mut |f, content| {
            let (Some(g), Content::Bytes(b)) = (Grammar::of(f.path), content) else {
                return Ok(());
            };
            let Some(src) = std::str::from_utf8(&b).ok().filter(|s| is_source(s)) else {
                return Ok(());
            };
            let (clean, _) = secrets::masked(src, true);
            let symbols = parse(g, &clean).unwrap_or_default().symbols;
            index.add(f.branch, g.name, f.path, symbols)
        })?;
    }
    let mut line = 0;
    each_file(&mut repo, &heads, &mut |f, content| {
        let mut push = |mut rec: Value| -> Result<(), Failure> {
            rec["repo"] = json!(repo_name);
            rec["branch"] = json!(f.branch);
            rec["head"] = json!(f.head);
            rec["path"] = json!(f.path);
            rec["blob"] = json!(f.blob);
            line += 1;
            push_record(&mut typed, line, &rec)
        };
        let grammar = Grammar::of(f.path);
        let language = grammar.map(|g| g.name);
        let bytes = match content {
            Content::Bytes(b) => b,
            Content::Missing if what == "files" => {
                return push(json!({ "language": language, "state": "too_large" }))
            }
            Content::Missing => return Ok(()),
        };
        let src = std::str::from_utf8(&bytes)
            .ok()
            .filter(|s| !s.contains('\0'));
        let state = match src {
            None => Some("binary"),
            Some(s) if what != "contents" && !is_source(s) => Some("generated"),
            Some(_) => None,
        };
        let (Some(src), None) = (src, state) else {
            return match what {
                "files" => push(json!({
                    "language": language, "state": state, "bytes": bytes.len(),
                })),
                _ => Ok(()),
            };
        };
        // Hidden first, so that no name is cut from a secret. Line breaks stay.
        let (clean, hidden) = secrets::masked(src, grammar.is_some());
        if what == "contents" {
            return push(json!({ "language": language, "text": clean, "masked": hidden }));
        }
        let parsed = grammar.map(|g| parse(g, &clean));
        let state = match &parsed {
            None => "text",
            Some(None) => "timeout",
            Some(Some(p)) if p.partial => "partial",
            Some(Some(_)) => "read",
        };
        let parsed = parsed.flatten().unwrap_or_default();
        let lines: Vec<&str> = clean.lines().collect();
        match what {
            "files" => push(json!({
                "language": language, "state": state, "bytes": bytes.len(),
                "lines": lines.len(), "masked": hidden,
            }))?,
            "symbols" => {
                for s in &parsed.symbols {
                    let said = lines.get(s.line - 1).map(|l| l.trim()).unwrap_or_default();
                    let signature: String = said.chars().take(SIGNATURE_MAX).collect();
                    push(json!({
                        "language": language, "kind": s.kind, "name": s.name,
                        "scope": s.scope, "full_name": s.full(), "line": s.line,
                        "end_line": s.end_line, "signature": signature,
                    }))?;
                }
            }
            "references" => {
                for u in &parsed.references {
                    push(json!({
                        "language": language, "kind": u.kind, "name": u.name,
                        "qualifier": u.qualifier, "in_symbol": u.within, "line": u.line,
                    }))?;
                }
            }
            "links" => {
                let uses = (&parsed.references[..], &parsed.imports);
                let links = language.map(|l| index.links(f.branch, l, f.path, uses));
                for (u, to, level) in links.unwrap_or_default() {
                    push(json!({
                        "language": language, "kind": u.kind, "name": u.name,
                        "in_symbol": u.within, "line": u.line, "target": to.symbol.full(),
                        "target_path": to.path, "target_line": to.symbol.line, "level": level,
                    }))?;
                }
            }
            "names" => {
                for n in shared_names(f.path, language, &clean, &parsed.symbols) {
                    push(json!({
                        "language": language, "kind": n.kind, "role": n.role, "name": n.name,
                        "written": n.written, "in_symbol": n.in_symbol, "line": n.line,
                    }))?;
                }
            }
            _ => {
                for (start, end) in passages(lines.len(), &parsed.symbols) {
                    let said = lines[start..end].join("\n");
                    if said.trim().is_empty() {
                        continue;
                    }
                    push(json!({
                        "language": language, "line": start + 1, "end_line": end,
                        "symbol": symbol_of(&parsed.symbols, start, end), "text": said,
                    }))?;
                }
            }
        }
        Ok(())
    })?;
    typed.finish()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn read(path: &str, src: &str) -> Parsed {
        parse(Grammar::of(path).unwrap(), src).unwrap()
    }

    fn said(p: &Parsed) -> (Vec<String>, Vec<String>) {
        let s = p.symbols.iter();
        let r = p.references.iter();
        (
            s.map(|s| format!("{} {} {}-{}", s.kind, s.full(), s.line, s.end_line))
                .collect(),
            r.map(|r| format!("{} {} in {}", r.kind, r.name, r.within))
                .collect(),
        )
    }

    /// Each grammar with its rules: a definition, a call, and where it is.
    #[test]
    fn every_grammar_gives_its_symbols_and_calls() {
        for (path, src, symbol, call) in [
            (
                "a.rs",
                "fn pay() {\n  total();\n}\n",
                "function pay 1-3",
                "call total in pay",
            ),
            (
                "a.py",
                "def pay():\n  total()\n",
                "function pay 1-2",
                "call total in pay",
            ),
            (
                "a.js",
                "function pay() {\n  total();\n}\n",
                "function pay 1-3",
                "call total in pay",
            ),
            (
                "a.ts",
                "function pay(): void {\n  total();\n}\n",
                "function pay 1-3",
                "call total in pay",
            ),
            (
                "a.tsx",
                "function Pay() {\n  total();\n  return <b/>;\n}\n",
                "function Pay 1-4",
                "call total in Pay",
            ),
            (
                "a.go",
                "package a\nfunc pay() {\n  total()\n}\n",
                "function pay 2-4",
                "call total in pay",
            ),
            (
                "A.java",
                "class A {\n  void pay() { total(); }\n}\n",
                "method A.pay 2-2",
                "call total in A.pay",
            ),
            (
                "a.c",
                "int pay(void) {\n  return total();\n}\n",
                "function pay 1-3",
                "call total in pay",
            ),
            (
                "a.cpp",
                "int pay() {\n  return total();\n}\n",
                "function pay 1-3",
                "call total in pay",
            ),
            (
                "a.cs",
                "class A {\n  void Pay() { b.Total(); }\n}\n",
                "method A.Pay 2-2",
                "send Total in A.Pay",
            ),
            (
                "a.php",
                "<?php\nfunction pay() {\n  total();\n}\nclass A extends B {}\n",
                "function pay 2-4",
                "call total in pay",
            ),
            (
                "a.rb",
                "def pay\n  total()\nend\n",
                "method pay 1-3",
                "call total in pay",
            ),
        ] {
            let p = read(path, src);
            let (symbols, calls) = said(&p);
            assert!(symbols.iter().any(|s| s == symbol), "{path}: {symbols:?}");
            assert!(calls.iter().any(|c| c == call), "{path}: {calls:?}");
            assert!(!p.partial, "{path}");
        }
    }

    /// One file must not fill the memory every org shares.
    #[test]
    fn a_deep_scope_is_not_copied_whole() {
        let name = "m".repeat(200);
        let src = format!(
            "{}fn pay() {{\n{}}}{}",
            format!("mod {name} {{ ").repeat(20),
            "total();\n".repeat(50),
            " }".repeat(20)
        );
        let p = read("a.rs", &src);
        assert_eq!(p.references.len(), 50);
        for r in &p.references {
            assert!(r.within.len() <= SCOPE_MAX && r.within.ends_with(".pay"));
        }
    }

    #[test]
    fn a_method_has_its_type_and_a_function_of_a_module_is_one() {
        let p = read(
            "a.rs",
            "struct Cart<T>(T);\nimpl<T> Cart<T> {\n    fn add(&self) { Self::check(1); }\n}\nmod tests {\n    fn one() { vec![1]; }\n}\n",
        );
        let (symbols, uses) = said(&p);
        assert_eq!(
            symbols,
            [
                "class Cart 1-1",
                "method Cart.add 3-3",
                "module tests 5-7",
                "function tests.one 6-6"
            ]
        );
        assert!(uses.contains(&"call check in Cart.add".into()), "{uses:?}");
        assert!(uses.contains(&"macro vec in tests.one".into()), "{uses:?}");
    }

    #[test]
    fn a_broken_file_gives_what_can_be_read() {
        let p = read("a.rs", "fn ok() {}\nfn broken( {\n");
        assert!(p.partial);
        assert!(p.symbols.iter().any(|s| s.name == "ok"));
    }

    #[test]
    fn passages_cover_every_line_once_and_start_at_symbols() {
        let at = |line: usize| Symbol {
            kind: "function".into(),
            name: format!("f{line}"),
            scope: String::new(),
            line,
            end_line: line + 5,
        };
        assert_eq!(
            passages(150, &[at(1), at(51), at(130)]),
            [(0, 50), (50, 110), (110, 150)]
        );
        assert_eq!(passages(0, &[]), []);
        let symbols = [at(1), at(51)];
        assert_eq!(symbol_of(&symbols, 2, 50), Some("f1".into()));
        assert_eq!(symbol_of(&symbols, 20, 60), Some("f51".into()));
        assert_eq!(symbol_of(&symbols, 70, 90), None);
    }
}
