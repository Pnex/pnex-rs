//! `/ontology` — the generic explorer of the ontology (ontology.md D186):
//! objects by type (search, property-aware creation), types and link
//! types (the schema), packs and the YAML as-code round trip. The
//! specialised pages (devices, media…) stay; they are views of system
//! types and link here through their object page.

mod actions_editor;
mod chart;
mod compare;
pub(crate) mod conversions;
mod counts;
mod explore;
mod export;
mod identity;
pub mod object;
mod observations;
mod outbox;
pub mod packs;
pub mod profile_capture;
mod reaction;
pub mod schema;
mod session;
pub mod type_editor;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{ObjectInput, ObjectTypeView, ObjectView, OntologyQuery, QueryRow};
use pnex_core::ontology::ActionDef;
use serde_json::{Map, Value};

use crate::api;
use crate::app::Route;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::modal::Modal;
use crate::components::ontology::property_input::PropertyInput;
use crate::components::ontology::{short_time, type_label, type_label_of, TypeIcon};
use crate::state::{org, toasts};

pub use object::OntologyObject;
pub use type_editor::OntologyType;

use crate::components::ui::{TAB as TAB_IDLE, TAB_ACTIVE, TAB_BAR};

#[component]
pub fn Ontology(tab: String, type_key: String, filter: String) -> Element {
    let tab = if tab.is_empty() {
        "objects".to_string()
    } else {
        tab
    };
    let navigator = use_navigator();
    let tabs = [
        ("objects", t!("onto-tab-objects")),
        ("schema", t!("onto-tab-schema")),
        ("links", t!("onto-link-types")),
        ("packs", t!("onto-tab-packs")),
        ("outbox", t!("onto-tab-outbox")),
    ];
    let bar = rsx! {
        div { class: TAB_BAR, role: "tablist",
            for (key, label) in tabs {
                button {
                    key: "{key}",
                    r#type: "button",
                    role: "tab",
                    "data-tab": "{key}",
                    class: if tab == key { TAB_ACTIVE } else { TAB_IDLE },
                    aria_selected: tab == key,
                    onclick: move |_| {
                        navigator
                            .push(Route::Ontology {
                                tab: key.to_string(),
                                type_key: String::new(),
                                filter: String::new(),
                            });
                    },
                    "{label}"
                }
            }
        }
    };
    rsx! {
        div {
            if org::current().is_none() {
                p { class: "text-gray-500 text-center py-12", {t!("orgs-empty")} }
            } else if tab == "schema" {
                schema::SchemaTab { tabs: bar }
            } else if tab == "links" {
                schema::LinkTypesTab { tabs: bar }
            } else if tab == "packs" {
                packs::PacksTab { tabs: bar }
            } else if tab == "outbox" {
                outbox::OutboxTab { tabs: bar }
            } else {
                ObjectsTab {
                    initial_type: type_key,
                    initial_filter: filter,
                    tabs: bar,
                }
            }
        }
    }
}

