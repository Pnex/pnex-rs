//! Making or renaming a collection of the org (connectors.md D1290).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::named_query::{NamedRequestCollection, NamedRequestCollectionInput};

use crate::api;
use crate::api::error_i18n::localize;
use crate::components::crud::form::FormDialog;
use crate::components::ui::{FIELD_ERROR, FIELD_LABEL, INPUT};

#[component]
pub(super) fn CollectionForm(
    /// The collection renamed; `None` makes one.
    initial: Option<NamedRequestCollection>,
    on_close: EventHandler<()>,
    on_saved: EventHandler<NamedRequestCollection>,
) -> Element {
    let read = initial.as_ref().map(|c| (c.id.clone(), c.revision.clone()));
    let mut name = use_signal(|| initial.as_ref().map(|c| c.name.clone()).unwrap_or_default());
    let mut description = use_signal(|| {
        initial
            .as_ref()
            .map(|c| c.description.clone())
            .unwrap_or_default()
    });
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let editing = read.is_some();
    let submit = move |_| {
        let input = NamedRequestCollectionInput {
            name: name.peek().trim().to_string(),
            description: description.peek().trim().to_string(),
        };
        let read = read.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::named_requests::save_collection(
                read.as_ref()
                    .map(|(id, revision)| (id.as_str(), revision.as_str())),
                &input,
            )
            .await
            {
                Ok(c) => on_saved.call(c),
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title:
            if editing {
                t!("nr-collection-edit").to_string()
            } else {
                t!("nr-collection-add").to_string()
            },
            submit_label:
            if editing {
                t!("common-save").to_string()
            } else {
                t!("common-create").to_string()
            },
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid: !name.read().trim().is_empty(),
            div {
                label { class: FIELD_LABEL, r#for: "nrc-name", {t!("pipe-col-name")} }
                input {
                    id: "nrc-name",
                    class: INPUT,
                    maxlength: "120",
                    placeholder: "GitLab",
                    value: "{name}",
                    oninput: move |e| name.set(e.value()),
                }
            }
            div {
                label { class: FIELD_LABEL, r#for: "nrc-description", {t!("nr-description")} }
                textarea {
                    id: "nrc-description",
                    class: INPUT,
                    rows: "3",
                    maxlength: "2000",
                    value: "{description}",
                    oninput: move |e| description.set(e.value()),
                }
            }
            if let Some(e) = error() {
                p { class: FIELD_ERROR, role: "alert", "{e}" }
            }
        }
    }
}
