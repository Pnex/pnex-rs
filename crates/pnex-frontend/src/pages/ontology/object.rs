//! `/ontology/object/:id` — the standard object page (D186): overview, properties,
//! typed temporal links (as of a date, full history), local graph and
//! cascading impact, recomposed series (D181) and provenance (D184).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{
    LinkClose, LinkInput, LinkTypeView, LinkView, ObjectTypeView, ObjectView,
};
use pnex_core::ontology::{
    is_identity_link, PropertyKind, TypeSet, MEASURES_METRIC, MEASURES_PROPERTY, REL_MEASURES,
    REL_MENTIONS,
};
use serde_json::{Map, Value};

use crate::api;
use crate::app::Route;
use crate::components::charts::{ChartSeries, TimeSeriesChart};
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{page_slice, ListPager, PAGE_SIZE};
use crate::components::modal::Modal;
use crate::components::more_menu::{MoreMenu, MENU_ITEM, MENU_ITEM_DANGER};
use crate::components::ontology::graph_view::GraphView;
use crate::components::ontology::property_input::{
    prop_label, prop_meaning, PropertyInput, PropertyValue,
};
use crate::components::ontology::{field_errors, key_label, link_label, short_time, type_label};
use crate::state::toasts;

const BTN_PRIMARY_SM: &str = crate::components::ui::BTN_PRIMARY_SM;
const GHOST: &str = crate::components::ui::BTN_GHOST;
pub(super) const BTN: &str = crate::components::ui::BTN_SECONDARY_SM;
pub(super) const SECTION: &str = "bg-white rounded-lg border border-gray-200 p-4 space-y-3";
const INPUT: &str = "px-3 py-2 border border-gray-300 rounded-lg text-sm bg-white";
/// Property a pack declares on the types whose employee list on LinkedIn
/// can be captured (D779): the engine names no type (D441).
const PEOPLE_TO_READ: &str = "people_to_read";

/// Keyed by the object, as `CaseWorkspace`: a linked object mounts a fresh page, so what is
/// shown is always what « Archive » and « Erase » act on.
#[component]
pub fn OntologyObject(id: String) -> Element {
    rsx! {
        for id in std::iter::once(id) {
            ObjectPage { key: "{id}", id: id.clone() }
        }
    }
}

