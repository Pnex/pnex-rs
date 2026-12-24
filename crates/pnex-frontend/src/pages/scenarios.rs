//! Page `/scenarios` (ontology-evolution.md D1448): actions played over the real data, then merged as
//! one agreement. The list, then one scenario: its actions in order, an object as the
//! scenario leaves it, and the merge asked in To validate.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{ObjectTypeView, ObjectView};
use pnex_core::ontology::scenario::{ScenarioInput, ScenarioStatus, ScenarioView};
use serde_json::{Map, Value};

use crate::api;
use crate::app::Route;
use crate::components::badges::date_label;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{page_slice, ListPager};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::modal::Modal;
use crate::components::ontology::action_dialog::ActionDialog;
use crate::components::ontology::ref_search::RefSearch;
use crate::components::ontology::{tr, type_label};
use crate::components::ui::{BTN_GHOST, BTN_SECONDARY, BTN_SECONDARY_SM, FIELD_LABEL, INPUT};
use crate::state::access::can;
use crate::state::toasts;

fn status_label(s: ScenarioStatus) -> String {
    match s {
        ScenarioStatus::Open => t!("scenario-status-open"),
        ScenarioStatus::Submitted => t!("scenario-status-submitted"),
        ScenarioStatus::Merged => t!("scenario-status-merged"),
        ScenarioStatus::Discarded => t!("scenario-status-discarded"),
    }
    .to_string()
}

