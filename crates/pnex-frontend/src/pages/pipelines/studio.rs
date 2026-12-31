//! Studio of an org's pipeline (pipelines.md §6.3, D934), in the shared editor
//! shell (D222): the graph of its steps fills the stage, with the first rows of
//! the Table a picked step reads or writes under it; a closable column holds the
//! picked step's form, the YAML document, checked and tested by the server as it
//! is typed, and its schedule (D1088). Versions in the shell (D221).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::datasets::Dataset;
use pnex_core::pipelines::{
    Build, BuildState, BuildStep, BuildTargetKind, PipelineCheck, PipelineProbeResult,
    PipelineRunEnd, PipelineViolation,
};

use super::graph::TableGraph;
use super::modes::{state_status, Mode, ModeTabs};
use super::steps::{doc_steps, last_journal, node_id, step_graph, step_index, texts, StepForm};
use super::stream::{use_stream, StreamButton, StreamCard};
use super::table::SamplePanel;
use super::{
    build_state_label, code_label, schedule_label, schedule_of, tone, BuildSteps, BADGE, SCHEDULES,
};
use crate::api;
use crate::api::error_i18n::{localize, localize_field};
use crate::app::Route;
use crate::components::confirm::ConfirmDialog;
use crate::components::editor_shell::{Chip, EditorShell, StatusTone};
use crate::components::modal::Modal;
use crate::components::ontology::short_time;
use crate::components::ui::{
    BTN_DANGER, BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT, TAB, TAB_ACTIVE,
    TAB_BAR,
};
use crate::components::versions_drawer::{VersionRow, VersionsDrawer};
use crate::state::access::can;
use crate::util::duration_label;

/// Tabs of the Edit mode's column.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Tab {
    Code,
    Step,
    Schedule,
}

async fn sleep_ms(ms: u64) {
    crate::util::sleep(std::time::Duration::from_millis(ms)).await;
}

