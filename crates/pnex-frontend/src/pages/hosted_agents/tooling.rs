//! Tooling page (agents.md D702, D703): what an agent needs to run, apart from the agents
//! themselves: the environments, the image registries and the runners.

use dioxus::prelude::*;
use dioxus_i18n::t;

use super::env_editor::EnvironmentEditor;
use super::environments::EnvironmentsTab;
use super::registries::RegistriesTab;
use super::runners::RunnersTab;
use crate::components::crud::layout::ListLayout;
use crate::components::ui::{TAB, TAB_ACTIVE, TAB_BAR};
use crate::state::access;

/// Tabs by their name in the URL (`?tab=`); the first one is the default.
const TABS: [(&str, &str); 3] = [
    ("environments", "agents-tab-environments"),
    ("registries", "agents-reg-tab"),
    ("runners", "agents-tab-runners"),
];

#[component]
pub fn AgentTooling(tab: String) -> Element {
    let mut current = use_signal(|| {
        TABS.iter()
            .find(|(id, _)| *id == tab)
            .map_or(TABS[0].0, |(id, _)| *id)
    });
    let mut reload = use_signal(|| 0u32);
    let mut editing = use_signal(|| Option::<String>::None);
    let mut adding = use_signal(|| false);
    let can_write = access::can("environments:write");
    let can_registries = access::can("image-registries:read");

    // The editor is full screen: it replaces the list layout.
    if let Some(env_id) = editing() {
        return rsx! {
            EnvironmentEditor {
                key: "{env_id}",
                env_id,
                on_back: move |_| {
                    editing.set(None);
                    reload.with_mut(|r| *r += 1);
                },
            }
        };
    }
    rsx! {
        ListLayout {
            title: t!("tooling-title").to_string(),
            subtitle: Some(t!("tooling-subtitle").to_string()),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            can_write: can_write && current() == "environments",
            add_label: Some(t!("agents-env-new").to_string()),
            on_add: move |_| adding.set(true),
            tabs: rsx! {
                div { class: TAB_BAR, role: "tablist",
                    for (id, key) in TABS.into_iter().filter(|(id, _)| *id != "registries" || can_registries) {
                        button {
                            key: "{id}",
                            class: if current() == id { TAB_ACTIVE } else { TAB },
                            r#type: "button",
                            role: "tab",
                            aria_selected: current() == id,
                            onclick: move |_| current.set(id),
                            {t!(key)}
                        }
                    }
                }
            },
            match current() {
                "registries" => rsx! {
                    RegistriesTab { reload }
                },
                "runners" => rsx! {
                    RunnersTab { reload }
                },
                _ => rsx! {
                    EnvironmentsTab { reload, editing, adding }
                },
            }
        }
    }
}
