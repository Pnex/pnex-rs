//! Prompts and Skills pages (ai-instructions.md D1171, D1178): the org's texts for an LLM.
//! One list and one editor for both kinds; a prompt adds its parameters. Every save is a
//! draft; a person holding `instructions:write` activates a version after
//! comparing it in the common versions drawer (D221, D222). The editor is the common shell.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::api::error::ApiError;
use crate::api::error_i18n::localize;
use crate::app::Route;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::{ListLayout, DANGER_BTN};
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::editor_shell::{Chip, EditorShell, EditorStatus, StatusTone};
use crate::components::instruction_picker::{values_given, ParamValues};
use crate::components::labels_editor::{use_row_labels, LabelChips, LabelsButton};
use crate::components::ui::{BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_LABEL, INPUT};
use crate::components::versions_drawer::{VersionRow, VersionsDrawer};
use crate::state::access;
use pnex_core::agents::{Agent, AgentUpdate};
use pnex_core::ai_instructions::{
    params_in, Instruction, InstructionActivate, InstructionCreate, InstructionKind,
    InstructionTest, InstructionTestResult, InstructionUpdate, PromptPin, SkillPin,
};
use pnex_core::named_query::{NamedParam, ParamKind};

/// `?id=` opens one prompt (search, a link from a flow).
#[component]
pub fn Prompts(id: String) -> Element {
    rsx! {
        InstructionsPage { key: "prompt-{id}", kind: InstructionKind::Prompt, id }
    }
}

/// `?id=` opens one skill; a prompt found there opens too, and its way back is Prompts.
#[component]
pub fn Skills(id: String) -> Element {
    rsx! {
        InstructionsPage { key: "skill-{id}", kind: InstructionKind::Skill, id }
    }
}