#[component]
fn ObjectPage(id: String) -> Element {
    let mut reload = use_signal(|| 0u32);
    let navigator = use_navigator();
    let oid = id.clone();
    let object = use_resource(move || {
        let id = oid.clone();
        async move {
            let _ = reload();
            api::ontology::object(&id).await
        }
    });
    let types = use_resource(|| async { api::ontology::types().await });
    let link_types =
        use_resource(|| async { api::ontology::link_types().await.unwrap_or_default() });
    let hid = id.clone();
    let hierarchy = use_resource(move || {
        let id = hid.clone();
        async move { api::ontology::hierarchy(&id, "", "").await.ok() }
    });
    // The records of the same real entity (D1404); re-read when a link changes.
    let mut relinked = use_signal(|| 0u32);
    let rid = id.clone();
    let records = use_resource(move || {
        let id = rid.clone();
        async move {
            let _ = (reload(), relinked());
            super::identity::records(id).await
        }
    });
    let mut tab = use_signal(|| "overview".to_string());
    let mut editing = use_signal(|| false);
    let mut archiving = use_signal(|| false);
    let mut erasing = use_signal(|| false);
    let mut showing_qr = use_signal(|| false);
    let mut introducing = use_signal(|| false);
    // Action being invoked (D183).
    let mut invoking = use_signal(|| None::<String>);
    // Profile capture of a person (D333).
    let mut capturing = use_signal(|| false);
    let mut captures_reload = use_signal(|| 0u32);
    let can_capture = crate::state::access::can("extension:write");
    let can_write = crate::state::access::can("ontology:write");

    let o = match &*object.read() {
        Some(Ok(o)) => o.clone(),
        Some(Err(e)) => {
            let msg = crate::api::error_i18n::localize(e);
            return rsx! {
                p { class: "text-red-600 text-center py-12", "{msg}" }
            };
        }
        None => {
            return rsx! {
                p { class: "text-gray-500 text-center py-12", {t!("common-loading")} }
            }
        }
    };
    let all_types = match &*types.read() {
        Some(Ok(t)) => t.clone(),
        Some(Err(e)) => {
            let msg = crate::api::error_i18n::localize(e);
            return rsx! {
                p { class: "text-red-600 text-center py-12", "{msg}" }
            };
        }
        None => {
            return rsx! {
                p { class: "text-gray-500 text-center py-12", {t!("common-loading")} }
            }
        }
    };
    let all_links = link_types.read().clone().unwrap_or_default();
    let Some(tv) = all_types.iter().find(|t| t.def.key == o.type_key).cloned() else {
        return rsx! {
            p { class: "text-red-600 text-center py-12", {t!("err-ontology-not-found")} }
        };
    };
    let archived = o.valid_to.is_some();
    // D446: an erased object is a read-only shell, like an archived one.
    let erased = o.erased_at.clone();
    let closed = archived || erased.is_some();
    let can_erase = erased.is_none()
        && can_write
        && crate::state::access::can("ontology:delete")
        && (tv.def.title_classification.is_personal()
            || tv
                .def
                .properties
                .iter()
                .any(|p| p.classification.is_personal()));
    let masked_notice = erased.is_none() && !o.redacted.is_empty();
    let erase_id = id.clone();
    let mut tabs = vec![
        ("overview", t!("onto-tab-overview")),
        ("properties", t!("onto-tab-properties")),
        ("links", t!("onto-tab-links")),
        ("graph", t!("onto-tab-graph")),
        ("time", t!("onto-tab-time")),
        ("provenance", t!("onto-tab-provenance")),
    ];
    // Reported figures or a macroeconomic series (markets-research.md D541).
    if o.type_key == "macro_series"
        || o.type_key == "instrument"
        || o.properties.contains_key("cik")
    {
        tabs.insert(5, ("figures", t!("onto-tab-figures")));
    }
    if o.type_key == "instrument" || o.type_key == "macro_series" {
        tabs.insert(6, ("reaction", t!("onto-tab-reaction")));
    }
    // D813: the price line of an instrument, or of the one a company issues.
    if o.type_key == "instrument" || o.properties.contains_key("cik") {
        tabs.insert(5, ("chart", t!("onto-tab-chart")));
    }
    // D738, D742: the session of a move, or the moves around a world event.
    // The code a reaction is measured on: a ticker or a series code (D743).
    let reaction_series = o
        .properties
        .get(if o.type_key == "instrument" {
            "ticker"
        } else {
            "code"
        })
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let event_day = o
        .properties
        .get("event_at")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|_| o.type_key == "market_event" || o.type_key == "geo_event");
    if event_day.is_some() {
        tabs.insert(2, ("session", t!("onto-tab-session")));
    }
    if o.type_key == "paper_position" {
        tabs.insert(5, ("position", t!("onto-tab-position")));
    }
    // Consented voice profile of a person (media.md §3.12).
    if crate::state::roles::is(&o.type_key, pnex_core::ontology::roles::PERSON) {
        tabs.push(("voice", t!("onto-tab-voice")));
    }
    // D305: hierarchies come with packs; no tab without one.
    let hierarchy = hierarchy.read().clone().flatten();
    if hierarchy
        .as_ref()
        .is_some_and(|h| !h.hierarchies.is_empty())
    {
        tabs.insert(4, ("hierarchy", t!("onto-tab-hierarchy")));
    }
    let records = records
        .read()
        .clone()
        .flatten()
        .filter(|r| r.rows.len() > 1);
    if let Some(r) = &records {
        tabs.insert(1, ("identity", t!("onto-tab-identity", count : r.count)));
    }
    // Once the last other record is parted, its tab is gone: the overview shows.
    let selected = match tab() == "identity" && records.is_none() {
        true => "overview".to_string(),
        false => tab(),
    };
    // D231: any object has a gallery, except a media itself.
    if o.type_key != pnex_core::resources::KIND_MEDIA_ASSET {
        tabs.insert(3, ("gallery", t!("onto-tab-gallery")));
    }
    let has_people = tv.def.properties.iter().any(|p| p.key == PEOPLE_TO_READ);
    let is_person = crate::state::roles::is(&o.type_key, pnex_core::ontology::roles::PERSON);
    let can_edit = can_write && !closed && (!tv.def.native() || !tv.def.properties.is_empty());
    let can_export = crate::state::access::can("governance:write");
    let has_menu = (!closed && (can_write || !all_links.is_empty())) || can_erase || can_export;
    let badges = tv.def.system || archived || erased.is_some() || masked_notice;
    let kind = type_label(&tv.def);
    let type_key = o.type_key.clone();

    rsx! {
        ListLayout {
            title: o.title.clone(),
            subtitle: Some(kind.clone()),
            can_write,
            on_back: move |_| {
                navigator
                    .push(Route::Ontology {
                        tab: String::new(),
                        type_key: type_key.clone(),
                        filter: String::new(),
                    });
            },
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            actions: rsx! {
                if o.type_key == pnex_core::resources::KIND_DATASET && !closed {
                    Link {
                        class: BTN,
                        "data-testid": "onto-open-table",
                        to: Route::PipelineTable {
                            id: o.native_id.clone(),
                        },
                        {t!("onto-open-table")}
                    }
                }
                if can_write && !closed && o.type_key != pnex_core::ontology::KIND_CASE {
                    crate::components::ontology::add_to_case::AddToCase { object_id: o.id.clone() }
                }
                if can_write && !closed {
                    crate::components::ontology::page_from_template::PageFromTemplate { object_id: o.id.clone(), type_key: o.type_key.clone() }
                }
                if can_edit {
                    button {
                        class: BTN_PRIMARY_SM,
                        r#type: "button",
                        "data-testid": "onto-edit",
                        onclick: move |_| editing.set(true),
                        {t!("onto-edit")}
                    }
                }
                if has_menu {
                    MoreMenu {
                        if can_write && !closed {
                            for a in tv.def.actions.clone() {
                                button {
                                    key: "{a.key}",
                                    class: MENU_ITEM,
                                    r#type: "button",
                                    "data-action": "{a.key}",
                                    onclick: move |_| invoking.set(Some(a.key.clone())),
                                    {crate::components::ontology::tr(&a.name, &a.names)}
                                }
                            }
                        }
                        if can_capture && !closed && is_person {
                            button {
                                class: MENU_ITEM,
                                r#type: "button",
                                "data-testid": "profile-capture",
                                onclick: move |_| capturing.set(true),
                                {t!("profile-capture-open")}
                            }
                        }
                        if can_capture && !closed && has_people {
                            button {
                                class: MENU_ITEM,
                                r#type: "button",
                                "data-testid": "people-capture",
                                onclick: move |_| capturing.set(true),
                                {t!("people-capture-open")}
                            }
                        }
                        if !closed && !all_links.is_empty() {
                            button {
                                class: MENU_ITEM,
                                r#type: "button",
                                "data-testid": "intro-open",
                                onclick: move |_| introducing.set(true),
                                {t!("onto-intro-title")}
                            }
                        }
                        if !closed && crate::state::access::can("qr-tags:write") {
                            button {
                                class: MENU_ITEM,
                                r#type: "button",
                                "data-testid": "object-qr-show",
                                onclick: move |_| showing_qr.set(true),
                                {t!("qr-show")}
                            }
                        }
                        crate::components::markings::ExportObjectButton { id: o.id.clone(), class: MENU_ITEM }
                        if can_write && !closed && !tv.def.native() {
                            button {
                                class: MENU_ITEM_DANGER,
                                r#type: "button",
                                "data-testid": "onto-archive",
                                onclick: move |_| archiving.set(true),
                                {t!("onto-archive")}
                            }
                        }
                        if can_erase {
                            button {
                                class: MENU_ITEM_DANGER,
                                r#type: "button",
                                "data-testid": "onto-erase",
                                onclick: move |_| erasing.set(true),
                                {t!("onto-erase")}
                            }
                        }
                    }
                }
            },
            div { class: "space-y-4",
                if badges {
                    div { class: "flex flex-wrap items-center gap-2 text-sm",
                        if tv.def.system {
                            span { class: "rounded-md bg-gray-100 px-2 py-0.5 text-gray-600",
                                {t!("onto-system")}
                            }
                        }
                        if archived {
                            span { class: "rounded-md bg-amber-50 px-2 py-0.5 text-amber-700",
                                {t!("onto-archived")}
                            }
                        }
                        if let Some(at) = &erased {
                            span {
                                class: "rounded-md bg-red-50 px-2 py-0.5 text-red-700",
                                "data-testid": "onto-erased",
                                {t!("onto-erased", at : short_time(at))}
                            }
                        }
                        if masked_notice {
                            span {
                                class: "rounded-md bg-amber-50 px-2 py-0.5 text-amber-700",
                                "data-testid": "onto-masked-notice",
                                {t!("onto-masked-notice")}
                            }
                        }
                    }
                }
                div { class: super::TAB_BAR, role: "tablist",
                    for (key, label) in tabs {
                        button {
                            key: "{key}",
                            r#type: "button",
                            role: "tab",
                            "data-tab": "{key}",
                            class: if selected == key { super::TAB_ACTIVE } else { super::TAB_IDLE },
                            aria_selected: selected == key,
                            onclick: move |_| tab.set(key.to_string()),
                            "{label}"
                        }
                    }
                }
                if tab() == "links" {
                    LinksPanel {
                        object: o.clone(),
                        types: all_types.clone(),
                        link_types: all_links.clone(),
                        can_write: can_write && !closed,
                        on_changed: move |_| relinked.with_mut(|r| *r += 1),
                    }
                    ComposedPanel { object: o.clone(), link_types: all_links.clone() }
                } else if let Some(r) = records.clone().filter(|_| tab() == "identity") {
                    super::identity::IdentityPanel {
                        id: o.id.clone(),
                        records: r,
                        type_view: tv.clone(),
                        link_types: all_links.clone(),
                        can_write,
                        on_changed: move |_| relinked.with_mut(|r| *r += 1),
                    }
                } else if tab() == "graph" {
                    GraphPanel {
                        id: o.id.clone(),
                        link_types: all_links.clone(),
                        types: all_types.clone(),
                    }
                } else if tab() == "hierarchy" {
                    crate::components::ontology::hierarchy::HierarchyPanel {
                        id: o.id.clone(),
                        initial: hierarchy.clone().unwrap_or_default(),
                        types: all_types.clone(),
                        link_types: all_links.clone(),
                    }
                } else if tab() == "time" {
                    TimePanel {
                        object: o.clone(),
                        type_view: tv.clone(),
                        can_write: can_write && !closed,
                    }
                } else if tab() == "position" {
                    super::reaction::PositionPanel { id: o.id.clone() }
                } else if tab() == "reaction" {
                    super::reaction::ReactionPanel {
                        id: o.id.clone(),
                        instrument: o.type_key == "instrument",
                        series: reaction_series.clone(),
                    }
                } else if tab() == "session" {
                    super::session::SessionPanel { date: event_day.clone().unwrap_or_default() }
                } else if tab() == "chart" {
                    super::chart::ChartPanel { id: o.id.clone() }
                } else if tab() == "figures" {
                    super::observations::ObservationsPanel { id: o.id.clone() }
                } else if tab() == "provenance" {
                    ExternalIdsPanel {
                        id: o.id.clone(),
                        can_delete: can_write && crate::state::access::can("ontology:delete"),
                    }
                    ProvenancePanel { id: o.id.clone() }
                } else if tab() == "gallery" {
                    crate::components::ontology::gallery::Gallery { object: o.clone(), can_write: can_write && !closed }
                } else if tab() == "voice" {
                    crate::components::voice_id::VoiceProfilePanel { object_id: o.id.clone() }
                } else if tab() == "properties" {
                    PropertiesPanel { object: o.clone(), type_view: tv.clone() }
                } else {
                    crate::components::proposals_table::ProposalsTable {
                        object_id: Some(o.id.clone()),
                        status: pnex_core::ontology::proposal::ProposalStatus::Proposed,
                        hide_empty: true,
                    }
                    Overview {
                        object: o.clone(),
                        type_view: tv.clone(),
                        link_types: all_links.clone(),
                        is_person,
                        on_tab: move |key: &'static str| tab.set(key.to_string()),
                        on_edit: can_edit.then(|| Callback::new(move |_| editing.set(true))),
                    }
                    if !closed {
                        crate::pages::equipment_parts::EquipmentParts { object: o.clone() }
                        crate::pages::field_note::FieldNoteForm { object_id: o.id.clone() }
                    }
                    if o.type_key == "work_order" {
                        crate::pages::equipment_parts::BasketExport { object: o.clone() }
                    }
                    if is_person || has_people {
                        super::profile_capture::ProfileCaptures {
                            key: "{o.id}",
                            person_id: o.id.clone(),
                            people: has_people,
                            reload: captures_reload,
                        }
                    }
                    if is_person {
                        super::profile_capture::PersonConnection {
                            key: "c{o.id}",
                            person_id: o.id.clone(),
                            can_capture: can_capture && !closed,
                        }
                    }
                    // D218: labels stay discreet, after type and properties
                    // (the labels API keys an object by its labels kind and native id).
                    div { class: "mt-6",
                        {
                            rsx! {
                                crate::components::labels_editor::LabelsEditor {
                                    key: "{o.id}",
                                    kind: tv.def.label_kind(),
                                    id: o.native_id.clone(),
                                    can_write: can_write && !closed,
                                }
                            }
                        }
                    }
                    div { class: "mt-6",
                        {
                            rsx! {
                                crate::components::markings::ObjectMarkings { key: "{o.id}", id: o.id.clone() }
                            }
                        }
                    }
                }
            }
            if editing() {
                super::ObjectForm {
                    type_view: tv.clone(),
                    initial: Some(o.clone()),
                    on_close: move |_| editing.set(false),
                    on_saved: move |_| {
                        editing.set(false);
                        reload.with_mut(|r| *r += 1);
                    },
                }
            }
            if capturing() {
                super::profile_capture::ProfileCaptureDialog {
                    person_id: o.id.clone(),
                    people: has_people,
                    on_close: move |_| {
                        capturing.set(false);
                        captures_reload.with_mut(|r| *r += 1);
                    },
                }
            }
            if showing_qr() {
                crate::pages::qr::ObjectQrDialog {
                    object_id: o.id.clone(),
                    on_close: move |_| showing_qr.set(false),
                }
            }
            if introducing() {
                Modal {
                    title: t!("onto-intro-title").to_string(),
                    max_width: "max-w-2xl".to_string(),
                    on_close: move |_| introducing.set(false),
                    IntroFinder { id: o.id.clone(), link_types: all_links.clone() }
                }
            }
            if let Some(key) = invoking() {
                crate::components::ontology::action_dialog::ActionDialog {
                    object_id: o.id.clone(),
                    action_key: key,
                    offer_scenarios: true,
                    on_close: move |_| invoking.set(None),
                    on_done: move |_| reload.with_mut(|r| *r += 1),
                }
            }
            if erasing() {
                ConfirmDialog {
                    title: t!("onto-erase").to_string(),
                    message: t!("onto-erase-confirm", title : o.title.clone()).to_string(),
                    confirm_label: t!("onto-erase").to_string(),
                    notes: vec![
                        t!("onto-erase-limit-versions").to_string(),
                        t!("onto-erase-limit-undeclared").to_string(),
                        t!("onto-erase-limit-namesakes").to_string(),
                    ],
                    on_confirm: move |_| {
                        let id = erase_id.clone();
                        let done = t!("onto-erased-toast").to_string();
                        spawn(async move {
                            match api::ontology::erase_object(&id).await {
                                Ok(_) => {
                                    toasts::success(done);
                                    reload.with_mut(|r| *r += 1);
                                }
                                Err(e) => toasts::error(e),
                            }
                            erasing.set(false);
                        });
                    },
                    on_cancel: move |_| erasing.set(false),
                }
            }
            if archiving() {
                ConfirmDialog {
                    title: t!("onto-archive").to_string(),
                    message: t!("onto-archive-confirm", title : o.title.clone()).to_string(),
                    confirm_label: t!("onto-archive").to_string(),
                    on_confirm: move |_| {
                        let id = id.clone();
                        let done = t!("onto-archived-toast").to_string();
                        spawn(async move {
                            match api::ontology::archive_object(&id).await {
                                Ok(_) => {
                                    toasts::success(done);
                                    reload.with_mut(|r| *r += 1);
                                }
                                Err(e) => toasts::error(e),
                            }
                            archiving.set(false);
                        });
                    },
                    on_cancel: move |_| archiving.set(false),
                }
            }
        }
    }
}

