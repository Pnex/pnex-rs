//! From the use of a name to its symbol (code-map.md §3.6). A wrong link is worse than
//! none: `x.clone()` says nothing of the type of `x`, so a name alone never links a
//! method, and two possible symbols give no link (D1370).

use std::collections::{HashMap, HashSet};

use serde_json::json;

use super::code::{Reference, Symbol};

use super::{fail, Failure};

/// Bytes of the symbols of one repository: every org shares the worker.
const INDEX_MAX: usize = 512 * 1024 * 1024;
/// Symbols of one name that a use is compared with: past that the name links nothing, so
/// a repository made of one repeated name cannot hold the worker.
const NAMESAKES_MAX: usize = 2000;

pub(crate) struct Target {
    pub path: String,
    pub symbol: Symbol,
}

impl Target {
    /// The type or the symbol that holds it.
    fn owner(&self) -> Option<&str> {
        self.symbol
            .scope
            .rsplit('.')
            .next()
            .filter(|s| !s.is_empty())
    }

    /// Whether `name` is its module, as a path of the code writes it.
    fn is_in_module(&self, name: &str) -> bool {
        let mut parts = self.path.rsplit('/');
        let stem = parts.next().unwrap_or_default().split('.').next();
        let folder = parts.next();
        let of_folder =
            matches!(stem, Some("mod" | "index" | "__init__")) || self.path.ends_with(".go");
        stem == Some(name) || (of_folder && folder == Some(name))
    }

    /// Whether it is in a file of the folder `name`, which may give it as its own
    /// (`pub use inner::pay`).
    fn is_in_folder(&self, name: &str) -> bool {
        self.path.rsplit('/').nth(1) == Some(name)
    }
}

/// The symbols of a repository by branch, language and name.
#[derive(Default)]
pub(crate) struct Index {
    by_name: HashMap<(String, &'static str), HashMap<String, Vec<Target>>>,
    held: usize,
}

/// What a file takes from others: each name with the module it comes from.
#[derive(Debug, Default)]
pub(crate) struct Imports {
    names: HashMap<String, String>,
    /// The modules it takes whole (`use a::*`).
    all: HashSet<String>,
}

impl Imports {
    /// One statement, as the code writes it.
    pub fn add(&mut self, language: &str, said: &str) {
        match language {
            "rust" => self.add_rust("", said, 0),
            "python" => {
                let said = said.trim_start_matches("from").replace(['(', ')'], " ");
                if let Some((from, names)) = said.split_once(" import ") {
                    let last = from.trim().rsplit('.').next().unwrap_or_default();
                    self.add_names(last, names.split(','));
                }
            }
            "java" => {
                let (from, name) = said.rsplit_once('.').unwrap_or(("", said));
                let last = from.rsplit('.').next().unwrap_or_default();
                self.add_names(last, [name].into_iter());
            }
            _ => {
                let Some((names, from)) = said.rsplit_once("from") else {
                    return;
                };
                let from = from.trim().trim_matches(['"', '\'', '`', ';']);
                let mut parts = from
                    .rsplit('/')
                    .map(|p| p.split('.').next().unwrap_or_default());
                let last = match parts.next().unwrap_or_default() {
                    "index" => parts.next().unwrap_or_default(),
                    p => p,
                };
                let names = names.trim_start_matches("import").replace(['{', '}'], ",");
                self.add_names(last, names.split(','));
            }
        }
    }

    fn add_names<'n>(&mut self, from: &str, names: impl Iterator<Item = &'n str>) {
        // Where `.` or `super` leads is not followed.
        let from = match from {
            "super" | "crate" | "self" => "",
            f => f,
        };
        for name in names {
            let name = name.trim().trim_start_matches("type ").trim();
            if name.starts_with('*') {
                self.all.insert(from.to_string());
            } else if !name.is_empty() && !name.contains(' ') {
                self.names.insert(name.to_string(), from.to_string());
            }
        }
    }

    /// `a::{b::C, d::*}`, where `from` is what leads there.
    fn add_rust(&mut self, from: &str, said: &str, depth: usize) {
        let said = said.trim();
        if let Some((path, list)) = said.split_once('{') {
            let last = path.trim().trim_end_matches("::").rsplit("::").next();
            let last = last
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .unwrap_or(from);
            let list = list.trim_end();
            let list = list.strip_suffix('}').unwrap_or(list);
            let (mut open, mut start) = (0, 0);
            for (i, c) in list.char_indices().chain([(list.len(), ',')]) {
                match c {
                    '{' => open += 1,
                    '}' => open -= 1,
                    ',' if open == 0 && depth < 16 => {
                        self.add_rust(last, &list[start..i], depth + 1);
                        start = i + 1;
                    }
                    _ => {}
                }
            }
            return;
        }
        match said.rsplit_once("::") {
            Some((path, name)) => {
                let last = path.rsplit("::").next().unwrap_or_default().trim();
                self.add_names(last, [name].into_iter());
            }
            None => self.add_names(from, [said].into_iter()),
        }
    }

