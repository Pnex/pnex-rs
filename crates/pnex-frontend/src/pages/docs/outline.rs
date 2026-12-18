//! Outline of a page: its headings; a click shows the one chosen.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::components::side_drawer::SideDrawer;
use crate::doc_editor::{self, Heading};

#[component]
pub fn OutlinePanel(host: String, headings: Vec<Heading>, on_close: EventHandler<()>) -> Element {
    let top = headings.iter().map(|h| h.level).min().unwrap_or(1);
    rsx! {
        SideDrawer {
            title: t!("docs-outline").to_string(),
            below_bar: true,
            on_close,
            if headings.is_empty() {
                p { class: "p-4 text-sm text-slate", {t!("docs-outline-empty")} }
            }
            ul { class: "p-2 text-sm",
                for (i, h) in headings.into_iter().enumerate() {
                    li { key: "{i}",
                        button {
                            class: "w-full truncate rounded-md py-1.5 pr-2 text-left text-ink hover:bg-gray-100 focus-visible:outline-2 focus-visible:outline-signal",
                            style: "padding-left: {0.5 + f32::from(h.level - top)}rem",
                            onclick: {
                                let host = host.clone();
                                move |_| {
                                    let host = host.clone();
                                    spawn(async move {
                                        doc_editor::focus_heading(&host, i).await;
                                    });
                                }
                            },
                            {h.text}
                        }
                    }
                }
            }
        }
    }
}