/// Filled properties shown on the overview; the tab has them all.
const ESSENTIALS: usize = 8;
/// Links shown on the overview.
const FIRST_LINKS: usize = 5;
/// Pages that mention the object, shown on the overview.
const FIRST_PAGES: usize = 5;

/// Properties of the sheet: a series has its own tab.
pub(super) fn sheet_properties(
    type_view: &ObjectTypeView,
) -> Vec<pnex_core::ontology::PropertyDef> {
    type_view
        .def
        .properties
        .iter()
        .filter(|p| !p.kind.is_temporal())
        .cloned()
        .collect()
}

/// A property with something to read; a masked one counts, its value exists.
pub(super) fn is_filled(object: &ObjectView, key: &str) -> bool {
    object.redacted.iter().any(|k| k == key)
        || match object.properties.get(key) {
            None | Some(Value::Null) => false,
            Some(Value::String(s)) => !s.trim().is_empty(),
            Some(Value::Array(a)) => !a.is_empty(),
            Some(Value::Object(o)) => !o.is_empty(),
            Some(_) => true,
        }
}

/// What the object is, at a glance: filled essentials, first links, voice.
#[component]
fn Overview(
    object: ObjectView,
    type_view: ObjectTypeView,
    link_types: Vec<LinkTypeView>,
    is_person: bool,
    on_tab: Callback<&'static str>,
    /// `None`: the user cannot edit this object.
    on_edit: Option<Callback<()>>,
) -> Element {
    let oid = object.id.clone();
    let links = use_resource(move || {
        let id = oid.clone();
        async move {
            let mut links = api::ontology::object_links(&id, None, None, false).await?;
            // The pages that mention the object have their own section below.
            links.retain(|l| l.link_type != REL_MENTIONS || l.source.id == id);
            Ok::<_, api::error::ApiError>(links)
        }
    });
    let oid = object.id.clone();
    let pages = use_resource(move || {
        let id = oid.clone();
        async move {
            if !crate::state::access::can("docs:read") {
                return None;
            }
            Some(api::ontology::object_pages(&id, FIRST_PAGES).await)
        }
    });
    let cited = match &*pages.read() {
        Some(Some(Ok(p))) if p.results.is_empty() => None,
        Some(Some(Ok(p))) => Some((Ok(p.results.clone()), p.count)),
        Some(Some(Err(e))) => Some((Err(e.clone()), 0)),
        _ => None,
    };
    let props = sheet_properties(&type_view);
    let has_properties = !props.is_empty();
    let filled: Vec<_> = props
        .into_iter()
        .filter(|p| is_filled(&object, &p.key))
        .collect();
    let count = filled.len();
    let links_body = match &*links.read() {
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
        Some(Ok(l)) => rsx! {
            ul { class: "divide-y divide-gray-100",
                for link in l.iter().take(FIRST_LINKS) {
                    LinkLine {
                        key: "{link.id}",
                        link: link.clone(),
                        me: object.id.clone(),
                        link_types: link_types.clone(),
                    }
                }
            }
        },
    };
    let links_count = match &*links.read() {
        Some(Ok(l)) => l.len(),
        _ => 0,
    };
    rsx! {
        div {
            class: "divide-y divide-line rounded-lg border border-line bg-surface px-4",
            "data-testid": "onto-overview",
            if has_properties {
                section { class: "space-y-3 py-4",
                    div { class: "flex flex-wrap items-center justify-between gap-2",
                        h2 { class: "text-base font-semibold text-ink",
                            if count == 0 {
                                {t!("onto-only-name")}
                            } else {
                                {t!("onto-essentials")}
                            }
                        }
                        if count > ESSENTIALS {
                            button {
                                class: GHOST,
                                r#type: "button",
                                onclick: move |_| on_tab.call("properties"),
                                {t!("onto-see-properties", count : count)}
                            }
                        }
                    }
                    if count == 0 {
                        if let Some(edit) = on_edit {
                            button {
                                class: BTN,
                                r#type: "button",
                                onclick: move |_| edit.call(()),
                                {t!("onto-fill")}
                            }
                        }
                    } else {
                        dl { class: "grid grid-cols-1 gap-x-6 gap-y-3 sm:grid-cols-2 xl:grid-cols-4",
                            for p in filled.into_iter().take(ESSENTIALS) {
                                PropertyField {
                                    key: "{p.key}",
                                    object: object.clone(),
                                    def: p,
                                    clamp: true,
                                }
                            }
                        }
                    }
                }
            }
            section { class: "space-y-2 py-4",
                div { class: "flex flex-wrap items-center justify-between gap-2",
                    h2 { class: "text-base font-semibold text-ink", {t!("onto-tab-links")} }
                    button {
                        class: GHOST,
                        r#type: "button",
                        onclick: move |_| on_tab.call("links"),
                        if links_count > 0 {
                            {t!("onto-see-links", count : links_count)}
                        } else {
                            {t!("onto-open-links")}
                        }
                    }
                }
                {links_body}
            }
            if let Some((rows, count)) = cited {
                section {
                    class: "space-y-2 py-4 text-sm",
                    "data-testid": "onto-pages",
                    h2 { class: "text-base font-semibold text-ink",
                        {t!("onto-cited-pages", count : count)}
                    }
                    crate::pages::docs::links::References { rows: Some(rows), empty: String::new() }
                }
            }
            if is_person {
                VoiceLine {
                    object_id: object.id.clone(),
                    on_open: move |_| on_tab.call("voice"),
                }
            }
            p { class: "py-3 text-xs text-slate",
                {t!("onto-version", version : object.version)}
                ", "
                {t!("onto-recorded-since", at : short_time(& object.valid_from))}
            }
        }
    }
}

