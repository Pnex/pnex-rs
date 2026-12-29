//! « Share » on the page « Kits » (hub.md §3.5, D1590): objects of the org become the
//! folder of a kit, downloaded as a ZIP, then the Git steps that put it on a tap.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_api_contract::kinds::KINDS;
use pnex_core::kits::{KitObject, KitShareInput};

use crate::api;
use crate::api::error_i18n::localize;
use crate::components::crud::form::FormDialog;
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT};
use crate::state::toasts;

#[component]
pub fn Share(on_close: EventHandler<()>) -> Element {
    let mut name = use_signal(String::new);
    let mut kind = use_signal(|| "Flow".to_string());
    let mut object = use_signal(String::new);
    let mut objects = use_signal(Vec::<KitObject>::new);
    let mut busy = use_signal(|| false);
    let mut done = use_signal(|| None::<String>);
    let mut add = move || {
        let n = object().trim().to_string();
        if n.is_empty() {
            return;
        }
        let o = KitObject {
            kind: kind(),
            name: n,
            yaml: None,
        };
        if !objects.read().contains(&o) {
            objects.write().push(o);
        }
        object.set(String::new());
    };
    if let Some(folder) = done() {
        return rsx! {
            FormDialog {
                title: t!("kits-share").to_string(),
                submit_label: t!("common-close").to_string(),
                on_close: move |_| on_close.call(()),
                on_submit: move |_| on_close.call(()),
                busy: false,
                ol {
                    class: "list-decimal space-y-2 pl-5 text-sm text-ink",
                    "data-testid": "kit-share-steps",
                    li { {t!("kits-share-step-copy", folder : folder.clone())} }
                    li {
                        {t!("kits-share-step-check")}
                        code { class: "block mt-1 text-xs", "pnex kit check kits/{folder}" }
                    }
                    li {
                        {t!("kits-share-step-commit")}
                        code { class: "block mt-1 text-xs",
                            "git commit -s -m \"feat: add kit {folder}\""
                        }
                    }
                    li { {t!("kits-share-step-push")} }
                }
                p { class: FIELD_HELP, {t!("kits-share-steps-help")} }
            }
        };
    }
    let valid = !name().trim().is_empty() && !objects.read().is_empty();
    let submit = move |_| {
        let input = KitShareInput {
            name: name().trim().to_string(),
            objects: objects(),
        };
        busy.set(true);
        spawn(async move {
            match api::kits::share(&input).await {
                Ok(bytes) => {
                    crate::util::trigger_download(
                        &format!("{}.zip", input.name),
                        "application/zip",
                        &bytes,
                    );
                    done.set(Some(input.name));
                }
                Err(e) => toasts::error(localize(&e)),
            }
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title: t!("kits-share").to_string(),
            submit_label: t!("kits-share-download").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid,
            max_width: "max-w-lg".to_string(),
            p { class: FIELD_HELP, {t!("kits-share-help")} }
            div {
                label { class: FIELD_LABEL, r#for: "share-name", {t!("kits-share-name")} }
                input {
                    id: "share-name",
                    class: INPUT,
                    value: "{name}",
                    placeholder: "pump-watch",
                    oninput: move |e| name.set(e.value()),
                }
                p { class: FIELD_HELP, {t!("kits-tap-name-help")} }
            }
            div {
                label { class: FIELD_LABEL, r#for: "share-object", {t!("kits-share-objects")} }
                div { class: "flex gap-2",
                    select {
                        class: "{INPUT} w-40",
                        aria_label: t!("kits-share-kind"),
                        value: "{kind}",
                        onchange: move |e| kind.set(e.value()),
                        for k in KINDS.iter() {
                            option { key: "{k.kind}", value: "{k.kind}", "{k.kind}" }
                        }
                    }
                    input {
                        id: "share-object",
                        class: INPUT,
                        value: "{object}",
                        placeholder: t!("kits-share-object-placeholder"),
                        oninput: move |e| object.set(e.value()),
                        onkeydown: move |e| {
                            if e.key() == Key::Named(NamedKey::Enter) {
                                e.prevent_default();
                                add();
                            }
                        },
                    }
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| add(),
                        {t!("kits-share-add")}
                    }
                }
                p { class: FIELD_HELP, {t!("kits-share-objects-help")} }
                ul { class: "mt-2 space-y-1 text-sm",
                    for (i, o) in objects.read().iter().enumerate() {
                        li {
                            key: "{o.kind}/{o.name}",
                            class: "flex justify-between gap-3",
                            span { class: "text-ink break-words", "{o.name}" }
                            span { class: "flex gap-3 shrink-0",
                                span { class: "text-slate", "{o.kind}" }
                                button {
                                    class: "text-signal hover:underline",
                                    r#type: "button",
                                    onclick: move |_| {
                                        objects.write().remove(i);
                                    },
                                    {t!("kits-share-remove")}
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
