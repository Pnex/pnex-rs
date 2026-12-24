//! Page `/processes` (business-automation.md D1480–D1482): every status of the org whose
//! changes are declared. One process reads from top to bottom: each state with its objects,
//! then the steps that leave it, who makes them and who decides.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{
    ObjectTypeView, ProcessDecision, ProcessInput, ProcessMove, ProcessState, ProcessStatus,
};
use pnex_core::ontology::proposal::Assignee;
use pnex_core::ontology::schema::{Performer, Transition, DUE_HOURS_MAX};
use pnex_core::ontology::{ObjectTypeDef, PropertyDef, PropertyKind};

use crate::api;
use crate::api::error::ApiError;
use crate::app::Route;
use crate::components::assignee_picker::{use_assignee_choices, AssigneePicker};
use crate::components::badges::date_label;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::decision_dialog::DecisionDialog;
use crate::components::ontology::{tr, type_label, value_label};
use crate::components::routing_editor::steps_label;
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT};
use crate::state::access::can;
use crate::state::toasts;

#[derive(Clone, PartialEq)]
struct Process {
    key: String,
    of: ObjectTypeDef,
    property: PropertyDef,
}

/// The processes of these types, in their order.
pub(crate) fn keys_of(def: &ObjectTypeDef) -> Vec<(String, String)> {
    def.properties
        .iter()
        .filter(|d| !d.transitions.is_empty())
        .map(|d| (format!("{}.{}", def.key, d.key), tr(&d.name, &d.names)))
        .collect()
}

fn processes_of(types: &[ObjectTypeView]) -> Vec<Process> {
    types
        .iter()
        .flat_map(|t| t.def.properties.iter().map(move |d| (&t.def, d)))
        .filter(|(_, d)| !d.transitions.is_empty())
        .map(|(of, d)| Process {
            key: format!("{}.{}", of.key, d.key),
            of: of.clone(),
            property: d.clone(),
        })
        .collect()
}

/// `settings` with `new` in the place of the decision of the same step.
fn with_decision(mut settings: ProcessInput, new: ProcessDecision) -> ProcessInput {
    settings
        .decisions
        .retain(|d| d.from != new.from || d.to != new.to);
    // A decision that says nothing is the default one.
    let named = new.agent_id.is_some() || new.flow_id.is_some();
    if new.automatic || !new.routing.is_empty() || named {
        settings.decisions.push(new);
    }
    settings
}

#[derive(Clone, PartialEq)]
struct Row {
    process: Process,
    status: Option<ProcessStatus>,
}

/// `id`: the key of the process open, else the list.
#[component]
pub fn Processes(id: String) -> Element {
    let mut reload = use_signal(|| 0u32);
    let types = use_resource(move || async move {
        let _ = reload();
        api::ontology::types().await
    });
    let state = types.read().clone().map(|r| r.map(|_| ()));
    let all = match &*types.read() {
        Some(Ok(t)) => processes_of(t),
        _ => Vec::new(),
    };
    let open = all.iter().find(|p| p.key == id).cloned();
    let on_refresh = move |_| reload.with_mut(|r| *r += 1);
    let Some(p) = open else {
        return rsx! {
            ListLayout {
                title: t!("process-title").to_string(),
                subtitle: Some(t!("process-subtitle").to_string()),
                can_write: false,
                on_refresh,
                ListStates {
                    state,
                    is_empty: all.is_empty(),
                    empty_message: t!("process-empty").to_string(),
                    Overview { processes: all, reload: reload() }
                }
            }
        };
    };
    rsx! {
        ListLayout {
            title: type_label(&p.of),
            subtitle: Some(tr(&p.property.name, &p.property.names)),
            can_write: false,
            on_back: move |_| {
                navigator()
                    .push(Route::Processes {
                        id: String::new(),
                    });
            },
            on_refresh,
            Detail { key: "{p.key}", process: p, reload: reload() }
        }
    }
}