/// State of the voice profile of a person; nothing without one.
#[component]
fn VoiceLine(object_id: String, on_open: Callback<()>) -> Element {
    use crate::components::voice_id::{next_label, VoiceStatusMark};
    let profile = use_resource(move || {
        let id = object_id.clone();
        async move { api::voice_id::by_object(&id).await }
    });
    let Some(Ok(Some(p))) = profile.read().clone() else {
        return rsx! {};
    };
    let next = next_label(&p);
    rsx! {
        section { class: "space-y-2 py-4",
            div { class: "flex flex-wrap items-center justify-between gap-2",
                h2 { class: "text-base font-semibold text-ink", {t!("voice-title")} }
                button {
                    class: GHOST,
                    r#type: "button",
                    onclick: move |_| on_open.call(()),
                    {t!("voice-open")}
                }
            }
            p { class: "flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-slate",
                VoiceStatusMark { status: p.status }
                "{next}"
            }
        }
    }
}

/// A derived value (D1444): computed with the reader's rights; "partial" when some of the
/// objects it reads are hidden from them, never how many.
#[component]
fn DerivedField(
    name: String,
    meaning: String,
    value: Option<pnex_core::ontology::derived::DerivedValue>,
) -> Element {
    let shown = value
        .as_ref()
        .and_then(|v| v.value)
        .map(|n| format!("{}", (n * 100.0).round() / 100.0))
        .unwrap_or_else(|| "—".to_string());
    let partial = value.is_some_and(|v| v.partial);
    rsx! {
        div { class: "min-w-0",
            dt { class: "text-xs font-medium text-gray-500", title: meaning, "{name}" }
            dd { class: "text-sm text-gray-900 wrap-anywhere",
                span { class: "font-mono", "{shown}" }
                if partial {
                    span {
                        class: "ml-2 text-xs text-gray-500",
                        title: t!("onto-derived-partial-help"),
                        {t!("onto-derived-partial")}
                    }
                }
            }
        }
    }
}

/// One property: its name, then its value or the mark of a masked one.
#[component]
fn PropertyField(
    object: ObjectView,
    def: pnex_core::ontology::PropertyDef,
    /// Cuts a long text: the overview stays short.
    #[props(default)]
    clamp: bool,
) -> Element {
    rsx! {
        div { class: "min-w-0", "data-prop": "{def.key}",
            dt {
                class: "text-xs font-medium text-gray-500",
                title: prop_meaning(&def),
                {prop_label(&def)}
            }
            dd { class:
                if clamp {
                    "line-clamp-4 text-sm text-gray-900 wrap-anywhere"
                } else {
                    "text-sm text-gray-900 wrap-anywhere"
                },
                if object.redacted.contains(&def.key) {
                    span { class: "text-gray-500", {t!("onto-masked")} }
                } else {
                    PropertyValue {
                        value: object.properties.get(&def.key).cloned(),
                        def: def.clone(),
                    }
                }
            }
        }
    }
}

#[component]
fn PropertiesPanel(object: ObjectView, type_view: ObjectTypeView) -> Element {
    let mut show_empty = use_signal(|| false);
    let props = sheet_properties(&type_view);
    let empty = props.iter().filter(|p| !is_filled(&object, &p.key)).count();
    let source = object.source_ref.clone().unwrap_or_default();
    // D306: properties added by another pack are grouped under its name.
    let mut groups: Vec<(Option<String>, Vec<pnex_core::ontology::PropertyDef>)> = Vec::new();
    for p in props
        .iter()
        .filter(|p| show_empty() || is_filled(&object, &p.key))
    {
        match groups.iter_mut().find(|(k, _)| *k == p.pack) {
            Some((_, g)) => g.push(p.clone()),
            None => groups.push((p.pack.clone(), vec![p.clone()])),
        }
    }
    let packs = use_resource(|| async { api::ontology::packs().await.unwrap_or_default() });
    let pack_name = move |key: &str| {
        packs
            .read()
            .iter()
            .flatten()
            .find(|p| p.key == key)
            .map(|p| crate::components::ontology::tr(&p.name, &p.names))
            .unwrap_or_else(|| key.to_string())
    };
    // D444: the org's legal basis, on what names a person.
    let legal_basis = type_view
        .def
        .title_classification
        .is_personal()
        .then(|| legal_basis_of(packs.read().iter().flatten()))
        .flatten();
    rsx! {
        div { class: SECTION,
            if props.is_empty() {
                p { class: "text-sm text-gray-500", {t!("onto-no-properties")} }
            }
            for (pack, group) in groups {
                if let Some(k) = &pack {
                    h3 {
                        key: "{k}",
                        class: "border-t border-gray-100 pt-3 text-xs font-semibold text-gray-500",
                        {pack_name(k)}
                    }
                }
                dl { class: "grid grid-cols-1 gap-3 sm:grid-cols-2",
                    for p in group {
                        PropertyField { key: "{p.key}", object: object.clone(), def: p }
                    }
                }
            }
            if !type_view.def.derived.is_empty() {
                dl {
                    class: "grid grid-cols-1 gap-3 border-t border-gray-100 pt-3 sm:grid-cols-2",
                    "data-testid": "onto-derived",
                    for d in type_view.def.derived.clone() {
                        DerivedField {
                            key: "{d.key}",
                            name: crate::components::ontology::tr(&d.name, &d.names),
                            meaning: crate::components::ontology::tr(&d.description, &d.descriptions),
                            value: object.derived.get(&d.key).cloned(),
                        }
                    }
                }
            }
            if empty > 0 {
                button {
                    class: GHOST,
                    r#type: "button",
                    "data-testid": "onto-empty-fields",
                    aria_expanded: show_empty(),
                    onclick: move |_| show_empty.toggle(),
                    if show_empty() {
                        {t!("onto-hide-empty")}
                    } else {
                        {t!("onto-show-empty", count : empty)}
                    }
                }
            }
            div { class: "border-t border-gray-100 pt-3 text-xs text-gray-500 space-y-1",
                p { {t!("onto-recorded-since", at : short_time(& object.valid_from))} }
                if !source.is_empty() {
                    p { {t!("onto-last-source", source : source)} }
                }
                if let Some(basis) = legal_basis {
                    p { "data-testid": "onto-legal-basis", {t!("onto-legal-basis", basis : basis)} }
                }
            }
        }
    }
}

/// The value of the `legal_basis` setting of an installed pack; its shipped
/// default is a key, shown in the reader's language.
fn legal_basis_of<'a>(
    packs: impl Iterator<Item = &'a pnex_core::ontology::api::PackView>,
) -> Option<String> {
    let value = packs
        .flat_map(|p| &p.settings)
        .find(|s| s.def.key == "legal_basis")?
        .value
        .as_str()?
        .trim()
        .to_string();
    match value.as_str() {
        "" => None,
        "legitimate_interest_b2b_prospecting" => Some(t!("onto-legal-basis-b2b").to_string()),
        _ => Some(value),
    }
}

