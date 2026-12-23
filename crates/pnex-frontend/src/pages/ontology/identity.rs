//! The *Same entity* tab of an object (ontology-identity.md D1404): the records of one
//! real thing read together. Each fact names the record it comes from, and
//! closing a link takes its record out.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{
    LinkClose, LinkTypeView, LinkView, ObjectTypeView, OntologyQuery, QueryResult,
};
use pnex_core::ontology::{is_identity_link, IDENTITY_REASON, REL_SAME_AS};
use serde_json::Value;

use super::object::{is_filled, other_end, sheet_properties, BTN, SECTION};
use crate::api;
use crate::app::Route;
use crate::components::crud::pager::{page_slice, ListPager, PAGE_SIZE};
use crate::components::ontology::property_input::{prop_label, PropertyValue};
use crate::components::ontology::{key_label, short_time};
use crate::state::toasts;

/// Records read at most.
const RECORDS_MAX: u64 = 100;

/// Every record of the entity `id` is a record of, itself included.
pub async fn records(id: String) -> Option<QueryResult> {
    let q = OntologyQuery {
        ids: vec![id],
        resolve_identity: true,
        with_links: vec![REL_SAME_AS.to_string()],
        limit: Some(RECORDS_MAX),
        ..Default::default()
    };
    api::ontology::query(&q).await.ok()
}