    /// How sure it is that `name`, in a file of `language` at `path`, is what `to` holds.
    fn lead(&self, name: &str, language: &str, path: &str, to: &str) -> Option<&'static str> {
        if path == to {
            return Some("scoped");
        }
        let holds = |module: &str| {
            let module = module.replace('-', "_");
            to.split('/')
                .any(|p| p.split('.').next().unwrap_or_default().replace('-', "_") == module)
        };
        let folder = |p: &str| p.rsplit_once('/').map(|(f, _)| f.to_string());
        match (self.names.get(name).map(String::as_str), language) {
            (Some(""), _) => Some("name"),
            (Some(from), _) => holds(from).then_some("scoped"),
            (None, "rust" | "python" | "javascript" | "typescript") => {
                let whole = self.all.iter().any(|m| m.is_empty() || holds(m));
                whole.then_some("name")
            }
            (None, "java") => (folder(path) == folder(to)).then_some("name"),
            // These see a name of another file without importing it.
            (None, _) => Some("name"),
        }
    }
}

/// Languages that call each other by name.
fn family(language: &'static str) -> &'static str {
    match language {
        "typescript" => "javascript",
        "cpp" => "c",
        l => l,
    }
}

/// The object a method is called on is the one that holds the method.
fn is_self(q: &str) -> bool {
    matches!(q, "self" | "Self" | "this" | "cls" | "static")
}

fn callable(kind: &str) -> bool {
    matches!(kind, "function" | "method")
}

impl Index {
    pub fn add(
        &mut self,
        branch: &str,
        language: &'static str,
        path: &str,
        symbols: Vec<Symbol>,
    ) -> Result<(), Failure> {
        let names = self
            .by_name
            .entry((branch.to_string(), family(language)))
            .or_default();
        for symbol in symbols {
            self.held += path.len() + symbol.scope.len() + 2 * symbol.name.len() + 128;
            if self.held > INDEX_MAX {
                return Err(fail("too_large", json!({ "what": "symbols" })));
            }
            let path = path.to_string();
            let same = names.entry(symbol.name.clone()).or_default();
            same.push(Target { path, symbol });
        }
        Ok(())
    }

    /// The links of the uses of one file, with how each was found: `scoped` when the code
    /// says where the symbol is, `name` when it is only the one of that name.
    pub fn links<'a>(
        &'a self,
        branch: &str,
        language: &'static str,
        path: &str,
        (uses, imports): (&'a [Reference], &Imports),
    ) -> Vec<(&'a Reference, &'a Target, &'static str)> {
        let Some(names) = self.by_name.get(&(branch.to_string(), family(language))) else {
            return Vec::new();
        };
        let types = uses
            .iter()
            .filter(|u| !matches!(u.kind.as_str(), "call" | "send" | "macro"));
        let mentioned: HashSet<&str> = types
            .map(|u| u.name.as_str())
            .chain(uses.iter().filter_map(|u| u.qualifier.as_deref()))
            .collect();
        let file = File {
            language,
            path,
            imports,
            mentioned,
        };
        uses.iter()
            .filter_map(|u| {
                let (t, level) = file.find(u, names.get(&u.name)?)?;
                // A type named inside itself.
                let itself = t.path == path && u.within == t.symbol.full();
                (!itself || callable(&t.symbol.kind)).then_some((u, t, level))
            })
            .collect()
    }
}

/// The file whose uses are linked.
struct File<'a> {
    language: &'static str,
    path: &'a str,
    imports: &'a Imports,
    /// The types it names.
    mentioned: HashSet<&'a str>,
}

