//! `/voice-id` — voice profiles of the org (media.md §3.12): which persons are
//! enrolled, what each profile needs next, and identification of a clip among
//! every ready profile. A row opens the profile in the drawer: the same panel
//! as the "Voice" tab of the Person object page.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{ObjectView, OntologyQuery};
use pnex_core::voice_id::VoiceProfileView;

use crate::api;
use crate::app::Route;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::modal::Modal;
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{BTN_SECONDARY, BTN_SECONDARY_SM, FIELD_LABEL, INPUT};
use crate::components::voice_id::{
    embedding_models, next_label, passages, VoiceProfilePanel, VoiceStatusMark, VoiceTestBox,
};

/// What the drawer shows.
#[derive(Debug, Clone, PartialEq)]
enum Panel {
    /// The profile of a person: object id, name.
    Person(String, String),
    Identify,
}

#[component]
pub fn VoiceId() -> Element {
    let mut reload = use_signal(|| 0u32);
    let page = use_signal(|| 0i64);
    let mut picking = use_signal(|| false);
    let mut panel = use_signal(|| None::<Panel>);
    let profiles = use_resource(move || async move {
        let _ = reload();
        api::voice_id::list().await
    });
    let (state, all) = match &*profiles.read() {
        None => (None, Vec::new()),
        Some(Ok(v)) => (Some(Ok(())), v.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new()),
    };
    let any_ready = all
        .iter()
        .any(|p| p.status == pnex_core::voice_id::VoiceProfileStatus::Ready);
    let count = all.len() as i64;
    // shortcut: client-side paging, the API returns every profile of the org; page server-side if orgs enrol hundreds.
    let rows: Vec<VoiceProfileView> = all
        .into_iter()
        .skip((page() * PAGE_SIZE) as usize)
        .take(PAGE_SIZE as usize)
        .collect();
    let is_empty = rows.is_empty();
    let names: Vec<(String, String)> = rows
        .iter()
        .map(|p| (p.object_id.clone(), p.person.clone()))
        .collect();
    let columns = vec![
        Column::new(
            t!("voice-col-person").to_string(),
            |p: &VoiceProfileView| {
                rsx! {
                    span { class: "block min-w-32 font-medium text-ink wrap-anywhere", "{p.person}" }
                }
            },
        ),
        Column::new(
            t!("voice-col-status").to_string(),
            |p: &VoiceProfileView| {
                rsx! {
                    VoiceStatusMark { status: p.status }
                }
            },
        ),
        Column::new(t!("voice-col-next").to_string(), |p: &VoiceProfileView| {
            let next = next_label(p);
            rsx! { "{next}" }
        })
        .with_td_class("whitespace-normal"),
        Column::new(
            t!("voice-col-passages").to_string(),
            |p: &VoiceProfileView| {
                let count = passages(p);
                rsx! { "{count}" }
            },
        )
        .with_td_class("text-slate tabular-nums")
        .secondary(),
        Column::new(
            t!("voice-step-consent").to_string(),
            |p: &VoiceProfileView| {
                let day = p.consent_at.get(..10).unwrap_or_default().to_string();
                rsx! { "{day}" }
            },
        )
        .with_td_class("whitespace-nowrap text-slate tabular-nums")
        .secondary(),
    ];
    rsx! {
        ListLayout {
            title: t!("voice-page-title").to_string(),
            // Enrolment (consent) is owners and admins only.
            can_write: crate::state::access::can("voice-id:write"),
            add_label: Some(t!("voice-new").to_string()),
            on_add: move |_| picking.set(true),
            subtitle: Some(t!("voice-page-subtitle").to_string()),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            actions: rsx! {
                button {
                    class: BTN_SECONDARY,
                    r#type: "button",
                    onclick: move |_| panel.set(Some(Panel::Identify)),
                    {t!("voice-identify-title")}
                }
            },
            ListStates {
                state,
                is_empty,
                empty_message: t!("voice-page-empty").to_string(),
                div { class: "relative",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|p: &VoiceProfileView| p.object_id.clone()),
                        on_row_click: move |id: String| {
                            let name = names
                                .iter()
                                .find(|(o, _)| *o == id)
                                .map(|(_, n)| n.clone())
                                .unwrap_or_default();
                            panel.set(Some(Panel::Person(id, name)));
                        },
                    }
                    ListPager { count, page }
                }
            }
            match panel() {
                Some(Panel::Person(id, name)) => rsx! {
                    SideDrawer {
                        key: "{id}",
                        title: name,
                        subtitle: t!("voice-title").to_string(),
                        wide: true,
                        on_close: move |_| panel.set(None),
                        footer: rsx! {
                            Link {
                                class: BTN_SECONDARY_SM,
                                to: Route::OntologyObject {
                                    id: id.clone(),
                                },
                                {t!("voice-open-person")}
                            }
                        },
                        div { class: "p-4",
                            VoiceProfilePanel {
                                object_id: id.clone(),
                                on_changed: move |_| reload.with_mut(|r| *r += 1),
                            }
                        }
                    }
                },
                Some(Panel::Identify) => rsx! {
                    SideDrawer {
                        title: t!("voice-identify-title").to_string(),
                        subtitle: t!("voice-identify-help").to_string(),
                        wide: true,
                        on_close: move |_| panel.set(None),
                        div { class: "p-4",
                            IdentifyPanel { any_ready }
                        }
                    }
                },
                None => rsx! {},
            }
            if picking() {
                PersonPicker {
                    on_close: move |_| picking.set(false),
                    on_pick: move |o: ObjectView| {
                        picking.set(false);
                        panel.set(Some(Panel::Person(o.id, o.title)));
                    },
                }
            }
        }
    }
}

