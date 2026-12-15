//! What the page of the named requests and the `named_request` node of a flow share
//! (pipelines.md D1160–D1239): the tree by folder, the fields of a request, its values
//! and what it gave.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::named_query::{
    HttpMethod, NamedParam, NamedQuery, NamedRequestResult, NamedRequestView, ParamKind, QueryKind,
    QueryMode,
};
use serde_json::Value;

use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, INPUT};

mod fields;
mod target;

pub use fields::{set_kind, set_tables, RequestFields};
pub use target::TargetFields;

/// `SQL`, `GET`, `GraphQL`: what leaves, in one word.
pub fn verb(q: &NamedQuery) -> &'static str {
    match (q.kind, q.request.as_ref().map(|r| r.method)) {
        (QueryKind::Sql, _) => "SQL",
        (QueryKind::Graphql, _) => "GraphQL",
        (_, Some(HttpMethod::Post)) => "POST",
        (_, Some(HttpMethod::Put)) => "PUT",
        (_, Some(HttpMethod::Patch)) => "PATCH",
        (_, Some(HttpMethod::Delete)) => "DELETE",
        _ => "GET",
    }
}

/// What it asks: a connector, or the Tables of the org (D1240).
pub fn system(q: &NamedQuery) -> String {
    if q.on_tables() {
        t!("nr-tables").to_string()
    } else {
        q.connector.clone()
    }
}

/// The verb, doubled by a colour when the request changes something at the other end.
#[component]
pub fn Verb(query: NamedQuery) -> Element {
    let tone = match query.mode {
        QueryMode::Write => "border-warn text-warn-text",
        QueryMode::Read => "border-line-strong text-slate",
    };
    rsx! {
        span { class: "inline-flex w-16 shrink-0 justify-center rounded-md border px-1 font-mono text-xs leading-5 {tone}",
            {verb(&query)}
        }
    }
}

/// One folder of the tree: its subfolders, then its requests.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Folder {
    pub folders: BTreeMap<String, Folder>,
    pub requests: Vec<NamedRequestView>,
}

impl Folder {
    /// A folder exists because a request is in it (D1233).
    pub fn of(all: &[NamedRequestView]) -> Self {
        let mut root = Self::default();
        for r in all {
            let mut at = &mut root;
            for part in r.query.folder.split('/').filter(|p| !p.is_empty()) {
                at = at.folders.entry(part.to_string()).or_default();
            }
            at.requests.push(r.clone());
        }
        root
    }

    fn holds(&self, id: &str) -> bool {
        self.requests.iter().any(|r| r.id == id) || self.folders.values().any(|f| f.holds(id))
    }

    fn count(&self) -> usize {
        self.requests.len() + self.folders.values().map(Self::count).sum::<usize>()
    }
}

#[component]
pub fn RequestTree(
    requests: Vec<NamedRequestView>,
    selected: String,
    /// Every folder open: a search, or few requests.
    open: bool,
    on_pick: EventHandler<String>,
) -> Element {
    rsx! {
        nav { aria_label: t!("nr-title"),
            FolderLevel {
                folder: Folder::of(&requests),
                selected,
                open,
                on_pick,
            }
        }
    }
}

#[component]
fn FolderLevel(
    folder: Folder,
    selected: String,
    open: bool,
    on_pick: EventHandler<String>,
) -> Element {
    rsx! {
        for (name, sub) in folder.folders {
            details {
                key: "{name}",
                class: "group",
                open: open || sub.holds(&selected),
                summary { class: "flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-sm font-medium text-ink hover:bg-gray-50 focus-visible:outline-2 focus-visible:outline-signal",
                    crate::components::icons::ChevronRight { class: "h-4 w-4 shrink-0 text-slate group-open:rotate-90" }
                    span { class: "min-w-0 wrap-anywhere", "{name}" }
                    span { class: "ml-auto text-xs font-normal text-slate tabular-nums",
                        "{sub.count()}"
                    }
                }
                div { class: "ml-3.5 border-l border-line pl-1.5",
                    FolderLevel {
                        folder: sub.clone(),
                        selected: selected.clone(),
                        open,
                        on_pick,
                    }
                }
            }
        }
        for r in folder.requests {
            button {
                key: "{r.id}",
                r#type: "button",
                aria_current: if r.id == selected { "true" },
                class:
                if r.id == selected {
                    "flex w-full items-center gap-2 rounded-md bg-signal-soft px-2 py-1.5 text-left text-sm text-ink focus-visible:outline-2 focus-visible:outline-signal"
                } else {
                    "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm text-ink hover:bg-gray-50 focus-visible:outline-2 focus-visible:outline-signal"
                },
                onclick: {
                    let id = r.id.clone();
                    move |_| on_pick.call(id.clone())
                },
                Verb { query: r.query.clone() }
                span { class: "min-w-0 wrap-anywhere", "{r.query.name}" }
                if let Some(pack) = &r.pack {
                    span { class: "ml-auto shrink-0 text-xs text-slate", "{pack}" }
                }
            }
        }
    }
}

