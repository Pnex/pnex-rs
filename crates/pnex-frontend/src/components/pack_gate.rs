//! A business page carried by a pack (design-system.md D1566): without the pack in the
//! org, the page names it and opens the Packs tab to install it.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::app::Route;
use crate::components::gerbe::Gerbe;
use crate::components::ontology::tr;
use crate::components::ui::BTN_PRIMARY_SM;

/// `pack`: the key of the pack that carries the page.
#[component]
pub fn PackGate(pack: &'static str, children: Element) -> Element {
    let packs = use_resource(api::ontology::packs);
    let missing = match &*packs.value().read() {
        None => {
            return rsx! {
                Gerbe {}
            }
        }
        // The list cannot be read, or the server does not offer the pack: show the page.
        Some(Err(_)) => None,
        Some(Ok(all)) => all
            .iter()
            .find(|p| p.key == pack && p.installed_version.is_none())
            .map(|p| tr(&p.name, &p.names)),
    };
    let Some(name) = missing else {
        return children;
    };
    rsx! {
        div { class: "mx-auto max-w-lg px-4 py-16 text-center space-y-4",
            p { class: "text-sm text-ink", {t!("pack-gate-missing", pack : name)} }
            Link {
                class: BTN_PRIMARY_SM,
                to: Route::Ontology {
                    tab: "packs".into(),
                    type_key: String::new(),
                    filter: String::new(),
                },
                {t!("pack-gate-open")}
            }
        }
    }
}