/// Links true on a date as known on a date (both default now, D912) or
/// the whole history; closing a link keeps it as history (D179).
#[component]
fn LinksPanel(
    object: ObjectView,
    types: Vec<ObjectTypeView>,
    link_types: Vec<LinkTypeView>,
    can_write: bool,
    on_changed: Callback<()>,
) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut changed = move || {
        reload.with_mut(|r| *r += 1);
        on_changed.call(());
    };
    let mut valid_at = use_signal(String::new);
    let mut as_of = use_signal(String::new);
    let mut history = use_signal(|| false);
    let mut adding = use_signal(|| false);
    let page = use_signal(|| 0i64);
    let oid = object.id.clone();
    let links = use_resource(move || {
        let id = oid.clone();
        let (valid, known) = (valid_at(), as_of());
        let h = history();
        async move {
            let _ = reload();
            let instant = |v: &str| (!v.is_empty()).then(|| format!("{v}:00Z"));
            let (valid, known) = (instant(&valid), instant(&known));
            api::ontology::object_links(&id, known.as_deref(), valid.as_deref(), h).await
        }
    });
    let rows: Vec<LinkView> = match &*links.read() {
        Some(Ok(l)) => l.clone(),
        _ => Vec::new(),
    };
    let count = rows.len() as i64;
    let rows = page_slice(&rows, page().clamp(0, (count - 1).max(0) / PAGE_SIZE));
    let me = object.id.clone();
    rsx! {
        div { class: SECTION,
            div { class: "flex flex-wrap items-end gap-3",
                div {
                    label { class: "block text-xs font-medium text-gray-500 mb-1",
                        {t!("onto-valid-at")}
                    }
                    input {
                        r#type: "datetime-local",
                        class: INPUT,
                        "data-testid": "onto-valid-at",
                        value: "{valid_at}",
                        disabled: history(),
                        oninput: move |e| valid_at.set(e.value()),
                    }
                }
                div {
                    label { class: "block text-xs font-medium text-gray-500 mb-1",
                        {t!("onto-known-at")}
                    }
                    input {
                        r#type: "datetime-local",
                        class: INPUT,
                        "data-testid": "onto-as-of",
                        value: "{as_of}",
                        oninput: move |e| as_of.set(e.value()),
                    }
                }
                label { class: "flex items-center gap-2 text-sm text-gray-700",
                    input {
                        r#type: "checkbox",
                        checked: history(),
                        onchange: move |e| history.set(e.checked()),
                    }
                    {t!("onto-history")}
                }
                if can_write {
                    button {
                        class: "ml-auto {BTN}",
                        "data-testid": "onto-add-link",
                        onclick: move |_| adding.set(true),
                        {t!("onto-add-link")}
                    }
                }
            }
            if rows.is_empty() {
                p { class: "text-sm text-gray-500", {t!("onto-links-empty")} }
            }
            ul { class: "divide-y divide-gray-100",
                for l in rows {
                    LinkRow {
                        key: "{l.id}",
                        link: l.clone(),
                        me: me.clone(),
                        link_types: link_types.clone(),
                        can_write,
                        on_closed: move |_| changed(),
                    }
                }
            }
            ListPager { count, page }
        }
        if adding() {
            LinkForm {
                object: object.clone(),
                types,
                link_types: link_types.clone(),
                preset: None,
                on_close: move |_| adding.set(false),
                on_saved: move |_| {
                    adding.set(false);
                    changed();
                },
            }
        }
    }
}

/// The other end of a link seen from `me`, and what the link says of it.
pub(super) fn other_end(
    link: &LinkView,
    me: &str,
    link_types: &[LinkTypeView],
) -> (pnex_core::ontology::api::ObjectRef, String) {
    let outgoing = link.source.id == me;
    let other = if outgoing { &link.target } else { &link.source };
    let def = link_types
        .iter()
        .find(|t| t.def.key == link.link_type)
        .map(|t| &t.def);
    (other.clone(), link_label(def, &link.link_type, !outgoing))
}

/// Links computed from a path of links (ontology-evolution.md D1451): read only, no actions.
#[component]
fn ComposedPanel(object: ObjectView, link_types: Vec<LinkTypeView>) -> Element {
    let mut rows = Vec::new();
    let mut cut = Vec::new();
    for c in &object.composed {
        let def = link_types
            .iter()
            .find(|l| l.def.key == c.link_type)
            .map(|l| &l.def);
        let inverse = c.direction == pnex_core::ontology::api::Direction::In;
        let label = link_label(def, &c.link_type, inverse);
        for other in &c.objects {
            rows.push((label.clone(), other.clone(), key_label(&other.type_key)));
        }
        if c.truncated {
            cut.push(label);
        }
    }
    if rows.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: SECTION, "data-testid": "onto-composed",
            h3 {
                class: "text-xs font-semibold text-gray-500",
                title: t!("onto-composed-help"),
                {t!("onto-composed-title")}
            }
            ul { class: "divide-y divide-gray-100",
                for (label, other, kind) in rows {
                    li {
                        key: "{label}-{other.id}",
                        class: "grid grid-cols-1 gap-x-4 py-2 text-sm sm:grid-cols-[12rem_minmax(0,1fr)_12rem]",
                        span { class: "text-slate", "{label}" }
                        Link {
                            class: "font-medium text-signal-600 hover:underline wrap-anywhere",
                            to: Route::OntologyObject {
                                id: other.id.clone(),
                            },
                            "{other.title}"
                        }
                        span { class: "text-slate", "{kind}" }
                    }
                }
            }
            for label in cut {
                p { key: "{label}", class: "text-xs text-gray-500",
                    {t!("onto-composed-truncated", link : label.clone())}
                }
            }
        }
    }
}

/// A link to read, in columns; the Links tab has its actions.
#[component]
fn LinkLine(link: LinkView, me: String, link_types: Vec<LinkTypeView>) -> Element {
    let (other, label) = other_end(&link, &me, &link_types);
    let kind = key_label(&other.type_key);
    rsx! {
        li { class: "grid grid-cols-1 gap-x-4 py-2 text-sm sm:grid-cols-[12rem_minmax(0,1fr)_12rem_auto]",
            span { class: "text-slate", "{label}" }
            Link {
                class: "font-medium text-signal-600 hover:underline wrap-anywhere",
                to: Route::OntologyObject {
                    id: other.id.clone(),
                },
                "{other.title}"
            }
            span { class: "text-slate", "{kind}" }
            span { class: "text-slate", {t!("onto-since", at : short_time(& link.valid_from))} }
        }
    }
}

#[component]
fn LinkRow(
    link: LinkView,
    me: String,
    link_types: Vec<LinkTypeView>,
    can_write: bool,
    on_closed: Callback<()>,
) -> Element {
    let (other, label) = other_end(&link, &me, &link_types);
    let span = match &link.valid_to {
        Some(to) => format!("{} → {}", short_time(&link.valid_from), short_time(to)),
        None => t!("onto-since", at : short_time(& link.valid_from)).to_string(),
    };
    let attrs: Vec<String> = link
        .attributes
        .iter()
        .map(|(k, v)| {
            format!(
                "{k}: {}",
                v.as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| v.to_string())
            )
        })
        .collect();
    let open = link.valid_to.is_none();
    let id = link.id;
    let kind = key_label(&other.type_key);
    let mut unfolded = use_signal(|| false);
    rsx! {
        li {
            class: "flex flex-wrap items-center gap-2 py-2",
            "data-link": "{link.link_type}",
            span { class: "text-sm text-gray-500", "{label}" }
            Link {
                class: "text-sm font-medium text-signal-600 hover:underline",
                to: Route::OntologyObject {
                    id: other.id.clone(),
                },
                "{other.title}"
            }
            span { class: "text-xs text-gray-500", "{kind}" }
            if !attrs.is_empty() {
                span { class: "text-xs text-gray-500 font-mono", {attrs.join(" · ")} }
            }
            span { class: "ml-auto text-xs text-gray-500", "{span}" }
            if link.history.is_some() {
                span {
                    class: "text-xs text-amber-700",
                    title: t!("onto-link-history-partial-hint"),
                    {t!("onto-link-history-partial")}
                }
            }
            button {
                class: "text-xs text-gray-500 hover:text-gray-900",
                "data-testid": "onto-link-external-ids-toggle",
                aria_expanded: "{unfolded()}",
                onclick: move |_| unfolded.toggle(),
                {t!("onto-link-external-ids")}
            }
            if can_write && open {
                button {
                    class: "text-xs text-red-700 hover:underline",
                    "data-testid": "onto-close-link",
                    onclick: move |_| {
                        let done = t!("onto-link-closed").to_string();
                        spawn(async move {
                            match api::ontology::close_link(id, &LinkClose::default()).await {
                                Ok(_) => {
                                    toasts::success(done);
                                    on_closed.call(());
                                }
                                Err(e) => toasts::error(e),
                            }
                        });
                    },
                    {t!("onto-close-link")}
                }
            }
            if unfolded() {
                LinkExternalIds { id }
            }
        }
    }
}

