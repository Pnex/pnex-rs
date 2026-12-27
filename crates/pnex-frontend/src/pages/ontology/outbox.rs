//! Outbox tab (ontology.md D1061): the consumers that read the org's changes, the types
//! each follows and the changes waiting for it. Members who may write the ontology declare
//! and change them; the server enforces it, the UI only hides the buttons.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{LinkTypeView, ObjectTypeView, OutboxConsumer, OutboxConsumerInput};
use serde_json::{Map, Value};

use crate::api;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{page_slice, ListPager};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ontology::{field_errors, link_label, type_label};
use crate::state::toasts;

use super::schema::DeleteButton;

const INPUT: &str = crate::components::ui::INPUT;
const LABEL: &str = crate::components::ui::FIELD_LABEL;

/// The consumer being declared (`None`) or changed.
#[derive(Clone, PartialEq)]
struct Editing(Option<OutboxConsumer>);

#[component]
pub fn OutboxTab(tabs: Element) -> Element {
    let mut reload = use_signal(|| 0u32);
    let can_write = crate::state::access::can("ontology:write");
    let can_delete = crate::state::access::can("ontology:delete");
    let consumers = use_resource(move || async move {
        let _ = reload();
        api::ontology::outbox_consumers().await
    });
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let links = use_resource(|| async { api::ontology::link_types().await.unwrap_or_default() });
    let (state, all) = match &*consumers.read() {
        None => (None, Vec::new()),
        Some(Ok(r)) => (Some(Ok(())), r.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new()),
    };
    let page = use_signal(|| 0i64);
    let count = all.len() as i64;
    let rows = page_slice(&all, page());
    let mut editing = use_signal(|| None::<Editing>);
    let mut deleting = use_signal(|| None::<String>);
    let known_types: Vec<ObjectTypeView> = types.read().clone().unwrap_or_default();
    let known_links: Vec<LinkTypeView> = links.read().clone().unwrap_or_default();
    let columns = vec![
        Column::new(t!("onto-outbox-consumer").to_string(), |c: &OutboxConsumer| {
            let writes = c.write_back.as_ref().map(|w| w.system.clone());
            rsx! {
                code { class: "font-medium text-gray-900", "{c.key}" }
                if let Some(system) = writes {
                    span {
                        class: "ml-2 text-xs text-gray-500",
                        "data-testid": "outbox-writes-to",
                        {t!("onto-outbox-writes-to", system : system)}
                    }
                }
            }
        }),
        Column::new(t!("onto-outbox-follows").to_string(), move |c: &OutboxConsumer| {
            let follows = follows_label(c, &known_types, &known_links);
            rsx! {
                span { class: "line-clamp-2 text-xs text-gray-600", title: "{follows}", "{follows}" }
            }
        })
        .secondary(),
        Column::new(t!("onto-outbox-pending").to_string(), |c: &OutboxConsumer| {
            let n = if c.pending >= 10_000 {
                "10000+".to_string()
            } else {
                c.pending.to_string()
            };
            rsx! {
                span {
                    class: if c.pending > 0 { "tabular-nums font-medium text-amber-700" } else { "tabular-nums text-gray-500" },
                    "data-testid": "outbox-pending",
                    "{n}"
                }
            }
        }),
        Column::new(t!("common-actions").to_string(), move |c: &OutboxConsumer| {
            let view = c.clone();
            let key = c.key.clone();
            rsx! {
                if can_write {
                    button {
                        class: "text-xs text-gray-700 hover:underline",
                        "data-testid": "outbox-edit",
                        onclick: move |_| editing.set(Some(Editing(Some(view.clone())))),
                        {t!("onto-outbox-edit-btn")}
                    }
                }
                if can_delete {
                    DeleteButton { value: key, on_delete: move |k| deleting.set(Some(k)) }
                }
            }
        })
        .actions(),
    ];
    rsx! {
        ListLayout {
            title: t!("onto-tab-outbox").to_string(),
            tabs,
            subtitle: Some(t!("onto-outbox-subtitle").to_string()),
            can_write,
            add_label: Some(t!("onto-outbox-new").to_string()),
            on_add: move |_| editing.set(Some(Editing(None))),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            ListStates {
                state,
                is_empty: count == 0,
                empty_message: t!("onto-outbox-empty").to_string(),
                DataTable {
                    columns,
                    rows,
                    row_key: RowKey::new(|c: &OutboxConsumer| c.key.clone()),
                }
                ListPager { count, page }
            }
        }
        if let Some(Editing(current)) = editing() {
            ConsumerForm {
                current,
                types: types.read().clone().unwrap_or_default(),
                links: links.read().clone().unwrap_or_default(),
                on_close: move |_| editing.set(None),
                on_saved: move |_| {
                    editing.set(None);
                    reload.with_mut(|r| *r += 1);
                },
            }
        }
        if let Some(key) = deleting() {
            ConfirmDialog {
                title: t!("onto-outbox-delete").to_string(),
                message: t!("onto-outbox-delete-confirm", key : key.clone()).to_string(),
                confirm_label: t!("common-delete").to_string(),
                on_confirm: move |_| {
                    let key = key.clone();
                    spawn(async move {
                        match api::ontology::delete_outbox_consumer(&key).await {
                            Ok(_) => reload.with_mut(|r| *r += 1),
                            Err(e) => toasts::error(e),
                        }
                    });
                    deleting.set(None);
                },
                on_cancel: move |_| deleting.set(None),
            }
        }
    }
}

