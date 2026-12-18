//! An object as a YAML manifest, to read and copy (D1356). Writing stays in the CLI.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::api::error_i18n::localize;
use crate::components::icons;
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::BTN_SECONDARY_SM;

/// Button that opens the manifest of one object beside the page.
#[component]
pub fn ManifestButton(kind: &'static str, id: String) -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        ManifestIcon { on_open: move |_| open.set(true) }
        if open() {
            ManifestDrawer { kind, id, on_close: move |_| open.set(false) }
        }
    }
}

#[component]
pub fn ManifestIcon(on_open: EventHandler<()>) -> Element {
    rsx! {
        button {
            class: "rounded-md p-1 text-slate hover:bg-gray-100 hover:text-ink focus-visible:outline-2 focus-visible:outline-signal",
            r#type: "button",
            title: t!("manifest-show"),
            aria_label: t!("manifest-show"),
            "data-testid": "manifest-show",
            onclick: move |_| on_open.call(()),
            icons::Braces { class: "h-4 w-4" }
        }
    }
}

/// The manifest beside the page. Never inside a `sticky` cell: it would stay under the
/// rows that follow.
#[component]
pub fn ManifestDrawer(kind: &'static str, id: String, on_close: EventHandler<()>) -> Element {
    let read = use_resource(use_reactive!(|(id,)| async move {
        api::manifests::get(kind, &id).await
    }));
    let mut copied = use_signal(|| false);
    let text = match &*read.read() {
        Some(Ok(m)) => Some(m.document.clone()),
        _ => None,
    };
    rsx! {
        SideDrawer {
            title: t!("manifest-title"),
            subtitle: t!("manifest-hint").to_string(),
            on_close,
            wide: true,
            footer: text.map(|text| rsx! {
                button {
                    class: BTN_SECONDARY_SM,
                    r#type: "button",
                    "data-testid": "manifest-copy",
                    onclick: move |_| {
                        crate::util::copy_text(&text);
                        copied.set(true);
                    },
                    if copied() {
                        {t!("manifest-copied")}
                    } else {
                        {t!("manifest-copy")}
                    }
                }
            }),
            match &*read.read() {
                None => rsx! {
                    p { class: "px-4 py-3 text-sm text-slate", {t!("common-loading")} }
                },
                Some(Err(e)) => rsx! {
                    p { class: "px-4 py-3 text-sm text-alarm", role: "alert", {localize(e)} }
                },
                Some(Ok(m)) => rsx! {
                    pre {
                        class: "select-text whitespace-pre-wrap wrap-anywhere px-4 py-3 text-left font-mono text-xs leading-relaxed text-ink",
                        "data-testid": "manifest-text",
                        {m.document.clone()}
                    }
                },
            }
        }
    }
}
