//! Agents page (agents.md D757, D761): the agents of the org and their runs.
//! A run opens on its log and its outputs; an output is only downloaded, never shown
//! (R11), and its download needs `agent-artifacts:read`.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::api::error::ApiError;
use crate::app::Route;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::{ListLayout, DANGER_BTN};
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::instruction_picker::{
    use_instructions, use_open_params, values_given, ParamValues,
};
use crate::components::labels_editor::{use_row_labels, LabelChips, LabelsButton};
use crate::components::ui::{FIELD_LABEL, INPUT, TAB, TAB_ACTIVE, TAB_BAR};
use crate::state::access;
use crate::state::toasts;
use pnex_core::agent_runs::{AgentArtifact, AgentRun, ArtifactInput, ArtifactState};
use pnex_core::agents::{Agent, AgentCreate, AgentLevel, AgentRole, AgentRunStart, AgentSpec};
use pnex_core::ai_instructions::{InstructionKind, PromptPin, PromptValues};
use pnex_core::runners::{RunnerJobKind, RunnerJobOutcome, RunnerJobState};

mod agent_editor;
mod builds;
mod env_editor;
mod environments;
mod readiness;
mod registries;
mod runners;

use environments::EnvironmentsTab;
use registries::RegistriesTab;
use runners::RunnersTab;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Agents,
    Runs,
    Environments,
    Registries,
    Runners,
}

/// `2026-10-01T13:44:11.000Z` → `2026-10-01 13:44`.
pub(super) fn short_date(at: &str) -> String {
    at.get(..16).unwrap_or(at).replace('T', " ")
}

