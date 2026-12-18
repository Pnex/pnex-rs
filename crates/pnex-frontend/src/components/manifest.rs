//! An object as a YAML manifest, to read and copy (D1356). Writing stays in the CLI.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::manifest::{LaunchState, ManifestAction};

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

/// What a machine wants written, object by object (D1355). Read again when `refresh` moves.
#[component]
pub fn LaunchChanges(
    proposal: String,
    refresh: u32,
    /// Id of the proposal and digest of what is now shown: accepting sends it.
    on_read: EventHandler<(String, String)>,
) -> Element {
    let read = use_resource(use_reactive!(|(proposal, refresh)| async move {
        let _ = refresh;
        let launch = api::manifests::launch(&proposal).await;
        if let Ok(l) = &launch {
            on_read.call((proposal, l.digest.clone()));
        }
        launch
    }));
    let shown = read.read();
    let launch = match &*shown {
        None => {
            return rsx! {
                p { class: "text-sm text-slate", {t!("common-loading")} }
            }
        }
        Some(Err(e)) => {
            return rsx! {
                p { class: "text-sm text-alarm", role: "alert", {localize(e)} }
            }
        }
        Some(Ok(l)) => l,
    };
    let stopped = launch
        .error
        .clone()
        .filter(|_| launch.state != LaunchState::Applied);
    rsx! {
        section { class: "space-y-2",
            h3 { class: "text-sm font-semibold text-ink", {t!("proposals-changes")} }
            if let Some(e) = stopped {
                div {
                    class: "rounded-md border border-red-200 bg-red-50 px-2.5 py-2 text-sm text-red-700",
                    role: "alert",
                    p { class: "font-medium", {t!("manifest-launch-stopped")} }
                    p { class: "wrap-anywhere font-mono text-xs", "{e}" }
                    if !launch.result.is_empty() {
                        p { class: "mt-1.5", {t!("manifest-launch-written")} }
                        for line in launch.result.iter() {
                            p { class: "wrap-anywhere font-mono text-xs", "{line}" }
                        }
                    }
                }
            }
            ul { class: "space-y-2", "data-testid": "manifest-launch-changes",
                for (i, c) in launch.changes.iter().enumerate() {
                    li {
                        key: "{i}",
                        class: "overflow-hidden rounded-md border border-line",
                        div { class: "flex flex-wrap items-baseline justify-between gap-x-3 bg-gray-50 px-2.5 py-1.5 text-sm",
                            span { class: "min-w-0 wrap-anywhere font-medium text-ink",
                                "{c.kind} {c.name}"
                            }
                            span { class: "text-xs text-slate",
                                match c.action {
                                    ManifestAction::Create => t!("manifest-launch-create"),
                                    ManifestAction::Update => t!("manifest-launch-update"),
                                    ManifestAction::None => t!("manifest-launch-none"),
                                    ManifestAction::Unknown => t!("manifest-launch-unknown"),
                                }
                            }
                        }
                        if !c.lines.is_empty() {
                            pre { class: "select-text whitespace-pre-wrap wrap-anywhere px-2.5 py-2 font-mono text-xs leading-relaxed text-ink",
                                {c.lines.join("\n")}
                            }
                        } else if matches!(c.action, ManifestAction::Create | ManifestAction::Update) {
                            p { class: "px-2.5 py-2 text-sm text-slate",
                                {t!("manifest-launch-hidden")}
                            }
                        }
                    }
                }
            }
        }
    }
}