#[component]
fn ObjectsTab(initial_type: String, initial_filter: String, tabs: Element) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut page = use_signal(|| 0i64);
    let mut base = use_signal(move || OntologyQuery {
        type_key: Some(initial_type.clone()).filter(|t| !t.is_empty()),
        filters: explore::filter_of(&initial_filter).into_iter().collect(),
        ..Default::default()
    });
    let type_key = use_memo(move || base.read().type_key.clone().unwrap_or_default());
    // A saved query starts from its own type: the others do not carry over.
    let mut pick_type = move |key: String| {
        base.set(OntologyQuery {
            type_key: Some(key).filter(|t| !t.is_empty()),
            ..Default::default()
        });
        page.set(0);
    };
    let search = use_signal(String::new);
    // D218: own label filter ("name" or "name:value").
    let filter_label = use_signal(String::new);
    let mut ticked = use_signal(std::collections::HashSet::<String>::new);
    // What is ticked must be in view: another query starts over.
    use_effect(move || {
        let _ = (base.read(), search.read(), filter_label.read(), page());
        ticked.write().clear();
    });
    let mut creating = use_signal(|| false);
    let can_write = crate::state::access::can("ontology:write");
    let navigator = use_navigator();

    let types = use_resource(move || async move { api::ontology::types().await });
    let list = use_resource(move || {
        let q = OntologyQuery {
            limit: Some(PAGE_SIZE as u64),
            offset: Some((page() * PAGE_SIZE) as u64),
            ..explore::effective(&base.read(), &search.read(), &filter_label.read())
        };
        async move {
            let _ = reload();
            api::ontology::query(&q).await
        }
    });
    let links = use_resource(|| async { api::ontology::link_types().await.unwrap_or_default() });
    let all_links = links.read().clone().unwrap_or_default();
    let all_types: Vec<ObjectTypeView> = types
        .read()
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .cloned()
        .unwrap_or_default();
    let mut acting = use_signal(|| None::<(ActionDef, Vec<(String, String)>)>);
    let (state, is_empty, count, rows) = match &*list.read() {
        None => (None, false, 0, Vec::new()),
        Some(Ok(r)) => (Some(Ok(())), r.rows.is_empty(), r.count, r.rows.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), false, 0, Vec::new()),
    };
    let selected = all_types.iter().find(|t| t.def.key == type_key()).cloned();
    // Types the user may create objects of, offered by the picker when the
    // filter has none selected.
    let creatable: Vec<ObjectTypeView> = all_types
        .iter()
        .filter(|t| !t.def.native())
        .cloned()
        .collect();
    let selected_creatable = selected.clone().filter(|t| !t.def.native());
    let label_types = all_types.clone();
    let chosen: Vec<&QueryRow> = rows
        .iter()
        .filter(|r| ticked.read().contains(&r.object.id))
        .collect();
    let first = chosen.first().map(|r| r.object.type_key.clone());
    // An action belongs to one type: none to offer on a mix.
    let actions: Vec<ActionDef> = first
        .filter(|t| can_write && chosen.iter().all(|r| r.object.type_key == *t))
        .and_then(|t| all_types.iter().find(|v| v.def.key == t))
        .map(|v| v.def.actions.clone())
        .unwrap_or_default();
    let targets: Vec<(String, String)> = chosen
        .iter()
        .map(|r| (r.object.id.clone(), r.object.title.clone()))
        .collect();
    let columns = vec![
        Column::new(t!("onto-col-title").to_string(), |r: &QueryRow| {
            rsx! {
                span { class: "font-medium text-gray-900", "{r.object.title}" }
            }
        }),
        Column::new(t!("onto-col-type").to_string(), move |r: &QueryRow| {
            let label = type_label_of(&label_types, &r.object.type_key);
            rsx! {
                span { class: "text-sm text-gray-700", "{label}" }
            }
        }),
        Column::new(t!("onto-col-updated").to_string(), |r: &QueryRow| {
            let at = short_time(&r.object.updated_at);
            rsx! {
                span { class: "text-xs text-gray-500", "{at}" }
            }
        })
        .secondary(),
    ];

    rsx! {
        ListLayout {
            title: t!("nav-ontology").to_string(),
            subtitle: Some(t!("onto-subtitle").to_string()),
            tabs,
            can_write,
            add_label: Some(t!("onto-new-object").to_string()),
            on_add: move |_| creating.set(true),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            FilterBar {
                select {
                    class: "px-3 py-2 border border-gray-300 rounded-lg text-sm bg-white",
                    "data-testid": "onto-type-filter",
                    aria_label: t!("onto-col-type"),
                    onchange: move |e| pick_type(e.value()),
                    option { value: "", selected: type_key().is_empty(), {t!("onto-all-types")} }
                    for t in all_types.iter() {
                        option {
                            key: "{t.def.key}",
                            value: "{t.def.key}",
                            selected: t.def.key == type_key(),
                            {type_label(&t.def)}
                        }
                    }
                }
                SearchInput {
                    page,
                    placeholder: t!("onto-search").to_string(),
                    value: search,
                    on_submit: move |_| {
                        page.set(0);
                        reload.with_mut(|r| *r += 1);
                    },
                }
                LabelFilterInput {
                    placeholder: t!("resources-label-filter-placeholder").to_string(),
                    value: filter_label,
                    on_submit: move |_| {
                        page.set(0);
                        reload.with_mut(|r| *r += 1);
                    },
                }
            }
            explore::SavedQueries {
                base,
                search,
                label: filter_label,
                page,
            }
            explore::ExploreBar {
                base,
                page,
                run: explore::effective(&base.read(), &search.read(), &filter_label.read()),
                types: all_types.clone(),
                links: all_links,
            }
            ExportBar {
                query: explore::effective(&base.read(), &search.read(), &filter_label.read()),
                selected: ticked,
                count,
                types: all_types.clone(),
                actions,
                on_act: move |a: ActionDef| acting.set(Some((a, targets.clone()))),
            }
            ListStates {
                state,
                is_empty,
                empty_message: t!("onto-objects-empty").to_string(),
                div { class: "relative",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|r: &QueryRow| r.object.id.clone()),
                        selected: Some(ticked),
                        on_row_click: move |id: String| {
                            navigator.push(Route::OntologyObject { id });
                        },
                    }
                    ListPager { count, page }
                }
            }
            if let Some((action, objects)) = acting() {
                crate::components::ontology::batch_action::BatchActionDialog {
                    action,
                    objects,
                    on_close: move |ran: bool| {
                        acting.set(None);
                        if ran {
                            ticked.write().clear();
                            reload.with_mut(|r| *r += 1);
                        }
                    },
                }
            }
            if creating() {
                if let Some(t) = selected_creatable.clone() {
                    ObjectForm {
                        type_view: t,
                        initial: None,
                        on_close: move |_| creating.set(false),
                        on_saved: move |o: ObjectView| {
                            creating.set(false);
                            navigator.push(Route::OntologyObject { id: o.id });
                        },
                    }
                } else {
                    TypePicker {
                        types: creatable.clone(),
                        on_close: move |_| creating.set(false),
                        on_pick: move |key: String| pick_type(key),
                    }
                }
            }
        }
    }
}