#[component]
pub fn IdentityPanel(
    id: String,
    records: QueryResult,
    type_view: ObjectTypeView,
    link_types: Vec<LinkTypeView>,
    can_write: bool,
    on_changed: Callback<()>,
) -> Element {
    let mut judgements: Vec<LinkView> = records
        .rows
        .iter()
        .flat_map(|r| r.links.iter().cloned())
        .collect();
    judgements.sort_by_key(|l| l.id);
    judgements.dedup_by_key(|l| l.id);
    // Each filled property: its distinct values, and the records that give them.
    // `None` stands for a value the reader may not see.
    let facts: Vec<_> = sheet_properties(&type_view)
        .into_iter()
        .filter_map(|def| {
            let mut values: Vec<(Option<Value>, Vec<String>)> = Vec::new();
            for o in records.rows.iter().map(|r| &r.object) {
                if !is_filled(o, &def.key) {
                    continue;
                }
                let seen = !o.redacted.contains(&def.key);
                let value = o.properties.get(&def.key).filter(|_| seen).cloned();
                match values.iter_mut().find(|(v, _)| *v == value) {
                    Some((_, from)) => from.push(o.title.clone()),
                    None => values.push((value, vec![o.title.clone()])),
                }
            }
            (!values.is_empty()).then_some((def, values))
        })
        .collect();
    let shown = records.rows.len();
    rsx! {
        div { class: "space-y-4", "data-testid": "onto-identity",
            div { class: SECTION,
                h2 { class: "text-base font-semibold text-ink", {t!("onto-identity-records")} }
                p { class: "text-sm text-slate", {t!("onto-identity-help")} }
                if records.count > shown as i64 {
                    p { class: "text-xs text-amber-700",
                        {t!("onto-identity-truncated", shown : shown, count : records.count)}
                    }
                }
                ul { class: "divide-y divide-gray-100 text-sm",
                    for r in records.rows.iter() {
                        li {
                            key: "{r.object.id}",
                            class: "flex flex-wrap items-baseline gap-2 py-2",
                            Link {
                                class: "font-medium text-signal-600 hover:underline wrap-anywhere",
                                to: Route::OntologyObject {
                                    id: r.object.id.clone(),
                                },
                                "{r.object.title}"
                            }
                            if r.object.id == id {
                                span { class: "text-xs text-slate", {t!("onto-identity-this")} }
                            }
                            if let Some(source) = r.object.source_ref.clone() {
                                span { class: "text-xs text-slate wrap-anywhere",
                                    {t!("onto-last-source", source : source)}
                                }
                            }
                        }
                    }
                }
            }
            div { class: SECTION,
                h2 { class: "text-base font-semibold text-ink", {t!("onto-identity-judgements")} }
                ul { class: "divide-y divide-gray-100 text-sm",
                    for l in judgements {
                        Judgement {
                            key: "{l.id}",
                            link: l,
                            can_write,
                            on_changed,
                        }
                    }
                }
            }
            if !facts.is_empty() {
                div { class: SECTION,
                    h2 { class: "text-base font-semibold text-ink", {t!("onto-identity-facts")} }
                    dl { class: "divide-y divide-gray-100 text-sm",
                        for (def, values) in facts {
                            div {
                                key: "{def.key}",
                                class: "grid grid-cols-1 gap-x-4 py-2 sm:grid-cols-[12rem_minmax(0,1fr)]",
                                "data-prop": "{def.key}",
                                dt { class: "text-slate", {prop_label(&def)} }
                                for (i, (value, from)) in values.into_iter().enumerate() {
                                    dd {
                                        key: "{i}",
                                        class: "wrap-anywhere text-ink sm:col-start-2",
                                        if value.is_none() {
                                            span { class: "text-slate", {t!("onto-masked")} }
                                        } else {
                                            PropertyValue { value, def: def.clone() }
                                        }
                                        span { class: "ml-2 text-xs text-slate", {from.join(", ")} }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            RecordLinks { records: records.clone(), link_types }
        }
    }
}

/// Why two records are one entity, and the way to undo it.
#[component]
fn Judgement(link: LinkView, can_write: bool, on_changed: Callback<()>) -> Element {
    let mut busy = use_signal(|| false);
    let id = link.id;
    let reason = link
        .attributes
        .get(IDENTITY_REASON)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    rsx! {
        li { class: "flex flex-wrap items-baseline gap-2 py-2",
            span { class: "font-medium text-ink wrap-anywhere",
                "{link.source.title} = {link.target.title}"
            }
            span { class: "text-slate wrap-anywhere", "{reason}" }
            span { class: "ml-auto text-xs text-slate",
                {t!("onto-since", at : short_time(& link.valid_from))}
            }
            if can_write {
                button {
                    class: BTN,
                    r#type: "button",
                    "data-testid": "onto-identity-undo",
                    disabled: busy(),
                    onclick: move |_| {
                        let done = t!("onto-link-closed").to_string();
                        busy.set(true);
                        spawn(async move {
                            match api::ontology::close_link(id, &LinkClose::default()).await {
                                Ok(_) => {
                                    toasts::success(done);
                                    on_changed.call(());
                                }
                                Err(e) => toasts::error(e),
                            }
                            busy.set(false);
                        });
                    },
                    {t!("onto-identity-undo")}
                }
            }
        }
    }
}

/// The links of every record, each with the record that holds it.
#[component]
fn RecordLinks(records: QueryResult, link_types: Vec<LinkTypeView>) -> Element {
    let page = use_signal(|| 0i64);
    let links = use_resource(use_reactive!(|records| async move {
        let found = futures::future::join_all(records.rows.into_iter().map(|r| async move {
            let links = api::ontology::object_links(&r.object.id, None, None, false).await?;
            Ok::<_, api::error::ApiError>((r.object, links))
        }))
        .await;
        let mut out = Vec::new();
        for f in found {
            let (o, links) = f?;
            out.extend(
                links
                    .into_iter()
                    .filter(|l| !is_identity_link(&l.link_type))
                    .map(|l| (o.clone(), l)),
            );
        }
        out.sort_by(|a, b| a.1.link_type.cmp(&b.1.link_type));
        Ok::<_, api::error::ApiError>(out)
    }));
    let body = match &*links.read() {
        None => rsx! {
            p { class: "text-sm text-slate", {t!("common-loading")} }
        },
        Some(Err(e)) => {
            let msg = api::error_i18n::localize(e);
            rsx! {
                p { class: "text-sm text-alarm", "{msg}" }
            }
        }
        Some(Ok(l)) if l.is_empty() => rsx! {
            p { class: "text-sm text-slate", {t!("onto-no-links")} }
        },
        Some(Ok(l)) => {
            let count = l.len() as i64;
            let rows = page_slice(l, page().clamp(0, (count - 1).max(0) / PAGE_SIZE));
            rsx! {
                ul { class: "divide-y divide-gray-100",
                    for (o, link) in rows {
                        RecordLink {
                            key: "{o.id}-{link.id}",
                            record: o.title,
                            me: o.id,
                            link,
                            link_types: link_types.clone(),
                        }
                    }
                }
                ListPager { count, page }
            }
        }
    };
    rsx! {
        div { class: SECTION, "data-testid": "onto-identity-links",
            h2 { class: "text-base font-semibold text-ink", {t!("onto-identity-links")} }
            {body}
        }
    }
}

#[component]
fn RecordLink(
    link: LinkView,
    me: String,
    record: String,
    link_types: Vec<LinkTypeView>,
) -> Element {
    let (other, label) = other_end(&link, &me, &link_types);
    let kind = key_label(&other.type_key);
    rsx! {
        li { class: "grid grid-cols-1 gap-x-4 py-2 text-sm sm:grid-cols-[12rem_minmax(0,1fr)_10rem_minmax(0,12rem)]",
            span { class: "text-slate", "{label}" }
            Link {
                class: "font-medium text-signal-600 hover:underline wrap-anywhere",
                to: Route::OntologyObject {
                    id: other.id.clone(),
                },
                "{other.title}"
            }
            span { class: "text-slate", "{kind}" }
            span { class: "text-xs text-slate wrap-anywhere", "{record}" }
        }
    }
}
