//! One cell: its code, the state of its last run and its result, in one block.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::notebook::document::Cell;

use super::output::CellResult;
use super::state::{code_of, RunState, Slot};
use crate::components::chart_widget::{ChartBody, ChartSelect};
use crate::components::code_editing::{CodeLang, Word};
use crate::components::code_highlight::{FunctionCodeEditor, LineMark, MarkSeverity};
use crate::components::gerbe::Gerbe;
use crate::components::icons;

/// What the header of a cell asks of its notebook.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Act {
    Run,
    Up,
    Down,
    Remove,
}

pub(super) fn kind_label(cell: &Cell) -> String {
    match cell {
        Cell::Sql { .. } => t!("nb-kind-sql"),
        Cell::Starlark { .. } => t!("nb-kind-starlark"),
        Cell::Chart { .. } => t!("nb-kind-chart"),
        Cell::Text { .. } => t!("nb-kind-text"),
    }
    .to_string()
}

const TOOL: &str = "inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-slate hover:bg-gray-100 hover:text-ink disabled:opacity-40";

#[component]
pub(super) fn CellView(
    slot: Slot,
    /// The code changed since the result was computed.
    stale: bool,
    first: bool,
    last: bool,
    can_write: bool,
    can_run: bool,
    /// A cell of the notebook is running: the next one waits.
    busy: bool,
    /// Text to write at the caret of this cell, with its generation.
    insert: Option<(u64, String)>,
    /// Names its code can complete.
    words: Vec<Word>,
    on_change: EventHandler<Cell>,
    on_act: EventHandler<Act>,
    on_focus: EventHandler<()>,
) -> Element {
    let runnable = code_of(&slot.cell).is_some();
    let name = slot.cell.name().to_string();
    let state = slot.run.as_ref().map(|r| &r.state);
    let running = matches!(state, Some(RunState::Running));
    let cell = slot.cell.clone();
    let run_key = move |e: KeyboardEvent| {
        let held = e.modifiers().ctrl() || e.modifiers().meta();
        if runnable && can_run && !busy && held && e.key() == Key::Named(NamedKey::Enter) {
            e.prevent_default();
            on_act.call(Act::Run);
        }
    };
    // The line the sandbox blames, when it is in this cell.
    let marks: Vec<LineMark> = match state {
        Some(RunState::Answered(r)) if !stale => r
            .error
            .iter()
            .filter(|e| e.cell == name)
            .filter_map(|e| e.line)
            .map(|line| LineMark {
                line,
                severity: MarkSeverity::Error,
            })
            .collect(),
        _ => Vec::new(),
    };
    rsx! {
        article {
            class: "overflow-hidden rounded-lg border border-line bg-surface focus-within:overflow-visible focus-within:border-line-strong",
            "data-testid": "cell",
            aria_label: "{name}",
            onfocusin: move |_| on_focus.call(()),
            onkeydown: run_key,
            div { class: "flex items-center gap-1 border-b border-line px-2 py-1",
                if runnable && can_run {
                    button {
                        class: "{TOOL} text-signal-700",
                        r#type: "button",
                        disabled: busy,
                        title: t!("nb-run-hint").to_string(),
                        aria_label: t!("nb-run-cell", name : name.clone()).to_string(),
                        onclick: move |_| on_act.call(Act::Run),
                        if running {
                            Gerbe { size: 16 }
                        } else {
                            icons::Play { class: "h-4 w-4" }
                        }
                    }
                }
                span { class: "shrink-0 pl-1.5 text-xs text-slate", {kind_label(&cell)} }
                input {
                    class: "min-w-0 flex-1 rounded-md border border-transparent bg-transparent px-1.5 py-1 font-mono text-sm text-ink hover:border-line focus:border-line-strong focus:outline-none sm:max-w-[16rem]",
                    aria_label: t!("nb-cell-name").to_string(),
                    maxlength: "64",
                    spellcheck: "false",
                    disabled: !can_write,
                    value: "{name}",
                    oninput: {
                        let cell = cell.clone();
                        move |e: FormEvent| on_change.call(renamed(cell.clone(), e.value()))
                    },
                }
                div { class: "flex-1" }
                span {
                    class: "hidden text-xs text-slate sm:inline",
                    role: "status",
                    if running {
                        {t!("nb-running")}
                    } else if stale {
                        {t!("nb-stale")}
                    }
                }
                if can_write {
                    button {
                        class: TOOL,
                        r#type: "button",
                        disabled: first,
                        title: t!("nb-cell-up").to_string(),
                        aria_label: t!("nb-cell-up").to_string(),
                        onclick: move |_| on_act.call(Act::Up),
                        icons::ChevronUp { class: "h-4 w-4" }
                    }
                    button {
                        class: TOOL,
                        r#type: "button",
                        disabled: last,
                        title: t!("nb-cell-down").to_string(),
                        aria_label: t!("nb-cell-down").to_string(),
                        onclick: move |_| on_act.call(Act::Down),
                        icons::ChevronDown { class: "h-4 w-4" }
                    }
                    button {
                        class: TOOL,
                        r#type: "button",
                        title: t!("nb-cell-remove").to_string(),
                        aria_label: t!("nb-cell-remove").to_string(),
                        onclick: move |_| on_act.call(Act::Remove),
                        icons::Trash2 { class: "h-4 w-4" }
                    }
                }
            }
            match cell.clone() {
                Cell::Sql { name, code } => rsx! {
                    CodeField {
                        code,
                        lang: CodeLang::Sql,
                        readonly: !can_write,
                        marks,
                        insert,
                        words,
                        label: name.clone(),
                        on_change: move |code| {
                            on_change
                                .call(Cell::Sql {
                                    name: name.clone(),
                                    code,
                                })
                        },
                    }
                },
                Cell::Starlark { name, code } => rsx! {
                    CodeField {
                        code,
                        lang: CodeLang::Starlark,
                        readonly: !can_write,
                        marks,
                        insert,
                        words,
                        label: name.clone(),
                        on_change: move |code| {
                            on_change
                                .call(Cell::Starlark {
                                    name: name.clone(),
                                    code,
                                })
                        },
                    }
                },
                Cell::Text { name, text } => rsx! {
                    TextField {
                        text,
                        can_write,
                        label: name.clone(),
                        on_change: move |text| {
                            on_change
                                .call(Cell::Text {
                                    name: name.clone(),
                                    text,
                                })
                        },
                    }
                },
                Cell::Chart { name, chart } => rsx! {
                    div { class: "space-y-3 p-3",
                        ChartSelect {
                            id: "cell-chart-{slot.uid}",
                            current: chart.clone(),
                            disabled: !can_write,
                            label: t!("chart-label").to_string(),
                            on_pick: move |chart| {
                                on_change
                                    .call(Cell::Chart {
                                        name: name.clone(),
                                        chart,
                                    })
                            },
                        }
                        if !chart.is_empty() {
                            div { class: "flex h-80 flex-col",
                                ChartBody { chart }
                            }
                        }
                    }
                },
            }
            match slot.run.map(|r| r.state) {
                Some(RunState::Answered(run)) => rsx! {
                    div { class: if stale { "border-t border-line opacity-60" } else { "border-t border-line" },
                        CellResult { run: *run }
                    }
                },
                Some(RunState::Refused(why)) => rsx! {
                    p { class: "border-t border-line p-3 text-sm text-alarm", role: "alert", "{why}" }
                },
                Some(RunState::Running) | None => rsx! {},
            }
        }
    }
}

