//! 409 of a save: someone saved a newer version meanwhile. The author's work stays on
//! screen until they choose.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::components::modal::Modal;
use crate::components::ui::{BTN_DANGER_SOLID, BTN_SECONDARY};

/// Reload the server version, or overwrite it with the one on screen.
#[component]
pub fn ConflictDialog(
    #[props(default)] description: Option<String>,
    on_reload: EventHandler<MouseEvent>,
    on_overwrite: EventHandler<MouseEvent>,
    on_close: Callback<()>,
) -> Element {
    rsx! {
        Modal {
            title: t!("flows-conflict-title"),
            max_width: "max-w-md".to_string(),
            on_close,
            div { class: "space-y-4", "data-testid": "conflict-dialog",
                if let Some(description) = description {
                    p { class: "text-sm text-gray-600", {description} }
                }
                p { class: "text-sm text-gray-600", {t!("flows-conflict-message")} }
                div { class: "flex flex-col gap-2 pt-2",
                    button {
                        class: BTN_SECONDARY,
                        onclick: move |e| on_reload.call(e),
                        {t!("flows-conflict-reload")}
                    }
                    button {
                        class: BTN_DANGER_SOLID,
                        onclick: move |e| on_overwrite.call(e),
                        {t!("flows-conflict-overwrite")}
                    }
                }
            }
        }
    }
}
