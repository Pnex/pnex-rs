//! "More actions": the secondary actions of a page behind one button, so that
//! the header keeps the one or two that matter.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::components::icons;
use crate::components::ui::BTN_SECONDARY_SM;

/// An entry of the menu.
pub const MENU_ITEM: &str = "block w-full px-4 py-2 text-left text-sm text-ink hover:bg-gray-50 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-signal disabled:opacity-40";
/// An entry that archives, erases or deletes.
pub const MENU_ITEM_DANGER: &str = "block w-full px-4 py-2 text-left text-sm text-alarm hover:bg-red-50 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-alarm disabled:opacity-40";

/// The entries are plain buttons; a click on any of them closes the menu.
#[component]
pub fn MoreMenu(children: Element) -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        div {
            class: "relative",
            onkeydown: move |e: KeyboardEvent| {
                if open() && e.key() == Key::Named(NamedKey::Escape) {
                    e.stop_propagation();
                    open.set(false);
                }
            },
            button {
                class: BTN_SECONDARY_SM,
                r#type: "button",
                "data-testid": "more-actions",
                title: t!("more-actions"),
                aria_label: t!("more-actions"),
                aria_expanded: open(),
                onclick: move |_| open.toggle(),
                icons::Ellipsis { class: "h-5 w-5" }
            }
            if open() {
                div {
                    class: "fixed inset-0 z-30",
                    aria_hidden: "true",
                    onclick: move |_| open.set(false),
                }
            }
            // Hidden, not removed: a running action of an entry lives with it.
            div {
                class:
                if open() {
                    "absolute right-0 top-full z-40 mt-1 w-72 max-w-[calc(100vw-2rem)] rounded-lg border border-line bg-surface py-1 shadow-lg"
                } else {
                    "hidden"
                },
                onclick: move |_| open.set(false),
                {children}
            }
        }
    }
}
