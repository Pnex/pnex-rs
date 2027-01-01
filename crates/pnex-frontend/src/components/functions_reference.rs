//! Searchable reference modal for the function languages — opens from
//! the editor toolbar ("Insert a snippet" = insert mode: clicking a row
//! inserts its snippet at the caret). Content reflects what the runtimes
//! ACTUALLY expose: Starlark = Standard dialect + `json` module only (no
//! math), JS = QuickJS globals + the console shim, Luau = its libraries + `json`.

use crate::components::ui::INPUT;
use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::FunctionLanguage;

/// (signature shown, description i18n key suffix, snippet inserted on +)
/// Flat table: group title keys live in [`GROUPS`], one row per entry.
type ItemsTable = &'static [(&'static str, &'static str, &'static str)];
type GroupsTable = &'static [(&'static str, usize, usize)];

const STARLARK_ITEMS: ItemsTable = &[
    ("inputs[\"nom\"]", "in", "inputs[\"nom\"]"),
    ("msg", "msg", "msg"),
    ("return {\"out\": 1}", "return", "return {\"out\": 1}"),
    ("len(x)", "len", "len(x)"),
    ("min(a, b) / max(a, b)", "minmax", "max(a, b)"),
    ("abs(x)", "abs", "abs(x)"),
    (
        "int(x) / float(x) / str(x) / bool(x)",
        "convert",
        "float(x)",
    ),
    ("range(n) / range(a, b)", "range", "range(a, b)"),
    ("sorted(x)", "sorted", "sorted(x)"),
    ("any(x) / all(x)", "anyall", "all(x)"),
    ("d.get(k, defaut)", "dget", "d.get(k, defaut)"),
    ("s.split / strip / replace", "sstring", "s.strip()"),
    ("json.encode(x) / json.decode(s)", "json", "json.decode(s)"),
    ("print(...) / fail(message)", "failprint", "fail(message)"),
];

const JS_ITEMS: ItemsTable = &[
    ("inputs.nom / inputs[\"nom\"]", "in", "inputs[\"nom\"]"),
    ("msg", "msg", "msg"),
    ("return { out: 1 }", "return", "return { out: 1 }"),
    ("Math.round / floor / abs", "math", "Math.round(x)"),
    ("Math.min(...) / Math.max(...)", "minmax2", "Math.max(a, b)"),
    ("Number(x) / parseFloat(s)", "convert2", "parseFloat(s)"),
    (
        "Number.isFinite(x) / isNaN(x)",
        "finite",
        "Number.isFinite(x)",
    ),
    (
        "JSON.parse(s) / JSON.stringify(x)",
        "json2",
        "JSON.parse(s)",
    ),
    (
        "Object.keys(o) / Object.entries(o)",
        "object",
        "Object.keys(o)",
    ),
    ("arr.map / filter / find", "array", "arr.filter(f)"),
    ("s.split / trim / replace", "string", "s.trim()"),
    ("Date.now()", "date", "Date.now()"),
    ("console.log(...)", "log", "console.log(x)"),
];

const LUAU_ITEMS: ItemsTable = &[
    ("inputs.nom / inputs[\"nom\"]", "in", "inputs.nom"),
    ("msg", "msg", "msg"),
    ("return { out = 1 }", "return", "return { out = 1 }"),
    ("math.round / floor / abs", "math", "math.round(x)"),
    ("math.min(...) / math.max(...)", "minmax2", "math.max(a, b)"),
    ("tonumber(x) / tostring(x)", "convert2", "tonumber(x)"),
    ("json.decode(s) / json.encode(x)", "json2", "json.decode(s)"),
    (
        "for k, v in t do … end",
        "object",
        "for k, v in t do\n  \nend",
    ),
    ("#t", "len", "#t"),
    (
        "string.split / match / gsub",
        "string",
        "string.split(s, \",\")",
    ),
    ("os.time() / os.date(...)", "date", "os.time()"),
    ("print(...) / error(message)", "failprint", "error(message)"),
];