/// Runs an action on the ticked objects; exports them, or every object of the query.
#[component]
fn ExportBar(
    query: OntologyQuery,
    selected: Signal<std::collections::HashSet<String>>,
    count: i64,
    types: Vec<ObjectTypeView>,
    actions: Vec<ActionDef>,
    on_act: EventHandler<ActionDef>,
) -> Element {
    let mut busy = use_signal(|| false);
    let n = selected.read().len();
    let query = match n {
        0 => query,
        _ => OntologyQuery {
            ids: selected.read().iter().cloned().collect(),
            include_archived: query.include_archived,
            ..Default::default()
        },
    };
    rsx! {
        div { class: "mb-3 flex flex-wrap items-center gap-3 text-sm text-slate",
            button {
                r#type: "button",
                class: crate::components::ui::BTN_SECONDARY_SM,
                "data-testid": "onto-export",
                disabled: busy() || count == 0,
                onclick: move |_| {
                    let (query, types) = (query.clone(), types.clone());
                    let head = [
                        "id".to_string(),
                        t!("onto-col-type").to_string(),
                        t!("onto-col-title").to_string(),
                    ];
                    busy.set(true);
                    spawn(async move {
                        match export::csv(&query, &head, &types).await {
                            Ok(csv) => {
                                crate::util::save_blob("objects.csv", csv.as_bytes());
                            }
                            Err(e) => toasts::error(e),
                        }
                        busy.set(false);
                    });
                },
                if n > 0 {
                    {t!("onto-export-selected", n : n)}
                } else {
                    {t!("onto-export-all")}
                }
            }
            for a in actions {
                button {
                    key: "{a.key}",
                    r#type: "button",
                    class: crate::components::ui::BTN_SECONDARY_SM,
                    "data-testid": "onto-batch-{a.key}",
                    onclick: {
                        let a = a.clone();
                        move |_| on_act.call(a.clone())
                    },
                    {
                        t!(
                            "onto-batch-run", action : crate ::components::ontology::tr(& a.name, & a
                            .names), n : n
                        )
                    }
                }
            }
            if n == 0 && count > export::EXPORT_MAX {
                span { {t!("onto-export-limit", n : export::EXPORT_MAX)} }
            }
        }
    }
}