/// Names of a comma-separated field, trimmed, empty ones left out.
fn names(text: &str) -> Vec<String> {
    text.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn state_label(run: &AgentRun) -> String {
    match (run.state, run.outcome) {
        (RunnerJobState::Queued, _) => t!("agents-run-queued").to_string(),
        (RunnerJobState::Running, _) => t!("agents-run-running").to_string(),
        (_, Some(RunnerJobOutcome::Succeeded)) => t!("agents-run-succeeded").to_string(),
        (_, Some(RunnerJobOutcome::Stopped)) => t!("agents-run-stopped").to_string(),
        (_, Some(RunnerJobOutcome::Timeout)) => t!("agents-run-timeout").to_string(),
        _ => t!("agents-run-failed").to_string(),
    }
}

/// What played a run (D781).
fn engine_label(engine: RunnerJobKind) -> String {
    match engine {
        RunnerJobKind::InternalLlm => t!("agents-engine-internal_llm").to_string(),
        RunnerJobKind::Sandbox => t!("agents-engine-sandbox").to_string(),
        RunnerJobKind::ServerBrowser => t!("agents-engine-server_browser").to_string(),
        RunnerJobKind::Extension => t!("agents-engine-extension").to_string(),
        other => other.as_str().to_string(),
    }
}

fn output_state(a: &AgentArtifact) -> String {
    match a.state {
        ArtifactState::Pending => t!("agents-output-pending").to_string(),
        ArtifactState::Ready => t!("agents-output-ready").to_string(),
        ArtifactState::Refused => t!("agents-output-refused").to_string(),
        ArtifactState::Missing => t!("agents-output-missing").to_string(),
    }
}

#[component]
pub fn HostedAgents() -> Element {
    let mut tab = use_signal(|| Tab::Agents);
    let mut reload = use_signal(|| 0u32);
    let mut adding = use_signal(|| false);
    let can_write = access::can("agents:write");
    let mut tabs = vec![
        (Tab::Agents, "agents-tab-agents"),
        (Tab::Runs, "agents-tab-runs"),
        (Tab::Environments, "agents-tab-environments"),
        (Tab::Runners, "agents-tab-runners"),
    ];
    if access::can("image-registries:read") {
        tabs.insert(3, (Tab::Registries, "agents-reg-tab"));
    }
    rsx! {
        ListLayout {
            title: t!("agents-title").to_string(),
            subtitle: Some(t!("agents-subtitle").to_string()),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            can_write: can_write && tab() == Tab::Agents,
            add_label: Some(t!("agents-new").to_string()),
            on_add: move |_| adding.set(true),
            tabs: rsx! {
                div { class: TAB_BAR, role: "tablist",
                    for (id, key) in tabs {
                        button {
                            key: "{key}",
                            class: if tab() == id { TAB_ACTIVE } else { TAB },
                            r#type: "button",
                            role: "tab",
                            aria_selected: tab() == id,
                            onclick: move |_| tab.set(id),
                            {t!(key)}
                        }
                    }
                }
            },
            match tab() {
                Tab::Agents => rsx! {
                    AgentsTab { reload, adding, tab }
                },
                Tab::Runs => rsx! {
                    RunsTab { reload }
                },
                Tab::Environments => rsx! {
                    EnvironmentsTab { reload }
                },
                Tab::Registries => rsx! {
                    RegistriesTab { reload }
                },
                Tab::Runners => rsx! {
                    RunnersTab { reload }
                },
            }
        }
    }
}

#[component]
fn AgentsTab(reload: Signal<u32>, adding: Signal<bool>, tab: Signal<Tab>) -> Element {
    let mut page = use_signal(|| 0i64);
    let mut editing = use_signal(|| Option::<String>::None);
    let mut error = use_signal(|| Option::<ApiError>::None);
    let mut confirm_delete = use_signal(|| Option::<String>::None);
    let mut starting = use_signal(|| Option::<Agent>::None);
    let can_delete = access::can("agents:delete");
    let can_run = access::can("agents:run");
    let can_write = access::can("agents:write");
    // D218: label filter ("name" or "name:value"), applied server-side.
    let filter_label = use_signal(String::new);
    let search = use_signal(String::new);
    let list = use_resource(move || {
        let offset = page() * PAGE_SIZE;
        let (label, term) = (filter_label(), search());
        async move {
            let _ = reload();
            api::hosted_agents::agents(PAGE_SIZE, offset, &label, &term).await
        }
    });
    // D218: own labels of the page rows.
    let row_labels = use_row_labels(pnex_core::resources::KIND_AGENT, move || {
        match &*list.value().read() {
            Some(Ok(p)) => p.results.iter().map(|a| a.id.clone()).collect(),
            _ => Vec::new(),
        }
    });
    let (state, is_empty, count, rows) = match &*list.value().read() {
        None => (None, false, 0, Vec::new()),
        Some(Ok(p)) => (Some(Ok(())), p.count == 0, p.count, p.results.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), false, 0, Vec::new()),
    };
    let mut columns = vec![
        Column::new(t!("agents-col-name").to_string(), move |a: &Agent| {
            let description = a.description.clone();
            let labels = row_labels.get(&a.id).cloned().unwrap_or_default();
            rsx! {
                div { class: "text-sm font-medium text-ink", {a.name.clone()} }
                LabelChips { labels }
                if !description.is_empty() {
                    div { class: "text-xs text-slate mt-0.5", {description} }
                }
            }
        }),
        Column::new(t!("agents-col-role").to_string(), |a: &Agent| {
            let role = match a.role {
                AgentRole::Viewer => t!("agents-role-viewer"),
                AgentRole::Member => t!("agents-role-member"),
            };
            rsx! {
                span { class: "text-sm text-slate", {role} }
            }
        }),
        Column::new(t!("agents-col-files").to_string(), |a: &Agent| {
            let ins = a.spec.inputs.join(", ");
            let outs = a
                .spec
                .outputs
                .iter()
                .map(|o| o.name.clone())
                .collect::<Vec<_>>()
                .join(", ");
            rsx! {
                div { class: "text-xs text-slate", {t!("agents-inputs-list", list : ins)} }
                div { class: "text-xs text-slate", {t!("agents-outputs-list", list : outs)} }
            }
        })
        .secondary(),
        Column::new(t!("agents-col-version").to_string(), |a: &Agent| {
            rsx! {
                span { class: "text-sm text-slate", "v{a.version}" }
            }
        })
        .secondary(),
    ];
    columns.push(
        Column::new(t!("common-actions").to_string(), move |a: &Agent| {
            let agent = a.clone();
            let id = a.id.clone();
            let confirm_id = id.clone();
            let open_id = id.clone();
            let label_id = id.clone();
            rsx! {
                div { class: "flex gap-1",
                    LabelsButton {
                        kind: pnex_core::resources::KIND_AGENT.to_string(),
                        id: label_id,
                        can_write,
                        on_changed: move |_| reload.with_mut(|r| *r += 1),
                    }
                    button {
                        class: "px-3 py-1 text-sm border border-gray-300 rounded-lg hover:bg-gray-50",
                        onclick: move |_| editing.set(Some(open_id.clone())),
                        {t!("agents-edit-open")}
                    }
                    if can_run {
                        button {
                            class: "px-3 py-1 text-sm border border-gray-300 rounded-lg hover:bg-gray-50",
                            onclick: move |_| starting.set(Some(agent.clone())),
                            {t!("agents-start")}
                        }
                    }
                    if can_delete {
                        if confirm_delete() == Some(confirm_id.clone()) {
                            button {
                                class: DANGER_BTN,
                                onclick: move |_| {
                                    let id = id.clone();
                                    spawn(async move {
                                        match api::hosted_agents::delete_agent(&id).await {
                                            Ok(()) => {
                                                error.set(None);
                                                reload.with_mut(|r| *r += 1);
                                            }
                                            Err(e) => error.set(Some(e)),
                                        }
                                        confirm_delete.set(None);
                                    });
                                },
                                {t!("agents-confirm-delete")}
                            }
                        } else {
                            button {
                                class: DANGER_BTN,
                                onclick: move |_| confirm_delete.set(Some(confirm_id.clone())),
                                {t!("common-delete")}
                            }
                        }
                    }
                }
            }
        })
        .actions(),
    );
    if let Some(agent_id) = editing() {
        return rsx! {
            agent_editor::AgentEditor {
                agent_id,
                on_back: move |_| {
                    editing.set(None);
                    reload.with_mut(|r| *r += 1);
                },
                on_skills: move |_| {
                    editing.set(None);
                    navigator()
                        .push(crate::app::Route::Skills {
                            id: String::new(),
                        });
                },
            }
        };
    }
    rsx! {
        if adding() {
            NewAgent { adding, editing }
        }
        if let Some(agent) = starting() {
            StartRun {
                agent,
                starting,
                reload,
                tab,
            }
        }
        if let Some(err) = error() {
            div { class: "bg-red-50 border border-red-200 rounded-lg p-4 text-sm text-red-700 mb-6",
                {crate::api::error_i18n::localize(&err)}
            }
        }
        FilterBar {
            SearchInput {
                placeholder: t!("common-search-name").to_string(),
                value: search,
                on_submit: move |_| {},
                page: Some(page),
            }
            LabelFilterInput {
                placeholder: t!("resources-label-filter-placeholder").to_string(),
                value: filter_label,
                on_submit: move |_| page.set(0),
            }
        }
        ListStates {
            state,
            is_empty,
            empty_message: t!("agents-empty").to_string(),
            empty_detail: rsx! {
                p { class: "text-sm text-slate mt-2", {t!("agents-empty-hint")} }
            },
            div { class: "space-y-4",
                DataTable {
                    columns,
                    rows,
                    row_key: RowKey::new(|a: &Agent| a.id.clone()),
                }
                ListPager { count, page }
            }
        }
    }
}

