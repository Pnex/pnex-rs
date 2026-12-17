//! Right-drawer panels of the firmware IDE: libraries, PneX API, revisions.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::firmware::LibCatalogItem;

use crate::api;
use crate::components::badges::date_label;
use crate::components::gerbe::Gerbe;
use crate::components::icons;
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::BTN_SECONDARY_SM;

const MENU_ITEM: &str = "w-full text-left px-4 py-2.5 hover:bg-gray-50 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-signal flex flex-col gap-0.5";
/// PneX API snippets: (label key, snippet inserted at the caret).
const API_SNIPPETS: &[(&str, &str)] = &[
    ("firmware-api-add-metric", "pnex.addMetric(\"temp\", \"°C\");\n"),
    ("firmware-api-publish", "pnex.publish(\"temp\", value);\n"),
    (
        "firmware-api-on-command",
        "pnex.onCommand(\"calibrate\", [](JsonVariantConst args) {\n    return true;\n});\n",
    ),
    ("firmware-api-add-output", "pnex.addOutput(5, \"relay1\");\n"),
    ("firmware-api-add-input", "pnex.addInput(12, \"door\", true);\n"),
    ("firmware-api-add-analog", "pnex.addAnalogInput(34, \"light\");\n"),
    (
        "firmware-api-every",
        "static unsigned long last_ms = 0;\nif (millis() - last_ms >= 10000) {\n    last_ms = millis();\n}\n",
    ),
];

/// Catalog libraries of the chip. Picking one adds it to the project's
/// `lib_deps` and inserts its `#include` at the caret.
#[component]
pub(super) fn LibPanel(
    chip: String,
    selected: Signal<Vec<String>>,
    on_include: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let catalog = use_resource(|| async { api::firmware::lib_catalog().await });
    let items: Vec<LibCatalogItem> = match &*catalog.value().read() {
        Some(Ok(all)) => all
            .iter()
            .filter(|e| e.chip_families.is_empty() || e.chip_families.contains(&chip))
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    rsx! {
        SideDrawer {
            title: t!("firmware-menu-lib").to_string(),
            subtitle: t!("firmware-libs-hint").to_string(),
            on_close,
            div { class: "divide-y divide-line",
                for item in items {
                    LibItem {
                        key: "{item.id}",
                        item,
                        selected,
                        on_include,
                    }
                }
            }
        }
    }
}

#[component]
fn LibItem(
    item: LibCatalogItem,
    selected: Signal<Vec<String>>,
    on_include: EventHandler<String>,
) -> Element {
    let mut selected = selected;
    let already = selected.read().contains(&item.id);
    let version = item
        .pio_spec
        .rsplit('@')
        .next()
        .unwrap_or_default()
        .to_string();
    let desc_key = format!("fw-lib-{}", item.id);
    let id = item.id.clone();
    let header = item.header.clone();
    rsx! {
        button {
            class: "{MENU_ITEM} disabled:cursor-default disabled:hover:bg-surface",
            // Already in the project: its chip above the code removes it.
            disabled: already,
            onclick: move |_| {
                selected.with_mut(|v| v.push(id.clone()));
                on_include.call(header.clone());
            },
            span { class: "flex items-center gap-1.5 text-sm text-ink",
                {item.name.clone()}
                span { class: "text-xs text-slate", {version} }
                if already {
                    icons::Check { class: "h-4 w-4 text-green-800" }
                }
            }
            span { class: "text-xs text-slate", {t!(& desc_key)} }
        }
    }
}

/// Selected libraries as removable chips (next to the toolbar menus).
#[component]
pub(super) fn LibChips(selected: Signal<Vec<String>>, readonly: bool) -> Element {
    let mut selected = selected;
    let ids = selected();
    rsx! {
        for id in ids {
            span {
                key: "{id}",
                class: "inline-flex items-center gap-1 h-7 px-2 rounded-full bg-slate-100 text-slate-700 text-xs font-mono",
                {id.clone()}
                if !readonly {
                    button {
                        class: "text-slate-400 hover:text-slate-700",
                        title: t!("firmware-lib-remove"),
                        onclick: move |_| {
                            let target = id.clone();
                            selected.with_mut(|v| v.retain(|x| *x != target));
                        },
                        icons::X { class: "h-3 w-3" }
                    }
                }
            }
        }
    }
}

/// PneX API: picking an entry inserts its snippet at the caret.
#[component]
pub(super) fn ApiPanel(on_insert: EventHandler<String>, on_close: EventHandler<()>) -> Element {
    rsx! {
        SideDrawer { title: t!("firmware-menu-api").to_string(), on_close,
            div { class: "divide-y divide-line",
                for (key, snippet) in API_SNIPPETS.iter().copied() {
                    button {
                        class: MENU_ITEM,
                        onclick: move |_| on_insert.call(snippet.to_string()),
                        span { class: "text-sm text-ink", {t!(key)} }
                        code { class: "truncate font-mono text-xs text-slate",
                            {snippet.lines().next().unwrap_or_default()}
                        }
                    }
                }
            }
        }
    }
}

/// Revision history drawer — any past revision can be loaded into the
/// editor as a local draft (saving then creates a new revision).
#[component]
pub(super) fn RevisionsDrawer(
    project_id: i64,
    current_revision: i64,
    on_close: Callback<()>,
    on_load: Callback<(String, Vec<String>)>,
) -> Element {
    let revisions = use_resource(move || async move { api::firmware::revisions(project_id).await });
    rsx! {
        SideDrawer {
            title: t!("firmware-revisions-title").to_string(),
            on_close: move |_| on_close.call(()),
            match &*revisions.value().read() {
                Some(Ok(rows)) => rsx! {
                    ul { class: "flex-1 overflow-y-auto divide-y divide-gray-100",
                        for rev in rows.clone() {
                            li { key: "{rev.id}", class: "px-4 py-3 space-y-1.5",
                                div { class: "flex items-center gap-2",
                                    span { class: "text-sm font-semibold text-gray-900",
                                        {format!("r{}", rev.revision_number)}
                                    }
                                    if rev.revision_number == current_revision {
                                        span { class: "inline-flex items-center px-2 py-0.5 rounded-full text-xs font-medium bg-green-100 text-green-800",
                                            {t!("firmware-revision-current")}
                                        }
                                    }
                                    span { class: "text-xs text-gray-500 ml-auto", {date_label(&rev.created_at)} }
                                }
                                if let Some(note) = &rev.note {
                                    p { class: "text-xs text-gray-600", {note.clone()} }
                                }
                                if !rev.lib_deps.is_empty() {
                                    p { class: "text-xs text-gray-500 font-mono", {rev.lib_deps.join(", ")} }
                                }
                                button {
                                    class: BTN_SECONDARY_SM,
                                    onclick: move |_| on_load.call((rev.main_cpp.clone(), rev.lib_deps.clone())),
                                    {t!("firmware-revision-load")}
                                }
                            }
                        }
                    }
                },
                Some(Err(err)) => rsx! {
                    div { class: "m-4 bg-red-50 border border-red-200 rounded-lg p-3 text-sm text-red-700",
                        {crate::api::error_i18n::localize(err)}
                    }
                },
                None => rsx! {
                    div { class: "flex-1 flex items-center justify-center",
                        Gerbe { size: 36 }
                    }
                },
            }
        }
    }
}