#[component]
pub fn Scenarios(id: String) -> Element {
    let mut reload = use_signal(|| 0u32);
    let on_refresh = move |_| reload.with_mut(|r| *r += 1);
    if !id.is_empty() {
        return rsx! {
            Detail {
                key: "{id}",
                id: id.clone(),
                reload: reload(),
                on_refresh,
            }
        };
    }
    let list = use_resource(move || async move {
        let _ = reload();
        api::ontology::scenarios().await
    });
    let mut creating = use_signal(|| false);
    let mut name = use_signal(String::new);
    let mut branch = use_signal(String::new);
    let branches = use_resource(move || async move {
        match can("ontology.schema:read") {
            true => api::ontology::branches().await.unwrap_or_default(),
            false => Vec::new(),
        }
    });
    let open_branches: Vec<(String, String)> = branches
        .read()
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter(|b| {
            matches!(
                b.status,
                pnex_core::ontology::branch::BranchStatus::Open
                    | pnex_core::ontology::branch::BranchStatus::Submitted
            )
        })
        .map(|b| (b.id, b.name))
        .collect();
    let mut busy = use_signal(|| false);
    let page = use_signal(|| 0i64);
    let all = list.read().clone().and_then(Result::ok).unwrap_or_default();
    let state = list.read().clone().map(|r| r.map(|_| ()));
    let columns = vec![
        Column::new(t!("scenario-col-name").to_string(), |s: &ScenarioView| {
            rsx! {
                span { class: "font-medium text-ink break-words", "{s.name}" }
            }
        }),
        Column::new(t!("scenario-col-status").to_string(), |s: &ScenarioView| {
            let label = status_label(s.status);
            rsx! { "{label}" }
        }),
        Column::new(
            t!("scenario-col-actions").to_string(),
            |s: &ScenarioView| {
                rsx! {
                    span { class: "tabular-nums", "{s.step_count}" }
                }
            },
        ),
        Column::new(
            t!("scenario-col-expires").to_string(),
            |s: &ScenarioView| {
                let at = date_label(&s.expires_at);
                rsx! { "{at}" }
            },
        ),
    ];
    let count = all.len() as i64;
    rsx! {
        ListLayout {
            title: t!("scenario-title").to_string(),
            subtitle: Some(t!("scenario-subtitle").to_string()),
            can_write: can("ontology:write"),
            add_label: Some(t!("scenario-create").to_string()),
            on_add: move |_| {
                name.set(String::new());
                branch.set(String::new());
                creating.set(true);
            },
            on_refresh,
            ListStates {
                state,
                is_empty: all.is_empty(),
                empty_message: t!("scenario-empty").to_string(),
                DataTable {
                    columns,
                    rows: page_slice(&all, page()),
                    row_key: RowKey::new(|s: &ScenarioView| s.id.clone()),
                    on_row_click: move |id: String| {
                        navigator().push(Route::Scenarios { id });
                    },
                }
                ListPager { count, page }
            }
        }
        if creating() {
            FormDialog {
                title: t!("scenario-create").to_string(),
                submit_label: t!("common-create").to_string(),
                busy: busy(),
                valid: !name().trim().is_empty(),
                on_close: move |_| creating.set(false),
                on_submit: move |_| {
                    busy.set(true);
                    let input = ScenarioInput {
                        name: name(),
                        branch: Some(branch()).filter(|b| !b.is_empty()),
                    };
                    spawn(async move {
                        match api::ontology::create_scenario(&input).await {
                            Ok(v) => {
                                creating.set(false);
                                navigator().push(Route::Scenarios { id: v.id });
                            }
                            Err(e) => toasts::error(e),
                        }
                        busy.set(false);
                    });
                },
                label { class: FIELD_LABEL, r#for: "scenario-name", {t!("scenario-name")} }
                input {
                    id: "scenario-name",
                    class: INPUT,
                    maxlength: "200",
                    value: "{name}",
                    oninput: move |e| name.set(e.value()),
                }
                if !open_branches.is_empty() {
                    label { class: FIELD_LABEL, r#for: "scenario-branch", {t!("scenario-branch")} }
                    select {
                        id: "scenario-branch",
                        class: INPUT,
                        onchange: move |e| branch.set(e.value()),
                        option { value: "", {t!("scenario-real-data")} }
                        for (id, name) in open_branches.clone() {
                            option { key: "{id}", value: "{id}", "{name}" }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Detail(id: String, reload: u32, on_refresh: Callback<()>) -> Element {
    let mut changed = use_signal(|| 0u32);
    let key = id.clone();
    let read = use_resource(use_reactive!(|key, reload| async move {
        let _ = (reload, changed());
        api::ontology::scenario(&key).await
    }));
    let mut adding = use_signal(|| false);
    let mut viewing = use_signal(|| None::<(String, String)>);
    let mut busy = use_signal(|| false);
    let v = match &*read.read() {
        Some(Ok(v)) => Some(v.clone()),
        _ => None,
    };
    let state = read.read().clone().map(|r| r.map(|_| ()));
    let write = can("ontology:write");
    let remove = can("ontology:delete");
    let open = v.as_ref().is_some_and(|v| v.status == ScenarioStatus::Open);
    let submitted = v
        .as_ref()
        .is_some_and(|v| v.status == ScenarioStatus::Submitted);
    let title = v.as_ref().map(|v| v.name.clone()).unwrap_or_default();
    let subtitle = v.as_ref().map(|v| status_label(v.status));
    let act = use_callback(move |verb: &'static str| {
        let id = id.clone();
        busy.set(true);
        spawn(async move {
            let r = match verb {
                "discard" => api::ontology::discard_scenario(&id).await.map(|_| ()),
                verb => api::ontology::scenario_move(&id, verb).await.map(|_| ()),
            };
            match r {
                Ok(()) => {
                    toasts::success("toast-saved");
                    changed += 1;
                }
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    });
    let scenario_id = v.as_ref().map(|v| v.id.clone()).unwrap_or_default();
    rsx! {
        ListLayout {
            title,
            subtitle,
            can_write: false,
            on_back: move |_| {
                navigator()
                    .push(Route::Scenarios {
                        id: String::new(),
                    });
            },
            on_refresh: move |_| on_refresh.call(()),
            actions: rsx! {
                if write && open {
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        "data-testid": "scenario-add",
                        onclick: move |_| adding.set(true),
                        {t!("scenario-add")}
                    }
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        disabled: busy() || v.as_ref().is_none_or(|v| v.steps.is_empty()),
                        "data-testid": "scenario-submit",
                        onclick: move |_| act.call("submit"),
                        {t!("scenario-submit")}
                    }
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        disabled: busy(),
                        onclick: move |_| act.call("discard"),
                        {t!("scenario-discard")}
                    }
                }
                if write && submitted {
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        disabled: busy(),
                        onclick: move |_| act.call("reopen"),
                        {t!("scenario-reopen")}
                    }
                }
            },
            ListStates { state, is_empty: false, empty_message: String::new(),
                if let Some(v) = v.clone() {
                    div { class: "space-y-4",
                        p { class: "text-sm text-slate",
                            {
                                match v.status {
                                    ScenarioStatus::Open => {
                                        t!("scenario-open-help", at : date_label(& v.expires_at))
                                    }
                                    ScenarioStatus::Submitted => t!("scenario-submitted-help"),
                                    ScenarioStatus::Merged => t!("scenario-merged-help"),
                                    ScenarioStatus::Discarded => t!("scenario-discarded-help"),
                                }
                            }
                        }
                        if v.steps.is_empty() {
                            p { class: "text-sm text-slate", {t!("scenario-no-actions")} }
                        } else {
                            ol {
                                class: "rounded-lg border border-line bg-white divide-y divide-line",
                                "data-testid": "scenario-steps",
                                for (i, st) in v.steps.iter().cloned().enumerate() {
                                    {
                                        let (sid, step_id) = (v.id.clone(), st.id.clone());
                                        let object = (st.object.id.clone(), st.object.title.clone());
                                        rsx! {
                                            li {
                                                key: "{st.id}",
                                                class: "flex flex-wrap items-center justify-between gap-3 p-3 text-sm",
                                                div { class: "min-w-0",
                                                    p { class: "text-ink break-words",
                                                        span { class: "mr-2 tabular-nums text-slate", "{i + 1}." }
                                                        "{st.action}"
                                                    }
                                                    Link {
                                                        class: "text-signal-700 hover:underline break-words",
                                                        to: Route::OntologyObject {
                                                            id: st.object.id.clone(),
                                                        },
                                                        "{st.object.title}"
                                                    }
                                                }
                                                div { class: "flex gap-2",
                                                    button {
                                                        class: BTN_SECONDARY_SM,
                                                        r#type: "button",
                                                        onclick: move |_| viewing.set(Some(object.clone())),
                                                        {t!("scenario-see")}
                                                    }
                                                    if remove && open {
                                                        button {
                                                            class: BTN_SECONDARY_SM,
                                                            r#type: "button",
                                                            onclick: move |_| {
                                                                let (sid, step_id) = (sid.clone(), step_id.clone());
                                                                spawn(async move {
                                                                    match api::ontology::remove_scenario_step(&sid, &step_id).await {
                                                                        Ok(_) => changed += 1,
                                                                        Err(e) => toasts::error(e),
                                                                    }
                                                                });
                                                            },
                                                            {t!("scenario-remove")}
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if open || submitted {
                            Gap { scenario: v.id.clone() }
                        }
                        Compare { scenario: v.id.clone() }
                    }
                }
            }
        }
        if adding() {
            AddAction {
                scenario: scenario_id.clone(),
                on_close: move |_| adding.set(false),
                on_done: move |_| changed += 1,
            }
        }
        if let Some((object, name)) = viewing() {
            SeenObject {
                scenario: scenario_id.clone(),
                object,
                name,
                on_close: move |_| viewing.set(None),
            }
        }
    }
}

/// The gap of the scenario a `scenario_merge` proposal asks to merge, for the person who decides.
#[component]
pub fn MergeGap(proposal: String) -> Element {
    let all = use_resource(|| async { api::ontology::scenarios().await });
    let Some(Ok(list)) = all.read().clone() else {
        return rsx! {};
    };
    match list
        .into_iter()
        .find(|s| s.proposal_id.as_deref() == Some(proposal.as_str()))
    {
        Some(s) => rsx! {
            Gap { scenario: s.id }
        },
        None => rsx! {},
    }
}

/// The real objects changed since the actions: the merge plays them on the values of now.
#[component]
fn Gap(scenario: String) -> Element {
    let read = use_resource(use_reactive!(|scenario| async move {
        api::ontology::scenario_gap(&scenario).await
    }));
    let Some(Ok(gap)) = read.read().clone() else {
        return rsx! {};
    };
    if gap.objects.is_empty() {
        return rsx! {};
    }
    let cell = |m: &Map<String, Value>, k: &str| match m.get(k) {
        None | Some(Value::Null) => "—".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    };
    rsx! {
        section { class: "space-y-3", "data-testid": "scenario-gap",
            h2 { class: "font-medium text-ink", {t!("scenario-gap")} }
            p { class: "text-sm text-slate", {t!("scenario-gap-help")} }
            for o in gap.objects.iter() {
                div {
                    key: "{o.object.id}",
                    class: "rounded-lg border border-line bg-white p-3 space-y-2",
                    p { class: "font-medium text-ink break-words", "{o.object.title}" }
                    if !o.exact {
                        p { class: "text-sm text-slate", {t!("scenario-gap-unknown")} }
                    }
                    table { class: "w-full text-sm",
                        thead {
                            tr { class: "text-left text-slate",
                                th { class: "font-medium pr-3", {t!("scenario-compare-property")} }
                                th { class: "font-medium pr-3",
                                    {t!("scenario-gap-then", at : date_label(& o.played_at))}
                                }
                                th { class: "font-medium", {t!("scenario-gap-now")} }
                            }
                        }
                        tbody {
                            for k in o.differs.iter() {
                                tr { key: "{k}",
                                    td { class: "pr-3 text-slate break-words", "{k}" }
                                    td { class: "pr-3 break-words", {cell(&o.then, k)} }
                                    td { class: "break-words", {cell(&o.now, k)} }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Another scenario chosen, every object either one acts on: real, here, there.
#[component]
fn Compare(scenario: String) -> Element {
    let mut other = use_signal(String::new);
    let all = use_resource(|| async { api::ontology::scenarios().await });
    let me = scenario.clone();
    let read = use_resource(move || {
        let me = me.clone();
        async move {
            match other() {
                o if o.is_empty() => None,
                o => Some(api::ontology::compare_scenarios(&me, &o).await),
            }
        }
    });
    let choices: Vec<(String, String)> = all
        .read()
        .clone()
        .and_then(Result::ok)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.id != scenario)
        .map(|s| (s.id, s.name))
        .collect();
    if choices.is_empty() {
        return rsx! {};
    }
    let result = read.read().clone().flatten();
    rsx! {
        section { class: "space-y-3", "data-testid": "scenario-compare",
            label { class: FIELD_LABEL, r#for: "scenario-compare", {t!("scenario-compare")} }
            select {
                id: "scenario-compare",
                class: INPUT,
                onchange: move |e| other.set(e.value()),
                option { value: "", {t!("scenario-choose")} }
                for (id, name) in choices {
                    option { key: "{id}", value: "{id}", "{name}" }
                }
            }
            match result {
                None => rsx! {},
                Some(Err(e)) => rsx! {
                    p { class: "text-sm text-alarm", role: "alert", {crate::api::error_i18n::localize(&e)} }
                },
                Some(Ok(c)) => rsx! {
                    Compared { comparison: c }
                },
            }
        }
    }
}

#[component]
fn Compared(comparison: pnex_core::ontology::scenario::ScenarioComparison) -> Element {
    let cell = |m: &Map<String, Value>, k: &str| match m.get(k) {
        None | Some(Value::Null) => "—".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    };
    rsx! {
        if comparison.objects.is_empty() {
            p { class: "text-sm text-slate", {t!("scenario-compare-empty")} }
        }
        for o in comparison.objects.iter() {
            div {
                key: "{o.object.id}",
                class: "rounded-lg border border-line bg-white p-3 space-y-2",
                p { class: "font-medium text-ink break-words", "{o.object.title}" }
                if o.differs.is_empty() {
                    p { class: "text-sm text-slate", {t!("scenario-compare-same")} }
                } else {
                    table { class: "w-full text-sm",
                        thead {
                            tr { class: "text-left text-slate",
                                th { class: "font-medium pr-3", {t!("scenario-compare-property")} }
                                th { class: "font-medium pr-3", {t!("scenario-real-data")} }
                                th { class: "font-medium pr-3", {t!("scenario-compare-this")} }
                                th { class: "font-medium", {t!("scenario-compare-other")} }
                            }
                        }
                        tbody {
                            for k in o.differs.iter() {
                                tr { key: "{k}",
                                    td { class: "pr-3 text-slate break-words", "{k}" }
                                    td { class: "pr-3 break-words", {cell(&o.real, k)} }
                                    td { class: "pr-3 break-words", {cell(&o.left, k)} }
                                    td { class: "break-words", {cell(&o.right, k)} }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Chooses a type, an object and an action, then plays it in the scenario.
#[component]
fn AddAction(scenario: String, on_close: Callback<()>, on_done: Callback<()>) -> Element {
    let types = use_resource(|| async { api::ontology::types().await });
    let mut type_key = use_signal(String::new);
    let mut action = use_signal(String::new);
    let doc = use_signal(Map::<String, Value>::new);
    let mut playing = use_signal(|| false);
    let with_actions: Vec<ObjectTypeView> = types
        .read()
        .clone()
        .and_then(Result::ok)
        .unwrap_or_default()
        .into_iter()
        .filter(|t| !t.def.actions.is_empty())
        .collect();
    let chosen = with_actions
        .iter()
        .find(|t| t.def.key == type_key())
        .cloned();
    let object = doc
        .read()
        .get("object")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if playing() {
        return rsx! {
            ActionDialog {
                object_id: object,
                action_key: action(),
                scenario: scenario.clone(),
                on_close: move |_| on_close.call(()),
                on_done: move |_| on_done.call(()),
            }
        };
    }
    rsx! {
        FormDialog {
            title: t!("scenario-add").to_string(),
            submit_label: t!("scenario-next").to_string(),
            busy: false,
            valid: !object.is_empty() && !action().is_empty(),
            on_close: move |_| on_close.call(()),
            on_submit: move |_| playing.set(true),
            div { class: "space-y-3",
                label { class: FIELD_LABEL, r#for: "scenario-type", {t!("scenario-type")} }
                select {
                    id: "scenario-type",
                    class: INPUT,
                    onchange: move |e| {
                        type_key.set(e.value());
                        action.set(String::new());
                    },
                    option { value: "", {t!("scenario-choose")} }
                    for t in with_actions.iter() {
                        option {
                            key: "{t.def.key}",
                            value: "{t.def.key}",
                            selected: t.def.key == type_key(),
                            {type_label(&t.def)}
                        }
                    }
                }
                if let Some(t) = chosen {
                    RefSearch {
                        key: "{t.def.key}",
                        field: "object".to_string(),
                        label: t!("scenario-object").to_string(),
                        to_type: t.def.key.clone(),
                        doc,
                    }
                    label { class: FIELD_LABEL, r#for: "scenario-action", {t!("scenario-action")} }
                    select {
                        id: "scenario-action",
                        class: INPUT,
                        onchange: move |e| action.set(e.value()),
                        option { value: "", {t!("scenario-choose")} }
                        for a in t.def.actions.iter() {
                            option {
                                key: "{a.key}",
                                value: "{a.key}",
                                selected: a.key == action(),
                                {tr(&a.name, &a.names)}
                            }
                        }
                    }
                }
            }
        }
    }
}

/// An object as the scenario leaves it: its properties, read with the scenario played.
#[component]
fn SeenObject(scenario: String, object: String, name: String, on_close: Callback<()>) -> Element {
    let read = use_resource(use_reactive!(|scenario, object| async move {
        api::ontology::scenario_object(&scenario, &object).await
    }));
    let body = match &*read.read() {
        None => rsx! {
            p { class: "text-sm text-slate", {t!("common-loading")} }
        },
        Some(Err(e)) => rsx! {
            p { class: "text-sm text-alarm", role: "alert", {crate::api::error_i18n::localize(e)} }
        },
        Some(Ok(o)) => rsx! {
            Properties { object: o.clone() }
        },
    };
    rsx! {
        Modal {
            title: t!("scenario-seen-title", object : name.clone()).to_string(),
            max_width: "max-w-lg",
            on_close: move |_| on_close.call(()),
            div { class: "space-y-3", "data-testid": "scenario-object",
                p { class: "text-sm text-slate", {t!("scenario-seen-help")} }
                {body}
            }
        }
    }
}

#[component]
fn Properties(object: ObjectView) -> Element {
    let rows: Vec<(String, String)> = object
        .properties
        .iter()
        .map(|(k, v)| {
            let shown = match v {
                Value::String(s) => s.clone(),
                v => v.to_string(),
            };
            (k.clone(), shown)
        })
        .collect();
    rsx! {
        dl { class: "grid grid-cols-[minmax(0,12rem)_minmax(0,1fr)] gap-x-4 gap-y-1 text-sm",
            for (k, v) in rows {
                dt { key: "{k}", class: "text-slate break-words", "{k}" }
                dd { class: "text-ink break-words", "{v}" }
            }
        }
    }
}
