//! Who decides what a machine asks for: at once, or in which steps and with which delays
//! (D563). One dialog for every producer whose org chooses it.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::proposal::Routing;

use crate::components::assignee_picker::use_assignee_choices;
use crate::components::crud::form::FormDialog;
use crate::components::routing_editor::RoutingEditor;
use crate::components::ui::{FIELD_ERROR, FIELD_HELP};

/// `on_save` gets the choice: automatic or not, and the routing when it is not.
#[component]
pub fn DecisionDialog(
    title: String,
    help: String,
    automatic_label: String,
    automatic_help: String,
    automatic: bool,
    routing: Routing,
    /// Expiry of a request when the field is empty; none: it waits without limit.
    expires_hours: Option<i64>,
    busy: bool,
    on_close: EventHandler<()>,
    on_save: EventHandler<(bool, Routing)>,
) -> Element {
    let choices = use_assignee_choices();
    let names = choices.read().clone().unwrap_or_default();
    let mut alone = use_signal(|| automatic);
    let initial = routing.clone();
    let mut routing = use_signal(|| Ok::<Routing, String>(initial.clone()));
    let mut tried = use_signal(|| false);
    let save = move |_| {
        tried.set(true);
        if let Ok(r) = routing() {
            on_save.call((alone(), r));
        }
    };
    rsx! {
        FormDialog {
            title,
            submit_label: t!("common-save").to_string(),
            max_width: "max-w-2xl".to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: save,
            busy,
            valid: true,
            p { class: FIELD_HELP, "{help}" }
            div {
                label { class: "flex items-center gap-2 text-sm text-ink",
                    input {
                        r#type: "checkbox",
                        "data-testid": "decision-automatic",
                        aria_describedby: "decision-automatic-help",
                        checked: alone(),
                        onchange: move |e| alone.set(e.checked()),
                    }
                    "{automatic_label}"
                }
                p { id: "decision-automatic-help", class: FIELD_HELP, "{automatic_help}" }
            }
            RoutingEditor {
                initial,
                choices: names,
                expires_hours,
                on_change: move |r| routing.set(r),
            }
            if tried() {
                if let Err(e) = routing() {
                    p { class: FIELD_ERROR, role: "alert", "{e}" }
                }
            }
        }
    }
}
