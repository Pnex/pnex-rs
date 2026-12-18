//! The right drawer of the app (D223): the detail of a list row, a panel of an
//! editor, a version history. It slides over the page, which keeps its size and
//! stays usable (no backdrop). Closes with the cross or Escape.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::components::icons;

#[component]
pub fn SideDrawer(
    title: String,
    #[props(default)] subtitle: Option<String>,
    on_close: EventHandler<()>,
    /// A log or a table to read: more room.
    #[props(default)]
    wide: bool,
    /// The page has its own bar of actions at the top: start under it.
    #[props(default)]
    below_bar: bool,
    /// Actions pinned under the body.
    #[props(default)]
    footer: Option<Element>,
    children: Element,
) -> Element {
    // Under the bar of a full-screen editor: save and the panel buttons stay in reach.
    let top = if below_bar || *crate::state::ui::EDITORS_OPEN.read() > 0 {
        "top-0 sm:top-14"
    } else {
        "top-0"
    };
    let width = if wide { "sm:w-[42rem]" } else { "sm:w-[28rem]" };
    rsx! {
        aside {
            class: "pnex-drawer-in-right fixed bottom-0 right-0 {top} z-40 flex w-full flex-col border-l border-line bg-surface shadow-xl outline-none {width}",
            role: "dialog",
            aria_label: "{title}",
            tabindex: "-1",
            // Focused on opening, so that Escape and Tab start here.
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            onkeydown: move |e: KeyboardEvent| {
                if e.key() == Key::Named(NamedKey::Escape) {
                    e.stop_propagation();
                    on_close.call(());
                }
            },
            div { class: "flex shrink-0 items-start gap-3 border-b border-line px-4 py-3",
                div { class: "min-w-0 flex-1",
                    h3 { class: "text-base font-semibold leading-snug text-ink wrap-anywhere",
                        {title.clone()}
                    }
                    if let Some(sub) = subtitle {
                        p { class: "mt-0.5 text-sm text-slate", {sub} }
                    }
                }
                button {
                    class: "shrink-0 rounded-md p-1.5 text-slate hover:bg-gray-100 hover:text-ink focus-visible:outline-2 focus-visible:outline-signal",
                    r#type: "button",
                    title: t!("eshell-close"),
                    aria_label: t!("eshell-close"),
                    onclick: move |_| on_close.call(()),
                    icons::X { class: "h-4 w-4" }
                }
            }
            div { class: "flex min-h-0 flex-1 flex-col overflow-y-auto", {children} }
            if let Some(f) = footer {
                div { class: "flex shrink-0 flex-wrap items-center gap-2 border-t border-line px-4 py-3",
                    {f}
                }
            }
        }
    }
}