pub fn kind_label(k: ParamKind) -> String {
    match k {
        ParamKind::Text => t!("nr-param-text"),
        ParamKind::Integer => t!("nr-param-integer"),
        ParamKind::Number => t!("nr-param-number"),
        ParamKind::Date => t!("nr-param-date"),
        ParamKind::Timestamp => t!("nr-param-timestamp"),
        ParamKind::Uuid => "UUID".into(),
        ParamKind::Choice => t!("nr-param-choice"),
        ParamKind::Json => "JSON".into(),
    }
    .to_string()
}

/// What is missing or wrong in a request being written (`field token` of pnex-core).
pub fn violation_text(violation: &str) -> String {
    let (field, token) = violation.split_once(' ').unwrap_or((violation, ""));
    let (token, name) = token.split_once(':').unwrap_or((token, ""));
    let name = name.to_string();
    let param = field
        .strip_prefix("params.")
        .unwrap_or_default()
        .to_string();
    match (field, token) {
        (_, "unknown_param") => t!("nr-bad-unknown", name: name),
        (_, "json_param") => t!("nr-bad-json-param", name: name),
        (_, "token_in_string") => t!("nr-bad-token"),
        (_, "not_integer") => t!("nr-bad-size"),
        ("name", _) => t!("nr-bad-name"),
        ("folder", _) => t!("nr-bad-folder"),
        ("connector", _) => t!("nr-bad-connector"),
        ("url" | "proxy.url", _) => t!("nr-bad-url"),
        ("auth", _) => t!("nr-bad-auth"),
        ("sql", _) => t!("nr-bad-sql"),
        ("request.path" | "graphql.path", _) => t!("nr-bad-path"),
        ("request.headers", _) => t!("nr-bad-headers"),
        ("graphql.query" | "graphql", _) => t!("nr-bad-graphql"),
        ("records", _) => t!("nr-bad-records"),
        (_, "values") => t!("nr-bad-values", name: param),
        (_, "default") => t!("nr-bad-default", name: param),
        (f, _) if f.starts_with("params.") => t!("nr-bad-param", name: param),
        (f, _) if f.starts_with("paging") => t!("nr-bad-paging"),
        _ => t!("nr-bad-other", field: field.to_string()),
    }
    .to_string()
}

/// What a person typed for a parameter; `None` = nothing given.
pub fn typed(kind: ParamKind, raw: &str) -> Option<Value> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    // The server reads a number or a date in a text as well.
    Some(match kind {
        ParamKind::Json => serde_json::from_str(text).unwrap_or_else(|_| text.into()),
        _ => text.into(),
    })
}