/// Compares a recording with every ready profile of one embedding model.
#[component]
fn IdentifyPanel(any_ready: bool) -> Element {
    let models = use_resource(embedding_models);
    let mut model_id = use_signal(String::new);
    let Some(list) = models.read().clone() else {
        return rsx! {
            p { class: "text-sm text-slate", {t!("common-loading")} }
        };
    };
    if list.is_empty() {
        return rsx! {
            p { class: "text-sm text-warn-text", {t!("err-voice-id-no-model")} }
        };
    }
    if !any_ready {
        return rsx! {
            p { class: "text-sm text-warn-text", {t!("voice-identify-no-profile")} }
        };
    }
    // Nothing picked yet = the first model (no signal write during render).
    let chosen = match model_id() {
        m if m.is_empty() => list[0].id.clone(),
        m => m,
    };
    rsx! {
        div { class: "space-y-4",
            if list.len() > 1 {
                div {
                    label { r#for: "voice-identify-model", class: FIELD_LABEL, {t!("voice-model")} }
                    select {
                        id: "voice-identify-model",
                        class: INPUT,
                        onchange: move |e| model_id.set(e.value()),
                        for m in list.iter() {
                            option { value: "{m.id}", selected: chosen == m.id, "{m.name}" }
                        }
                    }
                }
            }
            {
                rsx! {
                    VoiceTestBox { key: "{chosen}", object_id: None, model_id: Some(chosen.clone()) }
                }
            }
        }
    }
}

/// "New voice profile": pick the person, enrolment continues in the drawer.
#[component]
fn PersonPicker(on_close: Callback<()>, on_pick: Callback<ObjectView>) -> Element {
    let navigator = use_navigator();
    // One row is enough to know whether the org has people at all.
    let persons = use_resource(|| async {
        let q = OntologyQuery {
            type_key: Some(crate::state::roles::type_key(
                pnex_core::ontology::roles::PERSON,
            )),
            limit: Some(1),
            ..Default::default()
        };
        api::ontology::query(&q).await
    });
    let nobody = matches!(&*persons.read(), Some(Ok(r)) if r.rows.is_empty());
    rsx! {
        Modal {
            title: t!("voice-pick-person").to_string(),
            max_width: "max-w-md".to_string(),
            on_close: move |_| on_close.call(()),
            if nobody {
                p { class: "text-sm text-gray-600 mb-3", {t!("voice-pick-person-empty")} }
                button {
                    r#type: "button",
                    class: "px-3 py-2 rounded-lg text-sm bg-signal-600 text-white",
                    onclick: move |_| {
                        on_close.call(());
                        navigator
                            .push(Route::Ontology {
                                tab: String::new(),
                                type_key: String::new(),
                                filter: String::new(),
                            });
                    },
                    {t!("voice-pick-person-ontology")}
                }
            }
            if !nobody {
                crate::components::ontology::ref_search::ObjectSearch {
                    label: t!("voice-pick-person").to_string(),
                    types: pnex_core::ontology::TypeSet::Only(
                        vec![crate::state::roles::type_key(pnex_core::ontology::roles::PERSON)],
                    ),
                    focus: true,
                    on_pick: move |o: ObjectView| on_pick.call(o),
                }
            }
        }
    }
}
