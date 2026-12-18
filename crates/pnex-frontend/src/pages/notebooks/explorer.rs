//! What a cell can read: the Tables of the org with their columns and markings, its object
//! types, and the named requests on its Tables. A click writes the name in the cell.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::api::error_i18n::localize;
use crate::components::ontology::type_label;
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{FIELD_ERROR, INPUT};

/// Rows of each list: the search narrows the rest.
const SHOWN_MAX: usize = 50;

/// What was picked, to be written in the language of the cell.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Pick {
    Table(String),
    Column(String),
    Objects(String),
    /// The text of a named request.
    Query(String),
}

const ITEM: &str = "w-full truncate rounded-md px-2 py-1 text-left text-sm text-ink hover:bg-gray-100 disabled:opacity-60";

#[component]
pub(super) fn Explorer(
    /// Whether a cell can receive a name.
    can_insert: bool,
    /// Whether a profile can be added to the notebook and run now.
    can_profile: bool,
    on_pick: EventHandler<Pick>,
    on_profile: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let mut search = use_signal(String::new);
    let mut open = use_signal(|| None::<String>);
    let tables = use_resource(|| api::pipelines::tables(""));
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let requests = use_resource(|| async {
        let all = api::named_requests::list("", "", "").await;
        all.unwrap_or_default()
    });
    let term = pnex_core::fold::fold(search.read().trim());
    let fits = |name: &str| pnex_core::fold::fold(name).contains(&term);
    let found: Vec<_> = match &*tables.read() {
        Some(Ok(all)) => all
            .iter()
            .filter(|d| fits(&d.name))
            .take(SHOWN_MAX)
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    let failed = match &*tables.read() {
        Some(Err(e)) => Some(localize(e)),
        _ => None,
    };
    let objects: Vec<(String, String)> = types
        .read()
        .iter()
        .flatten()
        .map(|t| (t.def.key.clone(), type_label(&t.def)))
        .filter(|(key, label)| fits(key) || fits(label))
        .take(SHOWN_MAX)
        .collect();
    let asked: Vec<(String, String, String)> = requests
        .read()
        .iter()
        .flatten()
        .filter(|r| r.query.on_tables() && !r.query.sql.is_empty())
        .filter(|r| fits(&r.query.name))
        .take(SHOWN_MAX)
        .map(|r| (r.id.clone(), r.query.name.clone(), request_text(&r.query)))
        .collect();
    rsx! {
        SideDrawer {
            title: t!("nb-explorer").to_string(),
            on_close: move |_| on_close.call(()),
            div { class: "space-y-5 p-4",
                input {
                    class: INPUT,
                    r#type: "search",
                    aria_label: t!("common-search-name").to_string(),
                    placeholder: t!("common-search-name").to_string(),
                    value: "{search}",
                    oninput: move |e| search.set(e.value()),
                }
                if !can_insert {
                    p { class: "text-sm text-slate", {t!("nb-explorer-pick-cell")} }
                }
                if let Some(e) = failed {
                    p { class: FIELD_ERROR, role: "alert", "{e}" }
                }
                section {
                    h3 { class: "mb-1 text-sm font-semibold text-ink", {t!("nb-explorer-tables")} }
                    if found.is_empty() && tables.read().is_some() {
                        p { class: "text-sm text-slate", {t!("nb-explorer-none")} }
                    }
                    for d in found {
                        div { key: "{d.id}",
                            div { class: "flex items-center gap-1",
                                button {
                                    class: ITEM,
                                    r#type: "button",
                                    disabled: !can_insert,
                                    title: t!("nb-explorer-insert").to_string(),
                                    onclick: {
                                        let name = d.name.clone();
                                        move |_| on_pick.call(Pick::Table(name.clone()))
                                    },
                                    "{d.name}"
                                }
                                for m in d.markings.iter() {
                                    span {
                                        key: "{m}",
                                        class: "shrink-0 rounded-full border border-line px-2 py-0.5 text-xs text-slate",
                                        title: t!("nb-explorer-marking", marking : m.clone()).to_string(),
                                        "{m}"
                                    }
                                }
                                button {
                                    class: "shrink-0 rounded-md px-2 py-1 text-xs text-slate hover:bg-gray-100",
                                    r#type: "button",
                                    aria_expanded: open() == Some(d.id.clone()),
                                    onclick: {
                                        let id = d.id.clone();
                                        move |_| {
                                            let shown = open() == Some(id.clone());
                                            open.set((!shown).then(|| id.clone()));
                                        }
                                    },
                                    {t!("nb-explorer-columns", count : d.columns.len())}
                                }
                            }
                            if open() == Some(d.id.clone()) {
                                for c in d.columns.clone() {
                                    button {
                                        key: "{c.name}",
                                        class: "{ITEM} pl-6",
                                        r#type: "button",
                                        disabled: !can_insert,
                                        onclick: {
                                            let name = c.name.clone();
                                            move |_| on_pick.call(Pick::Column(name.clone()))
                                        },
                                        "{c.name} "
                                        span { class: "text-xs text-slate", "{c.data_type}" }
                                    }
                                }
                                button {
                                    class: "ml-6 mt-1 text-xs text-slate underline underline-offset-2 hover:text-ink disabled:opacity-60",
                                    r#type: "button",
                                    disabled: !can_profile,
                                    onclick: {
                                        let name = d.name.clone();
                                        move |_| on_profile.call(name.clone())
                                    },
                                    {t!("nb-explorer-profile")}
                                }
                            }
                        }
                    }
                }
                section {
                    h3 { class: "mb-1 text-sm font-semibold text-ink", {t!("nb-explorer-objects")} }
                    for (type_key, label) in objects {
                        button {
                            key: "{type_key}",
                            class: ITEM,
                            r#type: "button",
                            disabled: !can_insert,
                            onclick: {
                                let type_key = type_key.clone();
                                move |_| on_pick.call(Pick::Objects(type_key.clone()))
                            },
                            "{label} "
                            span { class: "font-mono text-xs text-slate", "{type_key}" }
                        }
                    }
                }
                if !asked.is_empty() {
                    section {
                        h3 { class: "mb-1 text-sm font-semibold text-ink",
                            {t!("nb-explorer-requests")}
                        }
                        for (id, name, text) in asked {
                            button {
                                key: "{id}",
                                class: ITEM,
                                r#type: "button",
                                disabled: !can_insert,
                                title: "{text}",
                                onclick: move |_| on_pick.call(Pick::Query(text.clone())),
                                "{name}"
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Its SQL with the default values. A parameter without one stays written `{{name}}`.
fn request_text(q: &pnex_core::named_query::NamedQuery) -> String {
    q.filled(&serde_json::Map::new())
        .unwrap_or_else(|_| q.sql.clone())
}