#[component]
fn Overview(processes: Vec<Process>, reload: u32) -> Element {
    let rows = use_resource(use_reactive!(|processes, reload| async move {
        let _ = reload;
        let mut out = Vec::new();
        for process in processes {
            let status = api::ontology::process_status(&process.key).await.ok();
            out.push(Row { process, status });
        }
        out
    }));
    let sum = |r: &Row, of: fn(&ProcessState) -> i64| match &r.status {
        Some(s) => s.states.iter().map(of).sum::<i64>().to_string(),
        None => "—".into(),
    };
    let columns = vec![
        Column::new(t!("process-col-name").to_string(), |r: &Row| {
            let (of, name) = (
                type_label(&r.process.of),
                tr(&r.process.property.name, &r.process.property.names),
            );
            rsx! {
                span { class: "block font-medium text-ink break-words", "{of}" }
                span { class: "block text-xs text-slate", "{name}" }
            }
        }),
        Column::new(t!("process-col-objects").to_string(), move |r: &Row| {
            let n = sum(r, |s| s.count);
            rsx! {
                span { class: "tabular-nums", "{n}" }
            }
        }),
        Column::new(t!("process-col-late").to_string(), move |r: &Row| {
            let n = sum(r, |s| s.late);
            let class = match n.as_str() {
                "0" | "—" => "tabular-nums",
                _ => "tabular-nums font-medium text-warn",
            };
            rsx! {
                span { class, "{n}" }
            }
        }),
    ];
    let list = rows.read().clone();
    rsx! {
        ListStates {
            state: list.as_ref().map(|_| Ok::<(), ApiError>(())),
            is_empty: false,
            empty_message: String::new(),
            DataTable {
                columns,
                rows: list.unwrap_or_default(),
                row_key: RowKey::new(|r: &Row| r.process.key.clone()),
                manifest: "Process",
                on_row_click: move |key: String| {
                    navigator().push(Route::Processes { id: key });
                },
            }
        }
    }
}