/// First step of "New object" when no creatable type is selected: what to create.
#[component]
fn TypePicker(
    types: Vec<ObjectTypeView>,
    on_close: Callback<()>,
    on_pick: Callback<String>,
) -> Element {
    let navigator = use_navigator();
    rsx! {
        Modal {
            title: t!("onto-pick-type").to_string(),
            max_width: "max-w-md".to_string(),
            on_close: move |_| on_close.call(()),
            if types.is_empty() {
                p { class: "text-sm text-gray-600 mb-3", {t!("onto-pick-type-empty")} }
                button {
                    r#type: "button",
                    class: "px-3 py-2 rounded-lg text-sm bg-signal-600 text-white",
                    onclick: move |_| {
                        on_close.call(());
                        navigator
                            .push(Route::Ontology {
                                tab: "packs".to_string(),
                                type_key: String::new(),
                                filter: String::new(),
                            });
                    },
                    {t!("onto-pick-type-packs")}
                }
            }
            div { class: "grid grid-cols-2 gap-2",
                // A blocked type makes no new object (D1447).
                for t in types
                    .into_iter()
                    .filter(|t| {
                        !t.def.lifecycle.blocked(crate::components::ontology::lifecycle::today())
                    })
                {
                    TypePickerItem { type_view: t, on_pick }
                }
            }
        }
    }
}

#[component]
fn TypePickerItem(type_view: ObjectTypeView, on_pick: Callback<String>) -> Element {
    let key = type_view.def.key.clone();
    let icon = type_view.def.icon.clone();
    let label = type_label(&type_view.def);
    rsx! {
        button {
            r#type: "button",
            "data-testid": "onto-pick-{key}",
            class: "flex items-center gap-2 px-3 py-2 border border-gray-200 rounded-lg text-sm text-left hover:bg-gray-50",
            onclick: move |_| on_pick.call(key.clone()),
            TypeIcon { icon, class: "h-4 w-4 text-gray-500" }
            span { class: "truncate", "{label}" }
        }
    }
}

