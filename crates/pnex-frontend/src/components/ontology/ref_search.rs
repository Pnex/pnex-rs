//! An object picked by searching its title: the server searches, a few matches
//! show. An org holds thousands of people and companies, a plain select is cut
//! at the 500 rows of `POST /ontology/query`.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{ObjectView, OntologyQuery, PropertyFilter};
use pnex_core::ontology::TypeSet;
use serde_json::{Map, Value};

use crate::api;
use crate::api::error::ApiError;
use crate::components::icons;
use crate::components::ui::{BTN_SECONDARY_SM, INPUT};

/// Matches shown under the search box.
const SHOWN: usize = 8;

/// One query per type, so each type gets its matches: a filter applied after a
/// query over every type would hide those past the limit.
async fn search(
    types: TypeSet,
    filters: Vec<PropertyFilter>,
    exclude: Option<String>,
    text: String,
) -> Result<Vec<ObjectView>, ApiError> {
    let keys: Vec<Option<String>> = match types {
        TypeSet::Any => vec![None],
        // An empty key is a role no type of the org carries: the server would read
        // it as every type.
        TypeSet::Only(keys) => keys
            .into_iter()
            .filter(|k| !k.is_empty())
            .map(Some)
            .collect(),
    };
    let pages = futures::future::try_join_all(keys.into_iter().map(|type_key| {
        let q = OntologyQuery {
            type_key,
            text: Some(text.clone()).filter(|s| !s.trim().is_empty()),
            filters: filters.clone(),
            // One more: the excluded object may be a match.
            limit: Some(SHOWN as u64 + 1),
            ..Default::default()
        };
        async move { api::ontology::query(&q).await }
    }))
    .await?;
    let mut rows: Vec<ObjectView> = pages
        .into_iter()
        .flat_map(|p| p.rows)
        .map(|r| r.object)
        .filter(|o| Some(&o.id) != exclude.as_ref())
        .collect();
    rows.sort_by_key(|o| o.title.to_lowercase());
    rows.truncate(SHOWN);
    Ok(rows)
}

/// Title of an object known by its id only; `None` while it loads or without one.
fn use_title(id: String) -> Option<String> {
    let found = use_resource(use_reactive!(|id| async move {
        if id.is_empty() {
            return None;
        }
        api::ontology::object(&id)
            .await
            .ok()
            .map(|o| (o.id, o.title))
    }));
    let found = found.read().clone().flatten();
    found.filter(|(i, _)| *i == id).map(|(_, title)| title)
}

/// The title of an object known by its id only; the id until it is read, or when it cannot be.
#[component]
pub fn ObjectTitle(id: String) -> Element {
    let title = use_title(id.clone());
    rsx! {
        span { class: "min-w-0 break-words", {title.unwrap_or(id)} }
    }
}

/// The search box and its matches. `floating` lays the matches over the page.
#[component]
pub fn ObjectSearch(
    label: String,
    types: TypeSet,
    #[props(default)] filters: Vec<PropertyFilter>,
    #[props(default)] exclude: Option<String>,
    #[props(default)] focus: bool,
    #[props(default)] floating: bool,
    on_pick: Callback<ObjectView>,
) -> Element {
    let mut text = use_signal(String::new);
    // The type of each match shows when there can be several.
    let many = !matches!(&types, TypeSet::Only(keys) if keys.len() == 1);
    let found = use_resource(use_reactive!(|types, filters, exclude| async move {
        search(types, filters, exclude, text()).await
    }));
    let list = if floating {
        "absolute inset-x-0 z-20 mt-1 bg-surface shadow-lg"
    } else {
        "mt-1"
    };
    let found = found.read().clone();
    rsx! {
        div { class: "relative",
            input {
                class: INPUT,
                r#type: "search",
                "data-testid": "ref-search",
                "aria-label": "{label}",
                placeholder: t!("common-search-name").to_string(),
                value: "{text}",
                onmounted: move |e| async move {
                    if focus {
                        let _ = e.set_focus(true).await;
                    }
                },
                oninput: move |e| text.set(e.value()),
            }
            match found {
                None => rsx! {},
                Some(Err(e)) => rsx! {
                    p { class: "mt-1 text-xs text-alarm", {crate::api::error_i18n::localize(&e)} }
                },
                Some(Ok(rows)) if rows.is_empty() => rsx! {
                    p { class: "{list} text-xs text-gray-500", {t!("onto-ref-none")} }
                },
                Some(Ok(rows)) => rsx! {
                    ul { class: "{list} border border-gray-200 rounded-lg divide-y divide-gray-100 max-h-56 overflow-y-auto",
                        for o in rows {
                            li { key: "{o.id}",
                                button {
                                    r#type: "button",
                                    class: "flex w-full items-baseline justify-between gap-2 px-3 py-2 text-left text-sm hover:bg-gray-50 focus:bg-gray-50 focus:outline-none",
                                    "data-testid": "ref-option",
                                    onclick: {
                                        let o = o.clone();
                                        move |_| on_pick.call(o.clone())
                                    },
                                    span { class: "min-w-0 wrap-anywhere", "{o.title}" }
                                    if many {
                                        span { class: "shrink-0 text-xs text-gray-500", {super::key_label(&o.type_key)} }
                                    }
                                }
                            }
                        }
                    }
                },
            }
        }
    }
}