/// The followed types by their names, objects then links.
fn follows_label(c: &OutboxConsumer, types: &[ObjectTypeView], links: &[LinkTypeView]) -> String {
    let objects = c.object_types.iter().map(|k| {
        types
            .iter()
            .find(|t| &t.def.key == k)
            .map(|t| type_label(&t.def))
            .unwrap_or_else(|| k.clone())
    });
    let link_names = c.link_types.iter().map(|k| {
        let def = links.iter().find(|l| &l.def.key == k).map(|l| &l.def);
        link_label(def, k, false)
    });
    let all: Vec<String> = objects.chain(link_names).collect();
    if all.is_empty() {
        "—".into()
    } else {
        all.join(", ")
    }
}

#[component]
fn ConsumerForm(
    current: Option<OutboxConsumer>,
    types: Vec<ObjectTypeView>,
    links: Vec<LinkTypeView>,
    on_close: Callback<()>,
    on_saved: Callback<()>,
) -> Element {
    let editing = current.is_some();
    let initial = current.clone();
    let mut key = use_signal(|| initial.as_ref().map(|c| c.key.clone()).unwrap_or_default());
    let object_types = use_signal(|| {
        initial
            .as_ref()
            .map(|c| c.object_types.clone())
            .unwrap_or_default()
    });
    let link_types = use_signal(|| {
        initial
            .as_ref()
            .map(|c| c.link_types.clone())
            .unwrap_or_default()
    });
    // The write mapping is set through the API (ontology.md D1069): kept as it is.
    let write_back = initial.as_ref().and_then(|c| c.write_back.clone());
    let revision = initial.map(|c| c.revision).unwrap_or_default();
    let mut busy = use_signal(|| false);
    let mut errors = use_signal(Map::<String, Value>::new);
    let err = move |f: &str| {
        errors
            .read()
            .get(f)
            .and_then(|v| v.as_str())
            .map(|t| crate::api::error_i18n::localize_field(f, t))
    };
    let type_rows: Vec<(String, String)> = types
        .iter()
        .filter(|t| !t.def.native())
        .map(|t| (t.def.key.clone(), type_label(&t.def)))
        .collect();
    let link_rows: Vec<(String, String)> = links
        .iter()
        .map(|l| {
            (
                l.def.key.clone(),
                link_label(Some(&l.def), &l.def.key, false),
            )
        })
        .collect();
    let on_submit = move |_| {
        let input = OutboxConsumerInput {
            key: key().trim().to_string(),
            object_types: object_types(),
            link_types: link_types(),
            write_back: write_back.clone(),
        };
        busy.set(true);
        let revision = revision.clone();
        spawn(async move {
            let res = if editing {
                api::ontology::update_outbox_consumer(&input.key, &revision, &input).await
            } else {
                api::ontology::create_outbox_consumer(&input).await
            };
            busy.set(false);
            match res {
                Ok(_) => on_saved.call(()),
                Err(e) => match field_errors(&e) {
                    Some(f) => errors.set(f),
                    None => toasts::error(e),
                },
            }
        });
    };
    let nothing = object_types.read().is_empty() && link_types.read().is_empty();
    rsx! {
        FormDialog {
            title:
            if editing {
                t!("onto-outbox-edit").to_string()
            } else {
                t!("onto-outbox-new").to_string()
            },
            submit_label:
            if editing {
                t!("common-save").to_string()
            } else {
                t!("common-create").to_string()
            },
            busy: busy(),
            valid: !key().trim().is_empty() && !nothing,
            on_close: move |_| on_close.call(()),
            on_submit,
            div { class: "space-y-3",
                div {
                    label { class: LABEL, r#for: "outbox-key", {t!("onto-outbox-consumer")} }
                    input {
                        id: "outbox-key",
                        class: INPUT,
                        value: "{key}",
                        disabled: editing,
                        placeholder: "erp",
                        oninput: move |e| key.set(e.value()),
                    }
                    p { class: "mt-1 text-xs text-gray-500", {t!("onto-outbox-key-help")} }
                    if let Some(e) = err("key") {
                        p { class: "mt-1 text-xs text-red-600", "{e}" }
                    }
                }
                Checks {
                    title: t!("onto-outbox-object-types").to_string(),
                    rows: type_rows,
                    picked: object_types,
                }
                Checks {
                    title: t!("onto-outbox-link-types").to_string(),
                    rows: link_rows,
                    picked: link_types,
                }
                if nothing {
                    p { class: "text-xs text-gray-500", {t!("onto-outbox-pick-one")} }
                }
            }
        }
    }
}

/// A scrolling list of checkboxes over `picked`.
#[component]
fn Checks(title: String, rows: Vec<(String, String)>, picked: Signal<Vec<String>>) -> Element {
    rsx! {
        fieldset {
            legend { class: LABEL, {title} }
            div { class: "max-h-40 overflow-y-auto rounded-md border border-line px-2",
                for (k, label) in rows {
                    Check {
                        key: "{k}",
                        value: k.clone(),
                        label,
                        picked,
                    }
                }
            }
        }
    }
}

#[component]
fn Check(value: String, label: String, picked: Signal<Vec<String>>) -> Element {
    let checked = picked.read().contains(&value);
    let v = value.clone();
    let toggle = move |_| {
        picked.with_mut(|l| match l.iter().position(|x| *x == v) {
            Some(i) => {
                l.remove(i);
            }
            None => l.push(v.clone()),
        });
    };
    rsx! {
        label { class: "flex items-center gap-3 px-1 py-1.5 text-sm text-ink cursor-pointer",
            input { r#type: "checkbox", checked, onchange: toggle }
            span { class: "min-w-0 truncate", {label} }
            code { class: "ml-auto shrink-0 text-xs text-slate", {value} }
        }
    }
}
