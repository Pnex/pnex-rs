//! `/ontology/types/:key` — the type editor (as-UI, D186): name, icon,
//! write role (D188), containment rules (D180) and typed properties
//! (D178). `_new` creates a type. A system type only takes extra org
//! properties (D176). Every save appends a version on top of the one that
//! was read (409 otherwise).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{ObjectTypeInput, ObjectTypeView};
use pnex_core::ontology::conversion::{BreakReason, Breaking, Conversion};
use pnex_core::ontology::lifecycle::Lifecycle;
use pnex_core::ontology::schema::DESCRIPTION_MAX;
use pnex_core::ontology::type_plan::TypePlan;
use pnex_core::ontology::{ObjectTypeDef, PropertyDef, PropertyKind, TypeSet, WriteRole};

use super::actions_editor::ActionsEditor;
use super::conversions::{breaking_of, ConversionDialog};
use crate::api;
use crate::app::Route;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::layout::{ListLayout, DANGER_BTN, PRIMARY_BTN};
use crate::components::ontology::lifecycle::LifecycleField;
use crate::components::ontology::type_plan::{LockDialog, LockNote, PlanDialog};
use crate::components::ontology::{field_errors, type_label, TypeIcon, ICON_NAMES};
use crate::components::ui::BTN_SECONDARY_SM;
use crate::components::versions_drawer::{VersionRow, VersionsDrawer};
use crate::state::toasts;

const INPUT: &str = crate::components::ui::INPUT;
const LABEL: &str = crate::components::ui::FIELD_LABEL;
pub(super) const SECTION: &str = "bg-white rounded-lg border border-gray-200 p-4 space-y-3";
pub(super) const KINDS: &[&str] = &[
    "text",
    "number",
    "bool",
    "date",
    "date_time",
    "enum",
    "geo_point",
    "geo_area",
    "url",
    "ref",
    "series",
    "events",
    "fuzzy_time",
    "recurrence",
    "money",
];

fn blank(key: &str) -> ObjectTypeDef {
    ObjectTypeDef {
        role: None,
        names: Default::default(),
        description: String::new(),
        descriptions: Default::default(),
        key: key.to_string(),
        name: String::new(),
        icon: "cube".into(),
        color: None,
        system: false,
        properties: Vec::new(),
        write_role: WriteRole::Member,
        may_contain: None,
        may_be_contained_in: Some(TypeSet::Only(vec!["folder".into()])),
        actions: Vec::new(),
        title_classification: Default::default(),
        times: Default::default(),
        never_linked_to: Vec::new(),
        clues: Vec::new(),
        derived: Vec::new(),
        implements: Default::default(),
        lifecycle: Lifecycle::Experimental,
    }
}

pub(super) fn blank_property() -> PropertyDef {
    PropertyDef {
        names: Default::default(),
        description: String::new(),
        descriptions: Default::default(),
        key: String::new(),
        name: String::new(),
        kind: PropertyKind::Text { max_len: None },
        required: false,
        unique: false,
        pack: None,
        colors: Default::default(),
        labels: Default::default(),
        classification: Default::default(),
        contact_point: false,
        history: None,
        transitions: Vec::new(),
        due_hours: Default::default(),
        normalize: None,
        unique_with: Vec::new(),
        normalize_by: None,
        final_of: None,
        final_by: None,
        input_of: None,
        lifecycle: Lifecycle::Active,
        constraint: None,
        many: false,
    }
}

pub(super) fn kind_default(kind: &str) -> PropertyKind {
    match kind {
        "number" => PropertyKind::Number {
            unit: None,
            min: None,
            max: None,
        },
        "bool" => PropertyKind::Bool,
        "date" => PropertyKind::Date,
        "date_time" => PropertyKind::DateTime,
        "enum" => PropertyKind::Enum { values: Vec::new() },
        "geo_point" => PropertyKind::GeoPoint,
        "geo_area" => PropertyKind::GeoArea,
        "url" => PropertyKind::Url,
        "ref" => PropertyKind::Ref {
            to_type: String::new(),
        },
        "series" => PropertyKind::Series {
            metric: None,
            unit: None,
            min: None,
            max: None,
        },
        "events" => PropertyKind::Events {
            stream: String::new(),
        },
        "fuzzy_time" => PropertyKind::FuzzyTime,
        "recurrence" => PropertyKind::Recurrence,
        "money" => PropertyKind::Money,
        _ => PropertyKind::Text { max_len: None },
    }
}