/// A preset of the link form: binding a sensor to a series property.
#[derive(Debug, Clone, PartialEq)]
struct Preset {
    property: String,
    metric: String,
}

/// Opens a link from or to this object. The other end is chosen among the
/// live objects of the types the link type admits.
#[component]
fn LinkForm(
    object: ObjectView,
    types: Vec<ObjectTypeView>,
    link_types: Vec<LinkTypeView>,
    preset: Option<Preset>,
    /// Open link closed at the new link's start before it opens (sensor
    /// replacement, D181).
    #[props(default)]
    close_first: Option<i64>,
    on_close: Callback<()>,
    on_saved: Callback<()>,
) -> Element {
    // Link types usable from or to this object's type.
    let mut usable: Vec<(LinkTypeView, bool)> = link_types
        .iter()
        .flat_map(|l| {
            let from = l.def.from_types.contains(&object.type_key);
            let to = l.def.to_types.contains(&object.type_key);
            [(from, true), (to, false)]
                .into_iter()
                // A symmetric link reads the same from its other end: one choice.
                .filter(|(ok, out)| *ok && (*out || !l.def.symmetric))
                .map(move |(_, out)| (l.clone(), out))
        })
        .collect();
    // A link type listed twice would give two options of the same key, which
    // panics the keyed list.
    let mut seen = std::collections::HashSet::new();
    usable.retain(|(l, out)| seen.insert((l.def.key.clone(), *out)));
    let first = preset
        .as_ref()
        .map(|_| format!("{REL_MEASURES}:in"))
        .or_else(|| {
            usable
                .first()
                .map(|(l, out)| format!("{}:{}", l.def.key, if *out { "out" } else { "in" }))
        })
        .unwrap_or_default();
    let mut choice = use_signal(move || first.clone());
    let mut other = use_signal(String::new);
    let mut from = use_signal(String::new);
    let pre = preset.clone();
    let attrs = use_signal(move || {
        let mut m = Map::new();
        if let Some(p) = &pre {
            m.insert(MEASURES_PROPERTY.into(), Value::String(p.property.clone()));
            m.insert(MEASURES_METRIC.into(), Value::String(p.metric.clone()));
        }
        m
    });
    let mut busy = use_signal(|| false);
    let mut errors = use_signal(Map::<String, Value>::new);
    let (key, outgoing) = match choice().split_once(':') {
        Some((k, d)) => (k.to_string(), d == "out"),
        None => (String::new(), true),
    };
    let lt = link_types.iter().find(|l| l.def.key == key).cloned();
    let other_types = lt.as_ref().map(|l| {
        if is_identity_link(&l.def.key) {
            TypeSet::only(&[&object.type_key])
        } else if outgoing {
            l.def.to_types.clone()
        } else {
            l.def.from_types.clone()
        }
    });
    let attr_defs = lt
        .as_ref()
        .map(|l| l.def.attributes.clone())
        .unwrap_or_default();
    let options: Vec<(String, String)> = usable
        .iter()
        .map(|(l, out)| {
            let v = format!("{}:{}", l.def.key, if *out { "out" } else { "in" });
            (v, link_label(Some(&l.def), &l.def.key, !*out))
        })
        .collect();
    let _ = &types;
    let me = object.id.clone();

    rsx! {
        FormDialog {
            title: t!("onto-add-link").to_string(),
            submit_label: t!("onto-open-link").to_string(),
            busy: busy(),
            valid: !other().is_empty() && !key.is_empty(),
            on_close: move |_| on_close.call(()),
            on_submit: move |_| {
                let (src, tgt) = if outgoing {
                    (me.clone(), other())
                } else {
                    (other(), me.clone())
                };
                let input = LinkInput {
                    link_type: key.clone(),
                    source_id: src,
                    target_id: tgt,
                    attributes: attrs.read().clone(),
                    valid_from: (!from().is_empty()).then(|| format!("{}:00Z", from())),
                    valid_to: None,
                };
                busy.set(true);
                spawn(async move {
                    if let Some(id) = close_first {
                        let close = LinkClose {
                            valid_to: input.valid_from.clone(),
                        };
                        if let Err(e) = api::ontology::close_link(id, &close).await {
                            busy.set(false);
                            toasts::error(e);
                            return;
                        }
                    }
                    let res = api::ontology::create_link(&input).await;
                    busy.set(false);
                    match res {
                        Ok(_) => on_saved.call(()),
                        Err(e) => {
                            match field_errors(&e) {
                                Some(f) => errors.set(f),
                                None => toasts::error(e),
                            }
                        }
                    }
                });
            },
            div { class: "space-y-3",
                div {
                    label { class: "block text-xs font-medium text-gray-500 mb-1",
                        {t!("onto-link-type")}
                    }
                    select {
                        class: "w-full {INPUT}",
                        "data-testid": "onto-link-type",
                        onchange: move |e| {
                            choice.set(e.value());
                            other.set(String::new());
                        },
                        for (v, label) in options {
                            option {
                                key: "{v}",
                                value: "{v}",
                                selected: v == choice(),
                                "{label}"
                            }
                        }
                    }
                }
                div {
                    span { class: "block text-xs font-medium text-gray-500 mb-1",
                        {t!("onto-link-other")}
                    }
                    if let Some(types) = other_types {
                        crate::components::ontology::ref_search::ObjectField {
                            // Another link type = another search.
                            key: "{choice}",
                            label: t!("onto-link-other").to_string(),
                            types,
                            value: other(),
                            exclude: object.id.clone(),
                            on_change: move |id| other.set(id),
                        }
                    }
                }
                for a in attr_defs {
                    PropertyInput {
                        key: "{a.key}",
                        error: errors
                            .read()
                            .get(&format!("attributes.{}", a.key))
                            .and_then(|v| v.as_str())
                            .map(|t| crate::api::error_i18n::localize_field(&a.key, t)),
                        def: a.clone(),
                        doc: attrs,
                    }
                }
                div {
                    label { class: "block text-xs font-medium text-gray-500 mb-1",
                        {t!("onto-valid-from")}
                    }
                    input {
                        r#type: "datetime-local",
                        class: "w-full {INPUT}",
                        value: "{from}",
                        oninput: move |e| from.set(e.value()),
                    }
                    p { class: "mt-1 text-xs text-gray-500", {t!("onto-valid-from-help")} }
                }
            }
        }
    }
}