/// A form field that holds an object id (empty = none). `chosen` = title of
/// `value` when the caller already has it.
#[component]
pub fn ObjectField(
    label: String,
    types: TypeSet,
    value: String,
    #[props(default)] chosen: Option<String>,
    #[props(default)] filters: Vec<PropertyFilter>,
    #[props(default)] exclude: Option<String>,
    on_change: Callback<String>,
) -> Element {
    let mut picked = use_signal(move || chosen.clone());
    let wanted = if picked.read().is_some() {
        String::new()
    } else {
        value.clone()
    };
    let title = use_title(wanted);
    if value.is_empty() {
        return rsx! {
            ObjectSearch {
                label,
                types,
                filters,
                exclude,
                on_pick: move |o: ObjectView| {
                    picked.set(Some(o.title));
                    on_change.call(o.id);
                },
            }
        };
    }
    rsx! {
        div { class: "flex items-center justify-between gap-2 px-3 py-2 border border-gray-300 rounded-lg text-sm bg-gray-50",
            span { class: "truncate", "data-testid": "ref-chosen",
                {picked().or(title).unwrap_or(value)}
            }
            button {
                r#type: "button",
                class: "shrink-0 text-xs font-medium text-signal-700 hover:underline",
                "aria-label": format!("{}, {}", t!("onto-ref-change"), label),
                onclick: move |_| {
                    picked.set(None);
                    on_change.call(String::new());
                },
                {t!("onto-ref-change")}
            }
        }
    }
}

/// A toolbar button that opens the search over the page; it shows the title of
/// `value`, else `label`. The value stays until another object is picked.
/// `up` opens it above the button, for a bar at the bottom of the page.
#[component]
pub fn ObjectMenu(
    label: String,
    types: TypeSet,
    #[props(default)] value: String,
    testid: String,
    #[props(default)] up: bool,
    on_pick: Callback<ObjectView>,
) -> Element {
    let mut open = use_signal(|| false);
    let title = use_title(value);
    rsx! {
        div {
            class: "relative w-64 max-w-full",
            "data-testid": "{testid}",
            onkeydown: move |e| {
                if open() && e.key() == Key::Named(NamedKey::Escape) {
                    e.stop_propagation();
                    open.set(false);
                }
            },
            button {
                r#type: "button",
                class: "{BTN_SECONDARY_SM} w-full",
                "aria-expanded": "{open}",
                onclick: move |_| open.toggle(),
                span { class: "min-w-0 flex-1 truncate text-left",
                    {title.unwrap_or_else(|| label.clone())}
                }
                icons::ChevronDown { class: "h-4 w-4 shrink-0" }
            }
            if open() {
                div { class:
                    if up {
                        "absolute inset-x-0 bottom-full z-20 mb-1 rounded-lg border border-line bg-surface p-2 shadow-lg"
                    } else {
                        "absolute inset-x-0 z-20 mt-1"
                    },
                    ObjectSearch {
                        label,
                        types,
                        focus: true,
                        floating: !up,
                        on_pick: move |o| {
                            open.set(false);
                            on_pick.call(o);
                        },
                    }
                }
            }
        }
    }
}

/// [`ObjectField`] on one key of a property document, with its label, hint and error.
#[component]
pub fn RefSearch(
    field: String,
    label: String,
    to_type: String,
    doc: Signal<Map<String, Value>>,
    #[props(default)] chosen: Option<String>,
    #[props(default)] hint: Option<String>,
    #[props(default)] error: Option<String>,
) -> Element {
    let mut doc = doc;
    let value = doc
        .read()
        .get(&field)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let hint = hint.filter(|_| !value.is_empty());
    let key = field.clone();
    rsx! {
        div { "data-prop": "{field}",
            label { class: "block text-xs font-medium text-gray-500 mb-1", "{label}" }
            ObjectField {
                label: label.clone(),
                types: TypeSet::Only(vec![to_type]),
                value,
                chosen,
                on_change: move |id: String| {
                    doc.with_mut(|m| {
                        if id.is_empty() {
                            m.remove(&key);
                        } else {
                            m.insert(key.clone(), Value::String(id));
                        }
                    });
                },
            }
            if let Some(h) = hint {
                p { class: "mt-1 text-xs text-gray-500", "{h}" }
            }
            if let Some(e) = error {
                p { class: "mt-1 text-xs text-red-600", "{e}" }
            }
        }
    }
}
