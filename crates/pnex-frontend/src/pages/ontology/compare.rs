//! The current query beside a saved one: what both select, what only one does (D1441).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::OntologyQuery;
use pnex_core::ontology::object_set::{ComparePart, CompareQuery, ObjectSetView};

use crate::api;
use crate::api::error_i18n::localize;
use crate::app::Route;
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::modal::Modal;
use crate::components::ui::{FIELD_ERROR, FIELD_LABEL, INPUT, TAB, TAB_ACTIVE, TAB_BAR};

#[component]
pub(super) fn CompareDialog(
    query: OntologyQuery,
    sets: Vec<ObjectSetView>,
    on_close: EventHandler<()>,
) -> Element {
    let mut other = use_signal(|| None::<ObjectSetView>);
    let mut part = use_signal(ComparePart::default);
    let mut page = use_signal(|| 0i64);
    let result = use_resource(move || {
        let left = query.clone();
        async move {
            let request = CompareQuery {
                left,
                right: other()?.query,
                part: part(),
                limit: Some(PAGE_SIZE as u64),
                offset: Some((page() * PAGE_SIZE) as u64),
            };
            Some(read(&request).await)
        }
    });
    let chosen = other().map(|s| s.id).unwrap_or_default();
    let found = result.read().clone().flatten();
    rsx! {
        Modal {
            title: t!("onto-compare").to_string(),
            max_width: "max-w-xl".to_string(),
            on_close: move |_| on_close.call(()),
            div { class: "space-y-4",
                div {
                    label { class: FIELD_LABEL, r#for: "compare-with", {t!("onto-compare-with")} }
                    select {
                        id: "compare-with",
                        class: INPUT,
                        onchange: {
                            let sets = sets.clone();
                            move |e: FormEvent| {
                                other.set(sets.iter().find(|s| s.id == e.value()).cloned());
                                page.set(0);
                            }
                        },
                        option { value: "", selected: chosen.is_empty(), {t!("onto-compare-pick")} }
                        for s in sets.iter() {
                            option {
                                key: "{s.id}",
                                value: "{s.id}",
                                selected: s.id == chosen,
                                "{s.name}"
                            }
                        }
                    }
                }
                match found {
                    Some(Ok((r, titles))) => rsx! {
                        div { class: TAB_BAR, role: "tablist",
                            for (p, label, n) in [
                                (ComparePart::Both, t!("onto-compare-both"), r.both),
                                (ComparePart::OnlyLeft, t!("onto-compare-left"), r.only_left),
                                (ComparePart::OnlyRight, t!("onto-compare-right"), r.only_right),
                            ]
                            {
                                button {
                                    key: "{label}",
                                    r#type: "button",
                                    role: "tab",
                                    aria_selected: part() == p,
                                    class: if part() == p { TAB_ACTIVE } else { TAB },
                                    onclick: move |_| {
                                        part.set(p);
                                        page.set(0);
                                    },
                                    "{label} ({n})"
                                }
                            }
                        }
                        ul { class: "divide-y divide-line",
                            for (id, title) in titles {
                                li { key: "{id}", class: "py-2 text-sm",
                                    Link {
                                        class: "text-signal hover:underline",
                                        to: Route::OntologyObject { id },
                                        "{title}"
                                    }
                                }
                            }
                        }
                        ListPager { count: shown(&r, part()), page }
                    },
                    Some(Err(e)) => rsx! {
                        p { class: FIELD_ERROR, role: "alert", "{e}" }
                    },
                    None => rsx! {},
                }
            }
        }
    }
}

type Found = Result<
    (
        pnex_core::ontology::object_set::CompareResult,
        Vec<(String, String)>,
    ),
    String,
>;

/// The counts, then the titles of the page.
async fn read(request: &CompareQuery) -> Found {
    let r = api::ontology::compare(request)
        .await
        .map_err(|e| localize(&e))?;
    if r.ids.is_empty() {
        return Ok((r, Vec::new()));
    }
    let rows = OntologyQuery {
        ids: r.ids.clone(),
        include_archived: request.left.include_archived || request.right.include_archived,
        limit: Some(PAGE_SIZE as u64),
        ..Default::default()
    };
    let rows = api::ontology::query(&rows)
        .await
        .map_err(|e| localize(&e))?;
    let titles = rows.rows.into_iter().map(|r| (r.object.id, r.object.title));
    Ok((r, titles.collect()))
}

fn shown(r: &pnex_core::ontology::object_set::CompareResult, part: ComparePart) -> i64 {
    match part {
        ComparePart::Both => r.both,
        ComparePart::OnlyLeft => r.only_left,
        ComparePart::OnlyRight => r.only_right,
    }
}
