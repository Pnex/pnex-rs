//! Links of a page (pages.md P6): what it mentions, the pages that mention
//! it, and those that name it without a link, which one click turns into one.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::ObjectRef;
use pnex_core::pages::DocReference;
use uuid::Uuid;

use crate::api;
use crate::api::error::ApiError;
use crate::app::Route;
use crate::components::ontology::key_label;
use crate::components::side_drawer::SideDrawer;

const ENTRY: &str = "font-medium text-ink hover:text-signal hover:underline wrap-anywhere";

/// Where a mentioned object opens: a page in the editor, the rest on its sheet.
pub(super) fn route_of(o: &ObjectRef) -> Route {
    if o.type_key == pnex_core::resources::KIND_DOC {
        Route::Docs {
            id: o.native_id.clone(),
        }
    } else {
        Route::OntologyObject { id: o.id.clone() }
    }
}

#[component]
pub fn LinksPanel(id: Uuid, can_write: bool, on_close: EventHandler<()>) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut error = use_signal(|| Option::<ApiError>::None);
    let mentions = use_resource(move || async move {
        reload();
        api::docs::mentions(id).await
    });
    let backlinks = use_resource(move || async move {
        reload();
        api::docs::backlinks(id).await
    });
    let unlinked = use_resource(move || async move {
        reload();
        api::docs::unlinked_mentions(id).await
    });
    let link = move |source: Uuid| {
        spawn(async move {
            match api::docs::link_mentions(id, source).await {
                Ok(_) => {
                    error.set(None);
                    reload += 1;
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    rsx! {
        SideDrawer {
            title: t!("docs-links").to_string(),
            subtitle: t!("docs-links-hint").to_string(),
            below_bar: true,
            on_close,
            div { class: "space-y-6 p-4 text-sm",
                if let Some(err) = error() {
                    p { class: "text-red-600", role: "alert",
                        {crate::api::error_i18n::localize(&err)}
                    }
                }
                section {
                    Heading { text: t!("docs-links-mentions") }
                    match &*mentions.read() {
                        None => rsx! {
                            Note { text: t!("docs-links-loading") }
                        },
                        Some(Err(e)) => rsx! {
                            Note { text: crate::api::error_i18n::localize(e) }
                        },
                        Some(Ok(list)) if list.is_empty() => rsx! {
                            Note { text: t!("docs-links-mentions-empty") }
                        },
                        Some(Ok(list)) => rsx! {
                            ul { class: "space-y-1.5",
                                for o in list.iter() {
                                    li { key: "{o.id}", class: "flex items-baseline gap-2",
                                        Link { to: route_of(o), class: ENTRY, {o.title.clone()} }
                                        span { class: "shrink-0 text-xs text-slate", {key_label(&o.type_key)} }
                                    }
                                }
                            }
                        },
                    }
                }
                section {
                    Heading { text: t!("docs-links-backlinks") }
                    References {
                        rows: backlinks.read().clone(),
                        empty: t!("docs-links-backlinks-empty"),
                    }
                }
                section {
                    Heading { text: t!("docs-links-unlinked") }
                    References {
                        rows: unlinked.read().clone(),
                        empty: t!("docs-links-unlinked-empty"),
                        on_link: can_write.then(|| Callback::new(link)),
                    }
                }
            }
        }
    }
}

#[component]
fn Heading(text: String) -> Element {
    rsx! {
        h4 { class: "mb-2 text-xs font-semibold text-slate", {text} }
    }
}

#[component]
fn Note(text: String) -> Element {
    rsx! {
        p { class: "text-slate", {text} }
    }
}

/// Pages with the text around their links.
#[component]
pub(crate) fn References(
    rows: Option<Result<Vec<DocReference>, ApiError>>,
    empty: String,
    #[props(default)] on_link: Option<Callback<Uuid>>,
) -> Element {
    let rows = match rows {
        None => {
            return rsx! {
                Note { text: t!("docs-links-loading") }
            }
        }
        Some(Err(e)) => {
            return rsx! {
                Note { text: crate::api::error_i18n::localize(&e) }
            }
        }
        Some(Ok(rows)) => rows,
    };
    if rows.is_empty() {
        return rsx! {
            Note { text: empty }
        };
    }
    rsx! {
        ul { class: "space-y-4",
            for r in rows {
                li { key: "{r.id}",
                    div { class: "flex items-start justify-between gap-3",
                        Link {
                            to: Route::Docs {
                                id: r.id.to_string(),
                            },
                            class: ENTRY,
                            {r.title.clone()}
                        }
                        if let Some(link) = on_link {
                            button {
                                class: "shrink-0 text-xs text-signal-700 hover:underline",
                                aria_label: t!("docs-links-create-in", title : r.title.clone()),
                                onclick: move |_| link.call(r.id),
                                {t!("docs-links-create")}
                            }
                        }
                    }
                    for (i, s) in r.snippets.iter().enumerate() {
                        p {
                            key: "{i}",
                            class: "mt-1 text-slate wrap-anywhere",
                            {s.before.clone()}
                            strong { class: "font-semibold text-ink", {s.highlight.clone()} }
                            {s.after.clone()}
                        }
                    }
                }
            }
        }
    }
}