/// A value back as the text of its field.
pub fn raw(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

/// The value of one parameter. `fixed_only`: the caller cannot read a message, so a
/// choice is a list.
#[component]
pub fn ValueField(
    param: NamedParam,
    value: String,
    fixed_only: bool,
    #[props(default)] disabled: bool,
    on_change: EventHandler<String>,
) -> Element {
    let id = format!("nr-value-{}", param.name);
    let hint = match &param.default {
        Some(d) => raw(d),
        None if fixed_only => String::new(),
        None => format!("$msg.payload.{}", param.name),
    };
    let must = !param.optional && param.default.is_none();
    rsx! {
        div {
            label {
                class: "mb-1 flex flex-wrap items-baseline gap-x-2 text-sm text-ink",
                r#for: "{id}",
                span { class: "font-mono wrap-anywhere", "{param.name}" }
                span { class: "text-xs text-slate",
                    "{kind_label(param.kind)}"
                    if must {
                        " · "
                        {t!("nr-required")}
                    }
                }
            }
            if fixed_only && param.kind == ParamKind::Choice {
                select {
                    id: "{id}",
                    class: INPUT,
                    disabled,
                    onchange: move |e| on_change.call(e.value()),
                    option { value: "", selected: value.is_empty(), "—" }
                    for v in param.values.iter() {
                        option { key: "{v}", value: "{v}", selected: *v == value, "{v}" }
                    }
                }
            } else if param.kind == ParamKind::Json {
                textarea {
                    id: "{id}",
                    class: "{INPUT} font-mono",
                    rows: 3,
                    spellcheck: "false",
                    placeholder: "{hint}",
                    disabled,
                    value: "{value}",
                    oninput: move |e| on_change.call(e.value()),
                }
            } else {
                input {
                    id: "{id}",
                    class: INPUT,
                    r#type: if fixed_only && param.kind == ParamKind::Date { "date" } else { "text" },
                    placeholder: "{hint}",
                    disabled,
                    value: "{value}",
                    oninput: move |e| on_change.call(e.value()),
                }
            }
            if !param.description.is_empty() {
                p { class: FIELD_HELP, "{param.description}" }
            }
        }
    }
}

/// What a run gave. `on_more` goes on with a read that stopped.
#[component]
pub fn ResultPanel(
    result: NamedRequestResult,
    busy: bool,
    on_more: EventHandler<String>,
) -> Element {
    let n = result.rows.len() as i64;
    let text = serde_json::to_string_pretty(&result.rows).unwrap_or_default();
    rsx! {
        div { class: "space-y-2", "data-testid": "nr-result",
            div { class: "flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-slate",
                span { class: "font-medium text-ink", {t!("nr-result-rows", n : n)} }
                if let Some(a) = result.affected {
                    span { {t!("nr-result-affected", n : a as i64)} }
                }
                if let Some(s) = result.status {
                    span { class: "font-mono", "{s}" }
                }
                span { class: "tabular-nums", "{result.duration_ms} ms" }
                if result.rolled_back {
                    span { {t!("nr-result-undone")} }
                }
            }
            if result.truncated {
                div { class: "flex flex-wrap items-center gap-2 text-sm text-ink",
                    span { {t!("nr-result-truncated")} }
                    if let Some(next) = result.next.clone() {
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            disabled: busy,
                            onclick: move |_| on_more.call(next.clone()),
                            {t!("nr-result-more")}
                        }
                    } else {
                        span { class: "text-slate", {t!("nr-result-no-next")} }
                    }
                }
            }
            pre { class: "max-h-96 overflow-auto rounded-lg border border-line bg-gray-50 p-3 font-mono text-xs text-ink",
                "{text}"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(id: &str, folder: &str) -> NamedRequestView {
        NamedRequestView {
            id: id.into(),
            pack: None,
            version: Some(1),
            updated_at: None,
            query: NamedQuery {
                name: id.into(),
                folder: folder.into(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn the_tree_follows_the_folders() {
        let all = [view("a", "G/v4/CI"), view("b", "G/v4"), view("c", "")];
        let root = Folder::of(&all);
        assert_eq!(root.requests[0].id, "c");
        let v4 = &root.folders["G"].folders["v4"];
        assert_eq!((v4.requests[0].id.as_str(), v4.count()), ("b", 2));
        assert!(root.folders["G"].holds("a") && !root.folders["G"].holds("c"));
    }

    #[test]
    fn a_value_typed_is_a_text_unless_json_is_asked() {
        assert_eq!(typed(ParamKind::Text, " 12 "), Some("12".into()));
        assert_eq!(typed(ParamKind::Text, "  "), None);
        assert_eq!(typed(ParamKind::Json, "[1]"), Some(serde_json::json!([1])));
        assert_eq!(typed(ParamKind::Json, "$msg.x"), Some("$msg.x".into()));
    }
}