pub(super) fn renamed(cell: Cell, name: String) -> Cell {
    match cell {
        Cell::Sql { code, .. } => Cell::Sql { name, code },
        Cell::Starlark { code, .. } => Cell::Starlark { name, code },
        Cell::Chart { chart, .. } => Cell::Chart { name, chart },
        Cell::Text { text, .. } => Cell::Text { name, text },
    }
}

#[component]
fn CodeField(
    code: String,
    lang: CodeLang,
    readonly: bool,
    marks: Vec<LineMark>,
    insert: Option<(u64, String)>,
    #[props(default)] words: Vec<Word>,
    label: String,
    on_change: EventHandler<String>,
) -> Element {
    let mut insert_request = use_signal(|| None::<(u64, String)>);
    use_effect(use_reactive!(|insert| {
        if insert.is_some() && insert != *insert_request.peek() {
            insert_request.set(insert);
        }
    }));
    rsx! {
        FunctionCodeEditor {
            value: code,
            language: lang,
            readonly,
            marks,
            insert_request,
            label,
            grow: true,
            words,
            oninput: move |v| on_change.call(v),
        }
    }
}

/// Markdown: read as a page, written as text.
#[component]
fn TextField(
    text: String,
    can_write: bool,
    label: String,
    on_change: EventHandler<String>,
) -> Element {
    let blank = text.trim().is_empty();
    let mut editing = use_signal(move || blank);
    let edit = can_write && editing();
    rsx! {
        if edit {
            CodeField {
                code: text,
                lang: CodeLang::Plain,
                readonly: false,
                marks: Vec::new(),
                insert: None,
                label,
                on_change,
            }
        } else {
            // Sanitized: raw HTML and unsafe links are dropped (R11).
            div {
                class: "ai-md px-4 py-3 text-sm text-ink",
                dangerous_inner_html: crate::components::markdown::to_html(&text),
            }
        }
        if can_write {
            div { class: "border-t border-line px-2 py-1",
                button {
                    class: "rounded-md px-2 py-1 text-xs text-slate hover:bg-gray-100 hover:text-ink",
                    r#type: "button",
                    onclick: move |_| editing.toggle(),
                    if edit {
                        {t!("nb-text-read")}
                    } else {
                        {t!("nb-text-edit")}
                    }
                }
            }
        }
    }
}
