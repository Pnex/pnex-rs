//! The « References » tab of a detail page (design-system.md D1565): what the thing uses
//! and what uses it, each line opening the other thing at its place.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::references::{Reference, ReferenceDirection, ReferenceKind};

use crate::api::client;
use crate::app::Route;
use crate::components::gerbe::Gerbe;

fn kind_label(kind: ReferenceKind) -> String {
    match kind {
        ReferenceKind::CatalogModel => t!("refs-kind-catalog-model"),
        ReferenceKind::Board => t!("refs-kind-board"),
        ReferenceKind::FirmwareProject => t!("refs-kind-firmware-project"),
        ReferenceKind::Flow => t!("refs-kind-flow"),
        ReferenceKind::Dashboard => t!("refs-kind-dashboard"),
        ReferenceKind::Rule => t!("refs-kind-rule"),
        ReferenceKind::AnnotationLayer => t!("refs-kind-annotation-layer"),
        ReferenceKind::MapPin => t!("refs-kind-map-pin"),
        ReferenceKind::Stream => t!("refs-kind-stream"),
        ReferenceKind::Object => t!("refs-kind-object"),
        ReferenceKind::Environment => t!("refs-kind-environment"),
        ReferenceKind::LlmProvider => t!("refs-kind-llm-provider"),
        ReferenceKind::Skill => t!("refs-kind-skill"),
        ReferenceKind::Prompt => t!("refs-kind-prompt"),
        ReferenceKind::Agent => t!("refs-kind-agent"),
        ReferenceKind::Device => t!("refs-kind-device"),
        ReferenceKind::Function => t!("refs-kind-function"),
    }
    .to_string()
}

/// Where the other thing opens.
fn route(r: &Reference) -> Route {
    let id = r.id.clone();
    match r.kind {
        ReferenceKind::CatalogModel | ReferenceKind::Board => Route::Catalog {},
        ReferenceKind::FirmwareProject => Route::Firmware {},
        ReferenceKind::Flow => Route::Flows { id },
        ReferenceKind::Dashboard => Route::Dashboards {
            id,
            mode: String::new(),
        },
        ReferenceKind::Rule => Route::Rules {},
        ReferenceKind::AnnotationLayer => Route::Annotations {},
        ReferenceKind::MapPin => Route::Map {},
        ReferenceKind::Stream => Route::Streams {},
        ReferenceKind::Object => Route::OntologyObject { id },
        ReferenceKind::Environment => Route::AgentTooling {
            tab: "environments".into(),
        },
        ReferenceKind::LlmProvider => Route::OrgsCurrent {},
        ReferenceKind::Skill => Route::Skills { id },
        ReferenceKind::Prompt => Route::Prompts { id },
        ReferenceKind::Agent => Route::HostedAgents {},
        ReferenceKind::Device => Route::Devices {},
        ReferenceKind::Function => Route::Functions { id },
    }
}

/// `path`: the references route of the thing, as `/api/v1/devices/7/references`.
#[component]
pub fn ReferencesPanel(path: String) -> Element {
    let refs = use_resource(use_reactive!(|path| async move {
        client::request_all::<Reference>(&path).await
    }));
    let value = refs.value();
    let rows = match &*value.read() {
        None => {
            return rsx! {
                Gerbe {}
            }
        }
        Some(Err(err)) => {
            return rsx! {
                p { class: "text-sm text-red-700", {err.message.clone()} }
            }
        }
        Some(Ok(rows)) => rows.clone(),
    };
    let sections = [
        (
            ReferenceDirection::Uses,
            t!("refs-uses"),
            t!("refs-uses-empty"),
        ),
        (
            ReferenceDirection::UsedBy,
            t!("refs-used-by"),
            t!("refs-used-by-empty"),
        ),
    ];
    rsx! {
        div { class: "space-y-6", "data-testid": "references",
            for (direction, title, empty) in sections {
                section { key: "{title}",
                    h3 { class: "mb-2 text-sm font-semibold text-gray-500", {title} }
                    ul { class: "divide-y divide-line rounded-lg border border-line bg-white",
                        for r in rows.iter().filter(|r| r.direction == direction) {
                            li {
                                key: "{r.kind:?}-{r.id}",
                                class: "flex items-center gap-3 px-4 py-2.5",
                                span { class: "w-40 shrink-0 text-xs text-gray-500",
                                    {kind_label(r.kind)}
                                }
                                Link {
                                    class: "truncate text-sm font-medium text-signal-700 hover:underline",
                                    to: route(r),
                                    {r.name.clone()}
                                }
                            }
                        }
                        if !rows.iter().any(|r| r.direction == direction) {
                            li { class: "px-4 py-3 text-sm text-gray-500", {empty} }
                        }
                    }
                }
            }
        }
    }
}