#[component]
pub fn OntologyType(type_key: String) -> Element {
    let key = type_key;
    let navigator = use_navigator();
    let is_new = key == "_new";
    let admin = crate::state::access::can("ontology.schema:write");
    let types = use_resource(|| async { api::ontology::types().await });
    let all: Vec<ObjectTypeView> = match &*types.read() {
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
    let existing = all.iter().find(|t| t.def.key == key).cloned();
    if !is_new && existing.is_none() {
        return rsx! {
            p { class: "text-red-600 text-center py-12", {t!("err-ontology-not-found")} }
        };
    }
    rsx! {
        Editor {
            key: "{key}",
            initial: existing.clone(),
            all,
            admin,
            on_back: move |_| {
                navigator
                    .push(Route::Ontology {
                        tab: "schema".into(),
                        type_key: String::new(),
                        filter: String::new(),
                    });
            },
        }
    }
}

#[component]
fn Editor(
    initial: Option<ObjectTypeView>,
    all: Vec<ObjectTypeView>,
    admin: bool,
    on_back: Callback<()>,
) -> Element {
    let navigator = use_navigator();
    let is_new = initial.is_none();
    let start = initial.clone();
    let mut def = use_signal(move || {
        start
            .as_ref()
            .map(|t| t.def.clone())
            .unwrap_or_else(|| blank(""))
    });
    // The stored definition: what the values follow until the next save.
    let mut stored = use_signal({
        let t = initial.as_ref().map(|t| t.def.properties.clone());
        move || t.unwrap_or_default()
    });
    let mut stored_life = use_signal({
        let l = initial.as_ref().map(|t| t.def.lifecycle.clone());
        move || l.unwrap_or(Lifecycle::Experimental)
    });
    let mut version = use_signal({
        let v = initial.as_ref().map(|t| t.version).unwrap_or(0);
        move || v
    });
    let mut lock = use_signal({
        let l = initial.as_ref().and_then(|t| t.lock.clone());
        move || l
    });
    let mut locking = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<(String, String)>);
    let mut deleting = use_signal(|| false);
    let mut versions_open = use_signal(|| false);
    let system = def.read().system;
    let title = if is_new {
        t!("onto-new-type").to_string()
    } else {
        type_label(&def.read())
    };
    let choices: Vec<(String, String)> = all
        .iter()
        .map(|t| (t.def.key.clone(), type_label(&t.def)))
        .collect();
    let key_now = def.read().key.clone();
    let versions = use_resource(move || {
        let key = key_now.clone();
        async move {
            if key.is_empty() {
                return Vec::new();
            }
            api::ontology::type_versions(&key).await.unwrap_or_default()
        }
    });

    // What the server refused, and the conversions chosen so far (D1437).
    let mut breaking = use_signal(Vec::<Breaking>::new);
    let mut conversions = use_signal(Vec::<Conversion>::new);
    // What the change does, read before it is applied (D1510).
    let mut plan = use_signal(|| None::<TypePlan>);
    // An open branch takes the change instead of the live type (D1449).
    let to_branch = use_signal(String::new);
    let mut save = move |_: ()| {
        if !to_branch().is_empty() {
            let (key, body) = (
                def.read().key.clone(),
                serde_json::json!({ "def": def.read().clone(), "conversions": conversions() }),
            );
            busy.set(true);
            spawn(async move {
                crate::components::save_to::save_in(
                    &to_branch(),
                    pnex_core::ontology::branch::BranchChangeKind::Type,
                    key,
                    body,
                )
                .await;
                busy.set(false);
            });
            return;
        }
        let input = ObjectTypeInput {
            def: def.read().clone(),
            expected_version: (!is_new).then(&*version),
            conversions: conversions(),
            plan: plan.peek().as_ref().map(|p| p.fingerprint.clone()),
        };
        busy.set(true);
        error.set(None);
        spawn(async move {
            let res = if is_new {
                api::ontology::create_type(&input).await
            } else {
                api::ontology::update_type(&input.def.key, &input).await
            };
            busy.set(false);
            match res {
                Ok(v) => {
                    version.set(v.version);
                    stored.set(v.def.properties.clone());
                    stored_life.set(v.def.lifecycle.clone());
                    breaking.set(Vec::new());
                    conversions.set(Vec::new());
                    plan.set(None);
                    toasts::success(t!("onto-type-saved").to_string());
                    // The icon and colour of the type are read from the cache (D1511).
                    crate::state::roles::reload();
                    if is_new {
                        navigator.replace(Route::OntologyType {
                            type_key: v.def.key,
                        });
                    }
                }
                Err(e) => match field_errors(&e).and_then(|f| f.into_iter().next()) {
                    Some((f, tok)) => {
                        error.set(Some((f, tok.as_str().unwrap_or_default().to_string())))
                    }
                    None => {
                        use pnex_core::err_codes as c;
                        let code = e.code.clone().unwrap_or_default();
                        let stale = code == c::ONTOLOGY_TYPE_PLAN_STALE;
                        if let Some(b) = breaking_of(&e) {
                            breaking.set(b);
                        } else if stale || code == c::ONTOLOGY_TYPE_PLAN_REQUIRED {
                            // The plan of today replaces the one that was read.
                            if stale {
                                toasts::error(e);
                            }
                            match api::ontology::plan_type(&input.def.key, &input).await {
                                Ok(p) => {
                                    breaking.set(Vec::new());
                                    plan.set(Some(p));
                                }
                                Err(e) => toasts::error(e),
                            }
                        } else {
                            toasts::error(e);
                        }
                    }
                },
            }
        });
    };
    let err_text = error
        .read()
        .clone()
        .map(|(f, tok)| format!("{f}: {}", crate::api::error_i18n::localize_field(&f, &tok)));
    let props_len = def.read().properties.len();

    rsx! {
        ListLayout {
            title,
            can_write: admin,
            subtitle: Some(
                if system {
                    t!("onto-system-extension").to_string()
                } else {
                    t!("onto-type-editor-subtitle").to_string()
                },
            ),
            on_back: move |_| on_back.call(()),
            actions: rsx! {
                if !is_new {
                    button { class: BTN_SECONDARY_SM, onclick: move |_| versions_open.set(true),
                        {t!("web-sites-versions")}
                    }
                }
                // A system type has a version once the organization adds properties to it.
                if admin && !is_new && version() > 0 {
                    button {
                        class: BTN_SECONDARY_SM,
                        "data-testid": "onto-lock",
                        onclick: move |_| locking.set(true),
                        if lock.read().is_some() {
                            {t!("onto-unlock")}
                        } else {
                            {t!("onto-lock")}
                        }
                    }
                }
                if admin && !is_new && !system {
                    button { class: DANGER_BTN, onclick: move |_| deleting.set(true), {t!("common-delete")} }
                }
                if admin {
                    crate::components::save_to::SaveTo { branch: to_branch, compact: true }
                    button {
                        class: PRIMARY_BTN,
                        "data-testid": "onto-save-type",
                        disabled: busy(),
                        onclick: move |_| save(()),
                        {t!("common-save")}
                    }
                }
            },
            div { class: "space-y-4",
                if let Some(lock) = lock() {
                    LockNote { lock }
                }
                if let Some(e) = err_text {
                    p { class: "rounded-md bg-red-50 px-3 py-2 text-sm text-red-700",
                        "{e}"
                    }
                }
                if !system {
                    div { class: SECTION,
                        div { class: "grid grid-cols-1 gap-3 sm:grid-cols-2",
                            div {
                                label { class: LABEL, {t!("onto-key")} }
                                input {
                                    class: INPUT,
                                    "data-testid": "onto-type-key",
                                    disabled: !is_new,
                                    value: "{def.read().key}",
                                    oninput: move |e| def.with_mut(|d| d.key = e.value().trim().to_lowercase()),
                                }
                                p { class: "mt-1 text-xs text-gray-500", {t!("onto-key-help")} }
                            }
                            div {
                                label { class: LABEL, {t!("onto-type-name")} }
                                input {
                                    class: INPUT,
                                    "data-testid": "onto-type-name",
                                    value: "{crate::components::ontology::tr(&def.read().name, &def.read().names)}",
                                    // A typed name replaces the pack translations.
                                    oninput: move |e| {
                                        def.with_mut(|d| {
                                            d.name = e.value();
                                            d.names.clear();
                                        })
                                    },
                                }
                            }
                            div { class: "sm:col-span-2",
                                label {
                                    class: LABEL,
                                    r#for: "onto-type-description",
                                    {t!("onto-description")}
                                }
                                textarea {
                                    id: "onto-type-description",
                                    class: INPUT,
                                    rows: "2",
                                    maxlength: DESCRIPTION_MAX as i64,
                                    "data-testid": "onto-type-description",
                                    value: "{crate::components::ontology::tr(&def.read().description, &def.read().descriptions)}",
                                    // A typed text replaces the pack translations, like the name.
                                    oninput: move |e| {
                                        def.with_mut(|d| {
                                            d.description = e.value();
                                            d.descriptions.clear();
                                        })
                                    },
                                }
                                p { class: "mt-1 text-xs text-gray-500",
                                    {t!("onto-description-help")}
                                }
                            }
                            div {
                                label { class: LABEL, {t!("onto-icon")} }
                                select {
                                    class: INPUT,
                                    onchange: move |e| def.with_mut(|d| d.icon = e.value()),
                                    for i in ICON_NAMES {
                                        option {
                                            key: "{i}",
                                            value: "{i}",
                                            selected: def.read().icon == *i,
                                            "{i}"
                                        }
                                    }
                                }
                            }
                            ColorField { def }
                            LifecycleField {
                                id: "type-life",
                                value: def.read().lifecycle.clone(),
                                saved: stored_life(),
                                on_change: move |l: Lifecycle| {
                                    def.with_mut(|d| {
                                        // Publishing a type publishes its draft properties.
                                        if d.lifecycle == Lifecycle::Experimental && l.is_active() {
                                            for p in &mut d.properties {
                                                if p.lifecycle == Lifecycle::Experimental {
                                                    p.lifecycle = Lifecycle::Active;
                                                }
                                            }
                                        }
                                        d.lifecycle = l;
                                    })
                                },
                            }
                            div {
                                label { class: LABEL, {t!("onto-write-role")} }
                                select {
                                    class: INPUT,
                                    onchange: move |e| {
                                        let role = match e.value().as_str() {
                                            "admin" => WriteRole::Admin,
                                            "owner" => WriteRole::Owner,
                                            _ => WriteRole::Member,
                                        };
                                        def.with_mut(|d| d.write_role = role);
                                    },
                                    option {
                                        value: "member",
                                        selected: def.read().write_role == WriteRole::Member,
                                        {t!("onto-role-member")}
                                    }
                                    option {
                                        value: "admin",
                                        selected: def.read().write_role == WriteRole::Admin,
                                        {t!("onto-role-admin")}
                                    }
                                    option {
                                        value: "owner",
                                        selected: def.read().write_role == WriteRole::Owner,
                                        {t!("onto-role-owner")}
                                    }
                                }
                            }
                        }
                    }
                    div { class: SECTION,
                        h3 { class: "text-sm font-medium text-gray-900", {t!("onto-containment")} }
                        SetEditor {
                            label: t!("onto-may-contain").to_string(),
                            value: def.read().may_contain.clone(),
                            choices: choices.clone(),
                            on_change: move |v| def.with_mut(|d| d.may_contain = v),
                        }
                        SetEditor {
                            label: t!("onto-may-be-contained-in").to_string(),
                            value: def.read().may_be_contained_in.clone(),
                            choices: choices.clone(),
                            on_change: move |v| def.with_mut(|d| d.may_be_contained_in = v),
                        }
                    }
                    FactTimesEditor { def }
                    InterfacesView { def }
                }
                div { class: SECTION,
                    div { class: "flex items-center",
                        h3 { class: "text-sm font-medium text-gray-900", {t!("onto-properties")} }
                        button {
                            class: "ml-auto px-3 py-1 text-sm text-gray-700 border border-gray-300 rounded-lg hover:bg-gray-50",
                            "data-testid": "onto-add-property",
                            onclick: move |_| {
                                def.with_mut(|d| {
                                    // A property added by hand starts as a draft (D1447).
                                    d.properties
                                        .push(PropertyDef {
                                            lifecycle: Lifecycle::Experimental,
                                            constraint: None,
                                            many: false,
                                            ..blank_property()
                                        })
                                });
                            },
                            {t!("onto-add-property")}
                        }
                    }
                    if props_len == 0 {
                        p { class: "text-sm text-gray-500", {t!("onto-no-properties")} }
                    }
                    for i in 0..props_len {
                        PropertyRow {
                            key: "{i}",
                            index: i,
                            def,
                            stored: stored(),
                            draft_type: stored_life() == Lifecycle::Experimental,
                            choices: choices.clone(),
                        }
                    }
                }
                // The extension of a system type holds properties only (D176).
                if !system {
                    ActionsEditor { def, choices: choices.clone() }
                }
                if !is_new {
                    for (process, name) in crate::pages::processes::keys_of(&def.read()) {
                        Link {
                            key: "{process}",
                            class: "block text-sm text-signal-700 hover:underline",
                            to: Route::Processes {
                                id: process.clone(),
                            },
                            {t!("process-open", name : name)}
                        }
                    }
                }
            }
        }
        if versions_open() {
            {
                let all = versions.read().clone().unwrap_or_default();
                let rows = versions
                    .read()
                    .clone()
                    .map(|list| {
                        Ok(
                            list
                                .iter()
                                .map(|v| VersionRow {
                                    version: v.version,
                                    yaml: serde_json::to_string_pretty(&v.def)
                                        .unwrap_or_default(),
                                    created_at: v.created_at.clone(),
                                    provenance: Some(v.provenance.clone()),
                                    note: None,
                                })
                                .collect(),
                        )
                    });
                rsx! {
                    VersionsDrawer {
                        rows,
                        active_version: version(),
                        can_write: admin,
                        on_close: move |_| versions_open.set(false),
                        // Open loads a version into the form: saving it makes it current.
                        on_open: move |row: VersionRow| {
                            if let Some(v) = all.iter().find(|v| v.version == row.version) {
                                def.set(v.def.clone());
                                versions_open.set(false);
                            }
                        },
                    }
                }
            }
        }
        if !breaking.read().is_empty() {
            ConversionDialog {
                breaking: breaking(),
                stored: stored(),
                properties: def.read().properties.clone(),
                busy: busy(),
                on_close: move |_| {
                    breaking.set(Vec::new());
                    conversions.set(Vec::new());
                },
                on_convert: move |more: Vec<Conversion>| {
                    // A property that already holds a value refuses a move: choose again.
                    let full: Vec<String> = breaking
                        .read()
                        .iter()
                        .filter(|b| b.reason == BreakReason::Occupied)
                        .map(|b| b.property.clone())
                        .collect();
                    conversions
                        .with_mut(|c| {
                            c.retain(|c| !c.to.as_ref().is_some_and(|to| full.contains(to)));
                            c.extend(more);
                        });
                    save(());
                },
            }
        }
        if let Some(p) = plan() {
            PlanDialog {
                plan: p,
                conversions: conversions(),
                busy: busy(),
                on_close: move |_| {
                    plan.set(None);
                    conversions.set(Vec::new());
                },
                on_apply: move |_| save(()),
            }
        }
        if locking() {
            LockDialog {
                type_key: def.read().key.clone(),
                locked: lock.read().is_some(),
                on_close: move |_| locking.set(false),
                on_done: move |v: ObjectTypeView| {
                    lock.set(v.lock);
                    locking.set(false);
                },
            }
        }
        if deleting() {
            ConfirmDialog {
                title: t!("onto-delete-type").to_string(),
                message: t!("onto-delete-type-confirm", key : def.read().key.clone()).to_string(),
                confirm_label: t!("common-delete").to_string(),
                on_confirm: move |_| {
                    let key = def.read().key.clone();
                    spawn(async move {
                        match api::ontology::delete_type(&key).await {
                            Ok(_) => on_back.call(()),
                            Err(e) => toasts::error(e),
                        }
                        deleting.set(false);
                    });
                },
                on_cancel: move |_| deleting.set(false),
            }
        }
    }
}