#[component]
fn GraphPanel(id: String, link_types: Vec<LinkTypeView>, types: Vec<ObjectTypeView>) -> Element {
    let mut depth = use_signal(|| 1u32);
    let gid = id.clone();
    let graph = use_resource(move || {
        let id = gid.clone();
        let d = depth();
        async move { api::ontology::graph(&id, d).await }
    });
    let iid = id.clone();
    let impact = use_resource(move || {
        let id = iid.clone();
        async move { api::ontology::impact(&id, false).await.unwrap_or_default() }
    });
    let pnex_core::ontology::api::ObjectImpact {
        objects: impacted,
        truncated: impact_truncated,
    } = impact.read().clone().unwrap_or_default();
    let graph_truncated = matches!(&*graph.read(), Some(Ok(n)) if n.truncated);
    let body = match &*graph.read() {
        Some(Ok(n)) if n.links.is_empty() => rsx! {
            p { class: "text-sm text-gray-500", {t!("onto-links-empty")} }
        },
        Some(Ok(n)) => rsx! {
            GraphView {
                neighborhood: n.clone(),
                center: id.clone(),
                link_types: link_types.clone(),
                types: types.clone(),
            }
        },
        Some(Err(e)) => {
            let msg = crate::api::error_i18n::localize(e);
            rsx! {
                p { class: "text-sm text-red-600", "{msg}" }
            }
        }
        None => rsx! {},
    };
    rsx! {
        div { class: SECTION,
            div { class: "flex items-center gap-3",
                label { class: "text-sm text-gray-700", {t!("onto-depth")} }
                select {
                    class: INPUT,
                    onchange: move |e| depth.set(e.value().parse().unwrap_or(1)),
                    option { value: "1", selected: depth() == 1, "1" }
                    option { value: "2", selected: depth() == 2, "2" }
                }
            }
            {body}
            if graph_truncated {
                p {
                    class: "text-xs text-amber-700",
                    "data-testid": "graph-truncated",
                    {t!("onto-graph-truncated")}
                }
            }
            div {
                h3 { class: "text-sm font-medium text-gray-900", {t!("onto-impact")} }
                p { class: "text-xs text-gray-500", {t!("onto-impact-help")} }
                if impact_truncated {
                    p {
                        class: "text-xs text-amber-700",
                        "data-testid": "impact-truncated",
                        {t!("onto-impact-truncated")}
                    }
                }
                if impacted.is_empty() {
                    p { class: "text-sm text-gray-500", "—" }
                }
                ul { class: "mt-2 flex flex-wrap gap-2",
                    for r in impacted {
                        li { key: "{r.id}",
                            Link {
                                class: "rounded-md bg-gray-100 px-2 py-0.5 text-sm text-gray-800 hover:bg-gray-200",
                                to: Route::OntologyObject {
                                    id: r.id.clone(),
                                },
                                "{r.title}"
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Series properties of the object, recomposed across their successive
/// sensors (D181), with a shortcut to bind or replace the sensor.
#[component]
fn TimePanel(object: ObjectView, type_view: ObjectTypeView, can_write: bool) -> Element {
    let series: Vec<_> = type_view
        .def
        .properties
        .iter()
        .filter(|p| matches!(p.kind, PropertyKind::Series { .. }))
        .cloned()
        .collect();
    let mut window = use_signal(|| "24h".to_string());
    let recurring = type_view
        .def
        .properties
        .iter()
        .any(|p| matches!(p.kind, PropertyKind::Recurrence));
    if series.is_empty() {
        return rsx! {
            div { class: "space-y-3",
                if recurring {
                    crate::pages::calendar::OccurrencesCard { object_id: object.id.clone(), can_write }
                } else {
                    div { class: SECTION,
                        p { class: "text-sm text-gray-500", {t!("onto-no-series")} }
                    }
                }
                crate::pages::calendar::LinkedOccurrences { object_id: object.id.clone(), can_write }
            }
        };
    }
    rsx! {
        div { class: "space-y-3",
            if recurring {
                crate::pages::calendar::OccurrencesCard { object_id: object.id.clone(), can_write }
            }
            crate::pages::calendar::LinkedOccurrences { object_id: object.id.clone(), can_write }
            div { class: "flex items-center gap-3",
                label { class: "text-sm text-gray-700", {t!("onto-window")} }
                select { class: INPUT, onchange: move |e| window.set(e.value()),
                    for (k, _) in pnex_core::VIZ_WINDOW_PRESETS {
                        option {
                            key: "{k}",
                            value: "{k}",
                            selected: *k == window(),
                            "{k}"
                        }
                    }
                }
            }
            for p in series {
                SeriesCard {
                    key: "{p.key}",
                    object: object.clone(),
                    property: p.key.clone(),
                    label: prop_label(&p),
                    window: window(),
                    can_write,
                }
            }
        }
    }
}

#[component]
fn SeriesCard(
    object: ObjectView,
    property: String,
    label: String,
    window: String,
    can_write: bool,
) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut binding = use_signal(|| false);
    let (oid, prop, win) = (object.id.clone(), property.clone(), window.clone());
    let data = use_resource(use_reactive!(|(oid, prop, win)| async move {
        let _ = reload();
        api::ontology::series(&oid, &prop, &win).await
    }));
    let link_types =
        use_resource(|| async { api::ontology::link_types().await.unwrap_or_default() });
    let view = match &*data.read() {
        Some(Ok(v)) => Some(v.clone()),
        _ => None,
    };
    let open = view
        .as_ref()
        .and_then(|v| v.segments.iter().find(|s| s.to.is_none()).cloned());
    let metric = open
        .as_ref()
        .map(|s| s.metric.clone())
        .unwrap_or_else(|| property.clone());
    let unit = view
        .as_ref()
        .and_then(|v| v.unit.clone())
        .unwrap_or_default();
    let points: Vec<pnex_core::TelemetryPoint> = view
        .as_ref()
        .map(|v| {
            v.points
                .iter()
                .filter_map(|p| {
                    Some(pnex_core::TelemetryPoint {
                        ts: chrono::DateTime::parse_from_rfc3339(&p.t).ok()?.timestamp() as f64,
                        value: p.v,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let has_points = !points.is_empty();
    let segments = view.map(|v| v.segments).unwrap_or_default();
    rsx! {
        div { class: SECTION, "data-series": "{property}",
            div { class: "flex items-center gap-2",
                h3 { class: "text-sm font-medium text-gray-900", "{label}" }
                if !unit.is_empty() {
                    span { class: "text-xs text-gray-500", "({unit})" }
                }
                if can_write {
                    button {
                        class: "ml-auto {BTN}",
                        "data-testid": "onto-bind-sensor",
                        onclick: move |_| binding.set(true),
                        if open.is_some() {
                            {t!("onto-replace-sensor")}
                        } else {
                            {t!("onto-bind-sensor")}
                        }
                    }
                }
            }
            if has_points {
                TimeSeriesChart {
                    series: vec![
                        ChartSeries {
                            color_index: 0,
                            label: label.clone(),
                            points: Some(points),
                        },
                    ],
                }
            } else {
                p { class: "text-sm text-gray-500", {t!("onto-series-empty")} }
            }
            ul { class: "space-y-1",
                for s in segments {
                    li { class: "text-xs text-gray-600",
                        {
                            t!(
                                "onto-segment", device : s.device.title.clone(), metric : s.metric.clone(),
                                from : short_time(& s.from), to : s.to.as_deref().map(short_time)
                                .unwrap_or_else(|| "…".into())
                            )
                        }
                    }
                }
            }
        }
        if binding() {
            BindSensor {
                object: object.clone(),
                property: property.clone(),
                metric,
                link_types: link_types.read().clone().unwrap_or_default(),
                on_close: move |_| binding.set(false),
                on_saved: move |_| {
                    binding.set(false);
                    reload.with_mut(|r| *r += 1);
                },
            }
        }
    }
}

/// Binds a device to a series property; when a sensor is already bound,
/// its link is closed at the new link's start (sensor replacement, D181).
#[component]
fn BindSensor(
    object: ObjectView,
    property: String,
    metric: String,
    link_types: Vec<LinkTypeView>,
    on_close: Callback<()>,
    on_saved: Callback<()>,
) -> Element {
    let oid = object.id.clone();
    let prop = property.clone();
    let current = use_resource(move || {
        let (id, prop) = (oid.clone(), prop.clone());
        async move {
            api::ontology::object_links(&id, None, None, false)
                .await
                .unwrap_or_default()
                .into_iter()
                .find(|l| {
                    l.link_type == REL_MEASURES
                        && l.attributes.get(MEASURES_PROPERTY).and_then(|v| v.as_str())
                            == Some(prop.as_str())
                })
                .map(|l| l.id)
        }
    });
    // Wait for the lookup: the form must know what it replaces.
    let Some(close_first) = *current.read() else {
        return rsx! {};
    };
    rsx! {
        LinkForm {
            object,
            types: Vec::new(),
            link_types,
            preset: Some(Preset { property, metric }),
            close_first,
            on_close,
            on_saved,
        }
    }
}

/// "Who can introduce me?" (D338): the shortest chain of links between
/// people from anyone at the source of the chosen link type (the team
/// following accounts) to this object.
#[component]
fn IntroFinder(id: String, link_types: Vec<LinkTypeView>) -> Element {
    let mut start = use_signal(String::new);
    let mut found = use_signal(|| None::<pnex_core::ontology::api::ObjectPath>);
    let mut find = move |key: String| {
        start.set(key.clone());
        found.set(None);
        if key.is_empty() {
            return;
        }
        let to = id.clone();
        spawn(async move {
            let keys = crate::state::roles::link_keys(pnex_core::ontology::api::INTRODUCTION_LINKS);
            let links: Vec<&str> = keys.iter().map(String::as_str).collect();
            match api::ontology::path_from_links(&[key.as_str()], &to, &links).await {
                Ok(p) => found.set(Some(p)),
                Err(e) if e.status == Some(404) => found.set(Some(Default::default())),
                Err(e) => toasts::error(e),
            }
        });
    };
    let result = match found() {
        Some(p) if p.path.is_empty() => rsx! {
            span { class: "text-gray-500",
                {t!("cw-path-none", hops : pnex_core::ontology::api::MAX_HOPS)}
            }
        },
        Some(p) => rsx! {
            ol {
                class: "flex flex-wrap items-center gap-1",
                "data-testid": "intro-path",
                for (i, step) in p.path.iter().enumerate() {
                    li { key: "{i}",
                        if i > 0 {
                            span { class: "text-gray-400", "→ " }
                        }
                        Link {
                            class: "text-signal-700 hover:underline",
                            to: Route::OntologyObject {
                                id: step.id.clone(),
                            },
                            "{step.title}"
                        }
                    }
                }
            }
            if p.truncated {
                span {
                    class: "text-xs text-amber-700",
                    "data-testid": "intro-path-truncated",
                    {t!("onto-path-truncated")}
                }
            }
        },
        None => rsx! {},
    };
    rsx! {
        div { class: "flex flex-wrap items-center gap-2 text-sm",
            label { class: "text-gray-600", r#for: "intro-from", {t!("onto-intro-from")} }
            select {
                id: "intro-from",
                class: INPUT,
                "data-testid": "intro-from",
                value: "{start}",
                onchange: move |e| find(e.value()),
                option { value: "", "—" }
                for lt in link_types {
                    option { key: "{lt.def.key}", value: "{lt.def.key}",
                        {link_label(Some(&lt.def), &lt.def.key, false)}
                    }
                }
            }
            {result}
        }
    }
}

/// Under which ids outside systems know this object (D369); nothing when none.
#[component]
fn ExternalIdsPanel(id: String, can_delete: bool) -> Element {
    let object = id.clone();
    let mut ids = use_resource(move || {
        let id = id.clone();
        async move { api::ontology::external_ids(&id).await }
    });
    let mut removing = use_signal(|| None::<(String, String)>);
    let read = ids.read();
    let Some(Ok(rows)) = &*read else {
        return rsx! {};
    };
    if rows.is_empty() {
        return rsx! {};
    }
    let on_remove =
        can_delete.then(|| Callback::new(move |e: (String, String)| removing.set(Some(e))));
    rsx! {
        div { class: SECTION, "data-testid": "onto-external-ids",
            h3 { class: "text-sm font-medium text-gray-900", {t!("onto-external-ids")} }
            ExternalIdsList { rows: rows.clone(), on_remove }
        }
        if let Some((system, external_id)) = removing() {
            ConfirmDialog {
                title: t!("onto-external-id-remove").to_string(),
                message: t!("onto-external-id-remove-confirm", system : system.clone(), id : external_id)
                    .to_string(),
                confirm_label: t!("onto-external-id-remove").to_string(),
                on_confirm: move |_| {
                    let (object, system) = (object.clone(), system.clone());
                    let done = t!("onto-external-id-removed").to_string();
                    spawn(async move {
                        match api::ontology::delete_external_id(&object, &system).await {
                            Ok(_) => {
                                toasts::success(done);
                                ids.restart();
                            }
                            Err(e) => toasts::error(e),
                        }
                    });
                    removing.set(None);
                },
                on_cancel: move |_| removing.set(None),
            }
        }
    }
}

/// The identities of a link, loaded when its row unfolds.
#[component]
fn LinkExternalIds(id: i64) -> Element {
    let ids = use_resource(move || async move { api::ontology::link_external_ids(id).await });
    let read = ids.read();
    let Some(Ok(rows)) = &*read else {
        return rsx! {};
    };
    rsx! {
        div { class: "basis-full pl-4", "data-testid": "onto-link-external-ids",
            if rows.is_empty() {
                p { class: "text-xs text-gray-500", {t!("onto-external-ids-none")} }
            } else {
                ExternalIdsList { rows: rows.clone(), on_remove: None }
            }
        }
    }
}

#[component]
fn ExternalIdsList(
    rows: Vec<pnex_core::ontology::external::ExternalIdView>,
    on_remove: Option<Callback<(String, String)>>,
) -> Element {
    rsx! {
        ul { class: "divide-y divide-gray-100",
            for e in rows.into_iter() {
                li {
                    key: "{e.system}",
                    class: "flex flex-wrap items-center gap-2 py-2 text-sm",
                    span { class: "font-medium text-gray-900", "{e.system}" }
                    span { class: "break-all font-mono text-xs text-gray-700", "{e.external_id}" }
                    span { class: "text-xs text-gray-500",
                        {t!("onto-external-direction", direction : e.direction.wire())}
                    }
                    span { class: "font-mono text-xs text-gray-500", {short_time(&e.synced_at)} }
                    if let Some(remove) = on_remove {
                        button {
                            class: "ml-auto text-xs text-red-700 hover:underline",
                            "data-testid": "onto-external-id-remove",
                            onclick: {
                                let pair = (e.system.clone(), e.external_id.clone());
                                move |_| remove.call(pair.clone())
                            },
                            {t!("onto-external-id-remove")}
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ProvenancePanel(id: String) -> Element {
    let changes = use_resource(move || {
        let id = id.clone();
        async move { api::ontology::changes(&id).await }
    });
    let read = changes.read();
    let Some(Ok(c)) = &*read else {
        return rsx! {};
    };
    if !c.available {
        return rsx! {
            div { class: SECTION,
                p { class: "text-sm text-gray-500", {t!("onto-provenance-unavailable")} }
            }
        };
    }
    let rows = c.changes.clone();
    rsx! {
        div { class: SECTION,
            if rows.is_empty() {
                p { class: "text-sm text-gray-500", {t!("onto-provenance-empty")} }
            }
            ul { class: "divide-y divide-gray-100",
                for (i, ch) in rows.into_iter().enumerate() {
                    li { key: "{i}", class: "py-2 text-sm",
                        div { class: "flex flex-wrap gap-2",
                            span { class: "font-mono text-xs text-gray-500", {short_time(&ch.at)} }
                            span { class: "font-medium text-gray-900", {action_label(&ch.action)} }
                            if let Some(to) = source_route(&ch.source_ref) {
                                Link {
                                    class: "text-xs text-signal-600 hover:underline",
                                    to,
                                    "{ch.source_ref}"
                                }
                            } else {
                                span { class: "text-xs text-gray-500", "{ch.source_ref}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The page of the author of a change, when its `source_ref` names one (D1572).
fn source_route(source_ref: &str) -> Option<Route> {
    let (kind, rest) = source_ref.split_once(':')?;
    match kind {
        "flow" => {
            let id = rest.split('@').next().unwrap_or(rest);
            id.parse::<i64>()
                .ok()
                .map(|_| Route::Flows { id: id.to_string() })
        }
        "pipeline" => Some(Route::Pipelines {}),
        "proposal" => Some(Route::Proposals {
            origin: String::new(),
        }),
        _ => None,
    }
}

fn action_label(action: &str) -> String {
    dioxus_i18n::prelude::i18n()
        .try_translate(&format!("onto-action-{}", action.replace('.', "-")))
        .unwrap_or_else(|_| action.to_string())
}

#[cfg(test)]
mod source_route_tests {
    use super::*;

    #[test]
    fn source_route_links_only_known_authors() {
        assert_eq!(
            source_route("flow:12@node-3"),
            Some(Route::Flows { id: "12".into() })
        );
        assert_eq!(
            source_route("pipeline:companies"),
            Some(Route::Pipelines {})
        );
        assert_eq!(source_route("flow:abc"), None);
        assert_eq!(source_route("manual:4"), None);
        assert_eq!(source_route("no-colon"), None);
    }
}
