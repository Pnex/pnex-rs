//! The modes of a pipeline's page (pipelines.md §6.3): one header, a
//! segmented control that changes what the page shows below it.

use dioxus::prelude::*;
use dioxus_i18n::t;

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
                    class: if m == current { "rounded-md bg-surface px-3 py-1 text-sm font-medium text-ink shadow-sm" } else { "rounded-md px-3 py-1 text-sm text-slate hover:text-ink" },
                    onclick: move |_| on_pick.call(m),
                    {label(m)}
                }
            }
        }
    }
}