/// `None` (nothing), `*` (any type) or a closed list.
fn non_empty(v: String) -> Option<String> {
    (!v.is_empty()).then_some(v)
}

/// The interfaces the type carries, read-only: a pack declares them (D1443).
#[component]
fn InterfacesView(def: Signal<ObjectTypeDef>) -> Element {
    let implements = def.read().implements.clone();
    if implements.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: SECTION, "data-testid": "onto-interfaces",
            h3 { class: "text-sm font-medium text-gray-900", {t!("onto-interfaces")} }
            p { class: "text-xs text-gray-500", {t!("onto-interfaces-hint")} }
            for (key, fields) in implements {
                div { key: "{key}", class: "space-y-1",
                    p { class: "text-sm font-medium text-gray-900 font-mono", "{key}" }
                    table { class: "w-full text-sm",
                        thead {
                            tr { class: "text-left text-xs text-gray-500",
                                th { class: "font-medium pr-3", {t!("onto-interface-field")} }
                                th { class: "font-medium", {t!("onto-interface-property")} }
                            }
                        }
                        tbody {
                            for (field, prop) in fields {
                                tr { key: "{field}",
                                    td { class: "pr-3 text-gray-700 font-mono", "{field}" }
                                    td { class: "text-gray-700 font-mono", "{prop}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Which properties carry the two dates of a fact (markets-research.md
/// D915): true on (date or date-time), known on (date-time).
#[component]
fn FactTimesEditor(def: Signal<ObjectTypeDef>) -> Element {
    let mut def = def;
    let dated = |date_ok: bool| -> Vec<(String, String)> {
        def.read()
            .properties
            .iter()
            .filter(|p| !p.key.is_empty())
            .filter(|p| {
                matches!(p.kind, PropertyKind::DateTime)
                    || (date_ok && matches!(p.kind, PropertyKind::Date))
            })
            .map(|p| {
                (
                    p.key.clone(),
                    crate::components::ontology::tr(&p.name, &p.names),
                )
            })
            .collect()
    };
    let (events, knowns) = (dated(true), dated(false));
    let event = def.read().times.event_property.clone().unwrap_or_default();
    let known = def.read().times.known_property.clone().unwrap_or_default();
    rsx! {
        div { class: SECTION,
            h3 { class: "text-sm font-medium text-gray-900", {t!("onto-fact-times")} }
            p { class: "text-xs text-gray-500", {t!("onto-fact-times-hint")} }
            div { class: "grid grid-cols-1 sm:grid-cols-2 gap-3",
                div {
                    label { class: LABEL, {t!("onto-valid-at")} }
                    select {
                        class: INPUT,
                        "data-testid": "onto-event-at",
                        onchange: move |e| def.with_mut(|d| d.times.event_property = non_empty(e.value())),
                        option { value: "", selected: event.is_empty(), "—" }
                        for (k, name) in events {
                            option {
                                key: "{k}",
                                value: "{k}",
                                selected: event == k,
                                "{name}"
                            }
                        }
                    }
                }
                div {
                    label { class: LABEL, {t!("onto-known-at")} }
                    select {
                        class: INPUT,
                        "data-testid": "onto-known-at",
                        onchange: move |e| def.with_mut(|d| d.times.known_property = non_empty(e.value())),
                        option { value: "", selected: known.is_empty(), "—" }
                        for (k, name) in knowns {
                            option {
                                key: "{k}",
                                value: "{k}",
                                selected: known == k,
                                "{name}"
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn SetEditor(
    label: String,
    value: Option<TypeSet>,
    choices: Vec<(String, String)>,
    on_change: Callback<Option<TypeSet>>,
) -> Element {
    let mode = match &value {
        None => "none",
        Some(TypeSet::Any) => "any",
        Some(TypeSet::Only(_)) => "only",
    };
    let picked: Vec<String> = match &value {
        Some(TypeSet::Only(k)) => k.clone(),
        _ => Vec::new(),
    };
    rsx! {
        div {
            label { class: LABEL, "{label}" }
            select {
                class: INPUT,
                onchange: move |e| {
                    let v = match e.value().as_str() {
                        "any" => Some(TypeSet::Any),
                        "only" => Some(TypeSet::Only(Vec::new())),
                        _ => None,
                    };
                    on_change.call(v);
                },
                option { value: "none", selected: mode == "none", {t!("onto-set-none")} }
                option { value: "any", selected: mode == "any", {t!("onto-any-type")} }
                option { value: "only", selected: mode == "only", {t!("onto-set-only")} }
            }
            if mode == "only" {
                div { class: "mt-2 flex flex-wrap gap-3",
                    for (k, l) in choices {
                        SetChoice {
                            key: "{k}",
                            value: k.clone(),
                            label: l,
                            picked: picked.clone(),
                            on_change,
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn SetChoice(
    value: String,
    label: String,
    picked: Vec<String>,
    on_change: Callback<Option<TypeSet>>,
) -> Element {
    let on = picked.contains(&value);
    rsx! {
        label { class: "flex items-center gap-1 text-sm text-gray-700",
            input {
                r#type: "checkbox",
                checked: on,
                onchange: move |e| {
                    let mut keys = picked.clone();
                    keys.retain(|k| k != &value);
                    if e.checked() {
                        keys.push(value.clone());
                    }
                    on_change.call(Some(TypeSet::Only(keys)));
                },
            }
            "{label}"
        }
    }
}

#[component]
fn PropertyRow(
    index: usize,
    def: Signal<ObjectTypeDef>,
    stored: Vec<PropertyDef>,
    draft_type: bool,
    choices: Vec<(String, String)>,
) -> Element {
    let Some(p) = def.read().properties.get(index).cloned() else {
        return rsx! {};
    };
    // A stored property of a published type leaves only as a draft or once blocked (D1447).
    let saved = stored
        .iter()
        .find(|s| s.key == p.key)
        .map(|s| s.lifecycle.clone());
    let keep = !draft_type
        && saved
            .as_ref()
            .is_some_and(|l| !l.deletable(crate::components::ontology::lifecycle::today()));
    let mut edit = move |f: Box<dyn FnOnce(&mut PropertyDef)>| {
        def.with_mut(|d| {
            if let Some(p) = d.properties.get_mut(index) {
                f(p);
            }
        });
    };
    let kind = p.kind.wire();
    rsx! {
        div {
            class: "rounded-md border border-gray-200 p-3 space-y-2",
            "data-property-row": "{index}",
            div { class: "grid grid-cols-1 gap-2 sm:grid-cols-4",
                input {
                    class: INPUT,
                    placeholder: t!("onto-key"),
                    "data-testid": "onto-prop-key",
                    value: "{p.key}",
                    oninput: move |e| {
                        let v = e.value().trim().to_lowercase();
                        edit(Box::new(move |p| p.key = v));
                    },
                }
                input {
                    class: INPUT,
                    placeholder: t!("onto-prop-name"),
                    value: "{crate::components::ontology::tr(&p.name, &p.names)}",
                    oninput: move |e| {
                        let v = e.value();
                        edit(
                            Box::new(move |p| {
                                p.name = v;
                                p.names.clear();
                            }),
                        );
                    },
                }
                select {
                    class: INPUT,
                    "data-testid": "onto-prop-kind",
                    onchange: move |e| {
                        let k = kind_default(&e.value());
                        edit(Box::new(move |p| p.kind = k));
                    },
                    for k in KINDS {
                        option { key: "{k}", value: "{k}", selected: *k == kind, {kind_label(k)} }
                    }
                }
                div { class: "flex items-center gap-3",
                    label { class: "flex items-center gap-1 text-xs text-gray-700",
                        input {
                            r#type: "checkbox",
                            checked: p.required,
                            onchange: move |e| {
                                let v = e.checked();
                                edit(Box::new(move |p| p.required = v));
                            },
                        }
                        {t!("onto-required")}
                    }
                    label {
                        class: "flex items-center gap-1 text-xs text-gray-700",
                        title: t!("onto-unique-help"),
                        input {
                            r#type: "checkbox",
                            checked: p.unique,
                            onchange: move |e| {
                                let v = e.checked();
                                edit(
                                    Box::new(move |p| {
                                        p.unique = v;
                                        if !v {
                                            p.unique_with.clear();
                                        }
                                    }),
                                );
                            },
                        }
                        {t!("onto-unique")}
                    }
                    if p.kind.listable() {
                        label {
                            class: "flex items-center gap-1 text-xs text-gray-700",
                            title: t!("onto-many-help"),
                            input {
                                r#type: "checkbox",
                                "data-testid": "onto-prop-many",
                                checked: p.many,
                                onchange: move |e| {
                                    let v = e.checked();
                                    edit(Box::new(move |p| p.many = v));
                                },
                            }
                            {t!("onto-many")}
                        }
                    }
                    button {
                        class: "ml-auto text-xs text-red-700 hover:underline disabled:text-gray-400 disabled:no-underline",
                        disabled: keep,
                        title:
                        if keep {
                            t!("onto-prop-keep-active").to_string()
                        } else {
                            String::new()
                        },
                        onclick: move |_| {
                            def.write().properties.remove(index);
                        },
                        {t!("common-delete")}
                    }
                }
            }
            input {
                class: INPUT,
                placeholder: t!("onto-prop-description"),
                aria_label: t!("onto-prop-description"),
                maxlength: DESCRIPTION_MAX as i64,
                "data-testid": "onto-prop-description",
                value: "{crate::components::ontology::tr(&p.description, &p.descriptions)}",
                oninput: move |e| {
                    let v = e.value();
                    edit(
                        Box::new(move |p| {
                            p.description = v;
                            p.descriptions.clear();
                        }),
                    );
                },
            }
            LifecycleField {
                id: "prop-life-{index}",
                value: p.lifecycle.clone(),
                saved: saved.unwrap_or(Lifecycle::Experimental),
                on_change: move |l| edit(Box::new(move |p| p.lifecycle = l)),
            }
            KindConfig {
                prop: p.clone(),
                choices,
                on_change: move |new| edit(Box::new(move |p| *p = new)),
            }
            if let Some(prop) = def.read().properties.get(index).cloned() {
                EnumDisplay {
                    prop,
                    on_change: move |p| {
                        def.with_mut(|d| {
                            if let Some(slot) = d.properties.get_mut(index) {
                                *slot = p;
                            }
                        })
                    },
                }
            }
        }
    }
}

/// How each value of an enum is shown (D370): its text in the UI language
/// and its colour. The value itself stays the stored key. Shared by the
/// type editor and the link types' attributes.
#[component]
pub(super) fn EnumDisplay(prop: PropertyDef, on_change: Callback<PropertyDef>) -> Element {
    let p = prop;
    let PropertyKind::Enum { values } = &p.kind else {
        return rsx! {};
    };
    // Both UI languages, the current one first.
    let langs = if crate::i18n::current_tag().starts_with("fr") {
        ["fr", "en"]
    } else {
        ["en", "fr"]
    };
    let edit = {
        let p = p.clone();
        move |f: Box<dyn FnOnce(&mut PropertyDef)>| {
            let mut p = p.clone();
            f(&mut p);
            on_change.call(p);
        }
    };
    rsx! {
        div { class: "space-y-1", "data-testid": "onto-enum-display",
            p { class: "text-xs text-gray-600", {t!("onto-enum-display")} }
            for v in values.clone() {
                div { key: "{v}", class: "grid grid-cols-4 items-center gap-2",
                    span { class: "font-mono text-xs text-gray-700", "{v}" }
                    for lang in langs {
                        input {
                            key: "{lang}",
                            class: INPUT,
                            title: "{lang}",
                            placeholder: format!("{lang} · {}", crate::components::ontology::enum_label(&v)),
                            value: p.labels.get(&v).and_then(|n| n.get(lang)).cloned().unwrap_or_default(),
                            oninput: {
                                let (v, edit) = (v.clone(), edit.clone());
                                move |e: FormEvent| {
                                    let (v, text) = (v.clone(), e.value());
                                    edit(Box::new(move |p| set_label(p, &v, lang, &text)));
                                }
                            },
                        }
                    }
                    select {
                        class: INPUT,
                        onchange: {
                            let (v, edit) = (v.clone(), edit.clone());
                            move |e: FormEvent| {
                                let (v, c) = (v.clone(), e.value());
                                edit(Box::new(move |p| set_color(p, &v, &c)));
                            }
                        },
                        option { value: "", {t!("onto-color-none")} }
                        for c in pnex_core::ontology::schema::COLORS {
                            option {
                                key: "{c}",
                                value: "{c}",
                                selected: p.colors.get(&v).map(String::as_str) == Some(*c),
                                {color_label(c)}
                            }
                        }
                    }
                }
            }
        }
    }
}

fn color_label(color: &str) -> String {
    dioxus_i18n::prelude::i18n()
        .try_translate(&format!("onto-color-{color}"))
        .unwrap_or_else(|_| color.to_string())
}

/// Sets the text of `value` in `lang`; an empty text removes it.
fn set_label(p: &mut PropertyDef, value: &str, lang: &str, text: &str) {
    let names = p.labels.entry(value.to_string()).or_default();
    if text.trim().is_empty() {
        names.remove(lang);
    } else {
        names.insert(lang.to_string(), text.to_string());
    }
    if names.is_empty() {
        p.labels.remove(value);
    }
}

/// Drops the texts and colours of values the enum no longer has (the
/// server refuses them).
fn keep_known_values(p: &mut PropertyDef) {
    match &p.kind {
        PropertyKind::Enum { values } => {
            p.labels.retain(|v, _| values.contains(v));
            p.colors.retain(|v, _| values.contains(v));
        }
        _ => {
            p.labels.clear();
            p.colors.clear();
        }
    }
}

/// Sets the colour of `value`; an empty one removes it.
fn set_color(p: &mut PropertyDef, value: &str, color: &str) {
    if color.is_empty() {
        p.colors.remove(value);
    } else {
        p.colors.insert(value.to_string(), color.to_string());
    }
}

pub(super) fn kind_label(kind: &str) -> String {
    dioxus_i18n::prelude::i18n()
        .try_translate(&format!("onto-kind-{}", kind.replace('_', "-")))
        .unwrap_or_else(|_| kind.to_string())
}

/// Kind-specific settings: unit, bounds, enum values, ref target, stream.
#[component]
pub(super) fn KindConfig(
    prop: PropertyDef,
    choices: Vec<(String, String)>,
    on_change: Callback<PropertyDef>,
) -> Element {
    let kind = prop.kind.clone();
    let prop = use_memo(use_reactive!(|(prop,)| prop));
    let set_kind = move |k: PropertyKind| {
        let mut p = prop();
        p.kind = k;
        keep_known_values(&mut p);
        on_change.call(p);
    };
    match kind {
        PropertyKind::Number { unit, min, max } => {
            let unit_s = unit.clone().unwrap_or_default();
            let min_s = min.map(|v| v.to_string()).unwrap_or_default();
            let max_s = max.map(|v| v.to_string()).unwrap_or_default();
            let (u1, u2) = (unit.clone(), unit.clone());
            rsx! {
                div { class: "grid grid-cols-3 gap-2",
                    input {
                        class: INPUT,
                        placeholder: t!("onto-unit"),
                        value: unit_s,
                        oninput: move |e| set_kind(PropertyKind::Number {
                            unit: Some(e.value()).filter(|u| !u.is_empty()),
                            min,
                            max,
                        }),
                    }
                    input {
                        class: INPUT,
                        r#type: "number",
                        placeholder: t!("onto-min"),
                        value: min_s,
                        oninput: move |e| set_kind(PropertyKind::Number {
                            unit: u1.clone(),
                            min: e.value().parse().ok(),
                            max,
                        }),
                    }
                    input {
                        class: INPUT,
                        r#type: "number",
                        placeholder: t!("onto-max"),
                        value: max_s,
                        oninput: move |e| set_kind(PropertyKind::Number {
                            unit: u2.clone(),
                            min,
                            max: e.value().parse().ok(),
                        }),
                    }
                }
            }
        }
        PropertyKind::Series {
            metric,
            unit,
            min,
            max,
        } => {
            let unit_s = unit.clone().unwrap_or_default();
            let min_s = min.map(|v| v.to_string()).unwrap_or_default();
            let max_s = max.map(|v| v.to_string()).unwrap_or_default();
            let (m1, m2, m3) = (metric.clone(), metric.clone(), metric.clone());
            let (u1, u2) = (unit.clone(), unit.clone());
            rsx! {
                div { class: "grid grid-cols-3 gap-2",
                    input {
                        class: INPUT,
                        placeholder: t!("onto-unit"),
                        value: unit_s,
                        oninput: move |e| set_kind(PropertyKind::Series {
                            metric: m1.clone(),
                            unit: Some(e.value()).filter(|u| !u.is_empty()),
                            min,
                            max,
                        }),
                    }
                    input {
                        class: INPUT,
                        r#type: "number",
                        title: t!("onto-series-bounds-help"),
                        placeholder: t!("onto-min"),
                        value: min_s,
                        oninput: move |e| set_kind(PropertyKind::Series {
                            metric: m2.clone(),
                            unit: u1.clone(),
                            min: e.value().parse().ok(),
                            max,
                        }),
                    }
                    input {
                        class: INPUT,
                        r#type: "number",
                        title: t!("onto-series-bounds-help"),
                        placeholder: t!("onto-max"),
                        value: max_s,
                        oninput: move |e| set_kind(PropertyKind::Series {
                            metric: m3.clone(),
                            unit: u2.clone(),
                            min,
                            max: e.value().parse().ok(),
                        }),
                    }
                }
            }
        }
        PropertyKind::Text { max_len } => {
            let v = max_len.map(|n| n.to_string()).unwrap_or_default();
            rsx! {
                input {
                    class: INPUT,
                    r#type: "number",
                    placeholder: t!("onto-max-len"),
                    value: v,
                    oninput: move |e| set_kind(PropertyKind::Text {
                        max_len: e.value().parse().ok(),
                    }),
                }
            }
        }
        PropertyKind::Enum { values } => {
            let v = values.join(", ");
            rsx! {
                input {
                    class: INPUT,
                    placeholder: t!("onto-enum-values"),
                    "data-testid": "onto-enum-values",
                    value: v,
                    oninput: move |e| {
                        let values = e
                            .value()
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        set_kind(PropertyKind::Enum { values });
                    },
                }
            }
        }
        PropertyKind::Ref { to_type } => rsx! {
            select {
                class: INPUT,
                onchange: move |e| set_kind(PropertyKind::Ref {
                    to_type: e.value(),
                }),
                option { value: "", "—" }
                for (k, l) in choices {
                    option { key: "{k}", value: "{k}", selected: k == to_type, "{l}" }
                }
            }
        },
        PropertyKind::Events { stream } => rsx! {
            input {
                class: INPUT,
                placeholder: t!("onto-stream"),
                value: stream,
                oninput: move |e| set_kind(PropertyKind::Events {
                    stream: e.value(),
                }),
            }
        },
        _ => rsx! {},
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    #[test]
    fn enum_texts_and_colours_follow_the_values() {
        let mut p = PropertyDef {
            lifecycle: Default::default(),
            constraint: None,
            many: false,
            key: "status".into(),
            name: String::new(),
            names: Default::default(),
            description: String::new(),
            descriptions: Default::default(),
            kind: PropertyKind::Enum {
                values: vec!["customer".into(), "target".into()],
            },
            required: false,
            unique: false,
            pack: None,
            colors: Default::default(),
            labels: Default::default(),
            classification: Default::default(),
            contact_point: false,
            history: None,
            transitions: Vec::new(),
            due_hours: Default::default(),
            normalize: None,
            unique_with: Vec::new(),
            normalize_by: None,
            final_of: None,
            final_by: None,
            input_of: None,
        };
        set_label(&mut p, "customer", "fr", "Client actif");
        set_color(&mut p, "target", "amber");
        assert_eq!(p.label_of("customer", "fr-FR"), Some("Client actif"));
        p.kind = PropertyKind::Enum {
            values: vec!["customer".into()],
        };
        keep_known_values(&mut p);
        assert!(p.colors.is_empty());
        set_label(&mut p, "customer", "fr", " ");
        assert!(p.labels.is_empty());
    }
}

const SWATCH: &str = "inline-flex h-7 w-7 items-center justify-center rounded-full border-2";

/// The colour of the type's objects in a case graph (cases.md D1511): a category token, or
/// none for the colour of its family.
#[component]
fn ColorField(def: Signal<ObjectTypeDef>) -> Element {
    let current = def.read().color.clone();
    let icon = def.read().icon.clone();
    rsx! {
        div {
            span { class: LABEL, id: "type-color-label", {t!("onto-type-color")} }
            div {
                class: "flex flex-wrap items-center gap-1.5",
                role: "group",
                "aria-labelledby": "type-color-label",
                button {
                    r#type: "button",
                    class: "rounded-md border px-2 py-1 text-xs",
                    class:
                    if current.is_none() {
                        "border-signal text-ink"
                    } else {
                        "border-line text-slate"
                    },
                    "aria-pressed": current.is_none(),
                    onclick: move |_| def.with_mut(|d| d.color = None),
                    {t!("onto-type-color-none")}
                }
                for (i, c) in pnex_core::ontology::TYPE_COLORS.iter().enumerate() {
                    button {
                        key: "{c}",
                        r#type: "button",
                        class:
                        if current.as_deref() == Some(*c) {
                            "{SWATCH} border-ink"
                        } else {
                            "{SWATCH} border-transparent"
                        },
                        style: "background: var(--color-{c}); color: var(--color-surface, #fff)",
                        "aria-pressed": current.as_deref() == Some(*c),
                        "aria-label": t!("onto-type-color-n", n : i + 1),
                        "data-testid": "type-color-{c}",
                        onclick: move |_| def.with_mut(|d| d.color = Some(c.to_string())),
                        TypeIcon { icon: icon.clone(), class: "h-4 w-4" }
                    }
                }
            }
            p { class: "mt-1 text-xs text-gray-500", {t!("onto-type-color-help")} }
        }
    }
}