/// (group title key, item index range in the flat table).
const STARLARK_GROUPS: GroupsTable = &[
    ("functions-ref-group-context", 0, 3),
    ("functions-ref-group-builtins", 3, 10),
    ("functions-ref-group-methods", 10, 12),
    ("functions-ref-group-modules", 12, 14),
];

const JS_GROUPS: GroupsTable = &[
    ("functions-ref-group-context", 0, 3),
    ("functions-ref-group-numbers", 3, 7),
    ("functions-ref-group-json", 7, 10),
    ("functions-ref-group-strings", 10, 13),
];

const LUAU_GROUPS: GroupsTable = &[
    ("functions-ref-group-context", 0, 3),
    ("functions-ref-group-numbers", 3, 6),
    ("functions-ref-group-json", 6, 9),
    ("functions-ref-group-strings", 9, 12),
];

/// Reference content per language — adapted to the actual runtime surface.
pub fn reference_data(lang: FunctionLanguage) -> Vec<RefGroup> {
    let (items, groups): (ItemsTable, GroupsTable) = match lang {
        FunctionLanguage::Starlark => (STARLARK_ITEMS, STARLARK_GROUPS),
        FunctionLanguage::Js => (JS_ITEMS, JS_GROUPS),
        FunctionLanguage::Luau => (LUAU_ITEMS, LUAU_GROUPS),
    };
    groups
        .iter()
        .map(|(title, start, end)| RefGroup {
            title_key: title,
            items: items[*start..*end]
                .iter()
                .map(|(sig, key, snip)| RefItem {
                    sig,
                    desc_key: format!("functions-ref-desc-{key}"),
                    snippet: snip.to_string(),
                })
                .collect(),
        })
        .collect()
}

#[derive(Clone, PartialEq)]
pub struct RefItem {
    pub sig: &'static str,
    pub desc_key: String,
    pub snippet: String,
}

pub struct RefGroup {
    pub title_key: &'static str,
    pub items: Vec<RefItem>,
}

/// Reference "not available" section text (pre-line), per language.
pub fn unavailable_key(lang: FunctionLanguage) -> &'static str {
    match lang {
        FunctionLanguage::Starlark => "functions-ref-unavailable-starlark",
        FunctionLanguage::Js => "functions-ref-unavailable-js",
        FunctionLanguage::Luau => "functions-ref-unavailable-luau",
    }
}

/// (i18n key, host shown, href) of the external doc links.
pub fn doc_links(lang: FunctionLanguage) -> Vec<(&'static str, &'static str, &'static str)> {
    match lang {
        FunctionLanguage::Starlark => vec![
            (
                "functions-ref-link-starlark-spec",
                "github.com/bazelbuild/starlark",
                "https://github.com/bazelbuild/starlark/blob/master/spec.md",
            ),
            (
                "functions-ref-link-mdn",
                "developer.mozilla.org",
                "https://developer.mozilla.org/fr/docs/Web/JavaScript/Reference",
            ),
            (
                "functions-ref-link-quickjs",
                "bellard.org",
                "https://bellard.org/quickjs/",
            ),
        ],
        FunctionLanguage::Luau => vec![(
            "functions-ref-link-luau",
            "luau.org",
            "https://luau.org/library",
        )],
        FunctionLanguage::Js => vec![
            (
                "functions-ref-link-mdn",
                "developer.mozilla.org",
                "https://developer.mozilla.org/fr/docs/Web/JavaScript/Reference",
            ),
            (
                "functions-ref-link-mdn-objects",
                "developer.mozilla.org",
                "https://developer.mozilla.org/fr/docs/Web/JavaScript/Reference/Global_Objects",
            ),
            (
                "functions-ref-link-quickjs",
                "bellard.org",
                "https://bellard.org/quickjs/",
            ),
        ],
    }
}