#[component]
fn InstructionsPage(kind: InstructionKind, id: String) -> Element {
    let prompt = kind == InstructionKind::Prompt;
    let mut reload = use_signal(|| 0u32);
    let mut page = use_signal(|| 0i64);
    let mut adding = use_signal(|| false);
    let mut open = use_signal(|| Some(id.clone()).filter(|id| !id.is_empty()));
    let mut error = use_signal(|| Option::<ApiError>::None);
    let mut confirm_delete = use_signal(|| Option::<String>::None);
    let can_write = access::can("instructions:write");
    let can_delete = access::can("agents:delete");
    // D218: label filter ("name" or "name:value"), applied server-side.
    let filter_label = use_signal(String::new);
    let search = use_signal(String::new);
    let list = use_resource(move || {
        let offset = page() * PAGE_SIZE;
        let (label, term) = (filter_label(), search());
        async move {
            let _ = reload();
            api::ai_instructions::list(kind, PAGE_SIZE, offset, &label, &term).await
        }
    });
    // D218: own labels of the page rows.
    let row_labels = use_row_labels(pnex_core::resources::KIND_INSTRUCTION, move || match &*list
        .value()
        .read()
    {
        Some(Ok(p)) => p.results.iter().map(|s| s.id.clone()).collect(),
        _ => Vec::new(),
    });
    let (state, is_empty, count, rows) = match &*list.value().read() {
        None => (None, false, 0, Vec::new()),
        Some(Ok(p)) => (Some(Ok(())), p.count == 0, p.count, p.results.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), false, 0, Vec::new()),
    };
    let columns = vec![
        Column::new(
            t!("agents-skill-col-name").to_string(),
            move |s: &Instruction| {
                let description = s.description.clone();
                let labels = row_labels.get(&s.id).cloned().unwrap_or_default();
                rsx! {
                    div { class: "text-sm font-medium text-ink font-mono", {s.name.clone()} }
                    LabelChips { labels }
                    if !description.is_empty() {
                        div {
                            class: "text-xs text-slate mt-0.5 line-clamp-2",
                            title: "{description}",
                            {description.clone()}
                        }
                    }
                }
            },
        ),
        Column::new(
            t!("agents-skill-col-active").to_string(),
            |s: &Instruction| {
                let label = match s.active_number {
                    Some(n) => format!("v{n}"),
                    None => t!("agents-skill-status-draft").to_string(),
                };
                rsx! {
                    span { class: "text-sm text-slate", {label} }
                }
            },
        ),
        Column::new(
            t!("agents-skill-col-latest").to_string(),
            |s: &Instruction| {
                rsx! {
                    span { class: "text-sm text-slate", "v{s.latest_number}" }
                }
            },
        )
        .secondary(),
        Column::new(t!("common-actions").to_string(), move |s: &Instruction| {
            let id = s.id.clone();
            let confirm_id = id.clone();
            let label_id = id.clone();
            rsx! {
                // The row opens the editor: a click here (or in a modal) stays here.
                div {
                    class: "flex items-center justify-end gap-2",
                    onclick: move |e| e.stop_propagation(),
                    LabelsButton {
                        kind: pnex_core::resources::KIND_INSTRUCTION.to_string(),
                        id: label_id,
                        can_write,
                        on_changed: move |_| reload.with_mut(|r| *r += 1),
                    }
                    if can_delete {
                        if confirm_delete() == Some(confirm_id.clone()) {
                            button {
                                class: DANGER_BTN,
                                onclick: move |_| {
                                    let id = id.clone();
                                    spawn(async move {
                                        match api::ai_instructions::delete(&id).await {
                                            Ok(()) => {
                                                error.set(None);
                                                reload.with_mut(|r| *r += 1);
                                            }
                                            Err(e) => error.set(Some(e)),
                                        }
                                        confirm_delete.set(None);
                                    });
                                },
                                {t!("agents-skill-confirm-delete")}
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
    ];
    rsx! {
        if adding() {
            NewInstruction {
                kind,
                adding,
                open,
                reload,
            }
        }
        if let Some(id) = open() {
            div { class: "fixed inset-0 z-30 bg-white",
                {
                    rsx! {
                        InstructionEditor {
                            key: "{id}",
                            id,
                            open,
                            reload,
                        }
                    }
                }
            }
        }
        ListLayout {
            title:
            if prompt {
                t!("prompts-title").to_string()
            } else {
                t!("skills-title").to_string()
            },
            subtitle: Some(
                if prompt {
                    t!("prompts-subtitle").to_string()
                } else {
                    t!("skills-subtitle").to_string()
                },
            ),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            can_write,
            add_label: Some(
                if prompt {
                    t!("prompts-new").to_string()
                } else {
                    t!("agents-skill-new").to_string()
                },
            ),
            on_add: move |_| adding.set(true),
            if let Some(err) = error() {
                div { class: "bg-red-50 border border-red-200 rounded-lg p-4 text-sm text-red-700 mb-6",
                    {localize(&err)}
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
                empty_message:
                if prompt {
                    t!("prompts-empty").to_string()
                } else {
                    t!("agents-skill-empty").to_string()
                },
                empty_detail: rsx! {
                    p { class: "text-sm text-slate mt-2",
                        if prompt {
                            {t!("prompts-empty-hint")}
                        } else {
                            {t!("agents-skill-empty-hint")}
                        }
                    }
                },
                div { class: "space-y-4",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|s: &Instruction| s.id.clone()),
                        on_row_click: move |id: String| open.set(Some(id)),
                    }
                    ListPager { count, page }
                }
            }
        }
    }
}

/// A file read as the text of a skill.
async fn file_text(evt: Event<FormData>) -> Option<String> {
    let file = evt.files().first().cloned()?;
    file.read_string().await.ok()
}

#[component]
fn NewInstruction(
    kind: InstructionKind,
    adding: Signal<bool>,
    open: Signal<Option<String>>,
    reload: Signal<u32>,
) -> Element {
    let prompt = kind == InstructionKind::Prompt;
    let params = use_signal(Vec::<NamedParam>::new);
    let mut name = use_signal(String::new);
    let mut description = use_signal(String::new);
    let mut body = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut form_error = use_signal(|| Option::<ApiError>::None);
    let valid = !name().trim().is_empty() && !body().trim().is_empty();
    let submit = move |_| {
        let input = InstructionCreate {
            kind,
            name: name().trim().to_string(),
            description: description().trim().to_string(),
            body: body(),
            params: params(),
        };
        busy.set(true);
        spawn(async move {
            let result = api::ai_instructions::create(&input).await;
            busy.set(false);
            match result {
                Ok(s) => {
                    adding.set(false);
                    reload.with_mut(|r| *r += 1);
                    open.set(Some(s.id));
                }
                Err(e) => form_error.set(Some(e)),
            }
        });
    };
    let import = move |evt: Event<FormData>| async move {
        if let Some(text) = file_text(evt).await {
            follow(prompt, &text, params);
            body.set(text);
        }
    };
    rsx! {
        FormDialog {
            title:
            if prompt {
                t!("prompts-new").to_string()
            } else {
                t!("agents-skill-new").to_string()
            },
            submit_label: t!("common-create").to_string(),
            on_close: move |_| adding.set(false),
            busy: busy(),
            valid,
            max_width: "max-w-2xl".to_string(),
            on_submit: submit,
            div { class: "space-y-4",
                div {
                    label { r#for: "skill-name", class: FIELD_LABEL, {t!("agents-skill-field-name")} }
                    input {
                        id: "skill-name",
                        class: "{INPUT} w-full font-mono",
                        value: "{name}",
                        oninput: move |e| name.set(e.value()),
                    }
                    p { class: "text-xs text-slate mt-1",
                        if prompt {
                            {t!("prompts-field-name-hint")}
                        } else {
                            {t!("agents-skill-field-name-hint")}
                        }
                    }
                }
                div {
                    label { r#for: "skill-description", class: FIELD_LABEL,
                        {t!("agents-skill-field-description")}
                    }
                    input {
                        id: "skill-description",
                        class: INPUT,
                        value: "{description}",
                        oninput: move |e| description.set(e.value()),
                    }
                }
                div {
                    label { r#for: "skill-body", class: FIELD_LABEL, {t!("agents-skill-field-body")} }
                    textarea {
                        id: "skill-body",
                        class: "{INPUT} h-64 w-full font-mono",
                        value: "{body}",
                        oninput: move |e| {
                            follow(prompt, &e.value(), params);
                            body.set(e.value());
                        },
                    }
                    label { class: "{BTN_SECONDARY_SM} mt-2 cursor-pointer",
                        {t!("agents-skill-import")}
                        input {
                            class: "hidden",
                            r#type: "file",
                            accept: ".md,.markdown,.txt,text/markdown,text/plain",
                            onchange: import,
                        }
                    }
                }
                if prompt {
                    ParamsEditor { params, can_write: true, on_change: move |_| {} }
                }
                p { class: "text-xs text-slate", {draft_hint(kind)} }
                if let Some(e) = form_error() {
                    p { class: "text-sm text-red-700", {localize(&e)} }
                }
            }
        }
    }
}

#[component]
fn InstructionEditor(id: String, open: Signal<Option<String>>, reload: Signal<u32>) -> Element {
    let can_write = access::can("instructions:write");
    let mut tick = use_signal(|| 0u32);
    let mut text = use_signal(String::new);
    let mut params = use_signal(Vec::<NamedParam>::new);
    let mut dirty = use_signal(|| false);
    let mut versions_open = use_signal(|| false);
    let mut pinning = use_signal(|| false);
    let mut testing = use_signal(|| false);
    let mut message = use_signal(|| Option::<String>::None);
    let mut restore_error = use_signal(|| Option::<String>::None);
    let skill_id = id.clone();
    let skill = use_resource(move || {
        let id = skill_id.clone();
        async move {
            let _ = tick();
            api::ai_instructions::get(&id).await
        }
    });
    let versions_id = id.clone();
    let versions = use_resource(move || {
        let id = versions_id.clone();
        async move {
            let _ = tick();
            api::ai_instructions::versions(&id).await
        }
    });
    // The newest text fills the editor, unless a change is being made.
    use_effect(move || {
        let newest = match &*versions.read() {
            Some(Ok(p)) => p
                .results
                .first()
                .map(|v| (v.body.clone(), v.params.clone())),
            _ => None,
        };
        if let Some((body, declared)) = newest {
            if !*dirty.peek() {
                text.set(body);
                params.set(declared);
            }
        }
    });
    let current: Option<Instruction> = skill.read().as_ref().and_then(|r| r.as_ref().ok()).cloned();
    let rows: Option<Result<Vec<VersionRow>, ApiError>> = versions.read().as_ref().map(|r| {
        r.as_ref()
            .map(|p| {
                p.results
                    .iter()
                    .map(|v| VersionRow {
                        version: v.number,
                        yaml: v.body.clone(),
                        created_at: v.created_at.clone(),
                        provenance: Some(v.provenance.clone()),
                        note: None,
                    })
                    .collect()
            })
            .map_err(Clone::clone)
    });
    let status = match current.as_ref() {
        Some(s) => match s.active_number {
            Some(n) if n == s.latest_number => {
                EditorStatus::new(StatusTone::Green, t!("agents-skill-status-active", v : n))
            }
            Some(n) => EditorStatus::new(
                StatusTone::Amber,
                t!("agents-skill-status-review", latest : s.latest_number, active : n),
            ),
            None => EditorStatus::new(StatusTone::Slate, t!("agents-skill-status-draft")),
        },
        None => EditorStatus::new(StatusTone::Slate, t!("agents-skill-status-draft")),
    };
    let kind = current.as_ref().map(|s| s.kind).unwrap_or_default();
    let prompt = kind == InstructionKind::Prompt;
    let title = current.as_ref().map(|s| s.name.clone()).unwrap_or_default();
    let expected = current.as_ref().map(|s| s.version);
    let active = current.as_ref().and_then(|s| s.active_number);
    let save_id = id.clone();
    let save = move |_| {
        let Some(expected_version) = expected else {
            return;
        };
        let id = save_id.clone();
        let input = InstructionUpdate {
            expected_version,
            description: None,
            body: Some(text()),
            params: prompt.then(|| params()),
        };
        spawn(async move {
            match api::ai_instructions::update(&id, &input).await {
                Ok(_) => {
                    dirty.set(false);
                    message.set(None);
                    tick.with_mut(|n| *n += 1);
                    reload.with_mut(|n| *n += 1);
                }
                Err(e) => message.set(Some(localize(&e))),
            }
        });
    };
    let activate_id = id.clone();
    let on_activate = move |number: i32| {
        let Some(expected_version) = expected else {
            return;
        };
        let id = activate_id.clone();
        spawn(async move {
            let input = InstructionActivate {
                number,
                expected_version,
            };
            match api::ai_instructions::activate(&id, &input).await {
                Ok(_) => {
                    restore_error.set(None);
                    versions_open.set(false);
                    tick.with_mut(|n| *n += 1);
                    reload.with_mut(|n| *n += 1);
                }
                Err(e) => restore_error.set(Some(localize(&e))),
            }
        });
    };
    let on_open = move |v: VersionRow| {
        versions_open.set(false);
        let declared = match &*versions.peek() {
            Some(Ok(p)) => p
                .results
                .iter()
                .find(|x| x.number == v.version)
                .map(|x| x.params.clone()),
            _ => None,
        };
        params.set(declared.unwrap_or_default());
        text.set(v.yaml);
        dirty.set(true);
    };
    let import = move |evt: Event<FormData>| async move {
        if let Some(body) = file_text(evt).await {
            follow(prompt, &body, params);
            text.set(body);
            dirty.set(true);
        }
    };
    rsx! {
        EditorShell {
            on_back: move |_| {
                open.set(None);
                // The list of its own kind, without the `?id=` that opened it.
                navigator()
                    .replace(
                        if prompt {
                            Route::Prompts {
                                id: String::new(),
                            }
                        } else {
                            Route::Skills { id: String::new() }
                        },
                    );
            },
            title,
            status,
            version: current.as_ref().map(|s| i64::from(s.latest_number)),
            extra_chips: rsx! {
                if dirty() {
                    Chip {
                        tone: StatusTone::Amber,
                        label: t!("agents-skill-unsaved").to_string(),
                    }
                }
            },
            actions: rsx! {
                if can_write {
                    label { class: "{BTN_SECONDARY_SM} cursor-pointer",
                        {t!("agents-skill-import")}
                        input {
                            class: "hidden",
                            r#type: "file",
                            accept: ".md,.markdown,.txt,text/markdown,text/plain",
                            onchange: import,
                        }
                    }
                }
                button { class: BTN_SECONDARY_SM, onclick: move |_| versions_open.set(true),
                    {t!("agents-skill-versions")}
                }
                if can_write {
                    // What is saved is what plays: a change not saved yet would be ignored.
                    button {
                        class: BTN_SECONDARY_SM,
                        disabled: dirty() || current.is_none(),
                        title: if dirty() { t!("instructions-test-save-first").to_string() } else { String::new() },
                        onclick: move |_| testing.set(true),
                        {t!("instructions-test")}
                    }
                }
                if can_write && active.is_some() {
                    button { class: BTN_SECONDARY_SM, onclick: move |_| pinning.set(true), {t!("agents-skill-pin")} }
                }
                button { class: BTN_PRIMARY_SM, disabled: !can_write || !dirty(), onclick: save,
                    {t!("agents-skill-save")}
                }
            },
            banner: rsx! {
                div { class: "border-b border-line bg-amber-50 px-4 py-2 text-sm text-amber-800",
                    {draft_hint(kind)}
                    if let Some(m) = message() {
                        span { class: "ml-2 text-red-700", "{m}" }
                    }
                }
            },
            canvas: rsx! {
                // The parameters sit beside the text, under it on a phone: never over it.
                div { class: "flex h-full w-full flex-col md:flex-row",
                    textarea {
                        class: "min-h-0 w-full flex-1 resize-none bg-surface p-4 font-mono text-sm text-ink focus:outline-none",
                        aria_label: t!("agents-skill-field-body").to_string(),
                        readonly: !can_write,
                        value: "{text}",
                        oninput: move |e| {
                            follow(prompt, &e.value(), params);
                            text.set(e.value());
                            dirty.set(true);
                        },
                    }
                    aside { class: "max-h-[45%] w-full shrink-0 overflow-y-auto border-t border-line bg-white p-4 md:max-h-none md:w-80 md:border-l md:border-t-0",
                        div { class: "space-y-6",
                            if prompt {
                                ParamsEditor {
                                    params,
                                    can_write,
                                    on_change: move |_| dirty.set(true),
                                }
                            }
                            UsedBy { id: id.clone() }
                        }
                    }
                }
            },
        }
        if testing() {
            if let Some(s) = current.clone() {
                TestDialog { instruction: s, testing }
            }
        }
        if versions_open() {
            VersionsDrawer {
                rows,
                active_version: active.unwrap_or_default(),
                can_write,
                error: restore_error(),
                restore_label: Some(t!("agents-skill-activate").to_string()),
                approve: Some(("ai_instruction", id.clone())),
                on_close: move |_| versions_open.set(false),
                on_open,
                on_restore: on_activate,
            }
        }
        if pinning() {
            if let (Some(s), Some(v)) = (current.clone(), active) {
                PinDialog { instruction: s, version: v, pinning }
            }
        }
    }
}

/// The parameters of a prompt as its text changes; a skill has none.
fn follow(prompt: bool, body: &str, mut params: Signal<Vec<NamedParam>>) {
    if prompt {
        let next = params_in(body, &params.peek());
        if next != *params.peek() {
            params.set(next);
        }
    }
}

fn draft_hint(kind: InstructionKind) -> String {
    match kind {
        InstructionKind::Prompt => t!("prompts-draft-hint").to_string(),
        InstructionKind::Skill => t!("agents-skill-draft-hint").to_string(),
    }
}

const PARAM_KINDS: [(ParamKind, &str, &str); 7] = [
    (ParamKind::Text, "text", "prompts-param-text"),
    (ParamKind::Integer, "integer", "prompts-param-integer"),
    (ParamKind::Number, "number", "prompts-param-number"),
    (ParamKind::Date, "date", "prompts-param-date"),
    (ParamKind::Timestamp, "timestamp", "prompts-param-timestamp"),
    (ParamKind::Uuid, "uuid", "prompts-param-uuid"),
    (ParamKind::Choice, "choice", "prompts-param-choice"),
];

/// The parameters of a prompt: the text names them, a person says what each one is.
#[component]
fn ParamsEditor(
    params: Signal<Vec<NamedParam>>,
    can_write: bool,
    on_change: Callback<()>,
) -> Element {
    rsx! {
        section { class: "space-y-3", "data-testid": "prompt-params",
            h3 { class: "text-sm font-semibold text-ink", {t!("prompts-params")} }
            p { class: "text-xs text-slate", {t!("prompts-params-hint", example : "{{client}}")} }
            for (i, p) in params().into_iter().enumerate() {
                fieldset {
                    key: "{p.name}",
                    class: "min-w-0 space-y-2 border-t border-line pt-3",
                    disabled: !can_write,
                    legend { class: "sr-only", {p.name.clone()} }
                    p { class: "font-mono text-sm text-ink [overflow-wrap:anywhere]",
                        {p.name.clone()}
                    }
                    select {
                        class: INPUT,
                        aria_label: t!("prompts-param-type", name : p.name.clone()).to_string(),
                        onchange: move |e| {
                            if let Some((kind, ..)) = PARAM_KINDS.iter().find(|(_, v, _)| *v == e.value()) {
                                params.write()[i].kind = *kind;
                                on_change.call(());
                            }
                        },
                        for (kind, value, label) in PARAM_KINDS {
                            option {
                                key: "{value}",
                                value,
                                selected: p.kind == kind,
                                {t!(label)}
                            }
                        }
                    }
                    if p.kind == ParamKind::Choice {
                        input {
                            class: INPUT,
                            aria_label: t!("prompts-param-values").to_string(),
                            placeholder: t!("prompts-param-values").to_string(),
                            initial_value: p.values.join(", "),
                            onchange: move |e| {
                                params.write()[i].values = e
                                    .value()
                                    .split(',')
                                    .map(|v| v.trim().to_string())
                                    .filter(|v| !v.is_empty())
                                    .collect();
                                on_change.call(());
                            },
                        }
                    }
                    input {
                        class: INPUT,
                        aria_label: t!("prompts-param-description", name : p.name.clone()).to_string(),
                        placeholder: t!("agents-skill-field-description").to_string(),
                        value: "{p.description}",
                        oninput: move |e| {
                            params.write()[i].description = e.value();
                            on_change.call(());
                        },
                    }
                    label { class: "flex items-center gap-2 text-sm text-ink",
                        input {
                            r#type: "checkbox",
                            class: "h-4 w-4 accent-signal-600",
                            checked: p.optional,
                            onchange: move |e| {
                                params.write()[i].optional = e.checked();
                                on_change.call(());
                            },
                        }
                        {t!("prompts-param-optional")}
                    }
                }
            }
        }
    }
}

/// The flows and agents that cite the instruction: what a new active version reaches.
#[component]
fn UsedBy(id: String) -> Element {
    let uses = use_resource(move || {
        let id = id.clone();
        async move { api::ai_instructions::uses(&id).await }
    });
    let read = uses.value().read().clone();
    rsx! {
        section { class: "space-y-2", "data-testid": "instruction-uses",
            h3 { class: "text-sm font-semibold text-ink", {t!("instructions-uses")} }
            match read {
                None => rsx! {},
                Some(Err(e)) => rsx! {
                    p { class: "text-xs text-red-700", {localize(&e)} }
                },
                Some(Ok(u)) if u.flows.is_empty() && u.agents.is_empty() => rsx! {
                    p { class: "text-xs text-slate", {t!("instructions-uses-none")} }
                },
                Some(Ok(u)) => rsx! {
                    ul { class: "space-y-1 text-sm",
                        for f in u.flows {
                            li { key: "flow-{f.id}", class: "[overflow-wrap:anywhere]",
                                span { class: "text-slate", {t!("instructions-uses-flow")} }
                                " "
                                Link {
                                    class: "text-signal-600 hover:underline",
                                    to: Route::Flows {
                                        id: f.id.to_string(),
                                    },
                                    {f.name.clone()}
                                }
                            }
                        }
                        for a in u.agents {
                            li { key: "agent-{a.id}", class: "[overflow-wrap:anywhere]",
                                span { class: "text-slate", {t!("instructions-uses-agent")} }
                                " "
                                Link {
                                    class: "text-signal-600 hover:underline",
                                    to: Route::HostedAgents {},
                                    {a.name.clone()}
                                }
                                " v{a.number}"
                            }
                        }
                    }
                },
            }
        }
    }
}

/// Plays the newest version on values a person types: nothing is stored nor activated.
#[component]
fn TestDialog(instruction: Instruction, testing: Signal<bool>) -> Element {
    let prompt = instruction.kind == InstructionKind::Prompt;
    let number = instruction.latest_number;
    let values = use_signal(serde_json::Map::new);
    let mut task = use_signal(String::new);
    let mut data = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut played = use_signal(|| Option::<Result<InstructionTestResult, ApiError>>::None);
    let of = instruction.id.clone();
    let declared = use_resource(move || {
        let id = of.clone();
        async move {
            api::ai_instructions::versions(&id)
                .await
                .ok()
                .and_then(|p| p.results.into_iter().find(|v| v.number == number))
                .map(|v| v.params)
        }
    });
    let params: Option<Vec<NamedParam>> = declared.value().read().clone().flatten();
    let valid = if prompt {
        params
            .as_ref()
            .is_some_and(|p| values_given(p, &values.read()))
    } else {
        !task.read().trim().is_empty()
    };
    let id = instruction.id.clone();
    let run = move |()| {
        let id = id.clone();
        let input = InstructionTest {
            number,
            params: values(),
            task: task(),
            data: data(),
        };
        spawn(async move {
            busy.set(true);
            played.set(Some(api::ai_instructions::test(&id, &input).await));
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title: t!("instructions-test-title", v : number).to_string(),
            submit_label:
            if busy() {
                t!("instructions-test-running").to_string()
            } else {
                t!("instructions-test-run").to_string()
            },
            busy: busy(),
            valid,
            max_width: "max-w-2xl".to_string(),
            on_close: move |()| testing.set(false),
            on_submit: run,
            p { class: "text-xs text-slate", {t!("instructions-test-hint")} }
            ParamValues { params: params.unwrap_or_default(), values }
            if !prompt {
                div {
                    label { r#for: "instruction-test-task", class: FIELD_LABEL,
                        {t!("instructions-test-task")}
                    }
                    textarea {
                        id: "instruction-test-task",
                        class: INPUT,
                        rows: "3",
                        value: "{task}",
                        oninput: move |e| task.set(e.value()),
                    }
                }
            }
            div {
                label { r#for: "instruction-test-data", class: FIELD_LABEL,
                    {t!("instructions-test-data")}
                }
                textarea {
                    id: "instruction-test-data",
                    class: "{INPUT} font-mono",
                    rows: "4",
                    value: "{data}",
                    oninput: move |e| data.set(e.value()),
                }
            }
            div { role: "status", "data-testid": "instruction-test-result",
                match played() {
                    None => rsx! {},
                    Some(Err(e)) => rsx! {
                        p { class: "text-sm text-red-700", {localize(&e)} }
                    },
                    Some(Ok(r)) => rsx! {
                        p { class: "mb-1 text-xs text-slate",
                            {t!("instructions-test-by", model : r.model.clone(), ms : r.took_ms)}
                        }
                        // The model's text is shown as it is, never as HTML (R11).
                        div { class: "max-h-80 overflow-y-auto whitespace-pre-wrap rounded-md border border-line bg-gray-50 p-3 text-sm text-ink [overflow-wrap:anywhere]",
                            {r.text.clone()}
                        }
                    },
                }
            }
        }
    }
}

/// Pins the active version of a skill or a prompt on an agent: a new version of its record.
#[component]
fn PinDialog(instruction: Instruction, version: i32, pinning: Signal<bool>) -> Element {
    let prompt = instruction.kind == InstructionKind::Prompt;
    let values = use_signal(serde_json::Map::new);
    let of = instruction.id.clone();
    // The parameters of the version pinned, not those of a newer draft.
    let declared = use_resource(move || {
        let id = of.clone();
        async move {
            api::ai_instructions::versions(&id)
                .await
                .ok()
                .and_then(|p| p.results.into_iter().find(|v| v.number == version))
                .map(|v| v.params)
        }
    });
    let params: Option<Vec<NamedParam>> = declared.value().read().clone().flatten();
    let mut picked = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut form_error = use_signal(|| Option::<ApiError>::None);
    let agents =
        use_resource(move || async move { api::hosted_agents::agents(100, 0, "", "").await });
    let list: Vec<Agent> = match &*agents.value().read() {
        Some(Ok(p)) => p.results.clone(),
        _ => Vec::new(),
    };
    let chosen = list.iter().find(|a| a.id == picked()).cloned();
    let valid = chosen.is_some()
        && params
            .as_ref()
            .is_some_and(|p| values_given(p, &values.read()));
    let submit = move |_| {
        let Some(agent) = chosen.clone() else {
            return;
        };
        let mut spec = agent.spec.clone();
        let id = instruction.id.clone();
        if prompt {
            spec.prompts.retain(|p| p.prompt_id != id);
            spec.prompts.push(PromptPin {
                prompt_id: id,
                version,
                params: values(),
            });
        } else {
            spec.skills.retain(|p| p.skill_id != id);
            spec.skills.push(SkillPin {
                skill_id: id,
                version,
            });
        }
        let input = AgentUpdate {
            expected_version: agent.version,
            description: None,
            spec,
        };
        busy.set(true);
        spawn(async move {
            let result = api::ai_instructions::update_agent(&agent.id, &input).await;
            busy.set(false);
            match result {
                Ok(_) => pinning.set(false),
                Err(e) => form_error.set(Some(e)),
            }
        });
    };
    rsx! {
        FormDialog {
            title: t!("agents-skill-pin").to_string(),
            submit_label: t!("agents-skill-pin").to_string(),
            on_close: move |_| pinning.set(false),
            busy: busy(),
            valid,
            on_submit: submit,
            div { class: "space-y-4",
                div {
                    label { r#for: "skill-pin-agent", class: FIELD_LABEL,
                        {t!("agents-skill-pin-agent")}
                    }
                    select {
                        id: "skill-pin-agent",
                        class: INPUT,
                        onchange: move |e| picked.set(e.value()),
                        option { value: "", {t!("agents-skill-pin-pick")} }
                        for a in list.iter() {
                            option { key: "{a.id}", value: "{a.id}", {a.name.clone()} }
                        }
                    }
                }
                ParamValues { params: params.unwrap_or_default(), values }
                p { class: "text-xs text-slate",
                    if prompt {
                        {t!("prompts-pin-hint", v : version)}
                    } else {
                        {t!("agents-skill-pin-hint", v : version)}
                    }
                }
                if let Some(e) = form_error() {
                    p { class: "text-sm text-red-700", {localize(&e)} }
                }
            }
        }
    }
}