impl File<'_> {
    fn find<'t>(&self, u: &Reference, targets: &'t [Target]) -> Option<(&'t Target, &'static str)> {
        if targets.len() > NAMESAKES_MAX {
            return None;
        }
        let fits = |t: &&Target| {
            let to = t.symbol.kind.as_str();
            match u.kind.as_str() {
                "macro" => to == "macro",
                "call" | "send" => !matches!(to, "macro" | "module"),
                _ => !callable(to) && !matches!(to, "macro" | "module" | "constant"),
            }
        };
        let targets: Vec<&Target> = targets.iter().filter(fits).collect();
        // The first rule that finds something answers: the surest ones come first.
        for step in 0..5 {
            let mut found = targets
                .iter()
                .filter_map(|t| Some((*t, self.rule(step, u, t)?)));
            if let Some(one) = found.next() {
                return found.next().is_none().then_some(one);
            }
        }
        None
    }

    fn rule(&self, step: u8, u: &Reference, t: &Target) -> Option<&'static str> {
        let (here, method) = (t.path == self.path, t.symbol.kind == "method");
        let (scope, top) = (&t.symbol.scope, t.symbol.scope.is_empty());
        let lead = |name: &str| self.imports.lead(name, self.language, self.path, &t.path);
        let sure = |yes: bool| yes.then_some("scoped");
        let around = !top && u.within.starts_with(&format!("{scope}."));
        // Where `pay()` may be `this.pay()`.
        let free = !method || matches!(self.language, "java" | "csharp" | "cpp" | "ruby");
        // `shop.pay()` names a module only where `::` does not.
        let module = u.by_path || !matches!(self.language, "rust" | "cpp" | "php" | "ruby");
        match (u.qualifier.as_deref(), step) {
            (None, 0) => sure(here && free && around),
            (None, 1) => sure(here && free && top),
            (None, 2) => sure(here && free),
            // `use a::pay` then `pay()`. A macro may be seen without an import.
            (None, _) if !top || method => None,
            (None, _) => match u.kind.as_str() {
                "macro" => Some("name"),
                _ => lead(&u.name),
            },
            (Some(q), 0) if is_self(q) => sure(here && around),
            (Some(q), 1) if is_self(q) => sure(here && method),
            (Some(q), _) if is_self(q) => None,
            (Some(q), 0) => sure(here && t.owner() == Some(q)),
            (Some(q), 1) if t.owner() == Some(q) => lead(q),
            (Some(q), 2) => sure(module && top && t.is_in_module(q)),
            // A type that does not hold it: `Vec::new()`.
            (Some(q), 3) if q.starts_with(char::is_uppercase) => None,
            // `x.pay()`, where this file names the type that holds `pay`.
            (Some(_), 3) if method => {
                let owner = t.owner().filter(|o| self.mentioned.contains(o))?;
                lead(owner).map(|_| "name")
            }
            (Some(q), 4) => (module && top && t.is_in_folder(q)).then_some("name"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::code::tests::read;
    use super::*;

    /// `use -> target (level)` of each link of the last file.
    fn links(language: &'static str, files: &[(&str, &str)]) -> Vec<String> {
        let mut index = Index::default();
        for (path, src) in files {
            let symbols = read(path, src).symbols;
            index.add("main", language, path, symbols).unwrap();
        }
        let (path, src) = files.last().unwrap();
        let file = read(path, src);
        index
            .links("main", language, path, (&file.references, &file.imports))
            .into_iter()
            .map(|(u, t, level)| format!("{} {} -> {} ({level})", u.line, u.name, t.symbol.full()))
            .collect()
    }

    #[test]
    fn a_link_needs_more_than_the_name_of_a_method() {
        let lib = "pub struct Key(u8);\nimpl Key {\n    pub fn new() -> Key { Key(0) }\n    pub fn clone(&self) -> Key { Key(self.0) }\n}\n";
        let util = "pub fn sleep() {}\npub fn total() {}\n";
        // The type of `x` is unknown here, and `tokio::time` is not `util`.
        assert_eq!(
            links("rust", &[("src/key.rs", lib), ("src/util.rs", util),
                ("src/a.rs", "use crate::util::{self, total};\nfn a() {\n    x.clone();\n    tokio::time::sleep();\n    total();\n    util::sleep();\n    Vec::new();\n}\n")]),
            ["5 total -> total (scoped)", "6 sleep -> sleep (scoped)"]
        );
        // `Key` is named: its constructor is sure, its method is likely.
        assert_eq!(
            links(
                "rust",
                &[
                    ("src/key.rs", lib),
                    (
                        "src/a.rs",
                        "use super::*;\nfn a() {\n    let k = Key::new();\n    k.clone();\n}\n"
                    )
                ]
            ),
            ["3 new -> Key.new (name)", "4 clone -> Key.clone (name)"]
        );
    }

    /// `pub use inner::pay` in `shop/mod.rs`, then `shop::pay()` elsewhere.
    #[test]
    fn a_folder_gives_the_functions_of_its_files() {
        let pay = "pub fn pay() {}\n";
        let a = "fn a() {\n    crate::shop::pay();\n    other::pay();\n}\n";
        assert_eq!(
            links("rust", &[("src/shop/inner.rs", pay), ("src/a.rs", a)]),
            ["2 pay -> pay (name)"]
        );
        // A value of that name still leads to the method of its type.
        let method = "pub struct Till;\nimpl Till {\n    pub fn pay(&self) {}\n}\n";
        let value = "use crate::till::Till;\nfn a(shop: Till) {\n    shop.pay();\n}\n";
        assert_eq!(
            links(
                "rust",
                &[
                    ("src/shop/inner.rs", pay),
                    ("src/till.rs", method),
                    ("src/a.rs", value)
                ]
            ),
            ["2 Till -> Till (scoped)", "3 pay -> Till.pay (name)"]
        );
        // A value is no module, be it named as a folder or as a file.
        let value = "fn a(shop: &Till, inner: &Till) {\n    shop.pay();\n    inner.pay();\n}\n";
        assert!(links("rust", &[("src/shop/inner.rs", pay), ("src/a.rs", value)]).is_empty());
        // Two files of the folder hold one: which one it gives is not known.
        let two = [
            ("src/shop/inner.rs", pay),
            ("src/shop/old.rs", pay),
            ("src/a.rs", a),
        ];
        assert!(links("rust", &two).is_empty());
    }

    #[test]
    fn a_name_repeated_without_end_links_nothing() {
        // Alone in its file, `pay` would be linked: only the bound stops it.
        let many = "fn pay() {}\n".repeat(NAMESAKES_MAX);
        let here = "fn a() { pay(); }\nfn pay() {}\n";
        assert!(links("rust", &[("src/many.rs", &many), ("src/a.rs", here)]).is_empty());
        let few = "fn pay() {}\n".repeat(3);
        assert_eq!(
            links("rust", &[("src/few.rs", &few), ("src/a.rs", here)]),
            ["1 pay -> pay (scoped)"]
        );
    }

    #[test]
    fn the_nearest_symbol_wins_and_two_give_no_link() {
        let two = "struct A;\nimpl A {\n    fn go(&self) { self.run(); run(); }\n    fn run(&self) {}\n}\nstruct B;\nimpl B {\n    fn run(&self) {}\n}\nfn run() {}\n";
        assert_eq!(
            links("rust", &[("src/a.rs", two)]),
            ["3 run -> A.run (scoped)", "3 run -> run (scoped)"]
        );
        let a = ("a.py", "def pay():\n    pass\n");
        let b = ("b.py", "def pay():\n    pass\n");
        let c = ("c.py", "def go():\n    pay()\n    b.pay()\n");
        assert_eq!(links("python", &[a, b, c]), ["3 pay -> pay (scoped)"]);
    }

    #[test]
    fn a_type_is_found_where_it_is_named() {
        let key = ("src/key.rs", "pub struct Key(u8);\n");
        let user = (
            "src/a.rs",
            "use super::key::{Other, Key};\nfn a(k: Key) {}\n",
        );
        assert_eq!(links("rust", &[key, user]), ["2 Key -> Key (scoped)"]);
        // The same name from a library, or from nowhere.
        for user in [
            "use std::time::Key;\nfn a(k: Key) {}\n",
            "fn a(k: Key) {}\n",
        ] {
            assert_eq!(links("rust", &[key, ("src/a.rs", user)]), [""; 0]);
        }
        let key = ("key.ts", "export class Key {\n  open() {}\n}\n");
        let user = (
            "a.ts",
            "import { Key } from './key';\nfunction a(k: Key) {\n  k.open();\n}\n",
        );
        assert_eq!(
            links("typescript", &[key, user]),
            ["2 Key -> Key (scoped)", "3 open -> Key.open (name)"]
        );
    }

    #[test]
    fn an_import_says_where_a_name_comes_from() {
        let of = |language: &str, said: &str| {
            let mut i = Imports::default();
            i.add(language, said);
            let mut names: Vec<_> = i.names.iter().map(|(n, m)| format!("{n}<{m}")).collect();
            names.extend(i.all.iter().map(|m| format!("*<{m}")));
            names.sort();
            names.join(" ")
        };
        assert_eq!(of("rust", "a::b::C"), "C<b");
        assert_eq!(of("rust", "a::{F, e::*, b::{C, D}}"), "*<e C<b D<b F<a");
        assert_eq!(of("rust", "super::{tools::T, *}"), "*< T<tools");
        assert_eq!(of("python", "from a.b import (C, D)"), "C<b D<b");
        assert_eq!(of("java", "a.b.C"), "C<b");
        assert_eq!(
            of("typescript", "import { A, type B } from './api/index';"),
            "A<api B<api"
        );
        assert_eq!(of("javascript", "import React from 'react'"), "React<react");
    }
}