/// Reference drawer: client-side search, groups, "not available" section, doc
/// links, and a `+` insert button per row. Single language — always the edited
/// function's own (fixed at creation).
#[component]
pub fn FunctionsReference(
    lang: FunctionLanguage,
    oninsert: EventHandler<String>,
    onclose: EventHandler,
) -> Element {
    let mut search = use_signal(String::new);
    let groups = reference_data(lang);
    let unavailable = unavailable_key(lang);
    let links: Vec<(String, &str, &str)> = doc_links(lang)
        .into_iter()
        .map(|(k, h, u)| (k.to_string(), h, u))
        .collect();
    let unavailable_str: &str = unavailable;
    let q = search.read().to_lowercase();
    rsx! {
        crate::components::side_drawer::SideDrawer {
            title: t!("functions-ref-title").to_string(),
            on_close: move |_| onclose.call(()),
            div { class: "sticky top-0 bg-surface px-4 py-3",
                input {
                    class: "{INPUT} w-full h-9",
                    placeholder: t!("functions-ref-search-placeholder"),
                    value: "{search}",
                    oninput: move |ev| search.set(ev.value()),
                }
            }
            div { class: "space-y-4 px-4 pb-4",
                for group in &groups {
                    RefGroupView {
                        title_key: group.title_key.to_string(),
                        items: group.items.clone(),
                        q: q.clone(),
                        oninsert,
                    }
                }
                div { class: "rounded-lg bg-red-50 border border-red-100 p-3",
                    h3 { class: "text-sm font-semibold text-red-900",
                        {t!("functions-ref-unavailable-title")}
                    }
                    p { class: "text-sm text-red-800 whitespace-pre-line", {t!(unavailable_str)} }
                }
                div { class: "pt-2",
                    h3 { class: "text-sm font-semibold text-gray-500",
                        {t!("functions-ref-docs-title")}
                    }
                    for (key, host, href) in &links {
                        a {
                            href: "{href}",
                            target: "_blank",
                            rel: "noopener",
                            class: "flex items-center justify-between py-1.5 text-sm",
                            span { class: "font-medium text-signal-700", {t!(key.as_str())} }
                            span { class: "text-xs text-gray-500", "{host}" }
                        }
                    }
                }
            }
        }
    }
}

/// One group with its (filtered) rows.
#[component]
fn RefGroupView(
    title_key: String,
    items: Vec<RefItem>,
    q: String,
    oninsert: EventHandler<String>,
) -> Element {
    let lower = q.to_lowercase();
    let matches: Vec<(String, String, String)> = items
        .iter()
        .filter(|it| {
            lower.is_empty()
                || it.sig.to_lowercase().contains(&lower)
                || it.desc_key.to_lowercase().contains(&lower)
        })
        .map(|it| (it.sig.to_string(), it.desc_key.clone(), it.snippet.clone()))
        .collect();
    rsx! {
        div {
            h3 { class: "text-sm font-semibold text-gray-500", {t!(title_key.as_str())} }
            div { class: "mt-1.5 divide-y divide-gray-100",
                for (sig, desc, snippet) in matches {
                    div { class: "flex items-center gap-2 py-1.5",
                        div { class: "flex-grow min-w-0",
                            div { class: "font-mono text-sm", "{sig}" }
                            div { class: "text-sm text-gray-600", {t!(desc.as_str())} }
                        }
                        button {
                            class: "h-6 w-6 rounded-md border border-gray-300 text-sm text-signal-700 hover:bg-signal-50 shrink-0",
                            title: "insert",
                            onclick: move |_| oninsert.call(snippet.clone()),
                            "+"
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reference tables must be non-empty for every language.
    #[test]
    fn reference_tables_non_empty() {
        for lang in [
            FunctionLanguage::Js,
            FunctionLanguage::Starlark,
            FunctionLanguage::Luau,
        ] {
            let data = reference_data(lang);
            assert!(!data.is_empty());
            assert!(data.iter().map(|g| g.items.len()).sum::<usize>() >= 10);
        }
    }
}