#[component]
fn NewAgent(adding: Signal<bool>, editing: Signal<Option<String>>) -> Element {
    let mut name = use_signal(String::new);
    let mut internal = use_signal(|| false);
    let mut environment = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut form_error = use_signal(|| Option::<ApiError>::None);
    let environments =
        use_resource(move || async move { api::hosted_agents::environments("", "").await });
    let options: Vec<(String, String)> = match &*environments.value().read() {
        Some(Ok(p)) => p
            .results
            .iter()
            .map(|e| (e.id.clone(), e.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    // D1119: the rest is set in the agent's record; the start dialog says what is missing.
    let valid = !name().trim().is_empty();
    let level_card = |on: bool| {
        if on {
            "flex flex-1 min-w-48 items-start gap-2 p-3 rounded-md border border-signal bg-signal-50 text-sm cursor-pointer"
        } else {
            "flex flex-1 min-w-48 items-start gap-2 p-3 rounded-md border border-line-strong text-sm cursor-pointer"
        }
    };
    rsx! {
        FormDialog {
            title: t!("agents-new").to_string(),
            submit_label: t!("agents-new-submit").to_string(),
            on_close: move |_| adding.set(false),
            busy: busy(),
            valid,
            on_submit: move |_| {
                let base = AgentSpec {
                    timeout_secs: 1800,
                    llm_calls_max: Some(200),
                    ..Default::default()
                };
                let spec = if internal() {
                    AgentSpec {
                        level: AgentLevel::Internal,
                        ..base
                    }
                } else {
                    AgentSpec {
                        environment_id: Some(environment()).filter(|e| !e.is_empty()),
                        ..base
                    }
                };
                let input = AgentCreate {
                    name: name().trim().to_string(),
                    description: String::new(),
                    role: AgentRole::Viewer,
                    spec,
                };
                busy.set(true);
                spawn(async move {
                    let result = api::hosted_agents::create_agent(&input).await;
                    busy.set(false);
                    match result {
                        Ok(agent) => {
                            adding.set(false);
                            editing.set(Some(agent.id));
                        }
                        Err(e) => form_error.set(Some(e)),
                    }
                });
            },
            div { class: "space-y-4",
                div {
                    label { r#for: "agent-name", class: FIELD_LABEL, {t!("agents-field-name")} }
                    input {
                        id: "agent-name",
                        class: "{INPUT} w-full",
                        value: "{name}",
                        oninput: move |e| name.set(e.value()),
                    }
                }
                fieldset {
                    legend { class: FIELD_LABEL, {t!("agents-field-level")} }
                    div { class: "flex flex-wrap gap-2",
                        label { class: level_card(!internal()),
                            input {
                                r#type: "radio",
                                name: "agent-level",
                                class: "mt-1",
                                checked: !internal(),
                                onchange: move |_| internal.set(false),
                            }
                            span {
                                span { class: "block font-medium text-ink",
                                    {t!("agents-level-hosted")}
                                }
                                span { class: "block text-xs text-slate",
                                    {t!("agents-level-hosted-hint")}
                                }
                            }
                        }
                        label { class: level_card(internal()),
                            input {
                                r#type: "radio",
                                name: "agent-level",
                                class: "mt-1",
                                checked: internal(),
                                onchange: move |_| internal.set(true),
                            }
                            span {
                                span { class: "block font-medium text-ink",
                                    {t!("agents-level-internal")}
                                }
                                span { class: "block text-xs text-slate",
                                    {t!("agents-level-internal-hint")}
                                }
                            }
                        }
                    }
                }
                div { hidden: internal(),
                    label { r#for: "agent-env", class: FIELD_LABEL,
                        {t!("agents-field-environment-optional")}
                    }
                    select {
                        id: "agent-env",
                        class: "{INPUT} w-full",
                        onchange: move |e| environment.set(e.value()),
                        option { value: "", {t!("agents-field-environment-later")} }
                        for (id, label) in options {
                            option { key: "{id}", value: "{id}", {label} }
                        }
                    }
                }
                p { class: "text-sm text-slate p-3 bg-gray-50 border border-line rounded-md",
                    {t!("agents-new-hint")}
                }
                if let Some(err) = form_error() {
                    div { class: "bg-red-50 border border-red-200 rounded-lg p-3 text-sm text-red-700",
                        {crate::api::error_i18n::localize(&err)}
                    }
                }
            }
        }
    }
}

/// Values of a launch per prompt, and whether each required one is there.
type LaunchValues = std::collections::BTreeMap<String, (PromptValues, bool)>;

/// The parameters a prompt pinned by the agent leaves open, given for this launch.
#[component]
fn LaunchPrompt(pin: PromptPin, name: String, given: Signal<LaunchValues>) -> Element {
    let mut given = given;
    let values = use_signal(serde_json::Map::new);
    let open = use_open_params(&pin).unwrap_or_default();
    let id = pin.prompt_id.clone();
    use_effect(use_reactive((&open, &id), move |(open, id)| {
        let params = values();
        let complete = values_given(&open, &params);
        let sent = PromptValues {
            prompt_id: id.clone(),
            params,
        };
        given.with_mut(|g| g.insert(id, (sent, complete)));
    }));
    if open.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "space-y-3",
            h3 { class: "{FIELD_LABEL} [overflow-wrap:anywhere]",
                {t!("agents-start-prompt", name : name)}
            }
            ParamValues { params: open, prefix: "{pin.prompt_id}-", values }
        }
    }
}

/// Picks one file per declared input, uploads them, then starts the run.
#[component]
fn StartRun(
    agent: Agent,
    starting: Signal<Option<Agent>>,
    reload: Signal<u32>,
    tab: Signal<Tab>,
) -> Element {
    let mut tab = tab;
    let mut files = use_signal(Vec::<(String, Vec<u8>)>::new);
    let mut busy = use_signal(|| false);
    let mut form_error = use_signal(|| Option::<ApiError>::None);
    // D1119: what the run still needs; the start waits for all of it.
    let ready = use_signal(|| None::<bool>);
    let declared = agent.spec.inputs.clone();
    // Values of the prompts whose pin leaves a parameter open (D1174).
    let given = use_signal(LaunchValues::new);
    let names = use_instructions(InstructionKind::Prompt);
    let valid = ready() == Some(true)
        && given.read().values().all(|(_, complete)| *complete)
        && declared
            .iter()
            .all(|name| files().iter().any(|(n, _)| n == name));
    let mut go_to = move |to: Tab| {
        starting.set(None);
        tab.set(to);
    };
    let checked = agent.clone();
    let agent_id = agent.id.clone();
    rsx! {
        FormDialog {
            title: t!("agents-start-title", name : agent.name.clone()).to_string(),
            submit_label: t!("agents-start").to_string(),
            on_close: move |_| starting.set(None),
            busy: busy(),
            valid,
            max_width: "max-w-2xl".to_string(),
            on_submit: move |_| {
                let agent_id = agent_id.clone();
                let picked = files();
                busy.set(true);
                spawn(async move {
                    let mut inputs = Vec::new();
                    for (name, bytes) in picked {
                        match api::hosted_agents::upload_artifact(&name, bytes).await {
                            Ok(a) => {
                                inputs
                                    .push(ArtifactInput {
                                        name,
                                        artifact_id: a.id,
                                    })
                            }
                            Err(e) => {
                                busy.set(false);
                                form_error.set(Some(e));
                                return;
                            }
                        }
                    }
                    let prompts = given
                        .peek()
                        .values()
                        .map(|(v, _)| v.clone())
                        .filter(|v| !v.params.is_empty())
                        .collect();
                    let start = AgentRunStart {
                        inputs,
                        prompts,
                        ..Default::default()
                    };
                    let result = api::hosted_agents::start_run(&agent_id, &start).await;
                    busy.set(false);
                    match result {
                        Ok(_) => {
                            toasts::info(t!("agents-started").to_string());
                            starting.set(None);
                            reload.with_mut(|r| *r += 1);
                        }
                        Err(e) => form_error.set(Some(e)),
                    }
                });
            },
            div { class: "space-y-4",
                div {
                    h3 { class: FIELD_LABEL, {t!("agents-ready-title")} }
                    readiness::ReadinessList {
                        agent: checked,
                        ready,
                        on_runners: move |_| go_to(Tab::Runners),
                        on_environments: move |_| go_to(Tab::Environments),
                    }
                }
                for pin in agent.spec.prompts.clone() {
                    LaunchPrompt {
                        key: "{pin.prompt_id}",
                        name: names
                            .iter()
                            .find(|p| p.id == pin.prompt_id)
                            .map_or(pin.prompt_id.clone(), |p| p.name.clone()),
                        pin,
                        given,
                    }
                }
                if declared.is_empty() {
                    p { class: "text-sm text-slate", {t!("agents-start-no-input")} }
                }
                for name in declared.clone() {
                    div { key: "{name}",
                        label { class: FIELD_LABEL, {t!("agents-start-input", name : name.clone())} }
                        input {
                            r#type: "file",
                            class: "text-sm",
                            onchange: move |evt: FormEvent| {
                                let name = name.clone();
                                async move {
                                    let Some(file) = evt.files().first().cloned() else {
                                        return;
                                    };
                                    let bytes = file.read_bytes().await.map(|b| b.to_vec()).unwrap_or_default();
                                    files
                                        .with_mut(|f| {
                                            f.retain(|(n, _)| n != &name);
                                            f.push((name, bytes));
                                        });
                                }
                            },
                        }
                    }
                }
                if let Some(err) = form_error() {
                    div { class: "bg-red-50 border border-red-200 rounded-lg p-3 text-sm text-red-700",
                        {crate::api::error_i18n::localize(&err)}
                    }
                }
            }
        }
    }
}

#[component]
fn RunsTab(reload: Signal<u32>) -> Element {
    let mut page = use_signal(|| 0i64);
    let mut open = use_signal(|| Option::<AgentRun>::None);
    // D786: every run of the org, one engine when picked.
    let mut engine = use_signal(|| None::<RunnerJobKind>);
    let list = use_resource(move || {
        let offset = page() * PAGE_SIZE;
        let engine = engine();
        async move {
            let _ = reload();
            api::hosted_agents::runs(PAGE_SIZE, offset, engine).await
        }
    });
    let (state, is_empty, count, rows) = match &*list.value().read() {
        None => (None, false, 0, Vec::new()),
        Some(Ok(p)) => (Some(Ok(())), p.count == 0, p.count, p.results.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), false, 0, Vec::new()),
    };
    let columns = vec![
        Column::new(t!("agents-col-started").to_string(), |r: &AgentRun| {
            rsx! {
                span { class: "text-sm text-ink", {short_date(&r.created_at)} }
            }
        }),
        Column::new(t!("agents-col-what").to_string(), |r: &AgentRun| {
            let what = match &r.rule {
                Some(rule) => format!("{} · {rule}", engine_label(r.engine)),
                None => engine_label(r.engine),
            };
            rsx! {
                span { class: "text-sm text-ink", "{what}" }
            }
        }),
        Column::new(t!("agents-col-state").to_string(), |r: &AgentRun| {
            let error = r.error.clone();
            rsx! {
                div { class: "text-sm text-ink", {state_label(r)} }
                if let Some(code) = error {
                    div { class: "text-xs text-alarm", {crate::api::error_i18n::localize_code(&code, None, &code)} }
                }
            }
        }),
        Column::new(t!("agents-col-usage").to_string(), |r: &AgentRun| {
            rsx! {
                span { class: "text-sm text-slate",
                    {t!("agents-usage", calls : r.llm_calls, max : r.llm_calls_max, input : r.input_tokens, output : r.output_tokens)}
                }
            }
        })
        .secondary(),
        Column::new(t!("common-actions").to_string(), move |r: &AgentRun| {
            let run = r.clone();
            // A rule run is read in its site's studio, with its steps.
            if let Some(site) = r.site.clone() {
                return rsx! {
                    Link {
                        class: "px-3 py-1 text-sm border border-gray-300 rounded-lg hover:bg-gray-50",
                        to: crate::app::Route::WebSiteStudio { site },
                        {t!("agents-open-rule")}
                    }
                };
            }
            rsx! {
                button {
                    class: "px-3 py-1 text-sm border border-gray-300 rounded-lg hover:bg-gray-50",
                    onclick: move |_| open.set(Some(run.clone())),
                    {t!("agents-open-run")}
                }
            }
        })
        .actions(),
    ];
    let engines = [
        RunnerJobKind::Sandbox,
        RunnerJobKind::InternalLlm,
        RunnerJobKind::ServerBrowser,
        RunnerJobKind::Extension,
    ];
    rsx! {
        if let Some(run) = open() {
            RunDetail { run, open, reload }
        }
        ListStates {
            state,
            is_empty,
            empty_message: t!("agents-runs-empty").to_string(),
            empty_detail: rsx! {},
            div { class: "space-y-4",
                select {
                    class: "rounded-lg border border-gray-300 px-2 py-1 text-sm",
                    "aria-label": t!("agents-filter-engine").to_string(),
                    "data-testid": "agents-runs-engine",
                    onchange: move |e| {
                        engine.set(RunnerJobKind::parse(&e.value()));
                        page.set(0);
                    },
                    option { value: "", {t!("agents-filter-engine-all")} }
                    for k in engines {
                        option {
                            key: "{k.as_str()}",
                            value: "{k.as_str()}",
                            selected: engine() == Some(k),
                            {engine_label(k)}
                        }
                    }
                }
                DataTable {
                    columns,
                    rows,
                    row_key: RowKey::new(|r: &AgentRun| r.id.clone()),
                }
                ListPager { count, page }
            }
        }
    }
}

/// Merge requests opened for the run's branches (D388). Only forge URLs PneX opened:
/// https on the forge's host, never a `javascript:` or other scheme (R11).
#[component]
fn MergeRequests(urls: Vec<String>) -> Element {
    let urls: Vec<String> = urls
        .into_iter()
        .filter(|u| u.starts_with("https://github.com/"))
        .collect();
    if urls.is_empty() {
        return rsx! {};
    }
    rsx! {
        h3 { class: "text-sm font-semibold text-ink", {t!("agents-merge-requests")} }
        for url in urls {
            a {
                key: "{url}",
                class: "block truncate text-sm text-signal-600 hover:underline",
                href: "{url}",
                target: "_blank",
                rel: "noopener noreferrer",
                {url.clone()}
            }
        }
    }
}

#[component]
fn RunDetail(run: AgentRun, open: Signal<Option<AgentRun>>, reload: Signal<u32>) -> Element {
    let id = run.id.clone();
    let logs_id = id.clone();
    let outputs_id = id.clone();
    let logs = use_resource(move || {
        let id = logs_id.clone();
        async move { api::hosted_agents::run_logs(&id).await }
    });
    let outputs = use_resource(move || {
        let id = outputs_id.clone();
        async move { api::hosted_agents::run_outputs(&id).await }
    });
    let can_stop = access::can("agents:stop")
        && matches!(run.state, RunnerJobState::Queued | RunnerJobState::Running);
    let can_download = access::can("agent-artifacts:read");
    let lines = match &*logs.value().read() {
        Some(Ok(lines)) => lines.clone(),
        _ => Vec::new(),
    };
    let files = match &*outputs.value().read() {
        Some(Ok(p)) => p.results.clone(),
        _ => Vec::new(),
    };
    rsx! {
        crate::components::modal::Modal {
            title: t!("agents-run-title", date : short_date(& run.created_at)).to_string(),
            max_width: "max-w-3xl".to_string(),
            on_close: move |_| open.set(None),
            div { class: "space-y-4",
                div { class: "text-sm text-ink", {state_label(&run)} }
                div { class: "text-sm text-slate",
                    {t!("agents-run-engine", engine : engine_label(run.engine))}
                }
                if let (RunnerJobKind::InternalLlm, Some(agent)) = (run.engine, run.agent_id.clone()) {
                    Link {
                        class: "text-sm text-signal-600 hover:underline",
                        to: Route::Proposals {
                            origin: format!("agent:{agent}"),
                        },
                        {t!("agents-run-proposals")}
                    }
                }
                if can_stop {
                    button {
                        class: DANGER_BTN,
                        onclick: move |_| {
                            let id = id.clone();
                            spawn(async move {
                                match api::hosted_agents::stop_run(&id).await {
                                    Ok(_) => {
                                        open.set(None);
                                        reload.with_mut(|r| *r += 1);
                                    }
                                    Err(e) => toasts::error(e),
                                }
                            });
                        },
                        {t!("agents-stop")}
                    }
                }
                h3 { class: "text-sm font-semibold text-ink", {t!("agents-outputs")} }
                if files.is_empty() {
                    p { class: "text-sm text-slate", {t!("agents-no-outputs")} }
                }
                for file in files {
                    div {
                        key: "{file.id}",
                        class: "flex items-center justify-between gap-2 text-sm",
                        span { class: "font-mono text-ink", {file.name.clone()} }
                        span { class: "text-slate", {output_state(&file)} }
                        if can_download && file.state == ArtifactState::Ready {
                            DownloadButton { artifact: file.clone() }
                        }
                    }
                }
                MergeRequests { urls: run.merge_requests.clone() }
                h3 { class: "text-sm font-semibold text-ink", {t!("agents-log")} }
                if lines.is_empty() {
                    p { class: "text-sm text-slate", {t!("agents-no-log")} }
                } else {
                    pre { class: "max-h-96 overflow-auto rounded-md bg-gray-50 p-3 text-xs leading-5 text-ink",
                        for (i, l) in lines.into_iter().enumerate() {
                            div { key: "{i}",
                                span { class: "text-slate", "{l.container} │ " }
                                "{l.line}"
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Saves an output as a file: never displayed in the app (R11).
#[component]
fn DownloadButton(artifact: AgentArtifact) -> Element {
    let file_name = match artifact.form {
        Some(pnex_core::agent_runs::ArtifactForm::Tar) => format!("{}.tar", artifact.name),
        _ => artifact.name.clone(),
    };
    rsx! {
        button {
            class: "px-2 py-0.5 text-xs border border-gray-300 rounded-md hover:bg-gray-50",
            onclick: move |_| {
                let id = artifact.id.clone();
                let file_name = file_name.clone();
                spawn(async move {
                    match api::hosted_agents::artifact_content(&id).await {
                        Ok(bytes) => {
                            crate::util::trigger_download(
                                &file_name,
                                "application/octet-stream",
                                &bytes,
                            );
                        }
                        Err(e) => toasts::error(e),
                    }
                });
            },
            {t!("agents-download")}
        }
    }
}
