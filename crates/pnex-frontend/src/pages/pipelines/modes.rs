//! The modes of a pipeline's page (pipelines.md §6.3): one header, a
//! segmented control that changes what the page shows below it.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::pipelines::{PipelineBoardRow, PipelineState};

use crate::components::editor_shell::{EditorStatus, StatusTone};

/// The header's status on both pages (§6.3): the pipeline's state, its
/// reason as the tooltip.
pub(super) fn state_status(row: Option<&PipelineBoardRow>) -> EditorStatus {
    let Some(r) = row else {
        return EditorStatus::new(StatusTone::Slate, "…");
    };
    let tone = match r.state {
        PipelineState::UpToDate => StatusTone::Green,
        PipelineState::Failed => StatusTone::Red,
        _ => StatusTone::Slate,
    };
    let status = EditorStatus::new(tone, super::progress::state_label(r.state));
    match &r.reason {
        Some(w) => status.with_tooltip(super::code_label(&w.code, Some(&w.args))),
        None => status,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Observe,
    /// An org pipeline: the editor.
    Edit,
    /// A pack pipeline: its document, read only.
    Read,
    Lineage,
}

fn label(m: Mode) -> String {
    match m {
        Mode::Observe => t!("pipe-mode-observe"),
        Mode::Edit => t!("pipe-mode-edit"),
        Mode::Read => t!("pipe-mode-read"),
        Mode::Lineage => t!("pipe-mode-lineage"),
    }
    .to_string()
}

#[component]
pub(super) fn ModeTabs(modes: Vec<Mode>, current: Mode, on_pick: EventHandler<Mode>) -> Element {
    rsx! {
        div {
            class: "flex rounded-lg bg-canvas p-0.5",
            role: "tablist",
            "aria-label": t!("pipe-modes").to_string(),
            for m in modes {
                button {
                    key: "{label(m)}",
                    r#type: "button",
                    role: "tab",
                    "aria-selected": m == current,
                    "data-testid": "pipe-mode",
                    class:
                    if m == current {
                        "rounded-md bg-surface px-3 py-1 text-sm font-medium text-ink shadow-sm"
                    } else {
                        "rounded-md px-3 py-1 text-sm text-slate hover:text-ink"
                    },
                    onclick: move |_| on_pick.call(m),
                    {label(m)}
                }
            }
        }
    }
}