fn violations_of(e: &api::error::ApiError) -> Vec<PipelineViolation> {
    e.violations()
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// `steps.2.sql` → `Step 3 · sql`, `tests.0.expect.rows` → `Test 1 · expect.rows`.
fn violation_place(path: &str) -> String {
    let mut parts = path.split('.');
    let (head, n) = (
        parts.next(),
        parts.next().and_then(|n| n.parse::<usize>().ok()),
    );
    let rest: Vec<&str> = parts.collect();
    let place = match (head, n) {
        (Some("steps"), Some(n)) => t!("pipe-step-n", n : n + 1).to_string(),
        (Some("tests"), Some(n)) => t!("pipe-test-n", n : n + 1).to_string(),
        _ => return path.to_string(),
    };
    match rest.is_empty() {
        true => place,
        false => format!("{place} · {}", rest.join(".")),
    }
}

#[component]
pub fn PipelineStudio(id: String) -> Element {
    let id = use_signal(|| id);
    let mut reload = use_signal(|| 0u32);
    let mut generation = use_signal(|| 0u32);
    let mut check = use_signal(|| None::<PipelineCheck>);
    let mut yaml = use_signal(String::new);
    let mut version = use_signal(|| None::<i32>);
    let mut dirty = use_signal(|| false);
    let mut opened = use_signal(|| None::<i32>);
    let mut violations = use_signal(Vec::<PipelineViolation>::new);
    let mut selected = use_signal(|| None::<String>);
    // The step picked in the graph, edited in the Step tab (D1088).
    let mut step = use_signal(|| None::<usize>);
    let mut new_kind = use_signal(|| "sql".to_string());
    // Observing comes first (§6.3).
    let mut mode = use_signal(|| Mode::Observe);
    let mut tab = use_signal(|| Tab::Code);
    let mut column = use_signal(|| true);
    let mut message = use_signal(|| None::<String>);
    let mut versions_open = use_signal(|| false);
    let mut confirm_delete = use_signal(|| false);
    let mut plan = use_signal(|| None::<Vec<BuildStep>>);
    let mut build = use_signal(|| None::<Build>);
    let mut gen = use_signal(|| 0u64);
    let mut restore_error = use_signal(|| None::<String>);
    let mut probe_step = use_signal(String::new);
    let mut probe = use_signal(|| None::<(String, PipelineProbeResult)>);
    let mut probing = use_signal(|| false);
    let navigator = use_navigator();
    let can_write = can("pipelines:write");
    let can_run = can("pipelines:run");

    let saved = use_resource(move || async move {
        let _ = reload();
        api::pipelines::get(&id()).await
    });
    let stream = use_stream(saved);
    let stream_state = use_memo(move || {
        stream
            .read()
            .as_ref()?
            .as_ref()?
            .as_ref()
            .ok()
            .map(|s| s.state)
    });
    // Read again when a chained run moves, a run is started or a continuous one changes state.
    let state_row = use_resource(move || async move {
        let _ = (generation(), build().map(|b| b.state), stream_state());
        api::pipelines::board_row(&id()).await
    });
    let tables = use_resource(move || async move {
        let _ = generation();
        api::pipelines::tables("").await
    });
    let versions = use_resource(move || async move {
        let _ = reload();
        api::pipelines::versions(&id()).await
    });

    // A version read from the server opens once: a reload never drops unsaved edits.
    use_effect(move || {
        let Some(Ok(p)) = &*saved.read() else {
            return;
        };
        if *version.peek() == Some(p.version) || *dirty.peek() {
            return;
        }
        let p = p.clone();
        spawn(async move {
            match api::pipelines::validate(&p.document).await {
                Ok(parsed) => {
                    check.set(Some(parsed));
                    yaml.set(p.document.clone());
                    version.set(Some(p.version));
                    violations.set(Vec::new());
                    opened.set(None);
                }
                Err(e) => {
                    violations.set(violations_of(&e));
                    message.set(Some(localize(&e)));
                }
            }
        });
    });

    // The last run's journal: the rows of each step on its node.
    let last_steps = use_resource(move || async move {
        let _ = generation();
        last_journal(&id()).await
    });

    // Code edits: parsed by the server shortly after the last keystroke.
    let mut code_edit = move |text: String| {
        yaml.set(text.clone());
        dirty.set(true);
        gen.with_mut(|g| *g += 1);
        let mine = *gen.peek();
        spawn(async move {
            sleep_ms(400).await;
            if *gen.peek() != mine {
                return;
            }
            match api::pipelines::validate(&text).await {
                Ok(parsed) => {
                    violations.set(Vec::new());
                    check.set(Some(parsed));
                }
                Err(e) => violations.set(violations_of(&e)),
            }
        });
    };

    let mut open_tab = move |to: Tab| {
        message.set(None);
        tab.set(to);
    };

    // A field of the picked step: only its value's bytes change (D1088).
    let set_field = move |(path, value): (Vec<String>, serde_json::Value)| {
        let Some(i) = step() else {
            return;
        };
        let Some(s) = doc_steps(&yaml.peek()).into_iter().nth(i) else {
            return;
        };
        let at = format!("steps.{i}.{}.{}", s.kind, path.join("."));
        match pnex_core::pipeline::edit::set(&yaml.peek(), &at, &value) {
            Ok(text) => {
                message.set(None);
                code_edit(text);
            }
            Err(_) => message.set(Some(t!("pipe-step-edit-failed").to_string())),
        }
    };

    let add_step = move |_| {
        let kind = new_kind();
        match pnex_core::pipeline::edit::add_step(&yaml.peek(), step(), &kind) {
            Ok(text) => {
                message.set(None);
                step.set(Some(step().map_or(0, |i| i + 1)));
                code_edit(text);
            }
            Err(_) => message.set(Some(t!("pipe-step-edit-failed").to_string())),
        }
    };

    // A node picked: its step goes to the Step tab, and the Table it reads
    // or writes, if any, to the sample under the graph.
    let mut pick_step = move |node: String| {
        let i = step_index(&node);
        step.set(i);
        let known = check()
            .map(|c| [c.reads, c.writes].concat())
            .unwrap_or_default();
        let table = i
            .and_then(|i| doc_steps(&yaml.peek()).into_iter().nth(i))
            .and_then(|s| {
                texts(&s.body)
                    .into_iter()
                    .find(|t| known.iter().any(|k| k == t))
                    .map(str::to_string)
            });
        selected.set(table);
        message.set(None);
        tab.set(Tab::Step);
        column.set(true);
    };

    // The code tab selects the lines of the picked step.
    let show_code = move |_| {
        open_tab(Tab::Code);
        let Some(i) = step() else {
            return;
        };
        let text = yaml.peek().clone();
        let Some((a, b)) = pnex_core::pipeline::edit::step_ranges(&text)
            .ok()
            .and_then(|r| r.get(i).copied())
        else {
            return;
        };
        // The textarea counts UTF-16 units.
        let a = text[..a].encode_utf16().count();
        let b = text[..b].encode_utf16().count();
        document::eval(&format!(
            "requestAnimationFrame(() => {{ const t = document.querySelector('[data-testid=pipe-yaml]'); \
             if (t) {{ t.focus(); t.setSelectionRange({a}, {b}); }} }})"
        ));
    };

    let save = move |_| {
        message.set(None);
        let text = yaml();
        let Some(expected) = version() else {
            return;
        };
        spawn(async move {
            match api::pipelines::update(&id(), &text, expected).await {
                Ok(p) => {
                    version.set(Some(p.version));
                    // What was typed while it saved stays on screen, still to save.
                    if *yaml.peek() == text {
                        yaml.set(p.document);
                        dirty.set(false);
                    }
                    opened.set(None);
                    reload.with_mut(|n| *n += 1);
                }
                Err(e) => {
                    violations.set(violations_of(&e));
                    message.set(Some(localize(&e)));
                }
            }
        });
    };

    // Follows a chained run until it ends, then shows what it wrote.
    let mut follow = move |run: Build| {
        let build_id = run.id.clone();
        build.set(Some(run));
        spawn(async move {
            loop {
                sleep_ms(2000).await;
                match api::pipelines::build(&build_id).await {
                    Ok(b) => {
                        let over = b.state != BuildState::Running;
                        build.set(Some(b));
                        if over {
                            generation.with_mut(|n| *n += 1);
                            break;
                        }
                    }
                    Err(e) if e.status == Some(404) => {
                        build.set(None);
                        break;
                    }
                    // The run goes on without us: ask again.
                    Err(_) => {}
                }
            }
        });
    };

    let mut start_build = move || {
        plan.set(None);
        message.set(None);
        spawn(async move {
            match api::pipelines::start_build(BuildTargetKind::Pipeline, &id()).await {
                Ok(b) => follow(b),
                Err(e) => message.set(Some(localize(&e))),
            }
        });
    };

    // A run that brings dependencies along is shown before it starts: an import of an
    // API spends its quota.
    let run_clicked = move |_| {
        message.set(None);
        spawn(async move {
            match api::pipelines::plan(BuildTargetKind::Pipeline, &id()).await {
                Ok(p) if p.steps.len() > 1 => plan.set(Some(p.steps)),
                Ok(_) => start_build(),
                Err(e) => message.set(Some(localize(&e))),
            }
        });
    };

    // Reads the draft as typed, saved or not: a probe writes nothing.
    let probe_clicked = move |step: String| {
        message.set(None);
        probing.set(true);
        let text = yaml();
        spawn(async move {
            match api::pipelines::probe(&text, &step, Some(&id())).await {
                Ok(r) => probe.set(Some((step, r))),
                Err(e) => {
                    probe.set(None);
                    message.set(Some(localize(&e)));
                }
            }
            probing.set(false);
        });
    };

    // A table the document reads and the org lacks: made, then opened to be filled.
    let create_table = move |name: String| {
        spawn(async move {
            match api::pipelines::create_table(&name).await {
                Ok(d) => {
                    navigator.push(Route::PipelineTable { id: d.id });
                }
                Err(e) => message.set(Some(localize(&e))),
            }
        });
    };

    // ── derived view ──
    let known: Vec<Dataset> = match &*tables.read() {
        Some(Ok(v)) => v.clone(),
        _ => Vec::new(),
    };
    let dataset_of = |name: &str| known.iter().find(|t| t.name == name).cloned();
    let steps = doc_steps(&yaml());
    let journal = match &*last_steps.read() {
        Some(Some(j)) => j.clone(),
        _ => Vec::new(),
    };
    let continuous = steps.iter().any(|s| s.kind == "stream");
    let (nodes, edges) = step_graph(&steps, &journal);
    let picked_step = step().and_then(|i| steps.get(i).cloned().map(|s| (i, s)));
    let step_kinds: Vec<String> = pnex_core::pipeline::form::step_fields()
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    let picked = selected();
    let picked_dataset = picked.as_deref().and_then(dataset_of);
    // A table the document reads and the org lacks: made here, then filled.
    let missing = picked.clone().filter(|_| picked_dataset.is_none());
    let reads: Vec<String> = check().map(|c| c.reads).unwrap_or_default();
    let has_errors = !violations().is_empty();
    let running = build().is_some_and(|b| b.state == BuildState::Running);
    let name = match &*saved.read() {
        Some(Ok(p)) => p.name.clone(),
        _ => String::new(),
    };
    let current_schedule = match &*saved.read() {
        Some(Ok(p)) => schedule_of(&p.recurrence),
        _ => String::new(),
    };
    let next_run = match &*saved.read() {
        Some(Ok(p)) => p.next_run_at.clone(),
        _ => None,
    };
    let status = state_status(match &*state_row.read() {
        Some(Ok(row)) => row.as_ref(),
        _ => None,
    });
    // The chained run beside the state, while there is one.
    let build_chip = build().map(|b| {
        (
            match b.state {
                BuildState::Done => StatusTone::Green,
                BuildState::Failed => StatusTone::Red,
                BuildState::Running => StatusTone::Amber,
            },
            build_state_label(b.state),
        )
    });
    let column_button = if column() {
        format!("{BTN_SECONDARY_SM} border-signal text-signal")
    } else {
        BTN_SECONDARY_SM.to_string()
    };
    let run_title = if dirty() {
        t!("pipe-save-before-run").to_string()
    } else {
        String::new()
    };
    let rows: Option<Result<Vec<VersionRow>, api::error::ApiError>> =
        versions.read().clone().map(|r| {
            r.map(|list| {
                list.into_iter()
                    .map(|v| VersionRow {
                        version: v.version,
                        yaml: v.document,
                        created_at: v.created_at,
                        provenance: Some(v.provenance),
                        note: None,
                    })
                    .collect()
            })
        });
    rsx! {
        EditorShell {
            on_back: move |_| {
                navigator.push(Route::Pipelines {});
            },
            title: name.clone(),
            status,
            version: version().map(i64::from),
            extra_chips: rsx! {
                if let Some((tone, label)) = build_chip {
                    Chip { tone, label }
                }
                if dirty() {
                    Chip { tone: StatusTone::Amber, label: t!("pipe-unsaved").to_string() }
                }
                if let Some(v) = opened() {
                    Chip {
                        tone: StatusTone::Purple,
                        label: t!("web-sites-version-opened", v : v).to_string(),
                    }
                }
            },
            actions: rsx! {
                ModeTabs {
                    modes: vec![Mode::Observe, Mode::Edit, Mode::Lineage],
                    current: mode(),
                    on_pick: move |m| {
                        message.set(None);
                        mode.set(m);
                    },
                }
                if mode() == Mode::Edit {
                    button {
                        class: "{column_button}",
                        "aria-pressed": column(),
                        onclick: move |_| column.toggle(),
                        {t!("pipe-column")}
                    }
                    button { class: BTN_SECONDARY_SM, onclick: move |_| versions_open.set(true),
                        {t!("web-sites-versions")}
                    }
                }
                if continuous {
                    StreamButton {
                        id: id(),
                        stream,
                        blocked: has_errors || dirty(),
                        title: "{run_title}",
                        on_error: move |e| message.set(e),
                    }
                } else {
                    button {
                        class: BTN_SECONDARY_SM,
                        disabled: !can_run || has_errors || dirty() || running,
                        title: "{run_title}",
                        "data-testid": "pipe-run",
                        onclick: run_clicked,
                        {t!("pipe-run")}
                    }
                }
                if mode() == Mode::Edit {
                    button {
                        class: BTN_PRIMARY_SM,
                        disabled: !can_write || has_errors || !dirty(),
                        "data-testid": "pipe-save",
                        onclick: save,
                        {t!("pipe-save")}
                    }
                }
            },
            canvas: rsx! {
                if mode() == Mode::Observe {
                    div { class: "h-full w-full overflow-y-auto bg-canvas",
                        div { class: "mx-auto max-w-[1360px] p-5",
                            if let Some(m) = message() {
                                p {
                                    class: "mb-3 text-sm text-alarm",
                                    "data-testid": "pipe-message",
                                    "{m}"
                                }
                            }
                            if let Some(Some(Ok(s))) = stream.read().clone() {
                                StreamCard { s, saved: version() }
                            }
                            if let Some(b) = build() {
                                div { class: "mb-5 rounded-lg border border-line bg-surface p-3",
                                    if let Some(code) = b.code.clone() {
                                        p { class: "mb-2 text-sm text-alarm", "{code_label(&code, b.args.as_ref())}" }
                                    }
                                    BuildSteps { steps: b.steps.clone() }
                                }
                            }
                            {
                                rsx! {
                                    super::progress::Observer {
                                        key: "{generation}",
                                        pipeline_id: id(),
                                        schedule: schedule_label(&current_schedule),
                                    }
                                }
                            }
                        }
                    }
                }
                if mode() == Mode::Lineage {
                    div { class: "h-full w-full overflow-auto bg-canvas",
                        super::lineage::LineageView {
                            node: format!("pipeline:{}", id()),
                            steps: check().map(|c| c.steps).unwrap_or_default(),
                        }
                    }
                }
                if mode() == Mode::Edit {
                    div { class: "flex h-full w-full flex-col bg-canvas md:flex-row",
                        div { class: "flex min-h-0 min-w-0 flex-1 flex-col gap-3 p-3",
                            div { class: "min-h-0 flex-1 overflow-auto rounded-lg border border-line bg-surface",
                                TableGraph {
                                    nodes,
                                    edges,
                                    down: true,
                                    selected: picked_step.as_ref().map(|(i, s)| node_id(*i, &s.kind)),
                                    on_select: move |node: String| pick_step(node),
                                }
                            }
                            if let Some(b) = build() {
                                div { class: "rounded-lg border border-line bg-surface p-3",
                                    if let Some(code) = b.code.clone() {
                                        p { class: "mb-2 text-sm text-alarm", "{code_label(&code, b.args.as_ref())}" }
                                    }
                                    BuildSteps { steps: b.steps.clone() }
                                }
                            }
                            if let Some(table) = picked_dataset.clone() {
                                if can_run && reads.contains(&table.name) {
                                    Link {
                                        class: "{BTN_SECONDARY_SM} self-start",
                                        "data-testid": "pipe-table-load",
                                        to: Route::PipelineTable {
                                            id: table.id.clone(),
                                        },
                                        {t!("pipe-table-load")}
                                    }
                                }
                                div { class: "max-h-72 overflow-auto rounded-lg border border-line bg-surface",
                                    {
                                        rsx! {
                                            SamplePanel {
                                                key: "{table.id}",
                                                dataset_id: table.id.clone(),
                                                columns: table.columns.clone(),
                                                generation: generation(),
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(name) = missing.clone() {
                                if !reads.contains(&name) {
                                    p { class: "text-sm text-slate", {t!("pipe-not-computed-help")} }
                                }
                                if can_run && reads.contains(&name) {
                                    div { class: "flex flex-wrap items-center gap-2",
                                        p { class: FIELD_HELP, {t!("pipe-table-missing")} }
                                        button {
                                            class: BTN_SECONDARY_SM,
                                            "data-testid": "pipe-table-create",
                                            onclick: move |_| create_table(name.clone()),
                                            {t!("pipe-table-create")}
                                        }
                                    }
                                }
                            }
                            if let Some((step, r)) = probe() {
                                div {
                                    class: "space-y-3 rounded-lg border border-line bg-surface p-3",
                                    "data-testid": "pipe-probe-result",
                                    div { class: "flex items-center gap-2",
                                        p { class: "min-w-0 break-all text-sm font-medium text-ink",
                                            {t!("pipe-probe-title", step : step)}
                                        }
                                        button {
                                            class: "{BTN_SECONDARY_SM} ml-auto",
                                            onclick: move |_| probe.set(None),
                                            {t!("pipe-probe-close")}
                                        }
                                    }
                                    ProbeSteps { steps: r.steps.clone() }
                                    ProbeSample { rows: r.sample.clone() }
                                    if let Some(o) = r.objects.clone() {
                                        ObjectsPreviewView { preview: o }
                                    }
                                }
                            }
                        }
                        if column() {
                            aside { class: "flex max-h-[55%] w-full shrink-0 flex-col border-t border-line bg-surface md:max-h-none md:w-[26rem] md:border-l md:border-t-0",
                                div { class: "{TAB_BAR} px-3 pt-2",
                                    button {
                                        class: if tab() == Tab::Step { TAB_ACTIVE } else { TAB },
                                        "data-testid": "pipe-tab-step",
                                        onclick: move |_| open_tab(Tab::Step),
                                        {t!("pipe-tab-step")}
                                    }
                                    button {
                                        class: if tab() == Tab::Code { TAB_ACTIVE } else { TAB },
                                        "data-testid": "pipe-tab-code",
                                        onclick: show_code,
                                        {t!("pipe-tab-code")}
                                    }
                                    if !continuous {
                                        button {
                                            class: if tab() == Tab::Schedule { TAB_ACTIVE } else { TAB },
                                            onclick: move |_| open_tab(Tab::Schedule),
                                            {t!("pipe-tab-schedule")}
                                        }
                                    }
                                }
                                div { class: "min-h-0 flex-1 space-y-3 overflow-y-auto p-3",
                                    if !violations().is_empty() {
                                        ul {
                                            class: "space-y-1",
                                            "data-testid": "pipe-violations",
                                            for (i, v) in violations().iter().enumerate() {
                                                li { key: "{i}", class: "text-sm text-alarm",
                                                    "{violation_place(&v.path)} : {localize_field(&v.path, &v.token)}"
                                                }
                                            }
                                        }
                                    }
                                    if let Some(m) = message() {
                                        p {
                                            class: "text-sm text-alarm",
                                            "data-testid": "pipe-message",
                                            "{m}"
                                        }
                                    }
                                    if tab() == Tab::Code {
                                        if let Some(c) = check() {
                                            p {
                                                class: FIELD_HELP,
                                                "data-testid": "pipe-check",
                                                {t!("pipe-check-summary", steps : c.steps.len(), tests : c.tests)}
                                            }
                                            if can_run && !c.probes.is_empty() {
                                                ProbeForm {
                                                    probes: c.probes.clone(),
                                                    step: probe_step(),
                                                    busy: probing() || has_errors,
                                                    on_step: move |s: String| probe_step.set(s),
                                                    on_probe: probe_clicked,
                                                }
                                            }
                                        }
                                        textarea {
                                            class: "{INPUT} min-h-96 font-mono text-xs",
                                            spellcheck: "false",
                                            disabled: !can_write,
                                            "data-testid": "pipe-yaml",
                                            value: "{yaml}",
                                            oninput: move |e| code_edit(e.value()),
                                        }
                                    }
                                    if tab() == Tab::Step {
                                        if let Some((i, s)) = picked_step.clone() {
                                            p { class: "text-sm font-medium text-ink", "{node_id(i, &s.kind)}" }
                                            StepForm {
                                                kind: s.kind.clone(),
                                                body: s.body.clone(),
                                                read_only: !can_write,
                                                on_set: set_field,
                                            }
                                        }
                                        if picked_step.is_none() {
                                            p { class: FIELD_HELP, {t!("pipe-step-pick")} }
                                        }
                                        if can_write {
                                            div { class: "flex items-end gap-2 border-t border-line pt-3",
                                                div { class: "min-w-0 flex-1",
                                                    label {
                                                        class: FIELD_LABEL,
                                                        r#for: "pipe-new-step",
                                                        {t!("pipe-step-add-kind")}
                                                    }
                                                    select {
                                                        id: "pipe-new-step",
                                                        class: INPUT,
                                                        "data-testid": "pipe-new-step",
                                                        value: "{new_kind}",
                                                        onchange: move |e| new_kind.set(e.value()),
                                                        for k in step_kinds.clone() {
                                                            option { key: "{k}", value: "{k}",
                                                                {t!(& format!("pipe-step-kind-{k}"))}
                                                            }
                                                        }
                                                    }
                                                }
                                                button {
                                                    class: BTN_SECONDARY_SM,
                                                    "data-testid": "pipe-step-add",
                                                    onclick: add_step,
                                                    {t!("pipe-step-add")}
                                                }
                                            }
                                        }
                                    }
                                    if tab() == Tab::Schedule {
                                        ScheduleForm {
                                            pipeline_id: id(),
                                            current: current_schedule.clone(),
                                            next_run: next_run.clone(),
                                            can_run,
                                            on_saved: move |_| reload.with_mut(|n| *n += 1),
                                        }
                                    }
                                    // A continuous pipeline has no Schedule tab.
                                    if can("pipelines:delete")
                                        && tab() == if continuous { Tab::Code } else { Tab::Schedule }
                                    {
                                        button {
                                            class: BTN_DANGER,
                                            onclick: move |_| confirm_delete.set(true),
                                            {t!("pipe-delete-pipeline")}
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            },
        }
        if versions_open() {
            VersionsDrawer {
                rows,
                active_version: version().unwrap_or_default(),
                can_write,
                approve: Some(("pipeline", id())),
                error: restore_error(),
                on_close: move |_| versions_open.set(false),
                on_open: move |v: VersionRow| {
                    versions_open.set(false);
                    spawn(async move {
                        match api::pipelines::validate(&v.yaml).await {
                            Ok(parsed) => {
                                check.set(Some(parsed));
                                yaml.set(v.yaml.clone());
                                violations.set(Vec::new());
                                opened.set(Some(v.version));
                                dirty.set(true);
                            }
                            Err(e) => message.set(Some(localize(&e))),
                        }
                    });
                },
                on_restore: move |old: i32| {
                    let document = match &*versions.read() {
                        Some(Ok(list)) => {
                            list.iter().find(|v| v.version == old).map(|v| v.document.clone())
                        }
                        _ => None,
                    };
                    let (Some(document), Some(expected)) = (document, version()) else {
                        return;
                    };
                    spawn(async move {
                        match api::pipelines::update(&id(), &document, expected).await {
                            Ok(_) => {
                                dirty.set(false);
                                versions_open.set(false);
                                reload.with_mut(|n| *n += 1);
                            }
                            Err(e) => restore_error.set(Some(localize(&e))),
                        }
                    });
                },
            }
        }
        if let Some(steps) = plan() {
            Modal {
                title: t!("pipe-plan-title").to_string(),
                max_width: "max-w-md".to_string(),
                on_close: move |_| plan.set(None),
                div { class: "space-y-3",
                    p { class: FIELD_HELP, {t!("pipe-plan-help")} }
                    BuildSteps { steps }
                    button {
                        class: BTN_PRIMARY_SM,
                        "data-testid": "pipe-plan-confirm",
                        onclick: move |_| start_build(),
                        {t!("pipe-run")}
                    }
                }
            }
        }
        if confirm_delete() {
            ConfirmDialog {
                title: t!("pipe-delete-pipeline").to_string(),
                message: t!("pipe-delete-message", name : name.clone()).to_string(),
                confirm_label: t!("pipe-delete").to_string(),
                on_cancel: move |_| confirm_delete.set(false),
                on_confirm: move |_| {
                    confirm_delete.set(false);
                    spawn(async move {
                        match api::pipelines::delete(&id()).await {
                            Ok(()) => {
                                navigator.push(Route::Pipelines {});
                            }
                            Err(e) => message.set(Some(localize(&e))),
                        }
                    });
                },
            }
        }
    }
}

#[component]
pub(super) fn RunList(
    pipeline_id: String,
    runs: Vec<pnex_core::pipelines::PipelineRunLine>,
) -> Element {
    if runs.is_empty() {
        return rsx! {
            p { class: FIELD_HELP, {t!("pipe-runs-empty")} }
        };
    }
    // Bars share one scale: the longest run of the page fills its column.
    let widest = runs
        .iter()
        .map(|r| r.steps.values().sum::<i64>())
        .max()
        .unwrap_or(0);
    let mut kinds: Vec<&str> = STEP_KINDS
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| runs.iter().any(|r| r.steps.contains_key(*k)))
        .collect();
    kinds.dedup();
    rsx! {
        if !kinds.is_empty() {
            ul { class: "flex flex-wrap gap-x-3 gap-y-1 pb-1 text-xs text-slate",
                for k in kinds {
                    li { key: "{k}", class: "flex items-center gap-1",
                        span { class: "inline-block h-2 w-2 rounded-sm {step_class(k)}" }
                        "{k}"
                    }
                }
            }
        }
        ul { class: "divide-y divide-line", "data-testid": "pipe-runs",
            for r in runs {
                RunRow {
                    key: "{r.id}",
                    pipeline_id: pipeline_id.clone(),
                    run: r,
                    widest,
                }
            }
        }
    }
}

/// Step kinds in the order a document plays them, with their colour.
const STEP_KINDS: [(&str, &str); 12] = [
    ("enumerate", "bg-signal-soft"),
    ("connector", "bg-signal"),
    ("fetch", "bg-signal"),
    ("browse", "bg-signal"),
    ("extract", "bg-signal/70"),
    ("unpack", "bg-signal/70"),
    ("read", "bg-signal/40"),
    ("sql", "bg-slate/60"),
    ("stream", "bg-slate/60"),
    ("call", "bg-slate/60"),
    ("model", "bg-slate/60"),
    ("write", "bg-ink"),
];

fn step_class(kind: &str) -> &'static str {
    STEP_KINDS
        .iter()
        .find(|(k, _)| *k == kind)
        .map_or("bg-line", |(_, c)| c)
}

/// How long each step of a run took, on the scale of the page's longest run.
#[component]
fn StepBar(steps: std::collections::BTreeMap<String, i64>, widest: i64) -> Element {
    let total: i64 = steps.values().sum();
    if total == 0 || widest == 0 {
        return rsx! {};
    }
    let mut parts: Vec<(String, i64)> = steps.into_iter().filter(|(_, ms)| *ms > 0).collect();
    let rank = |k: &str| {
        STEP_KINDS
            .iter()
            .position(|(s, _)| *s == k)
            .unwrap_or(STEP_KINDS.len())
    };
    parts.sort_by(|a, b| rank(&a.0).cmp(&rank(&b.0)).then(a.0.cmp(&b.0)));
    let summary = parts
        .iter()
        .map(|(k, ms)| format!("{k} {}", duration_label(*ms)))
        .collect::<Vec<_>>()
        .join(", ");
    rsx! {
        div { class: "flex items-center gap-2",
            div {
                class: "flex h-2.5 gap-px overflow-hidden rounded-sm",
                style: "width: {(total as f64 * 100.0 / widest as f64).max(2.0)}%",
                role: "img",
                "aria-label": "{summary}",
                for (k, ms) in parts {
                    span {
                        key: "{k}",
                        class: "h-full {step_class(&k)}",
                        style: "flex: {ms} 1 0",
                        title: "{k} {duration_label(ms)}",
                    }
                }
            }
            span { class: "shrink-0 text-xs text-slate tabular-nums", "{duration_label(total)}" }
        }
    }
}

/// How a run ended, in words (D1077).
pub(super) fn run_end_label(end: PipelineRunEnd) -> String {
    match end {
        PipelineRunEnd::Running => t!("pipe-run-running"),
        PipelineRunEnd::Done => t!("pipe-run-done"),
        PipelineRunEnd::Empty => t!("pipe-run-empty"),
        PipelineRunEnd::Throttled => t!("pipe-run-throttled"),
        PipelineRunEnd::Failed => t!("pipe-run-failed"),
        PipelineRunEnd::Stopped => t!("pipe-run-stopped"),
        PipelineRunEnd::Lost => t!("pipe-run-lost"),
    }
    .to_string()
}

/// A line of the run journal (D1077); its steps load when opened.
#[component]
fn RunRow(pipeline_id: String, run: pnex_core::pipelines::PipelineRunLine, widest: i64) -> Element {
    let mut open = use_signal(|| false);
    let mut detail = use_signal(|| None::<Vec<pnex_core::ingest::IngestStepView>>);
    let r = run;
    let run_id = r.id.clone();
    rsx! {
        li { class: "space-y-1 py-2 text-sm",
            div { class: "flex flex-wrap items-center gap-2",
                span { class: "{BADGE} {tone(r.reason == PipelineRunEnd::Done, matches!(r.reason, PipelineRunEnd::Failed | PipelineRunEnd::Lost))}",
                    {run_end_label(r.reason)}
                }
                span { class: "text-ink", "v{r.version}" }
                span { class: "text-xs text-slate tabular-nums", {t!("pipe-run-items", n : r.items)} }
                span { class: "text-xs text-slate tabular-nums", {t!("pipe-rows", n : r.rows)} }
                button {
                    class: "text-xs text-slate underline hover:text-ink",
                    r#type: "button",
                    "aria-expanded": "{open()}",
                    "data-testid": "pipe-run-steps-toggle",
                    onclick: move |_| {
                        let opened = !open();
                        open.set(opened);
                        if opened && detail().is_none() {
                            let (id, run_id) = (pipeline_id.clone(), run_id.clone());
                            spawn(async move {
                                // A run that cannot be read shows no steps rather than nothing.
                                let d = api::pipelines::run_steps(&id, &run_id).await;
                                detail.set(Some(d.unwrap_or_default()));
                            });
                        }
                    },
                    if open() {
                        {t!("pipe-run-steps-hide")}
                    } else {
                        {t!("pipe-run-steps-show")}
                    }
                }
                span { class: "ml-auto text-xs text-slate", "{short_time(&r.started_at)}" }
            }
            StepBar { steps: r.steps.clone(), widest }
            if let Some(code) = r.code.clone() {
                p { class: "text-xs text-alarm", "{code_label(&code, r.args.as_ref())}" }
            }
            if open() {
                if let Some(steps) = detail() {
                    RunSteps { steps }
                }
            }
        }
    }
}

/// The steps a run journaled, with what each `write: objects` wrote.
#[component]
fn RunSteps(steps: Vec<pnex_core::ingest::IngestStepView>) -> Element {
    if steps.is_empty() {
        return rsx! {
            p { class: FIELD_HELP, {t!("pipe-run-steps-none")} }
        };
    }
    rsx! {
        ol { class: "space-y-1 pl-1", "data-testid": "pipe-run-steps",
            for (i, s) in steps.iter().enumerate() {
                li { key: "{i}", class: "space-y-0.5 text-xs",
                    div { class: "flex min-w-0 flex-wrap items-center gap-2",
                        span { class: "text-slate", "{i + 1}." }
                        span { class: "font-medium text-ink", "{s.step}" }
                        if let Some(n) = s.manifest.get("rows").and_then(|v| v.as_u64()) {
                            span { class: "text-slate", {t!("pipe-rows", n : n)} }
                        }
                        if s.port == 1 {
                            span { class: "text-alarm", {t!("pipe-run-step-failed")} }
                        }
                    }
                    if let Some(c) = s.manifest.get("written").and_then(|w| w.get("counts")) {
                        WrittenCounts { counts: serde_json::from_value(c.clone()).unwrap_or_default() }
                        LeftOut { written: s.manifest["written"].clone() }
                    }
                }
            }
        }
    }
}

/// The rows a write left out, with why.
#[component]
fn LeftOut(written: serde_json::Value) -> Element {
    let issues: Vec<pnex_core::ontology::import::RowIssue> =
        serde_json::from_value(written["warnings"].clone()).unwrap_or_default();
    let total = written["counts"]["warnings"].as_u64().unwrap_or_default() as usize;
    rsx! {
        if !issues.is_empty() {
            Issues {
                title: t!("pipe-objects-warnings").to_string(),
                issues,
                total,
                tone: "text-slate".to_string(),
            }
        }
    }
}

/// The non-zero counts of a `write: objects` step, written or to write.
#[component]
fn WrittenCounts(counts: pnex_core::ontology::import::ImportCounts) -> Element {
    let c = counts;
    let parts: Vec<String> = [
        (c.created, "pipe-objects-created"),
        (c.updated, "pipe-objects-updated"),
        (c.closed, "pipe-objects-closed"),
        (c.links_opened + c.links_updated, "pipe-objects-links"),
        (c.observations, "pipe-objects-observations"),
        (c.warnings, "pipe-objects-warnings-count"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, key)| match key {
        "pipe-objects-created" => t!("pipe-objects-created", n : n).to_string(),
        "pipe-objects-updated" => t!("pipe-objects-updated", n : n).to_string(),
        "pipe-objects-closed" => t!("pipe-objects-closed", n : n).to_string(),
        "pipe-objects-links" => t!("pipe-objects-links", n : n).to_string(),
        "pipe-objects-observations" => t!("pipe-objects-observations", n : n).to_string(),
        _ => t!("pipe-objects-warnings-count", n : n).to_string(),
    })
    .collect();
    rsx! {
        p { class: "text-xs text-slate", "data-testid": "pipe-objects-counts",
            if parts.is_empty() {
                {t!("pipe-objects-nothing")}
            } else {
                {parts.join(", ")}
            }
        }
    }
}

/// What a `write: objects` step fed by the probed step would write (D1050).
#[component]
fn ObjectsPreviewView(preview: pnex_core::pipelines::ObjectsPreview) -> Element {
    rsx! {
        div {
            class: "space-y-2 border-t border-line pt-3",
            "data-testid": "pipe-objects-preview",
            p { class: "text-sm font-medium text-ink", {t!("pipe-objects-title")} }
            WrittenCounts { counts: preview.counts.clone() }
            if !preview.errors.is_empty() {
                Issues {
                    title: t!("pipe-objects-errors").to_string(),
                    issues: preview.errors.clone(),
                    total: preview.counts.errors,
                    tone: "text-alarm".to_string(),
                }
            }
            if !preview.warnings.is_empty() {
                Issues {
                    title: t!("pipe-objects-warnings").to_string(),
                    issues: preview.warnings.clone(),
                    total: preview.counts.warnings,
                    tone: "text-slate".to_string(),
                }
            }
        }
    }
}

#[component]
fn Issues(
    title: String,
    issues: Vec<pnex_core::ontology::import::RowIssue>,
    total: usize,
    tone: String,
) -> Element {
    let shown = issues.len();
    rsx! {
        div { class: "space-y-0.5",
            p { class: "text-xs font-medium {tone}", "{title}" }
            ul { class: "space-y-0.5 text-xs {tone} [overflow-wrap:anywhere]",
                for (i, e) in issues.iter().enumerate() {
                    li { key: "{i}",
                        {
                            t!(
                                "pipe-issue", row : e.row, column : e.column.clone(), message :
                                localize_field(& e.column, & e.token)
                            )
                        }
                    }
                }
            }
            if total > shown {
                p { class: "text-xs text-slate",
                    {t!("pipe-objects-shown", shown : shown, total : total)}
                }
            }
        }
    }
}

#[component]
fn ScheduleForm(
    pipeline_id: String,
    current: String,
    next_run: Option<String>,
    can_run: bool,
    on_saved: EventHandler<()>,
) -> Element {
    let mut error = use_signal(|| None::<String>);
    rsx! {
        div { class: "space-y-2",
            label { class: FIELD_LABEL, r#for: "pipe-schedule", {t!("pipe-tab-schedule")} }
            select {
                id: "pipe-schedule",
                class: INPUT,
                disabled: !can_run,
                value: "{current}",
                onchange: move |e| {
                    let unit = e.value();
                    let id = pipeline_id.clone();
                    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
                    let recurrence = match unit.as_str() {
                        "" => None,
                        "day" | "week" | "month" => {
                            Some(serde_json::json!({ "start" : today, "every" : 1, "unit" : unit }))
                        }
                        every => Some(every.into()),
                    };
                    spawn(async move {
                        match api::pipelines::schedule(&id, recurrence).await {
                            Ok(_) => {
                                error.set(None);
                                on_saved.call(());
                            }
                            Err(e) => error.set(Some(localize(&e))),
                        }
                    });
                },
                // One set by a file or the API may not be offered.
                if !SCHEDULES.contains(&current.as_str()) {
                    option { value: "{current}", selected: true, "{schedule_label(&current)}" }
                }
                for s in SCHEDULES {
                    option { key: "{s}", value: "{s}", selected: current == s, "{schedule_label(s)}" }
                }
            }
            p { class: FIELD_HELP, {t!("pipe-schedule-help")} }
            if let Some(at) = next_run {
                p { class: FIELD_HELP, {t!("pipe-next-run", at : short_time(& at))} }
            }
            if let Some(e) = error() {
                p { class: "text-sm text-alarm", "{e}" }
            }
        }
    }
}

#[component]
fn ProbeForm(
    probes: Vec<String>,
    step: String,
    busy: bool,
    on_step: EventHandler<String>,
    on_probe: EventHandler<String>,
) -> Element {
    // The last output is the default: probing the whole read is the common case.
    let current = match probes.contains(&step) {
        true => step,
        false => probes.last().cloned().unwrap_or_default(),
    };
    let chosen = current.clone();
    rsx! {
        div { class: "space-y-1",
            label { class: FIELD_LABEL, r#for: "pipe-probe-step", {t!("pipe-probe-step")} }
            div { class: "flex gap-2",
                select {
                    id: "pipe-probe-step",
                    class: "{INPUT} min-w-0 flex-1",
                    value: "{current}",
                    onchange: move |e| on_step.call(e.value()),
                    for p in probes {
                        option {
                            key: "{p}",
                            value: "{p}",
                            selected: p == current,
                            "{p}"
                        }
                    }
                }
                button {
                    class: BTN_SECONDARY_SM,
                    disabled: busy,
                    "data-testid": "pipe-probe",
                    onclick: move |_| on_probe.call(chosen.clone()),
                    {t!("pipe-probe")}
                }
            }
            p { class: FIELD_HELP, {t!("pipe-probe-help")} }
        }
    }
}

#[component]
fn ProbeSteps(steps: Vec<pnex_core::pipelines::PipelineProbeStep>) -> Element {
    rsx! {
        ol { class: "space-y-1", "data-testid": "pipe-probe-steps",
            for (i, s) in steps.iter().enumerate() {
                li {
                    key: "{i}",
                    class: "flex min-w-0 flex-wrap items-center gap-2 text-sm",
                    span { class: "text-slate", "{i + 1}." }
                    span { class: "font-medium text-ink", "{s.step}" }
                    span { class: "text-slate", {t!("pipe-rows", n : s.rows)} }
                    if s.bytes > 0 {
                        span { class: "text-slate", {t!("pipe-probe-bytes", n : s.bytes)} }
                    }
                    if let Some(url) = s.url.clone() {
                        span {
                            class: "min-w-0 max-w-full truncate font-mono text-xs text-slate",
                            title: "{url}",
                            "{url}"
                        }
                    }
                    if let Some(code) = s.code.clone() {
                        span { class: "text-xs text-alarm", "{code_label(&code, s.args.as_ref())}" }
                    }
                }
            }
        }
    }
}

/// The sample of a probe, as text: rows may not share their columns.
#[component]
fn ProbeSample(rows: Vec<std::collections::BTreeMap<String, String>>) -> Element {
    if rows.is_empty() {
        return rsx! {
            p { class: "text-sm text-slate", {t!("pipe-probe-no-rows")} }
        };
    }
    let columns: std::collections::BTreeSet<String> =
        rows.iter().flat_map(|r| r.keys().cloned()).collect();
    rsx! {
        div {
            class: "max-h-72 overflow-auto",
            "data-testid": "pipe-probe-sample",
            table { class: "min-w-full text-xs",
                thead {
                    tr {
                        for c in columns.iter() {
                            th {
                                key: "{c}",
                                class: "border-b border-line px-2 py-1.5 text-left font-medium text-ink",
                                "{c}"
                            }
                        }
                    }
                }
                tbody {
                    for (i, row) in rows.iter().enumerate() {
                        tr { key: "{i}",
                            for c in columns.iter() {
                                td {
                                    key: "{c}",
                                    class: "max-w-xs truncate border-b border-line px-2 py-1 text-ink",
                                    title: row.get(c).cloned().unwrap_or_default(),
                                    {row.get(c).cloned().unwrap_or_default()}
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