/// Create (`initial: None`) or edit an object; for a system object only
/// the org's extra properties are editable.
#[component]
pub fn ObjectForm(
    type_view: ObjectTypeView,
    initial: Option<ObjectView>,
    /// The application whose screen opens this form (app-builder.md D511).
    #[props(default)]
    app_id: Option<String>,
    on_close: Callback<()>,
    on_saved: Callback<ObjectView>,
) -> Element {
    let start = initial.clone();
    let mut title = use_signal(move || start.as_ref().map(|o| o.title.clone()).unwrap_or_default());
    let start = initial.clone();
    let doc = use_signal(move || {
        start
            .as_ref()
            .map(|o| o.properties.clone())
            .unwrap_or_default()
    });
    let mut busy = use_signal(|| false);
    let mut errors = use_signal(Map::<String, Value>::new);
    let def = type_view.def.clone();
    let system = def.native();
    let props: Vec<_> = def
        .properties
        .iter()
        .filter(|p| !p.kind.is_temporal())
        // The dates of a history are the server's (crm.md D723).
        .filter(|p| {
            !def.properties
                .iter()
                .filter_map(|d| d.history.as_ref())
                .any(|h| [&h.entered_on, &h.closed_on].contains(&&Some(p.key.clone())))
        })
        // A blocked property takes no first value (D1447): only a value already there shows.
        .filter(|p| {
            !p.lifecycle
                .blocked(crate::components::ontology::lifecycle::today())
                || doc.peek().get(&p.key).is_some_and(|v| !v.is_null())
        })
        .cloned()
        .collect();
    let notes: Vec<(String, pnex_core::ontology::lifecycle::Lifecycle)> =
        std::iter::once((type_label(&def), def.lifecycle.clone()))
            .chain(props.iter().map(|p| {
                (
                    crate::components::ontology::tr(&p.name, &p.names),
                    p.lifecycle.clone(),
                )
            }))
            .filter(|(_, l)| {
                matches!(
                    l,
                    pnex_core::ontology::lifecycle::Lifecycle::Deprecated { .. }
                )
            })
            .collect();
    let title_label = t!("onto-title");
    let heading = if initial.is_some() {
        t!("onto-edit-object")
    } else {
        t!("onto-new-typed", kind : type_label(& def))
    };
    let local_check = move || {
        let props_def = def.properties.clone();
        pnex_core::ontology::schema::check_values(&props_def, &doc.read())
    };

    rsx! {
        FormDialog {
            title: heading.to_string(),
            submit_label: t!("common-save").to_string(),
            busy: busy(),
            valid: system || !title().trim().is_empty(),
            max_width: "max-w-xl".to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: move |_| {
                // Same validation as the server, before the round trip.
                if let Err((f, tok)) = local_check() {
                    errors.set(Map::from_iter([(f, Value::String(tok))]));
                    return;
                }
                let input = ObjectInput {
                    type_key: type_view.def.key.clone(),
                    title: title().trim().to_string(),
                    properties: doc.read().clone(),
                    expected_version: initial.as_ref().map(|o| o.version),
                };
                let id = initial.as_ref().map(|o| o.id.clone());
                let app = app_id.clone();
                busy.set(true);
                spawn(async move {
                    let res = match id {
                        Some(id) => {
                            api::ontology::update_object_via(&id, &input, app.as_deref()).await
                        }
                        None => {
                            api::ontology::create_object_via(&input, app.as_deref())
                                .await
                                .map(|o| api::ontology::Saved::Written(Box::new(o)))
                        }
                    };
                    busy.set(false);
                    match res {
                        Ok(api::ontology::Saved::Written(o)) => on_saved.call(*o),
                        Ok(api::ontology::Saved::Proposed(_)) => {
                            toasts::info(t!("onto-object-proposed"));
                            on_close.call(());
                        }
                        Err(e) => {
                            if let Some(fields) = crate::components::ontology::field_errors(&e) {
                                errors.set(fields);
                            } else {
                                toasts::error(e);
                            }
                        }
                    }
                });
            },
            div { class: "space-y-3",
                for (name, value) in notes {
                    crate::components::ontology::lifecycle::LifecycleNote { key: "{name}", name, value }
                }
                if !system {
                    div {
                        label { class: "block text-xs font-medium text-gray-500 mb-1",
                            "{title_label} *"
                        }
                        input {
                            class: "w-full px-3 py-2 border border-gray-300 rounded-lg text-sm",
                            "data-testid": "onto-object-title",
                            value: "{title}",
                            oninput: move |e| title.set(e.value()),
                        }
                    }
                }
                for p in props {
                    PropertyInput {
                        key: "{p.key}",
                        error: errors
                            .read()
                            .get(&p.key)
                            .and_then(|v| v.as_str())
                            .map(|t| crate::api::error_i18n::localize_field(&p.key, t)),
                        def: p.clone(),
                        doc,
                    }
                }
            }
        }
    }
}