#[component]
fn Detail(process: Process, reload: u32) -> Element {
    let mut changed = use_signal(|| 0u32);
    let key = process.key.clone();
    let read = use_resource(use_reactive!(|key, reload| async move {
        let _ = (reload, changed());
        let status = api::ontology::process_status(&key).await?;
        // Nothing set yet is not a failure; not knowing what is set is one.
        let set = match can("ontology.schema:read") {
            true => api::ontology::processes().await?,
            false => Vec::new(),
        };
        Ok::<_, ApiError>((status, set.into_iter().find(|s| s.key == key)))
    }));
    let choices = use_assignee_choices();
    let names = choices.read().clone().unwrap_or_default();
    let mut deciding = use_signal(|| None::<Transition>);
    // The step whose agent or flow is being chosen, and the id picked.
    let mut naming = use_signal(|| None::<Transition>);
    let mut picked = use_signal(String::new);
    // The agents and the flows a step may name: empty for who may not read them.
    let machines = use_resource(|| async {
        let agents = api::hosted_agents::agents_all().await.unwrap_or_default();
        let flows = api::flows::list_all().await.unwrap_or_default();
        let agents: Vec<(String, String)> = agents.into_iter().map(|a| (a.id, a.name)).collect();
        let flows: Vec<(String, String)> = flows
            .into_iter()
            .map(|f| (f.id.to_string(), f.name))
            .collect();
        (agents, flows)
    });
    let (agents, flows) = machines.read().clone().unwrap_or_default();
    let mut timing = use_signal(|| None::<String>);
    let mut hours = use_signal(String::new);
    let mut told = use_signal(|| None::<Assignee>);
    let mut busy = use_signal(|| false);

    let (state, status, set) = match &*read.read() {
        None => (None, ProcessStatus::default(), None),
        Some(Ok((status, set))) => (Some(Ok(())), status.clone(), set.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), ProcessStatus::default(), None),
    };
    let exists = set.is_some();
    let settings = set.unwrap_or_else(|| ProcessInput {
        key: process.key.clone(),
        ..Default::default()
    });
    let mut save = move |new: ProcessInput| {
        busy.set(true);
        spawn(async move {
            let nothing =
                new.decisions.is_empty() && new.due_hours.is_empty() && new.remind.is_empty();
            let done = match (nothing, exists) {
                (true, true) => api::ontology::delete_process(&new.key).await.map(|_| ()),
                (true, false) => Ok(()),
                _ => api::ontology::save_process(&new, exists).await.map(|_| ()),
            };
            match done {
                Ok(()) => {
                    toasts::success("toast-saved");
                    deciding.set(None);
                    naming.set(None);
                    timing.set(None);
                    changed += 1;
                }
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    };
    let admin = can("ontology.schema:write");
    let d = process.property.clone();
    let by_state: BTreeMap<String, ProcessState> = status
        .states
        .iter()
        .map(|s| (s.state.clone(), s.clone()))
        .collect();
    let PropertyKind::Enum { values } = d.kind.clone() else {
        return rsx! {};
    };
    let decision = |t: &Transition| {
        let held = settings
            .decisions
            .iter()
            .find(|r| r.from == t.from && r.to == t.to);
        held.cloned().unwrap_or_else(|| ProcessDecision {
            from: t.from.clone(),
            to: t.to.clone(),
            ..Default::default()
        })
    };
    let decides = |t: &Transition| match (t.gated(), decision(t)) {
        // The pack asks for its own approvals, else whoever makes the step decides it.
        (false, _) if !t.approval.is_empty() => steps_label(&names, &t.approval),
        (false, _) => t!("process-decides-self").to_string(),
        (true, r) if r.automatic => t!("onto-rules-automatic").to_string(),
        (true, r) => steps_label(&names, &r.routing.approval),
    };
    let editing = deciding().map(|t| (step_label(&d, &t), decision(&t)));
    let (for_decision, for_delay) = (settings.clone(), settings.clone());
    let for_naming = settings.clone();
    let typed = hours().trim().parse::<u32>().ok();
    let may_be_late = match typed {
        Some(h) => h > 0,
        None => timing().is_some_and(|v| d.due_hours.get(&v).is_some_and(|h| *h > 0)),
    };
    let valid = hours().trim().is_empty() || typed.is_some_and(|h| h <= DUE_HOURS_MAX);
    rsx! {
        ListStates { state, is_empty: false, empty_message: String::new(),
            div { class: "grid gap-6 lg:grid-cols-[minmax(0,2fr)_minmax(0,1fr)]",
                ol {
                    class: "rounded-lg border border-line bg-white divide-y divide-line",
                    "data-testid": "process-states",
                    for v in values {
                        {
                            let s = by_state.get(&v).cloned().unwrap_or_default();
                            let name = value_label(&d, &v);
                            let leaving: Vec<Transition> = d
                                .transitions
                                .iter()
                                .filter(|t| t.from.as_deref() == Some(v.as_str()))
                                .cloned()
                                .collect();
                            let reached = d.transitions.iter().any(|t| t.to == v);
                            let own = settings.due_hours.get(&v).copied();
                            let state_key = v.clone();
                            let who = settings.remind.get(&v).cloned();
                            rsx! {
                                li { key: "{v}", class: "p-4 space-y-3",
                                    div { class: "flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1",
                                        h3 { class: "font-medium text-ink break-words", "{name}" }
                                        p { class: "text-sm text-slate tabular-nums",
                                            Link {
                                                class: "text-signal-700 hover:underline",
                                                "data-testid": "process-objects-{v}",
                                                to: Route::Ontology {
                                                    tab: String::new(),
                                                    type_key: process.of.key.clone(),
                                                    filter: format!("{}:{v}", d.key),
                                                },
                                                {t!("process-count", n : s.count)}
                                            }
                                            if s.late > 0 {
                                                span { class: "ml-3 font-medium text-warn", {t!("process-late-count", n : s.late)} }
                                            }
                                        }
                                    }
                                    if reached {
                                        div { class: "flex flex-wrap items-center gap-3 text-sm text-slate",
                                            if let Some(h) = s.due_hours {
                                                {t!("process-due", n : h)}
                                            } else {
                                                {t!("process-due-none")}
                                            }
                                            if let Some(w) = &who {
                                                span { {t!("process-remind-who", who : names.name(w))} }
                                            }
                                            if admin {
                                                button {
                                                    class: BTN_SECONDARY_SM,
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        hours.set(own.map(|h| h.to_string()).unwrap_or_default());
                                                        told.set(who.clone());
                                                        timing.set(Some(state_key.clone()));
                                                    },
                                                    {t!("process-due-edit")}
                                                }
                                            }
                                        }
                                    }
                                    if !leaving.is_empty() {
                                        ul { class: "space-y-2 border-l-2 border-line pl-4",
                                            for (i, step) in leaving.into_iter().enumerate() {
                                                {
                                                    let to = value_label(&d, &step.to);
                                                    let by = match step.by {
                                                        Some(Performer::Agent) => t!("onto-rules-by-agent"),
                                                        Some(Performer::Flow) => t!("onto-rules-by-flow"),
                                                        _ => t!("process-by-person"),
                                                    };
                                                    let held = decision(&step);
                                                    let named = match (&held.agent_id, held.flow_id) {
                                                        (Some(a), _) => name_of(&agents, a),
                                                        (_, Some(f)) => name_of(&flows, &f.to_string()),
                                                        _ => None,
                                                    };
                                                    let by = match named {
                                                        Some(name) => t!("process-by-named", by : by, name : name),
                                                        None => by,
                                                    };
                                                    let current = held
                                                        .agent_id
                                                        .clone()
                                                        .or(held.flow_id.map(|f| f.to_string()))
                                                        .unwrap_or_default();
                                                    let machine = matches!(step.by, Some(Performer::Agent | Performer::Flow));
                                                    let to_name = step.clone();
                                                    let who = decides(&step);
                                                    let gated = step.gated();
                                                    rsx! {
                                                        li {
                                                            key: "{i}",
                                                            class: "flex flex-wrap items-center justify-between gap-2 text-sm",
                                                            div { class: "min-w-0",
                                                                p { class: "text-ink break-words", {t!("process-step-to", state : to)} }
                                                                p { class: "text-slate break-words", {t!("process-step-who", by : by, who : who)} }
                                                            }
                                                            if admin && gated {
                                                                div { class: "flex flex-wrap gap-2",
                                                                    if machine {
                                                                        button {
                                                                            class: BTN_SECONDARY_SM,
                                                                            r#type: "button",
                                                                            "data-testid": "process-performer-{i}",
                                                                            onclick: move |_| {
                                                                                picked.set(current.clone());
                                                                                naming.set(Some(to_name.clone()));
                                                                            },
                                                                            {t!("process-performer-edit")}
                                                                        }
                                                                    }
                                                                    button {
                                                                        class: BTN_SECONDARY_SM,
                                                                        r#type: "button",
                                                                        onclick: move |_| deciding.set(Some(step.clone())),
                                                                        {t!("process-step-edit")}
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                section { class: "space-y-3", "data-testid": "process-late",
                    h3 { class: "font-medium text-ink", {t!("process-late-title")} }
                    if status.late.is_empty() {
                        p { class: "text-sm text-slate", {t!("process-late-none")} }
                    } else {
                        ul { class: "rounded-lg border border-line bg-white divide-y divide-line",
                            for o in status.late.clone() {
                                li {
                                    key: "{o.object.id}",
                                    class: "p-3 text-sm",
                                    Link {
                                        class: "font-medium text-signal-700 hover:underline break-words",
                                        to: Route::OntologyObject {
                                            id: o.object.id.clone(),
                                        },
                                        "{o.object.title}"
                                    }
                                    p { class: "text-slate",
                                        {
                                            t!(
                                                "process-late-since", state : value_label(& d, & o.state), at : date_label(&
                                                o.since)
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        ProcessMoves { property: d.clone(), moves: status.moves.clone() }
        if let Some((step, rule)) = editing {
            DecisionDialog {
                key: "{step}",
                title: t!("onto-rules-edit", step : step.clone()).to_string(),
                help: t!("onto-rules-edit-help").to_string(),
                automatic_label: t!("onto-rules-automatic-label").to_string(),
                automatic_help: t!("onto-rules-automatic-help").to_string(),
                automatic: rule.automatic,
                routing: rule.routing.clone(),
                expires_hours: None,
                busy: busy(),
                on_close: move |_| deciding.set(None),
                on_save: move |(automatic, routing)| {
                    let new = ProcessDecision {
                        automatic,
                        routing,
                        ..rule.clone()
                    };
                    save(with_decision(for_decision.clone(), new));
                },
            }
        }
        if let Some(step) = naming() {
            PerformerDialog {
                step: step_label(&d, &step),
                agent: step.by == Some(Performer::Agent),
                choices: if step.by == Some(Performer::Agent) { agents.clone() } else { flows.clone() },
                picked: picked(),
                busy: busy(),
                on_pick: move |v: String| picked.set(v),
                on_close: move |_| naming.set(None),
                on_save: move |_| {
                    let v = picked();
                    let agent = step.by == Some(Performer::Agent);
                    let held = for_naming
                        .decisions
                        .iter()
                        .find(|r| r.from == step.from && r.to == step.to)
                        .cloned()
                        .unwrap_or_else(|| ProcessDecision {
                            from: step.from.clone(),
                            to: step.to.clone(),
                            ..Default::default()
                        });
                    let new = ProcessDecision {
                        agent_id: (agent && !v.is_empty()).then(|| v.clone()),
                        flow_id: if agent { None } else { v.parse().ok() },
                        ..held
                    };
                    save(with_decision(for_naming.clone(), new));
                },
            }
        }
        if let Some(v) = timing() {
            FormDialog {
                title: t!("process-due-title", state : value_label(& d, & v)).to_string(),
                submit_label: t!("common-save").to_string(),
                on_close: move |_| timing.set(None),
                on_submit: move |_| {
                    let mut new = for_delay.clone();
                    match typed {
                        Some(h) => new.due_hours.insert(v.clone(), h),
                        None => new.due_hours.remove(&v),
                    };
                    // A state that is never late has nobody to tell.
                    match told().filter(|_| may_be_late) {
                        Some(w) => new.remind.insert(v.clone(), w),
                        None => new.remind.remove(&v),
                    };
                    save(new);
                },
                busy: busy(),
                valid,
                label { class: FIELD_LABEL, r#for: "process-due-hours", {t!("process-due-hours")} }
                input {
                    id: "process-due-hours",
                    class: INPUT,
                    r#type: "number",
                    min: "0",
                    max: "{DUE_HOURS_MAX}",
                    value: "{hours}",
                    oninput: move |e| hours.set(e.value()),
                }
                p { class: FIELD_HELP, {t!("process-due-help")} }
                if may_be_late {
                    AssigneePicker {
                        id: "process-remind",
                        label: t!("process-remind").to_string(),
                        choices: names.clone(),
                        value: told(),
                        on_change: move |w| told.set(w),
                    }
                    p { class: FIELD_HELP, {t!("process-remind-help")} }
                }
            }
        }
    }
}

/// The real process (ontology-evolution.md D1450): the changes the trace kept beside the declared ones.
/// The name of the agent or the flow `id` among `choices`, or a mark that it is gone.
fn name_of(choices: &[(String, String)], id: &str) -> Option<String> {
    let found = choices
        .iter()
        .find(|(i, _)| i == id)
        .map(|(_, n)| n.clone());
    Some(found.unwrap_or_else(|| t!("process-performer-gone").to_string()))
}

/// Chooses the only agent, or the only flow, that may make one step (D1411).
#[component]
fn PerformerDialog(
    step: String,
    agent: bool,
    choices: Vec<(String, String)>,
    picked: String,
    busy: bool,
    on_pick: EventHandler<String>,
    on_close: EventHandler<()>,
    on_save: EventHandler<()>,
) -> Element {
    let any = match agent {
        true => t!("process-performer-any-agent"),
        false => t!("process-performer-any-flow"),
    };
    rsx! {
        FormDialog {
            title: t!("process-performer-title", step : step).to_string(),
            submit_label: t!("common-save").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: move |_| on_save.call(()),
            busy,
            valid: true,
            label { class: FIELD_LABEL, r#for: "process-performer", {t!("process-performer-label")} }
            select {
                id: "process-performer",
                class: INPUT,
                "data-testid": "process-performer-select",
                onchange: move |e| on_pick.call(e.value()),
                option { value: "", selected: picked.is_empty(), "{any}" }
                for (id, name) in choices {
                    option { key: "{id}", value: "{id}", selected: id == picked, "{name}" }
                }
            }
            p { class: FIELD_HELP, {t!("process-performer-help")} }
        }
    }
}

#[component]
fn ProcessMoves(property: PropertyDef, moves: Vec<ProcessMove>) -> Element {
    let mut least = use_signal(|| 1i64);
    let d = property;
    // A declared transition never seen stays: it is what the view is for.
    let shown: Vec<ProcessMove> = moves
        .into_iter()
        .filter(|m| m.count == 0 || m.count >= least())
        .collect();
    let state =
        |v: &Option<String>, none: String| v.as_deref().map_or(none, |v| value_label(&d, v));
    rsx! {
        section { class: "mt-6 space-y-3", "data-testid": "process-moves",
            div { class: "flex flex-wrap items-baseline justify-between gap-3",
                div {
                    h3 { class: "font-medium text-ink", {t!("process-moves-title")} }
                    p { class: "text-sm text-slate", {t!("process-moves-help")} }
                }
                label { class: "flex items-center gap-2 text-sm text-slate",
                    {t!("process-moves-least")}
                    input {
                        class: "{INPUT} w-20",
                        r#type: "number",
                        min: "1",
                        value: "{least}",
                        oninput: move |e| least.set(e.value().trim().parse().unwrap_or(1).max(1)),
                    }
                }
            }
            if shown.is_empty() {
                p { class: "text-sm text-slate", {t!("process-moves-none")} }
            } else {
                table { class: "w-full rounded-lg border border-line bg-white text-sm",
                    thead { class: "text-left text-slate",
                        tr {
                            th { class: "p-3 font-medium", {t!("process-moves-step")} }
                            th { class: "p-3 font-medium text-right", {t!("process-moves-count")} }
                            th { class: "p-3 font-medium text-right", {t!("process-moves-median")} }
                            th { class: "p-3 font-medium", {t!("process-moves-case")} }
                        }
                    }
                    tbody { class: "divide-y divide-line",
                        for m in shown {
                            {
                                let step = format!(
                                    "{} → {}",
                                    state(&m.from, t!("onto-rules-created").to_string()),
                                    state(&m.to, t!("process-moves-cleared").to_string()),
                                );
                                let hours = m
                                    .median_hours
                                    .map(|h| {
                                        t!("process-moves-hours", n : (h * 10.0).round() / 10.0).to_string()
                                    })
                                    .unwrap_or_else(|| "—".to_string());
                                let (case, tone) = match (m.declared, m.count > 0) {
                                    (true, true) => (t!("process-moves-declared-seen"), "text-slate"),
                                    (true, false) => (t!("process-moves-declared-unseen"), "text-slate"),
                                    (false, _) => (t!("process-moves-undeclared"), "font-medium text-warn"),
                                };
                                rsx! {
                                    tr { key: "{step}",
                                        td { class: "p-3 text-ink break-words", "{step}" }
                                        td { class: "p-3 text-right tabular-nums", "{m.count}" }
                                        td { class: "p-3 text-right tabular-nums", "{hours}" }
                                        td { class: "p-3 {tone}", "{case}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn step_label(d: &PropertyDef, t: &Transition) -> String {
    let from = t.from.as_deref().map_or_else(
        || t!("onto-rules-created").to_string(),
        |v| value_label(d, v),
    );
    format!("{from} → {}", value_label(d, &t.to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_one_decision_keeps_the_others() {
        let d = |to: &str, automatic| ProcessDecision {
            from: Some("open".into()),
            to: to.into(),
            automatic,
            ..Default::default()
        };
        let held = ProcessInput {
            decisions: vec![d("a", true), d("c", true)],
            ..Default::default()
        };
        let back = with_decision(held.clone(), d("a", false));
        assert_eq!(back.decisions, [d("c", true)], "back to a person");
        let more = with_decision(held.clone(), d("b", true));
        assert_eq!(more.decisions.len(), 3);
        // Naming who makes the step is a setting too.
        let named = ProcessDecision {
            flow_id: Some(7),
            ..d("b", false)
        };
        assert_eq!(with_decision(held, named).decisions.len(), 3);
    }
}
