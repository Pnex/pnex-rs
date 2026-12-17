//! Bottom dock of a code editor: one status line always visible, the output
//! (compiler log, build log, diagnostics) folded under it.

use dioxus::prelude::*;

use crate::components::code_highlight::log_line_class;
use crate::components::icons;

#[component]
pub fn EditorDock(
    title: String,
    /// State of the last run, beside the title.
    status: Element,
    open: Signal<bool>,
    children: Element,
) -> Element {
    let mut open = open;
    rsx! {
        section { class: "flex shrink-0 flex-col border-t border-line bg-surface",
            button {
                class: "flex min-h-10 w-full items-center gap-3 px-3 py-2 text-left text-sm hover:bg-gray-50 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-signal",
                r#type: "button",
                aria_expanded: if open() { "true" } else { "false" },
                onclick: move |_| open.toggle(),
                icons::ChevronDown { class:
                    if open() {
                        "h-4 w-4 shrink-0 text-slate"
                    } else {
                        "h-4 w-4 shrink-0 -rotate-90 text-slate"
                    } }
                span { class: "shrink-0 font-semibold text-ink", {title} }
                span { class: "flex min-w-0 flex-1 items-center gap-2 text-slate", {status} }
            }
            if open() {
                div { class: "h-[min(16rem,40dvh)] overflow-auto border-t border-line bg-gray-50 px-3 py-2",
                    {children}
                }
            }
        }
    }
}

/// Tool output, one coloured line per source line (text nodes only).
#[component]
pub fn LogView(text: String) -> Element {
    rsx! {
        pre { class: "m-0 whitespace-pre-wrap break-words font-mono text-xs leading-5 text-ink",
            for (i, line) in text.lines().enumerate() {
                div { key: "{i}", class: log_line_class(line), {line.to_string()} }
            }
        }
    }
}
